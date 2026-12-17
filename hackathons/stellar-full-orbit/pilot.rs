//! Offline checks of the public, unsigned hash input and the single operation's
//! recorded metadata. The transaction hash does not authenticate its metadata.
use super::{decode_digest, register_guardrail, Groth16Fixture, CURRENT_SELECTOR};
use groth16_verifier::RiscZeroGroth16Verifier;
use neurochain_zk_guardrail_contract::{PublicJournal, TypedActionPlan, TypedArg, TypedValue};
use neurochain_zk_guardrail_soroban::{AttestationError, NeuroChainZkGuardrailClient, NextStep};
use risc0_router::{RiscZeroVerifierRouter, RiscZeroVerifierRouterClient};
use serde::Deserialize;
use soroban_sdk::{
    testutils::{Address as _, EnvTestConfig},
    xdr::{
        ContractDataDurability, ContractEventBody, ContractEventType, HostFunction,
        LedgerEntryChange, LedgerEntryData, Limits, OperationBody, OperationMetaV2, ReadXdr,
        ScSymbol, ScVal, TransactionSignaturePayload, TransactionSignaturePayloadTaggedTransaction,
        TrustLineAsset, WriteXdr,
    },
    Address, Bytes, BytesN, Env,
};

const TX: &str = "fdb5cafde4515678fb4444cd9026cb6b94b3cc2e3c3422caa0269f97030026f4";
const META: &str = "7372b357fe095a9cfaac45d6fbf97bdb355ca7fb90e359e3f9e9983b12b9a073";
const GATE: &str = "CDKLQCQNW36KNEEV3IBXXOUQXUOVDD2JAOHHWBIQDFHTKECSMSPDZROE";
const TOKEN: &str = "CC2QTZ7YLGANBZ7PTQVCO2LL2MHXNKCKT2DFC6PIB4CIVRUN5UCYLYHT";
const ALICE: &str = "GCON3IH3UOR5IFRMP7PJTBDMD37YM2HUTV74DJGOPVM7RV5ISGQB5WXE";
const ISSUER: &str = "GDBUFJ32XXRAKTUIKVL3RRNH4DV6RQN6BERXRIQC5BPBN3ZAILYTGXKJ";
const LEDGER: u32 = 6_285_295;
const UNIT: u64 = 10_000_000;
const LIMITS: Limits = Limits {
    depth: 64,
    len: 4096,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capture {
    transaction_signature_payload: String,
    operation_meta_v2: String,
}

fn digest(env: &Env, bytes: &[u8]) -> [u8; 32] {
    env.crypto()
        .sha256(&Bytes::from_slice(env, bytes))
        .to_array()
}

fn symbol(name: &str) -> ScVal {
    ScVal::Symbol(ScSymbol::try_from(name).unwrap())
}

fn field<'a>(value: &'a ScVal, name: &str) -> &'a ScVal {
    let ScVal::Map(Some(map)) = value else {
        panic!("expected map with {name}")
    };
    let key = symbol(name);
    &map.iter()
        .find(|f| f.key == key)
        .expect("missing contract field")
        .val
}

fn bytes(value: &ScVal) -> &[u8] {
    let ScVal::Bytes(value) = value else {
        panic!("expected byte string")
    };
    value.as_slice()
}

fn verify_receipt(env: &Env, seal: &[u8], raw: &[u8]) -> [u8; 32] {
    let journal = PublicJournal::decode(raw).expect("canonical pilot journal");
    let reference: Groth16Fixture = serde_json::from_str(include_str!(
        "../stellar-real-world-zk/fixtures/groth16_approved.json"
    ))
    .unwrap();
    assert_eq!(
        journal.evaluator_image_id,
        decode_digest(&reference.image_id_hex)
    );
    assert_eq!(seal.get(..4), Some(CURRENT_SELECTOR.as_slice()));

    // Only the SDK router setup uses simulated admin authorization.
    let verifier_id = env.register(RiscZeroGroth16Verifier, ());
    let admin = Address::generate(env);
    let router_id = env.register(RiscZeroVerifierRouter, (&admin,));
    let router = RiscZeroVerifierRouterClient::new(env, &router_id);
    let selector = BytesN::from_array(env, &CURRENT_SELECTOR);
    router
        .mock_all_auths()
        .add_verifier(&selector, &verifier_id);
    let image = BytesN::from_array(env, &journal.evaluator_image_id);
    let guard = register_guardrail(env, router_id, image, &journal);
    let client = NeuroChainZkGuardrailClient::new(env, &guard);
    let seal = Bytes::from_slice(env, seal);
    let result = client.verify(&seal, &Bytes::from_slice(env, raw));
    assert_eq!(result.next_step, NextStep::EligibleForSeparateApprovalFlow);
    // Keep a well-formed journal but change the plan under the original seal.
    let mut changed = journal;
    changed.action_plan_hash[0] ^= 1;
    assert_eq!(
        client.try_verify(&seal, &Bytes::from_slice(env, &changed.encode().unwrap())),
        Err(Ok(AttestationError::InvalidAttestation))
    );
    println!("Changed plan under the pilot seal -> blocked (InvalidAttestation)");
    result.action_plan_hash.to_array()
}

fn check_effects(meta: &OperationMetaV2, plan: [u8; 32], network: [u8; 32]) {
    let [event] = meta.events.as_slice() else {
        panic!("expected one transfer event")
    };
    assert_eq!(event.type_, ContractEventType::Contract);
    assert_eq!(event.contract_id.as_ref().unwrap().to_string(), TOKEN);
    let ContractEventBody::V0(body) = &event.body;
    let address = |s: &str| ScVal::Address(s.parse().unwrap());
    assert_eq!(
        body.topics.as_slice(),
        &[
            symbol("transfer"),
            address(GATE),
            address(ALICE),
            ScVal::String(soroban_sdk::xdr::ScString(
                format!("NCPT:{ISSUER}").try_into().unwrap()
            )),
        ]
    );
    assert_eq!(body.data, ScVal::from(5 * i128::from(UNIT)));

    // Read each key's previous and updated versions, skipping interleaved TTLs.
    let mut approvals = Vec::new();
    let mut gate = Vec::new();
    let mut alice = Vec::new();
    for change in meta.changes.iter() {
        let (entry, updated) = match change {
            LedgerEntryChange::State(e) => (e, false),
            LedgerEntryChange::Updated(e) => (e, true),
            _ => panic!("unexpected ledger change in this pilot"),
        };
        if updated {
            assert_eq!(entry.last_modified_ledger_seq, LEDGER);
        }
        match &entry.data {
            LedgerEntryData::ContractData(d) if d.contract.to_string() == GATE => {
                assert_eq!(d.durability, ContractDataDurability::Persistent);
                let ScVal::Vec(Some(key)) = &d.key else {
                    panic!("approval key")
                };
                assert_eq!(key.as_slice(), &[symbol("Approval"), ScVal::U64(1)]);
                assert_eq!(bytes(field(&d.val, "plan_hash")), plan);
                let scope = field(&d.val, "scope");
                assert_eq!(field(scope, "token"), &address(TOKEN));
                assert_eq!(bytes(field(scope, "network_id")), network);
                assert_eq!(field(&d.val, "valid_until"), &ScVal::U32(6_286_004));
                approvals.push((updated, field(&d.val, "used")));
            }
            LedgerEntryData::ContractData(d) if d.contract.to_string() == TOKEN => {
                let ScVal::Vec(Some(key)) = &d.key else {
                    panic!("balance key")
                };
                assert_eq!(key.as_slice(), &[symbol("Balance"), address(GATE)]);
                gate.push((
                    updated,
                    i128::try_from(field(&d.val, "amount").clone()).unwrap(),
                ));
            }
            LedgerEntryData::Trustline(line) => {
                assert_eq!(line.account_id.to_string(), ALICE);
                let TrustLineAsset::CreditAlphanum4(asset) = &line.asset else {
                    panic!("NCPT asset")
                };
                assert_eq!(&asset.asset_code.0, b"NCPT");
                assert_eq!(asset.issuer.to_string(), ISSUER);
                alice.push((updated, line.balance));
            }
            LedgerEntryData::Ttl(_) => (),
            _ => panic!("unexpected pilot entry"),
        }
    }
    assert_eq!(
        approvals,
        [(false, &ScVal::Bool(false)), (true, &ScVal::Bool(true))]
    );
    assert_eq!(gate, [(false, 120_000_000), (true, 70_000_000)]);
    assert_eq!(alice, [(false, 0), (true, 50_000_000)]);
}

#[test]
fn recorded_transfer_and_approval_share_one_operation() {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    let capture: Capture = serde_json::from_str(include_str!("pilot.json")).unwrap();
    let payload =
        TransactionSignaturePayload::from_xdr_base64(capture.transaction_signature_payload, LIMITS)
            .unwrap();
    let meta = OperationMetaV2::from_xdr_base64(capture.operation_meta_v2, LIMITS).unwrap();
    assert_eq!(
        digest(&env, &payload.to_xdr(LIMITS).unwrap()),
        decode_digest(TX)
    );
    assert_eq!(
        digest(&env, &meta.to_xdr(LIMITS).unwrap()),
        decode_digest(META)
    );
    let network = digest(&env, b"Test SDF Network ; September 2015");
    assert_eq!(payload.network_id.0, network);
    let TransactionSignaturePayloadTaggedTransaction::Tx(tx) = payload.tagged_transaction else {
        panic!("plain transaction")
    };
    assert_eq!(tx.source_account.to_string(), ALICE);
    let [op] = tx.operations.as_slice() else {
        panic!("exactly one operation")
    };
    assert!(op.source_account.is_none());
    let OperationBody::InvokeHostFunction(host) = &op.body else {
        panic!("contract call")
    };
    let HostFunction::InvokeContract(call) = &host.host_function else {
        panic!("invoke contract")
    };
    assert_eq!(call.contract_address.to_string(), GATE);
    assert_eq!(
        call.function_name,
        ScSymbol::try_from("purchase_credits").unwrap()
    );
    let [ScVal::U64(1), ScVal::Address(token), ScVal::U64(amount), ScVal::Address(to), seal, journal] =
        call.args.as_slice()
    else {
        panic!("unexpected call arguments")
    };
    assert_eq!(to.to_string(), ALICE);
    assert_eq!(token.to_string(), TOKEN);
    assert_eq!(*amount, 5 * UNIT);
    let plan = TypedActionPlan {
        schema_version: 1,
        intent_label: "ContractInvoke",
        action_kind: "soroban_contract_invoke",
        contract_id: GATE,
        function: "purchase_credits",
        args: &[
            TypedArg {
                name: "amount",
                value: TypedValue::U64(*amount),
            },
            TypedArg {
                name: "asset",
                value: TypedValue::Symbol("NCPT"),
            },
            TypedArg {
                name: "recipient",
                value: TypedValue::Address(ALICE),
            },
        ],
        intent_confidence_bps: 9800,
    };
    let hash = verify_receipt(&env, bytes(seal), bytes(journal));
    assert_eq!(hash, digest(&env, &plan.canonical_preimage().unwrap()));
    check_effects(&meta, hash, network);
    println!("Testnet capture | ledger {LEDGER} | transaction {TX}");
    println!(
        "Groth16 verified | plan {} | approval #1 used once | 5 NCPT to Alice",
        hex::encode(hash)
    );
}

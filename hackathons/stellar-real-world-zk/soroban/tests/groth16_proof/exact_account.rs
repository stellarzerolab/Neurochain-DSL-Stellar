use neurochain_zk_guardrail_soroban::{NeuroChainZkGuardrailClient, NextStep};
use soroban_sdk::{
    auth::{Context, CustomAccountInterface},
    contract, contracterror, contractimpl, contracttype,
    crypto::Hash,
    symbol_short,
    testutils::{Address as _, EnvTestConfig, Events as _, MockAuth, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    xdr::{self, WriteXdr},
    Address, Bytes, BytesN, Env, IntoVal, TryFromVal, Vec,
};

use super::{
    add_fixture_trustline, decode_digest, decode_hex, transfer_gate::plan_hash, Groth16Fixture,
    AMOUNT, PLAN_CONTRACT, RECIPIENT, UNITS,
};

#[contracttype]
#[derive(Clone)]
struct ExactApproval {
    token: Address,
    recipient: Address,
    amount: i128,
    network: BytesN<32>,
    plan_hash: BytesN<32>,
    valid_until: u32,
    used: bool,
}

#[contracttype]
struct ProofEvidence {
    seal: Bytes,
    journal: Bytes,
}

#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
enum ExactError {
    ApprovalUnavailable = 1,
    CallMismatch = 2,
    ProofRejected = 3,
}

// Test-only, single approval account. The existing proof attests the
// purchase_credits ActionPlan. Owner approval maps that plan to one transfer
// with the same payer, asset, amount and recipient on this host network.
#[contract]
struct ExactAccount;

#[contractimpl]
impl ExactAccount {
    pub fn __constructor(env: Env, owner: Address, verifier: Address) {
        env.storage()
            .instance()
            .set(&symbol_short!("owner"), &owner);
        env.storage()
            .instance()
            .set(&symbol_short!("verifier"), &verifier);
    }

    pub fn approve(
        env: Env,
        token: Address,
        recipient: Address,
        amount: u64,
        valid_until: u32,
    ) -> Result<(), ExactError> {
        let owner: Address = env
            .storage()
            .instance()
            .get(&symbol_short!("owner"))
            .unwrap();
        owner.require_auth();
        let storage = env.storage().persistent();
        let key = symbol_short!("approval");
        if storage.has(&key) || valid_until < env.ledger().sequence() {
            return Err(ExactError::ApprovalUnavailable);
        }
        let approved_hash =
            plan_hash(&env, &token, amount, &recipient).map_err(|_| ExactError::CallMismatch)?;
        storage.set(
            &key,
            &ExactApproval {
                token,
                recipient,
                amount: i128::from(amount),
                network: env.ledger().network_id(),
                plan_hash: approved_hash,
                valid_until,
                used: false,
            },
        );
        Ok(())
    }
}

#[contractimpl]
impl CustomAccountInterface for ExactAccount {
    type Signature = ProofEvidence;
    type Error = ExactError;

    fn __check_auth(
        env: Env,
        _payload: Hash<32>,
        proof: ProofEvidence,
        contexts: Vec<Context>,
    ) -> Result<(), ExactError> {
        let storage = env.storage().persistent();
        let key = symbol_short!("approval");
        let mut approval: ExactApproval =
            storage.get(&key).ok_or(ExactError::ApprovalUnavailable)?;
        if approval.used || env.ledger().sequence() > approval.valid_until {
            return Err(ExactError::ApprovalUnavailable);
        }
        let Some(Context::Contract(call)) = contexts.get(0) else {
            return Err(ExactError::CallMismatch);
        };
        let args = (
            env.current_contract_address(),
            approval.recipient.clone(),
            approval.amount,
        );
        if contexts.len() != 1
            || call.contract != approval.token
            || call.fn_name != symbol_short!("transfer")
            || call.args != args.into_val(&env)
            || env.ledger().network_id() != approval.network
        {
            return Err(ExactError::CallMismatch);
        }
        let verifier: Address = env
            .storage()
            .instance()
            .get(&symbol_short!("verifier"))
            .unwrap();
        let Ok(Ok(evidence)) = NeuroChainZkGuardrailClient::new(&env, &verifier)
            .try_verify(&proof.seal, &proof.journal)
        else {
            return Err(ExactError::ProofRejected);
        };
        if evidence.next_step != NextStep::EligibleForSeparateApprovalFlow
            || evidence.action_plan_hash != approval.plan_hash
        {
            return Err(ExactError::ProofRejected);
        }
        approval.used = true;
        storage.set(&key, &approval);
        Ok(())
    }
}

#[test]
fn direct_token_transfer_checks_proof_and_consumes_owner_approval_atomically() {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    let fixture: Groth16Fixture = serde_json::from_str(include_str!(
        "../../../fixtures/groth16_soroban_transfer.json"
    ))
    .unwrap();
    let journal_raw = decode_hex(&fixture.journal_hex);
    let journal = neurochain_zk_guardrail_contract::PublicJournal::decode(&journal_raw).unwrap();
    let verifier_id = env.register(super::RiscZeroGroth16Verifier, ());
    let router_owner = Address::generate(&env);
    let router_id = env.register(super::RiscZeroVerifierRouter, (&router_owner,));
    super::RiscZeroVerifierRouterClient::new(&env, &router_id)
        .mock_auths(&[MockAuth {
            address: &router_owner,
            invoke: &MockAuthInvoke {
                contract: &router_id,
                fn_name: "add_verifier",
                args: (
                    BytesN::from_array(&env, &super::super::CURRENT_SELECTOR),
                    &verifier_id,
                )
                    .into_val(&env),
                sub_invokes: &[],
            },
        }])
        .add_verifier(
            &BytesN::from_array(&env, &super::super::CURRENT_SELECTOR),
            &verifier_id,
        );
    let guardrail = super::register_guardrail_contract(
        &env,
        super::NeuroChainZkGuardrail,
        router_id,
        BytesN::from_array(&env, &decode_digest(&fixture.image_id_hex)),
        &journal,
    );

    let payer = Address::from_str(&env, PLAN_CONTRACT);
    let recipient = Address::from_str(&env, RECIPIENT);
    let owner = Address::generate(&env);
    let admin = Address::generate(&env);
    let asset = env.register_stellar_asset_contract_v2(admin.clone());
    add_fixture_trustline(&env, &asset, &recipient);
    let token_id = asset.address();
    let account = env.register_at(&payer, ExactAccount, (&owner, &guardrail));
    let account = ExactAccountClient::new(&env, &account);
    let token = TokenClient::new(&env, &token_id);
    let amount = i128::from(AMOUNT);
    let valid_until = env.ledger().sequence() + 10;

    let approval_used = || {
        env.as_contract(&payer, || {
            env.storage()
                .persistent()
                .get::<_, ExactApproval>(&symbol_short!("approval"))
                .map(|approval| approval.used)
        })
    };
    let state = || {
        (
            token.balance(&payer),
            token.balance(&recipient),
            approval_used(),
        )
    };
    let seal = decode_hex(&fixture.seal_hex);
    let mut invalid_seal = seal.clone();
    invalid_seal[10] ^= 1;
    let authorization = |nonce, transfer_amount, seal: &[u8]| {
        // Supply a Soroban address-authorization entry with public proof
        // evidence. No payer mock auth or cryptographic signing is used.
        let args: Vec<soroban_sdk::Val> = (&payer, &recipient, transfer_amount).into_val(&env);
        let evidence = ProofEvidence {
            seal: Bytes::from_slice(&env, seal),
            journal: Bytes::from_slice(&env, &journal_raw),
        };
        let evidence_val: soroban_sdk::Val = evidence.into_val(&env);
        xdr::SorobanAuthorizationEntry {
            credentials: xdr::SorobanCredentials::Address(xdr::SorobanAddressCredentials {
                address: (&payer).into(),
                nonce,
                signature_expiration_ledger: valid_until,
                signature: xdr::ScVal::try_from_val(&env, &evidence_val).unwrap(),
            }),
            root_invocation: MockAuthInvoke {
                contract: &token_id,
                fn_name: "transfer",
                args,
                sub_invokes: &[],
            }
            .into(),
        }
    };
    let transfer = |nonce, transfer_amount, seal: &[u8]| {
        token
            .set_auths(&[authorization(nonce, transfer_amount, seal)])
            .try_transfer(&payer, &recipient, &transfer_amount)
    };

    assert!(transfer(1, amount, &seal).is_err());
    assert_eq!(state(), (0, 0, None));
    assert!(account
        .try_approve(&token_id, &recipient, &AMOUNT, &valid_until)
        .is_err());
    account
        .mock_auths(&[MockAuth {
            address: &owner,
            invoke: &MockAuthInvoke {
                contract: &payer,
                fn_name: "approve",
                args: (&token_id, &recipient, AMOUNT, valid_until).into_val(&env),
                sub_invokes: &[],
            },
        }])
        .approve(&token_id, &recipient, &AMOUNT, &valid_until);

    // The pinned Stellar Asset Contract returns BalanceError (10) after
    // require_auth. The host rolls back the used marker with that failure.
    assert_eq!(
        transfer(2, amount, &seal),
        Err(Ok(soroban_sdk::Error::from_contract_error(10)))
    );
    assert_eq!(state(), (0, 0, Some(false)));
    let funded = 12 * i128::from(UNITS);
    StellarAssetClient::new(&env, &token_id)
        .mock_auths(&[MockAuth {
            address: &admin,
            invoke: &MockAuthInvoke {
                contract: &token_id,
                fn_name: "mint",
                args: (&payer, funded).into_val(&env),
                sub_invokes: &[],
            },
        }])
        .mint(&payer, &funded);

    assert!(transfer(3, amount + 1, &seal).is_err());
    assert!(transfer(4, amount, &invalid_seal).is_err());
    assert_eq!(state(), (funded, 0, Some(false)));
    let before = env.events().all().events().len();
    assert_eq!(transfer(5, amount, &seal), Ok(Ok(())));
    let events = env.events().all();
    let transfer_events = &events.events()[before..];
    assert!(!transfer_events.is_empty());
    assert_eq!(state(), (funded - amount, amount, Some(true)));
    assert!(transfer(6, amount, &seal).is_err());
    assert_eq!(state(), (funded - amount, amount, Some(true)));

    // The Node probe takes the actual successful auth and contract events
    // from this host. Fee and ledger responses are supplied separately.
    let diagnostic_events: std::vec::Vec<_> = transfer_events
        .iter()
        .map(|event| {
            xdr::DiagnosticEvent {
                in_successful_contract_call: true,
                event: event.clone(),
            }
            .to_xdr_base64(xdr::Limits::none())
            .unwrap()
        })
        .collect();
    let metadata = serde_json::json!({
        "auth": authorization(5, amount, &seal).to_xdr_base64(xdr::Limits::none()).unwrap(),
        "events": diagnostic_events,
        "ledger": env.ledger().sequence(),
    });
    println!("OFFLINE_EXACT_HOST {metadata}");
}

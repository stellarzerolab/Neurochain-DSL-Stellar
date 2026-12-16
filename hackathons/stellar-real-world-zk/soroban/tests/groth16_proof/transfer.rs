use std::rc::Rc;

use super::{decode_digest, decode_hex, register_guardrail, Groth16Fixture};
use groth16_verifier::{RiscZeroGroth16Verifier, RiscZeroGroth16VerifierClient};
use neurochain_zk_guardrail_contract::{PublicJournal, TypedActionPlan, TypedArg, TypedValue};
use neurochain_zk_guardrail_soroban::{NeuroChainZkGuardrailClient, NextStep};
use risc0_router::{RiscZeroVerifierRouter, RiscZeroVerifierRouterClient};
use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype,
    testutils::{
        storage::Persistent as _, Address as _, EnvTestConfig, Ledger as _, MockAuth,
        MockAuthInvoke, StellarAssetContract,
    },
    token::{StellarAssetClient, TokenClient},
    xdr, Address, Bytes, BytesN, Env, Error, IntoVal,
};

const PLAN_CONTRACT: &str = "CDLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJLZ2P";
const RECIPIENT: &str = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
const UNITS: u64 = 10_000_000;
const AMOUNT: u64 = 5 * UNITS;

#[contracttype]
#[derive(Clone)]
struct Config {
    owner: Address,
    token: Address,
    verifier: Address,
}

#[contracttype]
#[derive(Clone)]
struct TransferScope {
    token: Address,
    network_id: BytesN<32>,
}

impl TransferScope {
    fn check(&self, env: &Env, configured_token: &Address) -> Result<(), GateError> {
        if self.token != *configured_token {
            return Err(GateError::TokenMismatch);
        }
        if self.network_id != env.ledger().network_id() {
            return Err(GateError::NetworkMismatch);
        }
        Ok(())
    }
}

#[contracttype]
#[derive(Clone)]
struct Approval {
    scope: TransferScope,
    plan_hash: BytesN<32>,
    valid_until: u32,
    used: bool,
}

#[contracttype]
enum Key {
    Config,
    Approval(u64),
}

#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
enum GateError {
    InvalidPlan = 1,
    ApprovalExists = 2,
    ApprovalUnavailable = 3,
    ApprovalUsed = 4,
    EvidenceRejected = 5,
    PlanMismatch = 6,
    TokenTransferFailed = 7,
    TokenMismatch = 8,
    NetworkMismatch = 9,
}

// Test-only adapter for a purchase_credits ActionPlan. This contract holds
// the local tokens and has a fixed token and verifier for its lifetime.
#[contract]
struct LocalTransferGate;

#[contractimpl]
impl LocalTransferGate {
    pub fn __constructor(env: Env, owner: Address, token: Address, verifier: Address) {
        env.storage().instance().set(
            &Key::Config,
            &Config {
                owner,
                token,
                verifier,
            },
        );
    }

    pub fn approve(
        env: Env,
        operation: u64,
        scope: TransferScope,
        amount: u64,
        recipient: Address,
        valid_until: u32,
    ) -> Result<(), GateError> {
        let config: Config = env.storage().instance().get(&Key::Config).unwrap();
        config.owner.require_auth();
        scope.check(&env, &config.token)?;
        let ttl = env.storage().max_ttl();
        let now = env.ledger().sequence();
        if valid_until < now || valid_until > now.saturating_add(ttl) {
            return Err(GateError::ApprovalUnavailable);
        }
        let storage = env.storage().persistent();
        let key = Key::Approval(operation);
        if storage.has(&key) {
            return Err(GateError::ApprovalExists);
        }
        let approval = Approval {
            scope,
            plan_hash: plan_hash(&env, &config.token, amount, &recipient)?,
            valid_until,
            used: false,
        };
        storage.set(&key, &approval);
        storage.extend_ttl(&key, ttl, ttl);
        Ok(())
    }

    pub fn purchase_credits(
        env: Env,
        operation: u64,
        token: Address,
        amount: u64,
        recipient: Address,
        seal: Bytes,
        journal: Bytes,
    ) -> Result<(), GateError> {
        let storage = env.storage().persistent();
        let key = Key::Approval(operation);
        let mut approval: Approval = storage.get(&key).ok_or(GateError::ApprovalUnavailable)?;
        if approval.used {
            return Err(GateError::ApprovalUsed);
        }
        if env.ledger().sequence() > approval.valid_until {
            return Err(GateError::ApprovalUnavailable);
        }
        let config: Config = env.storage().instance().get(&Key::Config).unwrap();
        // The v1 proof binds the gate and asset symbol. The owner's separate
        // approval pins the actual asset contract and the host network.
        approval.scope.check(&env, &config.token)?;
        if token != approval.scope.token {
            return Err(GateError::TokenMismatch);
        }
        let plan_hash = plan_hash(&env, &config.token, amount, &recipient)?;
        if approval.plan_hash != plan_hash {
            return Err(GateError::PlanMismatch);
        }
        let verifier = NeuroChainZkGuardrailClient::new(&env, &config.verifier);
        let Ok(Ok(evidence)) = verifier.try_verify(&seal, &journal) else {
            return Err(GateError::EvidenceRejected);
        };
        if evidence.next_step != NextStep::EligibleForSeparateApprovalFlow {
            return Err(GateError::EvidenceRejected);
        }
        if evidence.action_plan_hash != plan_hash {
            return Err(GateError::PlanMismatch);
        }

        // The Soroban host must roll back this write if the token call fails.
        approval.used = true;
        storage.set(&key, &approval);
        match TokenClient::new(&env, &config.token).try_transfer(
            &env.current_contract_address(),
            &recipient,
            &i128::from(amount),
        ) {
            Ok(Ok(())) => Ok(()),
            _ => Err(GateError::TokenTransferFailed),
        }
    }

    pub fn approval_used(env: Env, operation: u64) -> Option<bool> {
        env.storage()
            .persistent()
            .get::<_, Approval>(&Key::Approval(operation))
            .map(|approval| approval.used)
    }
}

fn plan_hash(
    env: &Env,
    token: &Address,
    amount: u64,
    recipient: &Address,
) -> Result<BytesN<32>, GateError> {
    if amount == 0 {
        return Err(GateError::InvalidPlan);
    }
    let contract = env.current_contract_address().to_string();
    let recipient = recipient.to_string();
    let asset = TokenClient::new(env, token).symbol();
    let mut contract_bytes = [0; 56];
    let mut recipient_bytes = [0; 56];
    if contract.len() != 56 || recipient.len() != 56 {
        return Err(GateError::InvalidPlan);
    }
    let mut asset_bytes = vec![0; asset.len() as usize];
    contract.copy_into_slice(&mut contract_bytes);
    recipient.copy_into_slice(&mut recipient_bytes);
    asset.copy_into_slice(&mut asset_bytes);
    let plan = TypedActionPlan {
        schema_version: 1,
        intent_label: "ContractInvoke",
        action_kind: "soroban_contract_invoke",
        contract_id: std::str::from_utf8(&contract_bytes).map_err(|_| GateError::InvalidPlan)?,
        function: "purchase_credits",
        args: &[
            TypedArg {
                name: "amount",
                value: TypedValue::U64(amount),
            },
            TypedArg {
                name: "asset",
                value: TypedValue::Symbol(
                    std::str::from_utf8(&asset_bytes).map_err(|_| GateError::InvalidPlan)?,
                ),
            },
            TypedArg {
                name: "recipient",
                value: TypedValue::Address(
                    std::str::from_utf8(&recipient_bytes).map_err(|_| GateError::InvalidPlan)?,
                ),
            },
        ],
        intent_confidence_bps: 9800,
    };
    let preimage = plan
        .canonical_preimage()
        .map_err(|_| GateError::InvalidPlan)?;
    Ok(env
        .crypto()
        .sha256(&Bytes::from_slice(env, &preimage))
        .into())
}

fn add_fixture_trustline(env: &Env, token: &StellarAssetContract, recipient: &Address) {
    let xdr::ScAddress::Account(account_id) = recipient.into() else {
        panic!("the proof fixture uses a classic recipient address");
    };
    let xdr::Asset::CreditAlphanum4(asset) = token.asset() else {
        panic!("the SDK fixture token uses a four-letter asset code");
    };
    let asset = xdr::TrustLineAsset::CreditAlphanum4(asset);
    let key = xdr::LedgerKey::Trustline(xdr::LedgerKeyTrustLine {
        account_id: account_id.clone(),
        asset: asset.clone(),
    });
    let entry = xdr::LedgerEntry {
        last_modified_ledger_seq: env.ledger().sequence(),
        data: xdr::LedgerEntryData::Trustline(xdr::TrustLineEntry {
            account_id,
            asset,
            balance: 0,
            limit: i64::MAX,
            flags: xdr::TrustLineFlags::AuthorizedFlag as u32,
            ext: xdr::TrustLineEntryExt::V0,
        }),
        ext: xdr::LedgerEntryExt::V0,
    };
    env.host()
        .add_ledger_entry(&Rc::new(key), &Rc::new(entry), None)
        .expect("seed a local recipient trustline");
}

// A restart while the approval is still valid must reject a second transfer
// because the operation was spent, even before its expiry can block the call.
fn assert_replay_blocked_after_restart(source: &Env, operation: u64, seal: &[u8], journal: &[u8]) {
    let mut env = Env::from_ledger_snapshot(source.to_ledger_snapshot());
    env.set_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    let gate_id = Address::from_str(&env, PLAN_CONTRACT);
    let recipient = Address::from_str(&env, RECIPIENT);
    // Snapshots contain ledger entries. Reattach the native test contract
    // with its saved config, without creating or editing any approval.
    let config: Config = env.as_contract(&gate_id, || {
        let approval: Approval = env
            .storage()
            .persistent()
            .get(&Key::Approval(operation))
            .unwrap();
        assert!(env.ledger().sequence() <= approval.valid_until);
        assert!(approval.used);
        env.storage().instance().get(&Key::Config).unwrap()
    });
    env.register_at(
        &gate_id,
        LocalTransferGate,
        (&config.owner, &config.token, &config.verifier),
    );
    let gate = LocalTransferGateClient::new(&env, &gate_id);
    let token = TokenClient::new(&env, &config.token);
    assert_eq!(
        gate.try_purchase_credits(
            &operation,
            &config.token,
            &AMOUNT,
            &recipient,
            &Bytes::from_slice(&env, seal),
            &Bytes::from_slice(&env, journal),
        ),
        Err(Ok(GateError::ApprovalUsed))
    );
    assert_eq!(gate.approval_used(&operation), Some(true));
    assert_eq!(token.balance(&gate_id), 7 * i128::from(UNITS));
    assert_eq!(token.balance(&recipient), i128::from(AMOUNT));
}

#[test]
fn exact_owner_approval_transfers_once_and_rolls_back_on_token_failure() {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    let fixture: Groth16Fixture = serde_json::from_str(include_str!(
        "../../../fixtures/groth16_soroban_transfer.json"
    ))
    .expect("public offline transfer proof fixture");
    assert_eq!(fixture.schema_version, 1);
    let raw_journal = decode_hex(&fixture.journal_hex);
    let journal = PublicJournal::decode(&raw_journal).unwrap();
    let raw_seal = decode_hex(&fixture.seal_hex);
    assert_eq!(raw_seal.len(), 260);
    assert_eq!(raw_seal[..4], super::CURRENT_SELECTOR);
    let seal = Bytes::from_slice(&env, &raw_seal);
    let journal_bytes = Bytes::from_slice(&env, &raw_journal);
    assert_eq!(
        env.crypto().sha256(&journal_bytes).to_array(),
        decode_digest(&fixture.journal_digest_hex)
    );
    let existing: Groth16Fixture =
        serde_json::from_str(include_str!("../../../fixtures/groth16_approved.json"))
            .expect("public baseline proof fixture");
    assert_eq!(fixture.image_id_hex, existing.image_id_hex);
    let image_id = BytesN::from_array(&env, &decode_digest(&existing.image_id_hex));
    let verifier_id = env.register(RiscZeroGroth16Verifier, ());
    let selector = RiscZeroGroth16VerifierClient::new(&env, &verifier_id).selector();
    assert_eq!(selector.to_array(), super::CURRENT_SELECTOR);
    let router_owner = Address::generate(&env);
    let router_id = env.register(RiscZeroVerifierRouter, (&router_owner,));
    let router = RiscZeroVerifierRouterClient::new(&env, &router_id);
    let guardrail = register_guardrail(&env, router_id.clone(), image_id, &journal);

    let owner = Address::generate(&env);
    let admin = Address::generate(&env);
    let token = env.register_stellar_asset_contract_v2(admin.clone());
    let token_id = token.address();
    let other_token = env.register_stellar_asset_contract_v2(admin.clone());
    let other_token_id = other_token.address();
    let recipient = Address::from_str(&env, RECIPIENT);
    let other_recipient = Address::generate(&env);
    add_fixture_trustline(&env, &token, &recipient);
    add_fixture_trustline(&env, &other_token, &recipient);
    let gate_id = Address::from_str(&env, PLAN_CONTRACT);
    env.register_at(&gate_id, LocalTransferGate, (&owner, &token_id, &guardrail));
    let gate = LocalTransferGateClient::new(&env, &gate_id);
    let token = TokenClient::new(&env, &token_id);
    let other_token = TokenClient::new(&env, &other_token_id);
    assert_eq!(token.decimals(), 7);
    assert_eq!(token.symbol(), soroban_sdk::String::from_str(&env, "aaa"));
    assert_ne!(token_id, other_token_id);
    assert_eq!(token.symbol(), other_token.symbol());
    assert_eq!(token.decimals(), other_token.decimals());
    let scope = TransferScope {
        token: token_id.clone(),
        network_id: env.ledger().network_id(),
    };

    let state = |operation| {
        (
            token.balance(&gate_id),
            token.balance(&recipient),
            token.balance(&other_recipient),
            gate.approval_used(&operation),
        )
    };
    let other_balances = || {
        (
            other_token.balance(&gate_id),
            other_token.balance(&recipient),
        )
    };
    let mint = |asset: &Address, amount: i128| {
        StellarAssetClient::new(&env, asset)
            .mock_auths(&[MockAuth {
                address: &admin,
                invoke: &MockAuthInvoke {
                    contract: asset,
                    fn_name: "mint",
                    args: (&gate_id, amount).into_val(&env),
                    sub_invokes: &[],
                },
            }])
            .mint(&gate_id, &amount);
    };
    let execute = |operation, amount, recipient| {
        gate.try_purchase_credits(
            &operation,
            &token_id,
            &amount,
            recipient,
            &seal,
            &journal_bytes,
        )
    };
    let operation = 1;
    let valid_until = env.ledger().sequence() + 10;
    let approve = |operation, scope: &TransferScope, amount, valid_until| {
        gate.mock_auths(&[MockAuth {
            address: &owner,
            invoke: &MockAuthInvoke {
                contract: &gate_id,
                fn_name: "approve",
                args: (operation, scope, amount, &recipient, valid_until).into_val(&env),
                sub_invokes: &[],
            },
        }])
        .try_approve(&operation, scope, &amount, &recipient, &valid_until)
    };
    assert!(matches!(
        gate.try_approve(&operation, &scope, &AMOUNT, &recipient, &valid_until),
        Err(Err(_))
    ));
    assert_eq!(
        execute(operation, AMOUNT, &recipient),
        Err(Ok(GateError::ApprovalUnavailable))
    );
    assert_eq!(state(operation), (0, 0, 0, None));
    println!("Offline Soroban SDK | Buy credits for Alice with 5 test tokens");
    println!("Proof supplied without owner approval -> blocked (ApprovalUnavailable)");
    let wrong_token = TransferScope {
        token: other_token_id.clone(),
        ..scope.clone()
    };
    assert_eq!(
        approve(operation, &wrong_token, AMOUNT, valid_until),
        Err(Ok(GateError::TokenMismatch))
    );
    let mut other_network = scope.network_id.to_array();
    other_network[0] ^= 1;
    let wrong_network = TransferScope {
        network_id: BytesN::from_array(&env, &other_network),
        ..scope.clone()
    };
    assert_eq!(
        approve(operation, &wrong_network, AMOUNT, valid_until),
        Err(Ok(GateError::NetworkMismatch))
    );
    assert_eq!(gate.approval_used(&operation), None);
    assert_eq!(approve(operation, &scope, AMOUNT, valid_until), Ok(Ok(())));

    let wrong_amount = AMOUNT + UNITS;
    let other_operation = 2;
    let unit = i128::from(UNITS);
    mint(&token_id, 4 * unit);
    assert_eq!(
        execute(operation, AMOUNT, &recipient),
        Err(Ok(GateError::EvidenceRejected))
    );
    assert_eq!(state(operation), (4 * unit, 0, 0, Some(false)));
    println!("No verifier route for the proof -> blocked, approval still unused");

    router
        .mock_auths(&[MockAuth {
            address: &router_owner,
            invoke: &MockAuthInvoke {
                contract: &router_id,
                fn_name: "add_verifier",
                args: (&selector, &verifier_id).into_val(&env),
                sub_invokes: &[],
            },
        }])
        .add_verifier(&selector, &verifier_id);
    assert_eq!(router.get_verifier_by_selector(&selector), verifier_id);

    assert_eq!(
        execute(operation, AMOUNT, &recipient),
        Err(Ok(GateError::TokenTransferFailed))
    );
    assert_eq!(state(operation), (4 * unit, 0, 0, Some(false)));
    println!("Only 4 tokens available -> transfer failed, approval still unused");

    mint(&token_id, 8 * unit);
    mint(&other_token_id, 12 * unit);
    let before = state(operation);
    assert_eq!(before, (12 * unit, 0, 0, Some(false)));
    assert_eq!(other_balances(), (12 * unit, 0));
    // Both assets are funded and have an Alice trustline. Only the contract
    // address differs between the proposed call and the authorized call.
    assert_eq!(
        gate.try_purchase_credits(
            &operation,
            &other_token_id,
            &AMOUNT,
            &recipient,
            &seal,
            &journal_bytes,
        ),
        Err(Ok(GateError::TokenMismatch))
    );
    assert_eq!(state(operation), before);
    assert_eq!(other_balances(), (12 * unit, 0));
    println!("Same symbol, different token contract -> blocked (TokenMismatch)");

    env.ledger().set_network_id(other_network);
    assert_eq!(
        execute(operation, AMOUNT, &recipient),
        Err(Ok(GateError::NetworkMismatch))
    );
    env.ledger().set_network_id(scope.network_id.to_array());
    assert_eq!(state(operation), before);
    assert_eq!(other_balances(), (12 * unit, 0));
    println!("Same call on another network -> blocked (NetworkMismatch)");

    assert_eq!(
        approve(other_operation, &scope, wrong_amount, valid_until),
        Ok(Ok(()))
    );
    assert_eq!(
        execute(other_operation, wrong_amount, &recipient),
        Err(Ok(GateError::PlanMismatch))
    );
    assert_eq!(state(other_operation), before);
    println!("Separate approval for 6 with proof for 5 -> blocked (PlanMismatch)");

    assert_eq!(
        execute(operation, wrong_amount, &recipient),
        Err(Ok(GateError::PlanMismatch))
    );
    assert_eq!(state(operation), before);
    println!("Change 5 to 6 -> blocked (PlanMismatch)");
    assert_eq!(
        execute(operation, AMOUNT, &other_recipient),
        Err(Ok(GateError::PlanMismatch))
    );
    assert_eq!(state(operation), before);
    println!("Change Alice to Bob -> blocked (PlanMismatch)");
    assert_eq!(
        token.try_transfer(&gate_id, &recipient, &i128::from(AMOUNT)),
        Err(Ok(Error::from_type_and_code(
            xdr::ScErrorType::Context,
            xdr::ScErrorCode::InvalidAction,
        )))
    );
    assert_eq!(state(operation), before);
    println!("Direct transfer without gate authorization -> blocked");
    assert_eq!(execute(operation, AMOUNT, &recipient), Ok(Ok(())));
    let after = state(operation);
    assert_eq!(after, (7 * unit, 5 * unit, 0, Some(true)));
    assert_eq!(other_balances(), (12 * unit, 0));
    println!("Matching Groth16 proof and owner approval -> transferred 5 to Alice once");
    assert_eq!(
        execute(operation, AMOUNT, &recipient),
        Err(Ok(GateError::ApprovalUsed))
    );
    assert_eq!(
        approve(operation, &scope, AMOUNT, valid_until),
        Err(Ok(GateError::ApprovalExists))
    );
    assert_eq!(state(operation), after);
    println!("Reuse approval -> blocked (ApprovalUsed)");
    let attestation = NeuroChainZkGuardrailClient::new(&env, &guardrail);
    assert!(!attestation.is_consumed(&BytesN::from_array(&env, &journal.audit_nullifier)));

    assert_replay_blocked_after_restart(&env, operation, &raw_seal, &raw_journal);
    println!("Reload ledger before approval expiry -> blocked (ApprovalUsed)");

    let expiring_operation = 3;
    assert_eq!(
        approve(expiring_operation, &scope, AMOUNT, valid_until),
        Ok(Ok(()))
    );
    let live_until = env.ledger().sequence()
        + env.as_contract(&gate_id, || {
            env.storage()
                .persistent()
                .get_ttl(&Key::Approval(operation))
        });
    assert!(live_until > valid_until);
    env.ledger().set_sequence_number(valid_until + 1);
    assert_eq!(
        execute(expiring_operation, AMOUNT, &recipient),
        Err(Ok(GateError::ApprovalUnavailable))
    );
    assert_eq!(gate.approval_used(&expiring_operation), Some(false));
    assert_eq!(state(operation), after);
    println!("Expired unused approval -> blocked (ApprovalUnavailable)");

    // Advance past the persistent entry's actual TTL. The SDK host restores
    // it on access. A fresh validity window cannot reopen this operation.
    env.ledger().set_sequence_number(live_until + 1);
    assert_eq!(gate.approval_used(&operation), Some(true));
    let restored_ttl = env.as_contract(&gate_id, || {
        env.storage()
            .persistent()
            .get_ttl(&Key::Approval(operation))
    });
    assert!(restored_ttl > 0);
    assert_eq!(
        execute(operation, AMOUNT, &recipient),
        Err(Ok(GateError::ApprovalUsed))
    );
    assert_eq!(
        approve(operation, &scope, AMOUNT, env.ledger().sequence() + 10),
        Err(Ok(GateError::ApprovalExists))
    );
    assert_eq!(state(operation), after);
    assert_eq!(other_balances(), (12 * unit, 0));
    println!("After SDK restoration -> replay and reapproval blocked");
    println!(
        "Balances | gate {} -> {} | Alice {} -> {} | Bob {} -> {}",
        before.0 / unit,
        after.0 / unit,
        before.1 / unit,
        after.1 / unit,
        before.2 / unit,
        after.2 / unit
    );
}

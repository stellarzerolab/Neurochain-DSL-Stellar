#![cfg_attr(target_family = "wasm", no_std)]

extern crate alloc;

use alloc::vec;
use neurochain_zk_guardrail_contract::{TypedActionPlan, TypedArg, TypedValue};
use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, token::TokenClient, Address, Bytes,
    BytesN, Env,
};

#[cfg(not(target_family = "wasm"))]
use neurochain_zk_guardrail_soroban::{NeuroChainZkGuardrailClient, NextStep};

#[cfg(target_family = "wasm")]
mod attestation {
    soroban_sdk::contractimport!(file = "neurochain_zk_guardrail_soroban.wasm");
}

#[cfg(target_family = "wasm")]
use attestation::{Client as NeuroChainZkGuardrailClient, NextStep};

#[contracttype]
#[derive(Clone)]
pub(crate) struct Config {
    pub(crate) owner: Address,
    pub(crate) token: Address,
    pub(crate) verifier: Address,
}

#[contracttype(export = true)]
#[derive(Clone)]
pub(crate) struct TransferScope {
    pub(crate) token: Address,
    pub(crate) network_id: BytesN<32>,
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
pub(crate) struct Approval {
    scope: TransferScope,
    plan_hash: BytesN<32>,
    pub(crate) valid_until: u32,
    pub(crate) used: bool,
}

#[contracttype]
pub(crate) enum Key {
    Config,
    Approval(u64),
}

#[contracterror(export = true)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub(crate) enum GateError {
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

// Isolated pilot gate for a purchase_credits ActionPlan. The token and
// verifier remain fixed for the lifetime of this instance.
#[contract]
pub(crate) struct LocalTransferGate;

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

pub(super) fn plan_hash(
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
        contract_id: core::str::from_utf8(&contract_bytes).map_err(|_| GateError::InvalidPlan)?,
        function: "purchase_credits",
        args: &[
            TypedArg {
                name: "amount",
                value: TypedValue::U64(amount),
            },
            TypedArg {
                name: "asset",
                value: TypedValue::Symbol(
                    core::str::from_utf8(&asset_bytes).map_err(|_| GateError::InvalidPlan)?,
                ),
            },
            TypedArg {
                name: "recipient",
                value: TypedValue::Address(
                    core::str::from_utf8(&recipient_bytes).map_err(|_| GateError::InvalidPlan)?,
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

#![cfg_attr(target_family = "wasm", no_std)]

use soroban_sdk::{
    auth::{Context, CustomAccountInterface},
    contract, contracterror, contractimpl, contracttype,
    crypto::Hash,
    symbol_short, Address, Bytes, BytesN, Env, IntoVal, Vec,
};

#[cfg(target_family = "wasm")]
#[path = "transfer_plan.rs"]
mod transfer_plan;

#[cfg(not(target_family = "wasm"))]
use super::super::transfer_plan::plan_hash;
#[cfg(target_family = "wasm")]
use transfer_plan::plan_hash;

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
pub(crate) struct ExactApproval {
    token: Address,
    recipient: Address,
    amount: i128,
    network: BytesN<32>,
    plan_hash: BytesN<32>,
    valid_until: u32,
    pub(crate) used: bool,
}

#[contracttype(export = true)]
pub(crate) struct ProofEvidence {
    pub(crate) seal: Bytes,
    pub(crate) journal: Bytes,
}

#[contracterror(export = true)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub(crate) enum ExactError {
    ApprovalUnavailable = 1,
    CallMismatch = 2,
    ProofRejected = 3,
}

// Test-only, single approval account. The existing proof attests the
// purchase_credits ActionPlan. Owner approval maps that plan to one transfer
// with the same payer, asset, amount and recipient on this host network.
#[contract]
pub(crate) struct ExactAccount;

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
            plan_hash(&env, &token, amount, &recipient).ok_or(ExactError::CallMismatch)?;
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

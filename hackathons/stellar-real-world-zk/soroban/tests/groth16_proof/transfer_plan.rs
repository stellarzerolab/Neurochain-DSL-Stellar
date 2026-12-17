extern crate alloc;

use alloc::vec;
use neurochain_zk_guardrail_contract::{TypedActionPlan, TypedArg, TypedValue};
use soroban_sdk::{token::TokenClient, Address, Bytes, BytesN, Env};

pub(super) fn plan_hash(
    env: &Env,
    token: &Address,
    amount: u64,
    recipient: &Address,
) -> Option<BytesN<32>> {
    if amount == 0 {
        return None;
    }
    let contract = env.current_contract_address().to_string();
    let recipient = recipient.to_string();
    let asset = TokenClient::new(env, token).symbol();
    let mut contract_bytes = [0; 56];
    let mut recipient_bytes = [0; 56];
    if contract.len() != 56 || recipient.len() != 56 {
        return None;
    }
    let mut asset_bytes = vec![0; asset.len() as usize];
    contract.copy_into_slice(&mut contract_bytes);
    recipient.copy_into_slice(&mut recipient_bytes);
    asset.copy_into_slice(&mut asset_bytes);
    let plan = TypedActionPlan {
        schema_version: 1,
        intent_label: "ContractInvoke",
        action_kind: "soroban_contract_invoke",
        contract_id: core::str::from_utf8(&contract_bytes).ok()?,
        function: "purchase_credits",
        args: &[
            TypedArg {
                name: "amount",
                value: TypedValue::U64(amount),
            },
            TypedArg {
                name: "asset",
                value: TypedValue::Symbol(core::str::from_utf8(&asset_bytes).ok()?),
            },
            TypedArg {
                name: "recipient",
                value: TypedValue::Address(core::str::from_utf8(&recipient_bytes).ok()?),
            },
        ],
        intent_confidence_bps: 9800,
    };
    let preimage = plan.canonical_preimage().ok()?;
    Some(
        env.crypto()
            .sha256(&Bytes::from_slice(env, &preimage))
            .into(),
    )
}

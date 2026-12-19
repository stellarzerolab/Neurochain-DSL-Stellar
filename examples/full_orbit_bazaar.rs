//! Offline Full Orbit demo process. The parent owns a temporary settlement
//! journal and supplies its decision over private process pipes.
use std::io::{self, Write};

use neurochain::{
    action_plan_binding::canonical_action_plan_hash,
    actions::{Action, ActionPlan},
    intent_stellar::{build_action_plan, IntentDecision, IntentStellarLabel},
    product_local_reference_path::run_product_local_reference_path,
    x402_bazaar::{BazaarCatalog, BazaarCatalogCandidate, BazaarCatalogKey, BazaarResourceInput},
    x402_bazaar_mcp::execute_bazaar_mcp_search,
    x402_bazaar_paid_call::{
        execute_bazaar_mcp_paid_call, BazaarPaidCallAccessDecision, BazaarPaidCallAccessGate,
        BazaarPaidCallBinding, BazaarSettlementAccessGate,
    },
    x402_local_reference_path::{
        X402LocalAccessState, X402LocalAccessStatePort, X402LocalEvaluationPort,
        X402LocalReferencePathRequest,
    },
    x402_service_boundary::{X402ServiceEvaluationRequest, X402ServiceEvaluationResponse},
    zk_attestation::{inspect_zk_attestation, ZkAttestationViewRequest, ZkProofArtifact},
};
use neurochain_zk_guardrail_contract::{
    evaluate, GuardrailDecision, PrivatePolicy, PublicJournal, TypedActionPlan, TypedArg,
    TypedValue,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const PAYER: &str = "CDLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJLZ2P";
const ALICE: &str = "GCAL4PIFKWOIFO6YT4T7TSSES7SJCWV7HN7XAUTNFFSGQK74RFUSAJBX";
const RESOURCE: &str = "https://offline.invalid/credits";
const OTHER_RESOURCE: &str = "https://offline.invalid/other-credits";
const PROOF: &str =
    include_str!("../hackathons/stellar-real-world-zk/fixtures/groth16_soroban_transfer.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DemoInput {
    payer: String,
    asset: String,
    asset_symbol: String,
    amount: String,
    pay_to: String,
    network: String,
    other_resource: bool,
}

struct Prepared {
    catalog: BazaarCatalog,
    request: X402LocalReferencePathRequest,
    evaluation: X402ServiceEvaluationResponse,
    zk: ZkAttestationViewRequest,
    public: Value,
}

#[derive(Default)]
struct CaptureBinding(Option<BazaarPaidCallBinding>);

impl BazaarPaidCallAccessGate for CaptureBinding {
    fn consume_settled_access(
        &mut self,
        binding: &BazaarPaidCallBinding,
    ) -> BazaarPaidCallAccessDecision {
        self.0 = Some(binding.clone());
        BazaarPaidCallAccessDecision::PaymentRequired
    }
}

struct ConfirmedFixtureAccess;

impl X402LocalAccessStatePort for ConfirmedFixtureAccess {
    fn inspect_access(&self, _: &BazaarCatalogKey) -> X402LocalAccessState {
        // The parent owns the simulated settlement observation. The actual
        // journal result is still required by the exact capability gate.
        X402LocalAccessState::SettledAccessReady
    }
}

struct CheckedEvaluation {
    request: X402ServiceEvaluationRequest,
    response: X402ServiceEvaluationResponse,
}

impl X402LocalEvaluationPort for CheckedEvaluation {
    fn plan_and_evaluate(
        &mut self,
        request: &X402ServiceEvaluationRequest,
    ) -> Result<X402ServiceEvaluationResponse, String> {
        if request != &self.request {
            return Err("evaluation request changed".into());
        }
        Ok(self.response.clone())
    }
}

fn prepare(input: DemoInput) -> anyhow::Result<Prepared> {
    use anyhow::ensure;

    ensure!(
        input.network == "stellar:testnet",
        "demo requires the SDK Testnet network"
    );
    let mut candidate: BazaarCatalogCandidate =
        serde_json::from_str(include_str!("x402_bazaar_catalog/mcp_tool.json"))?;
    candidate.resource.url = RESOURCE.into();
    candidate.resource.description = "Full Orbit service credits".into();
    candidate.input = BazaarResourceInput::Mcp {
        tool_name: "deliver_credits".into(),
    };
    candidate.payment.asset = input.asset;
    candidate.payment.amount = input.amount;
    candidate.payment.pay_to = input.pay_to;
    candidate.payment.network = input.network;
    let mut catalog = BazaarCatalog::default();
    let original = catalog
        .insert(candidate.clone(), 1_723_000_001)
        .map_err(|error| anyhow::anyhow!("catalog: {error:?}"))?
        .clone();
    candidate.resource.url = OTHER_RESOURCE.into();
    let other = catalog
        .insert(candidate, 1_723_000_001)
        .map_err(|error| anyhow::anyhow!("catalog: {error:?}"))?
        .clone();
    let resource = if input.other_resource {
        other
    } else {
        original
    };

    let discovery_arguments = json!({
        "schemaVersion": 1, "query": "credits", "type": "mcp",
        "network": "stellar:testnet", "extensions": "bazaar", "limit": 10
    });
    let discovery = execute_bazaar_mcp_search(Some(&catalog), discovery_arguments.clone());
    let found = discovery
        .data
        .as_ref()
        .and_then(|data| {
            data.resources
                .iter()
                .find(|item| item.resource == resource.resource_url)
        })
        .ok_or_else(|| anyhow::anyhow!("requested resource was not discovered"))?;
    ensure!(
        found.accepts == [resource.payment.clone()],
        "discovered payment terms differ"
    );
    let payment = &found.accepts[0];

    // The classification is a fixed demo input. Use the actual intent slot
    // builder, then project its one validated action to the source-free
    // canonical ActionPlan expected by the local reference coordinator.
    let args =
        json!({"amount": payment.amount, "asset": input.asset_symbol, "recipient": payment.pay_to});
    let intent = format!(
        "Invoke contract {} function purchase_credits args={args}",
        input.payer
    );
    let parsed = build_action_plan(
        &intent,
        &IntentDecision {
            label: IntentStellarLabel::ContractInvoke,
            score: 0.98,
            threshold: 0.55,
            downgraded_to_unknown: false,
        },
    );
    ensure!(
        parsed
            .warnings
            .iter()
            .all(|warning| warning.starts_with("intent_info:")),
        "intent slots rejected"
    );
    let [Action::SorobanContractInvoke {
        contract_id,
        function,
        args: parsed_args,
    }] = parsed.actions.as_slice()
    else {
        anyhow::bail!("expected one contract invocation");
    };
    ensure!(
        contract_id == &input.payer && function == "purchase_credits" && parsed_args == &args,
        "typed ActionPlan differs from discovery"
    );

    let amount = payment.amount.parse::<u64>()?;
    let typed_args = [
        TypedArg {
            name: "amount",
            value: TypedValue::U64(amount),
        },
        TypedArg {
            name: "asset",
            value: TypedValue::Symbol(&input.asset_symbol),
        },
        TypedArg {
            name: "recipient",
            value: TypedValue::Address(&payment.pay_to),
        },
    ];
    let typed = TypedActionPlan {
        schema_version: 1,
        intent_label: "ContractInvoke",
        action_kind: "soroban_contract_invoke",
        contract_id,
        function,
        args: &typed_args,
        intent_confidence_bps: 9800,
    };
    // Public, synthetic witness of the bundled 5-token proof. The canonical
    // policy commitment is checked against the actual proof journal below.
    let policy = PrivatePolicy {
        schema_version: 1,
        policy_version: 10,
        commitment_salt: [0x58; 32],
        allowed_contracts: &[PAYER],
        allowed_contract_functions: &[
            "CDLFA6FCYHI7RN3MMTQJV5TUKEYECQJAUE74HD5ZJM4NXMHCN4OJLZ2P:purchase_credits",
        ],
        allowed_assets: &["aaa"],
        allowed_recipients: &[ALICE],
        max_amount_minor: 1_000_000_000,
        approval_threshold_minor: 600_000_000,
        min_intent_confidence_bps: 9000,
    };
    let decision = evaluate(&typed, &policy);
    ensure!(
        decision == GuardrailDecision::approved(),
        "deterministic policy blocked or requires approval"
    );
    let proof: ZkProofArtifact = serde_json::from_str(PROOF)?;
    let journal = PublicJournal::decode(&hex::decode(&proof.journal_hex)?)
        .map_err(|error| anyhow::anyhow!("proof journal: {error:?}"))?;
    let policy_preimage = policy
        .canonical_preimage()
        .map_err(|error| anyhow::anyhow!("policy encoding: {error:?}"))?;
    let commitment: [u8; 32] = Sha256::digest(policy_preimage).into();
    ensure!(
        commitment == journal.policy_commitment && policy.policy_version == journal.policy_version,
        "proof policy commitment mismatch"
    );
    let zk = ZkAttestationViewRequest {
        action_plan: serde_json::from_value(json!({
            "schema_version": 1, "intent_label": "ContractInvoke", "action_kind": "soroban_contract_invoke",
            "contract_id": contract_id, "function": function, "intent_confidence_bps": 9800,
            "args": [
                {"name":"amount", "type":"u64", "value": payment.amount},
                {"name":"asset", "type":"symbol", "value": input.asset_symbol},
                {"name":"recipient", "type":"address", "value": payment.pay_to}
            ]
        }))?,
        proof,
    };
    let inspected = inspect_zk_attestation(zk.clone())
        .map_err(|error| anyhow::anyhow!("proof binding: {}", error.code()))?;
    let evidence = inspected
        .zk_attestation
        .ok_or_else(|| anyhow::anyhow!("proof evidence missing"))?;
    ensure!(
        evidence.attested_decision.status == "approved"
            && evidence.attested_decision.exit_code == 0,
        "proof decision differs from policy"
    );
    let plan = ActionPlan {
        actions: parsed.actions,
        ..ActionPlan::default()
    };
    let plan_hash = canonical_action_plan_hash(&plan).map_err(anyhow::Error::msg)?;
    let request: X402LocalReferencePathRequest = serde_json::from_value(json!({
        "schema_version": 1, "discovery_arguments": discovery_arguments,
        "evaluation_request": {
            "schema_version": 1, "message_type": "evaluation_request", "request_id": "full-orbit-credits-1",
            "resource_id": resource.key.0, "operation": "plan_and_evaluate", "network": payment.network, "intent_text": intent
        },
        "paid_call_arguments": {"schemaVersion":1, "requestId":"full-orbit-credits-1", "resourceKey":resource.key.0,
            "arguments":{"intent_text": intent, "network": payment.network}}
    }))?;
    let evaluation: X402ServiceEvaluationResponse = serde_json::from_value(json!({
        "schema_version": 1, "message_type": "evaluation_response", "request_id": "full-orbit-credits-1",
        "decision": "approved", "exit_code": null, "reason_code": "approved", "action_plan": plan,
        "action_plan_hash": plan_hash, "authority_grants": neurochain::x402_service_boundary::X402AuthorityGrants::none(),
        "underlying_action_submit_allowed": false
    }))?;
    evaluation.validate().map_err(anyhow::Error::msg)?;
    let binding = unpaid_binding(&catalog, request.paid_call_arguments.clone())?;
    let public = json!({
        "binding": binding, "payment": payment, "actionPlan": evaluation.action_plan,
        "actionPlanHash": plan_hash, "proofPlanHash": evidence.action_plan_hash,
        "policyCommitment": evidence.policy_commitment, "policyVersion": evidence.policy_version,
        "policyDecision": evidence.attested_decision.status, "unpaid": "payment_required"
    });
    Ok(Prepared {
        catalog,
        request,
        evaluation,
        zk,
        public,
    })
}

fn unpaid_binding(
    catalog: &BazaarCatalog,
    arguments: Value,
) -> anyhow::Result<BazaarPaidCallBinding> {
    let mut capture = CaptureBinding::default();
    let unpaid = execute_bazaar_mcp_paid_call(Some(catalog), Some(&mut capture), arguments);
    anyhow::ensure!(
        unpaid.code == "payment_required",
        "invalid unpaid call: {}",
        unpaid.code
    );
    capture
        .0
        .ok_or_else(|| anyhow::anyhow!("canonical call binding missing"))
}

fn read_json() -> anyhow::Result<Value> {
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(serde_json::from_str(&line)?)
}

fn write_json(value: Value) -> anyhow::Result<()> {
    println!("{value}");
    io::stdout().flush()?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mode = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("expected prepare or consume"))?;
    let input = read_json()?;
    if mode == "bind-order" {
        let candidate: BazaarCatalogCandidate = serde_json::from_value(input["candidate"].clone())?;
        let mut catalog = BazaarCatalog::default();
        catalog
            .insert(candidate, 1_723_000_001)
            .map_err(|error| anyhow::anyhow!("catalog: {error:?}"))?;
        return write_json(json!(unpaid_binding(&catalog, input["call"].clone())?));
    }
    let prepared = prepare(serde_json::from_value(input)?)?;
    match mode.as_str() {
        "prepare" => write_json(prepared.public),
        "consume" => {
            let mut evaluation = CheckedEvaluation {
                request: prepared.request.evaluation_request.clone(),
                response: prepared.evaluation,
            };
            let mut gate = BazaarSettlementAccessGate::new(|binding| {
                write_json(json!({"kind":"consume", "binding":binding})).ok()?;
                read_json().ok()
            });
            let result = run_product_local_reference_path(
                &prepared.catalog,
                &ConfirmedFixtureAccess,
                &mut evaluation,
                Some(&mut gate),
                prepared.request,
                prepared.zk,
            )
            .map_err(anyhow::Error::msg)?;
            write_json(json!({"kind":"result", "result":result}))
        }
        _ => anyhow::bail!("unsupported demo mode"),
    }
}

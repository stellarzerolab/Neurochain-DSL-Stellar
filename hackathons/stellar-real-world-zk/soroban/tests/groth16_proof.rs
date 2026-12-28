use groth16_verifier::{RiscZeroGroth16Verifier, RiscZeroGroth16VerifierClient};
use neurochain_zk_guardrail_contract::{DecisionStatus, ExitCode, PublicJournal};
use neurochain_zk_guardrail_soroban::{
    AttestationError, NeuroChainZkGuardrail, NeuroChainZkGuardrailClient, NextStep,
};
use risc0_interface::VerifierError;
use risc0_router::{RiscZeroVerifierRouter, RiscZeroVerifierRouterClient};
use serde::Deserialize;
use soroban_sdk::{
    testutils::{Address as _, Register},
    Address, Bytes, BytesN, Env,
};

#[path = "groth16_proof/transfer.rs"]
mod transfer;

#[path = "../../../stellar-full-orbit/pilot.rs"]
mod full_orbit;

const CURRENT_SELECTOR: [u8; 4] = [0xe7, 0x1e, 0x66, 0x20];

#[derive(Deserialize)]
struct Groth16Fixture {
    schema_version: u32,
    seal_hex: String,
    image_id_hex: String,
    journal_hex: String,
    journal_digest_hex: String,
}

fn decode_hex(value: &str) -> Vec<u8> {
    hex::decode(value).expect("fixture fields must contain valid hex")
}

fn decode_digest(value: &str) -> [u8; 32] {
    decode_hex(value)
        .try_into()
        .expect("fixture digest fields must contain 32 bytes")
}

fn register_guardrail(
    env: &Env,
    verifier_router: Address,
    image_id: BytesN<32>,
    journal: &PublicJournal,
) -> Address {
    register_guardrail_contract(
        env,
        NeuroChainZkGuardrail,
        verifier_router,
        image_id,
        journal,
    )
}

fn register_guardrail_contract(
    env: &Env,
    contract: impl Register,
    verifier_router: Address,
    image_id: BytesN<32>,
    journal: &PublicJournal,
) -> Address {
    let owner = Address::generate(env);
    env.register(
        contract,
        (
            owner,
            verifier_router,
            image_id,
            BytesN::from_array(env, &journal.policy_commitment),
            journal.policy_version,
        ),
    )
}

#[test]
#[ignore = "requires a newly generated local Full Orbit proof"]
fn generated_live_credit_proof_matches_the_prospective_payer() {
    let pinned: Groth16Fixture =
        serde_json::from_str(include_str!("../../fixtures/groth16_approved.json"))
            .expect("pinned evaluator");
    verify_generated_credit_proof(&pinned.image_id_hex);
}

#[test]
#[ignore = "requires a locally generated proof from the candidate evaluator"]
fn generated_candidate_credit_proof_matches_the_candidate_evaluator() {
    let candidate = std::env::var("NC_FULL_ORBIT_CANDIDATE_IMAGE_ID")
        .expect("guest image ID from the candidate build");
    verify_generated_credit_proof(&candidate);
}

fn verify_generated_credit_proof(expected_image_id: &str) {
    use neurochain_zk_guardrail_contract::{TypedActionPlan, TypedArg, TypedValue};

    let path = std::env::var("NC_FULL_ORBIT_PROOF_PATH").expect("local public proof path");
    let payer = std::env::var("NC_FULL_ORBIT_TEST_PAYER").expect("prospective payer");
    let recipient = std::env::var("NC_FULL_ORBIT_TEST_RECIPIENT").expect("test recipient");
    let fixture: Groth16Fixture =
        serde_json::from_slice(&std::fs::read(path).expect("read local proof"))
            .expect("decode local proof");
    assert_eq!(fixture.schema_version, 1);
    assert_eq!(fixture.image_id_hex, expected_image_id);
    let raw_seal = decode_hex(&fixture.seal_hex);
    assert_eq!(&raw_seal[..4], &CURRENT_SELECTOR);
    let raw_journal = decode_hex(&fixture.journal_hex);
    let journal = PublicJournal::decode(&raw_journal).expect("public journal");

    let env = Env::default();
    assert_eq!(Address::from_str(&env, &payer).to_string().len(), 56);
    assert_eq!(Address::from_str(&env, &recipient).to_string().len(), 56);
    let plan = TypedActionPlan {
        schema_version: 1,
        intent_label: "ContractInvoke",
        action_kind: "soroban_contract_invoke",
        contract_id: &payer,
        function: "purchase_credits",
        args: &[
            TypedArg {
                name: "amount",
                value: TypedValue::U64(50_000_000),
            },
            TypedArg {
                name: "asset",
                value: TypedValue::Symbol("NCPT"),
            },
            TypedArg {
                name: "recipient",
                value: TypedValue::Address(&recipient),
            },
        ],
        intent_confidence_bps: 9800,
    };
    let plan_hash = env.crypto().sha256(&Bytes::from_slice(
        &env,
        &plan.canonical_preimage().expect("expected action plan"),
    ));
    assert_eq!(plan_hash.to_array(), journal.action_plan_hash);
    let journal_bytes = Bytes::from_slice(&env, &raw_journal);
    assert_eq!(
        env.crypto().sha256(&journal_bytes).to_array(),
        decode_digest(&fixture.journal_digest_hex)
    );

    env.mock_all_auths();
    let verifier_id = env.register(RiscZeroGroth16Verifier, ());
    let admin = Address::generate(&env);
    let router_id = env.register(RiscZeroVerifierRouter, (admin,));
    RiscZeroVerifierRouterClient::new(&env, &router_id)
        .add_verifier(&BytesN::from_array(&env, &CURRENT_SELECTOR), &verifier_id);
    let image_id = BytesN::from_array(&env, &decode_digest(&fixture.image_id_hex));
    let contract_id = register_guardrail(&env, router_id, image_id, &journal);
    let client = NeuroChainZkGuardrailClient::new(&env, &contract_id);
    let seal = Bytes::from_slice(&env, &raw_seal);
    let accepted = client.verify(&seal, &journal_bytes);
    assert_eq!(
        accepted.next_step,
        NextStep::EligibleForSeparateApprovalFlow
    );
    assert_eq!(
        accepted.action_plan_hash.to_array(),
        journal.action_plan_hash
    );
    assert!(!client.is_consumed(&accepted.audit_nullifier));
    let mut changed_seal = raw_seal;
    changed_seal[10] ^= 1;
    assert_eq!(
        client.try_verify(&Bytes::from_slice(&env, &changed_seal), &journal_bytes),
        Err(Ok(AttestationError::InvalidAttestation))
    );
    assert!(!client.is_consumed(&accepted.audit_nullifier));
}

#[test]
fn patched_route_rejects_legacy_and_tampering_without_consuming() {
    let env = Env::default();
    env.mock_all_auths();
    let verifier_id = env.register(RiscZeroGroth16Verifier, ());
    let verifier = RiscZeroGroth16VerifierClient::new(&env, &verifier_id);
    let legacy_selector = BytesN::from_array(&env, &[0x73, 0xc4, 0x57, 0xba]);
    let patched_selector = BytesN::from_array(&env, &CURRENT_SELECTOR);
    assert_eq!(verifier.selector(), patched_selector);

    let admin = Address::generate(&env);
    let router_id = env.register(RiscZeroVerifierRouter, (admin,));
    let router = RiscZeroVerifierRouterClient::new(&env, &router_id);
    router.add_verifier(&patched_selector, &verifier_id);
    assert_eq!(
        router.get_verifier_by_selector(&patched_selector),
        verifier_id
    );
    assert_eq!(
        router.try_get_verifier_by_selector(&legacy_selector),
        Err(Ok(VerifierError::SelectorUnknown))
    );

    let old: Groth16Fixture = serde_json::from_str(include_str!(
        "../../deployments/fixtures/2026-07-02/groth16_approved.json"
    ))
    .expect("legacy approved receipt");
    let legacy_seal = Bytes::from_slice(&env, &decode_hex(&old.seal_hex));
    let legacy_image = BytesN::from_array(&env, &decode_digest(&old.image_id_hex));
    let legacy_digest = BytesN::from_array(&env, &decode_digest(&old.journal_digest_hex));
    assert_eq!(
        router.try_verify(&legacy_seal, &legacy_image, &legacy_digest),
        Err(Ok(VerifierError::SelectorUnknown))
    );

    let fixture: Groth16Fixture =
        serde_json::from_str(include_str!("../../fixtures/groth16_approved.json"))
            .expect("current approved receipt");
    let raw_seal = decode_hex(&fixture.seal_hex);
    assert_eq!(raw_seal.len(), 260);
    let seal = Bytes::from_slice(&env, &raw_seal);
    let image_id = BytesN::from_array(&env, &decode_digest(&fixture.image_id_hex));
    let mut raw_journal = decode_hex(&fixture.journal_hex);
    let journal = PublicJournal::decode(&raw_journal).expect("current public journal");
    let journal_bytes = Bytes::from_slice(&env, &raw_journal);
    let nullifier = BytesN::from_array(&env, &journal.audit_nullifier);
    let contract_id = register_guardrail(&env, router_id.clone(), image_id, &journal);
    let guardrail = NeuroChainZkGuardrailClient::new(&env, &contract_id);
    raw_journal[0] ^= 1;
    let changed_journal = Bytes::from_slice(&env, &raw_journal);
    let legacy_image_guardrail = register_guardrail(&env, router_id, legacy_image, &journal);
    let legacy_image_guardrail = NeuroChainZkGuardrailClient::new(&env, &legacy_image_guardrail);
    assert_eq!(
        legacy_image_guardrail.try_verify_and_consume(&seal, &journal_bytes),
        Err(Ok(AttestationError::InvalidAttestation))
    );
    assert!(!legacy_image_guardrail.is_consumed(&nullifier));
    assert_eq!(
        guardrail.try_verify_and_consume(&seal, &changed_journal),
        Err(Ok(AttestationError::InvalidAttestation))
    );
    assert_eq!(
        guardrail.try_verify_and_consume(&legacy_seal, &journal_bytes),
        Err(Ok(AttestationError::InvalidAttestation))
    );
    assert!(!guardrail.is_consumed(&nullifier));

    let result = guardrail.verify(&seal, &journal_bytes);
    assert_eq!(result.next_step, NextStep::EligibleForSeparateApprovalFlow);
    assert!(!guardrail.is_consumed(&nullifier));
    assert_eq!(
        guardrail
            .verify_and_consume(&seal, &journal_bytes)
            .audit_nullifier,
        nullifier
    );
    assert_eq!(
        guardrail.try_verify_and_consume(&seal, &journal_bytes),
        Err(Ok(AttestationError::Replay))
    );
}

#[test]
fn genuine_groth16_proof_verifies_and_consumes_nullifier() {
    let fixture: Groth16Fixture =
        serde_json::from_str(include_str!("../../fixtures/groth16_approved.json"))
            .expect("Groth16 fixture must be valid JSON");
    assert_eq!(fixture.schema_version, 1);

    let env = Env::default();
    env.mock_all_auths();
    let seal = Bytes::from_slice(&env, &decode_hex(&fixture.seal_hex));
    let journal_bytes = Bytes::from_slice(&env, &decode_hex(&fixture.journal_hex));
    let image_id = BytesN::from_array(&env, &decode_digest(&fixture.image_id_hex));
    let expected_journal_digest = decode_digest(&fixture.journal_digest_hex);
    let actual_journal_digest: BytesN<32> = env.crypto().sha256(&journal_bytes).into();
    assert_eq!(actual_journal_digest.to_array(), expected_journal_digest);

    let journal = PublicJournal::decode(&decode_hex(&fixture.journal_hex))
        .expect("fixture must contain a canonical NeuroChain journal");
    let verifier_id = env.register(RiscZeroGroth16Verifier, ());
    let contract_id = register_guardrail(&env, verifier_id, image_id.clone(), &journal);
    let client = NeuroChainZkGuardrailClient::new(&env, &contract_id);

    let accepted = client.verify_and_consume(&seal, &journal_bytes);
    assert_eq!(accepted.decision_status, DecisionStatus::Approved as u32);
    assert_eq!(accepted.exit_code, ExitCode::Passed as u32);
    assert!(!accepted.requires_approval);
    assert_eq!(
        accepted.next_step,
        NextStep::EligibleForSeparateApprovalFlow
    );
    assert!(client.is_consumed(&accepted.audit_nullifier));

    assert_eq!(journal.evaluator_image_id, image_id.to_array());
    assert_eq!(journal.audit_nullifier, accepted.audit_nullifier.to_array());
}

#[test]
fn genuine_groth16_proof_routes_by_selector_and_consumes_nullifier() {
    let fixture: Groth16Fixture =
        serde_json::from_str(include_str!("../../fixtures/groth16_approved.json"))
            .expect("Groth16 fixture must be valid JSON");
    let env = Env::default();
    env.mock_all_auths();

    let seal_raw = decode_hex(&fixture.seal_hex);
    let seal = Bytes::from_slice(&env, &seal_raw);
    let journal_bytes = Bytes::from_slice(&env, &decode_hex(&fixture.journal_hex));
    let image_id = BytesN::from_array(&env, &decode_digest(&fixture.image_id_hex));
    let journal = PublicJournal::decode(&decode_hex(&fixture.journal_hex))
        .expect("fixture must contain a canonical NeuroChain journal");
    let selector = BytesN::from_array(
        &env,
        &seal_raw[..4]
            .try_into()
            .expect("Groth16 seal must contain a four-byte selector"),
    );

    let verifier_id = env.register(RiscZeroGroth16Verifier, ());
    let admin = Address::generate(&env);
    let router_id = env.register(RiscZeroVerifierRouter, (admin,));
    let router = RiscZeroVerifierRouterClient::new(&env, &router_id);
    router.add_verifier(&selector, &verifier_id);
    assert_eq!(router.get_verifier_by_selector(&selector), verifier_id);

    let contract_id = register_guardrail(&env, router_id, image_id.clone(), &journal);
    let client = NeuroChainZkGuardrailClient::new(&env, &contract_id);
    let accepted = client.verify_and_consume(&seal, &journal_bytes);

    assert_eq!(accepted.decision_status, DecisionStatus::Approved as u32);
    assert_eq!(accepted.exit_code, ExitCode::Passed as u32);
    assert_eq!(
        accepted.next_step,
        NextStep::EligibleForSeparateApprovalFlow
    );
    assert!(client.is_consumed(&accepted.audit_nullifier));
}

#[test]
fn genuine_requires_approval_proof_routes_without_granting_execution() {
    let fixture: Groth16Fixture = serde_json::from_str(include_str!(
        "../../fixtures/groth16_requires_approval.json"
    ))
    .expect("requires-approval Groth16 fixture must be valid JSON");
    let env = Env::default();
    env.mock_all_auths();

    let seal_raw = decode_hex(&fixture.seal_hex);
    let seal = Bytes::from_slice(&env, &seal_raw);
    let journal_bytes = Bytes::from_slice(&env, &decode_hex(&fixture.journal_hex));
    let image_id = BytesN::from_array(&env, &decode_digest(&fixture.image_id_hex));
    let journal = PublicJournal::decode(&decode_hex(&fixture.journal_hex))
        .expect("fixture must contain a canonical NeuroChain journal");
    let expected_journal_digest = decode_digest(&fixture.journal_digest_hex);
    let actual_journal_digest: BytesN<32> = env.crypto().sha256(&journal_bytes).into();
    assert_eq!(actual_journal_digest.to_array(), expected_journal_digest);
    let selector = BytesN::from_array(
        &env,
        &seal_raw[..4]
            .try_into()
            .expect("Groth16 seal must contain a four-byte selector"),
    );

    let verifier_id = env.register(RiscZeroGroth16Verifier, ());
    let admin = Address::generate(&env);
    let router_id = env.register(RiscZeroVerifierRouter, (admin,));
    let router = RiscZeroVerifierRouterClient::new(&env, &router_id);
    router.add_verifier(&selector, &verifier_id);

    let contract_id = register_guardrail(&env, router_id, image_id, &journal);
    let client = NeuroChainZkGuardrailClient::new(&env, &contract_id);
    let accepted = client.verify_and_consume(&seal, &journal_bytes);

    assert_eq!(
        accepted.decision_status,
        DecisionStatus::RequiresApproval as u32
    );
    assert_eq!(accepted.exit_code, ExitCode::Passed as u32);
    assert!(accepted.requires_approval);
    assert_eq!(accepted.next_step, NextStep::RequiresApproval);
    assert!(client.is_consumed(&accepted.audit_nullifier));
}

#[test]
fn genuine_allowlist_block_proof_routes_as_exit_3() {
    let fixture: Groth16Fixture =
        serde_json::from_str(include_str!("../../fixtures/groth16_blocked_exit_3.json"))
            .expect("exit-3 Groth16 fixture must be valid JSON");
    let env = Env::default();
    env.mock_all_auths();

    let seal_raw = decode_hex(&fixture.seal_hex);
    let seal = Bytes::from_slice(&env, &seal_raw);
    let journal_bytes = Bytes::from_slice(&env, &decode_hex(&fixture.journal_hex));
    let image_id = BytesN::from_array(&env, &decode_digest(&fixture.image_id_hex));
    let journal = PublicJournal::decode(&decode_hex(&fixture.journal_hex))
        .expect("fixture must contain a canonical NeuroChain journal");
    let expected_journal_digest = decode_digest(&fixture.journal_digest_hex);
    let actual_journal_digest: BytesN<32> = env.crypto().sha256(&journal_bytes).into();
    assert_eq!(actual_journal_digest.to_array(), expected_journal_digest);
    let selector = BytesN::from_array(
        &env,
        &seal_raw[..4]
            .try_into()
            .expect("Groth16 seal must contain a four-byte selector"),
    );

    let verifier_id = env.register(RiscZeroGroth16Verifier, ());
    let admin = Address::generate(&env);
    let router_id = env.register(RiscZeroVerifierRouter, (admin,));
    let router = RiscZeroVerifierRouterClient::new(&env, &router_id);
    router.add_verifier(&selector, &verifier_id);

    let contract_id = register_guardrail(&env, router_id, image_id, &journal);
    let client = NeuroChainZkGuardrailClient::new(&env, &contract_id);
    let accepted = client.verify_and_consume(&seal, &journal_bytes);

    assert_eq!(accepted.decision_status, DecisionStatus::Blocked as u32);
    assert_eq!(accepted.exit_code, ExitCode::Allowlist as u32);
    assert!(!accepted.requires_approval);
    assert_eq!(accepted.next_step, NextStep::Blocked);
    assert!(client.is_consumed(&accepted.audit_nullifier));
}

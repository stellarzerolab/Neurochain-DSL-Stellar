use neurochain_zk_guardrail_contract::{DecisionStatus, Digest32, PublicJournal};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::{Barrier, Mutex};
use std::thread;

const OPERATION: &str = "fixture-operation-1";
const REAPPROVED_OPERATION: &str = "fixture-operation-2";

#[derive(Deserialize)]
struct JournalFixture {
    journal_hex: String,
}

fn journal(fixture_json: &str) -> PublicJournal {
    let fixture: JournalFixture = serde_json::from_str(fixture_json).expect("fixture JSON");
    let bytes = hex::decode(fixture.journal_hex).expect("fixture journal hex");
    PublicJournal::decode(&bytes).expect("valid public journal")
}

fn approved_journals() -> (PublicJournal, PublicJournal) {
    let archived = journal(include_str!(
        "../../deployments/fixtures/2026-07-02/groth16_approved.json"
    ));
    let current = journal(include_str!("../../fixtures/groth16_approved.json"));
    assert_eq!(archived.action_plan_hash, current.action_plan_hash);
    assert_eq!(archived.policy_commitment, current.policy_commitment);
    assert_ne!(archived.evaluator_image_id, current.evaluator_image_id);
    assert_ne!(archived.audit_nullifier, current.audit_nullifier);
    assert_eq!(archived.decision_status, DecisionStatus::Approved);
    assert_eq!(current.decision_status, DecisionStatus::Approved);
    (archived, current)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RequestBinding {
    network: &'static str,
    action_plan_hash: Digest32,
}

fn request(journal: &PublicJournal) -> RequestBinding {
    RequestBinding {
        network: "fixture-testnet",
        action_plan_hash: journal.action_plan_hash,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum History {
    Available,
    Claimed,
    Unresolved,
}

struct OperatorApproval {
    request: RequestBinding,
    history: History,
}

#[derive(Debug, PartialEq, Eq)]
enum ClaimError {
    IneligibleEvidence,
    ApprovalMissing,
    RequestMismatch,
    AlreadyClaimed,
    HistoryUnresolved,
}

type ApprovalStore = Mutex<BTreeMap<&'static str, OperatorApproval>>;

fn approvals<const N: usize>(
    request: RequestBinding,
    entries: [(&'static str, History); N],
) -> ApprovalStore {
    Mutex::new(BTreeMap::from(
        entries.map(|(id, history)| (id, OperatorApproval { request, history })),
    ))
}

// Test-only approval and claim model. The fixture store stands in for trusted
// operator records. These journals are local evidence inputs. Cryptographic
// verification and selector routing are exercised in groth16_proof.rs.
struct FixtureGate<'a> {
    active_image: Digest32,
    approvals: &'a ApprovalStore,
}

impl<'a> FixtureGate<'a> {
    fn new(active: &PublicJournal, approvals: &'a ApprovalStore) -> Self {
        Self {
            active_image: active.evaluator_image_id,
            approvals,
        }
    }

    fn claim(
        &self,
        operation_id: &str,
        request: RequestBinding,
        evidence: &PublicJournal,
    ) -> Result<(), ClaimError> {
        if evidence.evaluator_image_id != self.active_image
            || evidence.decision_status != DecisionStatus::Approved
        {
            return Err(ClaimError::IneligibleEvidence);
        }
        let mut approvals = self.approvals.lock().expect("fixture claim store");
        let approval = approvals
            .get_mut(operation_id)
            .ok_or(ClaimError::ApprovalMissing)?;
        if approval.request != request || evidence.action_plan_hash != request.action_plan_hash {
            return Err(ClaimError::RequestMismatch);
        }
        match approval.history {
            History::Available => {
                approval.history = History::Claimed;
                Ok(())
            }
            History::Claimed => Err(ClaimError::AlreadyClaimed),
            History::Unresolved => Err(ClaimError::HistoryUnresolved),
        }
    }
}

#[test]
fn an_operation_claim_survives_evaluator_replacement() {
    let (archived, current) = approved_journals();
    let bound_request = request(&current);
    let store = approvals(bound_request, [(OPERATION, History::Available)]);
    {
        let legacy_gate = FixtureGate::new(&archived, &store);
        assert_eq!(
            legacy_gate.claim(OPERATION, bound_request, &archived),
            Ok(())
        );
    }

    let current_gate = FixtureGate::new(&current, &store);
    assert_eq!(
        current_gate.claim(OPERATION, bound_request, &current),
        Err(ClaimError::AlreadyClaimed)
    );
    assert_eq!(
        current_gate.claim(OPERATION, bound_request, &archived),
        Err(ClaimError::IneligibleEvidence)
    );
}

#[test]
fn a_shared_store_grants_at_most_one_concurrent_claim() {
    let (_, current) = approved_journals();
    let bound_request = request(&current);
    let store = approvals(bound_request, [(OPERATION, History::Available)]);
    let start = Barrier::new(2);
    let attempt = || {
        let gate = FixtureGate::new(&current, &store);
        start.wait();
        gate.claim(OPERATION, bound_request, &current)
    };
    let results = thread::scope(|scope| {
        let first = scope.spawn(attempt);
        let second = scope.spawn(attempt);
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert!(results.contains(&Ok(())));
    assert!(results.contains(&Err(ClaimError::AlreadyClaimed)));
}

#[test]
fn unknown_history_and_missing_approval_fail_closed() {
    let (_, current) = approved_journals();
    let bound_request = request(&current);
    let store = approvals(bound_request, [(OPERATION, History::Unresolved)]);
    let gate = FixtureGate::new(&current, &store);
    assert_eq!(
        gate.claim(OPERATION, bound_request, &current),
        Err(ClaimError::HistoryUnresolved)
    );
    assert_eq!(
        gate.claim(REAPPROVED_OPERATION, bound_request, &current),
        Err(ClaimError::ApprovalMissing)
    );
    assert_eq!(
        store.lock().unwrap()[OPERATION].history,
        History::Unresolved
    );
}

#[test]
fn exact_request_requires_its_own_approval() {
    let (_, current) = approved_journals();
    let bound_request = request(&current);
    let store = approvals(
        bound_request,
        [
            (OPERATION, History::Available),
            (REAPPROVED_OPERATION, History::Available),
        ],
    );
    let gate = FixtureGate::new(&current, &store);
    let other_network = RequestBinding {
        network: "different-fixture-network",
        ..bound_request
    };
    let other_plan = RequestBinding {
        action_plan_hash: [0; 32],
        ..bound_request
    };
    assert_eq!(
        gate.claim(OPERATION, other_network, &current),
        Err(ClaimError::RequestMismatch)
    );
    assert_eq!(
        gate.claim(OPERATION, other_plan, &current),
        Err(ClaimError::RequestMismatch)
    );
    for fixture in [
        include_str!("../../fixtures/groth16_requires_approval.json"),
        include_str!("../../fixtures/groth16_blocked_exit_3.json"),
    ] {
        let pending_evidence = journal(fixture);
        assert_eq!(
            gate.claim(OPERATION, bound_request, &pending_evidence),
            Err(ClaimError::IneligibleEvidence)
        );
    }

    assert_eq!(gate.claim(OPERATION, bound_request, &current), Ok(()));
    assert_eq!(
        gate.claim(REAPPROVED_OPERATION, bound_request, &current),
        Ok(())
    );
}

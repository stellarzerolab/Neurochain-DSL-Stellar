import { SERVICE_HANDLER_NETWORKS } from "./service-handlers.js";

type StellarNetwork = (typeof SERVICE_HANDLER_NETWORKS)[number];

export interface SettlementAttempt {
  readonly reservationId: string;
  readonly requestDigest: string;
  readonly network: StellarNetwork;
}

export interface SettlementSubmission extends SettlementAttempt {
  readonly transactionHash: string;
}

export interface SettlementLedgerObservation {
  readonly network: StellarNetwork;
  readonly transactionHash: string;
  readonly status: "SUCCESS" | "FAILED" | "PENDING" | "NOT_FOUND";
  readonly ledger?: number;
}

type UnknownReason =
  | "submission_missing"
  | "submission_binding_mismatch"
  | "ledger_evidence_missing"
  | "ledger_binding_mismatch"
  | "ledger_outcome_not_final"
  | "ledger_position_invalid";

export type SettlementEvidenceResult =
  | Readonly<{ status: "unknown"; reason: UnknownReason }>
  | Readonly<{
      status: "observed";
      outcome: "succeeded" | "failed";
      transactionHash: string;
      ledger: number;
    }>;

function isHash(value: string): boolean {
  return typeof value === "string" && value.length === 64 && /^[0-9a-f]+$/.test(value);
}

export function isSettlementAttempt(attempt: SettlementAttempt): boolean {
  return (
    typeof attempt.reservationId === "string" &&
    attempt.reservationId.trim().length > 0 &&
    isHash(attempt.requestDigest) &&
    SERVICE_HANDLER_NETWORKS.includes(attempt.network)
  );
}

export function matchesSettlementSubmission(
  attempt: SettlementAttempt,
  submission: SettlementSubmission,
): boolean {
  return (
    isSettlementAttempt(attempt) &&
    submission.reservationId === attempt.reservationId &&
    submission.requestDigest === attempt.requestDigest &&
    submission.network === attempt.network &&
    isHash(submission.transactionHash) &&
    submission.transactionHash !== attempt.requestDigest
  );
}

// The caller must supply a durable reservation, the facilitator's submission
// record and an independent ledger observation from trusted sources.
// The caller is responsible for authenticating those inputs.
export function inspectSettlementEvidence(
  attempt: SettlementAttempt,
  submission?: SettlementSubmission,
  observation?: SettlementLedgerObservation,
): SettlementEvidenceResult {
  if (submission === undefined) {
    return { status: "unknown", reason: "submission_missing" };
  }
  if (!matchesSettlementSubmission(attempt, submission)) {
    return { status: "unknown", reason: "submission_binding_mismatch" };
  }

  if (observation === undefined) {
    return { status: "unknown", reason: "ledger_evidence_missing" };
  }
  if (
    observation.network !== submission.network ||
    observation.transactionHash !== submission.transactionHash
  ) {
    return { status: "unknown", reason: "ledger_binding_mismatch" };
  }
  if (observation.status !== "SUCCESS" && observation.status !== "FAILED") {
    return { status: "unknown", reason: "ledger_outcome_not_final" };
  }
  const { ledger } = observation;
  if (
    ledger === undefined ||
    !Number.isSafeInteger(ledger) ||
    ledger <= 0 ||
    ledger > 0xffff_ffff
  ) {
    return { status: "unknown", reason: "ledger_position_invalid" };
  }

  return {
    status: "observed",
    outcome: observation.status === "SUCCESS" ? "succeeded" : "failed",
    transactionHash: submission.transactionHash,
    ledger,
  };
}

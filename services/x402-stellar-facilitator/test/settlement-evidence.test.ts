import assert from "node:assert/strict";
import test from "node:test";

import {
  Account,
  BASE_FEE,
  Networks,
  Operation,
  StrKey,
  TransactionBuilder,
} from "@stellar/stellar-sdk";

import {
  inspectSettlementEvidence,
  type SettlementAttempt,
  type SettlementLedgerObservation,
  type SettlementSubmission,
} from "../src/settlement-evidence.js";

const source = StrKey.encodeEd25519PublicKey(Buffer.alloc(32, 1));
const feeSource = StrKey.encodeEd25519PublicKey(Buffer.alloc(32, 2));
const inner = new TransactionBuilder(new Account(source, "1"), {
  fee: BASE_FEE,
  networkPassphrase: Networks.TESTNET,
})
  .addOperation(Operation.manageData({ name: "x402-fixture", value: "offline" }))
  .setTimeout(0)
  .build();
const feeBump = TransactionBuilder.buildFeeBumpTransaction(
  feeSource,
  BASE_FEE,
  inner,
  Networks.TESTNET,
);
const innerHash = inner.hash().toString("hex");
const feeBumpHash = feeBump.hash().toString("hex");

const attempt = {
  reservationId: "offline-reservation-1",
  requestDigest: "a".repeat(64),
  network: "stellar:testnet",
} satisfies SettlementAttempt;
const submission = {
  ...attempt,
  transactionHash: innerHash,
} satisfies SettlementSubmission;
const confirmation = {
  network: attempt.network,
  transactionHash: submission.transactionHash,
  status: "SUCCESS",
  ledger: 42,
} satisfies SettlementLedgerObservation;

test("matching evidence observes the ledger outcome for the original attempt", () => {
  for (const [status, outcome] of [
    ["SUCCESS", "succeeded"],
    ["FAILED", "failed"],
  ] as const) {
    assert.deepEqual(
      inspectSettlementEvidence(attempt, submission, { ...confirmation, status }),
      { status: "observed", outcome, transactionHash: innerHash, ledger: 42 },
    );
  }
});

test("fee-bump evidence uses the outer transaction hash", () => {
  assert.notEqual(feeBumpHash, innerHash);
  const wrapped = { ...submission, transactionHash: feeBumpHash };
  assert.deepEqual(
    inspectSettlementEvidence(attempt, wrapped, {
      ...confirmation,
      transactionHash: feeBumpHash,
    }),
    { status: "observed", outcome: "succeeded", transactionHash: feeBumpHash, ledger: 42 },
  );
  for (const wrongHash of [innerHash, attempt.requestDigest]) {
    assert.deepEqual(
      inspectSettlementEvidence(attempt, wrapped, {
        ...confirmation,
        transactionHash: wrongHash,
      }),
      { status: "unknown", reason: "ledger_binding_mismatch" },
    );
  }
});

test("submission evidence must belong to the same reserved request and network", () => {
  assert.deepEqual(inspectSettlementEvidence(attempt, undefined, confirmation), {
    status: "unknown",
    reason: "submission_missing",
  });
  const unbound: SettlementSubmission[] = [
    { ...submission, reservationId: "offline-reservation-2" },
    { ...submission, requestDigest: "b".repeat(64) },
    { ...submission, network: "stellar:pubnet" },
    { ...submission, transactionHash: "z".repeat(64) },
    { ...submission, transactionHash: attempt.requestDigest },
  ];
  for (const other of unbound) {
    assert.deepEqual(inspectSettlementEvidence(attempt, other, confirmation), {
      status: "unknown",
      reason: "submission_binding_mismatch",
    });
  }
});

test("missing, mismatched and non-final ledger evidence leaves the outcome unknown", () => {
  assert.deepEqual(inspectSettlementEvidence(attempt, submission), {
    status: "unknown",
    reason: "ledger_evidence_missing",
  });
  assert.deepEqual(
    inspectSettlementEvidence(attempt, submission, {
      ...confirmation,
      network: "stellar:pubnet",
    }),
    { status: "unknown", reason: "ledger_binding_mismatch" },
  );
  for (const status of ["PENDING", "NOT_FOUND"] as const) {
    assert.deepEqual(
      inspectSettlementEvidence(attempt, submission, { ...confirmation, status }),
      { status: "unknown", reason: "ledger_outcome_not_final" },
    );
  }
  const { ledger: _ledger, ...withoutLedger } = confirmation;
  const invalidObservations = [
    withoutLedger,
    { ...confirmation, ledger: 0 },
    { ...confirmation, ledger: 42.5 },
    { ...confirmation, ledger: 0x1_0000_0000 },
  ];
  for (const invalid of invalidObservations) {
    assert.deepEqual(inspectSettlementEvidence(attempt, submission, invalid), {
      status: "unknown",
      reason: "ledger_position_invalid",
    });
  }
});

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { type TestContext } from "node:test";
import { fileURLToPath } from "node:url";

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
import { OfflineSettlementJournal } from "../src/offline-settlement-journal.js";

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

function temporaryPath(t: TestContext): string {
  const directory = mkdtempSync(join(tmpdir(), "x402-offline-journal-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  return join(directory, "attempts.sqlite");
}

function runWorker(path: string, hash?: string): string {
  const worker = fileURLToPath(new URL("./fixtures/record-offline-settlement.js", import.meta.url));
  const result = spawnSync(process.execPath, [
    worker, path, attempt.reservationId, attempt.requestDigest, ...(hash ? [hash] : []),
  ], { encoding: "utf8", timeout: 15_000 });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  return result.stdout;
}

test("a fresh process cannot submit twice and only the persisted outer hash matches", (t) => {
  const path = temporaryPath(t);
  OfflineSettlementJournal.create(path).close();
  assert.equal(runWorker(path, feeBumpHash), "simulated-call");
  assert.equal(runWorker(path, innerHash), "");
  using journal = OfflineSettlementJournal.open(path);
  assert.equal(journal.reserve({ ...attempt, reservationId: "replacement-id" }), undefined);
  assert.equal(journal.reserve({ ...attempt, requestDigest: "b".repeat(64) }), undefined);
  const outer = { ...confirmation, transactionHash: feeBumpHash };
  assert.deepEqual(journal.inspect(attempt, confirmation), {
    status: "unknown", reason: "ledger_binding_mismatch",
  });
  assert.deepEqual(journal.inspect(attempt, { ...outer, status: "PENDING" }), {
    status: "unknown", reason: "ledger_outcome_not_final",
  });
  assert.deepEqual(journal.inspect(attempt, outer), {
    status: "observed", outcome: "succeeded", transactionHash: feeBumpHash, ledger: 42,
  });
  assert.equal(journal.reserve(attempt), undefined);
});

test("interruption before capturing the hash stays unknown even with a claimed success", (t) => {
  const path = temporaryPath(t);
  OfflineSettlementJournal.create(path).close();
  assert.equal(runWorker(path), "simulated-call");
  assert.equal(runWorker(path, innerHash), "");
  using journal = OfflineSettlementJournal.open(path);
  assert.deepEqual(journal.inspect(attempt, confirmation), {
    status: "unknown", reason: "submission_missing",
  });
  assert.equal(journal.reserve(attempt), undefined);
});

test("a recorder accepts only its original binding and cannot replace a hash", (t) => {
  const path = temporaryPath(t);
  using journal = OfflineSettlementJournal.create(path);
  const extra = "untrusted-payload-must-not-be-saved";
  const input = { ...attempt, extra };
  const record = journal.reserve(input);
  assert.ok(record);
  input.requestDigest = "d".repeat(64);
  const candidate = { ...submission, extra };
  assert.equal(record(candidate), true);
  assert.equal(record({ ...submission, transactionHash: feeBumpHash }), false);
  assert.equal(readFileSync(path).includes(extra), false);
  assert.deepEqual(journal.inspect(attempt, { ...confirmation, status: "FAILED" }), {
    status: "observed", outcome: "failed", transactionHash: innerHash, ledger: 42,
  });
  for (const changed of [input, { ...attempt, network: "stellar:pubnet" } as const]) {
    assert.deepEqual(journal.inspect(changed, confirmation), {
      status: "unknown", reason: "submission_binding_mismatch",
    });
  }
  const other = { ...attempt, requestDigest: "b".repeat(64), reservationId: "second" };
  const second = journal.reserve(other);
  assert.ok(second);
  assert.equal(second({ ...other, transactionHash: innerHash }), false);
  assert.equal(journal.inspect(other, confirmation).status, "unknown");
});

test("mismatched or malformed submissions never yield a second recorder", (t) => {
  for (const wrong of [
    { ...submission, network: "stellar:pubnet" } as const,
    { ...submission, requestDigest: "e".repeat(64) },
    { ...submission, reservationId: "unrelated" },
    { ...submission, transactionHash: attempt.requestDigest },
    { ...submission, transactionHash: "z".repeat(64) },
  ]) {
    using journal = OfflineSettlementJournal.create(temporaryPath(t));
    const record = journal.reserve(attempt);
    assert.ok(record);
    assert.equal(record(wrong), false);
    assert.equal(record(submission), false);
    assert.equal(journal.reserve(attempt), undefined);
    assert.equal(journal.inspect(attempt, confirmation).status, "unknown");
  }
});

test("opening missing or damaged history never initializes a new journal", (t) => {
  const path = temporaryPath(t);
  assert.throws(() => OfflineSettlementJournal.open(path));
  assert.equal(existsSync(path), false);
  writeFileSync(path, "unexpected file");
  assert.throws(() => OfflineSettlementJournal.create(path));
  assert.throws(() => OfflineSettlementJournal.open(path));
  assert.equal(readFileSync(path, "utf8"), "unexpected file");
});

test("two open connections cannot claim the same request or replace its evidence", (t) => {
  const path = temporaryPath(t);
  using first = OfflineSettlementJournal.create(path);
  using second = OfflineSettlementJournal.open(path);
  assert.throws(() => first.reserve({ ...attempt, reservationId: " " }));
  assert.throws(() => first.reserve({ ...attempt, requestDigest: "invalid" }));
  const record = first.reserve(attempt);
  assert.ok(record);
  assert.equal(second.reserve(attempt), undefined);
  assert.equal(second.inspect(attempt, confirmation).status, "unknown");
  assert.equal(record(submission), true);
  assert.equal(second.inspect(attempt, confirmation).status, "observed");
  assert.equal(second.inspect({ ...attempt, reservationId: " " }, confirmation).status, "unknown");
  assert.throws(() => OfflineSettlementJournal.create(path));
});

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

import { closeSync, lstatSync, openSync } from "node:fs";
import { isAbsolute } from "node:path";
import { DatabaseSync } from "node:sqlite";

import {
  inspectSettlementEvidence,
  isSettlementAttempt,
  matchesSettlementSubmission,
  type SettlementAttempt,
  type SettlementEvidenceResult,
  type SettlementLedgerObservation,
  type SettlementSubmission,
} from "./settlement-evidence.js";

type RecordSubmission = (submission: SettlementSubmission) => boolean;

function validReservation(attempt: SettlementAttempt): boolean {
  return isSettlementAttempt(attempt) && /^[A-Za-z0-9._:-]{1,128}$/.test(attempt.reservationId);
}

// Isolated offline fixture. The caller owns a trusted temporary directory.
// There is deliberately no method to retry, sign, submit, or finalize a payment.
export class OfflineSettlementJournal {
  readonly #db: DatabaseSync;

  private constructor(db: DatabaseSync) {
    this.#db = db;
  }

  static create(path: string): OfflineSettlementJournal {
    if (!isAbsolute(path)) throw new Error("expected an absolute journal path");
    // Initialization is explicit and exclusive. Recovery never creates a schema.
    closeSync(openSync(path, "wx", 0o600));
    return this.#open(path, true);
  }

  static open(path: string): OfflineSettlementJournal {
    return this.#open(path, false);
  }

  static #open(path: string, initialize: boolean): OfflineSettlementJournal {
    if (!isAbsolute(path) || !lstatSync(path).isFile()) {
      throw new Error("expected an existing local journal file");
    }
    const db = new DatabaseSync(path, { timeout: 5000 });
    try {
      db.exec("PRAGMA synchronous = FULL; PRAGMA trusted_schema = OFF");
      if (initialize) {
        db.exec(`
          CREATE TABLE attempts (
            reservation_id TEXT PRIMARY KEY,
            request_digest TEXT NOT NULL UNIQUE,
            network TEXT NOT NULL,
            transaction_hash TEXT,
            UNIQUE (network, transaction_hash),
            CHECK (transaction_hash IS NULL OR transaction_hash <> request_digest)
          ) STRICT;
          PRAGMA user_version = 1;
        `);
      }
      if (db.prepare("PRAGMA user_version").get()?.user_version !== 1) {
        throw new Error("unsupported offline settlement journal");
      }
      return new OfflineSettlementJournal(db);
    } catch (error) {
      db.close();
      throw error;
    }
  }

  // Only the original successful insert yields a one-shot recorder. A process
  // that loses it cannot guess the missing transaction hash after a restart.
  reserve(input: SettlementAttempt): RecordSubmission | undefined {
    const { reservationId, requestDigest, network } = input;
    const attempt = { reservationId, requestDigest, network };
    if (!validReservation(attempt)) {
      throw new Error("invalid offline settlement attempt");
    }
    const inserted = this.#db.prepare(`
      INSERT INTO attempts (reservation_id, request_digest, network)
      VALUES (?, ?, ?) ON CONFLICT DO NOTHING
    `).run(reservationId, requestDigest, network);
    if (inserted.changes !== 1) return undefined;

    let used = false;
    return (submission) => {
      if (used) return false;
      used = true;
      const { transactionHash } = submission;
      const record = {
        reservationId: submission.reservationId,
        requestDigest: submission.requestDigest,
        network: submission.network,
        transactionHash,
      };
      if (!matchesSettlementSubmission(attempt, record)) return false;
      const recorded = this.#db.prepare(`
        UPDATE attempts SET transaction_hash = ?
        WHERE reservation_id = ? AND request_digest = ? AND network = ?
          AND transaction_hash IS NULL
          AND NOT EXISTS (
            SELECT 1 FROM attempts WHERE network = ? AND transaction_hash = ?
          )
      `).run(transactionHash, reservationId, requestDigest, network, network, transactionHash);
      return recorded.changes === 1;
    };
  }

  inspect(
    input: SettlementAttempt,
    observation?: SettlementLedgerObservation,
  ): SettlementEvidenceResult {
    const { reservationId, requestDigest, network } = input;
    const attempt = { reservationId, requestDigest, network };
    if (!validReservation(attempt)) {
      return { status: "unknown", reason: "submission_binding_mismatch" };
    }
    const row = this.#db.prepare(`
      SELECT request_digest, network, transaction_hash FROM attempts WHERE reservation_id = ?
    `).get(reservationId);
    if (!row) return { status: "unknown", reason: "submission_missing" };
    if (row.request_digest !== requestDigest || row.network !== network) {
      return { status: "unknown", reason: "submission_binding_mismatch" };
    }
    if (row.transaction_hash === null) return { status: "unknown", reason: "submission_missing" };
    if (typeof row.transaction_hash !== "string") {
      return { status: "unknown", reason: "submission_binding_mismatch" };
    }
    return inspectSettlementEvidence(
      attempt,
      { ...attempt, transactionHash: row.transaction_hash },
      observation,
    );
  }

  close(): void {
    this.#db.close();
  }

  [Symbol.dispose](): void {
    this.close();
  }
}

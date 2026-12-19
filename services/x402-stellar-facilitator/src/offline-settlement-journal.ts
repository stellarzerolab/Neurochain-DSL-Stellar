import { closeSync, lstatSync, openSync } from "node:fs";
import { isAbsolute } from "node:path";
import { DatabaseSync } from "node:sqlite";
import type { PaidCallBinding } from "./bazaar-mcp-paid-call.js";

import {
  bindBazaarSettlementRequest,
  inspectSettlementEvidence,
  isSettlementAttempt,
  matchesSettlementSubmission,
  type BazaarSettledAccessResult,
  type BazaarSettlementRequest,
  type SettlementAttempt,
  type SettlementEvidenceResult,
  type SettlementLedgerObservation,
  type SettlementSubmission,
} from "./settlement-evidence.js";

type RecordSubmission = (submission: SettlementSubmission) => boolean;

export interface LocalServiceCredit {
  readonly requestId: string;
  readonly resourceKey: string;
  readonly callDigest: string;
  readonly credits: 1;
}

const creditsTool = "deliver_credits";
const localCreditServices = new Set(["https://offline.invalid/credits", "https://offline.invalid/other-credits"]);

function isCreditOrder(request: BazaarSettlementRequest, binding: PaidCallBinding): boolean {
  return binding.schemaVersion === 1 && binding.network === "stellar:testnet" &&
    binding.network === request.network && binding.requestId === request.reservationId &&
    binding.callDigest === request.callDigest && /^[0-9a-f]{64}$/.test(binding.argumentsDigest) &&
    binding.toolName === creditsTool && localCreditServices.has(binding.resourceUrl) &&
    binding.resourceKey === `mcp:${binding.resourceUrl}#${creditsTool}`;
}

function validReservation(attempt: SettlementAttempt): boolean {
  return isSettlementAttempt(attempt) && /^[A-Za-z0-9._:-]{1,128}$/.test(attempt.reservationId);
}

// Isolated offline fixture. The caller owns a trusted temporary directory.
// There is deliberately no method to retry, sign, submit, or finalize a payment.
export class OfflineSettlementJournal {
  readonly #db: DatabaseSync;

  readonly #version: 1 | 2 | 3;

  private constructor(db: DatabaseSync, version: 1 | 2 | 3) {
    this.#db = db;
    this.#version = version;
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
            bazaar_call_digest TEXT,
            payment_request_digest TEXT,
            access_consumed INTEGER NOT NULL DEFAULT 0 CHECK (access_consumed IN (0, 1)),
            UNIQUE (network, transaction_hash),
            UNIQUE (network, bazaar_call_digest),
            UNIQUE (network, payment_request_digest),
            CHECK (transaction_hash IS NULL OR transaction_hash <> request_digest),
            CHECK (
              (bazaar_call_digest IS NULL AND payment_request_digest IS NULL AND access_consumed = 0)
              OR (bazaar_call_digest IS NOT NULL AND payment_request_digest IS NOT NULL)
            )
          ) STRICT;
          CREATE TABLE service_credits (
            call_digest TEXT PRIMARY KEY,
            request_id TEXT NOT NULL,
            resource_key TEXT NOT NULL,
            arguments_digest TEXT NOT NULL,
            credits INTEGER NOT NULL DEFAULT 0 CHECK (credits IN (0, 1))
          ) STRICT;
          PRAGMA user_version = 3;
        `);
      }
      const version = db.prepare("PRAGMA user_version").get()?.user_version;
      if (version !== 1 && version !== 2 && version !== 3) {
        throw new Error("unsupported offline settlement journal");
      }
      return new OfflineSettlementJournal(db, version);
    } catch (error) {
      db.close();
      throw error;
    }
  }

  // Only the original successful insert yields a one-shot recorder. A process
  // that loses it cannot guess the missing transaction hash after a restart.
  reserve(input: SettlementAttempt): RecordSubmission | undefined {
    return this.#reserve(input);
  }

  reserveBazaar(
    request: BazaarSettlementRequest,
  ): Readonly<{ attempt: SettlementAttempt; recordSubmission: RecordSubmission }> | undefined {
    if (this.#version === 1) return undefined;
    const attempt = bindBazaarSettlementRequest(request);
    const recordSubmission = this.#reserve(attempt, request);
    return recordSubmission === undefined ? undefined : { attempt, recordSubmission };
  }

  #reserve(
    input: SettlementAttempt,
    bazaar?: BazaarSettlementRequest,
  ): RecordSubmission | undefined {
    const { reservationId, requestDigest, network } = input;
    const attempt = { reservationId, requestDigest, network };
    if (!validReservation(attempt)) {
      throw new Error("invalid offline settlement attempt");
    }
    const inserted = bazaar === undefined
      ? this.#db.prepare(`
          INSERT INTO attempts (reservation_id, request_digest, network)
          VALUES (?, ?, ?) ON CONFLICT DO NOTHING
        `).run(reservationId, requestDigest, network)
      : this.#db.prepare(`
          INSERT INTO attempts (
            reservation_id, request_digest, network, bazaar_call_digest, payment_request_digest
          )
          VALUES (?, ?, ?, ?, ?) ON CONFLICT DO NOTHING
        `).run(reservationId, requestDigest, network, bazaar.callDigest, bazaar.paymentRequestDigest);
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

  // Register the exact local order before the facilitator records submission.
  reserveBazaarCredit(request: BazaarSettlementRequest, binding: PaidCallBinding) {
    if (this.#version !== 3 || !isCreditOrder(request, binding)) return undefined;
    return this.#transaction(() => {
      const reserved = this.reserveBazaar(request);
      if (reserved) {
        this.#db.prepare(`
          INSERT INTO service_credits (call_digest, request_id, resource_key, arguments_digest)
          VALUES (?, ?, ?, ?)
        `).run(binding.callDigest, binding.requestId, binding.resourceKey, binding.argumentsDigest);
      }
      return reserved;
    });
  }

  #transaction<T>(operation: () => T): T {
    this.#db.exec("BEGIN IMMEDIATE");
    try {
      const result = operation();
      this.#db.exec("COMMIT");
      return result;
    } catch (error) {
      if (this.#db.isTransaction) this.#db.exec("ROLLBACK");
      throw error;
    }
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

  // The trusted caller supplies an independent ledger observation. The input
  // digest must have been bound at reservation, before settlement occurred.
  consumeBazaarAccess(
    request: BazaarSettlementRequest,
    observation?: SettlementLedgerObservation,
  ): BazaarSettledAccessResult {
    if (this.#version !== 3) return this.#consume(request, observation, false);
    try {
      return this.#transaction(() => this.#consume(request, observation, false));
    } catch {
      return { status: "access_gate_unavailable" };
    }
  }

  #consume(
    request: BazaarSettlementRequest,
    observation: SettlementLedgerObservation | undefined,
    deliveringCredit: boolean,
  ): BazaarSettledAccessResult {
    if (this.#version === 1) return { status: "access_gate_unavailable" };
    let attempt: SettlementAttempt;
    try {
      attempt = bindBazaarSettlementRequest(request);
    } catch {
      return { status: "payment_required" };
    }
    if (!validReservation(attempt)) return { status: "payment_required" };
    try {
      const { reservationId, requestDigest, network } = attempt;
      // Only the transactional handler can consume an order for service credits.
      if (!deliveringCredit && this.#version === 3 && this.#db.prepare(
        "SELECT 1 FROM service_credits WHERE call_digest = ?",
      ).get(request.callDigest)) return { status: "access_gate_unavailable" };
      const row = this.#db.prepare(`
        SELECT access_consumed FROM attempts
        WHERE reservation_id = ? AND request_digest = ? AND network = ?
          AND bazaar_call_digest = ? AND payment_request_digest = ?
      `).get(reservationId, requestDigest, network, request.callDigest, request.paymentRequestDigest);
      if (!row) return { status: "payment_required" };
      if (row.access_consumed === 1) return { status: "access_replay_blocked" };
      const evidence = this.inspect(attempt, observation);
      if (evidence.status === "unknown") {
        return {
          status: evidence.reason === "ledger_outcome_not_final" && observation?.status === "PENDING"
            ? "settlement_pending"
            : "settlement_outcome_unknown",
        };
      }
      if (evidence.outcome === "failed") return { status: "settlement_rejected" };
      const consumed = this.#db.prepare(`
        UPDATE attempts SET access_consumed = 1
        WHERE reservation_id = ? AND request_digest = ? AND network = ?
          AND bazaar_call_digest = ? AND payment_request_digest = ?
          AND transaction_hash = ? AND access_consumed = 0
      `).run(
        reservationId, requestDigest, network, request.callDigest,
        request.paymentRequestDigest, evidence.transactionHash,
      );
      return consumed.changes === 1
        ? { status: "authorized", transactionHash: evidence.transactionHash, ledger: evidence.ledger }
        : { status: "access_replay_blocked" };
    } catch {
      return { status: "access_gate_unavailable" };
    }
  }

  // Only the trusted coordinator supplies the binding, after discovery, policy
  // and proof checks. The fixed local handler credits the order in SQLite.
  deliverBazaarCredit(
    request: BazaarSettlementRequest,
    binding: PaidCallBinding,
    observation?: SettlementLedgerObservation,
  ): { access: BazaarSettledAccessResult; credit?: LocalServiceCredit } {
    if (this.#version !== 3) return { access: { status: "access_gate_unavailable" } };
    if (!isCreditOrder(request, binding)) {
      return { access: { status: "payment_required" } };
    }
    try {
      return this.#transaction(() => {
        const orderKey = [binding.callDigest, binding.requestId, binding.resourceKey, binding.argumentsDigest];
        const order = this.#db.prepare(`
          SELECT credits FROM service_credits WHERE call_digest = ? AND request_id = ?
            AND resource_key = ? AND arguments_digest = ?
        `).get(...orderKey);
        if (!order) return { access: { status: "payment_required" } };
        const access = this.#consume(request, observation, true);
        if (access.status !== "authorized") return { access };
        const updated = this.#db.prepare(`
          UPDATE service_credits SET credits = 1 WHERE call_digest = ? AND credits = 0
        `).run(binding.callDigest);
        if (updated.changes !== 1) throw new Error("local service credit was not issued");
        return { access, credit: {
          requestId: binding.requestId, resourceKey: binding.resourceKey, callDigest: binding.callDigest, credits: 1,
        } };
      });
    } catch {
      return { access: { status: "access_gate_unavailable" } };
    }
  }

  close(): void {
    this.#db.close();
  }

  [Symbol.dispose](): void {
    this.close();
  }
}

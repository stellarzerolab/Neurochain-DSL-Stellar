import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { isAbsolute } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { OfflineSettlementJournal } from "../dist/src/offline-settlement-journal.js";

// The same durable SQLite file holds both the slot claims and the existing
// transactional Bazaar settlement journal. A spent/uncertain slot is never
// selected again; a known failure before reservation may release its slot.
export class FullOrbitLiveStore {
  constructor(path) {
    assert.ok(isAbsolute(path));
    this.journal = existsSync(path) ? OfflineSettlementJournal.open(path) : OfflineSettlementJournal.create(path);
    this.db = new DatabaseSync(path, { timeout: 5000 });
    try {
      this.db.exec(`
        PRAGMA synchronous = FULL;
        PRAGMA trusted_schema = OFF;
        CREATE TABLE IF NOT EXISTS full_orbit_live_runs (
          run_id TEXT PRIMARY KEY,
          payer TEXT NOT NULL,
          status TEXT NOT NULL CHECK (status IN ('claimed', 'released', 'quarantined', 'complete')),
          claimed_at TEXT NOT NULL,
          prepared_json TEXT,
          signed_fee_bid TEXT,
          sponsor TEXT,
          receipt_json TEXT,
          error_code TEXT
        ) STRICT;
        CREATE UNIQUE INDEX IF NOT EXISTS full_orbit_live_one_claim_per_payer
          ON full_orbit_live_runs(payer) WHERE status <> 'released';
      `);
    } catch (error) {
      this.db.close();
      this.journal.close();
      throw error;
    }
  }

  available(slots, ledger) {
    const claimed = this.db.prepare("SELECT payer FROM full_orbit_live_runs WHERE status <> 'released'").all();
    const used = new Set(claimed.map(row => row.payer));
    return slots.filter(slot => slot.validUntil > ledger + 30 && !used.has(slot.payer));
  }

  claim(slots, ledger) {
    this.db.exec("BEGIN IMMEDIATE");
    try {
      const slot = this.available(slots, ledger)[0];
      if (!slot) {
        this.db.exec("COMMIT");
        return null;
      }
      const runId = randomUUID();
      const inserted = this.db.prepare(`
        INSERT INTO full_orbit_live_runs (run_id, payer, status, claimed_at)
        VALUES (?, ?, 'claimed', ?)
      `).run(runId, slot.payer, new Date().toISOString());
      assert.equal(inserted.changes, 1);
      this.db.exec("COMMIT");
      return { runId, slot };
    } catch (error) {
      if (this.db.isTransaction) this.db.exec("ROLLBACK");
      throw error;
    }
  }

  recordPrepared(runId, prepared, evidence) {
    assert.equal(prepared.order.requestId, "full-orbit-run-" + runId);
    const updated = this.db.prepare(`
      UPDATE full_orbit_live_runs SET prepared_json = ?
      WHERE run_id = ? AND payer = ? AND status = 'claimed' AND prepared_json IS NULL
    `).run(JSON.stringify({ prepared, evidence }), runId, prepared.order.payer);
    assert.equal(updated.changes, 1);
  }

  reserve(runId, prepared) {
    const row = this.db.prepare("SELECT payer, status, prepared_json FROM full_orbit_live_runs WHERE run_id = ?").get(runId);
    assert.equal(row?.status, "claimed");
    assert.equal(row.payer, prepared.order.payer);
    assert.equal(JSON.parse(row.prepared_json).prepared.requestDigest, prepared.requestDigest);
    assert.equal(prepared.reservation.reservationId, "full-orbit-run-" + runId);
    const reservation = this.journal.reserveBazaarCredit(prepared.reservation, prepared.binding);
    assert.ok(reservation, "payment slot or order already reserved");
    return reservation;
  }

  recordSigned(runId, hash, feeBid, sponsor) {
    const attempt = this.db.prepare("SELECT transaction_hash FROM attempts WHERE reservation_id = ?").get("full-orbit-run-" + runId);
    assert.equal(attempt?.transaction_hash, hash);
    const updated = this.db.prepare(`
      UPDATE full_orbit_live_runs SET signed_fee_bid = ?, sponsor = ?
      WHERE run_id = ? AND status = 'claimed' AND signed_fee_bid IS NULL
    `).run(feeBid, sponsor, runId);
    assert.equal(updated.changes, 1);
  }

  pending(runId) {
    const row = this.db.prepare(`
      SELECT run_id, payer, claimed_at, prepared_json, signed_fee_bid, sponsor
      FROM full_orbit_live_runs WHERE run_id = ? AND status <> 'complete'
    `).get(runId);
    if (!row?.prepared_json || !row.signed_fee_bid || !row.sponsor) return null;
    const attempt = this.db.prepare("SELECT transaction_hash FROM attempts WHERE reservation_id = ?").get("full-orbit-run-" + runId);
    if (!attempt?.transaction_hash) return null;
    return {
      runId, hash: attempt.transaction_hash, feeBid: row.signed_fee_bid, sponsor: row.sponsor,
      claimedAt: row.claimed_at, ...JSON.parse(row.prepared_json),
    };
  }

  pendingRunIds() {
    return this.db.prepare(`
      SELECT run_id FROM full_orbit_live_runs WHERE status <> 'complete' AND signed_fee_bid IS NOT NULL
    `).all().map(row => row.run_id);
  }

  existingCredit(prepared, observation) {
    const orderId = prepared.order.requestId;
    const attempt = this.db.prepare("SELECT transaction_hash, access_consumed FROM attempts WHERE reservation_id = ?").get(orderId);
    const credit = this.db.prepare("SELECT * FROM service_credits WHERE request_id = ?").get(orderId);
    if (attempt?.transaction_hash !== observation.transactionHash || attempt.access_consumed !== 1 || credit?.credits !== 1) return null;
    assert.equal(credit.call_digest, prepared.binding.callDigest);
    assert.equal(credit.resource_key, prepared.binding.resourceKey);
    assert.equal(credit.arguments_digest, prepared.binding.argumentsDigest);
    return { requestId: orderId, resourceKey: credit.resource_key, callDigest: credit.call_digest, credits: 1 };
  }

  fail(runId, errorCode, release = false) {
    // A prior reservation means a sign/submit might be in progress or the
    // outcome might be unknown. It must remain durable across restarts.
    const attempt = this.db.prepare("SELECT 1 FROM attempts WHERE reservation_id = ?").get("full-orbit-run-" + runId);
    const status = release && !attempt ? "released" : "quarantined";
    this.db.prepare(`
      UPDATE full_orbit_live_runs SET status = ?, error_code = ? WHERE run_id = ? AND status = 'claimed'
    `).run(status, errorCode, runId);
  }

  complete(runId, result) {
    const orderId = "full-orbit-run-" + runId;
    const receipt = result.receipt;
    const attempt = this.db.prepare("SELECT transaction_hash, access_consumed FROM attempts WHERE reservation_id = ?").get(orderId);
    const credit = this.db.prepare("SELECT request_id, call_digest, credits FROM service_credits WHERE request_id = ?").get(orderId);
    assert.equal(attempt?.transaction_hash, receipt.hash);
    assert.equal(attempt.access_consumed, 1);
    assert.equal(credit?.credits, 1);
    assert.equal(credit.call_digest, receipt.credit.callDigest);
    assert.equal(receipt.credit.requestId, orderId);
    assert.equal(result.runId, runId);
    assert.equal(receipt.credits, 1);
    const updated = this.db.prepare(`
      UPDATE full_orbit_live_runs SET status = 'complete', receipt_json = ?
      WHERE run_id = ? AND status IN ('claimed', 'quarantined')
    `).run(JSON.stringify(result), runId);
    assert.equal(updated.changes, 1);
  }

  receipt(runId) {
    const row = this.db.prepare(`
      SELECT status, receipt_json, error_code FROM full_orbit_live_runs WHERE run_id = ?
    `).get(runId);
    if (!row) return null;
    if (row.status === "complete") return JSON.parse(row.receipt_json);
    const attempt = this.db.prepare("SELECT transaction_hash FROM attempts WHERE reservation_id = ?").get("full-orbit-run-" + runId);
    return { runId, status: row.status, error: row.error_code, transactionHash: attempt?.transaction_hash ?? null };
  }

  close() {
    this.db.close();
    this.journal.close();
  }
}

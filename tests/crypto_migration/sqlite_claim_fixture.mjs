import { createHash } from 'node:crypto';
import { readFileSync, statSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { isDeepStrictEqual } from 'node:util';
import { buildUnsigned, candidate, paymentHash, paymentOutcome } from './stellar_payment_fixture.mjs';

const transferDigest = 'a008efa4f3ecbdf88b9bcc3ed4c7672994136f16074e8fddd6bb8192ea7970cd';

// Each approved attempt has its own unsigned envelope and network-bound hash.
export const approvals = [candidate.envelope, buildUnsigned({ sourceSequence: '2' })].map((envelope, index) =>
  Object.freeze({
    operationId: `fixture-operation-${index + 1}`,
    network: candidate.network,
    actionPlanHash: transferDigest,
    transactionId: paymentHash(candidate.plan, envelope, candidate.network),
  }),
);

function connect(path) {
  const db = new DatabaseSync(path, { timeout: 5000 });
  db.exec('PRAGMA synchronous = FULL');
  return db;
}

export function createStore(path) {
  const db = connect(path);
  try {
    db.exec(`
      CREATE TABLE claims (
        ordinal INTEGER PRIMARY KEY,
        operationId TEXT NOT NULL UNIQUE,
        network TEXT NOT NULL,
        actionPlanHash TEXT NOT NULL,
        transactionId TEXT NOT NULL
          CHECK (length(transactionId) = 64 AND transactionId NOT GLOB '*[^0-9a-f]*'),
        outcome TEXT NOT NULL DEFAULT 'outcome_unknown'
          CHECK (outcome IN ('outcome_unknown', 'succeeded', 'failed'))
      ) STRICT
    `);
  } finally {
    db.close();
  }
}

export function readClaims(db) {
  return db.prepare('SELECT operationId, network, actionPlanHash, transactionId FROM claims ORDER BY ordinal')
    .all().map(row => ({ ...row }));
}

export function readClaim(db, operationId) {
  const row = db.prepare('SELECT operationId, network, actionPlanHash, transactionId FROM claims WHERE operationId = ?')
    .get(operationId);
  return row ? { ...row } : null;
}

export function insertClaim(db, request) {
  const approval = approvals.find(record => isDeepStrictEqual(record, request));
  if (!approval) return 'approval_missing';
  const result = db.prepare(`
    INSERT INTO claims (operationId, network, actionPlanHash, transactionId)
    VALUES (?, ?, ?, ?)
    ON CONFLICT(operationId) DO NOTHING
  `).run(approval.operationId, approval.network, approval.actionPlanHash, approval.transactionId);
  return result.changes === 1 ? 'claimed' : 'already_claimed';
}

export function readOutcome(db, operationId) {
  return db.prepare('SELECT outcome FROM claims WHERE operationId = ?').get(operationId)?.outcome ?? null;
}

function recordOutcome(db, operationId, outcome) {
  db.prepare(`
    UPDATE claims SET outcome = ? WHERE operationId = ? AND outcome = 'outcome_unknown'
  `).run(outcome, operationId);
  return readOutcome(db, operationId);
}

// Model a status lookup from a trusted source. Only one exact, final result
// can resolve an unknown outcome. Reconciliation only writes the outcome.
export function reconcileOutcome(db, operationId, statuses) {
  const claim = readClaim(db, operationId);
  if (!claim) return null;

  if (Array.isArray(statuses) && statuses.length === 1) {
    const [status] = statuses;
    const outcome = status?.outcome;
    if ((outcome === 'succeeded' || outcome === 'failed') &&
        isDeepStrictEqual(status, { ...claim, final: true, outcome })) {
      return recordOutcome(db, operationId, outcome);
    }
  }
  return readOutcome(db, operationId);
}

export function reconcileStellarOutcome(db, operationId, passphrase, results) {
  const claim = readClaim(db, operationId);
  if (!claim) return null;
  const outcome = paymentOutcome(claim, passphrase, results);
  if (outcome === 'outcome_unknown') return readOutcome(db, operationId);
  return recordOutcome(db, operationId, outcome);
}

// trustedHistory is a complete, independently confirmed input in this fixture.
// Neither the restored database nor an absent outcome can establish that input.
export function openCheckedStore(path, trustedHistory, { reconcile = false } = {}) {
  if (!Array.isArray(trustedHistory)) throw new Error('history_required');
  if (!statSync(path).isFile()) throw new Error('store_missing');
  const db = connect(path);
  try {
    db.exec('BEGIN IMMEDIATE');
    const stored = readClaims(db);
    if (!isDeepStrictEqual(stored, trustedHistory.slice(0, stored.length))) {
      throw new Error('history_diverged');
    }
    if (stored.length < trustedHistory.length) {
      if (!reconcile) throw new Error('reconciliation_required');
      for (const claim of trustedHistory.slice(stored.length)) {
        if (insertClaim(db, claim) !== 'claimed') throw new Error('history_invalid');
      }
    }
    db.exec('COMMIT');
    return db;
  } catch (error) {
    db.close();
    throw error;
  }
}

// The recovery coordinator pins scope and epoch independently of the backup.
// The fixture models a checkpoint issued after claims are frozen.
export function recoveryCheckpoint({ scope, epoch }, history) {
  const seen = new Set();
  const entries = history.map(claim => {
    const approval = approvals.find(record => isDeepStrictEqual(record, claim));
    if (!approval || seen.has(approval.operationId)) throw new Error('history_invalid');
    seen.add(approval.operationId);
    return [approval.operationId, approval.network, approval.actionPlanHash, approval.transactionId];
  });
  const digest = createHash('sha256')
    .update(JSON.stringify(['neurochain-claim-recovery-v2', scope, epoch, entries]))
    .digest('hex');
  return { scope, epoch, count: entries.length, digest };
}

export function openRecoveredStore(path, history, checkpointPath, expectedRecovery) {
  const checkpoint = JSON.parse(readFileSync(checkpointPath, 'utf8'));
  if (!isDeepStrictEqual(checkpoint, recoveryCheckpoint(expectedRecovery, history))) {
    throw new Error('checkpoint_mismatch');
  }
  return openCheckedStore(path, history, { reconcile: true });
}

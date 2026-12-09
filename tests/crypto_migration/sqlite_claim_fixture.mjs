import { createHash } from 'node:crypto';
import { readFileSync, statSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { isDeepStrictEqual } from 'node:util';

const transferDigest = 'a008efa4f3ecbdf88b9bcc3ed4c7672994136f16074e8fddd6bb8192ea7970cd';

export const approvals = ['fixture-operation-1', 'fixture-operation-2'].map(operationId =>
  Object.freeze({ operationId, network: 'fixture-testnet', actionPlanHash: transferDigest }),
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
        outcome TEXT NOT NULL DEFAULT 'outcome_unknown'
          CHECK (outcome IN ('outcome_unknown', 'succeeded', 'failed'))
      ) STRICT
    `);
  } finally {
    db.close();
  }
}

export function readClaims(db) {
  return db.prepare('SELECT operationId, network, actionPlanHash FROM claims ORDER BY ordinal')
    .all().map(row => ({ ...row }));
}

export function insertClaim(db, request) {
  const approval = approvals.find(record => isDeepStrictEqual(record, request));
  if (!approval) return 'approval_missing';
  const result = db.prepare(`
    INSERT INTO claims (operationId, network, actionPlanHash)
    VALUES (?, ?, ?)
    ON CONFLICT(operationId) DO NOTHING
  `).run(approval.operationId, approval.network, approval.actionPlanHash);
  return result.changes === 1 ? 'claimed' : 'already_claimed';
}

// This synthetic identifier binds the exact fixture request. A real adapter
// would use the transaction identifier known before the authorized attempt.
export function simulatedAttempt({ operationId, network, actionPlanHash }) {
  const transactionId = createHash('sha256')
    .update(JSON.stringify(['neurochain-simulated-attempt-v1', operationId, network, actionPlanHash]))
    .digest('hex');
  return { operationId, network, actionPlanHash, transactionId };
}

export function readOutcome(db, operationId) {
  return db.prepare('SELECT outcome FROM claims WHERE operationId = ?').get(operationId)?.outcome ?? null;
}

// Model a status lookup from a trusted source. Only one exact, final result
// can resolve an unknown outcome. Reconciliation only writes the outcome.
export function reconcileOutcome(db, operationId, statuses) {
  const claim = db.prepare('SELECT operationId, network, actionPlanHash FROM claims WHERE operationId = ?')
    .get(operationId);
  if (!claim) return null;

  if (Array.isArray(statuses) && statuses.length === 1) {
    const [status] = statuses;
    const outcome = status?.outcome;
    if ((outcome === 'succeeded' || outcome === 'failed') &&
        isDeepStrictEqual(status, { ...simulatedAttempt(claim), final: true, outcome })) {
      db.prepare(`
        UPDATE claims SET outcome = ? WHERE operationId = ? AND outcome = 'outcome_unknown'
      `).run(outcome, operationId);
    }
  }
  return readOutcome(db, operationId);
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
    return [approval.operationId, approval.network, approval.actionPlanHash];
  });
  const digest = createHash('sha256')
    .update(JSON.stringify(['neurochain-claim-recovery-v1', scope, epoch, entries]))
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

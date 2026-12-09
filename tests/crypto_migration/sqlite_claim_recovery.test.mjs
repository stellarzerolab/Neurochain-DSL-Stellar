import assert from 'node:assert/strict';
import { fork } from 'node:child_process';
import {
  copyFileSync, existsSync, mkdtempDisposableSync, readFileSync, realpathSync, renameSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { backup, DatabaseSync } from 'node:sqlite';
import { test } from 'node:test';
import {
  approvals,
  createStore,
  insertClaim,
  openCheckedStore,
  openRecoveredStore,
  readClaim,
  readClaims,
  readOutcome,
  reconcileOutcome,
  reconcileStellarOutcome,
  recoveryCheckpoint,
} from './sqlite_claim_fixture.mjs';
import { buildUnsigned, candidate, paymentHash, paymentResultXdr } from './stellar_payment_fixture.mjs';

const [approved, separatelyApproved] = approvals;
const workerEntry = new URL('./sqlite_claim_worker.mjs', import.meta.url);

function fixture(t) {
  const tempRoot = realpathSync(tmpdir());
  const directory = mkdtempDisposableSync(join(tempRoot, 'nc-claim-recovery-'));
  assert.equal(dirname(realpathSync(directory.path)), tempRoot);
  const path = join(directory.path, 'claims.db');
  const workers = [];
  t.after(async () => {
    await Promise.all(workers.map(worker => worker.stop()));
    directory.remove();
  });
  createStore(path);
  return { path, inDirectory: name => join(directory.path, name), workers };
}

function requestWorker(child, message) {
  return new Promise((resolve, reject) => {
    const onMessage = response => {
      cleanup();
      resolve(response);
    };
    const onExit = (code, signal) => {
      cleanup();
      reject(new Error(`Claim worker stopped before replying (${code ?? signal})`));
    };
    const cleanup = () => {
      child.off('message', onMessage);
      child.off('exit', onExit);
    };
    child.once('message', onMessage);
    child.once('exit', onExit);
    child.send(message, error => {
      if (error) {
        cleanup();
        reject(error);
      }
    });
  });
}

async function workerFor(state, {
  path = state.path, trustedHistory = [], simulatedEndpoint, requireStandbyAck = false,
} = {}) {
  const child = fork(workerEntry, { execArgv: [] });
  const exited = new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('exit', (code, signal) => resolve({ code, signal }));
  });
  const worker = {
    claim: (request, stopBeforeCommit = false) => requestWorker(child, { request, stopBeforeCommit }),
    confirmStandby: standbyAck => requestWorker(child, { standbyAck }),
    async stop() {
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
      return exited;
    },
  };
  state.workers.push(worker);
  assert.deepEqual(
    await requestWorker(child, { path, trustedHistory, simulatedEndpoint, requireStandbyAck }),
    { phase: 'ready' },
  );
  return worker;
}

test('only one of two SQLite processes can commit a claim', { timeout: 15000 }, async t => {
  const state = fixture(t);
  const workers = await Promise.all([workerFor(state), workerFor(state)]);
  const attempts = await Promise.all(workers.map(worker => worker.claim(approved)));
  assert.deepEqual(attempts.map(attempt => attempt.result).sort(), ['already_claimed', 'claimed']);
  assert.ok(attempts.every(attempt => attempt.phase === 'committed'));
  using db = openCheckedStore(state.path, [approved]);
  assert.deepEqual(readClaims(db), [approved]);
});

test('a process crash before commit leaves the approval available', { timeout: 15000 }, async t => {
  const state = fixture(t);
  const worker = await workerFor(state);
  assert.deepEqual(await worker.claim(approved, true), { phase: 'staged', result: 'claimed' });
  assert.equal((await worker.stop()).signal, 'SIGKILL');
  using db = openCheckedStore(state.path, []);
  assert.deepEqual(readClaims(db), []);
  assert.equal(insertClaim(db, approved), 'claimed');
});

test('a committed claim survives a process crash without a clean close', { timeout: 15000 }, async t => {
  const state = fixture(t);
  const worker = await workerFor(state);
  assert.deepEqual(await worker.claim(approved), { phase: 'committed', result: 'claimed' });
  assert.equal((await worker.stop()).signal, 'SIGKILL');
  using db = openCheckedStore(state.path, [approved]);
  assert.equal(insertClaim(db, approved), 'already_claimed');
});

test('an older backup stays closed until missing claims are restored from trusted history', async t => {
  const state = fixture(t);
  const restoredPath = state.inDirectory('older-backup.db');
  {
    using backupSource = openCheckedStore(state.path, []);
    await backup(backupSource, restoredPath);
  }

  const worker = await workerFor(state);
  assert.deepEqual(await worker.claim(approved), { phase: 'committed', result: 'claimed' });
  assert.equal((await worker.stop()).signal, 'SIGKILL');

  // The test operator constructs this verified history from the observed
  // durable claim. A restored copy cannot produce its own recovery evidence.
  const trustedHistory = [approved];
  assert.throws(() => openCheckedStore(restoredPath), /history_required/);
  assert.throws(() => openCheckedStore(restoredPath, trustedHistory), /reconciliation_required/);
  {
    using restored = openCheckedStore(restoredPath, trustedHistory, { reconcile: true });
    assert.deepEqual(readClaims(restored), trustedHistory);
  }
  using reopened = openCheckedStore(restoredPath, trustedHistory);
  assert.equal(insertClaim(reopened, approved), 'already_claimed');
  assert.equal(insertClaim(reopened, separatelyApproved), 'claimed');
});

test('divergent or invalid trusted history cannot open the recovery path', t => {
  const state = fixture(t);
  {
    using db = openCheckedStore(state.path, []);
    assert.equal(insertClaim(db, approved), 'claimed');
  }
  assert.throws(() => openCheckedStore(state.path, [separatelyApproved], { reconcile: true }), /history_diverged/);
  assert.throws(
    () => openCheckedStore(state.path, [approved, separatelyApproved, approved], { reconcile: true }),
    /history_invalid/,
  );
  using db = openCheckedStore(state.path, [approved]);
  assert.deepEqual(readClaims(db), [approved]);
});

test('a frozen recovery checkpoint detects missing claims and rejects an older recovery epoch', async t => {
  const state = fixture(t);
  const restoredPath = state.inDirectory('backup-with-prefix.db');
  const fullHistory = [approved, separatelyApproved];
  {
    using source = openCheckedStore(state.path, []);
    assert.equal(insertClaim(source, approved), 'claimed');
    await backup(source, restoredPath);
    assert.equal(insertClaim(source, separatelyApproved), 'claimed');
    assert.deepEqual(readClaims(source), fullHistory);
  }

  // Two separate temp roots model the database restore and the coordinator.
  // The issuer's observation of both claims is supplied by the test.
  const tempRoot = realpathSync(tmpdir());
  const control = mkdtempDisposableSync(join(tempRoot, 'nc-claim-checkpoint-'));
  assert.equal(dirname(realpathSync(control.path)), tempRoot);
  t.after(() => control.remove());
  const checkpointPath = join(control.path, 'checkpoint.json');
  const olderCheckpointPath = join(control.path, 'older-checkpoint.json');
  const wrongScopePath = join(control.path, 'other-scope.json');
  const recovery = { scope: 'fixture-testnet-claims', epoch: 'fixture-recovery-2' };
  const writeCheckpoint = (path, epochAndScope, history) => {
    writeFileSync(path, JSON.stringify(recoveryCheckpoint(epochAndScope, history)), { flag: 'wx' });
  };
  writeCheckpoint(checkpointPath, recovery, fullHistory);
  writeCheckpoint(olderCheckpointPath, { ...recovery, epoch: 'fixture-recovery-1' }, [approved]);
  writeCheckpoint(wrongScopePath, { ...recovery, scope: 'other-fixture-claims' }, fullHistory);

  assert.throws(
    () => openRecoveredStore(restoredPath, fullHistory, join(control.path, 'missing.json'), recovery),
    { code: 'ENOENT' },
  );
  for (const [history, checkpoint] of [
    [[approved], checkpointPath],
    [[separatelyApproved], checkpointPath],
    [[separatelyApproved, approved], checkpointPath],
    [[approved], olderCheckpointPath],
    [fullHistory, wrongScopePath],
  ]) {
    assert.throws(
      () => openRecoveredStore(restoredPath, history, checkpoint, recovery),
      /checkpoint_mismatch/,
    );
  }
  {
    using unchanged = openCheckedStore(restoredPath, [approved]);
    assert.deepEqual(readClaims(unchanged), [approved]);
  }
  using restored = openRecoveredStore(restoredPath, fullHistory, checkpointPath, recovery);
  assert.deepEqual(readClaims(restored), fullHistory);
  assert.equal(insertClaim(restored, approved), 'already_claimed');
  assert.equal(insertClaim(restored, separatelyApproved), 'already_claimed');
});

test('a lost response can be reconciled after recovery without another dispatch', {
  timeout: 15000,
}, async t => {
  const state = fixture(t);
  const restoredPath = state.inDirectory('backup-before-dispatch.db');
  const tempRoot = realpathSync(tmpdir());
  const endpoint = mkdtempDisposableSync(join(tempRoot, 'nc-claim-endpoint-'));
  assert.equal(dirname(realpathSync(endpoint.path)), tempRoot);
  t.after(() => endpoint.remove());
  const checkpointPath = join(endpoint.path, 'checkpoint.json');
  const simulatedEndpoint = {
    attemptsPath: join(endpoint.path, 'attempts.ndjson'),
    responsePath: state.inDirectory('response.json'),
  };
  const recovery = { scope: 'fixture-testnet-claims', epoch: 'fixture-lost-response-recovery' };
  const expectedHash = paymentHash(candidate.plan, candidate.envelope, candidate.network);
  assert.match(expectedHash, /^[0-9a-f]{64}$/);
  assert.equal(approved.transactionId, expectedHash);
  assert.notEqual(separatelyApproved.transactionId, expectedHash);
  {
    using source = openCheckedStore(state.path, []);
    await backup(source, restoredPath);
  }
  {
    using olderCopy = openCheckedStore(restoredPath, []);
    assert.deepEqual(readClaims(olderCopy), []);
  }

  const worker = await workerFor(state, { simulatedEndpoint });
  const wrongHash = { ...approved, transactionId: separatelyApproved.transactionId };
  assert.deepEqual(await worker.claim(wrongHash), { phase: 'committed', result: 'approval_missing' });
  assert.equal(existsSync(simulatedEndpoint.attemptsPath), false);
  assert.deepEqual(await worker.claim(approved), { phase: 'before_response_record', result: 'claimed' });
  assert.equal(existsSync(simulatedEndpoint.responsePath), false);
  assert.equal((await worker.stop()).signal, 'SIGKILL');

  // Read frozen claim history from the surviving authority, outside the
  // restored copy. The endpoint log is only a witness of the simulated call.
  let trustedHistory;
  {
    using authority = new DatabaseSync(state.path, { readOnly: true });
    trustedHistory = readClaims(authority);
  }
  assert.deepEqual(trustedHistory, [approved]);
  const originalAttempts = readFileSync(simulatedEndpoint.attemptsPath, 'utf8');
  assert.equal(originalAttempts, JSON.stringify(approved) + '\n');
  assert.equal(existsSync(simulatedEndpoint.responsePath), false);
  writeFileSync(checkpointPath, JSON.stringify(recoveryCheckpoint(recovery, trustedHistory)), { flag: 'wx' });
  assert.throws(() => openRecoveredStore(restoredPath, [], checkpointPath, recovery), /checkpoint_mismatch/);
  assert.throws(() => openRecoveredStore(restoredPath, [wrongHash], checkpointPath, recovery), /history_invalid/);
  const succeeded = { ...approved, final: true, outcome: 'succeeded' };
  const failed = { ...approved, final: true, outcome: 'failed' };
  const rpcSuccess = {
    status: 'SUCCESS',
    txHash: expectedHash,
    feeBump: false,
    oldestLedger: 10,
    ledger: 11,
    latestLedger: 12,
    envelopeXdr: candidate.envelope,
    resultXdr: paymentResultXdr(true),
  };
  {
    using olderCopy = openCheckedStore(restoredPath, []);
    assert.equal(reconcileStellarOutcome(olderCopy, approved.operationId, candidate.network, [rpcSuccess]), null);
    assert.deepEqual(readClaims(olderCopy), []);
  }
  const cases = [
    { name: 'confirmed success', statuses: [succeeded], expected: 'succeeded' },
    { name: 'confirmed failure', statuses: [failed], expected: 'failed' },
    { name: 'missing status', statuses: [], expected: 'outcome_unknown' },
    {
      name: 'wrong operation',
      statuses: [{ ...succeeded, operationId: separatelyApproved.operationId }],
      expected: 'outcome_unknown',
    },
    { name: 'wrong transaction', statuses: [{ ...succeeded, transactionId: 'other' }], expected: 'outcome_unknown' },
    { name: 'wrong network', statuses: [{ ...succeeded, network: 'other' }], expected: 'outcome_unknown' },
    {
      name: 'wrong ActionPlan',
      statuses: [{ ...succeeded, actionPlanHash: '0'.repeat(64) }],
      expected: 'outcome_unknown',
    },
    { name: 'non-final status', statuses: [{ ...succeeded, final: false }], expected: 'outcome_unknown' },
    { name: 'conflicting statuses', statuses: [succeeded, failed], expected: 'outcome_unknown' },
    { name: 'matching Stellar success', rpcResults: [rpcSuccess], expected: 'succeeded' },
    {
      name: 'matching Stellar failure',
      rpcResults: [{ ...rpcSuccess, status: 'FAILED', resultXdr: paymentResultXdr(false) }],
      expected: 'failed',
    },
    { name: 'Stellar NOT_FOUND', rpcResults: [{ status: 'NOT_FOUND' }], expected: 'outcome_unknown' },
    {
      name: 'Stellar result with a different envelope',
      rpcResults: [{ ...rpcSuccess, envelopeXdr: buildUnsigned({ sourceSequence: '2' }) }],
      expected: 'outcome_unknown',
    },
  ];
  for (const [index, { name, statuses, rpcResults, expected }] of cases.entries()) {
    await t.test(name, async () => {
      const path = state.inDirectory(`recovered-${index}.db`);
      copyFileSync(restoredPath, path);
      {
        using restored = openRecoveredStore(path, trustedHistory, checkpointPath, recovery);
        assert.deepEqual(readClaims(restored), [approved]);
        assert.equal(readOutcome(restored, approved.operationId), 'outcome_unknown');
        const outcome = rpcResults
          ? reconcileStellarOutcome(restored, approved.operationId, candidate.network, rpcResults)
          : reconcileOutcome(restored, approved.operationId, statuses);
        assert.equal(outcome, expected);
        assert.equal(readFileSync(simulatedEndpoint.attemptsPath, 'utf8'), originalAttempts);
      }

      const restarted = await workerFor(state, { path, trustedHistory, simulatedEndpoint });
      assert.deepEqual(await restarted.claim(approved), { phase: 'committed', result: 'already_claimed' });
      await restarted.stop();
      using reopened = openCheckedStore(path, trustedHistory);
      assert.equal(readOutcome(reopened, approved.operationId), expected);
      assert.deepEqual(readClaim(reopened, approved.operationId), approved);
      assert.equal(readFileSync(simulatedEndpoint.attemptsPath, 'utf8'), originalAttempts);
      assert.equal(existsSync(simulatedEndpoint.responsePath), false);
    });
  }
});

test('a confirmed standby alone denies a second dispatch after primary loss', {
  timeout: 15000,
}, async t => {
  const primary = fixture(t);
  const standby = fixture(t);
  const simulatedEndpoint = {
    attemptsPath: standby.inDirectory('attempts.ndjson'),
    responsePath: primary.inDirectory('response.json'),
  };
  const worker = await workerFor(primary, { simulatedEndpoint, requireStandbyAck: true });
  assert.deepEqual(await worker.claim(approved), { phase: 'awaiting_standby', attempt: approved });
  assert.equal(existsSync(simulatedEndpoint.attemptsPath), false);

  // The coordinator models synchronous replication with an independent
  // commit. A local primary commit alone does not release the call.
  {
    using replica = openCheckedStore(standby.path, []);
    assert.equal(insertClaim(replica, approved), 'claimed');
  }
  let committedOnStandby;
  {
    using replica = openCheckedStore(standby.path, [approved]);
    committedOnStandby = readClaim(replica, approved.operationId);
  }
  assert.deepEqual(
    await worker.confirmStandby(committedOnStandby),
    { phase: 'before_response_record', result: 'claimed' },
  );
  assert.equal((await worker.stop()).signal, 'SIGKILL');
  renameSync(primary.path, primary.inDirectory('retired-primary.db'));
  assert.equal(existsSync(primary.path), false);
  assert.equal(existsSync(simulatedEndpoint.responsePath), false);

  const restarted = await workerFor(standby, { trustedHistory: [committedOnStandby], simulatedEndpoint });
  assert.deepEqual(await restarted.claim(approved), { phase: 'committed', result: 'already_claimed' });
  await restarted.stop();
  assert.equal(existsSync(primary.path), false);
  assert.equal(existsSync(simulatedEndpoint.responsePath), false);
  assert.equal(readFileSync(simulatedEndpoint.attemptsPath, 'utf8'), JSON.stringify(approved) + '\n');
  using replica = openCheckedStore(standby.path, [approved]);
  assert.equal(readOutcome(replica, approved.operationId), 'outcome_unknown');
});

for (const { name, standbyClaim, promotionError } of [
  { name: 'missing standby claim', standbyClaim: null, promotionError: /reconciliation_required/ },
  { name: 'different standby claim', standbyClaim: separatelyApproved, promotionError: /history_diverged/ },
]) {
  test(`${name} leaves dispatch and failover closed`, { timeout: 15000 }, async t => {
    const primary = fixture(t);
    const standby = fixture(t);
    const simulatedEndpoint = {
      attemptsPath: standby.inDirectory('attempts.ndjson'),
      responsePath: primary.inDirectory('response.json'),
    };
    const worker = await workerFor(primary, { simulatedEndpoint, requireStandbyAck: true });
    assert.deepEqual(await worker.claim(approved), { phase: 'awaiting_standby', attempt: approved });
    let acknowledgement = null;
    if (standbyClaim) {
      using replica = openCheckedStore(standby.path, []);
      assert.equal(insertClaim(replica, standbyClaim), 'claimed');
      acknowledgement = readClaim(replica, standbyClaim.operationId);
    }
    assert.deepEqual(await worker.confirmStandby(acknowledgement), { phase: 'standby_unconfirmed' });
    await worker.stop();
    renameSync(primary.path, primary.inDirectory('retired-primary.db'));

    assert.throws(() => openCheckedStore(standby.path, [approved]), promotionError);
    const expected = standbyClaim ? [standbyClaim] : [];
    using replica = openCheckedStore(standby.path, expected);
    assert.deepEqual(readClaims(replica), expected);
    assert.equal(existsSync(simulatedEndpoint.attemptsPath), false);
    assert.equal(existsSync(simulatedEndpoint.responsePath), false);
  });
}

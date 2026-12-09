import { isDeepStrictEqual } from 'node:util';
import { appendFileSync, writeFileSync } from 'node:fs';
import { insertClaim, openCheckedStore, readClaim } from './sqlite_claim_fixture.mjs';

process.once('message', ({ path, trustedHistory, simulatedEndpoint, requireStandbyAck }) => {
  const db = openCheckedStore(path, trustedHistory);
  function simulateDispatch(attempt) {
    // The endpoint records every attempt, including repeats. Hold the
    // simulated response in memory at the point before local recording.
    appendFileSync(simulatedEndpoint.attemptsPath, JSON.stringify(attempt) + '\n', { flush: true });
    const response = { transactionId: attempt.transactionId, status: 'fixture_accepted' };
    process.once('message', message => {
      if (message.recordResponse !== true) return;
      writeFileSync(simulatedEndpoint.responsePath, JSON.stringify(response), { flush: true });
      process.send({ phase: 'response_recorded' });
    });
    process.send({ phase: 'before_response_record', result: 'claimed' });
  }

  // Keep the connection alive so the parent can terminate the child without
  // allowing SQLite to close normally.
  function claim({ request, stopBeforeCommit }) {
    db.exec('BEGIN IMMEDIATE');
    const result = insertClaim(db, request);
    if (stopBeforeCommit) {
      process.send({ phase: 'staged', result });
      return;
    }
    db.exec('COMMIT');
    if (simulatedEndpoint && result === 'claimed') {
      const attempt = readClaim(db, request.operationId);
      process.off('message', claim);
      if (requireStandbyAck) {
        process.once('message', ({ standbyAck }) => {
          if (!isDeepStrictEqual(standbyAck, attempt)) {
            process.send({ phase: 'standby_unconfirmed' });
            return;
          }
          simulateDispatch(attempt);
        });
        process.send({ phase: 'awaiting_standby', attempt });
      } else {
        simulateDispatch(attempt);
      }
      return;
    }
    process.send({ phase: 'committed', result });
  }
  process.on('message', claim);
  process.send({ phase: 'ready' });
});

import { appendFileSync, writeFileSync } from 'node:fs';
import { insertClaim, openCheckedStore, readClaim } from './sqlite_claim_fixture.mjs';

process.once('message', ({ path, trustedHistory, simulatedEndpoint }) => {
  const db = openCheckedStore(path, trustedHistory);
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
      // The endpoint records every attempt, including repeats. Hold the
      // simulated response in memory at the point before local recording.
      const attempt = readClaim(db, request.operationId);
      appendFileSync(simulatedEndpoint.attemptsPath, JSON.stringify(attempt) + '\n', { flush: true });
      const response = { transactionId: attempt.transactionId, status: 'fixture_accepted' };
      process.off('message', claim);
      process.once('message', () => {
        writeFileSync(simulatedEndpoint.responsePath, JSON.stringify(response), { flush: true });
        process.send({ phase: 'response_recorded' });
      });
      process.send({ phase: 'before_response_record', result });
      return;
    }
    process.send({ phase: 'committed', result });
  }
  process.on('message', claim);
  process.send({ phase: 'ready' });
});

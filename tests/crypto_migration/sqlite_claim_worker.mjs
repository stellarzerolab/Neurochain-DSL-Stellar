import { insertClaim, openCheckedStore } from './sqlite_claim_fixture.mjs';

process.once('message', ({ path, trustedHistory }) => {
  const db = openCheckedStore(path, trustedHistory);
  // Keep the connection alive so the parent can terminate the child without
  // allowing SQLite to close normally.
  process.on('message', ({ request, stopBeforeCommit }) => {
    db.exec('BEGIN IMMEDIATE');
    const result = insertClaim(db, request);
    if (stopBeforeCommit) {
      process.send({ phase: 'staged', result });
      return;
    }
    db.exec('COMMIT');
    process.send({ phase: 'committed', result });
  });
  process.send({ phase: 'ready' });
});

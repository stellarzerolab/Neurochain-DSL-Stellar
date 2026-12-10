# Evaluator cutover and replay protection

The July 2026 testnet record and the current offline fixtures use different
evaluator images and verifier selectors. Their archived and current journals
bind the same ActionPlan and policy for each scenario. Their audit nullifiers
differ because the V1 derivation includes the evaluator image, ActionPlan
hash, policy commitment, and private audit nonce. The contract stores the
nullifier under its own contract instance. This gives receipt-level replay
protection within that instance. Policy approval, proof verification, and
receipt consumption leave execution subject to a separate capability gate.

The [historical record](testnet.json) records read-only verification at the
time of the trial. A listed nullifier identifies a receipt. A successful
consume and its final ledger outcome require separate evidence.

## Proposed execution boundary

Use the existing separate approval and capability boundary as the authority
for one-time operation identity. The trusted approval issuer binds one
operation ID to the exact approved request in its execution domain, including
the network and ActionPlan digest. Re-evaluating that operation or producing a
new proof keeps the same operation ID. A deliberate repeat of an identical
request requires a new separately issued approval and ID. Treat caller-chosen
IDs and a digest alone as insufficient evidence of approval.

The gate claims the operation atomically before an authorized attempt can
start. It rejects a reused ID and an ID whose bound request differs.
Concurrent callers and both evaluator versions share that gate and its
authoritative state. The proof's Image ID, selector, policy decision, and
nullifier remain evidence. The active verifier and policy still have to pass
their own checks. Preserve claims for the entire time an approval can be used
or reissued, including restores. A missing, archived, or uncertain record
requires resolution before a previously issued operation can continue.

## Cutover order

1. Keep the new execution path closed. Disable legacy execution eligibility
   and freeze legacy consumes in the migration scope. Confirm the freeze at
   a final ledger boundary before taking a snapshot or importing history.
   The public ability to read a historical proof is independent of route
   eligibility.
2. Reconcile all in-scope legacy consumes, approval claims, and execution
   attempts through that boundary against authoritative records. Old journals
   have no operation ID. Carry forward a trusted mapping only when the exact
   historical operation and its outcome can be established. Hold unmatched,
   pending, and unknown operations for reconciliation. Include archived
   entries and verify restored state before relying on negative lookups.
   Keep the migration scope closed if a complete freeze or reconciliation
   cannot be verified.
3. Validate the rebuilt evaluator against the bundled Image ID and pin the
   intended verifier and application hashes. Prove the old selector and
   evaluator are ineligible on every active route. Require the tests below
   before opening the new path for the reconciled scope.

If rollout must stop after activation, close execution first and preserve the
shared claims. Any replacement route must use the same claim state and pass
the current verifier policy.

## Acceptance cases for the next implementation

| Case | Expected result |
| --- | --- |
| A consumed or already claimed operation gets a proof from the new evaluator | The shared gate rejects the new attempt even though the proof nullifier differs. |
| Two requests try to claim one operation concurrently | Exactly one claim succeeds. |
| The request, network, or ActionPlan digest changes under an existing approval ID | The gate rejects the changed request without creating a claim. |
| The same request is deliberately approved again as a distinct operation | The new approval and ID are evaluated separately. |
| An older operation lacks a trusted mapping or its outcome is unknown | The affected operation stays closed pending reconciliation. |
| The consumed history is unavailable, archived, or fails restore validation | The affected migration scope stays closed. |
| Rollout stops after a claim is written | The claim survives rollback and a later replacement route. |
| A legacy selector or retired image is submitted to the active verifier | Verification fails before capability access. |
| A proof verifies read-only, needs approval, or is blocked | It creates no execution capability and makes no execution claim. |

## Offline evidence

Run the local operation claim tests from the repository root.

```powershell
cargo test --offline --locked --release --manifest-path hackathons/stellar-real-world-zk/soroban/Cargo.toml --test evaluator_cutover
```

The test uses the archived and current approved journals with one trusted
approval fixture. It checks claim preservation when the active image changes,
two concurrent attempts, fail-closed history and approval lookups, exact
request binding, and separately approved repeats. The store is in memory.
`groth16_proof` separately covers current cryptographic verification, selector
routing, and same-instance consumption. Migration still needs authoritative
history, a durable atomic claim store, and evidence for the cutover steps above.
Production state migration, execution, and deployment require separate approval.

### SQLite recovery pilot

Run the one-host storage test with Node.js 24.19+ on the Node 24 line.

```powershell
node --test tests/crypto_migration/sqlite_claim_recovery.test.mjs
```

The test uses the built-in SQLite module and temporary local databases. Two
processes share one store with a unique constraint on the approved operation
ID. The test stops a child with an open transaction and again after commit.
Only the committed claim survives. A separate test restores a backup taken
before the claim and keeps it closed until the missing claim is reconciled
from an independently supplied and complete history fixture. A divergent
history or a partially failed import leaves the store closed.

The pilot models the recovery input supplied by a trusted operator.
Production needs an authoritative claim history outside the backup's
rollback boundary. The database cannot detect a stale restore on its own.
The checkpoint test models a recovery coordinator that freezes the scope,
pins the current recovery epoch, and retains an ordered claim count and
SHA-256 digest of the history outside the restored database. Missing or
reordered claims and checkpoints for an older epoch or another scope keep
the database closed. Only matching evidence can start reconciliation.

The digest checks equality with the expected history. Production still has
to establish the issuer's authority, the latest epoch, and the checkpoint's
durable coverage of every claim that could have reached execution. Keep
both source and restored execution gates closed if any of these are
uncertain. The separate directories in this test model the trust boundary.

The lost-response test commits a claim, records a simulated call in a
separate append-only test file, and terminates the worker before it records
the response. It uses the surviving original database as the fixture for
authoritative claim history. The old copy rejects incomplete history.
After recovery and worker restart, the same approval returns
`already_claimed` and the simulated endpoint still has exactly one attempt.
The endpoint records every attempt and performs no deduplication.

The same test reopens the recovered copy with each simulated status. A
single final result resolves `outcome_unknown` to `succeeded` or `failed`
when the transaction identifier, network, operation, and ActionPlan digest
match the reserved attempt. Missing, mismatched, non-final, and conflicting
results keep the outcome unknown. Every case retains the claim and leaves
the recorded call count at one, even after restart. A later attempt after
failure requires a new approval.

The SQLite pilot exercises process termination with SQLite durability enabled.
Host power loss and a real restore procedure remain outside the test evidence.

### Single native XLM payment status

Both offline tests use the same unsigned 5 XLM fixture and compute its
Stellar transaction hash. The SQLite test binds that hash to the operation,
network, and approved ActionPlan before the simulated call. The recovery
checkpoint includes the hash. Restoring an older copy preserves the binding
from the surviving claim history. Status evidence alone cannot create a
claim, and a different hash under the same approval is rejected.

For this one payment path, use an operator-controlled or explicitly trusted
read-only RPC source. Check the expected passphrase with
[`getNetwork`](https://developers.stellar.org/docs/data/apis/rpc/api-reference/methods/getNetwork)
on the configured source. Use
[`getTransaction`](https://developers.stellar.org/docs/data/apis/rpc/api-reference/methods/getTransaction)
with the stored hash. Only an included transaction with the matching hash,
decoded envelope, and consistent payment result resolves the outcome in
this reference. Fee-bump envelopes and other transaction forms remain
outside its scope. `NOT_FOUND`, including expired RPC retention, errors,
or inconsistent evidence leave the claim reserved and the outcome unknown.
The result relies on the configured source's integrity and retention.

```powershell
node --test tests/crypto_migration/stellar_payment_approval.test.mjs tests/crypto_migration/sqlite_claim_recovery.test.mjs
```

The tests use the installed facilitator SDK to construct unsigned XDR
locally and decode simulated RPC results. The recovery test checks that
matching success and failure can resolve the stored attempt after a
restart. Missing or mismatched evidence leaves the outcome unknown.
Each case retains the claim and the simulated receiver records one call.
A production claim authority and a live read-only source need separate
validation.

### Offline standby failover

The failover test models a synchronous commit with two separate SQLite
databases. The worker waits for the standby's exact claim before recording
the simulated call. The test stops that worker before the response is
recorded and moves the primary database out of the active path. A worker
started against the standby returns `already_claimed`. The call log still
contains one entry and the outcome remains `outcome_unknown`.

A missing or mismatched standby claim leaves the call log empty and prevents
promotion against the expected history. These fast tests use an explicit
local acknowledgement to model replication.

```powershell
node --test --test-name-pattern standby tests/crypto_migration/sqlite_claim_recovery.test.mjs
```

The PostgreSQL 16 smoke test uses real streaming WAL replication and
`remote_apply`. It waits for the synchronous standby, confirms the exact
claim there, and records one simulated call. It stops the primary immediately,
moves the primary data out of the active path, and promotes the standby.
The same claim command on the promoted standby returns `already_claimed`.
The transaction hash survives and the outcome remains `outcome_unknown`.

The test uses a distinct write probe which rolls back its test row. It checks
that promotion is refused while the old primary can write, then hides its
original client socket. The original route fails while a second socket still
accepts writes, and promotion remains blocked. Promotion requires the old
process to stop, its data path to be retired, and both old socket entries to
be absent.

Even after the old process stops, promotion is refused until a deny-all
local authentication rule is saved in the retired data. The test promotes
the standby, starts that same retired cluster, and recreates
both socket entries. Both reject the write probe at authentication. The
promoted standby accepts a fresh write probe and still refuses the original
claim. This uses disposable PostgreSQL state inside the test container.

Run from the repository root with the pinned image already present in WSL
Docker, and the same installed Stellar SDK as the Node tests. The container
uses only Unix sockets and temporary storage. The invocation does not pull
an image or expose a port.

```powershell
$hash = node --input-type=module -e "import { approvals } from './tests/crypto_migration/sqlite_claim_fixture.mjs'; console.log(approvals[0].transactionId)"
if ($LASTEXITCODE -ne 0 -or $hash -notmatch '^[0-9a-f]{64}$') { throw 'Invalid fixture hash' }
$image = 'stellar/quickstart@sha256:3b98cc624a235215bbb2dedd18bd3ec3a498053b6b6533533b6a0d94354a7885'
Get-Content -Raw -LiteralPath 'tests/crypto_migration/postgres_claim_failover.sh' |
  wsl.exe --exec docker run -i --pull=never --rm --network none --read-only --user postgres --tmpfs /tmp:rw,nosuid,nodev,size=512m --env "NC_TEST_TX_HASH=$hash" --entrypoint /bin/bash $image -c 'set -o pipefail; export PATH=/usr/lib/postgresql/16/bin:$PATH; sed "s/[[:cntrl:]]$//" | timeout 75s bash -se'
if ($LASTEXITCODE -ne 0) { throw 'PostgreSQL failover smoke failed' }
```

Inside one test host, the test verifies the promotion decision during local
route loss and the persistence of the fixture quarantine across restart.
Independent failure domains, a real network partition, and operator-led
production fencing remain separate acceptance checks.

### Failover across two networked PostgreSQL test nodes

Run the network and rejoin test from the repository root in WSL with the
cached image and installed Stellar SDK used above. Two PostgreSQL
containers have separate volumes. An observer exercises the client route and
holds the simulated-call log. The Docker host manages two internal bridge
networks. The test publishes no ports and pulls no images.

```powershell
$hash = node --input-type=module -e "import { approvals } from './tests/crypto_migration/sqlite_claim_fixture.mjs'; console.log(approvals[0].transactionId)"
if ($LASTEXITCODE -ne 0 -or $hash -notmatch '^[0-9a-f]{64}$') { throw 'Invalid fixture hash' }
$path = wsl.exe --exec wslpath -a (Resolve-Path -LiteralPath 'tests/crypto_migration/postgres_network_failover.sh').Path
if ($LASTEXITCODE -ne 0 -or !$path) { throw 'Could not resolve the WSL test path' }
wsl.exe --exec bash -c 'set -e; script=$(mktemp); trap "rm -f -- \"$script\"" EXIT; sed "s/[[:cntrl:]]$//" "$1" > "$script"; timeout --kill-after=45s 180s bash "$script" "$2" </dev/null' bash $path $hash
if ($LASTEXITCODE -ne 0) { throw 'PostgreSQL network failover failed' }
```

The runner waits for synchronous WAL replication and checks the exact
claim on the standby before logging the simulated call. It detaches the
primary from the replication network and requires a failed TCP write probe
on that route alongside a successful write probe on the client network.
Promotion must remain blocked in that state.

The controller then detaches the primary from the client network and checks
through the host Docker socket that the old container has zero network
attachments. It rechecks the exact standby row before promotion. The
observer can write to the new primary. The old container restarts with
the same volume, remains detached, and its two former TCP endpoints reject
the probes. A probe through its isolated Unix socket establishes that
PostgreSQL really restarted and can still write locally. The observer
retries the original operation through the new primary and sees
`already_claimed`. The replicated transaction hash and `outcome_unknown`
remain unchanged and the log contains one simulated call.

To return the old node, the runner moves its old data out of the active
path. It takes a fresh physical backup from the promoted primary, copies
it through the host control channel, and verifies it on the detached node
with `pg_verifybackup`. The rebuilt cluster starts with `standby.signal`
and an empty TCP listen address. Its local socket must report recovery,
show both the exact claim and the marker written after promotion, and
reject an insert as read-only.

Only the replication network is then attached to the rebuilt node. A
second marker written through the primary with `remote_apply` must appear
on the rebuilt standby. The test confirms synchronous streaming from the
promoted primary, the continued absence of the old client route, and the
same single-call result after rejoin. The client network stays detached.

Both database nodes share one Docker host, which can reattach either node
through its trusted control channel. The test verifies a fresh physical
rebuild under fencing in this topology. A separate two-host test must
exercise the actual external fence and confirm that it persists through
host restart and control-plane failure.

[Stellar contract state archival](https://developers.stellar.org/docs/learn/fundamentals/contract-development/storage/state-archival)

#!/usr/bin/env bash
set -euo pipefail

# Run inside an isolated test container with PostgreSQL tools on PATH.
# Both servers accept only local Unix socket connections.
unset PGHOST PGHOSTADDR PGPORT PGUSER PGDATABASE PGSERVICE PGSERVICEFILE PGOPTIONS PGPASSWORD
export LC_ALL=C
umask 077
root=$(mktemp -d /tmp/nc-pg-failover.XXXXXX)
primary_data="$root/primary"
retired_data="$root/retired-primary"
standby_data="$root/standby"
primary_socket="$root/p"
primary_probe_socket="$root/probe"
disconnected_socket="$root/disconnected"
standby_socket="$root/s"
quarantine_rule='local all all reject'
mkdir "$primary_socket" "$primary_probe_socket" "$standby_socket"

cleanup() {
  for data in "$primary_data" "$retired_data" "$standby_data"; do
    if [[ -f "$data/postmaster.pid" ]]; then
      pg_ctl -D "$data" -w -t 10 stop -m immediate >/dev/null 2>&1 || true
    fi
  done
}
trap cleanup EXIT

sql() {
  local socket=$1
  shift
  psql -X -qAt -v ON_ERROR_STOP=1 -h "$socket" -d postgres "$@"
}

initdb --no-locale --auth-local=peer --auth-host=reject -D "$primary_data" >/dev/null
pg_ctl -D "$primary_data" -l "$root/primary.log" -w -t 15 start \
  -o "-c listen_addresses='' -k $primary_socket,$primary_probe_socket" >/dev/null
sql "$primary_socket" <<'SQL'
CREATE TABLE claims (
  operation_id text PRIMARY KEY,
  tx_hash text NOT NULL CHECK (tx_hash ~ '^[0-9a-f]{64}$'),
  outcome text NOT NULL DEFAULT 'outcome_unknown'
);
SQL

pg_basebackup -d "host=$primary_socket application_name=nc_standby" \
  -D "$standby_data" --write-recovery-conf --wal-method=stream
pg_ctl -D "$standby_data" -l "$root/standby.log" -w -t 15 start \
  -o "-c listen_addresses='' -k $standby_socket" >/dev/null
sql "$primary_socket" -c "ALTER SYSTEM SET synchronous_standby_names = 'FIRST 1 (nc_standby)'"
sql "$primary_socket" -c 'SELECT pg_reload_conf()' >/dev/null

ready=false
for (( attempt=0; attempt<50; attempt++ )); do
  if [[ $(sql "$primary_socket" -c "SELECT count(*) FROM pg_stat_replication
    WHERE application_name = 'nc_standby' AND state = 'streaming' AND sync_state = 'sync'") == 1 ]]; then
    ready=true
    break
  fi
  sleep 0.1
done
[[ "$ready" == true ]]
[[ $(sql "$standby_socket" -c 'SELECT pg_is_in_recovery()') == t ]]

operation_id=fixture-operation-1
tx_hash=${NC_TEST_TX_HASH:?Expected the unsigned Stellar fixture hash}
[[ "$tx_hash" =~ ^[0-9a-f]{64}$ ]]
expected="$operation_id|$tx_hash|outcome_unknown"

claim() {
  sql "$1" -v op="$operation_id" -v tx="$tx_hash" <<'SQL'
SET synchronous_commit = 'remote_apply';
WITH claimed AS (
  INSERT INTO claims (operation_id, tx_hash) VALUES (:'op', :'tx')
  ON CONFLICT (operation_id) DO NOTHING
  RETURNING operation_id
)
SELECT CASE WHEN EXISTS (SELECT FROM claimed) THEN 'claimed' ELSE 'already_claimed' END;
SQL
}

# Bound the client wait externally. A cancelled synchronous commit can
# already be durable on the primary, so the exact standby row is required.
export -f sql claim
export operation_id tx_hash

attempt() {
  local result
  result=$(timeout 12s bash -c 'claim "$1"' bash "$1") || return
  if [[ "$result" == claimed ]]; then
    [[ $(sql "$2" -c 'SELECT operation_id, tx_hash, outcome FROM claims') == "$expected" ]] || return 1
    printf '%s\n' "$operation_id" >> "$root/attempts.log"
  fi
  printf '%s\n' "$result"
}

probe_write() {
  # A separate operation avoids confusing a uniqueness rejection with fencing.
  sql "$1" -v tx="$tx_hash" <<'SQL'
BEGIN;
SET LOCAL synchronous_commit = 'local';
INSERT INTO claims (operation_id, tx_hash) VALUES ('fixture-writer-probe', :'tx')
RETURNING operation_id;
ROLLBACK;
SQL
}

primary_fenced() {
  local probe_status=0
  # Require the old routes and process to be gone and the retired data fenced.
  # psql exit 2 indicates a connection failure, distinct from a SQL error.
  probe_write "$primary_socket" >"$root/old-writer-probe.log" 2>&1 || probe_status=$?
  [[ "$probe_status" == 2 ]] &&
    [[ ! -e "$primary_data" ]] &&
    [[ ! -S "$primary_socket/.s.PGSQL.5432" ]] &&
    [[ ! -S "$primary_probe_socket/.s.PGSQL.5432" ]] &&
    ! kill -0 "$primary_pid" 2>/dev/null &&
    [[ -f "$retired_data/pg_hba.conf" ]] &&
    [[ $(<"$retired_data/pg_hba.conf") == "$quarantine_rule" ]]
}

promote_if_fenced() {
  primary_fenced || return 3
  pg_ctl -D "$standby_data" -w -t 15 promote >/dev/null || return 1
}

assert_promotion_blocked() {
  local status=0
  promote_if_fenced || status=$?
  if [[ "$status" != 3 ]]; then
    printf 'Expected the fence to block promotion (status %s)\n' "$status" >&2
    return 1
  fi
  [[ $(sql "$standby_socket" -c 'SELECT pg_is_in_recovery()') == t ]]
}

read -r primary_pid < "$primary_data/postmaster.pid"
[[ "$primary_pid" =~ ^[1-9][0-9]*$ ]]
[[ $(attempt "$primary_socket" "$standby_socket") == claimed ]]
[[ $(probe_write "$primary_socket") == fixture-writer-probe ]]
assert_promotion_blocked

# Lose the original client route without stopping the old writer.
mv "$primary_socket" "$disconnected_socket"
disconnected_status=0
probe_write "$primary_socket" >"$root/disconnected-probe.log" 2>&1 || disconnected_status=$?
[[ "$disconnected_status" == 2 ]]
[[ $(probe_write "$primary_probe_socket") == fixture-writer-probe ]]
assert_promotion_blocked
mv "$disconnected_socket" "$primary_socket"

# No response is recorded. Stop the primary and remove its data from the
# active path before promoting the independently persisted replica.
pg_ctl -D "$primary_data" -w -t 15 stop -m immediate >/dev/null
mv "$primary_data" "$retired_data"
assert_promotion_blocked
# Persist a fixture-only quarantine on the retired cluster before promotion.
# Keep both of its original sockets unavailable to database clients after restart.
printf '%s\n' "$quarantine_rule" >"$retired_data/pg_hba.conf"
promote_if_fenced
[[ $(sql "$standby_socket" -c 'SELECT pg_is_in_recovery()') == f ]]
primary_fenced

# Restart the actual retired data and recreate both sockets. A connection
# must fail at authentication even though the old process and sockets exist.
pg_ctl -D "$retired_data" -l "$root/retired.log" -w -t 15 start \
  -o "-c listen_addresses='' -k $primary_socket,$primary_probe_socket" >/dev/null
pg_ctl -D "$retired_data" status >/dev/null
for socket in "$primary_socket" "$primary_probe_socket"; do
  [[ -S "$socket/.s.PGSQL.5432" ]]
  restart_status=0
  probe_write "$socket" >"$root/restarted-writer-probe.log" 2>&1 || restart_status=$?
  [[ "$restart_status" == 2 ]]
  grep -Fq 'pg_hba.conf rejects connection' "$root/restarted-writer-probe.log"
done

[[ $(probe_write "$standby_socket") == fixture-writer-probe ]]
[[ $(attempt "$standby_socket" "$standby_socket") == already_claimed ]]
[[ $(sql "$standby_socket" -c 'SELECT operation_id, tx_hash, outcome FROM claims') == "$expected" ]]
[[ $(cat "$root/attempts.log") == "$operation_id" ]]
printf '%s\n' 'promotion_blocked_while_primary_writable=true promotion_blocked_after_client_route_loss=true promotion_blocked_without_quarantine=true old_writer_unreachable=true restarted_old_writer_rejected=true new_writer_accepts_writes=true retry=already_claimed attempts=1 outcome=outcome_unknown'

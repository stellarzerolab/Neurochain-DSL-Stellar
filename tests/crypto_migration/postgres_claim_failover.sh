#!/usr/bin/env bash
set -euo pipefail

# Run inside an isolated test container with PostgreSQL tools on PATH.
# Both servers accept only local Unix socket connections.
unset PGHOST PGHOSTADDR PGPORT PGUSER PGDATABASE PGSERVICE PGSERVICEFILE PGOPTIONS PGPASSWORD
export LC_ALL=C
umask 077
root=$(mktemp -d /tmp/nc-pg-failover.XXXXXX)
primary_data="$root/primary"
standby_data="$root/standby"
primary_socket="$root/p"
standby_socket="$root/s"
mkdir "$primary_socket" "$standby_socket"

cleanup() {
  for data in "$primary_data" "$standby_data"; do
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
  -o "-c listen_addresses='' -k $primary_socket" >/dev/null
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

[[ $(attempt "$primary_socket" "$standby_socket") == claimed ]]

# No response is recorded. Stop the primary and remove its data from the
# active path before promoting the independently persisted replica.
pg_ctl -D "$primary_data" -w -t 15 stop -m immediate >/dev/null
mv "$primary_data" "$root/retired-primary"
[[ ! -e "$primary_data" ]]
[[ ! -S "$primary_socket/.s.PGSQL.5432" ]]
pg_ctl -D "$standby_data" -w -t 15 promote >/dev/null
[[ $(sql "$standby_socket" -c 'SELECT pg_is_in_recovery()') == f ]]
[[ $(attempt "$standby_socket" "$standby_socket") == already_claimed ]]
[[ $(sql "$standby_socket" -c 'SELECT operation_id, tx_hash, outcome FROM claims') == "$expected" ]]
[[ $(cat "$root/attempts.log") == "$operation_id" ]]
printf '%s\n' 'standby_promoted=true primary_offline=true retry=already_claimed attempts=1 outcome=outcome_unknown'

#!/usr/bin/env bash
set -euo pipefail

# Local Linux Docker only. All resources are disposable and owned by this run.
# psql uses stdin for test statements, so invoke Bash with the script as a file.
export LC_ALL=C
tx_hash=${1:?Pass the unsigned Stellar fixture hash}
[[ "$tx_hash" =~ ^[0-9a-f]{64}$ ]]
image='stellar/quickstart@sha256:3b98cc624a235215bbb2dedd18bd3ec3a498053b6b6533533b6a0d94354a7885'
pg=/usr/lib/postgresql/16/bin
data=/var/lib/postgresql/nc-failover
rebuilt_data=/var/lib/postgresql/nc-rebuilt-standby
rebuild_backup=/tmp/nc-rebuild-source
read -r run_id < /proc/sys/kernel/random/uuid
prefix="nc-pg-failover-$run_id"
replication="$prefix-replication"
clients="$prefix-clients"
primary_volume="$prefix-primary"
standby_volume="$prefix-standby"
containers=()
networks=()
volumes=()

docker_local() {
  docker --host unix:///var/run/docker.sock "$@"
}

cleanup() {
  local status=$? resource
  trap - EXIT
  for resource in "${containers[@]}"; do
    docker_local rm -f "$resource" >/dev/null || status=1
  done
  for resource in "${networks[@]}"; do
    docker_local network rm "$resource" >/dev/null || status=1
  done
  for resource in "${volumes[@]}"; do
    docker_local volume rm "$resource" >/dev/null || status=1
  done
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'printf "PostgreSQL network failover failed near line %s\n" "$LINENO" >&2' ERR

docker_local image inspect "$image" >/dev/null
for network in "$replication" "$clients"; do
  docker_local network create --driver bridge --internal "$network" >/dev/null
  networks+=("$network")
done
for volume in "$primary_volume" "$standby_volume"; do
  docker_local volume create "$volume" >/dev/null
  volumes+=("$volume")
done
primary=$(docker_local run -d --name "$prefix-primary" --pull=never --network "$replication" \
  --read-only --user postgres --tmpfs /tmp:rw,nosuid,nodev \
  --mount "type=volume,source=$primary_volume,target=/var/lib/postgresql" \
  --entrypoint /bin/sleep "$image" infinity)
containers+=("$primary")
standby=$(docker_local run -d --name "$prefix-standby" --pull=never --network "$replication" \
  --read-only --user postgres --tmpfs /tmp:rw,nosuid,nodev \
  --mount "type=volume,source=$standby_volume,target=/var/lib/postgresql" \
  --entrypoint /bin/sleep "$image" infinity)
containers+=("$standby")
observer=$(docker_local run -d --name "$prefix-observer" --pull=never --network "$clients" \
  --read-only --user postgres --entrypoint /bin/sleep "$image" infinity)
containers+=("$observer")
docker_local network connect "$clients" "$primary"
docker_local network connect "$clients" "$standby"

ipv4() {
  local address
  address=$(docker_local inspect --format \
    "{{with index .NetworkSettings.Networks \"$2\"}}{{.IPAddress}}{{end}}" "$1")
  [[ "$address" =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] || return 1
  printf '%s\n' "$address"
}

primary_replication_ip=$(ipv4 "$primary" "$replication")
primary_client_ip=$(ipv4 "$primary" "$clients")
standby_ip=$(ipv4 "$standby" "$replication")
standby_client_ip=$(ipv4 "$standby" "$clients")
observer_ip=$(ipv4 "$observer" "$clients")

sql() {
  local node=$1 host=$2
  shift 2
  timeout 12s docker --host unix:///var/run/docker.sock exec -i -e PGCONNECT_TIMEOUT=3 \
    "$node" "$pg/psql" -X -w -qAt -v ON_ERROR_STOP=1 -h "$host" -U postgres -d postgres "$@"
}

start_pg() {
  local node=$1 pgdata=$2 listen_addresses=$3
  docker_local exec "$node" "$pg/pg_ctl" -D "$pgdata" -l "$pgdata/server.log" -w -t 15 start \
    -o "-c listen_addresses='$listen_addresses' -k /tmp" >/dev/null
}

docker_local exec "$primary" "$pg/initdb" --no-locale \
  --auth-local=peer --auth-host=reject -D "$data" >/dev/null
# Trust only these ephemeral IPv4 peers on the internal bridges.
printf 'local all all peer\nhost replication postgres %s/32 trust\nhost postgres postgres %s/32 trust\nhost postgres postgres %s/32 trust\n' \
  "$standby_ip" "$standby_ip" "$observer_ip" |
  docker_local exec -i "$primary" tee "$data/pg_hba.conf" >/dev/null
start_pg "$primary" "$data" '*'
sql "$primary" /tmp -f - <<'SQL'
CREATE TABLE claims (
  operation_id text PRIMARY KEY,
  tx_hash text NOT NULL CHECK (tx_hash ~ '^[0-9a-f]{64}$'),
  outcome text NOT NULL DEFAULT 'outcome_unknown'
);
SQL
docker_local exec "$standby" "$pg/pg_basebackup" -w \
  -d "host=$primary_replication_ip user=postgres application_name=nc_standby connect_timeout=3" \
  -D "$data" --write-recovery-conf --wal-method=stream
start_pg "$standby" "$data" '*'
sql "$primary" /tmp -c "ALTER SYSTEM SET synchronous_standby_names = 'FIRST 1 (nc_standby)'"
sql "$primary" /tmp -c 'SELECT pg_reload_conf()' >/dev/null

replication_ready() {
  [[ $(sql "$primary" /tmp -c "SELECT count(*) FROM pg_stat_replication
    WHERE application_name = 'nc_standby' AND state = 'streaming' AND sync_state = 'sync'") == 1 ]]
}
for ((attempt=0; attempt<40; attempt++)); do
  if replication_ready; then break; fi
  sleep 0.25
done
replication_ready

operation_id=fixture-operation-1
expected="$operation_id|$tx_hash|outcome_unknown"
claim() {
  sql "$1" "$2" -v op="$operation_id" -v tx="$tx_hash" -f - <<'SQL'
SET synchronous_commit = 'remote_apply';
WITH claimed AS (
  INSERT INTO claims (operation_id, tx_hash) VALUES (:'op', :'tx')
  ON CONFLICT (operation_id) DO NOTHING
  RETURNING operation_id
)
SELECT CASE WHEN EXISTS (SELECT FROM claimed) THEN 'claimed' ELSE 'already_claimed' END;
SQL
}

read_claim() {
  sql "$1" /tmp -c 'SELECT operation_id, tx_hash, outcome FROM claims'
}

attempt() {
  local result
  result=$(claim "$1" "$2") || return 1
  if [[ "$result" == claimed ]]; then
    [[ $(read_claim "$standby") == "$expected" ]] || return 1
    # A log in the observer represents the call before the response is lost.
    printf '%s\n' "$operation_id" |
      docker_local exec -i "$observer" tee -a /dev/shm/simulated-attempts.log >/dev/null || return 1
  fi
  printf '%s\n' "$result"
}

probe_write() {
  sql "$1" "$2" -v tx="$tx_hash" -f - <<'SQL'
BEGIN;
SET LOCAL synchronous_commit = 'local';
INSERT INTO claims (operation_id, tx_hash) VALUES ('fixture-writer-probe', :'tx')
RETURNING operation_id;
ROLLBACK;
SQL
}

connection_blocked() {
  local status=0
  probe_write "$1" "$2" >/dev/null 2>&1 || status=$?
  [[ "$status" == 2 ]]
}

require_networks() {
  local observed
  observed=$(docker_local inspect --format \
    '{{range $network, $_ := .NetworkSettings.Networks}}{{println $network}}{{end}}' "$1") || return 1
  [[ "$observed" == "$2" ]]
}

promote_if_fenced() {
  local attachment_state
  # The controller checks Docker's state through the local management socket.
  # An unreachable database or unavailable controller cannot authorize promotion.
  attachment_state=$(docker_local inspect --format \
    '{{.State.Running}} {{len .NetworkSettings.Networks}}' "$primary") || return 1
  [[ "$attachment_state" == 'true 0' ]] || return 3
  [[ $(read_claim "$standby") == "$expected" ]] || return 1
  docker_local exec "$standby" "$pg/pg_ctl" -D "$data" -w -t 15 promote >/dev/null || return 1
}

block_promotion() {
  local status=0
  promote_if_fenced || status=$?
  [[ "$status" == 3 ]] &&
    [[ $(sql "$standby" /tmp -c 'SELECT pg_is_in_recovery()') == t ]]
}

[[ $(probe_write "$standby" "$primary_replication_ip") == fixture-writer-probe ]]
[[ $(probe_write "$observer" "$primary_client_ip") == fixture-writer-probe ]]
[[ $(attempt "$primary" /tmp) == claimed ]]

block_promotion
docker_local network disconnect "$replication" "$primary"
connection_blocked "$standby" "$primary_replication_ip"
[[ $(probe_write "$observer" "$primary_client_ip") == fixture-writer-probe ]]
block_promotion

docker_local network disconnect "$clients" "$primary"
connection_blocked "$observer" "$primary_client_ip"
connection_blocked "$standby" "$primary_replication_ip"
[[ $(probe_write "$primary" /tmp) == fixture-writer-probe ]]
promote_if_fenced
[[ $(sql "$standby" /tmp -c 'SELECT pg_is_in_recovery()') == f ]]
[[ $(probe_write "$observer" "$standby_client_ip") == fixture-writer-probe ]]

docker_local exec "$primary" "$pg/pg_ctl" -D "$data" -w -t 10 stop -m immediate >/dev/null
docker_local restart -t 10 "$primary" >/dev/null
start_pg "$primary" "$data" '*'
[[ $(docker_local inspect --format '{{.State.Running}} {{len .NetworkSettings.Networks}}' "$primary") == 'true 0' ]]
[[ $(read_claim "$primary") == "$expected" ]]
[[ $(probe_write "$primary" /tmp) == fixture-writer-probe ]]
connection_blocked "$standby" "$primary_replication_ip"
connection_blocked "$observer" "$primary_client_ip"
[[ $(attempt "$observer" "$standby_client_ip") == already_claimed ]]
[[ $(read_claim "$standby") == "$expected" ]]

# The marker exists only on the promoted database until the rebuild.
sql "$observer" "$standby_client_ip" -c "CREATE TABLE rejoin_markers (marker text PRIMARY KEY)"
sql "$observer" "$standby_client_ip" -c "INSERT INTO rejoin_markers VALUES ('after-promotion')"
[[ $(sql "$primary" /tmp -c "SELECT to_regclass('public.rejoin_markers') IS NULL") == t ]]

# Keep both network attachments absent while retiring and replacing the old
# cluster. Transfer the verified backup over Docker's host control channel.
docker_local exec "$primary" "$pg/pg_ctl" -D "$data" -w -t 10 stop -m fast >/dev/null
docker_local exec "$primary" mv "$data" "$data-retired"
require_networks "$primary" ''
printf 'local replication postgres peer\n' |
  docker_local exec -i "$standby" sh -c 'cat >> "$1"' sh "$data/pg_hba.conf"
sql "$standby" /tmp -c 'SELECT pg_reload_conf()' >/dev/null
docker_local exec "$standby" "$pg/pg_basebackup" -w -h /tmp -D "$rebuild_backup" \
  --checkpoint=fast --wal-method=stream
docker_local exec "$primary" mkdir -m 700 "$rebuilt_data"
docker_local exec "$standby" tar -C "$rebuild_backup" -cf - . |
  docker_local exec -i "$primary" tar -C "$rebuilt_data" -xf -
docker_local exec "$primary" "$pg/pg_verifybackup" "$rebuilt_data" >/dev/null
printf "primary_conninfo = 'host=%s user=postgres application_name=nc_rejoined connect_timeout=3'\n" "$standby_ip" |
  docker_local exec -i "$primary" sh -c 'cat >> "$1"' sh "$rebuilt_data/postgresql.auto.conf"
docker_local exec "$primary" touch "$rebuilt_data/standby.signal"
start_pg "$primary" "$rebuilt_data" ''
require_networks "$primary" ''
[[ $(sql "$primary" /tmp -c 'SELECT pg_is_in_recovery()') == t ]]
[[ $(read_claim "$primary") == "$expected" ]]
[[ $(sql "$primary" /tmp -c 'SELECT marker FROM rejoin_markers') == after-promotion ]]
write_status=0
write_result=$(probe_write "$primary" /tmp 2>&1) || write_status=$?
[[ "$write_status" == 3 && "$write_result" == *'read-only transaction'* ]]

# The rebuilt node may now receive WAL. Keep its client network detached
# and its TCP listener off while verifying synchronous replay from the new primary.
docker_local network connect "$replication" "$primary"
require_networks "$primary" "$replication"
rejoined_ip=$(ipv4 "$primary" "$replication")
printf 'host replication postgres %s/32 trust\n' "$rejoined_ip" |
  docker_local exec -i "$standby" sh -c 'cat >> "$1"' sh "$data/pg_hba.conf"
sql "$standby" /tmp -c "ALTER SYSTEM SET synchronous_standby_names = 'FIRST 1 (nc_rejoined)'"
sql "$standby" /tmp -c 'SELECT pg_reload_conf()' >/dev/null
rejoin_ready() {
  [[ $(sql "$standby" /tmp -c "SELECT count(*) FROM pg_stat_replication
    WHERE application_name = 'nc_rejoined' AND state = 'streaming' AND sync_state = 'sync'") == 1 ]]
}
for ((attempt=0; attempt<40; attempt++)); do
  if rejoin_ready; then break; fi
  sleep 0.25
done
rejoin_ready
[[ $(sql "$primary" /tmp -c "SELECT status || '|' || sender_host FROM pg_stat_wal_receiver") == "streaming|$standby_ip" ]]
sql "$observer" "$standby_client_ip" -f - <<'SQL'
SET synchronous_commit = 'remote_apply';
INSERT INTO rejoin_markers VALUES ('after-rejoin');
SQL
[[ $(sql "$primary" /tmp -c "SELECT count(*) FROM rejoin_markers WHERE marker = 'after-rejoin'") == 1 ]]
[[ $(sql "$primary" /tmp -c 'SELECT pg_is_in_recovery()') == t ]]
require_networks "$primary" "$replication"
[[ $(read_claim "$primary") == "$expected" ]]
connection_blocked "$standby" "$rejoined_ip"
connection_blocked "$observer" "$primary_client_ip"
[[ $(attempt "$observer" "$standby_client_ip") == already_claimed ]]
[[ $(docker_local exec "$observer" cat /dev/shm/simulated-attempts.log) == "$operation_id" ]]
printf '%s\n' 'replication_link_lost=true partial_fence_blocked=true old_networks_at_promotion=0 old_networks_after_restart=0 old_tcp_routes_blocked=true rebuilt_while_fenced=true rejoined_read_only=true rejoined_synchronous=true client_fence_retained=true retry=already_claimed attempts=1 outcome=outcome_unknown'

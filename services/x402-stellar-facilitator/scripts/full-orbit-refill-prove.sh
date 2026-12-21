#!/usr/bin/env bash
set -euo pipefail

cache="$HOME/.cache/neurochain-risc0-3.1.0"
input="$1"
output="$2"
test -f "$input"
test ! -e "$output"
if ! /usr/bin/docker info >/dev/null 2>&1; then
    sudo -n systemctl start docker
fi
test "$(/usr/bin/docker image inspect risczero/risc0-groth16-prover:v2026-10-20.1 --format '{{.Id}}')" = "sha256:49093ed164b82aca9305dd80e4a6eb996bd443201ac7bd50b52909b2761ef583"
wrapper="$(mktemp -d)"
trap 'rm -f -- "$wrapper/docker"; rmdir -- "$wrapper"' EXIT
cat > "$wrapper/docker" <<'DOCKER'
#!/bin/sh
case "$1" in
    run) shift; exec /usr/bin/docker run --network=none --pull=never "$@" ;;
    --version) exec /usr/bin/docker --version ;;
    *) exit 64 ;;
esac
DOCKER
chmod 700 "$wrapper/docker"
unshare -Urn -- bash -c 'ip link set lo up && exec "$@"' prove \
    env -u RISC0_DEV_MODE CARGO_NET_OFFLINE=true PATH="$wrapper:$cache/bin:$PATH" \
    RISC0_PROVER=ipc RISC0_SERVER_PATH="$cache/bin/r0vm" \
    "$cache/target/debug/neurochain-zk-risc0-host" --input "$input" --output "$output"

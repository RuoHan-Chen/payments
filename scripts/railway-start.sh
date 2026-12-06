#!/usr/bin/env bash
set -euo pipefail

: "${BAJILLION_CONTROL_TOKEN:?set BAJILLION_CONTROL_TOKEN}"
: "${BAJILLION_ESCROW:?set BAJILLION_ESCROW}"
: "${BAJILLION_VALIDATOR_ADDRESSES:?set BAJILLION_VALIDATOR_ADDRESSES}"
: "${BAJILLION_VALIDATOR_CONTEXT_JSON:?set BAJILLION_VALIDATOR_CONTEXT_JSON}"
: "${BAJILLION_VALIDATOR_KEY_1:?set BAJILLION_VALIDATOR_KEY_1}"
: "${BAJILLION_VALIDATOR_KEY_2:?set BAJILLION_VALIDATOR_KEY_2}"
: "${BAJILLION_VALIDATOR_KEY_3:?set BAJILLION_VALIDATOR_KEY_3}"

data_dir=${BAJILLION_DATA_DIR:-/data}
if [[ ! -d "$data_dir" || ! -w "$data_dir" ]]; then
    echo "Mount a writable persistent volume at $data_dir" >&2
    exit 1
fi
if [[ ${BAJILLION_ALLOW_EPHEMERAL_DATA:-0} != 1 ]] && ! mountpoint -q -- "$data_dir"; then
    echo "Data directory must be a mounted volume: $data_dir" >&2
    exit 1
fi
if [[ -z ${BAJILLION_PUBLIC_ORIGIN:-} ]]; then
    : "${RAILWAY_PUBLIC_DOMAIN:?generate a public Railway domain or set BAJILLION_PUBLIC_ORIGIN}"
    export BAJILLION_PUBLIC_ORIGIN="https://$RAILWAY_PUBLIC_DOMAIN"
fi
export BAJILLION_BIND="0.0.0.0:${PORT:-3000}"
export BAJILLION_RPC_URL="${BAJILLION_RPC_URL:-https://testnet.hashio.io/api}"
export BAJILLION_JOURNAL="$data_dir/journal.jsonl"
export BAJILLION_VALIDATOR_URLS=http://127.0.0.1:3101,http://127.0.0.1:3102,http://127.0.0.1:3103

context=$(mktemp)
validator_pids=()
gateway_pid=
cleanup() {
    if [[ -n "$gateway_pid" ]]; then kill "$gateway_pid" 2>/dev/null || true; fi
    for pid in "${validator_pids[@]}"; do kill "$pid" 2>/dev/null || true; done
    wait || true
    rm -f -- "$context"
}
trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
printf '%s\n' "$BAJILLION_VALIDATOR_CONTEXT_JSON" > "$context"
for i in 1 2 3; do
    bind="127.0.0.1:$((3100 + i))"
    key_var="BAJILLION_VALIDATOR_KEY_$i"
    env -i PATH="$PATH" BAJILLION_RPC_URL="$BAJILLION_RPC_URL" \
        BAJILLION_VALIDATOR_CONTEXT="$context" BAJILLION_VALIDATOR_BIND="$bind" \
        BAJILLION_VALIDATOR_KEY="${!key_var}" payments-validator &
    validator_pids+=("$!")
done
for i in 1 2 3; do
    bind="127.0.0.1:$((3100 + i))"
    deadline=$((SECONDS + 30))
    until curl --noproxy '*' --fail --silent --max-time 1 "http://$bind/health" >/dev/null; do
        if (( SECONDS >= deadline )) || ! kill -0 "${validator_pids[i-1]}" 2>/dev/null; then
            echo "Validator $i did not become healthy on $bind" >&2
            exit 1
        fi
        sleep 0.25
    done
done
rm -f -- "$context"
unset BAJILLION_VALIDATOR_CONTEXT_JSON BAJILLION_VALIDATOR_KEY_1 BAJILLION_VALIDATOR_KEY_2 BAJILLION_VALIDATOR_KEY_3
payments-gateway &
gateway_pid=$!
while kill -0 "$gateway_pid" 2>/dev/null; do
    healthy=0
    for pid in "${validator_pids[@]}"; do
        if kill -0 "$pid" 2>/dev/null; then
            healthy=$((healthy + 1))
        fi
    done
    if (( healthy < 2 )); then
        echo "Validator quorum lost; restarting the service" >&2
        exit 1
    fi
    sleep 0.25
done
echo "Gateway exited; restarting the service" >&2
exit 1

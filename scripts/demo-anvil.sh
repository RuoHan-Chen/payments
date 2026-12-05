#!/usr/bin/env bash
set -euo pipefail
umask 077

root=$(dirname "$(dirname "$(realpath "$0")")")
cd "$root"

rpc_port=${BAJILLION_ANVIL_PORT:-8545}
[[ "$rpc_port" =~ ^[0-9]{1,5}$ ]] || { echo "Invalid Anvil port" >&2; exit 1; }
rpc="http://127.0.0.1:$rpc_port"
rpc_call() { cast rpc --rpc-url "$rpc" "$@"; }
if curl -sS --max-time 1 -o /dev/null "$rpc" 2>/dev/null; then
    echo "Anvil port $rpc_port is already in use; choose BAJILLION_ANVIL_PORT" >&2
    exit 1
fi

session=$(mktemp -d "$HOME/bajillion-anvil.XXXXXXXX")
anvil --quiet --host 127.0.0.1 --port "$rpc_port" --chain-id 31337 >"$session/anvil.log" 2>&1 &
anvil_pid=$!
gateway_pid=
cleanup() {
    if [[ -n "$gateway_pid" ]]; then kill "$gateway_pid" 2>/dev/null || true; fi
    kill "$anvil_pid" 2>/dev/null || true
    wait "$anvil_pid" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

for _ in {1..80}; do
    kill -0 "$anvil_pid" 2>/dev/null || { echo "Anvil exited; see $session/anvil.log" >&2; exit 1; }
    if rpc_call eth_accounts >"$session/accounts.json" 2>/dev/null; then break; fi
    sleep 0.05
done
deployer=$(jq -er '.[0]' "$session/accounts.json")
wallet=$(cast wallet new --json)
operator=$(jq -er '.[0].address' <<<"$wallet")
BAJILLION_EVM_KEY=$(jq -er '.[0].private_key' <<<"$wallet")
unset wallet
rpc_call anvil_setBalance "$operator" 0x56bc75e2d63100000 >/dev/null

forge build --root "$root/contracts"
send=(cast send --rpc-url "$rpc" --unlocked --from "$deployer" --json)
deploy() {
    local code
    code=$(jq -er '.bytecode.object' "$root/contracts/out/$1.sol/$1.json")
    "${send[@]}" --create "$code" 'constructor(address)' "$2" | jq -er '.contractAddress'
}
verifier=$(deploy OperatorVerifier "$operator")
BAJILLION_ESCROW=$(deploy BajillionEscrow "$verifier")
# Local Anvil uses one wei per displayed tinybar.
"${send[@]}" "$BAJILLION_ESCROW" 'deposit()' --value 100000000 >/dev/null

BAJILLION_PAYOUTS=$(jq -er '.[1:6] | join(",")' "$session/accounts.json")
export BAJILLION_ESCROW BAJILLION_EVM_KEY BAJILLION_PAYOUTS
export BAJILLION_OPERATOR_KEY=$(openssl rand -hex 32)
export BAJILLION_DEMO_SEED=$(openssl rand -hex 32)
export BAJILLION_CHAIN_ID=31337 BAJILLION_RPC_URL="$rpc" BAJILLION_JOURNAL="$session/journal.jsonl"
echo "Anvil: $rpc · escrow: $BAJILLION_ESCROW · journal: $BAJILLION_JOURNAL"
cargo run -p payments-gateway &
gateway_pid=$!
wait "$gateway_pid"

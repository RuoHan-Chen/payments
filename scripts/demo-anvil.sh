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
validator_pids=()
cleanup() {
    if [[ -n "$gateway_pid" ]]; then kill "$gateway_pid" 2>/dev/null || true; fi
    for pid in "${validator_pids[@]}"; do kill "$pid" 2>/dev/null || true; done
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
    local contract=$1 code
    shift
    code=$(jq -er '.bytecode.object' "$root/contracts/out/$contract.sol/$contract.json")
    "${send[@]}" --create "$code" "$@" | jq -er '.contractAddress'
}
if [[ ${BAJILLION_REMOTE_DEMO:-0} == 1 ]]; then
    validators=$(cast wallet new --number 3 --json)
    BAJILLION_VALIDATOR_ADDRESSES=$(jq -er 'map(.address) | join(",")' <<<"$validators")
    verifier=$(deploy CommitteeVerifier 'constructor(address[],uint256)' "[$BAJILLION_VALIDATOR_ADDRESSES]" 2)
    IFS=, read -ra validator_keys <<<"$(jq -er 'map(.private_key) | join(",")' <<<"$validators")"
    unset validators
    base_port=${BAJILLION_VALIDATOR_BASE_PORT:-3101}
    BAJILLION_VALIDATOR_URLS="http://127.0.0.1:$base_port,http://127.0.0.1:$((base_port+1)),http://127.0.0.1:$((base_port+2))"
    export BAJILLION_VALIDATOR_ADDRESSES BAJILLION_VALIDATOR_URLS
else
    verifier=$(deploy OperatorVerifier 'constructor(address)' "$operator")
fi
BAJILLION_ESCROW=$(deploy BajillionEscrow 'constructor(address,uint64)' "$verifier" 60)
# Local Anvil uses one wei per displayed tinybar.
wallets=$(cast wallet new --number 5 --json)
BAJILLION_PAYERS=$(jq -er 'map(.address) | join(",")' <<<"$wallets")
BAJILLION_PAYER_KEYS=$(jq -er 'map(.private_key) | join(",")' <<<"$wallets")
unset wallets
IFS=, read -ra payers <<<"$BAJILLION_PAYERS"
for payer in "${payers[@]}"; do
    rpc_call anvil_setBalance "$payer" 0x56bc75e2d63100000 >/dev/null
    "${send[@]}" "$BAJILLION_ESCROW" 'depositFor(address)' "$payer" --value 20000000 >/dev/null
done

BAJILLION_PAYOUTS=$(jq -er '.[1:6] | join(",")' "$session/accounts.json")
export BAJILLION_ESCROW BAJILLION_EVM_KEY BAJILLION_PAYOUTS BAJILLION_PAYERS BAJILLION_PAYER_KEYS
export BAJILLION_OPERATOR_KEY=$(openssl rand -hex 32)
export BAJILLION_DEMO_SEED=$(openssl rand -hex 32)
export BAJILLION_CHAIN_ID=31337 BAJILLION_RPC_URL="$rpc" BAJILLION_JOURNAL="$session/journal.jsonl"
echo "Anvil: $rpc · escrow: $BAJILLION_ESCROW · journal: $BAJILLION_JOURNAL"
cargo build -p payments-gateway --bins
target_dir=$(cargo metadata --no-deps --format-version 1 | jq -er '.target_directory')
"$target_dir/debug/payments-gateway" &
gateway_pid=$!
if [[ ${BAJILLION_REMOTE_DEMO:-0} == 1 ]]; then
    context="$session/validator-context.json"
    for _ in {1..80}; do
        kill -0 "$gateway_pid" 2>/dev/null || exit 1
        if curl -fsS "http://${BAJILLION_BIND:-127.0.0.1:3000}/api/da/context" >"$context" 2>/dev/null; then break; fi
        sleep 0.1
    done
    [[ -s "$context" ]]
    for i in 0 1 2; do
        bind="127.0.0.1:$((base_port+i))"
        env -i PATH="$PATH" BAJILLION_RPC_URL="$rpc" BAJILLION_VALIDATOR_CONTEXT="$context" \
            BAJILLION_VALIDATOR_BIND="$bind" BAJILLION_VALIDATOR_KEY="${validator_keys[i]}" \
            "$target_dir/debug/payments-validator" &
        validator_pids+=("$!")
        for _ in {1..80}; do
            kill -0 "${validator_pids[i]}" 2>/dev/null || exit 1
            if curl -fsS "http://$bind/health" >/dev/null 2>&1; then break; fi
            sleep 0.1
        done
        curl -fsS "http://$bind/health" >/dev/null
        echo "Validator $((i+1)): http://$bind · process ${validator_pids[i]}"
    done
    unset validator_keys
    if [[ ${BAJILLION_DEMO_OFFLINE_VALIDATOR:-0} == 1 ]]; then
        kill "${validator_pids[2]}"
        wait "${validator_pids[2]}" 2>/dev/null || true
        unset 'validator_pids[2]'
        echo 'Validator 3 is offline; two signatures still suffice.'
    fi
fi
wait "$gateway_pid"

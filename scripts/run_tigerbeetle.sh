#!/usr/bin/env bash
# Runs TigerBeetle's built-in benchmark against a temporary local single-replica cluster.
# Usage: run_tigerbeetle.sh <tigerbeetle-binary> <output-directory>
# The benchmark creates and deletes its own data file. No remote service is contacted.
set -euo pipefail
binary=$(realpath "${1:?tigerbeetle binary}")
out=$(realpath -m "${2:?output directory}")
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
{
    echo "version=$("$binary" version | head -1)"
    echo "kernel=$(uname -sr)"
    echo "cpu=$(grep -m1 'model name' /proc/cpuinfo 2>/dev/null | cut -d: -f2 | xargs || sysctl -n machdep.cpu.brand_string)"
    echo "logical_cpus=$(getconf _NPROCESSORS_ONLN)"
    echo "date_utc=$(date -u +%FT%TZ)"
} > "$out/environment.txt"
for transfers in 100000 1000000; do
    for repetition in 1 2 3; do
        "$binary" benchmark --account-count=10000 --transfer-count=$transfers --query-count=0 \
            > "$out/accounts-10000.transfers-$transfers.run-$repetition.log" 2>&1
    done
done
echo done

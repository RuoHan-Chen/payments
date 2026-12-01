#!/usr/bin/env bash
# Runs Commonware's own Bajillion benchmark (monorepo PR #4664 @ dd6d60c) on this host.
# The harness hard-codes a 16-worker Rayon pool, so this script is for the Devin/Linux VM only.
# It refuses to run on macOS: the Apple M4 stays capped at 4 workers.
set -euo pipefail
if [ "$(uname -s)" = "Darwin" ]; then
    echo "refusing: the legacy harness uses 16 workers; the M4 cap is 4" >&2
    exit 2
fi
checkout=${1:?path to the commonware monorepo checked out at dd6d60c}
out=$(realpath "${2:?output directory}")
mkdir -p "$out"
cd "$checkout"
{
    echo "commit=$(git rev-parse HEAD)"
    echo "rustc=$(rustc --version)"
    echo "kernel=$(uname -sr)"
    echo "logical_cpus=$(nproc)"
    echo "memory_kib=$(awk '/MemTotal/ {print $2}' /proc/meminfo)"
    echo "fixture_workers=16"
    echo "date_utc=$(date -u +%FT%TZ)"
} > "$out/environment.txt"
profiles=("N=1024 A=1024 B=512 K=1" "N=100000 A=100000 B=512 K=1")
groups=(prepare validate-close seal receive-apply verify-ack sign-vote verify-certificate)
for profile in "${profiles[@]}"; do
    tag=$(echo "$profile" | tr ' =' '-_')
    for group in "${groups[@]}"; do
        log="$out/$tag.$group.log"
        echo "== $profile / $group"
        COMMONWARE_CLEARING_PROFILE="$profile" COMMONWARE_CLEARING_BENCH="$group" \
            /usr/bin/time -v timeout 3600 cargo bench -p commonware-clearing --features bench \
            --bench bajillion > "$log" 2>&1 || echo "FAILED: $profile / $group (see $log)"
    done
    COMMONWARE_CLEARING_PROFILE="$profile" COMMONWARE_CLEARING_BENCH=sizes \
        timeout 3600 cargo bench -p commonware-clearing --features bench --bench bajillion \
        > "$out/$tag.sizes.log" 2>&1 || echo "FAILED: $profile / sizes"
done
echo done

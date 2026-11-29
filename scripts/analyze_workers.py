#!/usr/bin/env python3
"""Paired worker-scaling summary across all strategies.

Usage: analyze_workers.py <records.csv> [worker ...]
Pairs runs by (scenario, strategy, repetition) against workers=1 and prints a Markdown table of
medians and median paired differences with a paired bootstrap 95% interval (10,000 resamples,
fixed seed), as the design's statistical protocol (FR14) requires.

Rows above the design's 4-worker M4 cap are labelled explicitly.
"""
import csv
import random
import statistics
import sys
from collections import defaultdict

RESAMPLES = 10_000
METRICS = [
    ("completion_payments_per_second", "completion payments/s"),
    ("submit_seconds", "submit s"),
    ("apply_seconds", "apply s"),
    ("submit_p50_us", "submit p50 us"),
    ("submit_p99_us", "submit p99 us"),
    ("cpu_seconds_per_million_accepted", "CPU s per 1M accepted"),
]


def worker_label(workers: int) -> str:
    if workers <= 4:
        return f"{workers}w (within M4 4w cap)"
    if workers == 16:
        return "16w (outside M4 4w cap; Commonware 16w comparison)"
    return f"{workers}w (outside M4 4w cap)"


def main() -> int:
    path = sys.argv[1]
    targets = [int(arg) for arg in sys.argv[2:]] or [4, 8, 16]
    rows = list(csv.DictReader(open(path)))
    invalid = [row for row in rows if row["valid"] != "true"]
    pairs = defaultdict(dict)
    for row in rows:
        pairs[(row["scenario"], row["strategy"], row["repetition"])][int(row["workers"])] = row

    print(
        f"records: {len(rows)}, invalid: {len(invalid)}, "
        f"peak RSS GiB: {max(float(row['peak_rss_bytes']) for row in rows) / 2**30:.2f}\n"
    )

    for target in targets:
        print(f"### 1w vs {worker_label(target)}\n")
        print(
            "| scenario | strategy | metric | pairs | median 1w | "
            f"median {target}w | median paired diff | 95% low | 95% high | excludes zero |"
        )
        print("|---|---|---|---:|---:|---:|---:|---:|---:|---|")
        groups = defaultdict(list)
        for (scenario, strategy, _), by_workers in pairs.items():
            if 1 in by_workers and target in by_workers:
                groups[(scenario, strategy)].append((by_workers[1], by_workers[target]))
        for (scenario, strategy), runs in sorted(groups.items()):
            for field, label in METRICS:
                a = [float(x[field]) for x, _ in runs]
                b = [float(y[field]) for _, y in runs]
                diffs = [y - x for x, y in zip(a, b)]
                rng = random.Random(f"{scenario}/{strategy}/{target}/{field}")
                medians = sorted(
                    statistics.median(rng.choices(diffs, k=len(diffs)))
                    for _ in range(RESAMPLES)
                )
                low = medians[int(0.025 * RESAMPLES)]
                high = medians[int(0.975 * RESAMPLES) - 1]
                print(
                    f"| {scenario} | {strategy} | {label} | {len(diffs)} "
                    f"| {statistics.median(a):,.2f} | {statistics.median(b):,.2f} "
                    f"| {statistics.median(diffs):+,.2f} | {low:+,.2f} | {high:+,.2f} "
                    f"| {'yes' if low > 0 or high < 0 else 'no'} |"
                )
        print()
    return 1 if invalid else 0


if __name__ == "__main__":
    sys.exit(main())

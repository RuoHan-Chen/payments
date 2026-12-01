#!/usr/bin/env python3
"""Paired before/after summary for grouped signature verification.

Usage: analyze_verify_batch.py <records.csv> <before> <after>
Pairs runs by (scenario, strategy, repetition) and prints a Markdown table of medians and the
median paired difference with a paired bootstrap 95% interval (10,000 resamples, fixed seed),
as the design's statistical protocol (FR14) requires.
"""
import csv
import random
import statistics
import sys
from collections import defaultdict

RESAMPLES = 10_000
METRICS = [
    ("completion_payments_per_second", "completion payments/s"),
    ("cpu_seconds_per_million_accepted", "CPU s per 1M accepted"),
    ("submit_p50_us", "submit p50 us"),
    ("submit_p99_us", "submit p99 us"),
    ("settlement_bytes_per_accepted", "settlement bytes/accepted"),
]


def main():
    path, before, after = sys.argv[1:4]
    rows = list(csv.DictReader(open(path)))
    invalid = [row for row in rows if row["valid"] != "true"]
    pairs = defaultdict(dict)
    for row in rows:
        pairs[(row["scenario"], row["strategy"], row["repetition"])][row["verify_batch"]] = row
    print(f"records: {len(rows)}, invalid: {len(invalid)}, "
          f"peak RSS GiB: {max(float(row['peak_rss_bytes']) for row in rows) / 2**30:.2f}\n")
    print(f"| scenario | strategy | metric | pairs | median at {before} | median at {after} "
          "| median paired difference | bootstrap 95% low | bootstrap 95% high | excludes zero |")
    print("|---|---|---|---:|---:|---:|---:|---:|---:|---|")
    groups = defaultdict(list)
    for (scenario, strategy, _), by_size in pairs.items():
        if before in by_size and after in by_size:
            groups[(scenario, strategy)].append((by_size[before], by_size[after]))
    for (scenario, strategy), runs in sorted(groups.items()):
        for field, label in METRICS:
            a = [float(x[field]) for x, _ in runs]
            b = [float(y[field]) for _, y in runs]
            diffs = [y - x for x, y in zip(a, b)]
            rng = random.Random(f"{scenario}/{strategy}/{field}")
            medians = sorted(statistics.median(rng.choices(diffs, k=len(diffs))) for _ in range(RESAMPLES))
            low, high = medians[int(0.025 * RESAMPLES)], medians[int(0.975 * RESAMPLES) - 1]
            print(f"| {scenario} | {strategy} | {label} | {len(diffs)} | {statistics.median(a):,.2f} "
                  f"| {statistics.median(b):,.2f} | {statistics.median(diffs):+,.2f} | {low:+,.2f} | {high:+,.2f} "
                  f"| {'yes' if low > 0 or high < 0 else 'no'} |")
    return 1 if invalid else 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Plot finite-trace completion results from one or more result directories.

usage: plot_finite.py <output-directory> <result-directory>...

Reads records.csv from each result directory. Every figure describes finite-trace
completion, not sustainable ingress throughput.
"""
import csv
import statistics
import sys
from collections import defaultdict
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

STRATEGIES = ["individual", "ordered-batch", "net-clearing"]
PANELS = [
    ("completion_payments_per_second", "Completion throughput (accepted payments/s)"),
    ("submit_p99_us", "Submit-to-acknowledgment p99 (us)"),
    ("cpu_seconds_per_million_accepted", "CPU seconds per million accepted"),
    ("peak_rss_bytes", "Peak RSS (bytes)"),
    ("settlement_bytes_per_accepted", "Settlement bytes per accepted payment"),
    ("entry_compression", "Entry compression (accepted / entries)"),
]


def load(directories):
    rows = []
    for directory in directories:
        with open(Path(directory) / "records.csv", newline="") as handle:
            rows.extend(row for row in csv.DictReader(handle) if row["valid"] == "true")
    return rows


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    output = Path(sys.argv[1])
    output.mkdir(parents=True, exist_ok=True)
    rows = load(sys.argv[2:])
    if not rows:
        sys.exit("no valid records")
    scenarios = sorted({row["scenario"] for row in rows}, key=lambda name: (
        int(next(r["payments"] for r in rows if r["scenario"] == name)), name))
    hardware = sorted({f'{row["hardware"]}, {row["os"]}' for row in rows})

    fig, axes = plt.subplots(2, 3, figsize=(18, 9))
    summary = []
    for axis, (metric, title) in zip(axes.flat, PANELS):
        values = defaultdict(list)
        for row in rows:
            values[(row["scenario"], row["strategy"])].append(float(row[metric]))
        width = 0.8 / len(STRATEGIES)
        for offset, strategy in enumerate(STRATEGIES):
            medians, lows, highs = [], [], []
            for scenario in scenarios:
                samples = values.get((scenario, strategy), [0.0])
                median = statistics.median(samples)
                medians.append(median)
                lows.append(median - min(samples))
                highs.append(max(samples) - median)
                summary.append((metric, scenario, strategy, len(samples), median,
                                min(samples), max(samples)))
            positions = [index + offset * width for index in range(len(scenarios))]
            axis.bar(positions, medians, width, yerr=[lows, highs], capsize=2, label=strategy)
        axis.set_xticks([index + width for index in range(len(scenarios))])
        axis.set_xticklabels([name.removeprefix("m1-") for name in scenarios],
                             rotation=20, ha="right", fontsize=8)
        axis.set_title(title, fontsize=10)
    axes.flat[0].legend(fontsize=8)
    fig.suptitle("Finite-trace completion (not sustainable throughput); normalized mechanism, "
                 "in-memory, 1 worker. Bars: median, whiskers: min/max.\n" + "; ".join(hardware),
                 fontsize=10)
    fig.tight_layout()
    fig.savefig(output / "finite-overview.png", dpi=120)

    with open(output / "summary.csv", "w", newline="") as handle:
        writer = csv.writer(handle, lineterminator="\n")
        writer.writerow(["metric", "scenario", "strategy", "runs", "median", "min", "max"])
        writer.writerows(summary)
    print(f"wrote {output / 'finite-overview.png'} and {output / 'summary.csv'}")


if __name__ == "__main__":
    main()

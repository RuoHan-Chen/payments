#!/usr/bin/env python3
"""Summarize and plot open-loop saturation results.

usage: analyze_saturation.py <result-directory> <output-directory>

Reads points.csv. Sustainable throughput for a strategy in one repetition is the highest
confirmed offered rate that met every criterion. Differences are paired by repetition.
"""
import csv
import math
import statistics
import sys
from collections import defaultdict
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

STRATEGIES = ["individual", "ordered-batch", "net-clearing"]
BASELINE = "individual"
# Two-sided 95% Student t critical values by degrees of freedom.
T_95 = {1: 12.706, 2: 4.303, 3: 3.182, 4: 2.776, 5: 2.571, 6: 2.447, 7: 2.365, 8: 2.306,
        9: 2.262, 10: 2.228, 11: 2.201, 12: 2.179, 13: 2.160, 14: 2.145, 15: 2.131}


def interval(values):
    """Mean and 95% half-width; the half-width is None with fewer than two values."""
    mean = statistics.fmean(values)
    if len(values) < 2:
        return mean, None
    critical = T_95.get(len(values) - 1, 1.96)
    return mean, critical * statistics.stdev(values) / math.sqrt(len(values))


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    source, output = Path(sys.argv[1]), Path(sys.argv[2])
    output.mkdir(parents=True, exist_ok=True)
    with open(source / "points.csv", newline="") as handle:
        rows = [row for row in csv.DictReader(handle) if row["phase"] == "confirmed"]
    if not rows:
        sys.exit("no confirmed points")
    hardware = sorted({f'{row["hardware"]}, {row["os"]}' for row in rows})

    best = defaultdict(float)      # (strategy, repetition) -> sustainable rate
    accepted = {}                  # (strategy, repetition) -> accepted/s at that rate
    by_rate = defaultdict(list)    # (strategy, rate) -> rows
    repetitions = sorted({int(row["repetition"]) for row in rows})
    for row in rows:
        key = (row["strategy"], int(row["repetition"]))
        rate = float(row["offered_rate"])
        by_rate[(row["strategy"], rate)].append(row)
        best.setdefault(key, 0.0)
        if row["sustainable"] == "true" and rate > best[key]:
            best[key] = rate
            accepted[key] = float(row["accepted_per_second"])

    with open(output / "sustainable.csv", "w", newline="") as handle:
        writer = csv.writer(handle, lineterminator="\n")
        writer.writerow(["strategy", "repetitions", "median_offered_rate", "min", "max",
                         "median_accepted_per_second", "mean_difference_vs_individual",
                         "difference_95_half_width"])
        for strategy in STRATEGIES:
            rates = [best[(strategy, rep)] for rep in repetitions]
            accepted_rates = [accepted.get((strategy, rep), 0.0) for rep in repetitions]
            differences = [best[(strategy, rep)] - best[(BASELINE, rep)] for rep in repetitions]
            mean, half_width = interval(differences)
            writer.writerow([strategy, len(rates), statistics.median(rates), min(rates),
                             max(rates), statistics.median(accepted_rates), mean,
                             "" if half_width is None else half_width])

    with open(output / "confirmed-points.csv", "w", newline="") as handle:
        writer = csv.writer(handle, lineterminator="\n")
        writer.writerow(["strategy", "offered_rate", "runs", "sustainable_runs",
                         "median_p99_ms", "median_final_queue_fraction",
                         "median_slope_upper_95"])
        for (strategy, rate), group in sorted(by_rate.items()):
            p99 = [float(row["latency_p99_ms"]) for row in group if row["latency_p99_ms"]]
            upper = [float(r["queue_slope_upper_95"]) for r in group if r["queue_slope_upper_95"]]
            writer.writerow([
                strategy, rate, len(group),
                sum(row["sustainable"] == "true" for row in group),
                statistics.median(p99) if len(p99) == len(group) else "",
                statistics.median(float(row["final_queue_fraction"]) for row in group),
                statistics.median(upper) if upper else "",
            ])

    fig, axes = plt.subplots(1, 3, figsize=(18, 5))
    limit = float(rows[0]["p99_limit_ms"])
    for strategy in STRATEGIES:
        rates = sorted(rate for (name, rate) in by_rate if name == strategy)
        p99, queue = [], []
        for rate in rates:
            group = by_rate[(strategy, rate)]
            values = [float(r["latency_p99_ms"]) if r["latency_p99_ms"] else math.inf
                      for r in group]
            p99.append(statistics.median(values))
            queue.append(statistics.median(float(r["final_queue_fraction"]) for r in group))
        finite = [(rate, value) for rate, value in zip(rates, p99) if math.isfinite(value)]
        axes[0].plot([r for r, _ in finite], [v for _, v in finite], marker="o", label=strategy)
        axes[1].plot(rates, queue, marker="o", label=strategy)
    axes[0].axhline(limit, color="gray", linestyle="--", label=f"p99 limit {limit:g} ms")
    axes[0].set_yscale("log")
    axes[0].set_title("Median p99 latency from scheduled time (ms); points with no p99 omitted")
    axes[1].axhline(0.01, color="gray", linestyle="--", label="1% limit")
    axes[1].set_title("Median final queue / offered in window")
    for axis in axes[:2]:
        axis.set_xlabel("Offered rate (payments/s)")
        axis.legend(fontsize=8)
    positions = range(len(STRATEGIES))
    medians = [statistics.median(best[(s, rep)] for rep in repetitions) for s in STRATEGIES]
    lows = [m - min(best[(s, rep)] for rep in repetitions) for s, m in zip(STRATEGIES, medians)]
    highs = [max(best[(s, rep)] for rep in repetitions) - m for s, m in zip(STRATEGIES, medians)]
    axes[2].bar(positions, medians, yerr=[lows, highs], capsize=4)
    axes[2].set_xticks(list(positions))
    axes[2].set_xticklabels(STRATEGIES)
    axes[2].set_title("Sustainable offered rate (median, min/max over repetitions)")
    fig.suptitle("Open-loop saturation, confirmed points; normalized mechanism, in-memory, "
                 "1 worker.\n" + "; ".join(hardware), fontsize=10)
    fig.tight_layout()
    fig.savefig(output / "saturation-overview.png", dpi=120)
    print(f"wrote {output}/saturation-overview.png, sustainable.csv, confirmed-points.csv")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Build report tables, figures and the claim map from checked-in raw results.

usage: build_report.py <results-root> <output-directory>

<results-root> holds one directory per bench run (for example results/linux-smoke). Finite-trace
runs are read from every `records.csv`; saturation is read from `m1b-saturation/points.csv`.

Outputs:
  finite-summary.csv / .md    medians per scenario and strategy, with claim ids
  saturation-summary.csv / .md  FR6 (strict) and relaxed-rule pass counts per strategy, with claim ids
  claims.csv                  every reported number -> scenario file, bench config, raw file, filter
  figures/finite-metrics.png, figures/saturation-frontier.png

Finite-trace numbers are completion rates, not sustainable throughput.
"""
import csv
import statistics
import sys
from collections import defaultdict
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

from analyze_saturation import interval

ROOT = Path(__file__).resolve().parent.parent
STRATEGIES = ["individual", "ordered-batch", "net-clearing", "bajillion-partial"]
# Finite runs, later entries win when a scenario appears twice.
FINITE_RUNS = ["m1-core", "m1-1m", "m3-bajillion"]
# Runs reported outside the main finite table (close-size sweep, grouped verification, protocol
# comparison). Each gets claim rows only, keyed by run, close size and verification group size.
EXTRA_RUNS = ["m3-close-100", "m3-close-10000", "m3-close-100000", "m4-verify-batch", "m5-protocols",
              "m2-hot-recipient"]
SATURATION_RUN = "m1b-saturation"
# Saturation runs of the partial Bajillion adapter and the local Circle-style model.
PROTOCOL_SATURATION_RUNS = ["m6-saturation-protocols", "m6-saturation-protocols-close100"]
METRICS = [
    ("completion_payments_per_second", "Completion rate (accepted/s)", "thr", 0),
    ("submit_p99_us", "Submit p99 (us)", "p99", 1),
    ("cpu_seconds_per_million_accepted", "CPU s per 1M accepted", "cpu", 1),
    ("peak_rss_bytes", "Peak RSS (MiB)", "rss", 1),
    ("settlement_bytes_per_accepted", "Settlement bytes per accepted", "bytes", 1),
    ("entry_compression", "Entry compression", "entries", 2),
    ("byte_compression", "Byte compression", "bytecomp", 2),
]


def read(path):
    with open(path, newline="") as handle:
        return list(csv.DictReader(handle))


def relative(path):
    return str(Path(path).resolve().relative_to(ROOT))


def one(rows, field):
    values = sorted({row[field] for row in rows})
    return values[0] if len(values) == 1 else "; ".join(values)


def scale(metric, value):
    return value / 2**20 if metric == "peak_rss_bytes" else value


def passes(row, strict):
    """FR6 uses the strict queue rule (95% upper bound of the queue slope at most zero).
    The harness's own `sustainable` flag uses a relaxed rule (bound within a tolerance)."""
    if not strict:
        return row["sustainable"] == "true"
    return all(row[field] == "true" for field in
               ("pass_correctness", "pass_p99", "pass_final_queue", "pass_queue_slope_strict"))


def sustainable_rates(points, strict):
    """Returns {strategy: {repetition: highest passing offered rate, 0 if none}}."""
    rates = defaultdict(dict)
    for row in points:
        best = rates[row["strategy"]].setdefault(int(row["repetition"]), 0.0)
        if passes(row, strict):
            rates[row["strategy"]][int(row["repetition"])] = max(best, float(row["offered_rate"]))
    return rates


def finite(results):
    """Returns {(scenario, strategy): (rows, raw file, run)} from the finite runs."""
    groups = {}
    for run in FINITE_RUNS:
        path = results / run / "records.csv"
        if not path.exists():
            continue
        by_key = defaultdict(list)
        for row in read(path):
            if row["valid"] == "true" and row["termination"] == "completed":
                by_key[(row["scenario"], row["strategy"])].append(row)
        for key, rows in by_key.items():
            groups[key] = (rows, relative(path), run)
    return groups


def layer(strategy):
    # The design admits a strategy to the normalized layer only with its receipt, signature and
    # certificate work disabled. `bajillion-partial` keeps operator countersignatures and the
    # validator's signed-close check, and `gateway-model` keeps its enclave re-check.
    if strategy == "bajillion-partial":
        return "native-guarantee (partial: accountability work kept; no QMDB, certificates or challenges)"
    if strategy == "gateway-model":
        return "native-guarantee (local model, not Circle Gateway)"
    return "normalized-mechanism"


def extra_claims(results):
    claims = []
    for run in EXTRA_RUNS:
        path = results / run / "records.csv"
        if not path.exists():
            continue
        by_key = defaultdict(list)
        for row in read(path):
            if row["valid"] == "true" and row["termination"] == "completed":
                by_key[(row["scenario"], row["strategy"], row["batch_size"], row.get("verify_batch", "1"))].append(row)
        for (scenario, strategy, batch, group), rows in sorted(by_key.items()):
            claim = f"X-{run}-{scenario.removeprefix('m1-')}-{strategy}-close{batch}-verify{group}"
            for metric, _, short, digits in METRICS:
                digits = max(digits, 2)
                samples = [scale(metric, float(row[metric])) for row in rows]
                median = statistics.median(samples)
                claims.append([f"{claim}-{short}", metric, f"{median:.{digits}f}", f"{min(samples):.{digits}f}",
                               f"{max(samples):.{digits}f}", len(rows), "finite-trace completion", layer(strategy),
                               f"scenarios/{scenario}.toml", f"bench/{run}.toml", relative(path),
                               f"scenario={scenario}, strategy={strategy}, batch_size={batch}, "
                               f"verify_batch={group}, valid=true",
                               one(rows, "commit")[:12], one(rows, "hardware"), one(rows, "os")])
    return claims


def write_table(path, header, rows):
    with open(path.with_suffix(".csv"), "w", newline="") as handle:
        writer = csv.writer(handle, lineterminator="\n")
        writer.writerow(header)
        writer.writerows(rows)
    with open(path.with_suffix(".md"), "w") as handle:
        handle.write("| " + " | ".join(header) + " |\n")
        handle.write("|" + "---|" * len(header) + "\n")
        for row in rows:
            handle.write("| " + " | ".join(str(cell) for cell in row) + " |\n")


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    results, output = Path(sys.argv[1]), Path(sys.argv[2])
    (output / "figures").mkdir(parents=True, exist_ok=True)
    claims = []

    groups = finite(results)
    scenarios = sorted({scenario for scenario, _ in groups},
                       key=lambda name: (int(groups[next(k for k in groups if k[0] == name)][0][0]["payments"]), name))
    table = []
    for scenario in scenarios:
        for strategy in STRATEGIES:
            if (scenario, strategy) not in groups:
                continue
            rows, raw, run = groups[(scenario, strategy)]
            claim = f"F-{scenario.removeprefix('m1-')}-{strategy}"
            line = [claim, scenario, strategy, len(rows)]
            for metric, _, short, digits in METRICS:
                samples = [scale(metric, float(row[metric])) for row in rows]
                median = statistics.median(samples)
                line.append(f"{median:.{digits}f}")
                claims.append([f"{claim}-{short}", metric, f"{median:.{digits}f}", f"{min(samples):.{digits}f}",
                               f"{max(samples):.{digits}f}", len(rows), "finite-trace completion", layer(strategy),
                               f"scenarios/{scenario}.toml", f"bench/{run}.toml", raw,
                               f"scenario={scenario}, strategy={strategy}, valid=true",
                               one(rows, "commit")[:12], one(rows, "hardware"), one(rows, "os")])
            table.append(line)
    write_table(output / "finite-summary",
                ["claim", "scenario", "strategy", "runs"] + [title for _, title, _, _ in METRICS], table)

    fig, axes = plt.subplots(2, 4, figsize=(22, 9))
    width = 0.8 / len(STRATEGIES)
    for axis, (metric, title, _, _) in zip(axes.flat, METRICS):
        for offset, strategy in enumerate(STRATEGIES):
            positions, medians, lows, highs = [], [], [], []
            for index, scenario in enumerate(scenarios):
                if (scenario, strategy) not in groups:
                    continue
                samples = [scale(metric, float(row[metric])) for row in groups[(scenario, strategy)][0]]
                median = statistics.median(samples)
                positions.append(index + offset * width)
                medians.append(median)
                lows.append(median - min(samples))
                highs.append(max(samples) - median)
            axis.bar(positions, medians, width, yerr=[lows, highs], capsize=2, label=strategy)
        axis.set_xticks([index + 1.5 * width for index in range(len(scenarios))])
        axis.set_xticklabels([name.removeprefix("m1-") for name in scenarios], rotation=20, ha="right", fontsize=8)
        axis.set_title(title, fontsize=10)
        if metric in ("entry_compression", "byte_compression"):
            axis.set_yscale("log")
    axes.flat[-1].axis("off")
    axes.flat[-1].legend(*axes.flat[0].get_legend_handles_labels(), loc="center", fontsize=10)
    any_rows = next(iter(groups.values()))[0]
    fig.suptitle("Finite-trace completion (not sustainable throughput); in-memory, 1 worker, batch 1,000. Baselines are "
                 "normalized-mechanism; bajillion-partial keeps its signature work (partial native-guarantee, no QMDB).\nBars: median, whiskers: min/max. "
                 f"{one(any_rows, 'hardware')}, {one(any_rows, 'os')}", fontsize=10)
    fig.tight_layout()
    fig.savefig(output / "figures" / "finite-metrics.png", dpi=120)

    # Saturation runs of the non-baseline strategies: pass counts and median p99 per offered rate.
    table = []
    for run in PROTOCOL_SATURATION_RUNS:
        path = results / run / "points.csv"
        if not path.exists():
            continue
        groups = defaultdict(list)
        for row in read(path):
            groups[(row["strategy"], row["phase"], float(row["offered_rate"]))].append(row)
        for (strategy, phase, rate), rows in sorted(groups.items()):
            p99 = [float(row["latency_p99_ms"]) for row in rows if row["latency_p99_ms"]]
            strict = sum(passes(row, True) for row in rows)
            relaxed = sum(passes(row, False) for row in rows)
            median = f"{statistics.median(p99):.2f}" if p99 else ""
            claim = f"P-{run}-{strategy}-{phase}-{rate:.0f}"
            table.append([claim, run, one(rows, "batch_size"), strategy, phase, f"{rate:.0f}", len(rows),
                          f"{strict} of {len(rows)}", f"{relaxed} of {len(rows)}",
                          f"{sum(row['pass_p99'] == 'true' for row in rows)} of {len(rows)}", median])
            common = ["open-loop saturation", layer(strategy), f"scenarios/{one(rows, 'scenario')}.toml",
                      f"bench/{run}.toml", relative(path)]
            selector = f"phase={phase}, strategy={strategy}, offered_rate={rate:.0f}"
            tail = [one(rows, "commit")[:12], one(rows, "hardware"), one(rows, "os")]
            claims.append([f"{claim}-strict", "runs_passing_fr6", strict, "", "", len(rows)] + common +
                          [selector + "; FR6 strict"] + tail)
            if p99:
                claims.append([f"{claim}-p99", "latency_p99_ms", median, f"{min(p99):.2f}", f"{max(p99):.2f}",
                               len(p99)] + common + [selector] + tail)
    if table:
        write_table(output / "saturation-protocols-summary",
                    ["claim", "run", "payments per close", "strategy", "phase", "offered rate (payments/s)",
                     "runs", "FR6 strict: runs passing", "relaxed rule: runs passing", "runs within p99 limit",
                     "median p99 (ms)"], table)

    points_path = results / SATURATION_RUN / "points.csv"
    if points_path.exists():
        points = [row for row in read(points_path) if row["phase"] == "confirmed"]
        raw = relative(points_path)
        strict_rates = sustainable_rates(points, True)
        relaxed_rates = sustainable_rates(points, False)
        top = max(float(row["offered_rate"]) for row in points)
        table = []
        for strategy in STRATEGIES:
            if strategy not in strict_rates:
                continue
            rows = [row for row in points if row["strategy"] == strategy]
            at_top = [row for row in rows if float(row["offered_rate"]) == top]
            common = ["open-loop saturation", layer(strategy),
                      f"scenarios/{one(rows, 'scenario')}.toml", f"bench/{SATURATION_RUN}.toml", raw]
            tail = [one(rows, "commit")[:12], one(rows, "hardware"), one(rows, "os")]
            line = [f"S-{strategy}", strategy, len(strict_rates[strategy])]
            for name, rates, strict, rule in (
                    ("strict", strict_rates, True, "FR6: correctness, p99, final queue and pass_queue_slope_strict"),
                    ("relaxed", relaxed_rates, False, "relaxed queue rule: sustainable=true")):
                values = rates[strategy].values()
                median = statistics.median(values)
                passed = sum(passes(row, strict) for row in at_top)
                line += [f"{median:.0f}", f"{sum(passes(row, strict) for row in rows)} of {len(rows)}",
                         f"{passed} of {len(at_top)}"]
                claims.append([f"S-{strategy}-{name}-rate", f"median_highest_passing_rate_{name}", f"{median:.0f}",
                               f"{min(values):.0f}", f"{max(values):.0f}", len(values)] + common +
                              [f"phase=confirmed, strategy={strategy}; highest rate per repetition, {rule}; "
                               "0 means no rate passed"] + tail)
                claims.append([f"S-{strategy}-{name}-top", f"runs_passing_at_{top:.0f}_{name}", passed, "", "",
                               len(at_top)] + common +
                              [f"phase=confirmed, strategy={strategy}, offered_rate={top:.0f}; {rule}"] + tail)
            table.append(line)
        write_table(output / "saturation-summary",
                    ["claim", "strategy", "repetitions",
                     "FR6 strict: median highest passing rate (0 = none)", "FR6 strict: points passing",
                     f"FR6 strict: runs passing at {top:.0f}/s",
                     "relaxed rule: median highest passing rate", "relaxed rule: points passing",
                     f"relaxed rule: runs passing at {top:.0f}/s"], table)

        fig, axis = plt.subplots(figsize=(8, 5))
        for strategy in STRATEGIES:
            by_rate = defaultdict(list)
            for row in points:
                if row["strategy"] == strategy and row["latency_p99_ms"]:
                    by_rate[float(row["offered_rate"])].append(float(row["latency_p99_ms"]))
            if not by_rate:
                continue
            xs = sorted(by_rate)
            medians = [statistics.median(by_rate[x]) for x in xs]
            axis.errorbar(xs, medians,
                          yerr=[[m - min(by_rate[x]) for m, x in zip(medians, xs)],
                                [max(by_rate[x]) - m for m, x in zip(medians, xs)]],
                          marker="o", capsize=3, label=strategy)
        limit = float(points[0]["p99_limit_ms"])
        axis.axhline(limit, color="grey", linestyle="--", label=f"p99 limit {limit:g} ms")
        axis.set_yscale("log")
        axis.set_xlabel("Offered rate (payments/s)")
        axis.set_ylabel("p99 latency from scheduled send (ms)")
        axis.set_title("Throughput-latency frontier, confirmed points (median, min/max)\n"
                       f"{one(points, 'hardware')}, {one(points, 'os')}", fontsize=9)
        axis.legend(fontsize=8)
        fig.tight_layout()
        fig.savefig(output / "figures" / "saturation-frontier.png", dpi=120)

    claims += extra_claims(results)
    with open(output / "claims.csv", "w", newline="") as handle:
        writer = csv.writer(handle, lineterminator="\n")
        writer.writerow(["claim", "metric", "median", "min", "max", "runs", "measurement", "layer", "scenario_file",
                         "bench_config", "raw_file", "record_filter", "commit", "hardware", "os"])
        writer.writerows(claims)
    missing = sorted({path for claim in claims for path in claim[8:11] if not (ROOT / path).exists()})
    if missing:
        sys.exit(f"claims reference missing files: {missing}")
    print(f"wrote {len(claims)} claims to {output / 'claims.csv'}")


if __name__ == "__main__":
    main()

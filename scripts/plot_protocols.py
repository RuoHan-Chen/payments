#!/usr/bin/env python3
"""Cross-protocol summary table and figures.

Usage: plot_protocols.py <results-root> <output-directory>
Reads <results-root>/m5-protocols/records.csv and the raw logs under <results-root>/external.
Every row keeps its unit and timer boundary; the rows are not one ranking.
"""
import csv
import re
import statistics
import sys
from collections import defaultdict
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

LOCAL = {
    "individual": ("Individual apply", "baseline"),
    "ordered-batch": ("Ordered batch", "baseline"),
    "net-clearing": ("Net clearing", "baseline"),
    "gateway-model": ("Circle-style model (gateway-model)", "model"),
    "bajillion-partial": ("Bajillion operator + check (partial adapter)", "bajillion"),
}
COLORS = {"baseline": "#6b7280", "model": "#7c3aed", "bajillion": "#d97706",
          "tigerbeetle": "#dc2626"}
UNITS = {"ms": 1e-3, "s": 1.0, "µs": 1e-6, "us": 1e-6, "ns": 1e-9}


def median(values):
    return statistics.median(values)


def local_rows(root):
    groups = defaultdict(list)
    for row in csv.DictReader(open(root / "m5-protocols" / "records.csv")):
        assert row["valid"] == "true", row
        groups[(row["scenario"], row["strategy"])].append(row)
    rows = []
    for (scenario, strategy), records in sorted(groups.items()):
        label, kind = LOCAL[strategy]
        field = lambda name: median([float(r[name]) for r in records])
        rows.append({
            "system": label, "kind": kind, "evidence": "measured, this study",
            "workload": scenario, "unit": "payments/s (finite trace, 1 worker)",
            "rate": field("completion_payments_per_second"),
            "cpu_seconds_per_million": field("cpu_seconds_per_million_accepted"),
            "p99_ms": field("submit_p99_us") / 1000,
            "settlement_bytes_per_payment": field("settlement_bytes_per_accepted"),
            "peak_rss_mib": field("peak_rss_bytes") / 2**20,
            "runs": len(records), "source": "m5-protocols/records.csv",
        })
    return rows


def commonware_rows(root):
    rows = []
    directory = root / "external" / "commonware-legacy"
    for log in sorted(directory.glob("N_*.log")):
        text = log.read_text()
        rss = re.search(r"Maximum resident set size \(kbytes\): (\d+)", text)
        for name, low, lu, mid, mu, high, hu in re.findall(
                r"(bajillion::\S+/[^\n]*)\n\s+time:\s+\[([\d.]+) (\S+) ([\d.]+) (\S+) ([\d.]+) (\S+)\]",
                text):
            entries = re.search(r" E=(\d+)", name)
            seconds = float(mid) * UNITS[mu]
            rows.append({
                "system": "Commonware Bajillion, own benchmark", "kind": "bajillion",
                "evidence": "measured, Commonware harness dd6d60c, 16 workers on 8 CPUs",
                "workload": name, "unit": "payer rows/s (one epoch)" if entries else "",
                "rate": int(entries.group(1)) / seconds if entries else "",
                "seconds": seconds, "low_seconds": float(low) * UNITS[lu],
                "high_seconds": float(high) * UNITS[hu],
                "peak_rss_mib": int(rss.group(1)) / 1024 if rss else "",
                "runs": 1, "source": f"external/commonware-legacy/{log.name}",
            })
    return rows


def tigerbeetle_rows(root):
    groups = defaultdict(list)
    for log in sorted((root / "external" / "tigerbeetle").glob("accounts-*.log")):
        text = log.read_text()
        value = lambda pattern: float(re.search(pattern, text).group(1))
        groups[log.name.split(".run-")[0]].append({
            "rate": value(r"load accepted = (\d+) tx/s"),
            "p99": value(r"batch latency p99\s+= (\d+) ms"),
            "rss": value(r"rss = (\d+) bytes"),
            "batch": value(r"transfer batch size = (\d+) txs"),
        })
    rows = []
    for name, runs in sorted(groups.items()):
        rates = [run["rate"] for run in runs]
        rows.append({
            "system": "TigerBeetle 0.17.9, own benchmark", "kind": "tigerbeetle",
            "evidence": "measured, 1 replica on local disk", "workload": name,
            "unit": "transfers/s (no signature checks)", "rate": median(rates),
            "rate_min": min(rates), "rate_max": max(rates),
            "p99_ms": median([run["p99"] for run in runs]),
            "peak_rss_mib": median([run["rss"] for run in runs]) / 2**20,
            "runs": len(runs), "source": f"external/tigerbeetle/{name}.run-*.log",
        })
    return rows


def write_summary(rows, out):
    fields = ["system", "evidence", "workload", "unit", "rate", "rate_min", "rate_max",
              "seconds", "low_seconds", "high_seconds", "cpu_seconds_per_million", "p99_ms",
              "settlement_bytes_per_payment", "peak_rss_mib", "runs", "source"]
    with open(out / "summary.csv", "w", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=fields, extrasaction="ignore", lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def pick(rows, system_part, workload_part):
    return next(r for r in rows if system_part in r["system"] and workload_part in r["workload"])


def rate_figure(rows, out):
    bars = []
    for strategy in ("individual", "net-clearing", "gateway-model", "bajillion-partial"):
        label = LOCAL[strategy][0]
        for workload, short in (("uniform", "uniform"), ("repeated-pairs", "repeated pairs")):
            row = pick(rows, label, workload)
            bars.append((f"{label}\n{short}, payments/s", row["rate"], row["kind"]))
    for size in ("N=1024", "N=100000"):
        row = pick(rows, "Commonware", f"receive_apply/{size} ")
        bars.append((f"Bajillion validator, full receive-apply ({size.replace('N=', '')} payers)\n"
                     "payer rows/s, 16 threads; a row covers any number of payments",
                     row["rate"], "bajillion"))
    for size in ("transfers-100000", "transfers-1000000"):
        row = pick(rows, "TigerBeetle", size)
        bars.append((f"TigerBeetle ({int(size.split('-')[1]):,} transfers)\n"
                     "transfers/s, local data file, no signature checks", row["rate"], "tigerbeetle"))
    bars.reverse()
    fig, ax = plt.subplots(figsize=(11, 8.2))
    ax.barh([b[0] for b in bars], [b[1] for b in bars], color=[COLORS[b[2]] for b in bars])
    for index, bar in enumerate(bars):
        ax.text(bar[1] * 1.08, index, f"{bar[1]:,.0f}", va="center", fontsize=9)
    ax.set_xscale("log")
    ax.set_xlim(1_000, 4_000_000)
    ax.set_xlabel("operations per second (log scale). Units differ per bar: read the label.")
    ax.set_title("Measured on one Linux VM (8 CPUs): not one ranking\n"
                 "Each system does different work per operation and guarantees different things",
                 fontsize=11)
    ax.tick_params(axis="y", labelsize=8)
    fig.tight_layout()
    fig.savefig(out / "6-protocol-rates.png", dpi=160)
    plt.close(fig)


def cost_figure(rows, out):
    order = ["individual", "net-clearing", "gateway-model", "bajillion-partial"]
    fig, axes = plt.subplots(1, 2, figsize=(11, 4.2))
    panels = (("cpu_seconds_per_million", "CPU seconds per million accepted payments"),
              ("settlement_bytes_per_payment", "Settlement bytes per accepted payment"))
    for ax, (field, title) in zip(axes, panels):
        for offset, workload in ((-0.2, "uniform"), (0.2, "repeated-pairs")):
            values = [pick(rows, LOCAL[s][0], workload)[field] for s in order]
            ax.bar([i + offset for i in range(len(order))], values, width=0.4,
                   color=[COLORS[LOCAL[s][1]] for s in order],
                   alpha=1.0 if workload == "uniform" else 0.55,
                   label=workload.replace("-", " "))
            for i, value in enumerate(values):
                ax.text(i + offset, value, f"{value:,.1f}", ha="center", va="bottom", fontsize=8)
        ax.set_xticks(range(len(order)))
        ax.set_xticklabels(["individual", "net clearing", "Circle-style\nmodel",
                            "Bajillion\npartial"], fontsize=9)
        ax.set_title(title, fontsize=10)
        ax.legend(fontsize=8, title="solid: uniform, faded: repeated pairs")
    fig.suptitle("Same 100K-payment traces, 1,000 payments per settlement, one worker, in memory",
                 fontsize=10)
    fig.tight_layout()
    fig.savefig(out / "7-protocol-cost.png", dpi=160)
    plt.close(fig)


def main():
    root, out = Path(sys.argv[1]), Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    rows = local_rows(root) + commonware_rows(root) + tigerbeetle_rows(root)
    write_summary(rows, out)
    rate_figure(rows, out)
    cost_figure(rows, out)
    print(f"{len(rows)} summary rows -> {out}")


if __name__ == "__main__":
    main()

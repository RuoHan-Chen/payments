#!/usr/bin/env python3
"""Explanatory figures for the class report.

Usage: plot_class.py <results-root> <output-directory>
Reads raw finite-trace records; figure 1 is a concept diagram and uses no data.
"""
import csv
import statistics
import sys
from collections import defaultdict
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import FancyArrowPatch, FancyBboxPatch

COLORS = {
    "individual": "#6b7280",
    "ordered-batch": "#2563eb",
    "net-clearing": "#059669",
    "bajillion-partial": "#d97706",
}
CLOSE_RUNS = [(100, "m3-close-100"), (1000, "m3-bajillion"), (10000, "m3-close-10000"),
              (100000, "m3-close-100000")]
# Self time by symbol group, summed from docs/evidence/stage-07/profile-rerun-perf-report.txt.
PROFILE = [("ed25519 signature math\n(incl. SHA-512)", 96.1), ("SHA-256 hashing", 0.1),
           ("everything else\n(ledger, batching, netting, memory, kernel)", 3.8)]


def records(root, name):
    return list(csv.DictReader(open(Path(root) / name / "records.csv")))


def median(rows, field):
    return statistics.median(float(row[field]) for row in rows)


def box(ax, x, y, w, h, text, color):
    ax.add_patch(FancyBboxPatch((x, y), w, h, boxstyle="round,pad=0.02", fc=color, ec="#111827",
                                lw=1, alpha=0.9))
    ax.text(x + w / 2, y + h / 2, text, ha="center", va="center", fontsize=8.5)


def arrow(ax, x0, y0, x1, y1):
    ax.add_patch(FancyArrowPatch((x0, y0), (x1, y1), arrowstyle="-|>", mutation_scale=12,
                                 color="#111827", lw=1))


def concept(out):
    fig, ax = plt.subplots(figsize=(11, 5.4))
    ax.set_xlim(0, 11)
    ax.set_ylim(0.9, 6.4)
    ax.axis("off")
    ax.set_title("What each strategy settles for the same three payments\n"
                 "A pays B 5, A pays B 3, B pays A 2", fontsize=12)
    rows = [
        ("individual", "check signature,\nsettle now", "3 settlements\nA-5 B+5 | A-3 B+3 | B-2 A+2",
         "3 records\n(96 bytes each)"),
        ("ordered-batch", "check signature,\nqueue in order", "1 close holding\nthe 3 payments in order",
         "3 records\n(96 bytes each)"),
        ("net-clearing", "check signature,\nadd to per-account totals", "1 close holding\nnet change per account",
         "2 rows\nA -6, B +6"),
        ("bajillion-partial", "check payer's signed running\ntotal, operator countersigns",
         "1 close: one signed row per payer\nwith totals per recipient",
         "2 rows + 2 signatures\nA: B=8 | B: A=2\nvalidator re-checks them"),
    ]
    for i, (name, admit, close, settle) in enumerate(rows):
        y = 5.0 - i * 1.3
        ax.text(0.05, y + 0.45, name, fontsize=10, fontweight="bold", color=COLORS[name], va="center")
        box(ax, 2.0, y, 2.5, 0.9, admit, "#e5e7eb")
        box(ax, 5.1, y, 2.8, 0.9, close, "#dbeafe")
        box(ax, 8.5, y, 2.4, 0.9, settle, "#dcfce7")
        arrow(ax, 4.55, y + 0.45, 5.05, y + 0.45)
        arrow(ax, 7.95, y + 0.45, 8.45, y + 0.45)
    for x, label in [(3.25, "1. Admit each payment"), (6.5, "2. Close a batch"), (9.7, "3. What gets settled")]:
        ax.text(x, 6.05, label, ha="center", fontsize=10, fontweight="bold")
    fig.tight_layout()
    fig.savefig(out / "1-how-strategies-work.png", dpi=150)
    plt.close(fig)


def profile(out):
    fig, ax = plt.subplots(figsize=(8, 2.8))
    labels = [label for label, _ in PROFILE][::-1]
    values = [value for _, value in PROFILE][::-1]
    bars = ax.barh(labels, values, color=["#9ca3af", "#9ca3af", "#dc2626"])
    ax.bar_label(bars, fmt="%.1f%%", padding=3)
    ax.set_xlim(0, 105)
    ax.set_xlabel("share of CPU samples (uniform 100K, all four strategies, Linux)")
    ax.set_title("Where the CPU time goes: checking signatures, not settling")
    fig.tight_layout()
    fig.savefig(out / "2-where-time-goes.png", dpi=150)
    plt.close(fig)


def completion(root, out):
    base = [row for row in records(root, "m3-bajillion") if "100k" in row["scenario"]]
    grouped = records(root, "m4-verify-batch")
    fig, ax = plt.subplots(figsize=(9, 4.2))
    workloads = [("uniform", "uniform\n(random payer and payee)"),
                 ("repeated-pairs", "repeated pairs\n(same 100 pairs)")]
    series = [(name, name, None) for name in COLORS] + [("individual", "individual + grouped signature check (64)", "64")]
    width = 0.16
    for s, (strategy, label, group) in enumerate(series):
        values = []
        for key, _ in workloads:
            source = grouped if group else base
            rows = [row for row in source if key in row["scenario"] and row["strategy"] == strategy
                    and (group is None or row["verify_batch"] == group)]
            values.append(median(rows, "completion_payments_per_second"))
        xs = [w + (s - 2) * width for w in range(len(workloads))]
        bars = ax.bar(xs, values, width, label=label, color="#7c3aed" if group else COLORS[strategy],
                      hatch="//" if group else None)
        ax.bar_label(bars, labels=[f"{value / 1000:.1f}K" for value in values], fontsize=7.5, padding=2)
    ax.set_xticks(range(len(workloads)), [label for _, label in workloads])
    ax.set_ylabel("payments completed per second")
    ax.set_title("Finite-trace completion rate, 100K payments, 1,000 per close\n(shared Linux VM, 8 logical CPUs, medians)")
    ax.legend(fontsize=8, loc="upper center", ncol=2)
    ax.set_ylim(0, 105000)
    fig.tight_layout()
    fig.savefig(out / "3-completion-rate.png", dpi=150)
    plt.close(fig)


def close_size(root, out):
    data = defaultdict(dict)
    for size, name in CLOSE_RUNS:
        groups = defaultdict(list)
        for row in records(root, name):
            if "100k" in row["scenario"]:
                groups[("uniform" if "uniform" in row["scenario"] else "repeated-pairs", row["strategy"])].append(row)
        for key, rows in groups.items():
            data[key][size] = median(rows, "settlement_bytes_per_accepted")
    fig, axes = plt.subplots(1, 2, figsize=(11, 4.3), sharey=True)
    titles = {"uniform": "uniform: 10,000 accounts, random pairs",
              "repeated-pairs": "repeated pairs: the same 100 pairs"}
    for ax, workload in zip(axes, titles):
        for strategy in ["ordered-batch", "net-clearing", "bajillion-partial"]:
            points = sorted(data[(workload, strategy)].items())
            label = "individual / ordered-batch" if strategy == "ordered-batch" else strategy
            ax.plot([x for x, _ in points], [y for _, y in points], marker="o", color=COLORS[strategy], label=label)
            ax.annotate(f"{points[-1][1]:.2g}", (points[-1][0], points[-1][1]), textcoords="offset points",
                        xytext=(-4, 6), fontsize=8, color=COLORS[strategy], ha="right")
        ax.set_xscale("log")
        ax.set_yscale("log")
        ax.set_title(titles[workload], fontsize=10)
        ax.set_xlabel("accepted payments per close")
        ax.grid(alpha=0.3, which="both")
    axes[0].set_ylabel("settlement bytes per accepted payment")
    axes[0].legend(fontsize=8)
    fig.suptitle("Settlement size depends on how often accounts repeat inside one close (100K payments)")
    fig.tight_layout()
    fig.savefig(out / "4-bytes-vs-close-size.png", dpi=150)
    plt.close(fig)


def trade(root, out):
    rows = [row for row in records(root, "m4-verify-batch")
            if row["strategy"] == "individual" and "uniform" in row["scenario"]]
    fig, axes = plt.subplots(1, 3, figsize=(10, 3.6))
    panels = [("completion_payments_per_second", "payments completed per second", "higher is better"),
              ("cpu_seconds_per_million_accepted", "CPU seconds per 1M payments", "lower is better"),
              ("submit_p99_us", "p99 time to acknowledge (microseconds)", "lower is better")]
    for ax, (field, title, note) in zip(axes, panels):
        values = [median([row for row in rows if row["verify_batch"] == group], field) for group in ("1", "64")]
        bars = ax.bar(["one at a time", "groups of 64"], values, color=["#6b7280", "#7c3aed"])
        ax.bar_label(bars, fmt="{:,.0f}", padding=2)
        ax.set_title(f"{title}\n({note})", fontsize=9)
        ax.set_ylim(0, max(values) * 1.2)
    fig.suptitle("Grouped signature checking: 2.4 times the rate, 24 times the p99 wait\n(uniform 100K, shared Linux VM, 8 logical CPUs)")
    fig.tight_layout()
    fig.savefig(out / "5-throughput-latency-trade.png", dpi=150)
    plt.close(fig)


def main():
    root, out = sys.argv[1], Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    concept(out)
    profile(out)
    completion(root, out)
    close_size(root, out)
    trade(root, out)
    print(f"wrote 5 figures to {out}")


if __name__ == "__main__":
    main()

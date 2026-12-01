# Incremental Implementation Plan

This plan exposes the complete project trajectory while authorizing implementation one increment at a time. Every increment begins from reviewed `main`, updates `PROGRESS.md`, and stops at its completion gate.

## Stage 00: Feasibility and Related-Systems Spike

Determine whether the narrowed project is executable before designing adapters.

Deliver:

- Pinned upstream repository and commit.
- `commonware-clearing` version and required Rust toolchain.
- Required feature flags and supported platforms.
- Exact build and smoke commands for the merged crate's end-to-end tests, with captured output.
- A separate attempt at the legacy benchmark harness fetched from `refs/pull/4664/head` and pinned to `dd6d60c`, using `publication.py --workers 4` and its smallest safe fixture. The direct `cargo bench` path is prohibited because it hard-codes 16 workers; record that requirement as an unexecuted safety deviation if the wrapper is insufficient.
- A short evidence table comparing Commonware Bajillion, Circle Gateway Nanopayments, and TigerBeetle: fast path, settlement artifact, trust/safety guarantees, published metrics, and missing metrics.
- Recommendation: partial current-Bajillion adapter, native evidence only, or unresolved. The recommendation must state whether QMDB application stays outside the controlled layer.

Gate: current-crate smoke evidence, a reproducible legacy-harness result or blocker, the three-system evidence table, and an explicit adapter go/no-go decision. Time-box executable investigation to four focused hours.

## Stage 01: Workspace and Correctness Foundation

Create only the workspace components needed for deterministic correctness:

- Scenario schema.
- Compact payment trace and deterministic generator.
- Reference ledger.
- Ordered acceptance manifest with affected-account balances and checkpoint hashes.
- Unit and property tests at 100, 1,000, and 10,000 payments.
- A documented local verification gate (`cargo test`, `cargo clippy`, and the smallest bounded smoke configuration) run before each pull request. No CI workflow is planned.

Gate: identical traces reproduce from the same seed and the reference ledger passes conservation, rejection, duplicate, and replay invariants.

## Stage 02: Three Required Strategies

Implement behind the approved lifecycle:

- Individual per-payment apply.
- Ordered batch apply.
- Plain net clearing.

Gate: all three independently reproduce the reference acceptance manifest and final-state checkpoints for required workloads.

## Stage 03: Finite-Trace Benchmark Harness

Add stage timing, process-tree RSS sampling, raw JSON/CSV records, randomized strategy order, repeated runs, and safety stops.

Run finite traces at 10K and 100K payments first. Attempt 1M only after safe lower scales.

Gate: valid raw results and initial plots for uniform and repeated-pair workloads without calling completion throughput sustainable TPS.

## Stage 04: Minimum Saturation and Analysis

Add the deterministic non-repeating stream, open-loop scheduler, queue measurements, p99 limits, and queue-slope criterion.

Gate: confirmed sustainable-throughput points for the three required strategies with paired evidence and no correctness failures.

This stage is part of the one-week minimum. It follows the finite-trace harness because the same scheduler, metrics, safety watchdog, and correctness oracle are prerequisites. Cut native Bajillion integration and optimization before cutting this stage.

## Stage 05: Native Commonware Evidence

Preserve the pinned current-crate smoke result and legacy-harness attempt. Integrate a partial production Bajillion adapter only if Stage 00 proved that the store-free helpers fit without semantic distortion. Keep QMDB application and unavoidable accountability work in the native-guarantee track.

Gate: reproducible native results or documented blocker, plus an explicit comparison-layer decision.

## Stage 06: Report-Ready Evidence

Generate final tables and figures for throughput, p99, CPU, peak RSS, encoded bytes, entry compression, and byte compression. Add the Commonware/Circle/TigerBeetle architecture and evidence table, with published numbers labeled by source, hardware, stage, and guarantee envelope.

Gate: every headline claim maps to a checked-in scenario and raw-result record.

## Stage 07: Optional Optimization

Proceed only if the report is already viable. Select one bottleneck from profile evidence, state the hypothesis before editing, implement one bounded change, and run identical paired before/after scenarios.

Gate: accept only when correctness is unchanged and the paired interval excludes zero improvement without a material regression. A rejected or neutral result is valid.

## Stage 08: Measured Cross-Protocol Comparison

Added after Stage 07 at the owner's request. Measure Bajillion beside other protocols on the Linux VM: Commonware's legacy benchmark (16 workers, Linux VM only), TigerBeetle's own benchmark, and a local model of Circle Gateway's published mechanism on the shared traces. Never contact Circle. Report each number with its unit, timer boundary and guarantee.

Gate: every local run matches the reference ledger, every external run exits successfully with raw logs checked in, and the write-up presents no cross-system ranking.

## Assignment Template

> Read the complete design and implementation plan for context. Implement only **Stage NN**. Do not begin later stages. First inspect the repository and propose the smallest compatible change. Preserve machine-safety limits, run the stage verification commands, update `PROGRESS.md` with evidence, and stop at the completion gate. If Commonware's real API conflicts with the design, report the exact conflict rather than inventing an abstraction.


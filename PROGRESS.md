# Project Progress

## Current State

- Design: approved, reviewed through three adversarial rounds, final review score 9/10.
- Repository setup: complete locally.
- Implementation: Stage 00 complete; Stage 01 not started.
- Authoritative benchmark machine: Apple M4, 24 GB RAM, macOS.

## Active Increment

**Stage 00: feasibility and related-systems spike**

Status: Complete, pending PR review. Evidence: `docs/stage-00-evidence.md`.

### Objective

Verify the current Commonware crate and the separate legacy benchmark harness, research the safety/performance differences among Commonware, Circle Gateway, and TigerBeetle, and decide whether a partial current-Bajillion adapter is feasible.

### Preliminary read-only findings to reproduce

- `commonware-clearing` v2026.11.0 requires Rust 1.95 or newer and is ALPHA.
- Merged PR #5591 provides protocol helpers and end-to-end tests but no clearing benchmark target.
- The published benchmark harness is on closed, unmerged PR #4664 at commit `dd6d60c`, fetchable through `refs/pull/4664/head`, and uses an older API.
- Its direct `cargo bench` path hard-codes 16 worker threads. Stage 00 must use `publication.py --workers 4` or leave the 16-thread path unexecuted and record the safety deviation.
- Most current operator and validator check/settle helpers are store-free; the validator's final apply path uses QMDB. This suggests a partial adapter may be feasible, but no adapter has been built.

### Completion gate

Record all of:

1. A pinned successful smoke run through the merged crate's end-to-end tests, or complete reproducible blocker evidence.
2. A pinned attempt at the legacy PR #4664 harness using `publication.py --workers 4` and its smallest safe fixture, labeled as historical and unpublished. If that wrapper cannot cover the required path, record the hard-coded 16-worker requirement without running it.
3. A source-backed comparison of Commonware, Circle Gateway, and TigerBeetle covering fast path, settlement representation, safety guarantees, published measurements, and missing measurements.
4. A go/no-go recommendation for a partial current-Bajillion adapter, including the treatment of QMDB application.

### Non-goals

- Do not scaffold the controlled benchmark workspace.
- Do not implement settlement strategies.
- Do not implement the Bajillion adapter during this stage.
- Do not add durable storage, saturation tests, Circle traffic, or optimizations.
- Do not use paid cloud resources.

## Completed Increments

- Repository design and agent execution contract.
- Stage 00 (Linux cloud agent; smoke and feasibility evidence only):
  - `cargo test -p commonware-clearing --locked -j 4` at Commonware `40723078` with rustc 1.99.1: exit 0; 56 unit, 61 end-to-end and 1 doc-test passed; wall time 3:18; peak RSS 0.91 GiB.
  - Legacy PR #4664 at `dd6d60c`: `publication.py plan --workers 4 ...` exited 0. No execution mode is safe, because every one reaches `fixtures.rs:36` `WORKERS = 16`.
  - Three-system evidence table and architecture primer written.
  - Adapter decision: GO for a partial adapter covering `Request::verify`, `Verified::admit`, `Receipt::issue`, `Close::assemble` and `Close::check`. `Checked::settle` and `Checked::apply` use QMDB and stay in the native track.

## Deviations

- Stage 00 ran on a Linux cloud agent, not the M4. No headline numbers were produced.
- The current-crate tests need a full (non-sparse) workspace checkout; the first sparse attempt failed with a missing `actor/Cargo.toml`.
- The legacy harness was not executed. Its 16-worker requirement is recorded as an unexecuted safety deviation.
- The preliminary finding that validator settle is store-free was wrong. `Checked::settle` stages QMDB batches.
- 2026-11-28 gap-fill of the Stage 00 comparison (docs only, no increment started): Circle's developer docs describe net balance changes per batch, so the earlier "no netting" statement was corrected in `docs/research/architecture-primer.md` and `docs/stage-00-evidence.md`; Base's EIP-2537 support is now confirmed. Verified with `git diff --check` (clean).

- The merged current Commonware crate has no official clearing benchmark target. Stage 00 now uses current end-to-end tests for smoke evidence and the unmerged PR #4664 harness only for labeled historical replication.

## Risks

- `commonware-clearing` is ALPHA; pin commit `40723078` and expect API breaks on upgrade.
- No published operator acknowledgement-throughput number exists, so the external comparison relies on settlement-stage timings only.
- The partial adapter excludes QMDB, so its results must be labeled normalized-mechanism rather than native-guarantee.

## Recommended Next Increment

Stage 01: workspace and correctness foundation. Pin a Rust toolchain of 1.95 or newer in `rust-toolchain.toml`, then add the trace generator, reference ledger, and local verification gate.

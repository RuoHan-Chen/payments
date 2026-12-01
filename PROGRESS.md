# Project Progress

## Current State

- Benchmark design: approved, reviewed through three adversarial rounds, final review score 9/10. Operator plan: approved and engineering-reviewed; no operator code has been implemented.
- Repository setup: complete locally.
- Implementation: Stages 00 through 08 complete.
- Benchmark machine: the Linux cloud-agent VM (shared, Intel Xeon, 8 logical CPUs, 31 GiB RAM), by owner decision on 2026-11-29. An Apple M4 rerun is optional.
- The 12-PR core benchmark stack (#3, #4, #7, #8, #10-#15, #19, #20) was merged to `main` on 2026-12-01. Side experiments #16-#18 and unrelated PRs #6/#9 remain unmerged.

## Active Increment

**Operator Phase 1, PR 1: Commonware API feasibility probe**

Status: Authorized for the next agent to begin from current `main`; no work started.

Scope: answer Open Questions 1-3 in `docs/designs/bajillion-operator-engine.md`
with a small compile-and-run probe against pinned `commonware-clearing =2026.11.0`:
whether request/state/signature types can cross worker threads, whether the
public API supports one signed state covering multiple payments, and how the
crate treats close finality. Record the exact API evidence and a go/fallback
decision. Stop if the real API conflicts with the plan.

Gate: a written, reproducible result with commands and output, and a decision
on sender-owned lanes versus the staged-pipeline fallback. Open a PR for this
increment and stop for review; do not start PR 2 early.

Non-goals: no engine, client crate, benchmarks, networking, persistence, chain
integration, or merge of the side experiments. Before editing, restate scope,
files, assumptions and verification commands per `AGENTS.md`.

## Previous Increment (benchmark scope)

**Scope change: Linux VM results are the study's results (owner decision, 2026-11-29)**

Status: Complete, merged as PR #20 on 2026-12-01.

The owner dropped the requirement that headline measurements come from the Apple M4: "no need to run on m4, linux or whatever env you ran is good enough". Changed: the design (dated note plus the four superseded statements), `AGENTS.md`, `README.md`, the PR template, the reports' status lines and two figure titles. Not changed: any measurement, FR6, FR14, the comparison-layer labels, the 4-worker cap on the M4, the safety budget. The directory name `results/linux-smoke` is kept to avoid rewriting every claim-map path.

What the change does not fix: no sustainable rate passes FR6; saturation runs show stalls from the shared VM; comparisons use five repetitions, not the ten FR14 targets; `bajillion-partial` and `gateway-model` are not like for like with the baselines. Older entries below that call results "smoke evidence" or recommend M4 reruns predate this decision.

Commands and results: `python3 scripts/plot_class.py results/linux-smoke report/linux-smoke/class` (5 figures); `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (50 passed, 0 failed), the bounded `finite` smoke run (3 records) and `git diff --check`, all passing. A follow-up after PR #20 fixed the report's remaining "smoke results" label, kept optional M4 reruns out of `results/linux-smoke`, and added the shared host and CPU count to two class chart titles.

Recommended next increment: owner decision on the FR6 queue rule.

## Previous Increment (missing runs)

**Missing runs: hot-recipient workload and saturation of the non-baseline strategies (requested by the owner; not a plan stage)**

Status: Complete, pending PR review. Linux smoke evidence only; nothing was run on the M4.

Scope stated before editing: add the design's hot-recipient workload (M2), run it on all five local strategies, and run the open-loop saturation harness on `bajillion-partial` and the local Circle-style model (`gateway-model`). Non-goals: no change to FR6, the p99 limit or any strategy; no optimization (the close-only parallel work is a separate PR by another session); no traffic to Circle.

Guesses (owner asleep):
- Hot-recipient parameters: 10 hot payees receive 80% of payments, payers uniform. The design names the workload without parameters.
- The saturation config gained `baselines`, `bajillion` and `gateway_model` switches; the existing configs keep their behaviour through defaults.
- After close size 1,000 failed, a second run at close size 100 was added instead of raising the 10 ms p99 limit.
- Two confirm fractions (50% and 80% of each screening knee) instead of four, to fit the run time.

Results:
- **Hot recipient, 100K payments, finite-trace completion (not sustainable throughput), 25 valid records at a clean commit.** Medians of 5: individual 29,431/s, ordered-batch 28,528/s, net-clearing 29,327/s, `gateway-model` 15,721/s, `bajillion-partial` 12,804/s. Settlement bytes per payment: 96.0, 96.0, 22.8, 22.9, 132.3. Hot payees shrink the net-clearing output (22.8 against 36.2 on uniform) but not the Bajillion close (132.3 on both), because its rows follow payers and the payers are still uniform. Claim rows `X-m2-hot-recipient-*`.
- **Saturation, close size 1,000 (`m6-saturation-protocols`): no rate passes.** At the lowest screened rate (1,419/s) p99 was 27 ms for `bajillion-partial` and 32 to 237 ms for `gateway-model`, against the 10 ms limit, while p50 stayed below 3 ms. Inference, not profiled: the close runs on the admission path and delays the payments that arrive during it.
- **Saturation, close size 100 (`m6-saturation-protocols-close100`): 59 points, all correct, clean commit, peak RSS 1.17 GiB. No design-compliant sustainable rate: 0 of 40 confirmed runs pass FR6.** Under the harness's relaxed queue rule (a labelled deviation), `bajillion-partial` passed 5, 4, 4, 4 of 5 at 2,379, 3,806, 6,728 and 10,765 payments/s and `gateway-model` passed 5, 4, 5, 4 of 5. Median p99 was 2.7 to 3.7 ms. The failures are single runs with p99 of 34 to 1,625 ms at unrelated rates, which points to stalls on this shared VM, not to a capacity limit. The screening knees (4,758/s and 13,456/s) are therefore also unreliable. Table: `report/linux-smoke/saturation-protocols-summary.md`; claim rows `P-*`.

Bajillion optimization candidates (assessment only; nothing implemented here):
- **Parallel close verification:** in progress in a separate PR by another session. Viable in principle, since the validator's per-row signature checks are independent; must stay within the 4-worker M4 cap.
- **Close off the admission path:** the close-size-1,000 result suggests the close blocks arrivals. Not measured; needs a profile first.
- **Grouped signature verification:** already rejected by the design's gate (p99 regression; batch verification accepts signatures the strict check rejects).
- **Smaller closes:** a configuration choice, not an optimization; it trades p99 for settlement bytes (see the close-size sweep).

Risks: saturation points come from a shared 8-CPU VM with visible stalls; five repetitions, not the ten of the headline target; the hot-recipient parameters are this project's choice.

Commands (benchmarks from a clean worktree):

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
./target/release/finite bench/m2-hot-recipient.toml results/linux-smoke/m2-hot-recipient
./target/release/saturation bench/m6-saturation-protocols.toml results/linux-smoke/m6-saturation-protocols
./target/release/saturation bench/m6-saturation-protocols-close100.toml results/linux-smoke/m6-saturation-protocols-close100
python3 scripts/build_report.py results/linux-smoke report/linux-smoke
```

Recommended next increment: rerun everything on the M4; decide whether to revise FR6's queue rule, since a flat queue fails it as written.

## Previous Increment (review corrections)

**Review corrections (requested by the owner's reviewer; not a plan stage)**

Status: Complete, pending PR review.

Scope stated before editing: confirm each reviewer finding against code and raw data, then correct claims, labels, scripts and evidence. Where a number misses a design rule, the claim is corrected and the rule is kept. Non-goals: no change to the design, the saturation rule in the harness, or the raw saturation data; no M4 runs. Guess (owner asleep): corrections are one PR on top of the stack, not edits to each stage branch, to avoid rebasing eight stacked branches.

| # | Finding | Confirmed | Correction |
|---|---|---|---|
| 1 | 25,742/s fails FR6 | Yes: 0 of 15 runs at 25,742/s and 1 of 60 confirmed points pass FR6 (2 of 60 pass its slope condition) | Reports state no sustainable rate. `build_report.py` reports the strict rule first and the relaxed rule as a labelled deviation |
| 2 | `bajillion-partial` mislabelled normalized-mechanism | Yes | Relabelled partial native-guarantee in code comments, claim map, reports; comparisons marked not like for like |
| 3 | Close sweep: no claims, dirty worktree, 3 repetitions, no warm-up | Yes | Rerun at a clean commit with 5 repetitions and one warm-up; claim rows `X-m3-close-*` added |
| 4 | Grouped verification misses the bar; equivalence unproven | Yes. New test builds a signature that `verify_strict` rejects and batch verification accepts | Reported as a rejected optimization; stays off by default |
| 5 | Mean and t-interval instead of median and bootstrap | Yes | `analyze_verify_batch.py` now uses the median paired difference with a 10,000-resample paired bootstrap |
| 6 | No raw profile behind 92.4% | Yes, raw data was not kept | Profile rerun with command and `perf report` output checked in: 96.1% |
| 7 | CRLF in generated CSVs | Yes | Writers use LF; files regenerated |
| 8 | Committed `.pyc` | Yes | Removed; `__pycache__/` ignored |
| 9 | Smoke run records peak RSS 0 | Yes: runs shorter than the 100 ms sampling interval | `take_peak_rss` also reads memory when called |
| 10 | "40,000,000 gas/s fee-market target" | Could not verify it | Sentence and the derived 800 TPS removed from the primer in this stack. PR #6 belongs to another session and was not touched |

Commands:

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace   # 47 passed
for n in 100 10000 100000; do ./target/release/finite bench/m3-close-$n.toml results/linux-smoke/m3-close-$n; done   # from a clean worktree
python3 scripts/build_report.py results/linux-smoke report/linux-smoke
python3 scripts/analyze_verify_batch.py results/linux-smoke/m4-verify-batch/records.csv 1 64 > docs/evidence/stage-07/paired-summary.md
python3 scripts/plot_class.py results/linux-smoke report/linux-smoke/class
```

Risks and open items:

- The project has no sustainable-throughput result. A queue rule that a flat queue can pass needs a design decision by the owner.
- `commonware-clearing` has no supported switch for its signature work, so Bajillion cannot enter the normalized layer.
- The saturation raw records keep the harness's `sustainable` flag, which uses the relaxed rule. Read `pass_queue_slope_strict` for FR6.
- The rerun profile includes trace signing during setup.

Recommended next increment: owner decision on the FR6 queue rule, then M4 reruns.

## Previous Increment (Stage 08)

**Stage 08: measured cross-protocol comparison (requested after the class report; not in the original plan)**

Status: Complete, pending PR review.

Scope stated before editing: add a local model of Circle Gateway's published mechanism, run Commonware's legacy benchmark with 16 workers on the Linux VM (user-approved for Devin only), run TigerBeetle locally, and write a comparison for class. Non-goals: no traffic to Circle or any public service, no M4 results, no saturation run of the new strategy, no change to the existing strategies.

- `crates/payments-gateway-model`: `gateway-model` strategy. EIP-3009 authorizations as EIP-712 typed data, signer recovery with libsecp256k1 on submit, re-check of every authorization plus one attestation at settlement. 6 tests, including reference-ledger replay on uniform and repeated pairs.
- `bench/m5-protocols.toml` (`gateway_model = true`): 50 records, all valid. Medians at 100K payments:

| Strategy | Uniform payments/s | Repeated pairs payments/s | CPU s per million (uniform / pairs) | Bytes per payment (uniform / pairs) |
|---|---:|---:|---:|---:|
| individual | 29,682 | 30,273 | 34.5 / 33.8 | 96.0 / 96.0 |
| net-clearing | 29,599 | 29,738 | 34.6 / 34.5 | 36.2 / 4.0 |
| gateway-model | 15,724 | 15,743 | 65.1 / 65.3 | 36.3 / 4.1 |
| bajillion-partial | 12,567 | 20,507 | 81.5 / 49.9 | 132.3 / 13.8 |

- Commonware legacy harness at `dd6d60c`, 16 workers on 8 CPUs, profiles `N=1024 A=1024 B=512 K=1` and `N=100000 A=100000 B=512 K=1`: all 14 timed groups and both `sizes` runs exited 0. `receive-apply` median 25.6 ms and 1.49 s; `prepare` 1.95 ms and 214 ms. Peak RSS 1.1 GiB.
- TigerBeetle 0.17.9, 10,000 accounts, 3 runs each: 788,845 transfers/s at 100K transfers (p99 10 ms) and 423,015 at 1M (184,105 to 505,657; p99 98 ms). RSS 3.0 GiB, data file up to 1.8 GB, deleted after each run.
- `docs/protocol-comparison.md`, `scripts/plot_protocols.py`, `report/linux-smoke/protocols/` (summary.csv and two figures), and section 7 of `docs/class-report.md`.
- `AGENTS.md`: the 16-worker legacy harness is allowed on the Linux VM only; the M4 cap stays 4.

Commands:

```sh
./target/release/finite bench/m5-protocols.toml results/linux-smoke/m5-protocols
scripts/run_commonware_legacy.sh /home/ubuntu/upstream/legacy-4664 results/linux-smoke/external/commonware-legacy
scripts/run_tigerbeetle.sh /home/ubuntu/tb/tigerbeetle results/linux-smoke/external/tigerbeetle
python3 scripts/plot_protocols.py results/linux-smoke report/linux-smoke/protocols   # 30 summary rows
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

Deviations and risks:

- The 16-worker run breaks the earlier 4-worker rule by explicit user approval, for the Linux VM only. It is oversubscribed (8 CPUs) and not comparable with Commonware's published 16-core numbers.
- The legacy harness is an older, unmerged API than the pinned `commonware-clearing` 2026.11.0.
- `gateway-model` is a model. Its settlement payload (net balance changes plus a 65-byte attestation) and enclave step are assumptions; Circle publishes neither.
- The first `gateway-model` build used pure-Rust `k256` and completed about 3,400 payments/s. It was replaced by libsecp256k1 (about 15,700) before the recorded run; the k256 records were not kept.
- TigerBeetle ran its own workload (unsigned transfers, one replica), not our trace. Its 1M-transfer runs vary 2.7 times on the shared disk.
- The three systems use different units and timer boundaries. No cross-system ranking is supported.
- `report/linux-smoke/claims.csv` does not cover the new numbers; `report/linux-smoke/protocols/summary.csv` does.

Recommended next increment: rerun `bench/m5-protocols.toml` and `scripts/run_tigerbeetle.sh` on the M4 (not the Commonware legacy harness).

## Earlier Increment

**Review and class report (requested after Stage 07; not a stage in the implementation plan)**

Status: Complete, pending PR review.

- `docs/review.md`: what holds up, what is weaker than it looks, and which findings are worth presenting.
- Close-size sweep, the design's M3 batch-size item: `bench/m3-close-{100,10000,100000}.toml`, rerun in review with 5 repetitions and one warm-up at a clean commit, 120 records, all valid (the first sweep had 3 repetitions, no warm-up and a dirty worktree). With `m3-bajillion` (1,000) this gives four close sizes. Settlement bytes per accepted payment at 100K payments:

| Workload | Strategy | 100 | 1,000 | 10,000 | 100,000 |
|---|---|---:|---:|---:|---:|
| Uniform | net-clearing | 39.6 | 36.2 | 17.4 | 2.0 |
| Uniform | bajillion-partial | 137.3 | 132.3 | 101.5 | 49.8 |
| Repeated pairs | net-clearing | 25.3 | 4.0 | 0.40 | 0.04 |
| Repeated pairs | bajillion-partial | 87.6 | 13.8 | 1.39 | 0.14 |

- `bajillion-partial` completion rate rises with close size: 12,445 to 17,548 payments/s on uniform and 14,778 to 21,662 on repeated pairs. The baselines stay near 30,000.
- `scripts/plot_class.py` and five figures in `report/linux-smoke/class/`; `docs/class-report.md` with findings and a proposed presentation structure.
- `docs/report.md` finding 3 corrected to say the Bajillion close size on uniform depends on the close size.

Verification:

```sh
for c in 100 10000 100000; do ./target/release/finite bench/m3-close-$c.toml results/linux-smoke/m3-close-$c; done
python3 scripts/plot_class.py results/linux-smoke report/linux-smoke/class
python3 scripts/build_report.py results/linux-smoke /tmp/rep   # 157 claims, unchanged
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

Non-goals: no Rust source change, no M4 results, no saturation run of the sweep.

## Completed Increments

- Repository design and agent execution contract.
- Stage 00 (Linux cloud agent; smoke and feasibility evidence only):
  - `cargo test -p commonware-clearing --locked -j 4` at Commonware `40723078` with rustc 1.99.1: exit 0; 56 unit, 61 end-to-end and 1 doc-test passed; wall time 3:18; peak RSS 0.91 GiB.
  - Legacy PR #4664 at `dd6d60c`: `publication.py plan --workers 4 ...` exited 0. No execution mode is safe, because every one reaches `fixtures.rs:36` `WORKERS = 16`.
  - Three-system evidence table and architecture primer written.
  - Adapter decision: GO for a partial adapter covering `Request::verify`, `Verified::admit`, `Receipt::issue`, `Close::assemble` and `Close::check`. `Checked::settle` and `Checked::apply` use QMDB and stay in the native track.

- Stage 01 (Linux cloud agent, rustc 1.95.0; correctness evidence only):
  - Workspace with `crates/payments-core`: scenario schema, signed payment trace, seeded generator, reference ledger, acceptance manifest with checkpoint hashes, and the `smoke` binary.
  - Reference rules: checks run in the order duplicate ID, account range, signature, malformed, sequence, funds. Rejections change no balance or sequence but record the ID. Credits are spendable immediately in trace order. The 1 through 100 amount range applies to valid payments only.
  - `m0-uniform-10k.toml`: 9,908 accepted, 31 duplicate, 31 out-of-order, 30 insufficient-funds; realized rejection rate 0.92%; trace checksum `53753449...`, final hash `ada9bc1d...`.

- Stage 02 (Linux cloud agent; correctness evidence only):
  - `individual`, `ordered-batch` and `net-clearing` behind `payments_core::strategy::Strategy`, with shared admission and a `replay` checker.
  - All three match the reference decisions, checkpoints and final hash on the uniform and repeated-pair workloads at 100, 1,000 and 10,000 payments.

- Stage 03 (Linux cloud agent; smoke evidence only):
  - `finite` harness with watchdog, JSONL/CSV records and plots. `m1-core` 60 records and `m1-1m` 30 records, all valid, peak RSS 0.22 GiB.
  - All three strategies complete at about 30K accepted/s (uniform and repeated pairs, 1M payments). Net clearing settles 36 bytes per accepted payment on uniform and 4 on repeated pairs, against 96 for the other two. See `results/linux-smoke/plots/summary.csv`.

- Stage 04 (Linux cloud agent, rustc 1.95.0; smoke evidence only):
  - Open-loop saturation harness (`crates/payments-bench/src/saturation.rs`, `saturation` binary), `scripts/analyze_saturation.py`, configs `bench/m1b-*.toml`.
  - `m1b-saturation` at `7b2f60c`: 104 points (44 screening, 60 confirmed), all completed, zero correctness failures, peak RSS 0.18 GiB.
  - Screening knees: individual 29,868/s, ordered-batch 29,868/s, net-clearing 28,602/s. No rate meets the design's FR6 rule: 1 of 60 confirmed points passes it and 0 of 15 at the highest tested rate, 25,742/s. (Corrected in review: this entry first reported 25,742/s as the median sustainable rate under a relaxed queue rule.)
  - 46 of 60 confirmed points pass the relaxed queue rule. `m1b-near-knee` (confirmed at 90-100% of the knee) passed 11 of 45 points at random and is kept as evidence.

- Stage 05 (Linux cloud agent, rustc 1.95.0; smoke evidence only):
  - `crates/payments-commonware`: `BajillionPartial` over `commonware-clearing` `=2026.11.0` (`Request::verify`, `Verified::admit`, `State::acknowledge`, `Close::assemble`, `Close::check`, `Flow::settle`). No QMDB, certificates, receipts or challenges.
  - Decision: `bajillion-partial` joins the shared traces as a partial native-guarantee result (corrected in review: it was first labelled normalized-mechanism, but it keeps countersignatures and the signed-close check, which design line 274 requires to be disabled for that layer). No native-guarantee timing: `Checked::settle` and `Proposal::apply` need QMDB stores and the crate ships no benchmark; the legacy harness hard-codes 16 workers.
  - `m3-bajillion` at `d3e55b3`: 80 valid records, peak RSS 0.10 GiB. At 100K payments `bajillion-partial` completes at 12,658/s (uniform, 132.3 bytes per accepted) and 20,608/s (repeated pairs, 13.8 bytes per accepted); the other three complete at about 29,000/s.

- Stage 06 (Linux cloud agent; smoke evidence only):
  - `scripts/build_report.py`, `report/linux-smoke/` (summaries, two figures, `claims.csv` with 157 claims) and `docs/report.md`. Every measured row carries a claim id that maps to a scenario, bench config and raw file.

- Stage 07 (Linux cloud agent; smoke evidence only):
  - Profile: ed25519 arithmetic dominates (96.1% of whole-process samples in the review rerun, `docs/evidence/stage-07/profile-rerun-perf-report.txt`; the original 92.4% profile was not kept). Hypothesis committed before the change (`docs/evidence/stage-07/`).
  - Grouped signature verification (`verify_batches`, off by default). `m4-verify-batch` at `4145f0e`: 120 valid records; group 64 against 1 gives +42,150 to +42,563 payments/s in all six cells (about 2.4 times), every paired bootstrap 95% interval excludes zero; submit p99 rises from 45 to about 1,100 microseconds. Rejected under the design's bar (material p99 regression; not decision-equivalent on adversarial signatures); off by default.

## Deviations

- Stage 00 ran on a Linux cloud agent, not the M4. No headline numbers were produced.
- The current-crate tests need a full (non-sparse) workspace checkout; the first sparse attempt failed with a missing `actor/Cargo.toml`.
- The legacy harness was not executed. Its 16-worker requirement is recorded as an unexecuted safety deviation.
- The preliminary finding that validator settle is store-free was wrong. `Checked::settle` stages QMDB batches.
- Stage 01 ran on a Linux cloud agent, not the M4. Its results are correctness evidence only.
- Stage 01 covers the scenario schema and trace format from the design's Day 1 list. The result schema and safety watchdog are left to Stage 03, where the implementation plan places measurement.
- Stage 02 ran on a Linux cloud agent. Its results are correctness evidence only.
- The Stage 02 lifecycle is synchronous and single-worker. The design's `scheduled_at`, admission handles, `await_ack` timestamps and `snapshot_metrics` are measurement concerns and are left to Stage 03.
- `individual` has no separate close step, so its artifact count and bytes are zero. Stage 03 must define its per-payment settlement record before comparing artifact bytes across strategies.
- Dependencies are built at `opt-level = 3` in the dev profile so signature-heavy tests stay fast.
- Stage 03 ran on a Linux cloud agent. Its timings are smoke evidence only; rerun the same commands on the M4 for headline numbers.
- Stage 03 memory mode has no receipt construction or durable commit, so those FR5 stages are not recorded. Submit time covers signature check, admission checks and admission as one interval.
- The first `m1-repeated-pairs-100k` run rejected 80% of payments because the 100 payers drained their 10,000-unit balances. The repeated-pair M1 scenarios now start at 10,000,000 units; the bad results were discarded before commit.
- The swap-growth stop was added after the committed result runs. It does not touch the measured loop, and the records carry the commit they ran at (`86ce4c3` and its results-only successor).
- The watchdog does not watch disk, because the harness writes only its result files (under 1 MB).
- Stage 04 ran on a Linux cloud agent. Its rates are smoke evidence only; rerun on the M4 for headline numbers.
- Queue-slope criterion: FR6 requires the 95% upper bound of the final-window slope to be at most zero. A queue that is flat at zero has a bound just above zero, so the strict test passed only 2 of 60 confirmed points. The harness passes a point when the bound is at most `queue_slope_tolerance` times the offered rate (0.1%, about 26 payments/s of growth at the top rate) and records the strict result as `pass_queue_slope_strict`. The design should adopt a tolerance or a different stationarity test.
- Screening retries a failing rate once and fails it only if both attempts fail. Without this, one host stall inside a 10-second window failed rates as low as 20% of capacity and put the knees at 5K to 24K/s. Both attempts are recorded.
- Confirmed rates are 50% to 90% of the knee rather than a bracket around it. Sustainable throughput is therefore resolved to the nearest confirmed rate below the knee, not to the knee.
- Saturation covers the uniform workload only. Stage 03 showed the repeated-pair service time is the same.
- The scheduler and the strategy share one thread, and the thread spins while idle, so CPU seconds equal wall time and are not a cost measure for saturation points.

- The merged current Commonware crate has no official clearing benchmark target. Stage 00 now uses current end-to-end tests for smoke evidence and the unmerged PR #4664 harness only for labeled historical replication.

- Stage 05:
  - Stage 00 named `Receipt::issue` as part of the adapter. The adapter uses `State::acknowledge` (the operator's countersignature) instead and issues no receipts, because receipts open matrix cells of an already posted close and belong to the challenge path.
  - The simulated senders are given the reference decisions and the batch size, so each request extends the payer's last acknowledged state and restarts after each close. A real sender learns this from the operator's acknowledgement. Requests are built before timing.
  - The payer's authorization is its Bajillion state signature under a Commonware ed25519 key derived from the account index. The trace's own payment signature is not checked by this adapter, so a trace with invalid trace signatures would not be rejected the same way; current scenarios contain none.
  - `Close::check` consumes the close and keeps the checked matrix private, so `apply` also calls `Close::matrix` to build the next checkpoint. The validator therefore builds the matrix twice per close, which a QMDB-backed validator would not.
  - The checkpoint's balances root is a zero placeholder and payouts stay at genesis: no QMDB database exists in this adapter. `Close::check` does not read either.
  - `signature_verifications` in the records counts admission calls, not the validator's row checks.

- Stage 06:
  - The report contains Linux smoke numbers only, so it has no headline claims yet. The gate is met for the claims it does make.
  - The report's finite tables use the 10K and 100K rows from `m3-bajillion` (which reran the three baseline strategies beside the adapter) and not from `m1-core`; the two agree within noise.
  - The design's M2 items (hot-recipient workload, 4 workers) and M3 batch-size sweep were not run and are absent from the report.

- Stage 07:
  - Started before an M4 report exists, at the user's request to implement every stage; the plan says to start it once the report is viable.
  - The selected bottleneck is not one of the design's five optimization candidates, because the profile shows they target less than 5% of the run.
  - Before and after are two settings of one binary, not two commits. This keeps pairs interleaved in one process.
  - For group sizes above 1, `submit_seconds` is the run minus close and apply time, and every submit latency counts from the start of its group.
  - `docs/report.md` and `report/linux-smoke` were not regenerated and do not include this result.
- Review and class report:
  - Not an increment of the implementation plan; done at the user's request.
  - The sweep uses 3 repetitions and no warmup. Bytes and entries are deterministic; its rates are indicative only.
  - The sweep is in `claims.csv` as `X-m3-close-*` rows (added in review). The class figures are drawn from the same records.

## Risks

- `commonware-clearing` is ALPHA; pin commit `40723078` and expect API breaks on upgrade.
- No published operator acknowledgement-throughput number exists, so the external comparison relies on settlement-stage timings only.
- The partial adapter excludes QMDB, and keeps its signature work, so its results are partial native-guarantee results and are not like for like with the baselines.
- The reference ledger records an ID as seen before checking the signature, so a forged record can block a later valid record with the same ID. The generator never emits this case; strategies must copy the rule to match the manifest.
- The strategies share one admission component. A bug there would affect all three alike, so the reference ledger stays a separate implementation.
- With rejections present, close boundaries rarely fall on checkpoint positions. Batched strategies are then checked at checkpoints through admitted balances, and settled balances are checked against admitted balances after every close and against the final hash.
- Net clearing can carry more rows than payments on the uniform workload (two rows per payment when accounts rarely repeat). Netting only compresses when accounts repeat within a close.
- The manifest holds one entry per payment in memory (about 40 bytes each), which is fine up to the 10M-payment scenario cap.
- Peak RSS is sampled for the whole process, which also holds the shared trace and manifest, so it is the same for every strategy in a scenario and does not isolate strategy memory.
- Signature verification dominates the in-memory path, so strategy differences in completion time are within run-to-run noise. Stage 04 saturation points are likely to coincide for the same reason.
- Submit latency is service time per payment on a closed loop. It is not latency under load; Stage 04 measures that from scheduled send times.
- Saturation p99 on a shared VM is sensitive to host stalls: at 90% load a stall takes about nine times its length to drain. Expect cleaner results on the M4, and rerun a point before reading meaning into a single failure.
- Only the uniform arrival process is tested. Bursty arrivals would lower the sustainable rate for every strategy.
- `bajillion-partial` omits the QMDB settle and apply steps and certificates, so its numbers understate a full validator and must not be read as Bajillion's performance.
- `commonware-clearing` is ALPHA; the adapter is pinned to `=2026.11.0` and may not compile against later releases.
- Batch verification is not bit-for-bit `verify_strict`: a crafted signature with small-order components could pass a group check and fail a strict check. Honest signatures and the generator's forgeries behave identically. Do not enable grouping where strict rejection of such encodings matters.
- With grouped verification a group containing one bad signature is verified twice, so an attacker who can inject bad signatures removes the gain.
- Grouping was measured on a closed loop. Under open-loop arrival a group also waits to fill, which adds latency at low load unless a timeout is added.

## Recommended Next Increment

All planned stages are complete on Linux. Rerun the report inputs and `bench/m4-verify-batch.toml` on the Apple M4 (commands in `docs/report.md` and above), regenerate `report/m4`, and only then state headline numbers.

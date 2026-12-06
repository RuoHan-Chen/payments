# Micropayment Settlement Strategies: Results Report

Status: all measurements below are **Linux cloud-agent VM measurements** (Intel Xeon, 8 logical CPUs, 31.3 GiB RAM, Ubuntu 22.04, rustc 1.95.0, release build). By the owner's decision of 2026-11-29 these are the study's results; an Apple M4 rerun is optional, and its commands are in [Reproducing on the M4](#reproducing-on-the-m4). The directory name `results/linux-smoke` is kept from before that decision.

Every number in the measured tables carries a claim id. `report/linux-smoke/claims.csv` maps each id to its scenario file, bench configuration, raw result file, record filter, commit and hardware. `scripts/build_report.py` regenerates the tables, figures and claim map from the raw records.

## Question

Settling micropayments one at a time is expensive. Under identical seeded workloads, how do individual apply, ordered batching, plain net clearing and Commonware's Bajillion compare on throughput, latency, CPU, memory and settlement size?

## Method

- **Workloads.** Deterministic seeded traces over 10,000 accounts with ed25519-signed payments of 1 to 100 units. `uniform` picks payer and payee at random; `repeated_pairs` reuses 100 fixed pairs. About 1% of payments are invalid (duplicate, out of order, insufficient funds).
- **Correctness.** A reference ledger produces the accept/reject decision at every trace position and the final balance hash. A run is valid only if the strategy reproduces both. All runs reported here are valid.
- **Strategies** (one worker, in memory, 1,000 accepted payments per close):
  - `individual`: verify and settle each payment on submit.
  - `ordered-batch`: verify on submit, settle the ordered list at close.
  - `net-clearing`: verify on submit, settle one net delta per touched account at close.
  - `bajillion-partial`: `commonware-clearing` 2026.11.0. The operator verifies, admits and countersigns each payer's cumulative state; the close holds one signed row per active payer; the validator checks the close. **Partial:** Commonware's QMDB settle and apply steps, certificates, receipts and challenges are not included.
- **Two measurements, never mixed.**
  - *Finite-trace completion*: replay a fixed trace as fast as possible. This is a completion rate, not sustainable throughput.
  - *Open-loop saturation*: payments arrive on a fixed schedule; latency counts from the scheduled send time. The design (FR6) calls a rate sustainable when correctness holds, p99 is at most 10 ms, the final queue is at most 1% of submitted work and the 95% upper bound of the queue-growth slope is at most zero.
- **Layers.** `individual`, `ordered-batch` and `net-clearing` are *normalized-mechanism* results. `bajillion-partial` is not: the design admits a strategy to that layer only with its receipt, signature and certificate work disabled, and the adapter keeps the operator's countersignature and the validator's signed-close check (`commonware-clearing` offers no switch to disable them). It is a *partial native-guarantee* result: accountability work is included, QMDB, certificates and challenges are not. Its rows are therefore not like for like with the baselines; the difference is the cost of that accountability work, not a ranking.

## Results

### Finite-trace completion

Medians of five repetitions. Source: `report/linux-smoke/finite-summary.csv`.

| Claim | Scenario | Strategy | Completion rate (accepted/s) | Submit p99 (us) | CPU s per 1M accepted | Settlement bytes per accepted | Entry compression | Byte compression |
|---|---|---|---:|---:|---:|---:|---:|---:|
| F-uniform-100k-individual | uniform 100K | individual | 28,623 | 47.7 | 35.7 | 96.0 | 1.00 | 1.00 |
| F-uniform-100k-ordered-batch | uniform 100K | ordered-batch | 28,945 | 47.2 | 35.3 | 96.0 | 1.00 | 1.00 |
| F-uniform-100k-net-clearing | uniform 100K | net-clearing | 29,390 | 46.1 | 34.8 | 36.2 | 0.55 | 2.65 |
| F-uniform-100k-bajillion-partial | uniform 100K | bajillion-partial | 12,658 | 60.9 | 80.9 | 132.3 | 1.00 | 0.73 |
| F-repeated-pairs-100k-individual | repeated pairs 100K | individual | 28,703 | 47.4 | 35.6 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-100k-ordered-batch | repeated pairs 100K | ordered-batch | 29,171 | 46.6 | 35.1 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-100k-net-clearing | repeated pairs 100K | net-clearing | 29,669 | 45.7 | 34.5 | 4.0 | 5.01 | 24.05 |
| F-repeated-pairs-100k-bajillion-partial | repeated pairs 100K | bajillion-partial | 20,608 | 60.0 | 49.6 | 13.8 | 9.97 | 6.95 |
| F-uniform-1m-individual | uniform 1M | individual | 30,020 | 43.2 | 34.1 | 96.0 | 1.00 | 1.00 |
| F-uniform-1m-ordered-batch | uniform 1M | ordered-batch | 30,146 | 43.1 | 33.9 | 96.0 | 1.00 | 1.00 |
| F-uniform-1m-net-clearing | uniform 1M | net-clearing | 29,865 | 44.8 | 34.3 | 36.2 | 0.55 | 2.65 |
| F-repeated-pairs-1m-individual | repeated pairs 1M | individual | 29,899 | 44.5 | 34.4 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-1m-ordered-batch | repeated pairs 1M | ordered-batch | 29,914 | 44.9 | 34.3 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-1m-net-clearing | repeated pairs 1M | net-clearing | 29,986 | 44.4 | 34.3 | 4.0 | 5.03 | 24.12 |

Entry compression is accepted payments divided by settlement entries; byte compression is 96 bytes per accepted payment divided by encoded settlement bytes. The 10K rows and peak RSS are in the full table. Peak RSS is 33 MiB at 10K, 105 MiB at 100K and 228 MiB at 1M for every strategy, because it is sampled for the whole process, which also holds the trace.

![Finite-trace metrics](../report/linux-smoke/figures/finite-metrics.png)

### Open-loop load: no sustainable rate established

Uniform stream, five paired repetitions, confirmed rates at 50%, 70%, 80% and 90% of the screening knee. Source: `report/linux-smoke/saturation-summary.csv`.

**No rate met the design's sustainability rule (FR6), so this report states no sustainable throughput.** Of the 60 confirmed points, 1 passes every FR6 condition. At the highest rate tested, 25,742 payments/s, 0 of 15 runs pass.

| Claim | Strategy | FR6: points passing | FR6: runs passing at 25,742/s | Relaxed queue rule: runs passing at 25,742/s |
|---|---|---:|---:|---:|
| S-individual | individual | 0 of 20 | 0 of 5 | 3 of 5 |
| S-ordered-batch | ordered-batch | 1 of 20 | 0 of 5 | 4 of 5 |
| S-net-clearing | net-clearing | 0 of 20 | 0 of 5 | 3 of 5 |

- The failing condition is the queue slope. At 25,742/s the median slope is about zero and the median 95% upper bound is +0.05 payments/s: the queues look flat, but an interval around a flat line has an upper bound above zero, so the strict rule fails.
- The harness also records a relaxed rule (upper bound within 0.1% of the offered rate). Under it 10 of 15 runs at 25,742/s pass; the other 5 exceed the 10 ms p99 limit. The relaxed rule is a deviation from the design and does not establish a sustainable rate.
- What the data does show: at 86% of the finite-trace rate the three strategies behave alike, and none is separable from the others.

![Throughput-latency frontier](../report/linux-smoke/figures/saturation-frontier.png)

`bajillion-partial` was not run under open-loop load.

## Findings

1. **In memory, batching and netting do not raise throughput.** The three baseline strategies complete at 28,600 to 30,150 accepted payments/s, and under open-loop load none is separable from the others. No sustainable rate is claimed (see above). Verifying one ed25519 signature per payment sets the service time, and settlement is a negligible share of it.
2. **Netting only shrinks settlement data when accounts repeat.** Net clearing needs 4.0 bytes per payment on repeated pairs (24 times smaller than the raw payments) but 36.2 bytes on uniform, where it writes more entries than there were payments (entry compression 0.55).
3. **Bajillion's close (partial native-guarantee, not like for like) scales with active payers, not payments.** On repeated pairs the close is 13.8 bytes per payment and has 10 times fewer entries than payments. On uniform, where almost every payment in a close comes from a different payer, the close is larger than the raw payments (132.3 bytes) because each payer's row carries a signature. This depends on the close size: a later sweep (`results/linux-smoke/m3-close-*`, see `docs/class-report.md`) gives 49.8 bytes at 100,000 payments per close on uniform and 0.14 on repeated pairs.
4. **Bajillion's accountability costs CPU on this workload.** `bajillion-partial` uses 49.6 CPU seconds per million payments on repeated pairs and 80.9 on uniform, against about 35 for the baselines. The operator verifies and countersigns every state, and the validator re-checks one payer signature per row. This is a lower bound on a full validator, because the database steps are excluded.
5. **Near saturation, p99 is dominated by host stalls on this VM.** Confirmed points at 90 to 100% of the knee passed 11 of 45 at random (`results/linux-smoke/m1b-near-knee`). No rate in either run meets FR6.

## Published evidence for related systems

None of these numbers were measured in this project, and none are comparable with the tables above: hardware, stage measured and guarantees all differ. Sources are listed in `docs/research/architecture-primer.md`.

| System | Published number | Source | Hardware | Stage measured | Guarantee envelope |
|---|---|---|---|---|---|
| Commonware Bajillion | Operator prepare 1.15 ms to 1.60 s; validator durable vote 14.0 ms to 6.14 s; dealing 103 KB to 103 MB, for 1K to 1M active payers | "Keep the Change" blog; harness in unmerged PR #4664 | AWS c8a.4xlarge, 16 vCPU, 1M accounts | One settlement close, per stage. No acknowledgement throughput | Validator certificate (f+1), durable QMDB state, operator cannot steal, receipts allow challenges |
| Commonware Bajillion (this project, Stage 00) | 118 of 118 current-crate tests pass in 3:18 | `docs/stage-00-evidence.md` | Linux cloud agent | Correctness only | Full crate, test scale |
| Circle Gateway Nanopayments | Act "within hundreds of milliseconds"; liquidity "under 500 milliseconds"; "thousands" of authorizations per batch | Circle blog posts | Not stated | Hosted verification latency; no throughput | Circle's service and TEE plus an on-chain verifier; no public challenge protocol |
| TigerBeetle | "A single core can easily scale to 1mil TPS" | Architecture document | Not stated | Design claim, not a benchmark | Replicated, crash- and storage-fault-tolerant ledger under one operator; every transfer stored |

Circle Gateway was never load-tested.

## Limitations

- **Hardware.** Everything measured here ran on a shared Linux VM. The VM's CPUs and disk are shared with other tenants, which shows up as occasional stalls in the saturation runs.
- **No native-guarantee timing.** `Checked::settle` and `Proposal::apply` need Commonware's QMDB stores and runtime, and the published crate ships no benchmark. The legacy harness hard-codes 16 workers, above this project's 4-worker cap. `bajillion-partial` must not be read as Bajillion's performance.
- **Adapter simplifications.** Simulated senders are given the reference decisions to build valid requests (before timing); the adapter checks the Bajillion state signature, not the trace signature; it builds the payment matrix twice per close.
- **One worker, in memory.** No durable storage, so batching's main real-world saving (fewer flushes) is not exercised. No concurrency.
- **Saturation.** No sustainable rate was established: 1 of 60 confirmed points meets FR6 (2 of 60 meet its queue-slope condition alone). Uniform arrivals only; a failing screening point is retried once. A rule that a flat queue can pass (for example a longer final window or an equivalence test) would need a design change, which was not made.
- **Layer mismatch.** `bajillion-partial` keeps its signature work, so its CPU, rate and byte comparisons with the baselines are across layers.
- **Five repetitions** per point; the design targets ten for final paired comparisons.

## Reproducing on the M4

Optional. Keep M4 results in `results/m4`, separate from the VM's.

```sh
cargo build --release
./target/release/finite bench/m1-1m.toml results/m4/m1-1m
./target/release/finite bench/m3-bajillion.toml results/m4/m3-bajillion
./target/release/saturation bench/m1b-saturation.toml results/m4/m1b-saturation
python3 scripts/build_report.py results/m4 report/m4
```

Each run stays far below the 12 GiB memory limit (peak 0.23 GiB on Linux) and writes no temporary data beyond its result files.

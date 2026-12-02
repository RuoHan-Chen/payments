# Stage 00 Evidence: Commonware Feasibility and Related Systems

Run on 2026-11-28 on a Linux cloud agent. Every result in this document is smoke, correctness, or feasibility evidence. None of it is a headline performance measurement. Small raw artifacts are in `docs/evidence/stage-00/`.

## Pins

| Item | Value |
|---|---|
| Upstream | <https://github.com/commonwarexyz/monorepo> |
| Current commit | `40723078231ef912d06e98f88583467d8a845585` (workspace version `2026.11.0`) |
| Crate | `commonware-clearing` v2026.11.0, ALPHA, `rust-version = 1.95.0` |
| Legacy harness | closed PR #4664, fetched from `refs/pull/4664/head`, commit `dd6d60cb44fb3dc05cee1efa06d957ce30df1340` |
| Toolchain used | `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1`, Python 3.10.12 |
| Host | Linux 6.8.0 x86_64, 8 cores, 31 GiB RAM, no swap |
| Feature flags | none (the crate's only feature is `arbitrary`, which no test requires) |

## 1. Current crate smoke run: PASS

```sh
git clone https://github.com/commonwarexyz/monorepo && cd monorepo
git checkout 40723078231ef912d06e98f88583467d8a845585
/usr/bin/time -v cargo test -p commonware-clearing --locked -j 4
```

| Target | Passed | Failed | Ignored | Time |
|---|---:|---:|---:|---:|
| Library unit tests | 56 | 0 | 0 | 0.45 s |
| `tests/bajillion` end-to-end tests | 61 | 0 | 0 | 120.13 s |
| Doc-tests | 1 | 0 | 0 | 0.00 s |

- Exit status 0.
- Wall time 3:18, including the cold debug build.
- Peak RSS 957,796 KiB; scratch data about 2.1 GiB; no swap.
- Deviation: the first attempt failed before compiling because a sparse checkout left out `actor/Cargo.toml`. The test command needs a full workspace checkout.

## 2. Legacy PR #4664 harness: BLOCKED by the safety budget (no execution mode ran)

Plan-only invocation (exit 0, 0.04 s); its output is in `docs/evidence/stage-00/legacy-plan.json`:

```sh
python3 clearing/src/bajillion/benches/publication.py plan \
  --workers 4 --runtime-workers 2 --rss-gib 12 --accounts 1 \
  --profile 4,4,1,1 --activity-case 0,0 --payout-case 0,0 \
  --ack-case 1,1,1,1,0,0 --min-free-gib 20 \
  --storage-directory <tmp>/legacy-storage --target-directory <tmp>/legacy-target \
  --output <evidence>/legacy-plan
```

- `--workers` reaches only the `durable_ack` binary (`publication.py:1071-1078`; `examples/terminal/src/chain/da/benches.rs:89-91,534`).
- Every clearing-bench selector builds its fixtures through `fixtures::strategy()`, which creates a Rayon pool with `WORKERS: usize = 16` (`clearing/src/bajillion/benches/fixtures.rs:36,55`). The constant is also used in `validate_close.rs`, `receive_apply.rs`, `seal.rs` and `native_transition.rs`.
- Each execution mode reaches that pool:

  | Mode | First step that uses the 16-worker pool |
  |---|---|
  | `checks` | `sizes` (`publication.py:1267-1269`) |
  | `timings` | `native-activity-proof-samples` (`publication.py:1281-1286`) |
  | `scaling` | `native-activity-sizes` (`publication.py:1247-1250`), right after a compliant ACK step |
  | `all` | `sizes`, through the `checks` path |

- **Recorded safety deviation (unexecuted):** the legacy harness requires 16 worker threads, which exceeds the project's four-worker cap. None of `checks`, `timings`, `scaling`, `all`, or the direct `cargo bench` path was run. Running it would need either an approved exception or a local patch that makes `WORKERS` configurable. A patched run would no longer be the published harness, so its results would need their own label.
- The harness was never merged, and its API predates the current crate. No result from it may be described as a benchmark of the current crate.

## 3. Related-system evidence

| System | Fast path | Settlement artifact | Trust and safety | Published metrics | Missing metrics |
|---|---|---|---|---|---|
| Commonware Bajillion | Operator verifies the payer's signed cumulative state, admits it, and countersigns it as a binding receipt | Validator-certified close: about 101 B commitment plus certificate and a 192 B descriptor; one row per active account | f+1 validator certificate; the operator cannot steal; receipts enable debit-mismatch, entry-mismatch and acknowledgement-fork challenges of 1.1 KB or less | Blog, on c8a.4xlarge with 1M accounts: operator prepare 1.15 ms to 1.60 s and validator durable vote 14.0 ms to 6.14 s, for 1K to 1M active payers | Sustained acknowledgement TPS, p99 acknowledgement under load, any number for the current crate |
| Circle Gateway Nanopayments | Hosted verification of an EIP-3009 authorization plus an immediate off-chain balance deduction | TEE-signed batch transaction that applies net balance changes for thousands of authorizations | Only user-signed authorizations can move funds; correctness depends on Circle's service, the TEE, and the on-chain verifier; no public challenge protocol | "Hundreds of milliseconds" to act; unified liquidity in under 500 ms; "thousands" per batch | Reproducible TPS, p99 under load, batch interval, batch gas |
| TigerBeetle | Client batches are committed through VSR consensus across 6 replicas | Every transfer, about 8K per prepare; fsync and replication are amortized; checkpoint every 1,024 prepares | Strongly consistent, crash- and storage-fault-tolerant ledger under a single operator; no receipt or challenge model | Architecture claim that one core can reach 1M TPS; open `tb-perf` harness | Published reproducible results on comparable hardware and workloads |

A longer primer, a pros/cons comparison, and a Base throughput analysis are in `docs/research/architecture-primer.md`.

## 4. Adapter decision: GO for a partial adapter; QMDB stays native

Read from source at `40723078`:

| API | Storage | Controlled layer? |
|---|---|---|
| `Request::verify`, `Verified::admit`, `Receipt::issue` (`payment.rs`) | none, synchronous | yes: operator acknowledgement path |
| `Close::assemble` (`close.rs`) | none, synchronous | yes: operator close |
| `Close::check` (`validator.rs:362`) | none, synchronous | yes: validator check |
| `Checked::settle` (`validator.rs:488`) | stages batches on QMDB `Balances` and `Payouts` handles, async runtime `Context` | no: native track |
| `Checked::apply` (`validator.rs:590`) | commits QMDB batches | no: native track |

Correction to the preliminary finding: `Checked::settle` is **not** store-free. Only the steps up to `Close::check` can share the controlled interface.

- Strategy 4, the partial Bajillion adapter, covers acknowledgement, assembly and check.
- Settlement and QMDB application are reported only as native-guarantee evidence.
- The adapter is still gated by the design's Day 2 integration check (Stage 05). If it can't be integrated without distorting the semantics, Bajillion stays evidence-only.

# Measured Protocol Comparison: Bajillion, a Circle-style Model and TigerBeetle

Everything here was measured on one shared Linux VM (Intel Xeon, 8 logical CPUs, 31 GiB RAM, Ubuntu 22.04). By the owner's decision these are the study's results; no Apple M4 rerun is required. Raw data: `results/linux-smoke/m5-protocols` and `results/linux-smoke/external`. Summary table and figures: `report/linux-smoke/protocols`.

The numbers below are **not one ranking**. Each system does different work per operation, is timed over a different boundary and guarantees different things. Read every number with its unit and its row in the guarantee table.

## What was run

| System | What ran | What it is not |
|---|---|---|
| Commonware Bajillion, native | Commonware's own benchmark from monorepo PR #4664 at `dd6d60c`, with its fixed 16-worker pool, 100 validators and Commonware's database (QMDB) in memory | Not the published `commonware-clearing` 2026.11.0 crate (older API). 16 workers on 8 CPUs is oversubscribed, so it is not comparable with Commonware's published 16-core results. Never run this path on the M4 (4-worker cap). |
| Bajillion, partial adapter | `bajillion-partial` from Stage 05: the published crate's operator verify, admit and countersign steps, close assembly and the validator's check, on our traces | Not full Bajillion: no QMDB, certificates, receipts or challenges |
| Circle-style model | `gateway-model`: a local model of the mechanism Circle publishes for Gateway Nanopayments | **Not Circle Gateway.** No Circle code or service was run or contacted. It says nothing about Circle's real performance. |
| TigerBeetle | TigerBeetle 0.17.9's built-in `benchmark` command: one replica, a local data file, 10,000 accounts | Not a six-replica cluster, and not our payment trace. Transfers carry no signatures. |
| Baselines | `individual`, `ordered-batch`, `net-clearing` on the same traces | In-memory strategies with no persistence |

### The Circle-style model

Circle Gateway is a hosted service. It cannot be run locally, and the project rules forbid load-testing it. `gateway-model` implements the published mechanism instead:

1. Each payment carries an EIP-3009 `TransferWithAuthorization`, signed as EIP-712 typed data (secp256k1 ECDSA over keccak256).
2. On submit, the model recovers the signer with libsecp256k1, checks the off-chain balance and deducts it at once.
3. At settlement, every authorization in the batch is checked again (the enclave step), the batch is signed once, and the verifier checks that one signature and updates balances.

Assumptions, because Circle does not publish them: the settlement payload is one balance change per touched account plus a 65-byte attestation; the enclave is an ordinary in-process key; there is no chain, network, persistence or cross-chain liquidity.

## Results on the shared traces

Layers: the three baselines are normalized-mechanism results. `gateway-model` and `bajillion-partial` keep their own signature and re-check work, so they are native-guarantee results (a local model, and a partial adapter). The rows are on the same traces but are not like for like.

100,000 payments, 10,000 accounts, 1,000 accepted payments per settlement, one worker, in memory. Medians of 5 runs; all 50 runs match the reference ledger. Rates are finite-trace completion rates, not sustainable throughput.

| Strategy | Workload | Payments/s | CPU s per million | Submit p99 | Settlement bytes per payment |
|---|---|---:|---:|---:|---:|
| individual | uniform | 29,682 | 34.5 | 46 us | 96.0 |
| ordered-batch | uniform | 29,789 | 34.4 | 45 us | 96.0 |
| net-clearing | uniform | 29,599 | 34.6 | 46 us | 36.2 |
| gateway-model (Circle-style) | uniform | 15,724 | 65.1 | 40 us | 36.3 |
| bajillion-partial | uniform | 12,567 | 81.5 | 62 us | 132.3 |
| individual | repeated pairs | 30,273 | 33.8 | 43 us | 96.0 |
| ordered-batch | repeated pairs | 29,760 | 34.4 | 43 us | 96.0 |
| net-clearing | repeated pairs | 29,738 | 34.5 | 45 us | 4.0 |
| gateway-model (Circle-style) | repeated pairs | 15,743 | 65.3 | 40 us | 4.1 |
| bajillion-partial | repeated pairs | 20,507 | 49.9 | 61 us | 13.8 |

![CPU and settlement bytes](../report/linux-smoke/protocols/7-protocol-cost.png)

What this shows:

- **The Circle-style model checks every signature twice** (once to accept, once in the enclave), so it costs about 65 CPU seconds per million payments whatever the workload. Its submit step is about as fast as the baselines'; the second check lands in settlement.
- **Bajillion's cost follows active payers, not payments.** The operator checks each payment once; the validator re-checks one signature per payer per close. On repeated pairs that is 50 CPU seconds per million, below the model; on uniform, where almost every payment in a close has its own payer, it is 82, above it.
- **Settlement data:** the model's assumed payload equals plain netting plus 65 bytes per batch. Bajillion's rows also carry the payer's signature, so they are about 3.4 times larger on repeated pairs. That signature is what lets anyone re-check the close without trusting an enclave.

## Results from each system's own benchmark

![Rates, each with its own unit](../report/linux-smoke/protocols/6-protocol-rates.png)

### Commonware Bajillion, native (16 workers on 8 CPUs)

One settlement period ("epoch") in which every account sends to one recipient. Criterion medians.

| Phase | What it covers | 1,024 payers | 100,000 payers |
|---|---|---:|---:|
| `prepare` | Operator assembles and signs the close | 1.95 ms | 214 ms |
| `validate-close` | Validator: balance reads, signature checks, root preparation | 15.5 ms | 725 ms |
| `seal` | Decode, validate and vote | 22.8 ms | 1.43 s |
| `receive-apply` | Full validator path including applying to QMDB | 25.6 ms | 1.49 s |
| `verify-certificate` | Check a 34-of-100 certificate | 0.75 ms | 0.74 ms |
| `verify-ack` (authorization) | Check one payer authorization | 0.115 ms | 0.117 ms |

- The phases overlap and must not be added or subtracted (Commonware's README).
- `receive-apply` at 100,000 payers is 1.49 s, or about 67,000 payer rows per second for one validator. A row is one payer's signed running total for the epoch, so it covers however many payments that payer made.
- Sizes at 100,000 payers: the close sent to each validator is 10.3 MB (about 103 bytes per payer); the settlement descriptor is 192 bytes and the certificate 69 bytes, whatever the number of payers.
- Peak memory 1.1 GiB. The timers exclude network, journal sync and transaction framing.

### TigerBeetle 0.17.9

| Transfers | Transfers/s, median (min to max) of 3 | Batch p99 | Memory | Data file |
|---:|---:|---:|---:|---:|
| 100,000 | 788,845 (784,927 to 814,677) | 10 ms | 3.0 GiB | 1.1 GB |
| 1,000,000 | 423,015 (184,105 to 505,657) | 98 ms | 3.0 GiB | 1.8 GB |

- Batches of 8,189 transfers between 10,000 accounts, written to a local data file by one replica.
- The 1,000,000-transfer runs vary by a factor of 2.7 on this VM's shared disk.
- TigerBeetle checks no signatures: it trusts its clients. Signature checking is about 33 of 35 microseconds per payment in our strategies, so most of the gap to the other rows is work TigerBeetle does not do.

## Hot-recipient workload and saturation (added later)

Hot recipient (10 payees receive 80% of 100K payments), finite-trace completion rates, medians of 5:

| Strategy | Payments/s | CPU s per 1M | Settlement bytes per payment |
|---|---:|---:|---:|
| individual | 29,431 | 34.8 | 96.0 |
| ordered-batch | 28,528 | 35.9 | 96.0 |
| net-clearing | 29,327 | 34.9 | 22.8 |
| Circle-style model | 15,721 | 65.2 | 22.9 |
| bajillion-partial | 12,804 | 80.0 | 132.3 |

Popular payees shrink a net settlement but not the Bajillion close, whose rows follow payers.

Open-loop saturation of the Circle-style model and `bajillion-partial`: no sustainable rate was established. With 1,000 payments per close, p99 exceeded the 10 ms limit at every rate tried. With 100 per close, median p99 was 2.7 to 3.7 ms up to 10,765 payments/s, but 0 of 40 confirmed runs pass the design's FR6 queue rule. Details: `report/linux-smoke/saturation-protocols-summary.md` and `PROGRESS.md`.

## What each system guarantees

| | Baselines | Circle-style model / Circle Gateway | Bajillion | TigerBeetle |
|---|---|---|---|---|
| Who authorizes a payment | Payer signature | Payer signature (EIP-3009) | Payer signature over a running total, countersigned by the operator | The client application; no signatures |
| Who you trust for correct settlement | The single process | Circle's service and its enclave (published design); in the model, one process | At least one honest validator in f+1; the operator cannot steal | The cluster operator |
| Can a third party re-check a settlement | No | Not described publicly | Yes: signed rows, certificates, receipts and challenges | No (operator-run database) |
| Durability | None (memory) | Chain settlement (published); none in the model | QMDB plus chain settlement by design; memory in this benchmark | Replicated log on disk; one replica here |
| Netting | Only `net-clearing` | Assumed in the model; not described by Circle | Yes, per payer and pair per epoch | No, every transfer is kept |
| Evidence in this study | Measured | Model measured; Circle's own numbers are published claims only | Measured (Commonware harness and partial adapter) | Measured |

Published claims not reproduced here: Circle states "hundreds of milliseconds" to authorize and "thousands" of authorizations per batch; TigerBeetle states a design target of 1M transfers/s; Commonware's blog reports 6.14 s per settlement for 1M active payers on 16 cores. See `docs/research/architecture-primer.md`.

## How to read the comparison

1. **Checking signatures sets the per-payment cost** for every system that checks them: about 34 us for one ed25519 check, about 65 us for the model's two secp256k1 recoveries. TigerBeetle is 15 to 25 times faster per operation mainly because it checks none.
2. **Bajillion moves work from per payment to per payer per epoch.** Its validators never see individual payments. The more payments each payer makes per epoch, the cheaper each payment gets for validators; the operator still checks every payment.
3. **A Circle-style design pays twice per payment** (accept, then enclave) and asks you to trust the enclave. Bajillion pays extra bytes and validator work so that nobody has to be trusted alone.
4. **TigerBeetle solves a different problem:** a fast, durable ledger for one trusted operator. It is the upper bound for "no cryptography per payment".

## Limits

- Linux VM, shared disk and CPUs. Nothing here is an M4 number.
- Three timer boundaries: our finite traces (submit, close, apply), Criterion phase medians, and TigerBeetle's client-side load. They are not interchangeable.
- The Circle-style model's settlement payload and enclave step are assumptions. The first build used the pure-Rust `k256` library and completed about 3,400 payments/s; with libsecp256k1 it completes about 15,700. The model's rate is a property of the library as much as of the mechanism.
- No network, no chain and no consensus rounds are included for any system. Nothing here supports a claim about Base or about millions of TPS.
- `gateway-model` and `bajillion-partial` were run with finite traces only, not under the open-loop saturation harness.

## Reproduce

```sh
cargo build --release
./target/release/finite bench/m5-protocols.toml results/linux-smoke/m5-protocols
scripts/run_tigerbeetle.sh /path/to/tigerbeetle results/linux-smoke/external/tigerbeetle
# Linux only; refuses to run on macOS because the harness uses 16 workers:
scripts/run_commonware_legacy.sh /path/to/monorepo-at-dd6d60c results/linux-smoke/external/commonware-legacy
python3 scripts/plot_protocols.py results/linux-smoke report/linux-smoke/protocols
```

An M4 rerun is optional. On the M4, run the first two commands with `results/m4` in place of `results/linux-smoke`, so M4 records never mix with the Linux VM's. Do not run the Commonware script there. `plot_protocols.py` labels its charts as one Linux VM and reads the Commonware logs from the same root, so use it for the Linux results only and report M4 numbers in a separate table.

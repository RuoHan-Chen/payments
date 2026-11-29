# Nanopayment Architectures: Primer and Comparison

Status: Stage 00 research note. All facts are taken from the primary sources listed at the end and were fetched on 2026-11-28. Estimates are labeled **estimate**. Nothing here is a measurement from this project.

Gap-fill pass, 2026-11-28: re-read every source and added Circle's developer docs, TigerBeetle's performance page and Jepsen analysis, and Base's Isthmus notes. It corrects the Circle netting claim, confirms EIP-2537 on Base, and adds settlement lifecycle, exit, fee and spendability detail, more comparison rows, a mapping to this project's strategies, and a list of what is still unknown.

## The shared problem

A $0.000001 payment is worth less than the cost of replicating it, settling it on-chain, and indexing it. All three systems below speed up the acknowledgement and make settlement cheaper per payment. They do it in three ways:

1. **Batching:** keep every payment, but amortize the fixed cost (fsync, replication, one on-chain transaction) across many of them.
2. **Netting:** collapse many payments into fewer balance changes before settlement.
3. **Trust model:** decide who may lie, and how they get caught.

## 1. Commonware Bajillion (`commonware-clearing`)

### How it works

- **Roles:** senders, receivers, an operator the sender chooses, a committee of validators, and a settlement ledger (the chain) that holds deposits.
- **Payment = state update, not a transfer:**
  - In each epoch, a payer keeps a vector with one entry per recipient. Each entry holds the cumulative amount and a payment count.
  - To pay, the payer increments one entry, then signs its sequence number, cumulative debit, vector Merkle root and previous-epoch root.
  - The operator verifies the request and countersigns it. That countersignature is a **binding receipt**, and it reaches the payer in one round trip.
  - The recipient can serve the request as soon as it holds the receipt.
- **Repeated payments are free to settle:** repeated payments from `a` to `b` in an epoch collapse into one `(amount, count)` entry. Payers update only their own vectors, so payments to a hot recipient from many payers can be accepted in parallel.
- **Close (netting):**
  - At the end of an epoch the operator publishes a *dealing*: the active accounts, each sender's final signed state, and the cumulative entries.
  - Each validator re-derives every account's new balance and checks that total debits equal total credits.
  - It then updates three authenticated QMDB stores (balances, an activity log, a payout log) and signs a 32-byte close commitment.
- **Certificate:**
  - At least `f+1` validator signatures, aggregated as BLS12-381 multisignatures. That guarantees at least one honest validator checked and retained the whole close.
  - The commitment plus a 100-validator certificate is about 101 bytes; the close descriptor is 192 bytes.
  - The chain stores only commitments, counts, deadlines and claimed payout ranges.
- **Accountability:**
  - The operator cannot steal; it can only omit or contradict.
  - Anyone holding a receipt can prove a debit mismatch, an entry mismatch or an acknowledgement fork in one on-chain call. Complete challenges are 1.1 KB or less.
  - Users can force recovery through the chain if the operator disappears or censors them.
- **Settlement lifecycle (three distinct moments):**
  1. *Receipt:* one round trip; the recipient may serve.
  2. *Admission:* the chain selects one certified close per epoch and queues it. From here the recipient can spend the credit.
  3. *Finalization:* only after the challenge deadline passes and every earlier close has finalized. Withdrawal outputs become claimable only now. A successful challenge invalidates that close and every later pending close that depends on it.
- **What a certificate cannot prove:** validators, a TEE or a proof can only check the published close. None can rule out a receipt the operator signed and then left out. So every receipt someone relies on needs an honest holder who keeps it, fetches the public openings from a validator or proof server, and gets a challenge included before the deadline. The blog notes this limit is shared by rollups, channels and any system with binding preconfirmations.
- **What a challenge wins:** it proves operator fault and blocks the close. Compensation is left to the deployment (the blog suggests an insurance fund, excluding the operator, or off-chain resolution).
- **Exit and hard fault:**
  - A censored user can queue a signed withdrawal or account close directly on-chain; the operator must include it.
  - If the operator misses an admission, deposit or withdrawal deadline, or a fault is proven, the deployment permanently stops new work. Recovery freezes the last finalized state root; each account claims its balance once with a QMDB proof, finalized payouts stay claimable without expiry, and deposits whose closes never finalized are refunded.
  - Recovery still needs a live settlement chain and independently available balance and payout openings.
- **No pause at epoch boundaries:** the operator registers the next epoch's anchor while still accepting payments, so payments continue while the previous close is built, certified and admitted. Each signature binds the payer's final vector root from the previous epoch, so a retry after a lost acknowledgement cannot settle twice.
- **Onboarding and fees:**
  - A recipient needs no on-chain registration; a payment to a new public key creates its balance.
  - A payer can sign an atomic batch of payments with one signature. An operator can require a fee payment inside the batch and price it however it likes; the fee is netted like any other payment, with no protocol change.

### What the current crate gives you

v2026.11.0 is marked ALPHA and needs Rust 1.95 or newer.

- Pure protocol helpers:
  - payer state and signing;
  - operator-side `Request::verify`, `Verified::admit` and `Receipt::issue`;
  - `Close::assemble`;
  - validator-side `Close::check`.
- QMDB-backed validator steps: `Checked::settle` and `Checked::apply`.
- No network layer, no deployed settlement contract, and no benchmark target.

### Published evidence

Blog post "Keep the Change", AWS c8a.4xlarge (16 vCPU), 1M live accounts, 512-recipient pool:

| Active payers | Dealing | Operator prepare | Validator durable vote |
|---|---|---|---|
| 1,000 | 103 KB | 1.15 ms | 14.0 ms |
| 10,000 | 1.03 MB | 12.1 ms | 70.7 ms |
| 100,000 | 10.3 MB | 140 ms | 581 ms |
| 1,000,000 | 103 MB | 1.60 s | 6.14 s |

Conditions that qualify the table:

- One recipient per payer; means of three runs with no warmup; fixtures fit in RAM.
- The validator timer covers validation, sealing, signing and durable writes. It starts with the encoded dealing in hand and the previous databases open, so network transfer of the dealing, setup and reopen checks are excluded.
- 16 workers plus two I/O workers on network-attached gp3 EBS.
- One million accounts exceeds the account limit set at deployment, so the fixtures use benchmark limits.

Other published sizes:

| Item | Size |
|---|---|
| Commitment plus 100-validator certificate | 101 B |
| Close descriptor | 192 B |
| Both together, before transaction framing | 293 B |
| Debit-mismatch challenge, 1K to 1M active payers | 654 B to 1,010 B |
| Entry-mismatch challenge, 1K to 1M active payers | 705 B to 1,026 B |
| Acknowledgement-fork challenge | 481 B |
| Payout claim proof, 1 to 1M payouts | 105 B to 683 B (verified in 0.4 to 2.15 µs) |
| Balance or recovery proof, 1M accounts | 853 B to 886 B |

The dealing is about 103 B per active payer in this fixture. Because it holds one entry per (payer, recipient) pair, it grows with distinct pairs, not payments; the blog's per-payment byte chart falls as the same pairs repeat.

**Not published:** the operator's sustained acknowledgement throughput, p99 acknowledgement latency under load, end-to-end payments per second, on-chain gas for a close or a challenge, and a recommended epoch length or challenge window.

## 2. Circle Gateway Nanopayments

### How it works

- **Deposit:**
  - The agent deposits USDC once into the Gateway smart contract, which gives it a unified balance across supported chains.
  - The service is live on 11 EVM chains, including Base.
- **Pay:**
  1. The merchant answers with HTTP 402.
  2. The agent signs an **EIP-3009** authorization for the exact amount, down to $0.000001.
  3. The merchant, or a facilitator, submits the authorization to Nanopayments.
  4. Circle verifies the signature, checks the balance, locks the buyer's funds off-chain immediately, credits the seller's *pending* balance, and returns success.
  5. The merchant treats the payment as final and serves the resource.
- **Settle (batching and netting):**
  - Gateway periodically collects pending authorizations, **computes net balance changes across all participants**, and submits one on-chain transaction that applies them. The developer docs say it settles "net positions rather than individual transfers".
  - This happens inside a **trusted execution environment (TEE)**, an AWS Nitro Enclave. The enclave verifies every EIP-3009 signature, computes the net changes, and signs the result with a key held in AWS KMS under attestation-based policies.
  - The Gateway Wallet contract checks the enclave signature and reverts if it is invalid or from an unauthorized signer.
- **Balance states:** the buyer's `available` balance drops when the authorization is submitted. The seller's `available` balance rises only after the batch confirms on-chain, so a seller cannot respend or withdraw income until then.
- **Withdrawal and exit:**
  - Normal withdrawals go through Circle's API: instant on the same chain, near-instant cross-chain.
  - If Circle's API is unavailable, a depositor can use a trustless on-chain withdrawal (`initiateWithdrawal`, then `withdraw` after `withdrawalDelay` blocks). Circle describes this as a 7-day option.
- **Limits and fees:**
  - Signatures must come from EOAs; ERC-1271 smart-contract wallets are not supported for nanopayments.
  - The SDK sets the authorization validity to 604,900 s (7 days plus a buffer) for batched settlement.
  - The docs state that neither buyer nor seller pays a per-payment fee or gas. The buyer pays gas once for the deposit. Cross-chain withdrawals carry Gateway's percentage transfer fee plus a per-chain gas fee; same-chain withdrawals carry no transfer fee.
  - Mainnet chains: Arbitrum, Avalanche, Base, Ethereum, HyperEVM, Optimism, Polygon PoS, Sei, Sonic, Unichain and World Chain.
- **Trust model:**
  - It is non-custodial in the sense that only the user's key can authorize a payment, so Circle cannot forge one.
  - Correctness and liveness depend on Circle's hosted service, the enclave's integrity (and so AWS Nitro and KMS), and the on-chain verifier. Nitro attestation documents let third parties check which enclave image is running.
  - No public receipt or challenge protocol is described. A seller whose accepted payment never reaches a batch has Circle's API response, not an on-chain remedy.

### Published evidence

- "Instant verification": merchants can act "within hundreds of milliseconds".
- Unified liquidity moves across chains in "under 500 milliseconds".
- Batches cover "thousands of transactions".
- Batched settlement makes $0.000001 viable; individual settlement is put at roughly $0.01 or more per payment.
- Circle's own table puts the 2025 average base fee for one transfer at about $0.0045 on Base, which is 450,000% of a $0.000001 payment.
- No reproducible sustained-TPS or p99-under-load result has been published.
- **Not published:** the batch interval, batch size limits, gas per batch, and the on-chain batch format (per-account deltas or something else), so settlement bytes per payment cannot be computed from public sources.

## 3. TigerBeetle

### How it works

- **What it is:** a replicated, strongly consistent double-entry ledger. A cluster has six replicas, uses Viewstamped Replication consensus, and keeps a hash-chained append-only log of *prepares*.
- **Batching:**
  - Each prepare is a batch of about 8 thousand transfers. Replication and I/O prefetch are amortized per prepare.
  - Changes from 32 prepares are written to disk together. The checkpoint advances every 1,024 prepares.
- **Execution:**
  - The hot path is a single thread, with static allocation and io_uring.
  - Deterministic execution makes replicas converge. Storage faults are repaired from other replicas.
- **No netting:** every transfer stays individually represented and queryable. TigerBeetle gets its speed from amortization, not compression.
- **Interface details that matter for a comparison:**
  - A client request carries up to 8,190 transfers; a transfer record is 128 bytes, cache-line aligned. Under light load batches shrink automatically, trading throughput for latency.
  - One core on one leader processes events. Adding replicas raises reliability, not throughput.
  - Every transfer carries a client-generated 128-bit ID, so retries are processed at most once.
  - Two-phase transfers (pending, then post or void) reserve funds first, which is the closest built-in analogue to "acknowledge now, settle later".
  - The intended deployment puts stateless gateways in front that aggregate individual payments into batches.
- **Trust model:** a crash- and storage-fault-tolerant replicated database run by one organization. It is not a protocol for parties who don't trust each other: there are no receipts, challenges or on-chain settlement.

### Published evidence

- The architecture document claims "a single core can easily scale to 1mil TPS" with careful engineering. This is a design claim, not a reproducible benchmark.
- Jepsen tested 0.16.11 through 0.16.30. It reports seven client and server crashes and elevated latency during single-node faults; the architecture document cites the same report for durability under disk faults. It is a safety analysis, not a throughput result.
- `softwaremill/tb-perf` is an open TigerBeetle-vs-PostgreSQL harness with closed-loop and open-loop modes and p50–p99.9 latency output. Its README publishes no headline numbers, and its multi-node cloud mode is unfinished.

## Comparison

| | Commonware Bajillion | Circle Nanopayments | TigerBeetle |
|---|---|---|---|
| Fast path | Operator countersigns the payer's signed cumulative state (one round trip) | Hosted verification of an EIP-3009 authorization against an off-chain balance | Client batch committed through replicated consensus |
| Reduction technique | **Netting**: one row per active account, one entry per (payer, recipient) pair per epoch | **Batching plus netting**: thousands of authorizations per on-chain transaction, applied as net balance changes | **Batching**: about 8K transfers per prepare; nothing is netted |
| What reaches the chain or durable store | About 101 B commitment plus certificate per close; full data held by validators off-chain | One TEE-signed batch transaction of net balance changes; format and size unpublished | Every transfer, durably replicated |
| Settlement cost grows with | On-chain: closes. Validators: active accounts and distinct (payer, recipient) pairs | Not published. Net changes suggest accounts touched per batch (**inference**); every signature is still verified in the enclave | Payments |
| Who verifies each payment signature | Operator, then every signing validator | Circle's enclave only | Nobody; the application authenticates clients |
| When the recipient can respend | After the close is admitted | After the batch confirms on-chain | At commit |
| What the recipient holds | Operator-countersigned receipt usable in an on-chain challenge | Circle's API success response | The committed transfer |
| What the recipient must do to stay safe | Keep the receipt and have someone watch through the challenge window | Nothing; no remedy is defined either | Nothing |
| Exit if the operator fails | Forced on-chain withdrawal; hard-fault recovery from the last finalized root | 7-day trustless withdrawal from the Gateway Wallet contract | None; the operator owns the ledger |
| Retry and duplicate protection | Sequence number plus predecessor root bound into each signature | EIP-3009 nonce | Client-generated 128-bit transfer ID |
| Per-payment fee | Set by the operator, paid inside the signed batch | None stated; gas-free for buyer and seller | Not applicable |
| Recipient onboarding | None; a payment creates the account | Seller integrates Gateway (middleware or facilitator); EOA signatures only | Account created by the operator |
| Who you trust | f+1 validators include at least one honest checker. The operator can't steal, and misbehavior is provable with a receipt | Circle's service and TEE, plus the on-chain verifier | The cluster operator; tolerates crash and storage faults, not malicious participants |
| Finality | Receipt immediately; settlement final when admitted on-chain; challenge window afterwards | "Final" to the merchant at verification; on-chain after the batch lands | Final at commit |
| Maturity | ALPHA library, no deployed product | Live on mainnet, 11 chains | Production database |
| Published throughput | Settlement-stage timings only | Latency claims only | Architecture claim; open harness without published headline results |

### Pros and cons

**Commonware Bajillion**

- **Pros:**
  - The strongest accountability of the three: the operator can't steal and is challengeable with 1.1 KB or less of evidence.
  - Settlement cost grows with *active accounts*, not payments, so repeated payments are essentially free to settle.
  - Payments to a hot recipient from many payers can be processed in parallel.
- **Cons:**
  - ALPHA, with no deployed chain contract.
  - Complex: epochs, challenges and data availability for validators.
  - Every validator retains full account state.
  - Users or watchers must stay online through the challenge window.
  - The operator's acknowledgement throughput has not been published.

**Circle Nanopayments**

- **Pros:**
  - Live today with a simple developer story: x402 plus a signature.
  - Gas-free for the payer.
  - Unified liquidity across chains.
- **Cons:**
  - Trusts Circle and the TEE. There is no public fraud proof: a merchant's "finality" is Circle's promise.
  - Netting is described but not specified: the batch format, interval and gas are unpublished, so its settlement efficiency can't be checked.
  - Sellers can't respend income until the batch confirms.
  - No published load results.

**TigerBeetle**

- **Pros:**
  - A mature, heavily tested, strongly consistent ledger.
  - Keeps a full audit trail.
  - High single-core efficiency.
- **Cons:**
  - Not a blockchain settlement protocol.
  - Trusts its operator.
  - Settlement cost still grows with payment count, because every transfer is retained.

## How the three map onto this project's strategies

The controlled benchmark compares mechanisms, not products. This is the closest correspondence:

| Project strategy | Mechanism | Closest real system | What the real system adds |
|---|---|---|---|
| Individual | Apply and settle each payment on its own | A plain on-chain transfer per payment | Nothing; this is the baseline all three avoid |
| Ordered batch | Keep every payment, settle the ordered list | TigerBeetle | Replication, durability, indexes |
| Net clearing | Settle one signed delta per touched account | Circle's net balance changes (as documented) | TEE attestation, hosted verification, unified cross-chain balance |
| Bajillion adapter | Per-account rows plus per-pair cumulative entries | Commonware Bajillion | Receipts, validator certificate, challenges, exit |

Illustration from this repository's Stage 02 correctness run ([PR #4](https://github.com/RuoHan-Chen/payments/pull/4), unmerged; byte counts from a Linux correctness run, **not a performance measurement**), 10,000 payments, batch size 100:

| Workload | Ordered-batch artifact | Net-clearing artifact | Net as share of ordered |
|---|---:|---:|---:|
| Uniform | 951,168 B | 392,220 B | 41% |
| Repeated pairs | 950,208 B | 251,860 B | 27% |

Netting pays off more as the same accounts repeat inside a batch, which is the workload property that separates the three systems. With batches of 100 over 10,000 accounts few accounts repeat, so these ratios are near the weak end.

## Alternatives the sources set aside

The Commonware post names two other families and why it does not use them. Neither is compared here.

- **Payment channels:** cheap and instant between two funded parties, but a new recipient needs a new channel or a route through others' locked liquidity.
- **Rollups:** prove or publish every batch. A sequencer's binding preconfirmation still needs a separate challenge for a signed payment left out of the batch.

## Can Bajillion enable millions of TPS on Base?

**Short answer:** plausibly, for netting-friendly workloads, but only in the sense of "millions of off-chain payments per second, each settled through one small Base transaction per epoch". Base itself cannot run millions of transactions per second. No one has yet demonstrated the off-chain half at that rate.

**Base's on-chain ceiling** (Base docs):

- 200 ms blocks.
- A per-transaction cap of 16,777,216 gas (EIP-7825).
- Base reports bursts above 5,000 TPS; data-availability throttling can lower practical throughput below the gas limit.
- A 40,000,000 gas limit per block, so 200,000,000 gas/s at the limit and 40,000,000 gas/s at the fee-market target.
- **Estimate:** a plain ERC-20 transfer costs on the order of 50k gas. That gives about 4,000 TPS at the gas limit and about 800 TPS at the target. One on-chain transfer per payment can't come close to a million per second.

**Why Bajillion changes the equation:**

- What it posts per epoch is constant-size: about 101 B of commitment and certificate plus a 192 B descriptor.
- **Estimate:** one BLS certificate check per close probably costs a few hundred thousand gas. That is a small fraction of one 40M-gas block, so Base blockspace is not the bottleneck.

**The real bottlenecks are off-chain:**

1. **Operator acknowledgement path:**
   - Every request needs a signature check, a Merkle update and a countersignature.
   - **Estimate:** a million requests per second means on the order of a million signature verifications plus a million signatures per second. That probably takes tens of cores, or several operators.
   - This is the number the blog does not publish, and the one this project's controlled benchmark can bound.
2. **Validator close:**
   - Published: 6.14 s for 1M active payers on 16 vCPU.
   - With 1M active payers and, say, a 10 s epoch, each payer would need about 10 payments per epoch to average 1M payments/s. Validators would finish each close inside the epoch.
   - Validator cost grows with distinct active payers and payer–recipient pairs, not with repeat payments.
   - So "millions of TPS" is realistic for repeated-pair workloads (for example, agents paying the same APIs) and much harder for all-unique-pair traffic.
3. **Dealing bandwidth:**
   - 103 MB per close at 1M active payers, sent to every validator.
   - For a 100-validator committee, that is about 10 GB of operator egress per close unless a CDN serves it.
4. **Unresolved protocol and deployment pieces:**
   - A Base settlement contract.
   - BLS12-381 verification on Base: available. Base's Isthmus upgrade activated the EIP-2537 precompiles on mainnet on 2025-05-09. The gas for one certificate check is still an estimate.
   - Challenge-window length.
   - Watcher availability.

**Verdict:**

- The design can put millions of payments per second of *economic activity* behind a trickle of Base transactions, because settlement cost tracks active accounts, not payments.
- Whether one operator can *acknowledge* millions per second is unmeasured.
- The current crate has no network layer or contract, so any "millions of TPS on Base" claim today would be a projection, not a result.

## Still unknown

None of these could be answered from public sources. Items 1 and 2 are what this project's benchmark can bound; the rest need the vendors.

1. Bajillion: sustained operator acknowledgements per second and p99 under load.
2. Bajillion: cost of the current crate's close path (the published timings come from an older, unmerged harness).
3. Bajillion: gas for admitting a close and for a challenge; epoch length and challenge window in a real deployment; who compensates a recipient after a proven omission.
4. Circle: batch interval, batch size, gas per batch and the on-chain batch format.
5. Circle: sustained throughput, p99 under load, and what a seller can do if an accepted authorization is never settled.
6. Circle: the trustless-withdrawal delay in blocks per chain, and how it interacts with funds locked for pending batches.
7. TigerBeetle: reproducible throughput on hardware comparable to the M4.

## Sources

- Commonware, "Keep the Change" (Bajillion): <https://commonware.xyz/blogs/clearing.html>
- `commonware-clearing` source at monorepo commit `40723078231ef912d06e98f88583467d8a845585`: <https://github.com/commonwarexyz/monorepo/tree/main/clearing>
- Circle, "A Deep Dive into Circle Nanopayments": <https://www.circle.com/blog/a-deep-dive-into-circle-nanopayments-gas-free-usdc-transfers>
- Circle, "Nanopayments powered by Circle Gateway is now live on mainnet": <https://www.circle.com/blog/nanopayments-powered-by-circle-gateway-is-now-live-on-mainnet>
- TigerBeetle architecture: <https://github.com/tigerbeetle/tigerbeetle/blob/main/docs/ARCHITECTURE.md>
- softwaremill/tb-perf: <https://github.com/softwaremill/tb-perf>
- Base throughput and limits: <https://docs.base.org/base-chain/network-information/throughput-and-limits>
- Circle developer docs, "How batched settlement works": <https://developers.circle.com/gateway-nanopayments/concepts/batched-settlement>
- Circle developer docs, Gateway Nanopayments overview: <https://developers.circle.com/gateway-nanopayments>
- Circle developer docs, Gateway overview and technical guide: <https://developers.circle.com/gateway>, <https://developers.circle.com/gateway/references/technical-guide>
- Circle developer docs, Gateway contract interfaces and fees: <https://developers.circle.com/gateway/references/contract-interfaces-and-events>, <https://developers.circle.com/gateway/references/fees>
- Circle developer docs, Gateway Nanopayments SDK reference: <https://developers.circle.com/sdks/gateway-nanopayments-sdk>
- TigerBeetle, "Performance": <https://docs.tigerbeetle.com/concepts/performance/>
- Jepsen, TigerBeetle 0.16.11: <https://jepsen.io/analyses/tigerbeetle-0.16.11>
- Base, Isthmus upgrade: <https://docs.base.org/upgrades/isthmus/overview>

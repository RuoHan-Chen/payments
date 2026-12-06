# Project Progress

## Current State

Handoff snapshot, 2026-12-01. Every number below is a shared Linux cloud-agent VM measurement (Intel Xeon, 8 logical CPUs, 31 GiB RAM).

- Benchmark design: approved, reviewed through three adversarial rounds, final review score 9/10. Operator plan: approved and engineering-reviewed.
- Merged to `main`: operator PRs 1–6 (#22–#27), the paper reference (#28), PR 7 experiments (#29), PR 8 report (#30), and PRs #31–#34 on 2026-12-01. The 12-PR core benchmark stack (#3, #4, #7, #8, #10–#15, #19, #20) was merged on 2026-12-01. Side experiments #16–#18 and unrelated PRs #6/#9 remain unmerged (E6 copies #16/#18's records; do not merge them).
- Benchmark machine: Linux cloud-agent VM only; the Apple M4 is not used (owner decision, 2026-12-01).

### PRs #31–#34 merged on 2026-12-01

| PR | Branch | Content | Status |
|---|---|---|---|
| #31 | `devin/operator-report-corrections` | Docs-only report corrections after the owner's reviewer (approval-only labels, 4.0x end-to-end lead, E2a/E10/E4 wording, talk order) | Merged 2026-12-01 |
| #32 | `devin/operator-pr9-hot-payer` | PR 9: `HotPayer` workload, per-lane counts/busy time, E5 | Merged 2026-12-01 |
| #33 | `devin/operator-e4-rerun` | E4 rerun: per-lane credit-wait, per-epoch handoff/credit timing, seeded `shuffle_rates`, L6 adds 42,000/s; results | Merged 2026-12-01 |
| #34 | `devin/operator-pr10-e6` | PR 10 part 1: E6 from recorded PR #16/#18 results (no runs) | Merged 2026-12-01 |

### Results so far (detail in `docs/evidence/operator/*.md`; one command regenerates everything: `python3 scripts/analyze_operator.py results/linux-smoke/operator results/linux-smoke/operator/analysis`)

- E2: approval-only speedup 5.75x at 6 lanes on uniform (closed loop, validation deferred); repeated pairs is limited by `sender % L` imbalance across only 100 senders.
- E10: end-to-end 50,142 settled/s with 3 lanes + 3 validators, 4.0x the old operator's 12,547/s (six worker threads).
- E5 (#32): the busiest lane caps throughput (hot lane 97–99% busy). The ±15% payment-count prediction is refuted; `Verified::admit` is O(k) in distinct receivers paid by the sender this epoch. The work-weighted model is post hoc; at 50% hot share, L4 to L6 adds only 3%.
- E4 rerun (#33): at L4, 21,000/s passes 4/5, 35,000/s 2/5, 42,000/s 1/5 and rates ≥49,000/s 0/5. At L6, 31,000/s passes 2/5, 42,000/s 4/5, 52,000/s 5/5, 63,000/s 2/5 and rates 73,000–94,000/s 0/5. On the shared VM, 10 ms p99 pass/fail does not reproduce between runs; no single highest sustainable rate is reported, and L6 fails its lowest tested rate. W accounts for 22/33 high-rate failures; S accounts for 5/7 low-rate failures with 17–30 ms skew. The VM-stall explanation is inferred, not measured.
- E6 (#34): 2 lanes + 2 validators at 36,500/s is comparable to PR #18's 34,501/s (1.06×, unpaired); 4 lanes + 2 validators at 58,562/s is faster in unpaired runs with different traces and harnesses (1.70×). Repeated pairs and p99 are not compared.

### Remaining work, in order

1. **E7 (rest of PR 10), deferred by the owner until the usage quota resets.** Design: one signed request covering k = 1, 4, 16, 64 logical payments; prediction "CPU per payment falls at least 4x at k = 16", measured against the most value unproven at once. Commit the predictions before any run.
   - `payments-client::Client::prepare` builds one `Map::new([(receiver, amount)])` per request, `payments-bench` engine prepares one request per payment, and `Authorizer::authorize` admits one payment per request. All three need a k-payment path.
   - Commonware can sign one state with an aggregated `k * amount` entry to one receiver, but that loses per-payment identity, duplicate detection and per-payment funds checks (`docs/evidence/operator/pr1-api-probe.md`). E7 must state this caveat.
2. **Follow-up hardening from PR #27's late review (escalated on #27):**
   - The open-loop queue-sampling fix is complete: queue samples now count arrivals due by the sample time.
   - Recheck: no E3/E4/E4r run failed only on queue criteria; every failure was decided by p99 or correctness. Among p99-passing runs, final queue depth used at most 1.6% of its limit and the queue-slope upper bound at most 62% (E4 L6; at most 31% elsewhere). The fix cannot change recorded verdicts; no reruns are needed.
   - The normal-quantile item is removed: `slope_with_upper_bound` already uses `t_critical_95`, a t approximation (at df≈48, 2.009 versus exact 2.011).
   - Open: `scripts/build_report.py` drops censored p99 runs from medians and guesses config paths.
   - Open: setup does not poll the memory watchdog between trace preparation and signing.
   - Open risk: the OLS standard error ignores autocorrelation between consecutive queue samples.
3. **PR 11 (optional, about 2 h):** robustness tests (malformed input, lane panic, shutdown, randomized lane-count parity).
4. **Not in the plan, owner to decide:** sharding settlement (E4/E10 show the single settlement thread is the next limit); an E5 chart series for the post-hoc model; per-run VM steal time to test the E4 slow-lane hypothesis.

### Practical notes for the next session

- Run benchmarks one at a time and do not compile or test during a run (it adds noise). An open-loop point takes about 2.75 min including setup (building and signing about 1M requests); E4r took 1 h 35 min (L4) and 2 h 33 min (L6).
- `EngineBenchConfig::validate` caps `max_run_seconds` at 120 s; keep that bound.
- Commit code before running so records carry a clean commit; commit predictions before any run.
- Every PR description in this project uses sections 1–6 (summary with files, line counts, commits and base; what and why; data flow; important code; concepts; weaknesses/risks/results), followed by the repo template.
- Changing repository visibility failed with HTTP 403 from the integration; the owner must do it in GitHub settings.

## Active Increment

Owner review of the open-loop queue-sampling fix and Phase 4 report/evidence. After review, the owner decides whether E7 or settlement sharding is next.

## Hedera Gateway Milestone 1 — Steps 1–2

- On `hedera-gateway`, added the MIT license, copied the gateway design, and exposed `Prepared::signed_request` without changing the client outcome API. Added the native-HBAR escrow and replaceable operator verifier with dependency-free Foundry tests.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` passed. `cargo test --workspace` failed in the known timing-sensitive saturation test (31 passed, 1 failed; queue-slope bound above tolerance). `cargo test -p payments-client` passed all 3 tests, and `cargo test --workspace -- --test-threads=1` passed all 113 tests.
- In `contracts/`, `forge fmt --check` passed and `forge test -vv` passed all 10 tests, including the printed Hedera chain-ID 296 Merkle vector. Cast ABI encoding and Keccak hashing reproduced both leaves and the root.
- No account funded or contract deployed. The Hedera Faucet API requires a Portal personal access token; the web faucet is a manual alternative. Next: build the durable gateway admission/receipt flow, then verify the deposit conversion and claim flow on Testnet.

## Hedera Gateway Milestone 1 — Task 3

- Added the `payments-gateway` workspace crate with an epoch-pinned registry, fsynced JSONL, sequential Commonware admission and close validation, x402 v2 HTTP transport with the custom `bajillion-v1` binding, and native-value Merkle settlement. No changes to benchmark or engine behavior.
- Run the local mock demo with `BAJILLION_OPERATOR_KEY` and `BAJILLION_DEMO_SEED` set to distinct locally generated 32-byte hex values, then `cargo run -p payments-gateway`. Keep the same keys, namespace, and journal path on restart. Default bind: `127.0.0.1:3000`; optional settings: `BAJILLION_NAMESPACE`, `BAJILLION_BIND`, `BAJILLION_JOURNAL`. The local-only controls are not production authentication.
- For deployed escrow, configure `BAJILLION_ESCROW`, `BAJILLION_EVM_KEY`, and `BAJILLION_PAYOUTS` (five comma-separated EVM addresses, in publisher order: city-desk, field-notes, market-wire, science-review, tech-brief). `BAJILLION_CHAIN_ID` and `BAJILLION_RPC_URL` default to Hedera Testnet. Fund the escrow through `deposit()` before closing.
- `cargo test -p payments-gateway`: 5 passed. Anvil compiled and deployed both contracts, deposited native value, served 50 signed paid crawls across five publishers, committed 600 units, reconciled a journal interrupted before recording root commitment, verified exact single/batch payout balance increases, and rejected a duplicate claim. The x402 test verified the Commonware receipt and identical page/header on retry after reopening the journal.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `git diff --check` passed. `forge test -vv` in `contracts/`: 10 passed. `cargo test --workspace` stopped in the previously observed benchmark saturation test (31 passed, 1 failed; queue slope 68.18 vs limit 12.23, with correctness passing).
- `cargo test --workspace -- --test-threads=1`: 118 passed, 0 failed, including the gateway and local Anvil integration.
- An empty close leaves the next sequential on-chain epoch available. Agent budgets do not replenish automatically. A receipt proves the signed cumulative payment, not an on-chain payout or the page URL. The mock settlement state is process-local; use the EVM adapter for settlement recovery across processes. The journal is single-writer with no compaction. Settlement queries rely on RPC event indexing, and a retry may rebroadcast the same frozen manifest when no root is visible, not a different root.
- Live Hedera deposits, payouts, HashScan links, and the design's local latency target were not verified. Next: Task 4 Live Crawl Matrix UI and a funded Hedera Testnet acceptance run; HCS and committee validation remain out of scope.

## Hedera Gateway Milestone 1 — Tasks 4–5

- Added the embedded Live Crawl Matrix, real signed interactive crawl inspector, live escrow balance and local preconfirmation metric, committed-close compression, and single/batch claim controls. The latency metric covers gateway work through journal sync, excluding HTTP and queue wait, and restarts with the process. Claim transaction counts are not included in the close-compression comparison.
- Prepended an Anvil/Testnet quickstart, scope comparison, demo script, and AI disclosure to `README.md` without changing the benchmark text. Retained tracked `PROGRESS.md`. `bash scripts/demo-anvil.sh` deploys and funds a fresh local escrow and runs the gateway without writing keys to disk.
- `cargo test -p payments-gateway`: 6 passed, including interactive inspection/state and Anvil payout tests. `cargo fmt --all --check`, `cargo clippy --workspace --all-targets`, `bash -n scripts/demo-anvil.sh`, and `git diff --check` passed; `forge test`: 10 passed.
- Verified `GET /` and `GET /api/state` by curl on port 3000 and ran one interactive crawl in Chromium; the inspector displayed the verified receipt and the UI showed an open epoch on funded Anvil. Next: run the demo on funded Hedera Testnet and verify live HashScan links. No Testnet transaction was sent.

## Hedera Gateway Milestone 1 — Testnet deployment

- `cast chain-id --rpc-url https://testnet.hashio.io/api`: 296. `forge create --broadcast --legacy` with the encrypted keystore deployed `OperatorVerifier` and `BajillionEscrow`. `cast send <escrow> 'deposit()' --value 2000000000000000000 --legacy` succeeded and `cast call <escrow> 'unallocatedEscrow()(uint256)'` returned 200000000. Public addresses and evidence links are in `README.md`.
- Port 3000 switched from Anvil to Testnet. `POST /api/simulate` accepted 25 paid requests in Epoch 1. `POST /api/epochs/close` returned `ROOT_COMMITTED` with 300 tinybars reserved. Both roots matched on-chain getters. `POST /api/epochs/1/claim` for City Desk produced a status-1 receipt with one `PayoutClaimed` event; the recipient balance increased from 0 to 500000000000 weibars (50 tinybars).
- `POST /api/epochs/1/claim-batch` failed twice with `eth_sendRawTransaction: RPC HTTP error`. Direct Foundry submission returned HTTP 400, `Insufficient funds for transfer`. The four-claim gas estimate was 2790673 and the gas price was 1940000000000 weibars: about 5.41 HBAR estimated before the gateway's 20% margin (about 6.50 HBAR with it), versus a signer balance of 3.23 HBAR. The escrow still reserves all 250 tinybars owed to those publishers. Next: top up the signer to at least 7 HBAR at those gas prices and verify a four-event batch through the existing API.
- Epoch 2 is open with five accepted crawls. The running gateway journal and receipt evidence are under `/home/ubuntu/bajillion-hedera.TovHlt4o` rather than an OS temporary directory. Mirror Node verified all five successful transactions; HashScan returned HTTP 404 for both transaction pages checked and its Testnet start page from this environment. No protocol or benchmark code changed in this deployment.

## Hedera Gateway Milestone 1 — PR #37 review

- The mock adapter reconstructs committed epochs, claims, and unallocated funds from the journal when it starts with an empty chain; real EVM recovery still queries the chain.
- Control POSTs require `X-Bajillion-Control: 1` so ordinary browser cross-origin form submissions cannot invoke them. No CORS permissions are granted; the header is not operator authentication.
- Admission caps new paid crawls at the cached unallocated escrow balance. Startup recovery, epoch close, and a state refresh read the chain; the paid crawl path does not. After an external `deposit()`, refresh `GET /api/state` to pick up the top-up. An epoch transition or failed balance read clears capacity until it can be refreshed; a canceled read in the same epoch leaves the last known capacity in place. Unknown capacity does not change retry responses for prior approvals or prevent startup once journal and claim recovery succeed. One gateway must coordinate the pool; the contract still rejects underfunded closes.

## Hedera Gateway Milestone 2 — HCS audit log

- The optional Testnet sink journals a native transaction ID after close validation, submits a single compact message through the pinned Node Hedera SDK, then checks the exact message against Mirror Node and journals its evidence before EVM settlement. Local runs remain no-op by default. HCS provides public ordering, not payment validation or payout authorization. The dashboard shows the topic and per-epoch evidence.
- Created submit-key-restricted topic `0.0.11751475` with operator `0.0.11751051`. Reused the running gateway's actual persistent journal, `$HOME/bajillion-hedera.TovHlt4o/gateway.jsonl`, not the unused `/tmp` path. Epoch 1 and the five accepted Epoch 2 crawls were preserved on restart.
- `POST /api/epochs/close` returned Epoch 2 `ROOT_COMMITTED`. `GET https://testnet.mirrornode.hedera.com/api/v1/topics/0.0.11751475/messages/1` returned HTTP 200 and matched both roots and the 60-tinybar payout total. Hashio `eth_getTransactionReceipt` returned `0x1` for `0x341127ad8a343808f7a42fc2d15ee80055ffd0eebe44474ad9781efa7a3533b7`; Mirror Node contract result was `SUCCESS`. HashScan returned HTTP 404 in this environment, so the README and dashboard include Mirror Node evidence.
- `POST /api/simulate` with `{"requests":5}` left Epoch 3 `OPEN` with five accepted crawls. `curl -fsS http://127.0.0.1:3000/` and `curl -fsS http://127.0.0.1:3000/api/state` returned the upgraded dashboard and state with Epochs 1 and 2 closed.
- `cargo test -p payments-gateway`: 3 unit and 10 integration tests passed, including the HCS failure/recovery regression and Anvil. `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `git diff --check`, and Node syntax checks for the helper and dashboard exited 0. No benchmark experiment ran.
- Risk: a pending HCS transaction that expired without consensus can block that validated epoch until manually reconciled; the gateway does not create another ID for an unverified attempt. Next gateway increment, if authorized: committee validation and a challenge path. The earlier four-publisher claim still needs operator gas.
- PR #37 review: if the configured HCS topic is removed or changed while an audit is pending, restart now preserves receipt replay and prior-epoch claims. The pending epoch stays frozen and cannot settle until the original topic is restored. `cargo test -p payments-gateway` passed (3 unit, 11 integration), including restart with the no-op sink and resumption with the original attempt; `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `git diff --check` exited 0. The live gateway was not restarted.
- PR #38 review: recovery checks Mirror Node before loading the signing key or comparing payers. Confirmed evidence remains usable after payer rotation; an unconfirmed transaction cannot be resubmitted by a different payer. An HCS failure with the original topic configured now leaves the pending epoch frozen at startup without blocking receipt replay or prior claims. Retry uses the same journaled ID; journal and settlement failures still propagate. `cargo test -p payments-gateway` passed (3 unit, 12 integration), `node --test scripts/hcs-submit.test.mjs` passed (3 tests), and `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `node --check scripts/hcs-submit.mjs`, and `git diff --check` exited 0. The live gateway was not restarted.

### Milestone 3 — committee verification and omission halt

- Added chain- and escrow-bound EIP-191 quorum verification, three in-process Commonware validation workers, durable attestation replay, and dashboard signer evidence. The simulation verifies a paid receipt, a deliberately incorrect matrix opening, and the Commonware challenge without submitting anything. Updated escrow bytecode adds a permanent owner- or quorum-authorized halt; finalized claims remain available.
- On Hedera Testnet, the initial deployment attempt returned `Insufficient funds for transfer`. After checking the 914,595-gas estimate and 2.58541317 HBAR balance, deployment with a bounded legacy gas limit succeeded: `0x772586512C012cB465d81d6D2c1036696615e0d2` ([deployment](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0xe19584a9e04cda726a82859b60cc5aad5a851dccb635486784faf3dca91d5a8f)). [`setVerifier`](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0x792ad1bbfa4534f914e2515423a669ef54418f3cf9fca8f2aa0d1d1773b4ff08) returned `0x1` on the original escrow, and readback verified the new verifier.
- Restarted port 3000 with the original HCS topic and durable journal at `$HOME/bajillion-hedera.TovHlt4o/gateway.jsonl`. `POST /api/epochs/close` committed Epoch 3 with three signatures against the two-signature threshold. [HCS message #2](https://testnet.mirrornode.hedera.com/api/v1/topics/0.0.11751475/messages/2) matched both roots and the 60-tinybar payout; [the EVM close](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0x3a09b5688e8aa07dbf499f8bd496bb36c14ab03f76b5359896d966c47e05b7e4) returned receipt status `0x1`. Seeded five paid crawls and left Epoch 4 `OPEN`.
- Checks: `forge test --root contracts -vv`: 14 passed; `cargo test -p payments-gateway`: 4 unit and 12 integration tests passed, including the exact Foundry signature vector and the Anvil verifier swap, Commonware simulation, halt and claims; `node --test scripts/hcs-submit.test.mjs`: 4 passed. `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dashboard JavaScript syntax and `git diff --check` exited 0. Dashboard not visually checked.
- The wider `cargo test --workspace` gate stopped at `saturation::tests::a_light_load_is_sustainable_and_an_overload_is_not` (`crates/payments-bench/src/saturation.rs:805`; 31 passed, 1 failed in that crate). The same suite failed at the same assertion on an archived copy of the unchanged Milestone 2 base (`cargo test --manifest-path <base>/Cargo.toml -p payments-bench --lib`). No benchmark code was changed. The four reference smoke/replay commands and the bounded finite and engine smoke runs in `AGENTS.md` exited 0 with `CARGO_PROFILE_RELEASE_DEBUG=0`; finite wrote three records and engine wrote four valid records. Both used a fresh persistent output directory under `$HOME` instead of the example paths.
- Limits: the existing Testnet escrow cannot halt because its bytecode predates Milestone 3. The updated contract enforces committee signatures rather than verifying Commonware proofs on-chain; the demo shares a process and operator administration for all three signing workers. A future increment should separate validator administration and design recovery from failed or challenged closes before presenting this as trustless.
- PR #39 review: refuse new paid admissions after observing a halt (legacy escrow still supported), reject deposits into a halted escrow, and re-attest the same pending close on committee rotation without repeating its confirmed HCS audit. `forge test -vv`: 15 passed; `cargo test -p payments-gateway`: 4 unit and 14 integration tests passed; `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `git diff --check` exited 0. No live restart or redeployment. Halt observation is cached, and this increment does not add recovery for funds already in a halted escrow.

### Milestone 4 — segregated payer escrow and withdrawal paths

- The escrow tracks each payer's deposits, deducts signed per-payer debits on close, and reserves cooperative withdrawals separately for pull claims. A delayed forced exit (or immediate exit after halt) frees the payer's remaining escrow without touching finalized publisher or withdrawal claims.
- The gateway binds explicit EVM addresses to demo agents, refreshes cached payer balances at startup, during state refresh, and after close; admission does not make an RPC call. The dashboard shows payer funding and withdrawal state and uses loopback-only, control-header-protected actions when demo payer signers are configured. The gateway still uses Commonware approval directly, not `payments-engine`.
- Local checks: `forge test -vv` in `contracts/`: 19 passed; `cargo test -p payments-gateway`: 4 unit and 14 integration tests passed, including Anvil payer caps, soft withdrawal settlement, forced timeout and halt exits, withdrawal and publisher claims, and the shared committee vector. `node --test scripts/hcs-submit.test.mjs`: 4 passed. `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dashboard script extraction piped to `node --check`, `bash -n scripts/demo-anvil.sh`, and `git diff --check` exited 0. The isolated demo (`BAJILLION_ANVIL_PORT=58545 BAJILLION_BIND=127.0.0.1:5300 bash scripts/demo-anvil.sh`) reported five payer balances of 20,000,000 tinybars. Dashboard not visually checked.
- Testnet deviation: `cast balance` reported 0.64873714 HBAR and `cast gas-price` reported 1,960,000,000,000 weibars/gas. `cast estimate --create` returned 930,577 and 3,164,149 gas for the verifier and escrow respectively (~8.026 HBAR total at the quoted price, before deposits and subsequent transactions). Neither contract was deployed. The existing Milestone 3 gateway on port 3000 was not touched and still showed Epoch 4 `OPEN` with five paid crawls.
- Limits and next step: top up a Testnet-only operator and provision gas for the demo payer signers, then deploy to a fresh escrow with a fresh journal. Verify the HCS message, committee close and both claim types on Mirror Node before switching the demo. A forced exit can leave open receipts unsettled; reconciliation and operator recovery are still needed. The demo's signing keys and verifier ownership are not independently administered.

- PR #40 sweep: an epoch close can still debit a payer after its exit delay matures if the exit has not executed. The payer can then withdraw the remainder, and the publisher can still claim the finalized payout. If the exit executes first and drains funds owed in an open epoch, reconciliation is still required. `forge test -vv`: 20 passed; `cargo test -p payments-gateway`: 20 passed; workspace formatting, Clippy with `-D warnings`, and `git diff --check` exited 0.
- PR #40 follow-up: a completed forced exit qualifies only the current on-chain epoch for a settlement-signer-funded shortfall. A top-up cannot clear eligibility before that close; non-exited payers' debits must still be fully collateralized. A forced request supersedes an unreserved cooperative withdrawal. Local Foundry and Anvil regressions exit before closing, settle the exited payer's debit, and close a later epoch. `forge test -vv`: 21 passed; `cargo test -p payments-gateway`: 21 passed; workspace formatting, Clippy with `-D warnings`, and `git diff --check` exited 0. Keep the signer funded; this recovery does not prevent a forced exit from passing the cost of its accepted payments to the signer. No cloud deployment was attempted.

- PR #40 forced-exit watcher: the gateway watches paid epochs and attempts to close on a payer's forced request; first-payment checks reject a pre-existing forced request before the watcher starts polling. Polling RPCs run outside the coordinator mutex. An outage or late close can still require the funded fallback. The native close refunds excess value if a third-party deposit reduces the required shortfall before execution. The Foundry dust regression verifies the exact refund and publisher claim; the Anvil watcher and no-watcher fallback cover direct on-chain exits. No deployment was attempted.

### Milestone 5 — remote committee and public close bundles

- Added a standalone one-key validator binary. Remote closes require two recovered registered signatures and include per-endpoint results. Validators pin the public clearing context, check the on-chain parent matrix, and independently rebuild the proposed close. Existing local committee and operator modes remain available.
- Close bundles are content-addressed alongside the journal and served as JSON by epoch and verified hash. The journal records the hash before audit and settlement; HCS publishes the hash alongside the roots. Older audit records without a bundle hash still use their original payload during replay.
- Real omission attestations verify a paid receipt and matrix opening against the settled on-chain roots. Two signatures authorize any submitter to halt the escrow; publisher and cooperative withdrawal claims remain payable and forced exits unlock immediately. A simulated omission remains non-destructive and does not produce a halt authorization.
- Local verification: `forge test -vv` in `contracts/` (21 passed); `cargo test -p payments-gateway` (5 unit and 16 integration tests passed); `node --test scripts/*.test.mjs` (5 passed). `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, dashboard script extraction piped to `node --check`, `bash -n scripts/demo-anvil.sh`, and `git diff --check` passed. Node 24 did not accept the directory argument, so the test command selects the scripts explicitly.
- Anvil integration starts three real validator binaries, kills one, rejects a rehashed tampered close, checks the public DA endpoints, and submits a quorum-backed halt from a non-owner publisher before verifying claims and immediate exit. The separate shell demo on isolated ports also returned five paid crawls and a committed epoch with validator statuses `signed`, `signed`, `offline`. The dashboard was syntax-checked, not visually verified.
- Limits: the demo runs separate processes on one host, with a single local DA store and a manually pinned registry. It is not replicated DA or trustless verification. Testnet deployment remains deferred until the Testnet operator and demo accounts have adequate fee funding; the existing Testnet gateway was not changed.
- Next: provision independent Testnet validators and replicated DA before switching the gateway. Finish pending legacy closes in their existing mode before enabling remote validators; they have no DA hash to attest to.

### Milestone 6 — token escrow, paid proxy, and client SDK

- Forked the per-payer settlement logic into `BajillionTokenEscrow`, leaving native HBAR escrow unchanged. Gateway token mode verifies the escrow's token at startup, binds the asset into journal and clearing context, quotes raw base units, and publishes base-unit HCS amounts.
- Added publisher-to-origin reverse proxy mappings. Admission and journal writes precede delivery; per-publisher proxy/mock badges report routing mode. The proxy does not forward credentials, follow redirects, or treat upstream delivery as settlement.
- Added the zero-dependency Node SDK for the 402 retry and canonical DA hash verification, including precision-preserving u64 parsing.
- Local verification: `forge test -vv` in `contracts/` (24 passed); `cargo test -p payments-gateway` (6 unit and 18 integration tests passed, with a paid upstream and token deposit → close → claim on Anvil); `node --test scripts/*.test.mjs` (6 passed); `node --test sdk/x402-hedera-bajillion/test/*.test.mjs` (3 passed). The dashboard was syntax-checked, not visually verified.
- Live Testnet rollout was not performed. The existing gateway and journal were left in place. Next: use an authorized release workflow to deploy the native escrow and committee verifier, start a fresh journal, and verify the HCS anchor, remote quorum, close and publisher claim before switching port 3000. Token interoperability with real HTS USDC remains unverified.
- PR #42 sweep: token escrow now matches native escrow for closes after the forced-exit delay, provided the exit has not executed. The paid proxy preserves configured base paths and query strings; upstream delivery failures still do not reverse charges. `forge test -vv`: 25 passed; `cargo test -p payments-gateway`: 27 passed; `node --test sdk/x402-hedera-bajillion/test/*.test.mjs`: 3 passed.
- PR #42 follow-up: the token close pulls the exact shortfall from the settlement signer after a completed forced exit. The gateway checks the allowance and approves the missing amount when needed. Foundry verifies exact balance backing, claims and a later close; Anvil exercises the gateway's approval and both closes with a distinct exiting payer. `forge test -vv`: 27 passed; `cargo test -p payments-gateway`: 29 passed; `node --test sdk/x402-hedera-bajillion/test/*.test.mjs`: 3 passed. The signer must hold the token and HBAR for gas; real HTS behavior is not verified.
- PR #42 dust regression: after approval for the original shortfall, a one-unit deposit reduces the amount pulled by the token escrow by exactly one unit. The publisher claim and the subsequent epoch still settle. No deployment was attempted.

### Milestone 7 — HTTP ingress and sender-owned WAL lanes

- Added a separate live engine path with deterministic sender ownership, bounded per-lane queues, one sync per accepted payment, and checksummed WAL sequences. The existing in-memory engine entry points and benchmark harness are unchanged.
- Gateway admission reserves the global idempotency key, quote, pool capacity and payer budget, then dispatches signature and sync work without holding the coordinator lock. Identical retries wait for an in-flight payment or replay the original receipt; conflicts and failed lane work cannot spend the reservation. Upstream delivery follows durable acceptance.
- Closing fences new admissions and drains accepted work. The epoch journal references each lane's durable cutoff; recovery validates the cutoff, replays sender state and exact receipts, and resumes settlement with the existing close, DA, HCS and committee path. Old `ACCEPTED` events remain readable but new ones are only written to the lane WAL.
- `BAJILLION_ENGINE_LANES` defaults to four. Lane layout is fixed for a WAL directory. The gateway has one process and one local volume, no replication or compaction, and no exact cross-lane arrival order for recovered dashboard history. The 72.9k approvals/sec result was an in-memory finite trace on the shared 8-logical-CPU Linux VM, not a measured rate for HTTP with WAL.
- Verification: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `git diff --check` exited 0. `cargo test --workspace`: 141 passed, 0 failed, 0 ignored, including 22 engine tests and 8 gateway unit plus 19 gateway integration tests. The sharded HTTP test checked identical retries, conflicting keys, payer caps, open-epoch replay, exact receipts and signed close parity, and a missing frozen cutoff record. The existing Anvil and interrupted-close fixtures exercised recovery with the WAL alongside the journal.
- `forge test -vv` in `contracts/`: 24 passed, 0 failed, 0 skipped. `node --test scripts/*.test.mjs`: 6 passed, 0 failed. `node --test sdk/x402-hedera-bajillion/test/*.test.mjs`: 3 passed, 0 failed. Dashboard JavaScript syntax passed; the badge was not visually verified.
- Bounded smokes on the shared 8-logical-CPU Linux VM: `cargo run --release -p payments-bench --bin engine -- bench/engine-smoke.toml /tmp/m7-engine-smoke` reported `valid=true` for all four runs (three closed runs with 9,897 accepted each and one open run with 792 accepted). `cargo run --release -p payments-bench --bin finite -- bench/smoke.toml /tmp/payments-smoke` completed all three strategies. Removed both output directories.
- Reference correctness commands also exited 0: `cargo run --release -p payments-core --bin smoke -- scenarios/smoke.toml`, `cargo run --release -p payments-core --bin smoke -- scenarios/m0-uniform-10k.toml`, and `cargo run --release -p payments-core --bin replay -- <scenario> --batch-size 100` for both `scenarios/m0-uniform-10k.toml` and `scenarios/m0-repeated-pairs-10k.toml`.
- PR #43 review: sync `ENGINE_WAL_INITIALIZED` before accepting live payments. The marker or a sharded cutoff makes existing WAL storage mandatory, even before the first close. A journal that lost its WAL before this fix and contains neither record is still indistinguishable from a legacy journal; restore the journal and lanes together. `cargo test --workspace`: 142 passed, 0 failed, 0 ignored, including the regression for a missing directory, layout, or lane file. `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `git diff --check` exited 0.
- Next: measure durable HTTP latency on the target disk and verify a judge-facing payment, HCS anchor, Hedera close and claim through the release workflow. No Testnet process was restarted for this increment.

### Milestone 8 — Deploy to Railway

- Railway builds the release gateway, three loopback validator processes, and the Node HCS helper in one container. The start script checks validator health and requires a writable volume at `/data` (or `BAJILLION_DATA_DIR`). See [Deploy to Railway](README.md#deploy-to-railway) for the exact configuration and walkthrough.
- Internet-facing binds require a bare HTTPS public origin and a strong operator-chosen control token. The UI can send that token without publishing it; the existing loopback-only demo still accepts its local control header. No live Testnet process was restarted or transaction submitted.
- Verification: `bash -n scripts/railway-start.sh`, `python3 -m json.tool railway.json`, `docker build --tag payments-m8-railway-local .`, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `git diff --check` exited 0. `cargo test -p payments-gateway -p payments-engine` passed 51 tests and `cargo test --workspace` passed 143, both with zero failures. `node --test scripts/*.test.mjs` passed six. In the local image with mock settlement, the HCS helper imported, the gateway reported four lanes, the legacy control header returned 403, and the configured token permitted a paid crawl and a mock root commit. The browser and live Railway stack were not tested.
- Both reference smokes (`smoke.toml` and `m0-uniform-10k.toml`) and both reference replays (`m0-uniform-10k.toml` and `m0-repeated-pairs-10k.toml`, batch size 100) exited 0. The finite harness (`bench/smoke.toml`) wrote three completed records; the engine harness (`bench/engine-smoke.toml`) reported four valid records.
- The image build's npm audit reported 11 advisories in the existing HCS dependency tree (7 low, 3 high, 1 critical, including `protobufjs`). Review and update that dependency tree before enabling the HCS helper in a public deploy.
- PR #44 review fixes: unpaid quotes stay in memory (up to 2,048) and must be reissued after restart; accepted receipts still replay from WAL or legacy journal records. `/api/state` refreshes at most once per five seconds between settlement operations and reads RPC outside the coordinator lock. The Railway launcher now requires the data directory to be a mount point unless explicitly overridden for a disposable local test.
- Review verification: `cargo test --workspace` reported 145 passed, 0 failed, 0 ignored; `node --test scripts/*.test.mjs` reported 7 passed, 0 failed. `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `bash -n scripts/railway-start.sh`, and `git diff --check` exited 0. An isolated Docker run confirmed a mounted `/data` passed the new guard without an override. No live redeployment was performed.
- PR #44 follow-up: versioned HMAC quote IDs replace the unpaid cache entirely. An unexpired quote survives both traffic bursts and gateway restarts with the same deployment identity. Accepted records still replay normally, including legacy journal records. Workspace tests reported 148 passed, 0 failed, 0 ignored on a retry after the unchanged benchmark's queue-slope assertion failed on the first run; the SDK suite passed three tests. Formatting, workspace Clippy with `-D warnings`, and diff checks exited 0.
- PR #44 sweep: the Railway launcher supervises the gateway and validators; it stops the remaining processes if the gateway or a second validator dies. `/healthz` uses bounded, cached validator probes, independent of the coordinator lock. Install the HCS helper's test dependencies with `npm ci --prefix scripts` before running `node --test scripts/*.test.mjs`. Run `cargo test --workspace --exclude payments-bench` and `cargo test -p payments-engine -p payments-gateway` so the existing intermittent benchmark queue-slope failure cannot mask the gateway results.
- Sweep verification: `forge test -vv` in `contracts/`: 25 passed; `cargo test -p payments-engine -p payments-gateway`: 58 passed; `node --test scripts/*.test.mjs`: 10 passed; `node --test sdk/x402-hedera-bajillion/test/*.test.mjs`: 3 passed. Formatting, workspace Clippy with `-D warnings`, shell syntax, Railway JSON parsing, and `git diff --check` exited 0. The first workspace run hit a transient Anvil journal lock; the targeted and supplemental runs passed that test. The retry of `cargo test --workspace --exclude payments-bench` hit the known `payments=0` proptest failure in `payments-core`, unchanged from `origin/main`. With only that test skipped (`cargo test --workspace --exclude payments-bench -- --skip strategy_tests::randomized_replays_match_the_reference`), 117 tests passed. No cloud deployment was attempted.
- Forced-exit follow-up restack: `cargo test -p payments-engine -p payments-gateway` passed 53 tests on M7 and 60 on M8, including both Anvil exit-before-close regressions. Contract and SDK inputs match the M6 checks (27 and 3 passed); the Railway script test inputs did not change from the previous 10-pass run. Workspace formatting, Clippy with `-D warnings`, shell and Railway JSON syntax, and `git diff --check` exited 0. Live rollout still requires the updated escrow and a funded settlement signer.
- Forced-exit watcher and dust-fix restack: `forge test -vv` passed 22 tests on M4, 24 on M5 and 28 on M6; `cargo test -p payments-gateway` passed 22, 25 and 30 respectively. `cargo test -p payments-engine -p payments-gateway` passed 54 on M7 and 61 on M8. In lane mode the watcher uses the same admissions fence as a manual close. `node --test scripts/*.test.mjs`: 10 passed; `node --test sdk/x402-hedera-bajillion/test/*.test.mjs`: 3 passed. Forge and SDK inputs on M7/M8 match M6. `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` exited 0 on M4/M8; `bash -n scripts/railway-start.sh`, `python3 -m json.tool railway.json` and `git diff --check` exited 0 on M8. No deployment was attempted. Before any authorized rollout, confirm the configured delay leaves time for quorum, audit and chain finality; the signer can still owe the shortfall if a close misses that window.
- Next: use the deployment workflow with a prepared escrow and matching persistent state, then verify a judge's signed crawl, validator quorum, HCS anchor, close, and publisher claim.

### Milestone 9 — Live analytics and developer quickstart

- The dashboard traces recent receipts through durable admission, epoch settlement, and publisher claim. It compares actual measured approval and close durations, shows settled-crawl compression and per-lane WAL counters, and shades the open-epoch crawl matrix by spend. `/docs` serves a dependency-free x402 quickstart with the current gateway origin, local SDK installation, and evidence links.
- Approval percentiles use the last 512 successful admissions. Timing samples are process-local; history and WAL counts recover from durable state. Close and claim duration measure gateway operations, not isolated chain finality. The realized compression shown in the UI excludes pending crawls and claim transactions.
- Verification: `cargo test -p payments-engine -p payments-gateway` reported 62 passed, 0 failed; `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, embedded-script `node --check` for both pages, and `git diff --check` exited 0. `node --test scripts/*.test.mjs sdk/x402-hedera-bajillion/test/*.test.mjs` reported 13 passed, 0 failed. Chrome verified the local mock receipt-to-claim flow and quickstart navigation; no live deployment. Next: after authorization, check a real judge payment on the target network.

### Milestone 10 — Unified gateway dashboard

- Combined #46’s neutral light/system dark theme and developer quickstart with #47’s hash navigation and receipt search. Overview keeps the crawl controls; Epochs keeps close, claim and challenge evidence. Publishers now shows open-epoch activity and payout-address balances with individual claims instead of the crawl matrix. The docs still verify the receipt’s own `extra.epoch`.
- Verification: embedded `node --check` (both pages), `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `git diff --check` exited 0. `cargo test -p payments-gateway`: 41 passed, 0 failed, 0 ignored. `node --test scripts/dashboard.test.mjs`: 5 passed, 0 failed. Headless Chrome verified all six tabs, the invalid-hash fallback, receipt filtering, the SDK quickstart, and 25 mock paid crawls settling in one close with individual and batch claims. The temporary gateway was stopped. No live deployment or live HashScan link was tested.
- Next: rehearse the same payment and evidence flow on Hedera Testnet after the release review and deployment approval.

### Milestone 11 — Paygent product and console

- `/` now explains Paygent, animates the five-stage clearing flow (with a reduced-motion alternative), and separates the offline four-lane engine benchmark from measured gateway latency and realized settlement compression. A public single crawl uses a funded built-in agent, highlights the x402 retry and durable admission, and links to its exact receipt in `/dashboard#receipts`. It does not close the epoch. Batch crawls, closes, claims, withdrawals, and challenge tools remain protected on token-configured gateways.
- `/dashboard` now has Console, Receipts, Publishers, and Settlement views. The state refresh journals externally observed claims, the lane chart shows the admission sequence once, and batch claim timing is separate from per-payout timing. `/docs` includes runnable 402 and paid-crawl curl examples and labels custom Commonware signing as an integration requirement.
- Checks: `node --check` on all three embedded scripts; `node --test scripts/dashboard.test.mjs` (5 passed); `cargo fmt --all --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test -p payments-engine -p payments-gateway` (64 passed); and `git diff --check`. Local headless Chrome verified all five animated stages, reduced motion, the real crawl’s first two stages, the receipt deep link, four tabs, invalid-hash fallback, and docs. Screenshots and local checks: `/home/ubuntu/.devin-files/m11-paygent/`. Temporary processes stopped.
- Limits: public crawls spend the configured crawler budget; no rate limiter added per owner direction. No external publisher was attached and no live settlement verification or deployment was performed. Next: review the feature branch before promotion, then configure one consenting publisher origin and rehearse the presenter-led close and claim.
- PR #49 follow-up: replaced the editorial design with a white, cobalt-and-sky interface and a horizontal five-node animated pipeline. The public widget selects a crawler that can afford the chosen publisher, public requests no longer hold the operator swarm lock, stale claim lookups run up to eight at a time, and upstream 404/503 delivery errors preserve verified payment receipts. Added a [technical architecture guide](docs/technical-architecture.md).
- Follow-up checks: embedded `node --check` (three pages), `node --test scripts/dashboard.test.mjs` (6 passed), `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test -p payments-gateway` (42 passed), and `git diff --check`. Local Chrome verified the animated stages, reduced motion, crawl and receipt deep link, four tabs, invalid-hash fallback, docs, and a two-crawl simulated close; temporary processes stopped. Screenshots and the 31-second walkthrough are in `/home/ubuntu/.devin-files/m11-paygent-white/`.
- Explorer follow-up: the three pages use one link helper for Hedera accounts, contracts, transactions, and HCS topics. Committed roots link to the transaction that recorded them; DA hashes link to `/api/da/by-hash/{hash}`. Mock and unconfigured local chains do not send identifiers to HashScan.
- Explorer checks: `node --check` covered the three embedded scripts and `explorer.js`; `node --test scripts/dashboard.test.mjs` reported 7 passed; `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `git diff --check` exited 0; `cargo test -p payments-gateway` reported 42 passed. Chrome checked the rendered explorer URLs with a Hedera-mode fixture and used the actual local gateway for a no-token crawl, receipt trace, threshold-verified mock close, DA-by-hash HTTP 200, and individual publisher claim. The refreshed 48-second walkthrough is in the same artifact directory. No Railway change or Hedera transaction; next, verify explorer destinations against the deployed gateway after promotion approval.

### Milestone 12 — Public crawl hardening

- Anonymous built-in crawls are capped at 30 requests/min per client, 60/min globally, and 20,000 settlement units in a rolling day. A journal-derived reserve protects half of each agent’s budget and its reconstructed funded EVM escrow; the landing page skips agents at that reserve. A configured operator token bypasses the public-only limits. The rolling windows are per process; public access still needs operator provisioning once the public lifetime allowance is spent.
- Built-in crawls and operator swarms share each agent’s mutex from signing to durable admission. Publisher delivery runs after the mutex is released. The built-in path uses the same quote, admission, and delivery logic in process; external clients still use the HTTP 402 retry.
- Verification: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, embedded landing `node --check`, and `git diff --check` exited 0; `cargo test -p payments-gateway` reported 45 passed; `node --test scripts/dashboard.test.mjs` reported 7 passed. Integration tests covered both request limits, the spend cap and reserve, token bypass, and 24 overlapping same-agent requests with exact cumulative spend. The slow-origin regression verified that a same-agent swarm can proceed after admission. No live deployment or Hedera transaction. Next: re-review, confirm whether the deployment ingress can safely supply per-client IPs, and promote separately.

## Current Follow-up: queue sampling and Phase 4 report

The open-loop queue-sampling fix is committed as `d4545f0eb0a2fe122b614f652d7c77fe6746735d`. The operator-report update is stacked on this change and contains the report, evidence, policy and claims-index updates.

Verification recorded for the open-loop queue-sampling fix:

```sh
cargo fmt --all --check  # passed
cargo clippy --workspace --all-targets -- -D warnings  # passed
cargo test -p payments-bench  # 32 passed, 0 failed
cargo run --release -p payments-bench --bin engine -- bench/engine-smoke.toml /tmp/engine-smoke-qdue  # 4/4 records valid
```

The smoke wrote three closed-loop records (L=2/V=1, L=2/V=0, L=1/V=0), each with 9,897 accepted payments, and one open-loop record (L=1/V=0) with 792 accepted. The operator-report update used only the existing records and the analysis script; no benchmark experiment was run.

Analysis and evidence checks:

```sh
python3 scripts/analyze_operator.py results/linux-smoke/operator results/linux-smoke/operator/analysis  # passed; wrote 144 claims rows
git diff --exit-code -- results/linux-smoke/operator/analysis/summary.json  # passed; byte-identical
git diff --exit-code -- results/linux-smoke/operator/analysis/e10-validators.png results/linux-smoke/operator/analysis/e2-scaling.png results/linux-smoke/operator/analysis/e3-p99.png results/linux-smoke/operator/analysis/e4-p99.png results/linux-smoke/operator/analysis/e4r-shuffled.png results/linux-smoke/operator/analysis/e5-hot-payer.png results/linux-smoke/operator/analysis/e9-profile.png  # passed; all 7 figures regenerated byte-identically
```

The report's 6 figure links and claims link resolve; every claims row uses the existing header and its scenario/config/raw-record paths resolve. The first claims-index generation attempt found a stale variable reference, which was fixed before the successful regeneration. `git diff --check` passed.

Risks: the queue-slope OLS standard error does not account for autocorrelation between adjacent samples; the report also records that no E3/E4/E4r verdict depended only on the queue criteria. No reruns are needed.

Recommended next increment: owner review, then an owner decision between E7 and settlement sharding.

## Previous Increment (operator Phase 4, E4 rerun instrumentation)

Status at the time (the run and analysis followed; see "E4 rerun execution" below): implementation and local verification complete on
`devin/operator-e4-rerun`. The predictions file was copied byte-for-byte from
`/home/ubuntu/drafts/e4r-predictions.md` (SHA-256
`66cf76d1bee61fc2da1148b8879f07aa1e220015b697776a1f8bdff2beb6fd43`) and
committed alone as `12b9049`.

Scope: instrument per-lane deferred-credit wait and per-epoch lane handoff /
credits-publication times; export these to engine records with the epoch arrays
JSONL-only; add opt-in seeded shuffling of flattened `(run, rate)` points;
create and validate the E4r L4/L6 configs. The L6 grid includes 42,000/s.
No E4r experiment was run.

Assumptions: a single `Instant` is created in the engine and copied to lane and
settlement threads; handoff times include each lane's terminal handoff; credit
timestamps are indexed by sequential epoch; `shuffle_rates` defaults to false
so existing configs retain their old order and `order_index` behavior.

Verification commands and results:

```sh
cargo fmt --all --check  # passed
cargo clippy --workspace --all-targets -- -D warnings  # passed
cargo test -p payments-engine -p payments-bench -- --test-threads=1  # 49 passed: 28 bench, 21 engine
cargo run --release -p payments-bench --bin engine -- bench/engine-smoke.toml /tmp/e4r-engine-smoke  # 4/4 valid
```

The smoke record had `lane_backpressure_wait_seconds=[0.0, 0.004322588]`;
truncated `epoch_handoff_ms` was
`[[12.245892, 25.203189, 38.307311, 50.857288],
[13.742596, 25.440976, 36.691655, 48.721622]]`; truncated
`epoch_credits_ms` was
`[15.837915, 27.330782, 40.33156, 52.79081, 65.556302, 79.419471,
92.337626, 105.308227]`. CSV contained the lane wait field and omitted both
epoch arrays. These smoke values are correctness evidence, not
performance measurements.

Deviation: the first format check required `cargo fmt --all`; the first clippy
attempt flagged the new output-writer test being placed before later items.
The test was moved after the writer helpers, then final fmt, clippy, package
tests, and smoke checks passed. No E4r rate run, analysis, or raw-result edit
was performed.

Recommended next increment: owner review, then an explicitly authorized E4r
run and analysis on the shared Linux VM.

## Previous Increment (operator Phase 4, PR 9 implementation)

**Operator Phase 4, PR 9: hot-payer workload and E5 metrics**

Status: Implementation and local verification complete on `devin/operator-pr9-hot-payer`; implementation commit `437eebb`. The six owner-authored E5 scenario/config files were committed unchanged as `7ca6a1a`.

Scope: add `Workload::HotPayer` with matching validation and deterministic generation, test hot-payer ledger/replay invariants and share, expose per-lane submission counts and processing time in `EngineReport` and engine records, and validate the three E5 configs. Existing workloads must retain byte-identical traces. No E5 engine experiment is authorized in this increment.

Assumptions: `hot_share_ppm` selects the hot-payer branch, while uniform fallback may also select a hot payer; the 100K share test uses one hot payer among 10,000 accounts so that fallback contribution is negligible. Lane busy time measures submission processing and excludes lane-queue receive and credit-delivery waits.

Verification commands and results:

```sh
cargo fmt --all --check  # passed
cargo clippy --workspace --all-targets -- -D warnings  # passed
cargo test --workspace -- --test-threads=1  # passed: 105 tests, 0 failed on final run
cargo run --release -p payments-core --bin smoke -- scenarios/smoke.toml  # 96 accepted, 4 rejected; invariants passed
cargo run --release -p payments-core --bin smoke -- scenarios/m0-uniform-10k.toml  # 9,908 accepted, 92 rejected; invariants passed
cargo run --release -p payments-core --bin replay -- scenarios/m0-uniform-10k.toml --batch-size 100  # all 3 strategies matched
cargo run --release -p payments-core --bin replay -- scenarios/m0-repeated-pairs-10k.toml --batch-size 100  # all 3 strategies matched
cargo run --release -p payments-bench --bin finite -- bench/smoke.toml /tmp/pr9-finite-smoke  # 3/3 records valid
cargo run --release -p payments-bench --bin engine -- bench/engine-smoke.toml /tmp/pr9-engine-smoke  # 4/4 records valid
cargo run --release -p payments-core --bin smoke -- scenarios/e5-hot-payer-50-400k-deferred.toml  # 396,018 accepted, 3,982 rejected; invariants passed
python3 scripts/build_report.py results/linux-smoke /tmp/pr9-report-out  # 574 claims written
```

The release finite and engine smokes ran on the shared Linux VM (8 logical
CPUs, 31.3 GiB RAM) after commit `437eebb` with a clean worktree. The engine
smoke per-lane submissions were: closed L=2/V=1 `[4972, 5028]`, closed
L=2/V=0 `[4972, 5028]`, open L=1/V=0 `[800]`, and closed L=1/V=0 `[10000]`.
For the first record, `lane_busy_seconds` was `[0.265989796, 0.249854058]`,
`lane_busy_fraction` was `[0.9628067806495054, 0.9044000365156669]`, and
`wall_seconds` was `0.27626498`; all three fields were present in CSV.
These are bounded correctness smokes, not performance claims. The 400K E5
scenario was run only through the core ledger smoke, not the engine.

The first workspace run exposed the zero-payment replay property failure; the
same minimized case was reproduced on `origin/main` at `09c3506`, so it
predates PR 9. The generated Proptest regression file was removed rather than
committed. A subsequent workspace run hit the timing-sensitive saturation
test once; it passed in isolation and in the final full-workspace run (105
tests passed). No test was changed to suppress either failure.

Recommended next increment: owner review of the completed PR 9 E5 experiment
and analysis.

### PR 9 E5 run and analysis

Status: Complete on `devin/operator-pr9-hot-payer`. The E5-50 cap is 120 s,
the existing engine validation maximum; no harness bound or measurement
window changed. The 10% and 25% runs were recorded at `5cfcb23`; E5-50 ran
cleanly at `534a0b1`. Raw records are in commit `61aabde`.

Commands (run serially on the shared Linux cloud VM, Intel Xeon, 8 logical
CPUs, 31 GiB RAM; logs are under `/home/ubuntu/pr9-logs/`):

```sh
cargo run --release -p payments-bench --bin engine -- bench/e5-hot-payer-10.toml results/linux-smoke/operator/e5-hot-payer-10  # 15/15 valid; 1,024.21 s command wall
cargo run --release -p payments-bench --bin engine -- bench/e5-hot-payer-25.toml results/linux-smoke/operator/e5-hot-payer-25  # 15/15 valid; 1,339.05 s command wall
cargo run --release -p payments-bench --bin engine -- bench/e5-hot-payer-50.toml results/linux-smoke/operator/e5-hot-payer-50  # 15/15 valid; 2,270.82 s command wall
python3 scripts/analyze_operator.py results/linux-smoke/operator results/linux-smoke/operator/analysis  # wrote summary.json and E5 figure
```

All 45 records are valid, `dirty_worktree=false`, have no limit reason, and
match balances and decisions. Per-record `wall_seconds` min/median/max and
maximum `peak_rss_bytes`:

| Share | `wall_seconds` min / median / max | Peak RSS |
|---|---|---:|
| E5-10 | 6.972605619 / 9.083050065 / 25.226502633 | 1,037,316,096 bytes |
| E5-25 | 17.068231436 / 19.201108434 / 39.534270383 | 979,464,192 bytes |
| E5-50 | 47.504256174 / 49.660895399 / 59.315412790 | 875,245,568 bytes |

The E5-50 watchdog also observed peak process-group RSS of 875,245,568 bytes
and zero swap growth. No raw result file exceeded 20 MiB. The analysis script
was copied unchanged from `/home/ubuntu/pr7-e4/analyze_operator_pr9.py`;
`summary.json` reports `"E5": { "confirmed": false, ... }`.

Deviation: the original 60 s E5-50 attempt stopped at
`warmup 0 hit limit: time_limit` (log
`/home/ubuntu/pr9-logs/e5-hot-payer-50-60s.log`). A temporary 300 s config was
rejected before execution because the engine validation maximum is 120 s; no
harness change was made. The owner then authorized 120 s, and the run above
passed. Initial E5-10/25 runs had dirty metadata because their result
directories were untracked; they were replaced by the clean runs above and
their logs retained with the `-unclean` suffix. The local result exclusions
were removed before staging the raw records.

### Operator Phase 3, PR 8: write-up

Status: Complete, merged with PR 7 (#29) as PR #30.

Scope: `docs/operator-report.md`, the class-facing summary of PR 7 findings E1–E4 and E8–E10 with figures, a predictions scorecard, trade-offs, caveats, and status-report material. Every number is copied from `results/linux-smoke/operator/analysis/summary.json` or the PR 7 results notes. Existing reports (`docs/report.md`, `docs/class-report.md`, `docs/protocol-comparison.md`, `docs/review.md`) are untouched.

Verification: every figure link in the report resolves to a file under `results/linux-smoke/operator/analysis/`; `git diff --check` passed.

### Operator Phase 3, PR 7: experiments

Status: Complete, merged as PR #29.

Scope: predictions committed first (`docs/evidence/operator/pr7-predictions.md`, commits `112daea` and `3d840de`, before any run), then E1, E2, E3, E4, E9, E10 runs and the E8 projection, one analysis script, figures and one results note per experiment (`docs/evidence/operator/e*.md`). Harness additions: saturation `fixed_rates`, perf FIFO control around the closed-loop timed region (`scripts/profile_engine.sh`), engine-only 120 s run cap. No existing report, record or figure was rewritten.

Commands (shared Linux cloud VM, Intel Xeon, 8 logical CPUs, 31.3 GiB RAM, `rustc 1.95.0`), run one at a time from clean commits `09c6f88` (E1–E3, E9, E10) and `e13bc2e` (E4):

```sh
cargo run --release -p payments-bench --bin finite -- bench/e1-baseline.toml results/linux-smoke/operator/e1-baseline  # 40/40 valid
cargo run --release -p payments-bench --bin engine -- bench/e2-scaling-uniform.toml results/linux-smoke/operator/e2-scaling-uniform  # 20/20 valid
cargo run --release -p payments-bench --bin engine -- bench/e2-scaling-repeated-pairs.toml results/linux-smoke/operator/e2-scaling-repeated-pairs  # 20/20 valid
cargo run --release -p payments-bench --bin saturation -- bench/e3-inline-close.toml results/linux-smoke/operator/e3-inline-close  # 20 points, all correct, 0 sustainable
cargo run --release -p payments-bench --bin engine -- bench/e3-engine.toml results/linux-smoke/operator/e3-engine  # 40/40 valid
cargo run --release -p payments-bench --bin engine -- bench/e10-validators.toml results/linux-smoke/operator/e10-validators  # 15/15 valid
scripts/profile_engine.sh bench/e9-profile-L1.toml results/linux-smoke/operator/e9-profile-L1  # 1/1 valid
scripts/profile_engine.sh bench/e9-profile-L4.toml results/linux-smoke/operator/e9-profile-L4  # 1/1 valid
cargo run --release -p payments-bench --bin engine -- bench/e4-latency-L4.toml results/linux-smoke/operator/e4-latency-L4  # 30/30 valid, peak RSS 3.60 GiB
cargo run --release -p payments-bench --bin engine -- bench/e4-latency-L6.toml results/linux-smoke/operator/e4-latency-L6  # 30/30 valid, peak RSS 5.34 GiB
python3 scripts/analyze_operator.py results/linux-smoke/operator results/linux-smoke/operator/analysis  # gate: every figure and summary.json from raw records
```

Results (medians; closed-loop rates are finite-trace completion, not sustainable):

| # | Verdict | Key numbers |
|---|---|---|
| E1 | Close to prediction | Old adapter operator-only 20,980/s uniform, 21,927/s repeated pairs; with validator 12,547/s and 20,385/s |
| E2 | (a) refuted, (b) and (c) confirmed | Uniform 18,336 → 37,344 → 70,692 → 105,427/s at L = 1, 2, 4, 6 (3.86× at L=4); repeated pairs 3.55× at L=4; L=1 is 0.87× E1; p99 L4/L1 1.10× |
| E3 | Confirmed at 2,000–8,000/s, refuted at 12,000/s | Inline close p99 32–34 ms; engine 0.3–2.4 ms up to 8,000/s, ~70 ms at 12,000/s |
| E4 | Confirmed | Highest sustainable grid rate 42,000/s at L=4, 31,000/s at L=6; failures follow settlement backpressure |
| E9 | Confirmed | Signature work 86.2% (L=1) and 90.7% (L=4); largest shared symbol `malloc` 0.32% |
| E10 | Confirmed by the test; only (4, 2) is validator-limited | (4, 2): 72,976/s approval, 58,562/s through the final close, 70 closes backlog |
| E8 | Projection | ≈ 57 lane cores, or ≈ 97 cores of total process CPU, for 1M approvals/s |

Deviations: 400,000-payment traces instead of 1M, to fit the harness time limit (recorded before any run); the engine run cap raised to 120 s for E4, because deferred validation runs inside shutdown (E4 L4's first attempt stopped in warmup at 60 s with no records); E4 rates ran in ascending order within each repetition; the old adapter uses `Immediate` while the engine uses `DeferredTwoEpochs` (identical decisions on every compared trace).

Risks: shared VM noise (E3 at 12,000/s, E4's non-monotonic L=4 curve); single profile per lane count; the causes of E2a's 13% gap and of E4's 35,000/s failures are unmeasured; settlement is a single thread and is the next bottleneck.

Recommended next increment at the time: Operator Phase 3, PR 8: `docs/operator-report.md` and status-report material.

## Previous Increment (operator Phase 2, PR 5)

**Settlement thread and validator stage**

Status: Complete; PR #26 (unmerged).

- The settlement thread sorts handoffs by account, validates lane outbox
  totals against handoff totals, assembles one close per epoch, stores it, and
  stages per-lane credits in unbounded channels and dispatches the close to
  the selected validator mode. Lanes do not wait for close validation;
  backpressure counts only a lane that finds prior-epoch credits unavailable
  at its `try_recv` boundary.
- Concurrent validator workers receive closes over an unbounded channel;
  deferred validation runs in epoch order at shutdown. Each Bajillion close
  carries its previous checkpoint so validation is independent.
- `Authorizer::handoff_credit_total` is a required inferred API addition:
  because generic handoffs are opaque, the engine needs an authorizer-provided
  total to compare with accepted outbox credits.
- `EngineReport.valid` is false when any close is invalid, settlement credit
  accounting mismatches, or `faults > 0`.
- On shutdown, terminal handoffs with activity produce a final close through
  the same close-store and validator path; idle terminal reports add no close.
- PR 4 lane-count parity and Immediate adapter parity remain the regression
  gates; `Scenario::validate` and earlier reports are unchanged.

Verification on the shared Linux cloud VM (Intel Xeon, 8 logical CPUs,
31.3 GiB RAM), `rustc 1.95.0 (59807616e 2026-04-14)`:

```sh
cargo test -p payments-engine -p payments-commonware  # 20 engine; 8 commonware unit + 3 integration passed
cargo fmt --all --check  # passed
cargo clippy --workspace --all-targets -- -D warnings  # passed
cargo test --workspace  # 81 passed, 0 failed on prior PR5 state; saturation passed
cargo run --release -p payments-core --bin smoke -- scenarios/smoke.toml  # passed; all invariants true
cargo run --release -p payments-core --bin smoke -- scenarios/m0-uniform-10k.toml  # passed; all invariants true
cargo run --release -p payments-core --bin replay -- scenarios/m0-uniform-10k.toml --batch-size 100  # all 3 strategies matched
cargo run --release -p payments-core --bin replay -- scenarios/m0-repeated-pairs-10k.toml --batch-size 100  # all 3 strategies matched
cargo run --release -p payments-bench --bin finite -- bench/smoke.toml /home/ubuntu/pr5-smoke  # 3 records, all valid
cargo run --release -p payments-bench --bin finite -- bench/m3-smoke.toml /home/ubuntu/pr5-m3-smoke  # 8 records, all valid
git diff --check  # passed
```

The PR 5 shutdown follow-up added `shutdown_with_closes()` to return closes not
already retrieved by `take_close()`, while preserving `shutdown()` as a
report-only wrapper. Active terminal handoffs produce a close byte-identical
to an explicit `end_epoch(0)` plus `take_close(0)` run; an idle terminal
report creates no close. The regression also asserts that prior retrieval does
not prevent deferred validation. Follow-up verification on the shared Linux
cloud VM: `cargo test -p payments-engine -p payments-commonware` passed (20
engine tests, 8 commonware unit tests, 3 integration tests); `cargo fmt --all
--check`, `cargo clippy --workspace --all-targets -- -D warnings`, and
`git diff --check` passed.

The finite smoke output was directed to persistent, PR-specific directories:
the prescribed `/tmp/payments-smoke` directory already existed, so it was not
overwritten. The first engine run found that normal settlement produced
backpressure events because credits were staged only after a lane pickup;
settlement now stages credits as soon as reports complete, and both normal and
blocked-settlement tests pass. `cargo clippy` also prompted grouping settlement
inputs in a context struct. Full parity data, validator outcomes, finite smoke
validity, and the inferred handoff-total API choice are in
`docs/evidence/operator/pr5-settlement.md`. No Commonware API conflict was
found; no new external package version or `unsafe` was added. At the PR 5
gate, the recommended next increment was Operator Phase 2, PR 6.

## Previous Increment (operator Phase 2, PR 4)

**Sender-owned lanes**

Status: Complete; PR #25 (unmerged).

Scope: add `payments-engine` with bounded sender lanes, per-lane admission and
authorizer state, the shared Bajillion approval path, and deferred-credit
handoff. Preserve the check order through core `AdmissionState` and
`BalanceBook`; keep `Scenario::validate` unchanged and reject an initial total
supply above `u64::MAX` in `Engine::new`. `Immediate` is supported only with
one lane. Evidence: `docs/evidence/operator/pr4-lanes.md`.

- The prior credits thread routed accepted deferred credits at the beginning
  of epoch `e+2`; PR 5 replaced it with settlement.
- `Scenario::validate` was unchanged. Out-of-range payers route to lane 0 and
  are rejected as malformed without indexing account state.
- The PR 4 gate covered lane counts 1, 2, 4, 6, and 8 on uniform,
  repeated-pairs, hot-recipient, and tight-balance scenarios.

PR #25 reviewer follow-up: the engine and legacy adapter bind signed request
fields to the submitted payer/payee/amount before sequence or balance checks.
Commonware `Amounts` supports the required exact-one-entry check through
`len()` and `iter()`. The implementation uses the `Client` public account-key
list; no new external dependency was needed. Both paths now prepare admission
before countersigning and commit balances/sequence only on success; a
post-prepare authorizer rejection leaves them unchanged and counts as a fault.
Verification: `cargo test -p payments-engine -p payments-commonware` passed
(10 engine unit, 8 commonware unit, 3 commonware integration tests);
`cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D
warnings` passed.

## Previous Increment (operator Phase 1, PR 3)

**Client crate and shared approval logic**

Status: Complete; PR #24 (unmerged).

Scope: add `crates/payments-client` for sender key derivation, request
preparation, acceptance recording, and epoch rollover; extract request
verification, admission, and countersigning into
`crates/payments-commonware/src/approval.rs`; and keep the adapter's results
unchanged. Evidence: `docs/evidence/operator/pr3-client.md`.

- `BajillionPartial::new` delegates request preparation and sender-state
  tracking to `Client`; rejected payments do not advance that sender's state.
- `Client::roll_epoch` retains the adapter's active-senders-only
  previous-root behavior, including the empty-root fallback for inactive
  senders.
- The pre-refactor golden guard covers smoke, uniform 10K, repeated-pairs 10K,
  and hot-recipient 10K at batch sizes 100 and 1000.
- Shared protocol constants live in `payments-client`; this placement is an
  implementation inference, not owner-approved.

## Previous Increment (operator Phase 1, PR 2)

**Deterministic spend rule**

Status: Complete; owner said it looks good; PR #23 (unmerged).

Scope: scenario-shared `Immediate` and `DeferredTwoEpochs` spend rules for the
reference ledger and generator, preserving all original Immediate outputs.
Evidence: `docs/evidence/operator/pr2-spend-rule.md`.

- Release smoke JSON was byte-identical to the pre-change baseline for all 11
  original scenarios.
- `DeferredTwoEpochs` locks credits until the first operation in epoch `e+2`;
  `epoch_length = 1000` for the report scenarios was inferred, not
  owner-approved.
- Existing strategies reject deferred scenarios until the operator engine is
  available; no strategy decision logic changed.
- Verification: 34 `payments-core` tests passed; formatting and clippy passed.
  The workspace run hit the known timing-sensitive saturation test, whose
  focused rerun passed. Full values and commands remain in the evidence file.

## Previous Increment (operator Phase 1, PR 1)

**Commonware API feasibility probe**

Status: Complete, approved by owner; PR #22 (unmerged).

Scope: answer Open Questions 1-3 in `docs/designs/bajillion-operator-engine.md`
against `commonware-clearing =2026.11.0`. Evidence: `crates/payments-commonware/tests/api_probe.rs`
and `docs/evidence/operator/pr1-api-probe.md`.

- Q1: YES. The listed owned protocol types are `Send + Sync + 'static`;
  `Verified<'a, ..>` is `Send` but borrows its request. Requests can be moved to
  sender-owned lanes and verified/admitted in the lane.
- Q2: YES, as an aggregated receiver amount per request. Repeated payments to
  one receiver become one `k * amount` entry; per-payment identity is not
  retained. E7 remains feasible with that caveat.
- Q3: posts are immediately final; a challenge halts without reverting posts.
  This is crate documentation evidence, not an executable ledger test.
- Decision: GO for sender-owned lanes; no fallback was needed.

Verification: the focused probe passed (3 tests), formatting and clippy passed,
and the workspace suite passed on its third run after two timing-sensitive
saturation failures. Deviations: Q3 is documentation-only; the probe is an
integration-test file, not a binary. Risks: `commonware-clearing` is ALPHA,
`Verified` is request-borrowed, and batch aggregation loses per-payment
identity.

## Previous Increment (benchmark scope)

**Scope change: Linux VM results are the study's results (owner decision, 2026-11-29)**

Status: Complete, merged as PR #20 on 2026-12-01.

The owner dropped the requirement that headline measurements come from the Apple M4: "no need to run on m4, linux or whatever env you ran is good enough". Changed: the design (dated note plus the four superseded statements), `AGENTS.md`, `README.md`, the PR template, the reports' status lines and two figure titles. Not changed: any measurement, FR6, FR14, the comparison-layer labels or the safety budget. The directory name `results/linux-smoke` is kept to avoid rewriting every claim-map path. The owner decision of 2026-12-01 supersedes the earlier optional-rerun language: the study runs only on the Linux cloud-agent VM.

What the change does not fix: no sustainable rate passes FR6; saturation runs show stalls from the shared VM; comparisons use five repetitions, not the ten FR14 targets; `bajillion-partial` and `gateway-model` are not like for like with the baselines. Earlier M4-rerun recommendations below are historical and no longer apply.

Commands and results: `python3 scripts/plot_class.py results/linux-smoke report/linux-smoke/class` (5 figures); `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (50 passed, 0 failed), the bounded `finite` smoke run (3 records) and `git diff --check`, all passing. A follow-up after PR #20 fixed the report's remaining "smoke results" label, kept optional M4 reruns out of `results/linux-smoke`, and added the shared host and CPU count to two class chart titles.

Recommended next increment: owner decision on the FR6 queue rule.

## Previous Increment (missing runs)

**Missing runs: hot-recipient workload and saturation of the non-baseline strategies (requested by the owner; not a plan stage)**

Status: Complete, merged.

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
- **Parallel close verification:** in progress in a separate PR by another session. Viable in principle, since the validator's per-row signature checks are independent; the current study policy is Linux cloud-agent VM only.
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

Recommended next increment: owner review of the FR6 queue rule and its evidence under the Linux-only study policy.

## Previous Increment (review corrections)

**Review corrections (requested by the owner's reviewer; not a plan stage)**

Status: Complete, merged.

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

Recommended next increment: owner review of the FR6 queue rule under the Linux-only study policy.

## Previous Increment (Stage 08)

**Stage 08: measured cross-protocol comparison (requested after the class report; not in the original plan)**

Status: Complete, merged.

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
- `AGENTS.md`: the 16-worker legacy harness is allowed on the Linux VM only; the study is Linux-VM-only under the 2026-12-01 owner decision.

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

Recommended next increment: owner review of the protocol comparison; the study runs only on the Linux cloud-agent VM.

## Earlier Increment

**Review and class report (requested after Stage 07; not a stage in the implementation plan)**

Status: Complete, merged.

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
- Stage 03 ran on a Linux cloud agent. Its timings were recorded as smoke evidence under the earlier policy; the 2026-12-01 owner decision keeps the study Linux-VM-only.
- Stage 03 memory mode has no receipt construction or durable commit, so those FR5 stages are not recorded. Submit time covers signature check, admission checks and admission as one interval.
- The first `m1-repeated-pairs-100k` run rejected 80% of payments because the 100 payers drained their 10,000-unit balances. The repeated-pair M1 scenarios now start at 10,000,000 units; the bad results were discarded before commit.
- The swap-growth stop was added after the committed result runs. It does not touch the measured loop, and the records carry the commit they ran at (`86ce4c3` and its results-only successor).
- The watchdog does not watch disk, because the harness writes only its result files (under 1 MB).
- Stage 04 ran on a Linux cloud agent. Its rates were recorded as smoke evidence under the earlier policy; the 2026-12-01 owner decision keeps the study Linux-VM-only.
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
  - Started before the operator report existed, at the user's request to implement every stage; the plan says to start it once the report is viable.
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
- Saturation p99 on a shared VM is sensitive to host stalls: at 90% load a stall takes about nine times its length to drain. Treat isolated failures as host-noise-sensitive; all study results remain on the Linux cloud-agent VM under the 2026-12-01 owner decision.
- Only the uniform arrival process is tested. Bursty arrivals would lower the sustainable rate for every strategy.
- `bajillion-partial` omits the QMDB settle and apply steps and certificates, so its numbers understate a full validator and must not be read as Bajillion's performance.
- `commonware-clearing` is ALPHA; the adapter is pinned to `=2026.11.0` and may not compile against later releases.
- Batch verification is not bit-for-bit `verify_strict`: a crafted signature with small-order components could pass a group check and fail a strict check. Honest signatures and the generator's forgeries behave identically. Do not enable grouping where strict rejection of such encodings matters.
- With grouped verification a group containing one bad signature is verified twice, so an attacker who can inject bad signatures removes the gain.
- Grouping was measured on a closed loop. Under open-loop arrival a group also waits to fill, which adds latency at low load unless a timeout is added.

## Operator PR 7: fixed-rate saturation and profiling tooling

- Added `fixed_rates` to saturation configs. The default empty list keeps the existing screening and bisection path; fixed rates preserve calibration, size the stream from the maximum configured rate and confirmed duration, skip screening/bisection, and run the configured rates in the same shuffled order as the search path. `bench/e3-inline-close.toml` validates with the saturation loader.
- Added opt-in measured closed-loop perf FIFO control and `scripts/profile_engine.sh`. Perf sampling starts immediately before submission and stops after engine shutdown. The script checks perf capabilities, saves/restores both sysctls, and writes reports under the requested output directory while keeping `perf.data` under `/home/ubuntu/perf-data`.
- Config-validation tests passed for `bench/e1-baseline.toml` with the finite loader; `bench/e3-inline-close.toml` with the saturation loader; and `bench/e2-scaling-repeated-pairs.toml`, `bench/e2-scaling-uniform.toml`, `bench/e3-engine.toml`, `bench/e9-profile-L1.toml`, `bench/e9-profile-L4.toml`, and `bench/e10-validators.toml` with the engine loader. The associated configured scenarios also loaded. Finite validation enforces `0 < max_run_seconds <= 60`; E1 uses 60 seconds.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` passed. The default parallel `cargo test -p payments-bench` command failed twice in the timing-sensitive `saturation::tests::a_light_load_is_sustainable_and_an_overload_is_not` test: queue-slope confidence bounds exceeded the configured tolerance. The test passed in isolation, and `cargo test -p payments-bench -- --test-threads=1` passed all 26 tests.
- `cargo run --release -p payments-bench --bin saturation -- bench/m1b-smoke.toml /tmp/pr7-sat-smoke` completed and wrote 32 points. `cargo run --release -p payments-bench --bin engine -- bench/engine-smoke.toml /tmp/pr7-engine-smoke` wrote four valid records (closed L=2/V=1: 9,897 accepted; closed L=2/V=0: 9,897; open L=1/V=0: 792; closed L=1/V=0: 9,897).
- Immediate/deferred `smoke` comparisons on the 400K uniform scenario both accepted 395,985 and rejected 4,015 (duplicate 1,339; out-of-order 1,338; insufficient funds 1,338). On the 400K repeated-pairs scenario both accepted 395,978 and rejected 4,022 (duplicate 1,341; out-of-order 1,341; insufficient funds 1,340). Each pair had matching final hashes and passing invariants.
- Perf is version 6.8.12 and supports `--control` and `-D -1`. The first FIFO smoke exposed a NUL-prefixed `\0ack` response on disable; the acknowledgement parser now accepts NUL padding. The rerun succeeded with one valid engine record and non-empty reports: `/tmp/pr7-profile-smoke/perf-symbols.txt` (29,358 bytes) and `/tmp/pr7-profile-smoke/perf-dso.txt` (447 bytes). Raw data: `/home/ubuntu/perf-data/pr7-profile-engine-smoke.data`. Sysctls were restored to `kernel.perf_event_paranoid=4` and `kernel.kptr_restrict=1`.
- 400K closed L=1 deferred-uniform timing check (`target/release/engine /tmp/pr7-e9-L1-uniform.toml /home/ubuntu/pr7-l1-run`, no timeout): valid, 395,985 accepted, `wall_seconds` 22.76, `settled_elapsed_seconds` (the value checked against the 60 s limit) 37.26, peak RSS 0.95 GiB. Request preparation before timing took about 70 s of the 1 min 49 s process. The 60 s bound has about 23 s margin at the slowest engine configuration.
- At the initial PR 7 validation gate, no E1–E10 experiment configuration had been run. The bounded smoke checks above and the one guarded L=1 timing attempt were the only scenario runs.
- E4 L4 stopped at `warmup 0 hit limit: time_limit` after 608.79 s with no records. Open-loop `execution_seconds` includes `worker.join()`, so deferred epoch-ordered validation of the whole offered trace runs inside shutdown: 63,000/s × 25 s is 1.575M payments (about 1,575 closes), requiring roughly 50 s at 30k rows/s beyond the measurement window. The fix raises only the engine harness run cap to 120 s; finite/saturation stay at 60 s, and measurement windows and memory/swap watchdogs are unchanged.

## E4 rerun execution

- Ran serially on the shared Linux VM (8 logical CPUs). Logs: `/home/ubuntu/pr9-logs/e4r-latency-L4.log` and `/home/ubuntu/pr9-logs/e4r-latency-L6.log`.
- L4 command: `cargo run --release -p payments-bench --bin engine -- bench/e4r-latency-L4.toml results/linux-smoke/operator/e4r-latency-L4`. Wall time 5,712.41 s; 30/30 valid; peak RSS 3,869,556,736 bytes; no limit reasons; swap growth 0 bytes.
- L6 command: `cargo run --release -p payments-bench --bin engine -- bench/e4r-latency-L6.toml results/linux-smoke/operator/e4r-latency-L6`. Wall time 9,156.10 s; 35/35 valid; peak RSS 5,756,039,168 bytes; no limit reasons; swap growth 0 bytes.
- All records carry commit `255110c9cb333e98bd7b874f05c25693219721f3` and `dirty_worktree=false`. Repetition 0 order (`order_index` → offered payments/s): L4 `0→49,000; 1→63,000; 2→42,000; 3→21,000; 4→35,000; 5→56,000`; L6 `0→94,000; 1→42,000; 2→63,000; 3→84,000; 4→52,000; 5→73,000; 6→31,000`.
- No point hit `time_limit`; no invalid records, RSS limit, swap limit, or crash occurred. Temporary local exclusions kept result paths out of worktree metadata during each run and were removed before staging. No analysis was generated.
- Risk: the raw E4r records have not yet been analyzed. Recommended next increment: owner-written analysis and review of these records, then the next owner-authorized operator increment.

## Recommended Next Increment

Owner analysis and review of the E4r raw records; then the next
owner-authorized operator increment.
- Analysis: `python3 scripts/analyze_operator.py results/linux-smoke/operator results/linux-smoke/operator/analysis` adds the `E4r` block and `e4r-shuffled.png`; all other `summary.json` blocks are unchanged. Results note: `docs/evidence/operator/e4r-latency.md`.
- Results: R1, R2, R3 and R5 confirmed; R4 refuted. Highest sustainable rate is 21,000/s at L=4 (PR 7's 42,000/s did not reproduce: 1/5) and 52,000/s at L=6 (42,000/s also 4/5; 31,000/s only 2/5). Low-rate failures are mostly a slow lane (skew p99 17–30 ms) with no credit waiting, the late lane varying; this is attributed by inference to per-thread stalls on the shared VM.
- Risks: the slow-lane cause is not measured; per-run VM steal time is not recorded. `docs/operator-report.md` E4 text (PR #31) still reflects PR 7's runs and needs an update once both PRs merge.
- Recommended next increment: owner review, then PR 10 (E6 and E7).

## Operator Phase 4, PR 10 (E6 only; E7 deferred by owner)

- Owner decision (2026-12-01): do only E6 now; E7 waits for the quota reset.
- No benchmark runs. Copied PR #16 (`f679d5c`) and PR #18 (`84cf890`) records to `results/linux-smoke/operator/e6-prior/`; added `e6()` to `scripts/analyze_operator.py`. Running `python3 scripts/analyze_operator.py results/linux-smoke/operator results/linux-smoke/operator/analysis` adds block `E6`; all other blocks are unchanged. Medians reproduce PR #16/#18's published values (31,371.99/s, 34,500.79/s, p99 392.52/229.19 µs).
- Result (`docs/evidence/operator/e6-prior-comparison.md`): uniform throughput through final close confirmed (2 lanes + 2 validators 36,500/s = 1.06× PR #18; 4 lanes + 2 validators 58,562/s = 1.70×). Repeated pairs not shown (deferred validation 54,960/s < PR #18 61,920/s). p99 not tested (metrics differ).
- Risks: separate, unpaired runs with different trace sizes, spend rules and thread counts.
- Recommended next increment: E7 (safety dial), after the owner's go-ahead.

## Console guided flow (dashboard UI only)

- Scope: `crates/payments-gateway/static/index.html` only. No Rust, contract, API or benchmark change. Not deployed.
- Console tab is now four ordered steps (crawl a page, payments wait in the open batch, settle on Hedera, publishers are paid). A crawl shows its amount, approval time, receipt and page preview inline with a link to trace it.
- Operator-only buttons are disabled with an "Operator only" note until a token is entered under a collapsed "Operator access" control; the token box no longer sits at the top of every tab. Contract and validator addresses moved under a collapsed "Contracts and validators" row.
- Receipts rows show amount, epoch and status. Publisher and settlement labels use plain wording; withdrawals show HBAR instead of `tb`; per-row Claim buttons in Settlement were removed (claim from Publishers or "Pay all claims"); withdrawals and omission challenges are under a collapsed Advanced section.
- Commands: `node --test scripts/dashboard.test.mjs` (7 pass); `cargo test -p payments-gateway`. Rendered against live `/api/state` through a local proxy; two public crawls (10 tinybars each) were made on the live Testnet gateway to check the inline result.
- Risk: close and claim buttons were checked only for the locked state, not exercised with a token.
- Step 3 also states the automatic close interval when `/api/state` reports `auto_close_secs` (added by the timed auto-close increment); without that field the text is unchanged.
||||||| parent of 395708d (feat(gateway): close and claim on a timer when BAJILLION_AUTO_CLOSE_SECS is set)

## Timed auto-close and auto-claim (gateway)

- Scope: `payments-gateway` only (`coordinator.rs`, `http.rs`, `main.rs`, `tests/gateway.rs`, README). No contract, engine, benchmark or UI change. Not deployed.
- `BAJILLION_AUTO_CLOSE_SECS` (optional, minimum 10) starts a timer. On each tick the gateway takes the admission fence, closes the open epoch if it has payments (an empty epoch is skipped and keeps its number), then batch-claims every committed epoch that still has unpaid publisher payouts. Unset keeps closes and claims manual. A halted escrow is skipped. `/api/state` reports `auto_close_secs`.
- Commands: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`. New test `auto_settle_closes_and_claims_paid_epochs_and_skips_empty_ones` uses the mock settlement adapter.
- Not verified: the timer against Hedera Testnet. Only the mock adapter was exercised.
- Risks: each non-empty interval costs the operator wallet one close and one claim transaction. A close or claim that keeps failing is retried every interval and is only logged. On first start it also claims any older committed epoch with unpaid payouts.
- Recommended next: set `BAJILLION_AUTO_CLOSE_SECS=60` on Railway after merge and confirm one timed close and claim on HashScan.

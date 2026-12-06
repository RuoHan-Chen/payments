# Hedera Pay-Per-Crawl Gateway

**Hackathon demo · `hedera-gateway` branch.** An AI crawler requests a paid page, receives an HTTP 402 challenge, and retries with a signed Bajillion payment. The gateway verifies it, journals the acceptance, and returns the page with a Commonware receipt and operator acknowledgement. One Merkle close settles a batch of paid crawls; publishers pull their payouts separately.

Open **`/`** for the Paygent product page and one-click paid crawl, **`/dashboard`** for the live console, or **`/docs`** for the x402 developer quickstart, local SDK install, and evidence endpoints. Trace any recent receipt through its lane, epoch close, and publisher claim. The latency chart uses measured gateway wall-clock timings, not benchmark results or standalone chain finality. Timing samples reset on restart; journal-backed counts and durable WAL sequences recover. Batch savings compare settled crawls with committed closes, excluding pending crawls and publisher claim transactions.

| Baseline vs. new work | What it includes |
| --- | --- |
| **Before the hackathon — `ab721604`** | Six-crate Rust benchmark workspace and local Commonware clearing experiments. The [operator report](docs/operator-report.md) measured **72,976 approvals/s** and **58,562 payments/s through final close** at 4 lanes / 2 validators. These are local benchmark numbers, not gateway, HTTP, or Hedera throughput. |
| **Built for the hackathon** | MIT [license](LICENSE); `Prepared::signed_request()`; [BajillionEscrow](contracts/src/BajillionEscrow.sol), [OperatorVerifier](contracts/src/OperatorVerifier.sol), and [IValidityVerifier](contracts/src/IValidityVerifier.sol); [gateway](crates/payments-gateway) with x402 v2 `batch-settlement` and the custom `bajillion-v1` binding, Commonware `Receipt::issue` / `Receipt::verify`, durable journal and idempotent retries, `EvmMerkleSettlement` with Hedera tinybar ↔ weibar conversion, and the zero-build-step Live Crawl Matrix dashboard. |

**Trust model.** The operator manages the pool. By default, it validates the close locally and authorizes the on-chain root. A receipt verifies cumulative acceptance, not that a payout has happened. The contract checks claims against the committed root. This uses the standard x402 v2 HTTP transport, **not** Hedera's official `exact` binding or a stock facilitator. Milestone 2 adds an optional independently ordered HCS audit log. HCS timestamps the published roots; it does not verify payment validity or authorize escrow payouts. See the [technical architecture](docs/technical-architecture.md) for the component diagram and lifecycle.

**Milestone 3: committee and omission challenges.** [CommitteeVerifier](contracts/src/CommitteeVerifier.sol) requires at least two of three configured validators to sign the exact close, binding the signature to the chain and escrow. Three workers independently run Commonware close checks and rebuild the manifest before signing; the gateway journals their evidence before settlement and reuses it on retry. In the demo they run in one process against the same journal, and the escrow owner can still replace the verifier. This demonstrates quorum enforcement, not independent administration or trustless settlement.

The dashboard's **Simulate Omission Challenge** uses a real paid receipt to verify an opening against a deliberately incorrect matrix. It does not submit a transaction or change the live epoch. The updated escrow supports a permanent halt by the owner or a committee attestation to a challenge hash, without blocking claims against existing roots. Solidity verifies the attestation, not the Commonware proof itself. The existing Testnet escrow supports swapping its verifier but predates the halt function; halting is exercised locally.

**Milestone 4: payer escrow and withdrawals.** Each agent maps to its own EVM payer address. The gateway caps new admissions using cached payer funding, less open-epoch spend and any pending soft withdrawal. A forced request blocks new admissions for that payer once observed. Each committee close binds the exact payer debits and cooperative withdrawals. A soft request moves funds into a separate pull claim when a paid epoch closes; if no paid epoch closes, the payer can use the forced exit instead. A payer can exit after the on-chain delay or immediately on halt. Finalized publisher and withdrawal claims stay available.

Set `forcedWithdrawDelay` long enough for detection, verification, and close finality. The gateway polls for forced requests every two seconds while the epoch has paid activity, including requests submitted directly on-chain, and attempts an immediate close if a payer with accrued spend requests an exit. It also checks a payer's current on-chain funding and pending exit before admitting their first payment in an epoch. If the close lands before execution, the payer withdraws only the unspent balance and the signer covers no shortfall. On halt, execution still returns the entire remaining payer escrow.

If the close misses the exit window, the payer can still exit unilaterally after the delay. The next verified close can recover by supplying the shortfall from the settlement signer, not from other payers' deposits. The native escrow refunds any excess to the close sender, so a deposit mined after the signer calculated the shortfall does not invalidate the close. The fallback prevents a permanent settlement freeze when the signer can fund the shortfall, but a missed window can still shift the cost to the signer. A forced request supersedes any cooperative withdrawal not yet reserved; finalized claims are unaffected.

**Milestone 5: independent validators and close data.** Each `payments-validator` process receives only its own ECDSA key and a pinned public clearing context (chain, escrow, operator public key, namespace and registry). It recomputes Commonware and payout roots against the previous settled matrix and verifies the debit allocation before signing. The gateway verifies the expected signer on each response and proceeds on two valid signatures. The in-process committee remains available as a separate local mode; it does not override a failed remote quorum.

Close bundles include both the signed close and its predecessor, registry and payout data, and the exact signed debit and cooperative withdrawal pairs. The DA hash is SHA-256 over the compact UTF-8 JSON encoding of the bundle's `body` with recursively sorted object keys (excluding the `da_hash` wrapper). Bundles live in `da/` alongside the journal and can be retrieved without a control header at `/api/da/{epoch}` or `/api/da/by-hash/{da_hash}`. When HCS is configured it anchors the hash along with the roots. HCS does not store the full bundle. This filesystem and HTTP demo does not ensure replicated availability; production validators need independently administered keys, RPC access and authenticated provisioning of the public context. The demo uses one host and its gateway's loopback bind is unchanged.

Validators only sign **real** omission evidence against an already committed matrix and claim root. The dashboard's simulation will not produce a halt authorization. For a settled omission, `POST /api/challenge/attest` accepts the epoch and base64 receipt and returns the proof hash and ABI-encoded quorum proof. Any caller can submit them to `haltWithChallenge` without an operator signature. The escrow still trusts the verifier, and the owner can replace it or halt in an emergency; Solidity does not verify the Commonware proof. Milestone 5 was not deployed on Testnet.

**Milestone 6: optional token escrow, paid upstreams, and client SDK.** Native HBAR is still the default (`BAJILLION_ASSET=0.0.0`, no token address). For token mode, deploy [BajillionTokenEscrow](contracts/src/BajillionTokenEscrow.sol) with the verifier, forced-exit delay and token EVM address. Set `BAJILLION_ESCROW` to that escrow, `BAJILLION_TOKEN_ADDRESS` to its token, and `BAJILLION_ASSET` to the same EVM address or corresponding HTS token ID. Use a fresh journal and distribute its public clearing context to the validators. The funder approves the escrow on the token contract, then calls `depositFor(payer, amount)` without sending HBAR. The quoted price, payouts and withdrawals use raw token base units (e.g. 1 USDC = 1,000,000 units); transaction fees still require native gas. Legacy API field names containing `tinybars` carry base units in token mode. The escrow requires exact-balance transfers, so fee-on-transfer and rebasing tokens are not supported. Local tests use a six-decimal ERC-20 mock; HTS association and live USDC behavior have not been verified.

In token mode, the gateway checks the close signer's token allowance and approves the exact shortfall if needed. The escrow pulls only the missing amount from the signer and rejects an inexact transfer. Fund the signer with both the settlement token for shortfalls and HBAR for gas.

Set `BAJILLION_UPSTREAMS=city-desk=http://127.0.0.1:4101` before starting the gateway to serve a real publisher from that origin. For example, start `python3 -m http.server 4101 --bind 127.0.0.1` from a directory containing a file named `today`, then request `/crawl/city-desk/today`. The proxy appends the page to any configured base path (e.g. `/api/v1/today`) and forwards the query; both the requested path and query bind the quote. Origins are configured by the operator; redirects are not followed, crawler headers are not forwarded, and the upstream response is limited to 1 MiB and five seconds. The gateway forwards the upstream status, content type and body, not its cookies or redirect location. The gateway intentionally accepts and journals payment before fetching the page so that an upstream error status cannot be used to deliver content for free. A failed delivery can still include a valid receipt and is not automatically refunded. Unconfigured publishers serve mock pages, and the dashboard shows each delivery mode.

The local [`@x402/hedera-bajillion` SDK](sdk/x402-hedera-bajillion/README.md) provides the Node 22+ x402 HTTP handshake and DA hash verification. It takes an application-supplied Commonware signer and does not manage payer keys, verify receipt signatures, or authenticate HCS evidence.

The public built-in crawler (`POST /api/crawl`) allows 30 requests per client and 60 total in a rolling minute, and at most 20,000 tinybars (token base units in token mode) in a rolling day per gateway process. Public callers cannot spend into the last half of an agent’s configured budget or its reconstructed funded escrow; a configured operator token bypasses these public-only limits. The request and daily windows reset on restart, but budget headroom is calculated from the persisted payment journal. To use individual client limits behind an ingress, set `BAJILLION_TRUST_CRAWL_PROXY=1` only if the gateway is reachable exclusively through a trusted final proxy that overwrites or appends the actual client IP to `X-Forwarded-For`. Otherwise the gateway uses the TCP peer address.

The public spend allowance does not auto-refill the agent’s lifetime budget or its escrow. If all public allowances are spent, anonymous crawls stop before reaching the operator reserve; an on-chain deposit alone does not replenish an exhausted configured budget.

**Milestone 7: durable sender lanes.** Set `BAJILLION_ENGINE_LANES` to a positive integer (default `4`). The gateway reserves each payment against the payer and pool limits, then releases the coordinator lock while the sender's worker verifies, countersigns, and syncs the accepted payment and receipt. The gateway replies and forwards to an upstream only after that sync. An identical retry returns the original receipt, including after restart or halt. `/api/state` reports `engine_mode`, `engine_lanes`, and cumulative `engine_lane_stats`.

Keep one gateway per data directory. Back up the epoch journal, its sibling `lanes/` directory, and `da/` together. The journal fences each close with the durable position of every lane; recovery rejects a cutoff without its WAL records. Existing journals can replay their legacy acceptance events. Do not change the lane count on an existing WAL directory; no online resharding or log compaction is provided. Approval syncs once per accepted payment; the existing in-memory operator benchmark does not measure this HTTP or disk path.

Local verification: 141 Rust tests, 24 Solidity tests, six script tests, and three SDK tests passed with no failures. The unchanged in-memory engine smoke passed all four configurations; see [the M7 verification record](PROGRESS.md#milestone-7--http-ingress-and-sender-owned-wal-lanes).

### Deploy to Railway

1. In Railway, choose **New Project → Deploy from GitHub repo**, select the deployment branch and keep the repository root as the service root. Railway reads `railway.json` and builds the Dockerfile. Use one replica and mount a persistent volume at **`/data`** before the first successful start.
2. Generate a public domain under **Networking**. The start script uses `https://$RAILWAY_PUBLIC_DOMAIN` for x402 resource URLs and listens on `0.0.0.0:$PORT`. For a custom domain, set `BAJILLION_PUBLIC_ORIGIN` to its bare HTTPS origin. Internal simulator requests still go over loopback.
3. Configure these Railway variables (put keys and tokens in secrets, not Git):

   | Variables | Values |
   |---|---|
   | `BAJILLION_OPERATOR_KEY`, `BAJILLION_DEMO_SEED` | 32-byte hex Commonware operator key and demo identity seed; keep both unchanged with an existing journal. |
   | `BAJILLION_ESCROW`, `BAJILLION_EVM_KEY` | Hedera Testnet escrow address and funded 32-byte hex settlement key. |
   | `BAJILLION_PAYERS`, `BAJILLION_PAYOUTS` | Two comma-separated lists of five EVM addresses: funded payer accounts in agent order and claim recipients in publisher order (city-desk, field-notes, market-wire, science-review, tech-brief). |
   | `BAJILLION_VALIDATOR_KEY_1`, `BAJILLION_VALIDATOR_KEY_2`, `BAJILLION_VALIDATOR_KEY_3`, `BAJILLION_VALIDATOR_ADDRESSES` | Three separate hex ECDSA keys and their comma-separated committee addresses in matching order. |
   | `BAJILLION_VALIDATOR_CONTEXT_JSON` | The public JSON from `/api/da/context` of an isolated gateway with **identical** chain, escrow, asset, namespace, keys and registry. Pin and review it before deploying; validators do not discover their trusted configuration from incoming closes. |
   | `BAJILLION_CONTROL_TOKEN` | A random token such as the output of `openssl rand -hex 32`. Share it privately with the judge to enable dashboard actions. It is not sent in the dashboard HTML or state. |
   | `BAJILLION_AUTO_CLOSE_SECS` | Optional. When set (minimum 10), the gateway closes the open epoch on this interval if it holds payments and then pays outstanding publisher claims from the operator wallet. Unset means closes and claims stay manual. |
   | Optional | `BAJILLION_RPC_URL` (default Hedera Testnet Hashio), `BAJILLION_ENGINE_LANES` (default four), `BAJILLION_NAMESPACE`, `BAJILLION_UPSTREAMS` (Railway-reachable origins), and `BAJILLION_ASSET` plus `BAJILLION_TOKEN_ADDRESS` for token escrow. For demo withdrawals, `BAJILLION_PAYER_KEYS` takes five matching payer keys in the same order. To enable HCS, set `BAJILLION_HCS_TOPIC_ID` and `BAJILLION_HCS_OPERATOR_ID`; set `BAJILLION_HCS_KEY` if different from the EVM key. |

4. Deploy and open the HTTPS product page. **Try a paid crawl** uses a pre-funded crawler with no control token. The operator uses `/dashboard` to run batches, close epochs and claim payouts with the control token. Clients using `/crawl/` directly still need a registered payer and valid signed authorization. The `/healthz` healthcheck requires two healthy remote validators; the entrypoint exits for Railway to restart it if the gateway exits or two validator processes stop.

The entrypoint uses `/data/journal.jsonl` with sibling `lanes/` and `da/`; mount and back up the full directory as a unit. It refuses to start if the data directory is not a mount point. Use `BAJILLION_ALLOW_EPHEMERAL_DATA=1` only for disposable local smoke tests. For an escrow that has already closed epochs, restore its matching journal, WAL and DA together. A fresh journal starts at epoch 1 and cannot replace an existing settlement checkpoint. Payout addresses are part of the pinned registry; changing them on an existing deployment needs an explicit migration. The three validator processes here run on one Railway service, not under independent administration.

To run the local script tests, install their dependencies with `npm ci --prefix scripts` before running `node --test scripts/*.test.mjs`.

### Quickstart: local Anvil

Install the repository's Rust toolchain, Foundry (`anvil`, `forge`, `cast`), `jq`, `curl`, and OpenSSL. From the repo root:

```sh
bash scripts/demo-anvil.sh

# Or run three validator processes and take one offline before the first close:
BAJILLION_REMOTE_DEMO=1 BAJILLION_DEMO_OFFLINE_VALIDATOR=1 bash scripts/demo-anvil.sh
```

Open **http://127.0.0.1:3000/**. The script starts a fresh local chain on port 8545, deploys both contracts, funds five segregated payer accounts, and runs the gateway. It generates ephemeral local keys and writes the journal under your home directory. Press Ctrl-C to stop the demo processes; use a fresh run for a clean demo. If port 3000 is in use, set `BAJILLION_BIND=127.0.0.1:3300`. Set `BAJILLION_ANVIL_PORT` and `BAJILLION_VALIDATOR_BASE_PORT` to move the local RPC and validator ports if needed. Anvil uses 1 wei per displayed tinybar; no real HBAR is involved. To try a withdrawal, run a paid crawl, use **Request Soft** in **Payer Escrow & Withdrawals**, close the epoch, then use **Claim Withdrawal**. To try the escape hatch, use **Request Forced**, wait 60 seconds, then use **Execute Forced**.

### Quickstart: Hedera Testnet

For Milestone 4, use a funded **testnet-only** ECDSA account and deploy a new verifier and `BajillionEscrow` with the verifier address and a forced withdrawal delay in seconds. Fund each payer via `depositFor(address)`; at the JSON-RPC boundary **1 HBAR = 10¹⁸ weibars**, while the escrow credits **100,000,000 tinybars**. The legacy demo contracts below and their journals are not compatible with this configuration. Supply these environment variables locally (never commit keys):

| Variable | Value |
| --- | --- |
| `BAJILLION_ESCROW` | Deployed escrow EVM address |
| `BAJILLION_EVM_KEY` | Funded Testnet operator's ECDSA private key |
| `BAJILLION_OPERATOR_KEY` and `BAJILLION_DEMO_SEED` | Two distinct random 32-byte hex values (e.g. generate each with `openssl rand -hex 32`) |
| `BAJILLION_PAYOUTS` | Five comma-separated EVM addresses in order: City Desk, Field Notes, Market Wire, Science Review, Tech Brief |
| `BAJILLION_PAYERS` | Five distinct comma-separated EVM addresses in crawler order, independent of their Ed25519 identities |
| `BAJILLION_PAYER_KEYS` | Optional five comma-separated demo ECDSA keys in the same order. Each account needs gas to use the withdrawal buttons. Omit for read-only payer inspection. |
| `BAJILLION_CHAIN_ID` and `BAJILLION_RPC_URL` | Default to `296` and `https://testnet.hashio.io/api` |
| `BAJILLION_JOURNAL` | A persistent path dedicated to this escrow and registry; keep the same keys, namespace, and publisher addresses on restart |
| `BAJILLION_HCS_TOPIC_ID` and `BAJILLION_HCS_OPERATOR_ID` | Optional Testnet HCS topic and payer account IDs in `0.0.x` form; omit the topic to disable auditing |
| `BAJILLION_HCS_KEY` | Optional ECDSA key for the payer and topic submit key, supplied in memory; defaults to `BAJILLION_EVM_KEY` |
| `BAJILLION_VALIDATOR_KEYS` | Optional three distinct comma-separated 32-byte ECDSA private keys, supplied in memory. Register the corresponding addresses on a 2-of-3 verifier before enabling. Omit for operator mode. |
| `BAJILLION_VALIDATOR_URLS`, `BAJILLION_VALIDATOR_ADDRESSES` | Optional remote mode: three corresponding HTTP(S) URLs and on-chain validator addresses. Mutually exclusive with local validator keys. |

For each remote validator, set `BAJILLION_VALIDATOR_KEY` (only that validator's key), `BAJILLION_VALIDATOR_CONTEXT` (path to its trusted clearing-context JSON), and `BAJILLION_RPC_URL`, then run `cargo run -p payments-gateway --bin payments-validator`. Use `BAJILLION_VALIDATOR_BIND` to select its listener. The local harness copies the context from `/api/da/context`; for separately administered processes, verify and distribute this configuration out of band rather than trusting the gateway on every request.

Run `cargo run -p payments-gateway` and open port 3000 locally. The operator controls are loopback-only demo endpoints, not production authentication. If calling the control POST endpoints directly, send `X-Bajillion-Control: 1`; the dashboard sets it automatically.

For HCS, run `npm ci --prefix scripts --ignore-scripts` once with Node 24 and launch from the repository root so the gateway can find `scripts/hcs-submit.mjs` (override with `BAJILLION_HCS_HELPER`). The helper's `create` command creates a Testnet topic restricted to the operator's submit key. The gateway journals a native transaction ID before submission and checks the exact message and topic against Mirror Node before publishing the EVM close. On an HCS error, retry the same frozen epoch: the gateway reuses the transaction ID. It will not allocate a replacement for an unverified expired ID; reconcile the existing transaction before manual recovery.

#### Verified Testnet deployment through Milestone 3 (chain ID 296)

Milestone 4 was tested on Anvil but not deployed on Testnet. The deployment estimates at the quoted gas price exceeded the available Testnet operator balance; no migration or new Testnet transactions were attempted.

| Step | Result | Transaction |
| --- | --- | --- |
| Deploy operator verifier | `0xEBCa139205c263E4b87a92cd03E55890c11544B9` (`0.0.11751070`) | [HashScan](https://hashscan.io/testnet/transaction/0xea11cff804754decf3f2e7910560feb672ac9de37dbb8c131a39d3d7d8de6173) · [Mirror Node](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0xea11cff804754decf3f2e7910560feb672ac9de37dbb8c131a39d3d7d8de6173) |
| Deploy escrow | `0x3cb7D2A59900AC87FB47Cab5Ca24B9DB0D8095A9` (`0.0.11751072`) | [HashScan](https://hashscan.io/testnet/transaction/0x5a422ae0cc23f77929ddd183d7205507104ff7641f67d134518aabda8474eaf1) · [Mirror Node](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0x5a422ae0cc23f77929ddd183d7205507104ff7641f67d134518aabda8474eaf1) |
| Deposit | 2 HBAR credited as 200,000,000 tinybars | [HashScan](https://hashscan.io/testnet/transaction/0x6f17ac8dad7662b2f5ec25499a68c75230f2c2ea54bdf96c4373dce5a31dd734) · [Mirror Node](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0x6f17ac8dad7662b2f5ec25499a68c75230f2c2ea54bdf96c4373dce5a31dd734) |
| Epoch 1 close | 25 signed crawls across five publishers, 300 tinybars reserved in one transaction | [HashScan](https://hashscan.io/testnet/transaction/0xe2f2f3e755ff59d21626ea9fa222f599bbf6a2f1c7a1665d6d7fb720d8e5bd78) · [Mirror Node](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0xe2f2f3e755ff59d21626ea9fa222f599bbf6a2f1c7a1665d6d7fb720d8e5bd78) |
| Single publisher claim | City Desk received 50 tinybars at its previously unfunded EVM address | [HashScan](https://hashscan.io/testnet/transaction/0x2bf4c7bfb389d6e72c4724715b54e12cc0683f2aa852a20597fe88fd68f21c2b) · [Mirror Node](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0x2bf4c7bfb389d6e72c4724715b54e12cc0683f2aa852a20597fe88fd68f21c2b) |
| Epoch 2 HCS audit | Topic `0.0.11751475`, sequence #1; both roots match the Epoch 2 close | [HashScan topic](https://hashscan.io/testnet/topic/0.0.11751475) · [HashScan message transaction](https://hashscan.io/testnet/transaction/0.0.11751051-1796503036-807115485) · [Mirror Node message](https://testnet.mirrornode.hedera.com/api/v1/topics/0.0.11751475/messages/1) |
| Epoch 2 EVM close | 5 signed crawls, 60 tinybars reserved; receipt status `0x1` | [HashScan](https://hashscan.io/testnet/transaction/0x341127ad8a343808f7a42fc2d15ee80055ffd0eebe44474ad9781efa7a3533b7) · [Mirror Node](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0x341127ad8a343808f7a42fc2d15ee80055ffd0eebe44474ad9781efa7a3533b7) |
| Deploy 2-of-3 committee verifier | `0x772586512C012cB465d81d6D2c1036696615e0d2` | [Mirror Node](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0xe19584a9e04cda726a82859b60cc5aad5a851dccb635486784faf3dca91d5a8f) |
| Swap verifier on the existing escrow | `setVerifier` succeeded without redeploying escrow | [Mirror Node](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0x792ad1bbfa4534f914e2515423a669ef54418f3cf9fca8f2aa0d1d1773b4ff08) |
| Epoch 3 HCS audit | Topic `0.0.11751475`, sequence #2; both roots match the Epoch 3 close | [Mirror Node message](https://testnet.mirrornode.hedera.com/api/v1/topics/0.0.11751475/messages/2) |
| Epoch 3 committee EVM close | 3 signatures satisfied the 2-of-3 threshold; 5 crawls, 60 tinybars reserved; receipt status `0x1` | [Mirror Node](https://testnet.mirrornode.hedera.com/api/v1/contracts/results/0x3a09b5688e8aa07dbf499f8bd496bb36c14ab03f76b5359896d966c47e05b7e4) |

Hashio receipts and Mirror Node results verify the transactions; HashScan returned HTTP 404 in the deployment environment. The remaining four claims (250 tinybars total) are still reserved in the escrow. Hashio rejected the batch because the transaction signer did not have enough HBAR to cover gas for four new recipients. The signer needs gas funding separately from the publisher funds already in escrow.

### 2–4 minute demo script

1. **0:00–0:30** — Show the network, funded escrow, and verifier badge.
2. **0:30–1:10** — Pick an agent, publisher, and page. Run a single crawl and open the 402 challenge, signed retry, and 200 receipt/acknowledgement in the inspector.
3. **1:10–2:00** — Run 50 crawls and show repeated requests accumulating in the same matrix cells, along with local preconfirmation latency.
4. **2:00–3:00** — Close the epoch. Compare per-page payments to one Merkle close (excluding claim transactions). On Testnet with HCS enabled, show the separate consensus message and compare its roots with the EVM close. Open a proof and claim one publisher; show the batch claim if the signer has enough gas.
5. **3:00–3:30** — Open Epoch 3's validator evidence and run **Simulate Omission Challenge**. Explain the committee and escrow owner's remaining trust assumptions, and distinguish the local reference benchmark from live gateway metrics.

**AI assistance disclosure:** Devin (AI software engineering) assisted with design research, implementation, tests, and documentation for the hackathon gateway. The original benchmark and its reported numbers are credited separately above.

---

# Micropayment Settlement Benchmark

This performance-engineering project compares three required ways to process high-volume micropayments, with a fourth gated on feasibility:

1. Individual per-payment apply.
2. Ordered transaction batching.
3. Plain net clearing.
4. Commonware Bajillion, where its supported interfaces permit a fair comparison.

The project studies a shared outcome with different guarantees: agents receive fast off-chain payment confirmation while a smaller artifact is settled on-chain later. Commonware Bajillion is the primary protocol; Circle Gateway Nanopayments is a hosted TEE-based reference, and TigerBeetle is the classic modern batching reference. Neither Circle nor TigerBeetle is added to the controlled one-week benchmark.

## Status

The benchmark study is implemented and its 12-PR core stack is merged to `main`.
The next authorized increment is the operator engine's Commonware API feasibility
probe (Phase 1, PR 1); no operator code is implemented yet.

Read these files in order:

1. [`docs/designs/bajillion-benchmark-study.md`](docs/designs/bajillion-benchmark-study.md) for the full research design.
2. [`docs/implementation-plan.md`](docs/implementation-plan.md) for staged implementation packets.
3. [`PROGRESS.md`](PROGRESS.md) for the current authorized increment and evidence.
4. [`AGENTS.md`](AGENTS.md) for repository-wide agent instructions.

For the operator extension, also read
[`docs/designs/bajillion-operator-engine.md`](docs/designs/bajillion-operator-engine.md)
and its living [`design decisions`](docs/designs/operator-decisions.md).

## Ground Rules

- The Linux cloud-agent VM is the benchmark machine (owner decision, 2026-11-29). An Apple M4 rerun is optional; if run, it stays capped at 4 workers.
- No paid cloud service, public-service stress test, mainnet funds, or real credentials are required.
- Every increment stops at its completion gate and is reviewed before the next begins.

## Workspace

The Rust workspace contains the core strategies, benchmark harness,
partial Commonware adapter, and local Gateway model. The planned client and
operator-engine crates are described in the operator design; they do not exist
yet.

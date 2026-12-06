# Paygent

**A high-throughput payment gateway for microtransactions on Hedera.**

- **Live site (Hedera Testnet):** [payments-production-b4dbef3f.up.railway.app](https://payments-production-b4dbef3f.up.railway.app)
- **Live Console:** [/dashboard](https://payments-production-b4dbef3f.up.railway.app/dashboard)
- **Developer Quickstart:** [/docs](https://payments-production-b4dbef3f.up.railway.app/docs)
- **Live Escrow (Chain ID 296):** [`0x6E029e8BC47e06A4e2204f17047190A003E80aBB`](https://hashscan.io/testnet/contract/0x6E029e8BC47e06A4e2204f17047190A003E80aBB)
- **Technical Architecture:** [docs/technical-architecture.md](docs/technical-architecture.md)

---

## The Problem

The web has been paid for in two ways: advertising and subscriptions. Both assume a human is looking at the page. AI agents break that assumption. They read content at machine speed, never see an ad, and do not hold subscriptions, so the sites they depend on earn nothing from them. The natural replacement is to charge per request, but a large network such as Cloudflare serves millions of requests per second, and each one is worth a fraction of a cent.

No existing payment rail handles that. Card networks are slow with fraud checks, and ACH has fixed fees far larger than the payment and settles in days. **x402** solves the protocol side — it defines how a server asks for payment over HTTP and how a client pays — but x402 is only a message format. It has no clearing engine, so each payment still has to be settled somewhere.

**Hedera** is a strong settlement layer for this, with low, predictable fees and fast finality. What it lacks is a way to clear payments above it: paying on-chain per request still means one consensus transaction and one fee for every page view, which cannot keep up with web-scale request volume. Circle Gateway addresses the same problem by batching, but with a single centralized operator.

## What Paygent Does

Paygent is the clearing layer between **x402** and **Hedera**.

1. A payer requests a paid resource and receives an HTTP `402 Payment Required` quote (x402 v2).
2. It retries with a signed payment. Paygent approves it off-chain in a few milliseconds and returns the resource with a signed receipt.
3. Many payments are batched: Paygent nets repeated payments into one total per recipient, builds a Merkle claim root, collects signatures from a 2-of-3 validator committee, and commits the entire batch to Hedera in a single transaction.
4. Each recipient claims its total from the escrow contract with a Merkle proof.

Paygent's clearing engine follows the sender-indexed design from [arXiv 2611.21883](https://arxiv.org/abs/2611.21883). Payments are indexed by sender, so each payer's payments are approved independently and in parallel on its own lane without locking other payers, then netted into one total per recipient at batch close. Because senders share no state, approval capacity scales with cores — and the design allows multiple operators, although we run one today.

![Paygent Architecture](docs/paygent-architecture.svg)

## Why Payers and Recipients Can Rely on It

- **Escrow custody:** Payers deposit once into the Hedera escrow contract and spend against that deposit.
- **Unilateral exit:** Payers can withdraw cooperatively at the next batch close, or force a withdrawal on-chain after a delay without the operator's cooperation.
- **Signed receipts & verifiable batch data:** Every receipt is signed by the operator, and the data behind each batch is published to a content-addressed store so anyone can recompute the roots.
- **Omission challenges:** If a signed receipt is left out of a settled batch, validators can attest to the omission and halt the escrow while preserving finalized claims and payer withdrawals.

## Who It Is For

Paygent is built for **agentic commerce**, where software agents make very many small payments to many counterparties. Our reference use case is agents paying publishers per page as they crawl the web. The same gateway works for pay-per-call APIs, data feeds, model inference, and any other per-request pricing. A site can also place Paygent in front of its existing pages as a reverse proxy without changing its application code.

## What Is Live

Paygent runs live on **Hedera Testnet (Chain ID 296)** at [payments-production-b4dbef3f.up.railway.app](https://payments-production-b4dbef3f.up.railway.app):

- **Public paid crawl:** Anyone can click **Run paid crawl** on `/` or `/dashboard` (no login or token required) and inspect a real `402` quote, signed payment, verified receipt, and unlocked page.
- **Receipt tracing & HashScan proofs:** `/dashboard` traces any receipt from off-chain approval through validator quorum, Hedera batch settlement, and recipient payout, with clickable HashScan links for contracts, transactions, and addresses.
- **Measured Testnet batching:** On Hedera Testnet we settled **60 payments in a single transaction**, with a median off-chain approval time of about **4 ms**.
- **Engine benchmark (offline):** In memory on a shared 8-CPU Linux VM, the four-lane engine approves about **73,000 payments per second** (`72,976 approvals/s`), scaling **3.86×** from one lane to four because each payer's lane runs independently (see [docs/operator-report.md](docs/operator-report.md)). That is an offline engine benchmark, not live HTTP or Hedera throughput, and it is a floor for this hardware rather than a ceiling: we expect more lanes on a larger machine, or lanes spread across several machines, to raise it further, though we have not measured that yet.

## Continuity: Before vs. During the Hackathon

### What We Started From

Paygent stands on three existing pieces:

1. **Our pre-hackathon clearing engine (`performance` branch, commit `ab721604`):** A six-crate Rust benchmark workspace written before the hackathon to test whether sender-indexed clearing performs as arXiv 2611.21883 claims. It had no network, no chain, and no users — it replayed synthetic payments in memory and measured throughput.
2. **x402:** The open HTTP standard for requesting and making payments, which provides the wire format without a clearing layer.
3. **Commonware's clearing library:** Which implements the validity checks and Merkle commitments used during batch close and verification.

### What We Built During the Hackathon

We turned the benchmark engine into a working payment gateway on Hedera:

- **Rust HTTP gateway & durable lanes (`crates/payments-gateway`):** An Axum server implementing the x402 v2 flow (`402` quote, signed retry, receipt), a coordinator that checks quotes, escrow balances, and idempotency, and four sender-indexed engine lanes backed by durable per-lane write-ahead logs (WAL) so receipts survive restarts.
- **Hedera EVM smart contracts (`contracts/`):** Deployed with Foundry via the HashIO JSON-RPC relay — [`BajillionEscrow`](contracts/src/BajillionEscrow.sol) (and [`BajillionTokenEscrow`](contracts/src/BajillionTokenEscrow.sol) for HTS/ERC-20 tokens) to hold payer deposits, store batch roots, and pay Merkle claims, plus [`CommitteeVerifier`](contracts/src/CommitteeVerifier.sol) to enforce 2-of-3 ECDSA validator signatures on every close. The Rust gateway talks to Hedera through Alloy, handling Hedera's `10^10` weibar-to-tinybar scaling at the EVM RPC boundary.
- **Validator processes & DA store:** Three `payments-validator` processes that independently re-check each batch with Commonware's clearing checks before signing, paired with a content-addressed data-availability store (`/api/da/{epoch}`) so anyone can recompute the roots.
- **Reverse proxy, client SDK, frontend & deployment:** An upstream paywall proxy (`BAJILLION_UPSTREAMS`), a Node 22+ client SDK ([`sdk/x402-hedera-bajillion`](sdk/x402-hedera-bajillion/README.md)), a zero-framework vanilla HTML/CSS/JS product page, 4-tab console, and `/docs` quickstart served from the same Rust binary, packaged in a single Docker image on Railway with a persistent `/data` volume.

![Paygent Internals](docs/paygent-internals.svg)

## Current Limits

- This is a **Hedera Testnet** deployment.
- The escrow contract verifies the **2-of-3 validator committee's signatures** rather than re-verifying every individual sender signature or matrix entry on-chain.
- The operator and three validator processes currently run as separate processes on **one Railway host**, and batch data is stored in a **single local file-backed store**. Separate validator hosts and replicated data availability are the next steps.
- Batch closing and validation are still single-threaded; scaling them alongside the parallel approval lanes is future work.

---

## Quickstart

### Local Anvil (zero Testnet funds required)

Requires Rust (`1.95.0` via `rust-toolchain.toml`), Foundry (`anvil`, `forge`, `cast`), `jq`, `curl`, and OpenSSL:

```sh
bash scripts/demo-anvil.sh

# Or run three separate validator processes and take one offline before the first close:
BAJILLION_REMOTE_DEMO=1 BAJILLION_DEMO_OFFLINE_VALIDATOR=1 bash scripts/demo-anvil.sh
```

Open **http://127.0.0.1:3000/** for the product page, `/dashboard` for the console, or `/docs` for the `curl` quickstart.

### Running Tests

```sh
# Rust workspace
cargo test --workspace

# Solidity contracts
forge test --root contracts

# Dashboard & script tests
npm ci --prefix scripts
node --test scripts/*.test.mjs
```

### Deploying to Railway (Hedera Testnet)

1. Create a Railway service from this repository (it uses `railway.json` and `Dockerfile`), run **one replica**, and mount a persistent volume at **`/data`** for `journal.jsonl`, `lanes/`, and `da/`.
2. Generate a public domain under **Networking** (or set `BAJILLION_PUBLIC_ORIGIN`).
3. Configure the service variables (never commit private keys or tokens):

| Variable | Purpose |
| --- | --- |
| `BAJILLION_OPERATOR_KEY`, `BAJILLION_DEMO_SEED` | 32-byte hex operator key and demo identity seed (keep unchanged with an existing journal). |
| `BAJILLION_ESCROW`, `BAJILLION_EVM_KEY` | Hedera Testnet escrow address and funded 32-byte hex settlement key. |
| `BAJILLION_PAYERS`, `BAJILLION_PAYOUTS` | Comma-separated EVM addresses for funded payer accounts and recipient payout addresses. |
| `BAJILLION_VALIDATOR_KEY_1..3`, `BAJILLION_VALIDATOR_ADDRESSES` | Three ECDSA validator keys and their matching committee addresses. |
| `BAJILLION_VALIDATOR_CONTEXT_JSON` | Pinned public clearing context from `/api/da/context`. |
| `BAJILLION_CONTROL_TOKEN` | Secret token gating operator-only actions (`close`, `claim`, bulk crawls, withdrawals). Public crawls and reads remain open. |
| `BAJILLION_AUTO_CLOSE_SECS` | Optional. When set (minimum 10), closes the open batch on this interval if it holds payments, then pays outstanding publisher claims. Unset keeps closes and claims manual. |
| Optional | `BAJILLION_RPC_URL` (default `https://testnet.hashio.io/api`), `BAJILLION_ENGINE_LANES` (default `4`), `BAJILLION_UPSTREAMS` (reverse-proxy origins), `BAJILLION_ASSET` + `BAJILLION_TOKEN_ADDRESS` (token escrow), `BAJILLION_PAYER_KEYS` (demo withdrawals), `BAJILLION_TRUST_CRAWL_PROXY=1`. |

---

## Pre-Hackathon Benchmark Study

The original pre-hackathon performance study (comparing individual apply, ordered batching, net clearing, and sender-indexed clearing) is preserved on the `performance` branch and documented in:

- [docs/operator-report.md](docs/operator-report.md) — sharded 4-lane engine scaling results
- [docs/designs/bajillion-benchmark-study.md](docs/designs/bajillion-benchmark-study.md) — research design
- [docs/technical-architecture.md](docs/technical-architecture.md) — Paygent gateway & Hedera settlement architecture
- [PROGRESS.md](PROGRESS.md) — increment log and verification records

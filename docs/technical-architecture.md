# Paygent technical architecture

Paygent accepts signed x402 payments for individual page requests, clears them off-chain, and publishes one Hedera settlement root per non-empty epoch. A verified receipt proves approval, not settlement or publisher payout.

```mermaid
flowchart LR
    Client["Crawler or Paygent browser"] -->|"Quote and signed retry"| Gateway["payments-gateway · x402 edge"]
    Gateway -->|"Reserve payer funds and dispatch"| Engine["payments-engine · sender-owned lanes"]
    Engine -->|"Sync accepted payment and receipt"| WAL[("Lane WALs")]
    Engine -->|"Verified receipt"| Gateway
    Gateway -->|"Fetch after approval"| Origin["Authorized publisher origin"]
    Gateway -->|"Freeze and validate epoch"| Coordinator["Gateway coordinator"]
    Coordinator -->|"Persist journal and close bundle"| DA[("Journal and DA storage")]
    Coordinator -->|"Send close bundle"| Validators["3 validators · 2 signatures required"]
    Validators -->|"Signed roots and debit allocation"| Coordinator
    Coordinator -->|"closeEpoch"| Escrow["Hedera EVM escrow"]
    Coordinator -.->|"Optional hash anchor"| HCS["Hedera Consensus Service"]
    Publisher["Publisher or proof relayer"] -->|"Claim with Merkle proof"| Escrow
    Publisher -->|"Read public close bundle"| DA
```

## Request and settlement lifecycle

1. **Quote.** `GET /crawl/{publisher}/{page}` returns `402 Payment Required` and a `PAYMENT-REQUIRED` header. The quote binds the publisher, path and query, amount, and epoch. This is x402 v2 transport with Paygent's `bajillion-v1` binding, not a standard Hedera facilitator.
2. **Approve.** The crawler signs its Commonware cumulative payment state and retries. The gateway checks payer funding and routes the sender to a durable lane. The lane syncs acceptance before the gateway returns the countersigned receipt and fetches the origin. Origin delivery and payment acceptance are separate: even an origin error can carry a valid receipt. The browser's public `POST /api/crawl` performs this handshake using a configured crawler; it spends that crawler's funded budget.
3. **Settle.** An operator closes a non-empty epoch, or the forced-exit watcher can trigger a close to protect accrued spend. The coordinator freezes admissions, validates the close, persists its data availability (DA) bundle, and obtains the configured authorization. In committee mode it requires at least two of three ECDSA signatures. The Hedera close records the roots and allocates the funded debits and payouts.
4. **Claim.** Any party with the Merkle proof can submit the publisher claim; the contract pays the bound publisher address. `GET /api/da/{epoch}` serves the close bundle, and `GET /api/state` distinguishes accrued, settled/unclaimed, and paid balances. An optional HCS anchor records the DA hash, not the full bundle.

## Trust and operations

- The gateway and engine run in one Rust process; validators can run in separate processes. The Railway launcher co-locates them on one service, so multiple signing keys do not imply independent hosting or administration. The escrow owner retains verifier and emergency powers.
- Back up the journal, lane WALs, and DA together; restore them against the matching escrow checkpoint. A folder containing only the journal is not a complete restore.
- Idle uptime and read-only health, balance, and claim checks pay no Hedera transaction fees. An empty close returns `SKIPPED_EMPTY` without calling `closeEpoch`. Fund operator or publisher transactions (non-empty closes, claims, withdrawals, deployments, and optional HCS submissions) separately from Railway compute and storage. Public crawls can consume configured payer balances over time, even though approval is off-chain.
- See the [deployment and configuration guide](../README.md), [engine design](designs/bajillion-operator-engine.md), and [offline benchmark report](operator-report.md). The benchmark is not a measurement of live HTTP or Hedera throughput.

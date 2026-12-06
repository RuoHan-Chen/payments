# How Paygent works

**Pay per page. Settle in batches.** A crawler gets a page and a signed receipt without an on-chain transaction. Later, many payments share one Hedera settlement transaction. Publishers claim their payouts separately.

![Paygent architecture: pay per page off-chain, settle the batch on Hedera](paygent-architecture.svg)

## 1. System overview

Read the diagram by its numbers:

1. **Deposit.** The crawler deposits HBAR into `BajillionEscrow` on Hedera once.
2. **Quote.** It requests a page and the x402 gateway answers `402` with a price.
3. **Pay.** It retries with a signed payment. The clearing operator books it and the crawler gets the page and a receipt. No Hedera transaction.
4. **Settle.** Once per batch, 2 of 3 validators re-check the payments and sign, and one `closeEpoch()` transaction settles them all.
5. **Payout.** The publisher is paid by a `claim()` with a Merkle proof.

`payments-gateway` handles HTTP and coordinates settlement. The clearing operator uses `payments-engine` to route each payer to one of four sharded lanes by default, each with a write-ahead log (WAL). The validator and Hedera steps happen **once per batch**, not on every crawl.

## Inside Paygent: approve versus clear

![Inside Paygent: approve every payment, clear every batch](paygent-internals.svg)

Paygent does two different jobs, at two different speeds:

- **Approve (every page).** The x402 gateway handles HTTP. The coordinator checks the quote, the open batch, and the crawler's deposit. The engine (`payments-engine`) then verifies the crawler's signature, countersigns with the operator key, and saves the payment to its lane's write-ahead log before the receipt goes back.
- **Clear (once per batch).** The coordinator freezes the lanes, builds the batch and its Merkle root, publishes the data, collects 2 of 3 validator signatures, and sends one `closeEpoch()` transaction.

"Operator" names the party that runs Paygent and holds the countersigning key, not a separate component. The gateway, coordinator and engine run in one process today.

## 2. One paid crawl — no on-chain gas

```mermaid
sequenceDiagram
    participant C as AI crawler
    participant G as x402 gateway
    participant O as Clearing operator
    C->>G: GET /crawl/{publisher}/{page}
    G-->>C: 402 Payment Required + quote
    C->>G: Retry with signed payment map
    G->>O: Check and append payment to lane WAL
    O-->>G: Durable, countersigned receipt
    G-->>C: 200 OK + content + receipt
```

The `PAYMENT-REQUIRED` quote binds the publisher, URL path and query, price, and epoch. The crawler retries with a signed Commonware payment map in `PAYMENT-SIGNATURE`. The gateway returns `PAYMENT-RESPONSE` after durable approval and fetches publisher content after accepting payment. **A receipt proves approval, not settlement or payout.** An upstream error can still carry a valid receipt.

Approval takes milliseconds (illustratively ~5 ms; the gateway console shows measured latency). This is off-chain approval including the WAL sync, not end-to-end publisher delivery or Hedera confirmation.

## 3. Batch settlement and publisher payout

```mermaid
flowchart LR
    A["N approved crawls"] --> B["Freeze epoch + build DA bundle"]
    B --> C["2-of-3 ECDSA quorum"]
    C --> D["One Hedera Testnet closeEpoch transaction"]
    D --> E["Submit Merkle claim"]
    E --> F["HBAR to publisher"]
```

The coordinator freezes a non-empty epoch and saves its data availability (DA) bundle. In committee mode, at least two `payments-validator` instances authorize the close. `BajillionEscrow.closeEpoch()` records the roots and allocates payouts. Anyone can submit `claim()` with the Merkle proof; the contract pays the publisher’s bound address. The claim is a **separate** transaction. Empty epochs send no close transaction.

The public bundle is available at `/api/da/{epoch}` or `/api/da/by-hash/{hash}`. Optional Hedera Consensus Service anchoring records the DA hash, not the bundle itself.

## What the diagrams leave out

- **Deployment and trust.** The gateway and engine share a process. The Railway launcher can run three validator processes on one service; separate signing keys do not imply independent administration. The escrow owner retains verifier and emergency powers.
- **Performance.** The [offline four-lane benchmark](operator-report.md) measured **72,976 engine approvals/s** on an in-memory finite trace on a shared Linux VM with 8 logical CPUs. That is not live HTTP or Hedera throughput. On-chain close and claim latency are separate from payment approval.
- **Operations.** Back up the journal, lane WALs, and DA together against the matching escrow checkpoint. Public built-in crawls use funded payer balances. Idle reads pay no gas; non-empty closes, claims, withdrawals, and optional HCS submissions incur network fees. See the [deployment guide](../README.md).

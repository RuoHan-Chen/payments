# Extension Ideas for Keep the Change (Bajillion)

Purpose: options for a class project that builds on Commonware's Keep the Change payments protocol (Bajillion). This is a design document. Nothing here is implemented or measured, and nothing here authorizes a new implementation increment.

How to read it:

- **Fact** means the statement comes from the cited source.
- **Idea** means a proposal of this document. None has been checked against Commonware's maintainers or tested.
- Paper results are quoted from abstracts unless noted. Read the full paper before relying on a number in a write-up.
- Bajillion facts come from the Commonware blog post and the `commonware-clearing` module documentation at commit `40723078`. See `architecture-primer.md` for the full description.

## 1. Where Bajillion's cost and risk sit today

An optimization is only worth proposing where the protocol actually pays. These are the places, all **Fact**:

| # | Pressure point | Evidence |
|---|---|---|
| P1 | Validator work at a close grows with active payers. | Durable vote takes 14.0 ms at 1K active payers and 6.14 s at 1M (published, AWS c8a.4xlarge). Each validator checks one signed final state per active payer. |
| P2 | The dealing grows with active payers and distinct (payer, recipient) pairs, not with payments. | About 103 B per active payer in the published fixture, which has one recipient per payer. |
| P3 | A recipient is only protected if it keeps its receipts and someone challenges in time. | Module rule R2: keep, per epoch and sender, the receipt with the largest amount. |
| P4 | A successful challenge stops the operator but does not pay the recipient. | Module docs: a challenge "does not restore the omitted payment". The blog leaves compensation to the deployment. |
| P5 | The recipient cannot respend until the close is admitted, and withdrawals wait for the challenge window. | Blog: credits are spendable after admission; payouts are claimable after finalization. |
| P6 | Challenges need the payment openings to be retrievable. | Module docs: if openings are not served, "receivers cannot challenge". At least `f+1` validators sign, so at least one honest validator holds the data. |
| P7 | One operator per payer; no rule for payments between operators. | Blog: the payer selects an operator. Cross-operator payment is not described. |
| P8 | Operator fast-path throughput and tail latency are unpublished. | See "Still unknown" in the primer. |

What is already optimized, so not worth re-proposing (**Fact**): one signature covers a payer's whole batch; payers are processed in parallel even with a shared recipient; repeated payments on one pair collapse into one entry; validators update only changed state in QMDB; the on-chain footprint is about 101 B per close.

## 2. Ideas

Each idea lists the research it borrows from, what it would change, what it costs, and what a documentation-only project could produce.

### Idea 1. Choose the epoch length with a model instead of a guess

- **Borrowed from:** liquidity-saving and netting research on interbank settlement (Bech and Soramäki, "Gridlock Resolution in Interbank Payment Systems"; later central-bank simulation studies of bilateral and multilateral offsetting). Those papers measure how much netting saves as a function of how long payments are allowed to queue.
- **Targets:** P1, P2, P5.
- **Idea:** epoch length is the one knob that trades settlement cost against recipient delay. A longer epoch lets more payments land on pairs that already exist, so dealing bytes per payment fall; but recipients wait longer to respend and hold unsettled receipts for longer. Write the model: for a workload with a given payer count, recipient count and skew, predict distinct pairs and active accounts per epoch as a function of epoch length, then predict dealing size, validator vote time (from the published scaling points) and recipient exposure.
- **Cost or risk:** the model is only as good as the workload assumption. Real agent-payment traces are not public.
- **Documentation deliverable:** the model, three or four workload shapes (uniform, skewed, one hot recipient, many one-off pairs), and a recommended epoch length per shape with the reasoning.
- **Fit with this repository:** strongest of all the ideas. The existing trace shapes and the net-clearing versus ordered-batch byte counts are exactly the inputs this model needs.

### Idea 2. Lottery payments in front of Bajillion for one-off pairs

- **Borrowed from:** Rivest, "Electronic Lottery Tickets as Micropayments"; Micali and Rivest, "Micropayments Revisited" (Peppercoin); Pass and shelat, "Micropayments for Decentralized Currencies" (CCS 2015).
- **Fact from the papers:** a payment of value X is replaced by a ticket that pays 100X with probability 1/100, so only about one in a hundred payments has to be recorded. Pass and shelat remove the trusted third party the earlier schemes needed.
- **Targets:** P2.
- **Idea:** Bajillion already makes repeated payments on one pair free. Its weak case is many payers each paying a recipient once, because each pair is a new entry. A lottery layer is strong exactly there: most one-off payments would never reach the operator. The proposal is a hybrid rule: stream payments on established pairs through Bajillion as normal, and send first-contact or very small payments as lottery tickets whose winners become ordinary Bajillion payments.
- **Cost or risk:** recipients get the right amount only on average, so income has variance. The ticket must be unbiasable by either side. It adds a second protocol to explain.
- **Documentation deliverable:** the hybrid rule, the variance a recipient sees for a given win probability and volume, and the pair-count threshold below which the lottery wins.

### Idea 3. Hash-chain streaming for a payer who pays one recipient repeatedly

- **Borrowed from:** Rivest and Shamir, "PayWord and MicroMint: Two Simple Micropayment Schemes".
- **Fact from the paper:** the payer signs one commitment to the end of a hash chain; each later payment is the next preimage, checked with one hash instead of a public-key operation. The paper puts hashing at roughly 100 times faster than signature verification on the hardware of its day.
- **Targets:** P8, and the payer's own signing cost.
- **Idea:** inside an epoch, let a payer open a stream to one recipient with a single signed Bajillion state that reserves a ceiling amount, then pay in unit steps by revealing preimages directly to the recipient. Only the last preimage reaches the operator, as one cumulative update.
- **Cost or risk:** the recipient holds only the payer's preimages, not operator receipts, for the steps in between, so the operator's promise covers the reserved ceiling or nothing. That weakens the property that makes Bajillion interesting. The reservation also locks the payer's balance. Works for fixed unit prices only.
- **Documentation deliverable:** the message flow, exactly which guarantee is lost between operator updates, and the request-rate at which it pays off.

### Idea 4. An accountable watching service for recipients

- **Borrowed from:** McCorry, Bakshi, Bentov, Meiklejohn and Miller, "Pisa: Arbitration Outsourcing for State Channels"; Avarikioti, Kokoris-Kogias, Wattenhofer and Zindros, "Brick: Asynchronous Incentive-Compatible Payment Channels" (wardens); Lightning watchtower designs.
- **Fact from the papers:** Pisa lets a party hire a third party to watch and respond on its behalf, and gives the customer a signed receipt it can use as public evidence if the watcher fails. Brick replaces the "be online in time" assumption with a committee that has incentives to act.
- **Targets:** P3, P4.
- **Idea:** specify a watcher for Bajillion. A recipient forwards its largest receipt per sender per epoch; the watcher fetches openings after each close, compares, and files the challenge. Because entries are cumulative, a watcher stores one receipt per (sender, recipient) pair per epoch, not one per payment. The design question the papers raise and Bajillion leaves open is who pays the recipient after a proven omission; a bonded watcher or an operator bond are the two candidate answers.
- **Cost or risk:** the watcher learns who pays whom. A bond needs someone to size it. The challenge window sets how long the watcher must be reachable.
- **Documentation deliverable:** the watcher protocol, its storage as a function of pairs, a privacy note, and a bond-sizing argument.
- **Why it is a good class project:** it addresses the limit Commonware itself calls unavoidable, and it needs no change to the core protocol.

### Idea 5. Prove the close instead of re-executing it

- **Borrowed from:** Khalil, Zamyatin, Felley, Moreno-Sanchez and Gervais, "Commit-Chains: Secure, Scalable Off-Chain Payments" (NOCUST and NOCUST-ZKP).
- **Fact from the paper:** a commit-chain is the closest published relative of Bajillion: a non-custodial operator posts constant-size periodic checkpoints and users dispute through a contract. The paper gives two versions, one with challenge-response disputes and one that proves correct operation with zkSNARKs, and frames them as a trade-off between correctness, verification and efficiency.
- **Targets:** P1.
- **Idea:** have the operator attach a succinct proof that the close satisfies the balance equation and that every payer state is validly signed. Validators would verify the proof instead of checking every signature.
- **Cost or risk:** proving a million signature checks is expensive and slow today, and the blog's own point stands: a proof shows the published close is consistent, not that no signed receipt was left out. So the omission challenge, and P3, remain.
- **Documentation deliverable:** a side-by-side of Bajillion against NOCUST and NOCUST-ZKP (this comparison is missing from the primer and is valuable on its own), plus a rough prover-cost estimate from published SNARK benchmarks.

### Idea 6. Shrink the dealing

- **Borrowed from:** Chalkias, Garillot, Kondi and Nikolaenko, "Non-interactive Half-Aggregation of EdDSA and Variants of Schnorr Signatures"; Boneh, Drijvers and Neven on BLS multi-signatures; Papamanthou and others, "Reckle Trees: Updatable Merkle Batch Proofs".
- **Fact from the papers:** independent Ed25519 or Schnorr signatures can be compressed to about half their size without interaction; BLS signatures aggregate to constant size.
- **Targets:** P2, and partly P1.
- **Idea:** three independent changes. (a) Aggregate the payer signatures carried in the dealing. The crate is generic over the signature scheme, so this is a deployment choice plus an aggregation step. (b) Refer to known accounts by a short index instead of a full public key. (c) Encode amounts and counts with variable-length integers.
- **Estimate, not a measurement:** if a payer's 103 B is mostly a 32 B key and a 64 B signature, half-aggregation saves about 32 B and indexing about 28 B, roughly halving the dealing in the one-recipient-per-payer case. The exact field layout must be read from the crate before this number is used.
- **Cost or risk:** aggregated signatures cannot be checked one at a time, so one bad signature forces a fallback search. BLS for payers makes each verification slower. An index table is new shared state.
- **Documentation deliverable:** a byte budget of the current dealing from the crate's encoding, and the budget under each change.

### Idea 7. Make missing openings detectable without downloading everything

- **Borrowed from:** Al-Bassam, Sonnino and Buterin, "Fraud and Data Availability Proofs"; Poon and Buterin, "Plasma" and the mass-exit problem that followed from withheld data.
- **Fact from the papers:** erasure-coding plus random sampling lets a light client gain high confidence that data is available without fetching all of it. Plasma showed that an operator who withholds data can leave users unable to build fraud proofs.
- **Targets:** P6.
- **Idea:** erasure-code the dealing and let recipients or watchers sample it, so that "one honest validator out of `f+1` holds it" is backed by direct evidence.
- **Cost or risk:** more bytes to distribute and a sampling protocol to specify. Bajillion's validator certificate already covers the common case, so the gain is confined to the dishonest-validator case.
- **Documentation deliverable:** a threat-model write-up comparing Bajillion's availability assumption with Plasma's failure and with sampling.

### Idea 8. A validator-signed lane for payments too large to wait

- **Borrowed from:** Baudet, Danezis and Sonnino, "FastPay: High-Performance Byzantine Fault Tolerant Settlement"; Collins and others, "Online Payments by Merely Broadcasting Messages" (Astro); Guerraoui and others, "The Consensus Number of a Cryptocurrency".
- **Fact from the papers:** payments do not need consensus; a broadcast among authorities is enough. FastPay reports confirmation under 100 ms and over 80,000 transactions per second with 20 authorities in the lab; Astro reports 10,000 to 20,000 payments per second across 2 to 4 shards.
- **Targets:** P4, P5.
- **Idea:** keep Bajillion for the long tail of tiny payments. For a payment above a threshold, let the payer collect validator signatures on the receipt at payment time, so the recipient holds finality and not just a challengeable promise.
- **Cost or risk:** validators are now on the fast path for those payments, which is the cost Bajillion was designed to avoid. The interaction between the two lanes (one balance, two ways to spend it) is where double-spend bugs would live.
- **Documentation deliverable:** a comparison of the three models (operator receipt, authority certificate, consensus), and a threshold rule based on value at risk.

### Idea 9. Payments between operators

- **Borrowed from:** the same netting literature as Idea 1; hub designs such as NOCUST; Lind and others, "Teechain: A Secure Payment Network with Asynchronous Blockchain Access".
- **Targets:** P7.
- **Idea:** let two operators that share a validator set and settlement contract hold accounts with each other, and net their mutual obligations once per epoch. A payment from a user of operator A to a user of operator B becomes two receipts and one inter-operator entry.
- **Cost or risk:** the recipient now depends on two operators and two closes. This is the largest design of the list and the easiest to get subtly wrong.
- **Documentation deliverable:** a protocol sketch and a list of the failure cases, without a security claim.

### Idea 10. Tolerant settlement: let small misses carry forward instead of treating them as faults

This idea is the project owner's. Stated in his terms: a micropayment does not always have to settle; it is enough that settlement stays above some percentage, the way card networks absorb a loss rate, and a miss can be made up by paying more next time.

- **Borrowed from:**
  - Rivest and Shamir, "PayWord and MicroMint". **Fact, quoted:** "We 'don't sweat the small stuff': a user who loses a micropayment is similar to someone who loses a nickel in a candy machine ... Large-scale and/or persistent fraud must be detected and eliminated, but if the scheme delivers a volume of payments to the right parties that is roughly correct, we're happy." Their remedy for a persistent cheater is blacklisting, not per-payment enforcement.
  - Lottery micropayments (Idea 2), which already accept that each payment is correct only on average.
  - Card networks, which price an expected loss rate into fees instead of preventing every loss. No paper was read for this; treat it as an analogy.
- **Targets:** P3, P4, P5, and P2 for dust.
- **Why it is a missing piece:** Bajillion is all-or-nothing about correctness. Any provable omission, however small, halts the operator, and every recipient must be ready to prove one. For a $0.000001 payment the cost of holding the receipt, fetching openings and filing a challenge is far larger than the payment. Circle's design has the opposite gap: no remedy at all. Nothing in either design says "a small shortfall is acceptable and here is how it is repaid".
- **Idea, in three parts:**
  1. *Tolerance band.* A recipient accepts a shortfall of up to a set amount, or a set percentage, per sender per epoch without challenging. Only a shortfall above the band is a fault.
  2. *Carry-forward.* The shortfall is recorded as owed and added to the next settlement for that pair. Bajillion's entries are already cumulative within an epoch, so the natural extension is a running balance per pair across epochs that the next close must cover. If it does, nothing else happens.
  3. *Cut-off.* A recipient stops serving a sender or an operator whose carried shortfall keeps growing, and only then falls back to a challenge. This is PayWord's blacklist rule.
- **What it could save:**
  - Recipients would not need to watch every epoch, only to compare running totals occasionally. That shrinks the watcher of Idea 4 to an occasional audit.
  - An operator could leave pairs with tiny totals out of a close and settle them once they accumulate, which cuts the pair count that drives dealing size.
  - Small payments would not need to wait for a challenge window before being treated as done.
- **Cost or risk:**
  - Someone bears the loss. With a band of ε per pair per epoch, a dishonest operator can keep up to ε times the number of pairs every epoch without ever being challengeable. The band must be sized so that this total is smaller than what the operator would lose by being cut off.
  - It changes the guarantee from "the operator cannot omit without being provably caught" to "the operator cannot omit much". That has to be stated plainly.
  - The protocol currently halts on any proven fault. A band means the contract, or only the recipients, must tell a tolerated shortfall from a fault. Keeping the band purely as recipient policy, with no contract change, is the simpler version.
  - A carried balance across epochs is new state that the current design avoids by binding each receipt to one epoch.
- **Documentation deliverable:**
  - The rule set (band, carry-forward, cut-off) in two versions: recipient policy only, and protocol-level.
  - A loss bound: the most an operator or payer can take as a function of band size, number of pairs and epochs before cut-off.
  - A cost comparison: expected loss under the band against the cost of watching and challenging that the band removes.
  - A short section on why this is acceptable for agent micropayments and not for large payments, with the threshold where Idea 8 should take over.

### Considered and set aside

- **Running the operator in a TEE to shorten the challenge window.** Circle and Teechain rely on enclaves. The Commonware post argues that a TEE, like a certificate or a proof, can only vouch for the published close and cannot rule out an omitted receipt. Document the argument; do not build on it.
- **Sharding validators.** FastPay shards each authority. Bajillion validators already work once per epoch per active account, so the gain is small next to Idea 1.

## 3. Choices for the project

Listed with the best fit first, for a class project that must stay documentation-only and still say something new.

| Choice | Ideas | What you hand in | Effort | New contribution | Main risk |
|---|---|---|---|---|---|
| **F. Tolerant settlement** (recommended) | 10, with 4 as the fallback and 2 as the comparison | A rule set, a loss bound and a cost comparison | Medium | A settlement guarantee neither Bajillion nor Circle offers; it is your own insight | The loss bound must hold against a deliberately dishonest operator |
| **A. Epoch-length and workload model** (second choice) | 1, with 6 as a section | An analytical model with worked examples, grounded in the repository's existing byte counts | Low to medium | A rule for picking epoch length that Commonware has not published | Workload assumptions are invented |
| **B. Recipient safety design** | 4, with 7 as a section | A watcher protocol, a compensation rule and a threat model | Medium | Addresses the limit the protocol admits it has | Bond sizing is an economics argument, hard to make rigorous |
| **C. Related-work positioning** | 5, 8, and the set-aside list | A comparison of Bajillion with NOCUST, FastPay, Plasma and lottery payments | Low | The primer compares products; this compares research designs | Least original |
| **D. Hybrid lottery layer** | 2, with 3 as the alternative | A hybrid protocol sketch with a variance analysis | Medium | A concrete answer to Bajillion's weak workload | Adds a protocol; needs careful probability |
| **E. Multi-operator netting** | 9 | A protocol sketch and failure analysis | High | Largest | Too big to finish well |

Questions that decide between them:

1. Is the class graded on systems analysis (pick A), security design (pick B), or literature synthesis (pick C)?
2. Do you want the write-up to reuse this repository's measurements? If yes, A is the only choice that does so directly.
3. How much probability or cryptography do you want to defend in front of the class? D and B need the most.

F is recommended because it is original, it fits a documentation-only project (the contribution is a rule and a bound, not code), and it follows directly from the oldest micropayment paper on the list. A supports it: the epoch model supplies the pair counts the loss bound needs. C is the background chapter for either.

## 4. Papers

Read at abstract level for this document unless marked.

| Paper | Venue | Used for |
|---|---|---|
| Khalil, Zamyatin, Felley, Moreno-Sanchez, Gervais. Commit-Chains: Secure, Scalable Off-Chain Payments (NOCUST). <https://eprint.iacr.org/2018/642> | ePrint 2018/642 | Idea 5; closest prior design |
| Baudet, Danezis, Sonnino. FastPay: High-Performance Byzantine Fault Tolerant Settlement. <https://arxiv.org/abs/2003.11506> | AFT 2020 | Idea 8 |
| Collins, Guerraoui, Komatovic, Kuznetsov, Monti, Pavlovic, Pignolet, Seredinschi, Tonkikh, Xygkis. Online Payments by Merely Broadcasting Messages (Astro). <https://doi.org/10.1109/dsn48063.2020.00023> | DSN 2020 | Idea 8 |
| Guerraoui, Kuznetsov, Monti, Pavlovic, Seredinschi. The Consensus Number of a Cryptocurrency. | PODC 2019 | Idea 8 (cited from memory; confirm the reference) |
| Pass, shelat. Micropayments for Decentralized Currencies. <https://dl.acm.org/doi/10.1145/2810103.2813713> | CCS 2015 | Idea 2 |
| Rivest. Electronic Lottery Tickets as Micropayments. | FC 1997 | Idea 2 (cited through Pass and shelat) |
| Micali, Rivest. Micropayments Revisited (Peppercoin). | CT-RSA 2002 | Idea 2 (cited through Pass and shelat) |
| Rivest, Shamir. PayWord and MicroMint: Two Simple Micropayment Schemes. <https://people.csail.mit.edu/rivest/pubs/RS96a.pdf> | Security Protocols 1996 | Idea 3 |
| McCorry, Bakshi, Bentov, Meiklejohn, Miller. Pisa: Arbitration Outsourcing for State Channels. <https://ethresear.ch/t/pisa-arbitration-outsourcing-for-state-channels/2058> | AFT 2019 | Idea 4 |
| Avarikioti, Kokoris-Kogias, Wattenhofer, Zindros. Brick: Asynchronous Incentive-Compatible Payment Channels. <https://arxiv.org/abs/1905.11360> | FC 2021 | Idea 4 |
| Chalkias, Garillot, Kondi, Nikolaenko. Non-interactive Half-Aggregation of EdDSA and Variants of Schnorr Signatures. <https://eprint.iacr.org/2021/350> | CT-RSA 2021 | Idea 6 |
| Papamanthou, Srinivasan, Gailly, Hishon-Rezaizadeh, Salumets, Golemac. Reckle Trees: Updatable Merkle Batch Proofs with Applications. <https://eprint.iacr.org/2024/493> | CCS 2024 | Idea 6 (author list beyond the first is from memory; confirm) |
| Al-Bassam, Sonnino, Buterin. Fraud and Data Availability Proofs. <https://arxiv.org/abs/1809.09044> | FC 2021 | Idea 7 |
| Poon, Buterin. Plasma: Scalable Autonomous Smart Contracts. <https://www.plasma.io/plasma.pdf> | White paper, 2017 | Idea 7 |
| Lind, Naor, Eyal, Kelbert, Sirer, Pietzuch. Teechain: A Secure Payment Network with Asynchronous Blockchain Access. <https://doi.org/10.1145/3341301.3359627> | SOSP 2019 | Idea 9; set-aside list |
| Bech, Soramäki. Gridlock Resolution in Interbank Payment Systems. <https://publications.bof.fi/items/6a2d656d-32dd-428e-a09d-b547a9a00d73> | Bank of Finland discussion paper, 2001 | Ideas 1 and 9 |
| Zhang, Zarick, Wong, Kim, Pellegrino, Li, Wong. QMDB: Quick Merkle Database. <https://arxiv.org/abs/2501.05262> | arXiv 2025 | Background on the store Bajillion's validators use |
| Commonware. Keep the Change (Bajillion). <https://commonware.xyz/blogs/clearing.html> | Blog and crate docs | Section 1 |

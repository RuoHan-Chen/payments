# Stage 07 Hypothesis (written before any code change)

## Profile evidence

`perf record -F 999 -g ./target/release/finite <uniform 100K, 4 strategies, 3 repetitions>` on the Linux cloud agent at the Stage 06 commit (65,812 samples; whole process, including trace signing during setup). Self-time by symbol group is in `docs/evidence/stage-07/profile-before.txt`: ed25519 curve arithmetic dominates, and SHA-256, admission bookkeeping, hashing and allocation together are a few percent.

This agrees with Stage 03: about 33 us of the roughly 35 us per payment is one `verify_strict` call, and close plus apply is under 0.1% of a run.

## Rejected candidates

The design's candidates (close construction, incremental close data, adaptive batch size, partitioning, field compaction) all target settlement, which the profile shows is not a bottleneck. None is selected.

## Hypothesis

Verifying payer signatures in groups with ed25519 batch verification, before the ordered admission checks, lowers CPU per accepted payment and raises the finite-trace completion rate of the three baseline strategies by at least 25%, with identical accept/reject decisions and final balances.

Reason: the signature check is the only step that is both dominant and independent of ledger state, so it can be grouped without changing admission order or close boundaries. Batch verification replaces one double-base scalar multiplication per signature with one multiscalar multiplication per group.

## Change (one, bounded)

- `verify_batch = N` in a finite-bench config (default 1, which keeps the current path untouched).
- For N > 1 the harness hands the strategy the next N payments; signatures are checked with `ed25519_dalek::verify_batch`, falling back to per-signature `verify_strict` when the group fails; each payment is then admitted in trace order using that result.
- Not changed: the reference ledger, settlement, close boundaries, worker count (1), the saturation harness and the Bajillion adapter.

## Evaluation

- Paired before/after on identical seeds and scenarios (`m1-uniform-100k`, `m1-repeated-pairs-100k`), same binary, `verify_batch = 1` against `verify_batch = 64`, interleaved, 10 repetitions.
- Accept only if every run matches the reference ledger and the paired 95% interval of the completion-rate improvement excludes zero.
- Expected regression, to be reported: acknowledgement latency. A payment is acknowledged only after its whole group is verified, so per-payment latency rises from one verification to about one group.
- Known semantic difference, to be reported: batch verification is not bit-for-bit `verify_strict` for adversarial encodings (for example small-order components). Honest signatures behave identically.

A neutral or negative result will be recorded and the change left disabled by default.

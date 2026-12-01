# Review of Stages 00 to 07

Purpose: check whether the work supports its conclusions and whether the findings are worth presenting. All numbers are Linux cloud-agent smoke results; none is an M4 headline number.

## Verdict

The method is sound and four findings are supported by the data. The project does not answer its motivating question in full, because settlement is free in this model, and two of the reported results are weaker than their tables suggest. The findings are worth presenting as an engineering study of where the cost of micropayment processing lies. They are not a throughput record, a ranking of products or evidence about Base.

## What holds up

| Area | Why it holds |
|---|---|
| Correctness | The reference ledger is a separate implementation. Every one of the 541 measured runs and saturation points reproduced its decisions and final balance hash. |
| Fair comparison | Same seeded trace, same binary, shuffled strategy order within each repetition, one worker. |
| "Verification is the bottleneck" | Three independent measurements agree: per-payment timing (Stage 03), the saturation knee (Stage 04) and a CPU profile (96% of whole-process samples in a rerun; the original 92.4% profile was not kept). |
| Stage 07 method | Hypothesis committed before the code, before and after interleaved in one process, 10 pairs, all bootstrap intervals exclude zero. The result itself is rejected: see below. |
| Labels | Finite-trace completion is never called throughput; `bajillion-partial` is never called Bajillion. Its layer label was wrong and is corrected below. |

## What is weaker than it looks

1. **The motivating cost is not modeled.** The project starts from "settling each payment is expensive", but in memory a settlement costs under 0.1% of a run. "Batching and netting do not raise throughput" is therefore a statement about this model only. With a disk flush or a chain transaction per settlement, batching would matter. The only settlement cost measured is bytes.
2. **No sustainable rate was established.** The design (FR6) needs the 95% upper bound of the queue slope to be at or below zero. 1 of 60 confirmed points meets FR6, and 0 of 15 at the highest tested rate, 25,742/s. Earlier versions of the reports called 25,742/s sustained on the strength of a relaxed queue rule (10 of 15 runs pass); that claim is withdrawn.
3. **Bajillion was first measured at an unfavourable close size.** The Stage 05 and 06 statement that its close is larger than the raw payments on the uniform workload holds only at 1,000 payments per close. The close-size sweep added in this review shows 49.8 bytes per payment at 100,000 per close. `docs/report.md` finding 3 was corrected.
4. **`bajillion-partial` was mislabelled.** It was called normalized-mechanism, but it keeps operator countersignatures and the validator's signed-close check, which the design requires to be disabled for that layer. It is a partial native-guarantee result, and every CPU, rate and byte comparison with the baselines is across layers.
5. **Stage 07 fails the design's acceptance bar.** p99 rose 24 times, a material regression, and batch verification can accept signatures the strict per-payment check rejects. It is reported as a rejected optimization.
6. **Bajillion numbers are a lower bound on cost.** The adapter omits the database settle and apply steps, certificates and challenges. No native Commonware timing exists in this project.
7. **Stage 07 is a known technique.** Ed25519 batch verification is standard. Its value here is the demonstration that the profile, not the design's list of candidates, picked the right target. It was measured on a closed loop only.
8. **Scale and hardware.** One worker, 10,000 accounts, at most 1M payments, 3 to 10 repetitions, a shared VM. The hot-recipient workload and 4 workers were never run.
9. **External systems.** At the time of this review Circle and TigerBeetle appeared only through published documents. `docs/protocol-comparison.md` later added local measurements.

## Added during this review

- Close-size sweep: `bench/m3-close-{100,10000,100000}.toml`, 120 records, all valid, clean commit, 5 repetitions and one warm-up (rerun after review; the first sweep had 3 repetitions, no warm-up and a dirty worktree), results in `results/linux-smoke/m3-close-*`. Together with `m3-bajillion` (1,000 per close) it gives four close sizes.
- `scripts/plot_class.py` and five figures in `report/linux-smoke/class/`.
- `docs/class-report.md`.

## Significance

Worth sharing, with the claims kept to these four:

1. In an in-memory payment path the cost is checking signatures (about 33 of 35 microseconds per payment), so batching or netting settlement does not change throughput. Grouping signature checks does (2.4 times the completion rate) but at 24 times the p99 acknowledgement time, which fails the design's bar.
2. Netting saves settlement data in proportion to how many payments each account makes inside one close: from 2.4 times smaller than raw payments to 2,400 times smaller across the tested range. Counted in entries it can even lose: 0.5 payments per entry when accounts rarely repeat.
3. Accountability has a measurable price. The partial Bajillion path (a different layer from the baselines) uses 1.4 to 2.4 times the CPU of plain netting and about 3.5 times the settlement bytes on repeated pairs, before its database work is counted.
4. Measurement method matters: a finite-trace rate (about 30,000/s) is not a sustainable rate, no tested rate met the design's sustainability rule, and results within 10% of the knee were noise on shared hardware.

Not supported and should not be claimed: any TPS figure for Bajillion, Circle or TigerBeetle; any statement about Base; any M4 number; that batching is useless in general.

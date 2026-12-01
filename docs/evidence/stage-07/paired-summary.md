records: 120, invalid: 0, peak RSS GiB: 0.03

| scenario | strategy | metric | pairs | median at 1 | median at 64 | median paired difference | bootstrap 95% low | bootstrap 95% high | excludes zero |
|---|---|---|---:|---:|---:|---:|---:|---:|---|
| m1-repeated-pairs-100k | individual | completion payments/s | 10 | 30,058.21 | 72,633.13 | +42,493.00 | +42,290.16 | +42,984.99 | yes |
| m1-repeated-pairs-100k | individual | CPU s per 1M accepted | 10 | 34.06 | 14.08 | -19.97 | -20.16 | -19.79 | yes |
| m1-repeated-pairs-100k | individual | submit p50 us | 10 | 32.26 | 852.98 | +820.73 | +820.59 | +821.32 | yes |
| m1-repeated-pairs-100k | individual | submit p99 us | 10 | 45.14 | 1,093.58 | +1,050.16 | +1,003.57 | +1,070.43 | yes |
| m1-repeated-pairs-100k | individual | settlement bytes/accepted | 10 | 96.00 | 96.00 | +0.00 | +0.00 | +0.00 | no |
| m1-repeated-pairs-100k | net-clearing | completion payments/s | 10 | 29,713.97 | 72,251.22 | +42,427.19 | +42,255.68 | +43,516.18 | yes |
| m1-repeated-pairs-100k | net-clearing | CPU s per 1M accepted | 10 | 34.44 | 14.15 | -20.45 | -20.89 | -20.06 | yes |
| m1-repeated-pairs-100k | net-clearing | submit p50 us | 10 | 32.65 | 855.61 | +822.99 | +822.64 | +823.36 | yes |
| m1-repeated-pairs-100k | net-clearing | submit p99 us | 10 | 45.55 | 1,096.60 | +1,051.05 | +953.87 | +1,059.98 | yes |
| m1-repeated-pairs-100k | net-clearing | settlement bytes/accepted | 10 | 3.99 | 3.99 | +0.00 | +0.00 | +0.00 | no |
| m1-repeated-pairs-100k | ordered-batch | completion payments/s | 10 | 29,821.26 | 72,492.41 | +42,665.47 | +42,101.65 | +43,024.47 | yes |
| m1-repeated-pairs-100k | ordered-batch | CPU s per 1M accepted | 10 | 34.31 | 14.13 | -20.17 | -20.29 | -19.98 | yes |
| m1-repeated-pairs-100k | ordered-batch | submit p50 us | 10 | 32.55 | 853.20 | +820.64 | +820.54 | +821.13 | yes |
| m1-repeated-pairs-100k | ordered-batch | submit p99 us | 10 | 45.33 | 1,110.73 | +1,065.15 | +1,049.35 | +1,161.21 | yes |
| m1-repeated-pairs-100k | ordered-batch | settlement bytes/accepted | 10 | 96.00 | 96.00 | +0.00 | +0.00 | +0.00 | no |
| m1-uniform-100k | individual | completion payments/s | 10 | 30,020.12 | 72,501.44 | +42,655.30 | +41,898.23 | +43,096.76 | yes |
| m1-uniform-100k | individual | CPU s per 1M accepted | 10 | 34.16 | 14.13 | -20.02 | -20.20 | -19.86 | yes |
| m1-uniform-100k | individual | submit p50 us | 10 | 32.33 | 854.51 | +822.18 | +821.75 | +822.32 | yes |
| m1-uniform-100k | individual | submit p99 us | 10 | 45.11 | 1,103.06 | +1,058.56 | +1,015.89 | +1,078.25 | yes |
| m1-uniform-100k | individual | settlement bytes/accepted | 10 | 96.00 | 96.00 | +0.00 | +0.00 | +0.00 | no |
| m1-uniform-100k | net-clearing | completion payments/s | 10 | 29,347.89 | 71,445.66 | +42,200.25 | +41,804.34 | +42,877.47 | yes |
| m1-uniform-100k | net-clearing | CPU s per 1M accepted | 10 | 34.93 | 14.35 | -20.60 | -20.71 | -20.43 | yes |
| m1-uniform-100k | net-clearing | submit p50 us | 10 | 32.82 | 860.24 | +827.42 | +826.65 | +827.69 | yes |
| m1-uniform-100k | net-clearing | submit p99 us | 10 | 46.09 | 1,111.21 | +1,065.43 | +1,036.99 | +1,081.89 | yes |
| m1-uniform-100k | net-clearing | settlement bytes/accepted | 10 | 36.22 | 36.22 | +0.00 | +0.00 | +0.00 | no |
| m1-uniform-100k | ordered-batch | completion payments/s | 10 | 29,745.60 | 72,221.90 | +42,516.79 | +42,186.75 | +42,628.44 | yes |
| m1-uniform-100k | ordered-batch | CPU s per 1M accepted | 10 | 34.43 | 14.16 | -20.27 | -20.42 | -20.02 | yes |
| m1-uniform-100k | ordered-batch | submit p50 us | 10 | 32.62 | 854.32 | +821.70 | +821.43 | +822.39 | yes |
| m1-uniform-100k | ordered-batch | submit p99 us | 10 | 45.55 | 1,112.72 | +1,069.45 | +1,060.73 | +1,079.60 | yes |
| m1-uniform-100k | ordered-batch | settlement bytes/accepted | 10 | 96.00 | 96.00 | +0.00 | +0.00 | +0.00 | no |

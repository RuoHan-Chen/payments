| claim | scenario | strategy | runs | Completion rate (accepted/s) | Submit p99 (us) | CPU s per 1M accepted | Peak RSS (MiB) | Settlement bytes per accepted | Entry compression | Byte compression |
|---|---|---|---|---|---|---|---|---|---|---|
| F-repeated-pairs-10k-individual | m1-repeated-pairs-10k | individual | 5 | 28806 | 47.2 | 35.5 | 32.6 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-10k-ordered-batch | m1-repeated-pairs-10k | ordered-batch | 5 | 29466 | 39.6 | 34.6 | 32.6 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-10k-net-clearing | m1-repeated-pairs-10k | net-clearing | 5 | 29741 | 45.7 | 34.5 | 32.6 | 4.0 | 4.97 | 23.87 |
| F-repeated-pairs-10k-bajillion-partial | m1-repeated-pairs-10k | bajillion-partial | 5 | 20746 | 54.1 | 49.2 | 32.6 | 13.9 | 9.90 | 6.90 |
| F-uniform-10k-individual | m1-uniform-10k | individual | 5 | 28525 | 48.0 | 35.8 | 32.6 | 96.0 | 1.00 | 1.00 |
| F-uniform-10k-ordered-batch | m1-uniform-10k | ordered-batch | 5 | 28788 | 48.1 | 35.4 | 32.6 | 96.0 | 1.00 | 1.00 |
| F-uniform-10k-net-clearing | m1-uniform-10k | net-clearing | 5 | 29157 | 47.1 | 35.1 | 32.6 | 36.3 | 0.55 | 2.65 |
| F-uniform-10k-bajillion-partial | m1-uniform-10k | bajillion-partial | 5 | 12593 | 62.3 | 81.3 | 32.6 | 132.3 | 1.00 | 0.73 |
| F-repeated-pairs-100k-individual | m1-repeated-pairs-100k | individual | 5 | 28703 | 47.4 | 35.6 | 103.7 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-100k-ordered-batch | m1-repeated-pairs-100k | ordered-batch | 5 | 29171 | 46.6 | 35.1 | 103.7 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-100k-net-clearing | m1-repeated-pairs-100k | net-clearing | 5 | 29669 | 45.7 | 34.5 | 103.7 | 4.0 | 5.01 | 24.05 |
| F-repeated-pairs-100k-bajillion-partial | m1-repeated-pairs-100k | bajillion-partial | 5 | 20608 | 60.0 | 49.6 | 103.7 | 13.8 | 9.97 | 6.95 |
| F-uniform-100k-individual | m1-uniform-100k | individual | 5 | 28623 | 47.7 | 35.7 | 105.0 | 96.0 | 1.00 | 1.00 |
| F-uniform-100k-ordered-batch | m1-uniform-100k | ordered-batch | 5 | 28945 | 47.2 | 35.3 | 105.0 | 96.0 | 1.00 | 1.00 |
| F-uniform-100k-net-clearing | m1-uniform-100k | net-clearing | 5 | 29390 | 46.1 | 34.8 | 105.0 | 36.2 | 0.55 | 2.65 |
| F-uniform-100k-bajillion-partial | m1-uniform-100k | bajillion-partial | 5 | 12658 | 60.9 | 80.9 | 105.0 | 132.3 | 1.00 | 0.73 |
| F-repeated-pairs-1m-individual | m1-repeated-pairs-1m | individual | 5 | 29899 | 44.5 | 34.4 | 228.0 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-1m-ordered-batch | m1-repeated-pairs-1m | ordered-batch | 5 | 29914 | 44.9 | 34.3 | 228.0 | 96.0 | 1.00 | 1.00 |
| F-repeated-pairs-1m-net-clearing | m1-repeated-pairs-1m | net-clearing | 5 | 29986 | 44.4 | 34.3 | 228.0 | 4.0 | 5.03 | 24.12 |
| F-uniform-1m-individual | m1-uniform-1m | individual | 5 | 30020 | 43.2 | 34.1 | 228.4 | 96.0 | 1.00 | 1.00 |
| F-uniform-1m-ordered-batch | m1-uniform-1m | ordered-batch | 5 | 30146 | 43.1 | 33.9 | 228.4 | 96.0 | 1.00 | 1.00 |
| F-uniform-1m-net-clearing | m1-uniform-1m | net-clearing | 5 | 29865 | 44.8 | 34.3 | 228.4 | 36.2 | 0.55 | 2.65 |

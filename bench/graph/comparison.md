# graph.rs benchmark: before vs after the refactor

**Historical comparison from 2026-11-28.** The two runs compared here used graph.rs snapshots 8060a0a736e86136 at 13:18Z and 43a5b1a5743b28f1 at 13:27Z. The 13:32:48Z run (5a1df3370c4e62c1) superseded both and reports different accuracy and timings. [Current results](results.md)

Both runs used the same Apple M3 Pro, rustc and harness metrics (5 fresh processes per corpus, 3 for scale, and 20 fixed queries per operation per run). The original before and after reports are unavailable in this directory.

## Corpora and commits

- Pinned commits are identical before and after for t3code, django, cobra, hugo and redis. egui is the same crate version (0.35.0). The scale corpus is rebuilt from those, so it differs only through leo-code (see next line) and the unchanged rule "django copied until at least 22,000 files".
- **leo-code is not the same corpus.** It is a snapshot of this repo's working tree (minus bench/), `aabdb92+dirty` before and `6c5ecf3+dirty` after: 95 files before, 50 after. Its rows (and its share of scale) are not like for like; treat them as a different small Rust repo.
- The new 50,000-file cap (`MAX_FILES`) was **never reached**: the largest listing is 44,685 files (scale), t3code 33,373. Cap behaviour is not exercised by this benchmark.
- Listed/indexed file counts fell slightly on every large corpus (t3code 33,772 -> 33,373 listed). Symbols fell 20 to 25% on t3code and scale, 4% on django, and rose 24% on redis, so extraction changed in both directions. Different corpora sizes mean times per file, not totals, are the fair comparison for cold build.

### Index build (cold first `symbols()`, median of 5 runs; 3 for scale)

| corpus | indexed files before / after | symbols before / after | cold ms before | cold ms after | change | peak RSS MB before | after | change |
|---|---|---|---|---|---|---|---|---|
| leo-code | 95 / 50 | 1485 / 998 | 9.62 | 10.48 | +9% (worse) | 4 | 3 | -25% (better) |
| egui | 120 / 119 | 3556 / 3464 | 9.29 | 10.69 | +15% (worse) | 5 | 4 | -20% (better) |
| t3code | 33729 / 33332 | 324117 / 242684 | 717.24 | 1004.43 | +40% (worse) | 114 | 69 | -39% (better) |
| django | 7104 / 6926 | 49970 / 47800 | 181.56 | 187.07 | +3% (~same) | 19 | 13 | -32% (better) |
| cobra | 66 / 65 | 855 / 783 | 8.32 | 10.15 | +22% (worse) | 3 | 3 | +0% (~same) |
| hugo | 2620 / 2362 | 13285 / 12210 | 48.65 | 48.57 | -0% (~same) | 8 | 7 | -12% (better) |
| redis | 1961 / 1955 | 13980 / 17333 | 54.34 | 76.71 | +41% (worse) | 11 | 9 | -18% (better) |
| scale | 45531 / 44646 | 403183 / 321107 | 1071.26 | 1532.85 | +43% (worse) | 138 | 84 | -39% (better) |

### Warm query latency (median ms of 20 fixed queries x runs, 100 samples per op; 60 for scale)

Format: before -> after (change). Lower is better.

| corpus | symbols | outline | refs | relevant | repo_map | touch_symbols | list() alone |
|---|---|---|---|---|---|---|---|
| leo-code | 7.84 -> 0.25 (-97%) | 7.60 -> 0.06 (-99%) | 9.38 -> 0.48 (-95%) | 8.39 -> 0.32 (-96%) | 7.61 -> 0.05 (-99%) | 7.77 -> 0.50 (-94%) | 7.69 -> 7.18 (-7%) |
| egui | 6.70 -> 0.34 (-95%) | 6.48 -> 0.05 (-99%) | 8.44 -> 0.72 (-91%) | 7.84 -> 0.43 (-95%) | 6.59 -> 0.06 (-99%) | 6.87 -> 0.50 (-93%) | 6.15 -> 6.27 (+2%) |
| t3code | 252.11 -> 13.42 (-95%) | 223.85 -> 0.04 (-100%) | 1051.10 -> 236.46 (-78%) | 393.08 -> 35.01 (-91%) | 243.74 -> 13.47 (-94%) | 249.87 -> 15.26 (-94%) | 139.87 -> 142.34 (+2%) |
| django | 89.95 -> 3.44 (-96%) | 86.53 -> 0.04 (-100%) | 215.83 -> 30.72 (-86%) | 117.00 -> 14.41 (-88%) | 89.16 -> 1.90 (-98%) | 90.18 -> 3.37 (-96%) | 69.99 -> 71.30 (+2%) |
| cobra | 6.84 -> 0.23 (-97%) | 6.78 -> 0.03 (-100%) | 8.02 -> 0.50 (-94%) | 7.54 -> 0.50 (-93%) | 6.79 -> 0.04 (-99%) | 6.89 -> 0.31 (-96%) | 6.71 -> 7.19 (+7%) |
| hugo | 22.01 -> 1.05 (-95%) | 20.95 -> 0.03 (-100%) | 60.31 -> 12.25 (-80%) | 29.10 -> 1.51 (-95%) | 22.16 -> 0.77 (-97%) | 22.18 -> 1.00 (-95%) | 16.02 -> 16.51 (+3%) |
| redis | 16.80 -> 1.26 (-92%) | 16.15 -> 0.03 (-100%) | 48.50 -> 11.13 (-77%) | 25.39 -> 2.43 (-90%) | 17.48 -> 0.52 (-97%) | 16.35 -> 1.94 (-88%) | 10.92 -> 10.71 (-2%) |
| scale | 466.31 -> 19.02 (-96%) | 445.09 -> 0.04 (-100%) | 1612.18 -> 274.11 (-83%) | 663.84 -> 42.84 (-94%) | 465.99 -> 18.67 (-96%) | 469.45 -> 20.51 (-96%) | 321.52 -> 327.48 (+2%) |

### relevant() hit rates (same task generator and seeds; Wilson 95% CI in brackets)

| corpus | name top-1 before | name top-1 after | pp | name top-5 before | name top-5 after | pp | doc top-1 before | doc top-1 after | pp | doc top-5 before | doc top-5 after | pp |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| leo-code | 28/30 = 93% [79-98] | 17/30 = 57% [39-73] | -37 | 30/30 = 100% [89-100] | 28/30 = 93% [79-98] | -7 | 6/10 = 60% [31-83] | 3/10 = 30% [11-60] | -30 | 7/10 = 70% [40-89] | 6/10 = 60% [31-83] | -10 |
| egui | 25/30 = 83% [66-93] | 16/30 = 53% [36-70] | -30 | 30/30 = 100% [89-100] | 26/30 = 87% [70-95] | -13 | 2/10 = 20% [6-51] | 3/10 = 30% [11-60] | +10 | 4/10 = 40% [17-69] | 4/10 = 40% [17-69] | +0 |
| t3code | 15/30 = 50% [33-67] | 6/30 = 20% [10-37] | -30 | 23/30 = 77% [59-88] | 12/30 = 40% [25-58] | -37 | 0/10 = 0% [0-28] | 0/10 = 0% [0-28] | +0 | 2/10 = 20% [6-51] | 0/10 = 0% [0-28] | -20 |
| django | 8/30 = 27% [14-44] | 9/30 = 30% [17-48] | +3 | 23/30 = 77% [59-88] | 14/30 = 47% [30-64] | -30 | 1/10 = 10% [2-40] | 1/10 = 10% [2-40] | +0 | 3/10 = 30% [11-60] | 2/10 = 20% [6-51] | -10 |
| cobra | 22/30 = 73% [56-86] | 15/30 = 50% [33-67] | -23 | 30/30 = 100% [89-100] | 28/30 = 93% [79-98] | -7 | 4/10 = 40% [17-69] | 0/10 = 0% [0-28] | -40 | 8/10 = 80% [49-94] | 2/10 = 20% [6-51] | -60 |
| hugo | 18/30 = 60% [42-75] | 10/30 = 33% [19-51] | -27 | 27/30 = 90% [74-97] | 16/30 = 53% [36-70] | -37 | 2/10 = 20% [6-51] | 0/10 = 0% [0-28] | -20 | 2/10 = 20% [6-51] | 2/10 = 20% [6-51] | +0 |
| redis | 16/30 = 53% [36-70] | 12/30 = 40% [25-58] | -13 | 22/30 = 73% [56-86] | 14/30 = 47% [30-64] | -27 | 1/10 = 10% [2-40] | 0/10 = 0% [0-28] | -10 | 3/10 = 30% [11-60] | 1/10 = 10% [2-40] | -20 |
| **all** | 132/210 = 63% [56-69] | 85/210 = 40% [34-47] | -22 | 185/210 = 88% [83-92] | 138/210 = 66% [59-72] | -22 | 16/70 = 23% [15-34] | 7/70 = 10% [5-19] | -13 | 29/70 = 41% [31-53] | 17/70 = 24% [16-35] | -17 |


## Paired check of relevant() (same tasks, new code)

The task generator picks tasks by shuffling the candidate list. Because the new index yields different candidates, the new run's 280 tasks barely overlap the old run's (2 of 210 name tasks match). So the table above compares different task samples. To remove that doubt I replayed the old run's exact tasks (from the then-current relevant_tasks.tsv, whose ranks reproduce the old totals 132/185/16/29) against the new `relevant()` on the same pinned corpora. leo-code is excluded (old snapshot not recoverable), so n = 180 name and 60 doc tasks; "before" is taken from the old per-corpus table over the same six corpora.

| metric | before | after (same tasks) | pp |
|---|---|---|---|
| name top-1 | 104/180 = 58% [50-65] | 60/180 = 33% [27-41] | -24 |
| name top-5 | 155/180 = 86% [80-90] | 98/180 = 54% [47-62] | -32 |
| doc top-1 | 10/60 = 17% [9-28] | 3/60 = 5% [2-14] | -12 |
| doc top-5 | 22/60 = 37% [26-49] | 10/60 = 17% [9-28] | -20 |

The one-off replay harness is unavailable in this directory.

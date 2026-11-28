# Notes on the 2026-11-28 13:32:48Z graph benchmark

These notes apply to the graph.rs snapshot 5a1df3370c4e62c1. [Measured results](results.md)

- The t3code clone indexed 33,332 files in a median 1,033 ms. The synthetic scale corpus indexed 44,646 files in a median 1,574 ms. Its p95 was 2,539 ms, the slowest of three runs. Cold builds start in fresh processes with a warm OS page cache.
- On t3code, median warm queries took 0.04 ms for outline, 13.77 ms for symbols, 53.56 ms for relevant and 242.43 ms for refs. The timing queries are sampled from each corpus. A different symbol sample can change how many refs calls return empty.
- Name tasks put an exact, unique indexed symbol name in the query, and placed its defining file first for 210 of 210 tasks. Doc tasks took words from comments or docstrings around the symbol and found the file in the top 20 for 34 of 70 tasks. Later revisions of graph.rs index the first documentation line. Doc-task queries on those revisions can reuse indexed text.
- Repository maps stayed within the 6,000-character budget in all seven corpora. The leo-code corpus is a working-tree snapshot, and the third-party commit IDs are recorded in the report.

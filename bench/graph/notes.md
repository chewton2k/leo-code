## Notes

### Pass / fail

- **Index under 2 s for 20k files: PASS.** Real corpus t3code (33,729 indexed files, 324k symbols): cold build 717 ms median, 1067 ms p95 (max of 5). Synthetic scale corpus (45,531 files): 1071 ms median, 1708 ms p95. Both stay under 2 s with more than 20k files.
- The "est. ms for 20k files" column is a linear extrapolation. It is inflated for corpora under 200 files because process, `git` spawn and thread start-up dominate (about 8 to 10 ms flat); read it only for t3code, django, redis, hugo and scale (370 to 550 ms).
- Memory: peak RSS after the cold build is about 0.35 KB per symbol (t3code: 114 MB for 324k symbols, 33.7k files; scale: 138 MB). The 2 MB baseline is the bare harness. No memory target was set.
- Nothing failed to run and no corpus was skipped. All 48 quality samples were produced (quotas met: Rust 8, TS/JS 8, Python 8, Go 8, C/C++ 8, Markdown 4, YAML 4). They are not judged here.

### Findings

- Warm calls are not O(1). Every public call runs `git ls-files` (or the directory walk when not in git) and stats every file before touching the cache. Warm `symbols`, `outline` and `repo_map` therefore cost 1.1 to 1.8 times a bare `list()`: about 7 ms on corpora under 200 files, 22 ms on hugo (2.6k files), 90 ms on django (7.1k), 252 ms on t3code (33.7k) and 466 ms on the 45k-file corpus. The `list() alone` column shows the floor.
- `touch` followed by `symbols` costs the same as a plain warm `symbols`, so a one-file reparse is negligible next to the refresh.
- `refs` reads every file's contents on each call: 1.05 s median on t3code and 1.6 s on the 45k-file corpus. These are worst cases, because the queried names are sampled from the index and many are referenced nowhere except their definition, so no early exit happens (the "returned empty results" lines in section 2 are those names; `refs` skips the definition line).
- `relevant` costs 393 ms on t3code, because it re-splits every symbol name into words per query.
- `relevant` accuracy falls as corpora grow and as test code piles up. Name-task top-1 is 93% on leo-code and 27% on django. Most django misses are test files or classes whose words overlap many other definitions (`ModelBackendTest`, `QuerySetCloningTests`). Top-5 is 73 to 100% everywhere and top-20 is 97 to 100%. Doc-only tasks (words from the comment, none from the name) are hit-or-miss: 23% top-1 and 41% top-5 over 70 tasks. This is expected: comments are not indexed, so such a task can only hit by coincidental word overlap with symbol or path names.
- `repo_map(root, 6000)` stays within budget everywhere (5875 to 5990 chars) and always ends with the "N more files" trailer. See repo_maps.md for one example per corpus. On the big repos it spends the budget on 141 to 207 lines, mostly the directory list; whether that is a useful map is for the auditor to judge.

### Limits and anomalies

- Tasks for `relevant` are generated from the index's own symbols. This is circular: it measures ranking given the extractor's output, not whether the extractor found the right symbols (that is what samples/ is for). Name tasks put the exact name in the query, the easiest realistic case. Names are unique across the index, at least 8 characters and code kinds only, which favours distinctive names. 30 name tasks and 10 doc tasks per corpus give wide intervals (Wilson 95% in brackets); only the pooled "all" row is tight. Test files are not excluded from candidates.
- Doc-task words are letters only, 4 or more characters, minus stop words and any word sharing a stem with the name. Contraction fragments such as "shouldn" survive tokenization.
- t3code tracks a large vendored `.repos/` tree (effect, alchemy-effect), so it has 33.7k files rather than being the "small TS app" it looks like. That is useful as a real 30k-file test, but its TS, Rust (native crates) and Python samples are partly vendored code. Samples are drawn round-robin across corpora that have the language, so e.g. the TS/JS group also includes Hugo, Redis and Django JavaScript, and the C/C++ group includes vendored libraries (jemalloc, parson).
- The scale corpus is a synthetic union (leo-code, t3code, django, cobra, hugo, redis), git-initialised so the `git ls-files` path is used. The django re-copy loop did not trigger because the union already exceeded 22,000 files. Duplicate symbol names across copies do not affect build time.
- Cold builds are cold in process only. The OS page cache was warm (the files were just cloned or read in earlier runs) and cannot be purged without sudo, so disk-cold builds would be slower. The cold time includes `git ls-files`.
- p95 over 5 cold runs (3 for scale) is the maximum, so it is a weak estimate. Warm medians and p95 pool 100 samples (60 for scale).
- The machine was not idle. Another agent was working on the repository, with load average about 2.6 to 3.1 on 11 cores at start and end. Expect noise of tens of percent, mostly in the p95 columns.
- `rustc -O` is opt-level 2 without LTO. The app's release profile may be faster. The harness builds graph.rs standalone, not through cargo.
- leo-code is a snapshot of the dirty working tree minus `.git`, `target` and `bench` (so results do not index themselves). It is not pinnable; its numbers drift as the repo changes. egui is read in place from the cargo registry (not a git repo, so it exercises the walk fallback; its warm floor is the failed `git` spawn plus the walk). The other clones are pinned in commits.tsv; delete that file to benchmark current HEADs.
- No `relevant()` task or sample was judged or filtered by hand.

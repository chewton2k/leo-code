# Routing eval

Run 2026-11-28. Lead: claude-sonnet-5-5. Tokens and time are worker turns only (the lead is not logged as a run).
Passed 6/6; expected tier used in 3/6.

| Task | Expected tier | Tiers used (tier/provider) | Expected used | Tokens in / out | Worker time | Result |
|---|---|---|---|---|---|---|
| eval_small_rename | small | small/codex | yes | 17380 / 286 | 14s | pass |
| eval_small_count_todos | small | small/codex | yes | 17116 / 528 | 17s | pass |
| eval_medium_add_function | medium | small/codex | no | 49855 / 555 | 19s | pass |
| eval_medium_fix_stated_cause | medium | small/codex | no | 19222 / 539 | 20s | pass |
| eval_large_unknown_off_by_one | large | medium/claude | no | 41913 / 1533 | 13s | pass |
| eval_parallel_isolated_workers | small | small/codex, small/codex | yes | 35372 / 884 | 36s | pass |

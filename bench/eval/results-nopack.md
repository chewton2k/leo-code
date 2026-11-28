# Routing eval

Run 2026-11-28. Lead: claude-sonnet-5-5. Tokens and time are worker turns only (the lead is not logged as a run).
Passed 6/6; expected tier used in 3/6.

| Task | Expected tier | Tiers used (tier/provider) | Expected used | Tokens in / out | Worker time | Result |
|---|---|---|---|---|---|---|
| eval_small_rename | small | small/codex | yes | 17129 / 315 | 13s | pass |
| eval_small_count_todos | small | small/codex | yes | 32072 / 468 | 15s | pass |
| eval_medium_add_function | medium | small/codex | no | 40183 / 539 | 17s | pass |
| eval_medium_fix_stated_cause | medium | small/codex | no | 17630 / 370 | 15s | pass |
| eval_large_unknown_off_by_one | large | medium/claude | no | 14763 / 1561 | 13s | pass |
| eval_parallel_isolated_workers | small | small/codex, small/codex | yes | 35786 / 865 | 43s | pass |

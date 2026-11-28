# Context packs A/B (2026-11-28)

`bench/eval/run.sh` (packs on, results.md) against `LEO_NO_PACK=1 bench/eval/run.sh` (results-nopack.md). Same six tasks, Sonnet lead, one run per task per arm.

| | Packs on | Packs off |
|---|---|---|
| Passed | 6/6 | 6/6 |
| Worker input tokens, total | 180,858 | 157,563 |
| Worker output tokens, total | 4,325 | 4,118 |
| Worker time, total | 119 s | 116 s |

Packs did not save tokens here: input was 15% higher with them on. The repos have two or three files, so a pack mostly repeats what the worker reads anyway, and one run per arm is inside run-to-run noise (count_todos alone moved 17k to 32k with packs off). This says nothing about large repos, where packs are meant to help; that needs a multi-run A/B on a real codebase before the default changes.

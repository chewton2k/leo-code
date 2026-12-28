# Benchmarks

The charts are in the [README](../README.md#benchmarks). This page has the method and the raw numbers behind them.

## One task with one worker

Each app got the same bug fix in a fresh copy of a small Python repo. A lead agent delegates one worker to fix the bug and run the tests, then reports back. All three apps used Claude Sonnet 5.6, and all nine runs passed.

Three runs per app on December 28, 2026, taking turns: Leo Code b23b35b, T3 Code 0.1.18, Orca 1.4.325 and Claude Code 2.1.358. The machine was an M3 Pro Mac with 18 GB of memory. No app had a window open. T3 Code ran as `t3 serve` and Orca as `orca serve`. Leo ran through its `benchmark_agent_startup` test. Each app's whole process tree was sampled every 250 ms. Memory is phys_footprint, the figure Activity Monitor shows. Tokens come from Claude Code's session logs, counted the same way for every app.

Medians:

| App | Time | Peak memory | Peak RSS | New input | Cache reads | Output | Cost |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Leo Code | 19.2 s | 387 MiB | 912 MiB | 60,702 | 210,746 (78%) | 1,908 | $0.29 |
| T3 Code | 19.9 s | 622 MiB | 1,115 MiB | 100,968 | 206,082 (68%) | 2,351 | $0.38 |
| Orca | 31.1 s | 929 MiB | 1,736 MiB | 93,647 | 334,596 (78%) | 3,858 | $0.38 |

Cost is each run's tokens at Claude Sonnet 5.6 API list prices per million: $2 input, $2.50 and $4 for 5-minute and 1-hour cache writes, $0.10 cache reads and $10 output. A Claude subscription is not billed per token.

Every run:

| App | Time (s) | Peak memory (MiB) | New input | Cache reads | Output |
| --- | --- | --- | --- | --- | --- |
| Leo Code | 18.0, 19.2, 20.9 | 386, 410, 387 | 85,614, 60,511, 60,702 | 133,971, 210,746, 211,087 | 1,849, 1,908, 2,215 |
| T3 Code | 19.9, 15.6, 24.6 | 617, 633, 622 | 113,932, 95,043, 100,968 | 244,600, 201,216, 206,082 | 2,351, 1,790, 3,183 |
| Orca | 41.6, 31.1, 22.9 | 929, 938, 924 | 107,009, 93,647, 92,691 | 381,093, 334,596, 220,610 | 5,415, 3,858, 3,014 |

Leo Code and T3 Code finish in about the same time: their runs overlap.

New input counts uncached input tokens, including cache writes. Cache reads are tokens served from the prompt cache; the share is cache reads out of all input. Every app loads the user's own Claude setup, so these counts depend on the machine's MCP servers, skills and hooks. Orca's time includes starting the agent.

## Launch

One launch per app on the same Mac on December 17, 2026. These numbers cover startup and memory use only, not task speed.

| App | Memory after launch (RSS) | First window or banner |
| --- | --- | --- |
| Leo Code 548b9af | 110.5 MiB | 616 ms |
| T3 Code Beta 0.1.16 | 923.6 MiB | 668 ms |
| Orca 1.4.312 | 698 MiB | 3519 ms |
| Jcode 1.9.0 ¹ | 132.4 MiB | 847 ms |

For desktop apps, timing ends at the first window larger than 500 × 350 pixels. Memory is the median of five process-tree samples taken 4–6 seconds later.

¹ Jcode showed a terminal banner, so its time isn’t directly comparable. Its memory figure may exclude detached helpers.

## Thread switcher

With 500 threads loaded, Leo’s median switcher latency fell from **22.28 ms to 6.16 ms** [between b7910dc and 548b9af](https://github.com/chewton2k/leo-code/compare/b7910dc...548b9af) across 12 trials per version.

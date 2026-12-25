# Benchmarks

The charts are in the [README](../README.md#benchmarks). This page has the method and the raw numbers behind them.

## One task with one worker

Each app got the same bug fix in a fresh copy of a small Python repo. A lead agent delegates one worker to fix the bug and run the tests, then reports back. All three apps used Claude Sonnet 5.5, and all three passed.

One run per app on December 17, 2026: Leo Code 3d6e1ae, T3 Code 0.1.16, Orca 1.4.313 and Claude Code 2.1.351. The machine was an M3 Pro Mac with 18 GB of memory running macOS 27.3. No app had a window open. T3 Code ran as `t3 serve` and Orca as `orca serve`. Leo ran through its `benchmark_agent_startup` test. Each app's whole process tree was sampled every 250 ms. Memory is phys_footprint, the figure Activity Monitor shows. Tokens come from Claude Code's session logs, counted the same way for every app.

| App | Time | Peak memory | Peak RSS | New input | Cache reads | Output |
| --- | --- | --- | --- | --- | --- | --- |
| Leo Code | 13.2 s | 364 MiB | 864 MiB | 49,683 | 187,903 (79%) | 1,421 |
| T3 Code | 20.0 s | 532 MiB | 932 MiB | 108,662 | 195,515 (64%) | 2,681 |
| Orca | 24.5 s | 825 MiB | 1,532 MiB | 88,154 | 156,495 (64%) | 2,193 |

New input counts uncached input tokens, including cache writes. Cache reads are tokens served from the prompt cache. About 177 MiB of Leo's peak is an MCP server from the user's own Claude setup. Orca's time includes starting the agent, and its runtime used 473 MiB before any agent started.

## Launch

One launch per app on the same Mac. These numbers cover startup and memory use only, not task speed.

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

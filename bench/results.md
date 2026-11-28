# MCP result-share benchmark

Claude Code 2.1.332, model `claude-haiku-5-5`, one fake stdio MCP server (`fake_mcp.py`, three tools). Raw per-run rows are in `results.csv`. The wrapped arm does not exist yet, so this measures the two arms that do and the headroom a wrapper could take.

Arm 1 is the default (tool search on). Arm 2 sets `ENABLE_TOOL_SEARCH=false`, which the installed CLI accepts and the docs describe as loading every tool upfront. Tasks a and b ran 3 times per arm. Task c ran 2 times per arm, to stay inside the cap of 18 invocations (17 in the script plus one manual smoke call).

## Per-task medians

"Total input" is input plus cache read plus cache creation tokens, summed over the run. `num_turns` is the CLI's own count, which includes tool-result messages, so it is not the number of model calls.

| Task | Arm | Total input | Output | Cost (USD) | num_turns | MCP calls | Result bytes | Correct |
|---|---|---|---|---|---|---|---|---|
| a, large result | 1 tool search on | 206,074 | 1,985 | 0.0149 | 5 | 3 | 127,497 | 3/3 |
| a, large result | 2 tool search off | 133,664 | 2,234 | 0.0075 | 2 | 1 | 42,499 | 3/3 |
| b, 20-call chain | 1 tool search on | 105,827 | 1,355 | 0.0043 | 22 | 20 | 4,307 | 2/3 |
| b, 20-call chain | 2 tool search off | 120,188 | 1,196 | 0.0043 | 21 | 20 | 4,307 | 3/3 |
| c, ping control | 1 tool search on | 102,114 | 131 | 0.0030 | 3 | 1 | 4 | 2/2 |
| c, ping control | 2 tool search off | 116,628 | 49 | 0.0029 | 2 | 1 | 4 | 2/2 |

Breakdown for the same medians (cache read / cache creation, in tokens): a1 144,392 / 61,674; a2 107,881 / 25,779; b1 93,042 / 12,779; b2 107,886 / 12,298; c1 92,912 / 9,197; c2 107,861 / 8,763. The original task b scorer counted integers anywhere in the reply. The only failure (arm 1, rep 2) could be a scoring artifact because that run did not retain replies. Future runs save the replies and score the final ID list.

## Share of input tokens that are tool results

I estimate this as total input on the task minus total input on the ping control in the same arm, divided by total input on the task. The ping control carries the same fixed context (system prompt, tool definitions, one tiny call), so the difference is mostly the tool results plus any extra turns they caused.

- Task a, arm 2: about 13%. The model made one call, and the 42.5 KB result is about 17,000 tokens, read once. This is the clean case.
- Task a, arm 1: about 50%. The model called `search_issues` three times (the fixture ignores the query, so each call returned the same 42.5 KB), and every earlier result is re-read from cache on each later turn. Part of that is wasted repeat calls, and part is tool-search overhead, so treat 50% as an upper bound.
- Task b, both arms: about 3%. Twenty `get_issue` results total 4.3 KB, about 1,600 tokens. Haiku issued the 20 calls together in one turn, so the chain added almost no model calls and almost no re-reading.

## Cost above the ping control

Subtracting the median ping cost in each arm estimates the extra cost of each task, including output and cached and uncached input across turns. The share divides that difference by the task's median cost.

| Task | Arm | Median cost above ping (USD) | Share of task cost |
|---|---|---|---|
| a | 1 | 0.01194 | 80% |
| a | 2 | 0.00455 | 61% |
| b | 1 | 0.00133 | 31% |
| b | 2 | 0.00135 | 32% |

Task a arm 2's mean cost was $0.06614, or $0.06322 (96%) above the control mean, driven by a $0.18352 outlier. The other three mean cost differences were $0.00960 (a1), $0.00134 (b1) and $0.00136 (b2). Task b already batched the 20 calls in one model turn. A wrapper could still reduce the per-call tool-use output and CLI turns. Relative to ping, task b added about 1,150–1,225 output tokens and 19 CLI-reported turns.

## Verdict

The wrapper remains deferred. The gate requires a 25% cost cut against native on tasks A and B at equal pass rate and at most 15% extra cost on C. Task b's cost above ping exceeds 25% in both arms, so these observations leave the gate open. The ping subtraction measures the full difference between tasks. A wrapped run is needed to learn what fraction the wrapper can remove, its own overhead, and its effect on correctness. [Wrapper experiment design](../docs/code-mode-2.md)

## Caveats

- Three runs per cell (two for c) give medians that are noisy. Task a arm 2 had one outlier run with 12 calls and 217,000 cache-creation tokens, which the median hides.
- Arm 2 has about 14,000 more fixed tokens on the control than arm 1. I did not verify why, but the likely cause is that the switch also loads Claude Code's own deferred built-in tools, so the arms differ by more than the MCP definitions.
- The fixture has three tools, so the tool-definition cost is almost nil. A realistic catalog would favour tool search less than this shows, and favour a wrapper slightly more.
- Task prompts are the ones requested, not the "write to answer.txt" versions in the doc.

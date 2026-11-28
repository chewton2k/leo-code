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

Breakdown for the same medians (cache read / cache creation, in tokens): a1 144,392 / 61,674; a2 107,881 / 25,779; b1 93,042 / 12,779; b2 107,886 / 12,298; c1 92,912 / 9,197; c2 107,861 / 8,763. The one failed correctness check (b, arm 1, rep 2) was scored by a strict id match and I did not keep the reply text, so I do not know if the answer was wrong or only worded oddly.

## Share of input tokens that are tool results

I estimate this as total input on the task minus total input on the ping control in the same arm, divided by total input on the task. The ping control carries the same fixed context (system prompt, tool definitions, one tiny call), so the difference is mostly the tool results plus any extra turns they caused.

- Task a, arm 2: about 13%. The model made one call, and the 42.5 KB result is about 17,000 tokens, read once. This is the clean case.
- Task a, arm 1: about 50%. The model called `search_issues` three times (the fixture ignores the query, so each call returned the same 42.5 KB), and every earlier result is re-read from cache on each later turn. Part of that is wasted repeat calls, and part is tool-search overhead, so treat 50% as an upper bound.
- Task b, both arms: about 3%. Twenty `get_issue` results total 4.3 KB, about 1,600 tokens. Haiku issued the 20 calls together in one turn, so the chain added almost no model calls and almost no re-reading.

A wrapper can only remove the tool-result part of these numbers. So the headroom is roughly 13% to 50% of input tokens on a large-result task and about 3% on a chained task of small records.

## Verdict

Not yet. The gate in docs/code-mode-2.md is that a wrapped arm cuts cost by 25% or more against native on tasks A and B at equal pass rate, and costs at most 15% extra on C. I cannot test the wrapped arm, but the headroom already rules out half of it. On the chain task the result bytes are about 3% of input and the whole run costs under half a cent, so a wrapper cannot reach 25% there, and the model already batches the calls. On the large-result task there is real headroom, from about 13% in the clean one-call case up to about 50% when the model repeats the call, and that is the only place the gate could pass. Even there, the absolute saving on Haiku is under one cent per task, and the wrapper adds its own tool-search turn, which hurts the single-call control (about 100,000 tokens of fixed context dominate every run). I would not build the 400-line wrapper from this. The cheaper step is the `alwaysLoad` and `instructions` change to the `leo` server, which the doc already lists. Revisit the wrapper only if traffic shows leads regularly pulling results above about 10,000 tokens, or repeating large calls, and re-measure with an Opus or Sonnet lead, because Haiku's parallel calling may flatter the chain case.

## Caveats

- Three runs per cell (two for c) give medians that are noisy. Task a arm 2 had one outlier run with 12 calls and 217,000 cache-creation tokens, which the median hides.
- Arm 2 has about 14,000 more fixed tokens on the control than arm 1. I did not verify why, but the likely cause is that the switch also loads Claude Code's own deferred built-in tools, so the arms differ by more than the MCP definitions.
- The fixture has three tools, so the tool-definition cost is almost nil. A realistic catalog would favour tool search less than this shows, and favour a wrapper slightly more.
- Task prompts are the ones requested, not the "write to answer.txt" versions in the doc.

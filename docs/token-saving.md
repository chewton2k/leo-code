# Token saving

## Code Mode

Delegation happens in one script, so worker output is filtered in JavaScript before it reaches the lead.

## 1-hour lead cache

Lead Claude threads request the 1-hour prompt cache instead of 5 minutes. Workers and reviewers ask for 5 minutes, which costs less to write, because they work without long pauses. Model and effort stay fixed per thread so the cache keeps working.

## Context windows

Leo leaves automatic compaction to the provider. It does not trigger a summary when a thread reaches a percentage of its window or when its cache expires. With **Let agents manage their context** enabled, agents can summarize earlier events and retrieve the originals by tag.

## Command output

Leo configures shell hooks for Claude, Codex and Copilot. Claude workers use RTK when installed; leo trims large Claude shell results before they reach the model. Codex uses RTK for supported commands and falls back to leo's compactor. Codex versions with session hook trust support can activate leo's own hook automatically. Copilot workers use leo's compactor. Antigravity's command output is not compacted.

## Short replies

Agents of every provider are asked to answer tersely. On by default; turn it off in Settings > General.

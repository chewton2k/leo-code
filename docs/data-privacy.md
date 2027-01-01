# Data and privacy

Leo keeps its data in `~/Library/Application Support/leo-code`, or in `LEO_DATA_DIR` if set:

- `state.json` — projects, thread metadata and settings
- `threads/<id>.jsonl` — one transcript per thread
- `memory/<project>.json` — bounded per-project memory, swarm blackboard entries and worker routing trajectories (secret-filtered; clearable in Settings → Agents)
- `pr-answers.json` — what agents answered about your newest 30 pull requests, without keys it recognizes
- `logs/leo-YYYYMMDD.jsonl` — event log
- `mcp/phone-devices` — each paired device's name, level, whether it may use terminals, last connection and a SHA-256 fingerprint of its key, not the key itself
- `mcp/tailnet/` — only with phone access: this device's Tailscale keys and state
- `mcp/push-vapid`, `mcp/push-subs` — only with phone notifications: the key that signs alerts and the phones that asked for them
- `editor-drafts.json` — code edits that were not on disk when you quit; removed once nothing is unsaved
- `threads/<id>.damaged-*.jsonl` — the original of a transcript that could not be fully read; deleted with its thread

After an update, the old version stays next to the app as `Leo Code (previous).app` until the new one has run for a few seconds. If an update will not open, open that copy.

The Claude Code, Codex, Antigravity and GitHub Copilot CLIs send task context to their providers using your accounts. Enabling task-based routing can send work to any provider you have turned on. The pull request and issue lists come from GitHub through your own `gh` sign-in. Leo checks GitHub for updates. Set `LEO_NO_UPDATE=1` to disable update checks. Treat local transcripts and logs as private project data.

Phone access is off unless you turn it on in Settings → Environments. A bundled helper then joins your tailnet as its own device, listens on port 47433 and passes each connection to Leo over loopback. The helper's log upload to Tailscale is turned off. If a phone turns notifications on, alerts go out through its browser's push service (Apple's on iPhone), encrypted so only that phone can read them. See [phone access](phone.md).

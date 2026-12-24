# Data and privacy

Leo keeps its data in `~/Library/Application Support/leo-code`, or in `LEO_DATA_DIR` if set:

- `state.json` — projects, thread metadata and settings
- `threads/<id>.jsonl` — one transcript per thread
- `memory/<project>.json` — bounded per-project memory, swarm blackboard entries and worker routing trajectories (secret-filtered; clearable in Settings → Agents)
- `logs/leo-YYYYMMDD.jsonl` — event log
- `mcp/phone-token-hash` — a SHA-256 fingerprint of the phone pairing token, not the token itself
- `mcp/tailnet/` — only with the built-in Tailscale connection: this device's Tailscale keys and state
- `editor-drafts.json` — code edits that were not on disk when you quit; removed once nothing is unsaved
- `threads/<id>.damaged-*.jsonl` — the original of a transcript that could not be fully read; deleted with its thread

After an update, the old version stays next to the app as `Leo Code (previous).app` until the new one has run for a few seconds. If an update will not open, open that copy.

The Claude Code and Codex CLIs send task context to their providers using your accounts. Enabling task-based routing can send work to both providers. Leo checks GitHub for updates. Set `LEO_NO_UPDATE=1` to disable update checks. Treat local transcripts and logs as private project data.

Phone access is off unless you turn it on in Settings → Phone. It then listens on this Mac's Tailscale address, port 47433, and on no other. With "Connect without the Tailscale app" on and the app not running, a bundled helper joins your tailnet, listens there on the same port and passes each connection to Leo over loopback. The helper's log upload to Tailscale is turned off. See [phone access](../README.md#from-your-phone).

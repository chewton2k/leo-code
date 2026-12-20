# Data and privacy

Leo keeps its data in `~/Library/Application Support/leo-code`, or in `LEO_DATA_DIR` if set:

- `state.json` — projects, thread metadata and settings
- `threads/<id>.jsonl` — one transcript per thread
- `memory/<project>.json` — bounded per-project memory, swarm blackboard entries and worker routing trajectories (secret-filtered; clearable in Settings → Agents)
- `logs/leo-YYYYMMDD.jsonl` — event log

The Claude Code and Codex CLIs send task context to their providers using your accounts. Enabling task-based routing can send work to both providers. Leo checks GitHub for updates. Set `LEO_NO_UPDATE=1` to disable update checks. Treat local transcripts and logs as private project data.

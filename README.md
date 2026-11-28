<img src="assets/icon-mark.svg" width="64" height="64" alt="">

# leo

leo runs Claude Code and Codex agents on your repositories in one native window. Agents can hand work to each other across providers.

## Requirements

- macOS 13 or later
- Rust stable
- `claude` and `codex` CLIs installed and signed in
- Optional `gh` for pull requests and `rtk` for leaner worker output

## Run

```sh
cargo run
```

leo stores its data in `~/Library/Application Support/leo-code`. Set `LEO_DATA_DIR` to use another directory.

## Build an app

```sh
cargo build --release && scripts/bundle-macos.sh && open target/leo.app
```

## How it works

The window and agent core run in a single process, so there is no daemon to reconnect to. Claude runs one process per active thread and reaps it after 10 idle minutes. Codex uses one shared app-server.

Agents delegate through `leo_run`, a Code Mode MCP tool that runs JavaScript in an embedded QuickJS sandbox. The small and medium tiers go to Codex, and the large tier goes to Claude Opus.

Auto mode asks only before risky commands or edits outside the project. Ask mode asks for everything.

## Keyboard

| Shortcut | Action |
| --- | --- |
| Cmd+N | New thread |
| Cmd+O | Open project |
| Cmd+Enter | Send |
| Esc | Stop |
| ``Ctrl+` `` | Terminal |
| Cmd+D | Changes |

Closing the window hides leo and lets agents keep working. Cmd+Q stops them.

## Measurements

Pending: filled in by the release measurement run.

## License

Inter and JetBrains Mono are licensed under the SIL Open Font License. The font and license files are in `assets/fonts`.

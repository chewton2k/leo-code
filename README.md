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

The window and the agent core run in one process, so there is no daemon to reconnect to. Claude runs one process per active thread and is stopped after 10 idle minutes; the next message resumes it. Every Codex thread shares one `codex app-server`.

Agents hand work to each other through one tool, `leo_run`: the agent writes a short JavaScript program against a small `leo` API (delegate, wait, cancel), it runs in an embedded QuickJS sandbox, and only the program's result comes back. Workers see only their task and start without your personal MCP servers.

| Tier | Runs on | Use it for |
| --- | --- | --- |
| small | a cheap Codex model, high effort | checkable mechanical work: search, renames, running tests |
| medium (default) | Claude Sonnet, medium effort | normal multi-file work |
| large | Claude Opus, high effort | design, debugging an unknown cause, security-sensitive work, anything a smaller tier failed |

Codex model names come from the app-server's own model list. When the Codex plan window is 90% used, small and medium work goes to Claude instead. Only top-level threads can delegate.

Every agent works on its own inside its provider's sandbox; leo asks you only before risky commands (such as `rm -rf` or a force push) or edits outside the project. Pick the model and effort per thread; they stay fixed so its prompt cache keeps working. Each thread's header shows the tokens it was billed, and the sidebar shows the Codex plan window.

## Keyboard

| Shortcut | Action |
| --- | --- |
| Cmd+N | New thread |
| Cmd+O | Open project |
| Cmd+Enter | Send |
| Esc | Stop |
| ``Ctrl+` `` | Terminal |
| Cmd+D | Changes |
| Cmd+J | Next agent waiting for you |

Closing the window hides leo and lets agents keep working. Cmd+Q stops them.

## Testing

```sh
cargo test -- --test-threads=2                       # unit tests
cargo test e2e -- --ignored --test-threads=1         # real Claude and Codex, a few cheap tokens
cargo build --release && usertest/run.sh <out-dir>   # scripted user builds an app through the UI
```

`usertest/run.sh` launches the release build with `LEO_SCRIPT`, which feeds real keyboard and pointer events into the window. The script opens a fresh repository and has a Claude lead build a small todo CLI, with a Codex worker writing its tests. It commits the result from the Changes panel, lets a Codex lead extend the app on its own, stops a turn with Esc, asks the other provider for a review, and jumps with Cmd+J to an agent paused on a risky command. Then it quits and relaunches to check that history survived and that no agent process is left behind.

## Measurements

Pending: filled in by the release measurement run.

## License

Inter and JetBrains Mono are licensed under the SIL Open Font License. The font and license files are in `assets/fonts`.

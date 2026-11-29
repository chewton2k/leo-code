<img src="assets/icon-mark.svg" width="64" height="64" alt="">

# Leo Code

Leo Code is a native macOS app that runs Claude Code and Codex agents on your repositories and lets them hand work to each other. The window and the agent core are one process, so there is no daemon and no "lost connection" state. Leo Code wraps the official `claude` and `codex` CLIs, using the accounts you are already signed into.

## Install and run

leo needs a Mac with Apple Silicon and macOS 13 or later.

**Option 1: terminal (recommended).** Downloads the latest release, checks its checksum and app
code signature, and puts `Leo Code.app` in `/Applications` (or `~/Applications` if that is not writable).
Run it again to reinstall.

```sh
curl -fsSL https://github.com/chewton2k/leo-code/releases/latest/download/install.sh | sh
```

A download made with curl carries no quarantine flag, so leo opens without the
"unidentified developer" prompt.

**Option 2: download.** Get `leo-aarch64-apple-darwin.app.tar.gz` from
[Releases](https://github.com/chewton2k/leo-code/releases/latest), then:

```sh
tar -xzf leo-aarch64-apple-darwin.app.tar.gz
mv "Leo Code.app" /Applications/
xattr -dr com.apple.quarantine "/Applications/Leo Code.app"
```

leo is ad-hoc signed and not notarized, so a browser download needs that `xattr` line (or
Control-click `Leo Code.app` in Finder and choose **Open** once).

leo checks GitHub on startup and every six hours. It installs verified updates
automatically when it can write to the folder containing `Leo Code.app` and prompts
you to restart. Use **Settings > About** to check now or change automatic installation.
Set `LEO_NO_UPDATE=1` to disable checks for local development or scripted runs.

To build from source, run these commands from the repository root.

```sh
cargo build --release
scripts/bundle-macos.sh && open "target/Leo Code.app"   # optional: build a .app bundle
```

Or run directly with `cargo run`. leo needs `claude` and/or `codex` on your PATH, or a path set in Settings > Providers. `gh` (pull requests) and `rtk` (see Token saving) are optional.

## How orchestration works

A lead thread delegates through one tool, `leo_run`. The lead writes a short JavaScript program against a small `leo` API (`delegate`, `wait`, `waitAll`, `status`, `cancel`). It runs in an embedded QuickJS sandbox with no filesystem or network access, and only the program's result goes back into the lead's context. Only top-level threads can delegate.

The lead picks a tier by difficulty, and leo picks the model:

| Tier | Default route | Use it for |
| --- | --- | --- |
| small | Codex, cheap model, high effort | checkable mechanical work: searches, renames, test runs |
| medium (default) | Claude Sonnet 5.5, medium effort | normal multi-file work |
| large | Claude Opus 5.5, high effort | design, unknown-cause debugging, security-sensitive work, anything a smaller tier failed |

A lead can pass `provider: "claude"` or `"codex"` to override. Forcing Claude gives small = Haiku 5.5 (medium effort); forcing Codex gives the tier's Codex model. The tool's instructions tell the lead to retry a failed worker once with a fresh worker one tier up; leo itself only reroutes on a spent Codex plan.

- **Fallback to Claude.** When your Codex plan window reaches the Settings threshold (90% by default), small work routes to Claude instead. If a Codex worker hits its usage limit mid-task, leo moves that task to Claude.
- **Worktrees.** `isolate: true` runs a worker in its own git worktree and branch, for workers that edit files in parallel. The result carries the branch name and you merge with git.
- **Lean workers.** Workers see only their task. They start without your MCP servers or personal Claude settings, and their command output is compacted (see Token saving).
- **Limits.** Settings caps workers per thread (2, 4 or 8) and agent processes app-wide (4, 10 or 20). Claude runs one process per active thread and closes it after 5, 10 or 30 idle minutes; the next message resumes it. All Codex threads share one `codex app-server`.

## Safety gate

Agents run inside the provider's own OS sandbox, which is the first layer. Every shell command and file edit then passes leo's gate (`src/gate.rs`), judged per shell segment, including nested `sh -c` and `eval`:

| Verdict | What happens | Examples |
| --- | --- | --- |
| Block | Never runs; the agent is told why and keeps going | `sudo`, `curl ... \| sh`, `dd if=`, `diskutil`, `shutdown`, `launchctl`, `gh repo delete`, `rm -rf ~` or outside the project, reading `~/.ssh`, editing `~/.zshrc` |
| Ask | Waits for you to approve | `git push --force`, `git reset --hard`, `git rebase`, `git clean -f`, `rm -rf` inside the project, `find -delete`, `DROP TABLE`, `npm publish`, edits outside the project or to `.git/hooks`, `.env`, `.claude`, `.codex` |
| Allow | Runs | everything else, such as `cargo test`, `git status`, `git push -u origin feature`, `rm -rf node_modules` and other well-known cache folders by bare name |

The gate is a lexical scan, not a shell parser. Treat it as a backstop, not a guarantee.

## Token saving

- **Code Mode.** Delegation happens in one script, so worker output is filtered in JavaScript before it reaches the lead.
- **1-hour lead cache.** Lead Claude threads ask for the 1-hour prompt cache instead of 5 minutes. Workers keep the default. Model and effort stay fixed per thread so the cache keeps working.
- **Compact on a cold cache.** Past a size threshold (50k, 100k or 200k tokens), a cold lead thread is compacted before your next message so the whole history is not re-billed. While the Claude process is alive, Claude's `idleCompaction` does this. After the process was closed and the cache went cold, leo sends `/compact` to Claude or `thread/compact/start` to Codex first, then your message. Both are on by default and can be turned off in Settings > Agents.
- **Command output.** Leo configures shell hooks for both providers. Claude workers use RTK when installed, and Leo trims large Claude shell results before they reach the model. Codex uses RTK for supported commands and falls back to Leo's compactor. Codex versions with session hook trust support can activate Leo's own hook automatically.
- **Short replies.** Agents of both providers are asked to answer tersely. On by default; turn it off in Settings > General.
- **MCP-server wrapper deferred.** In the Haiku benchmark, the 20-call chain cost about $0.0013 more than ping in either arm, around 31% to 32% of the median chain cost. This difference includes extra output and input processed on additional turns. Testing the 25% cost target requires a wrapped arm. The benchmark led to keeping `leo_run` loaded. [Benchmark results](bench/results.md)

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| Cmd+N | New thread |
| Cmd+O | Open project |
| Cmd+Enter | Send |
| Esc | Close overlay or settings, or stop the running turn |
| Cmd+J | Next agent waiting for you |
| Cmd+D | Changes |
| Ctrl+` | Terminal |
| Cmd+, | Settings |
| Cmd+K | Command palette |
| Cmd+B | Toggle sidebar |
| Cmd+F | Filter threads and projects |
| Ctrl+Tab | Next thread |
| Ctrl+Shift+Tab | Previous thread |
| Cmd+/ | Toggle shortcuts |
| Ctrl+O | Show thinking and tool output |

Closing the window hides leo and lets agents keep working. Cmd+Q stops them.

Open **Agents** in the sidebar or search for **Agents overview** in the command palette to see approvals, failures, running agents and finished results across projects. Select a row to open its thread.

## Settings

- **General**: model and effort for new threads, and theme.
- **Providers**: enable or disable Claude and Codex, set a CLI path, default model and effort, check install and sign-in state.
- **Agents**: idle close time, the 1-hour cache and cold-cache compaction, workers per thread, the Codex fallback threshold, the process cap, the tier table, notifications, and keeping the Mac awake while agents work.
- **Shortcuts**: the table above.
- **About**: version, where leo keeps your threads, and Copy diagnostics.

## Testing

```sh
cargo test -- --test-threads=2                 # tests without live providers
cargo test e2e -- --ignored --test-threads=1   # real Claude and Codex; spends a few cheap tokens
cargo build --release
usertest/run.sh <out-dir>                      # a scripted user builds a todo app through the UI, then relaunches
usertest/run-all.sh <out-dir>                  # the ut*.txt scenarios: swarm, failed worker, quit mid-swarm, same file, output flood, steering
LEO_BIN=/path/to/leo-code usertest/run.sh <out-dir>   # test another binary
bench/run.sh                                   # MCP result-share benchmark; writes bench/results.csv
```

The user tests launch the release build with `LEO_SCRIPT`, which feeds real keyboard and pointer events into the window, and each scenario gets a fresh repository and data folder. They use real providers and write a per-step report with screenshots. The todo-app test checks for surviving agent processes after each quit. `bench/run.sh` also calls the real `claude` CLI.

## Measurements

Release build, Apple M3 Pro, 18 GB, macOS 27.3, 2026-11-28. Reproduce with `scripts/bench-perf.sh` (7 launches; no agent turns, no network).

| | leo |
|---|---|
| Binary | 17.2 MB |
| First frame (exec to first painted frame, in-process timer) | 127–134 ms, warm and cold-ish alike |
| Idle CPU, 10 s, no agent running | 0.00–0.01%, no idle wakeups seen |
| Idle memory, Activity Monitor "Memory" (phys_footprint) | 71–73 MB (103 MB RSS) |
| A 3,000-message thread open | about the same as idle; only visible messages are drawn |

Each active Claude thread uses its own `claude` process and Codex threads share one `codex app-server` process. leo closes idle Claude processes after the time set in Settings. While an agent is working, leo repaints for the activity indicator, so its own footprint rises (macOS keeps recent GPU memory counted while an app draws). `scripts/bench-perf.sh` prints the hardware it ran on, so results can be compared across machines.

## Data and privacy

leo keeps its data in `~/Library/Application Support/leo-code`, or in `LEO_DATA_DIR` if set:

- `state.json`: projects, thread metadata and settings.
- `threads/<id>.jsonl`: one transcript per thread.
- `logs/leo-YYYYMMDD.jsonl`: event log.

leo sends nothing anywhere itself. Your prompts and code travel only through the `claude` and `codex` CLIs, under your own accounts. Logs and Settings > About > Copy diagnostics hold versions, counts and recent log lines, never prompts or tokens.

## Known gaps in v1

- Codex compaction (`thread/compact/start`) is implemented but not verified against a live cold-cache Codex session.
- Linux and Windows are not supported. leo is macOS-only until a later release.
- The MCP-server wrapper is deferred, per the benchmark above.
- The safety gate is lexical and can be fooled by unusual shell syntax. The provider sandboxes are the stronger boundary.

## License

Inter and JetBrains Mono are licensed under the SIL Open Font License. The font and license files are in `assets/fonts`.

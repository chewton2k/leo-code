<img src="assets/icon-mark.svg" width="64" height="64" alt="">

# Leo Code

Run Claude Code and Codex in a native Mac workspace. Keep separate drafts for parallel tasks, inspect tool calls, and review or undo changes before you commit.

![Leo Code switching threads, inspecting a command and restoring a checkpoint in a sample project](assets/leo-demo.gif)

## Install

You need an Apple Silicon Mac running macOS 13 or later. Install and sign in to Claude Code, Codex, or both. Leo uses your existing CLI accounts.

```sh
curl -fsSL https://github.com/chewton2k/leo-code/releases/latest/download/install.sh | sh
```

The installer checks the download and installs **Leo Code.app** in your Applications folder. The app is ad-hoc signed and isn’t notarized. You can also [download a release](https://github.com/chewton2k/leo-code/releases/latest) or [build from source](docs/testing.md).

## Start a task

1. Press **⌘O** to open a project and **⌘N** to start a thread. Choose your model and send a request with **⌘Enter**.
2. Ask for parallel work in separate Git worktrees. Workers inherit the thread’s model and effort unless you enable **Choose models by task** in Settings → Agents.
3. Use **⌘J** to jump to an agent waiting for you. Expand a tool call to inspect its output, then open **Changes** with **⌘D** to review the diff.

Press **⌘K** for commands or **⌘/** for shortcuts. Closing the window keeps agents running. **⌘Q** stops them.

## Benchmarks

One launch per app on an M3 Pro Mac with 18 GB of memory running macOS 27.3. These numbers measure startup and memory use. They don’t measure how fast an agent completes a coding task.

| App | Memory after launch (RSS) | First window or banner |
| --- | --- | --- |
| Leo Code 548b9af | 110.5 MiB | 616 ms |
| T3 Code Beta 0.1.16 | 923.6 MiB | 668 ms |
| Orca 1.4.312 | 698 MiB | 3519 ms |
| Jcode 1.9.0 ¹ | 132.4 MiB | 847 ms |

For desktop apps, timing ends at the first window larger than 500 × 350 pixels. Memory is the median of five process-tree samples taken 4–6 seconds later.

¹ Jcode showed a terminal banner, so its time isn’t directly comparable. Its memory figure may exclude detached helpers.

With 500 threads loaded, Leo’s median switcher latency fell from **22.28 ms to 6.16 ms** [between b7910dc and 548b9af](https://github.com/chewton2k/leo-code/compare/b7910dc...548b9af) across 12 trials per version.

## Guides

| Guide | What you’ll find |
| --- | --- |
| [Orchestration](docs/orchestration.md) | Code Mode, model selection, worktrees and concurrency |
| [Safety gate](docs/safety-gate.md) | block / ask / allow rules and examples |
| [Token saving](docs/token-saving.md) | caching, compaction, command trimming |
| [Testing](docs/testing.md) | unit, e2e, user tests, build flags |
| [Data & privacy](docs/data-privacy.md) | what leo stores and where |

## License

Inter and JetBrains Mono are licensed under the SIL Open Font License. Font and license files are in `assets/fonts`.

<img src="assets/icon-mark.svg" width="64" height="64" alt="">

# Leo Code

**A native Mac app for running Claude Code, Codex, Antigravity and GitHub Copilot agents side by side.** Give one agent a task, let it hand parts to others, and see everything they do before it reaches your branch.

![Leo Code in a sample project: typing a task, Claude editing the code, the tests passing, reading the diff, then committing, pushing and opening a pull request from one button](assets/leo-demo.gif)

<sub>A real run on a sample project, with the waiting sped up.</sub>

## Install

You need an Apple Silicon Mac running macOS 13 or later, with at least one of Claude Code, Codex, Antigravity or GitHub Copilot installed and signed in. Copilot support is new and has had the least testing.

```sh
curl -fsSL https://github.com/chewton2k/leo-code/releases/latest/download/install.sh | sh
```

The installer checks the download and installs **Leo Code.app** in your Applications folder. The app is ad-hoc signed and isn’t notarized. You can also [download a release](https://github.com/chewton2k/leo-code/releases/latest) or [build from source](docs/testing.md).

## Why Leo

- **Light and quick.** Leo is written in Rust, with no Electron and no background server. In a one-run test against T3 Code and Orca, it used the least memory and finished first.
- **Spends fewer tokens.** A lead agent delegates through one tool, and only each worker's result comes back into its context, not the worker's whole session. Long command output is trimmed before the model reads it.
- **Uses the accounts you already have.** Sign in to Claude Code, Codex, Antigravity or Copilot, in any mix. What is left of each plan stays in view. Turn on auto-switch and Leo moves to another provider when one runs out.
- **Keeps you in charge.** A safety gate blocks commands such as `sudo` and `rm -rf ~`, and asks you before risky ones such as a force push, even when a thread runs freely. You review the diff, undo a turn, or bring a worker's changes into your folder when you are ready.

## What you get

- **Projects with several repos:** open the folder that holds them, and an agent can work across all of them in one thread
- **Pull requests and Issues** from every open project in one list, with checks, reviews and comments
- **Parallel agents** in their own Git worktrees, with their tool calls open to inspect
- **Try two:** give one task to two models, compare the diffs, keep the better one
- **Captains:** standing agents with a role, ready across your projects
- **Project memory** that carries decisions and past failures into new work
- **Changes, Git history, commit and pull request** without leaving the app, and one click to open the folder in your own editor
- **Scheduled tasks** that start a thread at the time you set
- **Preview** of a local server or HTML file beside the thread
- **Your phone:** you can also use [Tailscale](docs/phone.md) to read, message and approve your agents, start threads and add projects from your phone, use your Mac's terminals once you turn that on, and get told when one needs you

## Benchmarks

### One task with one worker

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/bench-agent-task-dark.svg">
  <img src="assets/bench-agent-task-light.svg" width="760" alt="Agent task, median of three runs: Leo Code took 19.2 s, peaked at 387 MiB, used 60.7k new input tokens and cost $0.29 at API prices; T3 Code took 19.9 s, 622 MiB, 101.0k and $0.38; Orca took 31.1 s, 929 MiB, 93.6k and $0.38">
</picture>

### Launch

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/bench-launch-dark.svg">
  <img src="assets/bench-launch-light.svg" width="760" alt="Launch: Leo Code used 110 MiB and showed its window in 616 ms; T3 Code 924 MiB and 668 ms; Orca 698 MiB and 3,519 ms; Jcode 132 MiB and 847 ms">
</picture>

One Mac: the agent task is the median of three runs per app, launch is one run. See [method and raw numbers](docs/benchmarks.md).

## Documentation

| Guide | What you’ll find |
| --- | --- |
| [Orchestration](docs/orchestration.md) | delegation, model choice, worktrees and limits |
| [Token saving](docs/token-saving.md) | caching, context and command trimming |
| [Safety gate](docs/safety-gate.md) | what is blocked, what asks, what runs |
| [Phone access](docs/phone.md) | pairing, who gets in and the API |
| [Data & privacy](docs/data-privacy.md) | what Leo stores and where |
| [Benchmarks](docs/benchmarks.md) | method and raw numbers |
| [Testing](docs/testing.md) | building from source and running the tests |

## License

Leo Code is licensed under the [Apache License 2.0](LICENSE.md). Copyright 2026 Charlton Shih.

Inter and JetBrains Mono are licensed under the SIL Open Font License. Font and license files are in `assets/fonts`.

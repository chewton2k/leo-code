<img src="assets/icon-mark.svg" width="64" height="64" alt="">

# Leo Code

**A native Mac app for running Claude Code, Codex, Antigravity and GitHub Copilot agents side by side.** Give one agent a task, let it hand parts to others, and see everything they do before it reaches your branch.

![Leo Code in a sample project: typing a task, Claude editing the code, the tests passing, reading the diff, then committing, pushing and opening a pull request from one button](assets/leo-demo.gif)

<sub>A real run on a sample project, with the waiting sped up.</sub>

## Why Leo

- **Light and quick.** Leo is written in Rust, with no Electron and no background server. In a one-run test against T3 Code and Orca, it used the least memory and finished first.
- **Spends fewer tokens.** A lead agent delegates through one tool, and only each worker's result comes back into its context, not the worker's whole session. Long command output is trimmed before the model reads it.
- **Uses the accounts you already have.** Sign in to Claude Code, Codex, Antigravity or Copilot, in any mix. What is left of each plan stays in view. Turn on auto-switch and Leo moves to another provider when one runs out.
- **Keeps you in charge.** A safety gate blocks commands such as `sudo` and `rm -rf ~`, and asks you before risky ones such as a force push, even when a thread runs freely. You review the diff, undo a turn, or bring a worker's changes into your folder when you are ready.

## How a task goes

Click a step to see it.

<details>
<summary><b>1. Ask for a change</b>, or start from a GitHub issue</summary>
<br>

Open a project and describe the task. Pick a model or leave it on Auto. The agent works in your folder or in a separate copy, and it can hand parts to other agents. When it finishes, Leo runs your project’s check command, if it has one, and shows the result under the answer.

<img src="assets/flow-check.webp" width="900" alt="A finished task: the request, the commands Claude ran, its answer, Checks passed, and 2 files changed. The Overview card beside it has a Commit, push and PR button">

</details>

<details>
<summary><b>2. Read what changed</b></summary>
<br>

Open the diff for this thread. You can comment on a line, stage or discard one part of a file, or undo the whole turn.

<img src="assets/flow-diff.webp" width="900" alt="The Changes view: two changed files on the left, one line of forecast.py replaced on the right, with Stage and Discard buttons">

</details>

<details>
<summary><b>3. Commit, push and open the pull request</b> with one button</summary>
<br>

Leo writes the commit message, pushes the branch and opens the pull request, which then stays beside the thread with its checks. To stop earlier, choose Commit or Commit & push from the button's menu.

<img src="assets/flow-pr.webp" width="900" alt="The new pull request open beside the thread, with its tests passed, a description and a Merge button">

</details>

<details>
<summary><b>4. Review a pull request</b>, yours or someone else's</summary>
<br>

Press Review and an agent reads the change for bugs, security holes and broken callers. It rates each finding critical, high, medium or low. Only you see the review unless you post it.

<img src="assets/flow-review.webp" width="900" alt="A review that found 2 critical and 2 high problems, each with its file, an explanation and a suggested change, and a Fix all 4 button">

</details>

<details>
<summary><b>5. Fix what it found</b></summary>
<br>

Fix one finding or all of them. Leo commits the fix on your Mac, and nothing reaches GitHub until you press Push. It can also fix failed checks and merge conflicts this way.

<img src="assets/flow-fix.webp" width="900" alt="The same pull request with 1 fix ready, and Merge and Push buttons">

</details>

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

## Install

You need an Apple Silicon Mac running macOS 13 or later, with at least one of Claude Code, Codex, Antigravity or GitHub Copilot installed and signed in. Copilot support is new and has had the least testing.

```sh
curl -fsSL https://github.com/chewton2k/leo-code/releases/latest/download/install.sh | sh
```

The installer checks the download and installs **Leo Code.app** in your Applications folder. The app is ad-hoc signed and isn’t notarized. You can also [download a release](https://github.com/chewton2k/leo-code/releases/latest) or [build from source](docs/testing.md).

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

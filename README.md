<img src="assets/icon-mark.svg" width="64" height="64" alt="">

# Leo Code

Run Claude Code and Codex in a native Mac workspace. Keep separate drafts for parallel tasks, inspect tool calls, and review or undo changes before you commit.

![Leo Code running a Claude Code task in a sample project: typing the request, watching the commands and edit, reading the answer, reviewing the diff and opening the CPU graph](assets/leo-demo.gif)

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
4. Open the globe tab in the right panel to see a local server (`localhost:3000`) or an HTML file beside the thread. HTML files in replies also have a **Preview** button.

Press **⌘K** for commands or **⌘/** for shortcuts. Closing the window keeps agents running. **⌘Q** stops them.

## From your phone

With [Tailscale](https://tailscale.com) on the Mac and the phone, turn on **Settings → Phone**, press **Pair a phone** and scan the code with the phone's camera (the link is also copied). Opening the address without that link shows nothing. You can read your agents, send them messages, stop them, and approve or deny commands. Approvals need **Command approvals** set to **Ask first**.

Without the Tailscale app on the Mac, also turn on **Connect without the Tailscale app**. A bundled helper then joins your tailnet as a separate device named `leo-<computer name>`; press **Sign in to Tailscale** once, and remove the device in the Tailscale admin console when you no longer want it.

It is off by default. When on, Leo listens on this Mac's Tailscale address, port 47433, and serves that page and the JSON API below. Tailscale encrypts the connection; the listener itself speaks plain HTTP. It needs Tailscale's usual IPv4 and IPv6 addresses.

The Mac must be awake. macOS may ask you to allow incoming connections.

### Who gets in

- Only another device on your tailnet. Anything else, this Mac included, is disconnected without a reply.
- Every `/api/` request needs `Authorization: Bearer <token>`. The pairing link carries the token after `#`. **Pair a phone** signs out every phone paired so far.
- Leo keeps only a fingerprint of the token on disk. It blocks commands naming the folder that holds it when the agent has to ask Leo first. Codex runs commands inside its sandbox without asking, and the check reads command text, so it is not a sandbox of its own.
- The link stays on the clipboard until you copy something else, where any program on the Mac can read it.
- The page speaks plain HTTP, so it cannot tell Leo apart from another program that takes port 47433 while Leo is closed. Make a new pairing link if that happens.
- Anyone holding the link on your tailnet can read your chats, send messages and approve commands.

### API

| Request | Body | Result |
| --- | --- | --- |
| `GET /api/threads` | | `{api: 1, threads: [{id, parent, project, title, provider, status}]}` |
| `GET /api/threads/{id}?rev=…` | | `{thread, rev, items}`; `items` is null when `rev` has not changed. `thread` adds `busy`, `workers` and `queue` |
| `POST /api/threads/{id}/messages` | `{"text": "…", "id": "…"}` | 202; queued if the agent is busy. A repeated `id` (64 characters at most, last 64 messages, until Leo restarts) is not sent twice |
| `POST /api/threads/{id}/stop` | | 202; stops the agent and its workers |
| `POST /api/threads/{id}/approvals/{item}` | `{"allow": true}` or `{"answers": [["…"]]}` | 202; `{"allow": false}` skips a question |

An item is `{id, kind, text, detail, diff, attachments, thread, question, questions, waiting, answer}`. A waiting approval carries everything the Mac shows (providers cut commands at 8 KB); long text elsewhere is cut. Only the newest items are sent, at most 100, plus anything still waiting.

Errors: 400 wrong request or a `/leo:` command, 401 bad token, 403 turned off, 404 no such thread or item, 409 already answered, expired or the provider is turned off, 413 body over 64 KB, 431 headers over 8 KB.

There is no way to create threads or projects, open a terminal or read files through this API.

## Benchmarks

### One task with one worker

Each app got the same bug fix in a fresh copy of a small Python repo. A lead agent delegates one worker to fix the bug and run the tests, then reports back. All three apps used Claude Sonnet 5.5, and all three passed.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/bench-agent-task-dark.svg">
  <img src="assets/bench-agent-task-light.svg" width="760" alt="Agent task: Leo Code took 13.2 s, peaked at 364 MiB and used 49.7k new input and 1.4k output tokens; T3 Code took 20.0 s, peaked at 532 MiB and used 108.7k and 2.7k; Orca took 24.5 s, peaked at 825 MiB and used 88.2k and 2.2k">
</picture>

<details>
<summary>Method and raw numbers</summary>

One run per app on December 17, 2026: Leo Code 3d6e1ae, T3 Code 0.1.16, Orca 1.4.313 and Claude Code 2.1.351. The machine was an M3 Pro Mac with 18 GB of memory running macOS 27.3. No app had a window open. T3 Code ran as `t3 serve` and Orca as `orca serve`. Leo ran through its `benchmark_agent_startup` test. Each app's whole process tree was sampled every 250 ms. Memory is phys_footprint, the figure Activity Monitor shows. Tokens come from Claude Code's session logs, counted the same way for every app.

| App | Time | Peak memory | Peak RSS | New input | Cache reads | Output |
| --- | --- | --- | --- | --- | --- | --- |
| Leo Code | 13.2 s | 364 MiB | 864 MiB | 49,683 | 187,903 (79%) | 1,421 |
| T3 Code | 20.0 s | 532 MiB | 932 MiB | 108,662 | 195,515 (64%) | 2,681 |
| Orca | 24.5 s | 825 MiB | 1,532 MiB | 88,154 | 156,495 (64%) | 2,193 |

New input counts uncached input tokens, including cache writes. Cache reads are tokens served from the prompt cache. About 177 MiB of Leo's peak is an MCP server from the user's own Claude setup. Orca's time includes starting the agent, and its runtime used 473 MiB before any agent started.

</details>

### Launch

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/bench-launch-dark.svg">
  <img src="assets/bench-launch-light.svg" width="760" alt="Launch: Leo Code used 110 MiB and showed its window in 616 ms; T3 Code 924 MiB and 668 ms; Orca 698 MiB and 3,519 ms; Jcode 132 MiB and 847 ms">
</picture>

<details>
<summary>Method and raw numbers</summary>

One launch per app on the same Mac. These numbers cover startup and memory use only, not task speed.

| App | Memory after launch (RSS) | First window or banner |
| --- | --- | --- |
| Leo Code 548b9af | 110.5 MiB | 616 ms |
| T3 Code Beta 0.1.16 | 923.6 MiB | 668 ms |
| Orca 1.4.312 | 698 MiB | 3519 ms |
| Jcode 1.9.0 ¹ | 132.4 MiB | 847 ms |

For desktop apps, timing ends at the first window larger than 500 × 350 pixels. Memory is the median of five process-tree samples taken 4–6 seconds later.

¹ Jcode showed a terminal banner, so its time isn’t directly comparable. Its memory figure may exclude detached helpers.

</details>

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

Leo Code is licensed under the [Apache License 2.0](LICENSE.md). Copyright 2026 Charlton Shih.

Inter and JetBrains Mono are licensed under the SIL Open Font License. Font and license files are in `assets/fonts`.

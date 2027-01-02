# Orchestration

A lead thread delegates through one tool, `leo_run`. The lead writes a short JavaScript program against a small `leo` API (`delegate`, `wait`, `waitAll`, `status`, `cancel`). It runs in an embedded QuickJS sandbox with no filesystem or network access. Only the program's result goes back into the lead's context — not the workers' tool calls or thinking.

Only top-level threads can delegate this way. A main thread can also use its provider's own subagents. Captains, pull request fixes and forks can't, so everything they start goes through Leo.

## Choosing a model

By default, workers use the same provider, model and effort as their lead. A profile can supply instructions and read-only access. A provider request in a script or profile cannot switch your plan. A usage limit leaves the worker on the selected plan.

Enable **Choose models by task** in Settings → Agents to let workers use other enabled models. With both Claude and Codex enabled, small tasks default to Codex, medium tasks to Sonnet 5.6 and large tasks to Opus 5.6. The lead can specify a provider or profile. Workers normally stay at or below the lead’s model level. One read-only scout can go one level higher.

With this option on, a worker that hits a usage limit can retry once on the other enabled provider. The retry includes the task and a summary of prior work. Leave the option off to keep work on one account.

## Projects with several repos

Open a folder that holds several Git repos as a project, and Leo lists each repo under it. A thread in the project can read and change every repo. A thread in one repo can too, and it is told about the other repos and the threads working in them. A lead can start a worker in any of the repos. An agent working from one repo cannot quietly change another repo's Git settings, hooks or agent settings: the change waits for you or is refused. A captain's job stays in the one repo it was sent to.

Leo looks for new repos after a turn. A repo you remove from the project stays removed until you add it again.

## Worktrees

`isolate: true` runs a worker in its own git worktree and branch, for workers that edit files in parallel. The result carries the branch name and you merge with git. Other workers edit the same folder as their lead, so a thread in a worktree keeps its workers there.

A new worktree starts from your last commit, so leo copies in your ignored `.env` and `.env.*` files. To choose which ignored files are copied, list them in a `.worktreeinclude` file at the project root (`.gitignore` syntax). To install dependencies, right-click the project, choose **Project settings…** and enter a setup command such as `npm ci` (one that doesn't rewrite tracked files). It runs once in each worktree, and again if you change the command, with `LEO_PROJECT_ROOT` and `LEO_WORKTREE_PATH` set, for up to 10 minutes. leo keeps the command; it never reads one from the repository. A worktree with other ignored files, apart from a root `node_modules` or `target`, stays on disk when you delete its thread.

To copy a worktree's work into your project folder as uncommitted changes, open that thread's Changes panel and choose **Bring into my folder**. Nothing is written if it conflicts with your edits or would overwrite a file Git doesn't track. You can ask the agent to resolve a text conflict in its worktree. Later brings carry only what changed since the last one, so changes you discarded stay discarded.

To compare two models on one task, turn on **Try two** in a new thread's composer. Each model gets its own thread and worktree, and both start from the same commit: the newest main from GitHub. They start from your folder's last commit instead when GitHub can't be reached, when your folder has commits that aren't on main, or when **New copies start from** in Settings is **This folder**. The pair's page shows both answers and their diffs. **Keep this one** brings that attempt into your folder, then stops and archives the other: its work is committed to its `leo/` branch and its worktree folder is removed, including ignored files such as build output.

## Lean workers

Workers see only their task. They start without your MCP servers, unless the lead asks for them with `connectors`, and without your personal Claude settings, and their command output is compacted (see [Token saving](token-saving.md)).

## Limits

Before starting a worker, Leo counts busy agents across all projects. At the limit (4, 10 or 20 in Settings → Agents), a new worker or a message to a finished one waits for a slot, and automatic resumes stay due. A lead with nothing running may always start one. Claude runs one process per active thread and closes it after 5, 10 or 30 idle minutes; the next message resumes it. All Codex threads share one `codex app-server`.

Antigravity runs one process per active thread. It still loads your own Antigravity MCP servers. Its commands, edits and MCP tools go through Leo's safety gate, so approvals and questions show the same cards as for Claude and Codex, and a message sent while it works joins the running turn. In a captain job, a pull request fix or a fork's worktree, it keeps its history in a folder of its own, and Leo runs the commands you or the gate allow in a separate sandbox: no internet, no Keychain, no writes to `.git`, and at most 10 minutes each. In a pull request fix those commands may use servers on this Mac; elsewhere they have no network at all.

## Project memory and swarm blackboard

`leo.memory` gives leads and workers persistent per-project memory (`patterns`, `decisions`, `failures`, `tasks`) and an ephemeral 24-hour `swarm` blackboard scoped to each lead thread and its workers. Workers and read-only chats (`/leo:btw`) can read it but write only to `swarm`; the lead saves what should last. It runs natively in Rust with zero external dependencies: hybrid IDF-weighted token and trigram search, bounded storage, and secret filtering that refuses keys and credentials. Relevant entries and recent failure warnings are folded automatically into worker context packs and into the first message of a new chat.

When **Choose models by task** is enabled, worker results inform future routing (`tier_source: "learned"`). The lead records whether a finished worker passed its check with `leo.report(id, passed)`. Leo steps up a tier after similar failed checks, failures or spikes, and steps down only after repeated passed checks on a cheaper tier. A worker that only finished counts as neither, and setup, sign-in and usage-limit failures are ignored. Inspect, search, pin, delete or clear saved memory and trajectories in Settings → Agents → Advanced → Project memory.

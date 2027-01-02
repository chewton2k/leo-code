# leo-code

Native desktop app (Rust, eframe/egui 0.35, wgpu) that runs and orchestrates Claude Code and Codex agents. One app process (plus the `leo-tailnet` helper when phone access is on): the UI and the agent core share memory, so there is no daemon or "lost connection" state. No standalone CLI. The only sockets are the loopback MCP endpoint and the opt-in phone listener (on loopback, behind the helper).

## Commands

- Build: `cargo build` (debug), `cargo build --release` (measurements only)
- Test: `cargo test -- --test-threads=2`
- Run: `cargo run`; data dir override `LEO_DATA_DIR=/tmp/leo-dev cargo run`
- Measure: `LEO_T0=<ns since epoch>` logs first-frame time; `LEO_SHOT=out.ppm` saves an in-process screenshot; `LEO_SIZE=1440x900` sets window size
- One compiled check at a time; check free disk before a release build

## Map

| File | Owns |
|---|---|
| `src/main.rs` | window options, startup |
| `src/update.rs` | verifies and installs signed macOS app updates |
| `src/remote.rs` | opt-in phone access over Tailscale: listener, pairing exchange, JSON API and the page in `src/remote/` |
| `src/remote/devices.rs` | paired devices, their keys and levels, and the level each phone route needs |
| `src/remote/push.rs` | which thread changes alert the phone, push subscriptions and keys |
| `tailnet/` | Go helper that joins the tailnet with `tsnet`, relays phone connections to the app and sends web push |
| `src/asked.rs` | the change shown inside an edit approval: each provider's lines, the reason, the 64 KB cut, and the masked copy a phone gets |
| `src/options.rs` | what each model offers (thinking levels, speed, Ultracode, cyber access, context window), and what a thread picked |
| `src/state.rs` | `State`, `Thread`, `Item`, `Kind` — the UI/core contract |
| `src/core.rs` | `Core`: state mutex + condvar, send/stop/cancel/answer, process spawn and sweep |
| `src/core/turn.rs` | how a turn ends: stop and failure outcomes, queued messages, retries, switching provider, waking a waiting lead |
| `src/core/peers.rs` | threads of one project hearing about each other: who may, which changed files they share, the one note per pair and file, and messages between their agents with their limits |
| `src/core/pictures.rs` | which pictures a tool row shows: the ones its agent read or made, checked against walls and secret places |
| `src/core/pr_helper.rs` | Read-only pull request answers, findings and posting a confirmed preview |
| `src/core/review.rs` | the read-only second review by the other provider: how it is run, and its findings |
| `src/core/review_guide.txt` | what every reviewer checks and how it rates a finding; thread and pull request reviews share it |
| `src/core/opinion.rs` | the plan card: when it shows, and the other provider checking a plan before building |
| `src/core/checks.rs` | the one check after a turn that changed code: reading the tests the agent ran (or running the person's command), the other provider's one review per request, sending problems back, another review or a look at the fixes when the person asks (`own_work` says which threads may), and the single row that shows it all |
| `src/core/tally.rs` | how many tests passed and failed, read from a test run's output |
| `src/core/plan.rs` | each day's share of a provider's weekly plan, estimated per thread |
| `src/core/suggest.rs` | a likely next message after a reply: when one may be shown, asking for it, and what text is refused |
| `src/core/folders.rs` | folders inside a project, which are only a label on its threads: making, renaming, ordering, filing and undo |
| `src/core/snooze.rs` | snoozed threads: what puts one away, what brings it back, and the times offered |
| `src/core/later.rs` | messages that wait for a time: what holds one back, sending it once, and when a plan limit resets |
| `src/core/copies.rs` | where a new separate copy starts, and removing a thread's separate copy: what counts as finished, the project's clean-up command, and how it is reported |
| `src/core/schedule.rs` | scheduled runs: when each is next due, firing it once, and its thread |
| `src/core/pulls.rs` | watches a thread's pull request: fetching the base branch and asking for conflict resolution, fixing failed checks up to a cap, committing each fix, pushing it when the person clicks Push, merging when ready; whether a folder's Git hooks may run (`ship_hooks`) |
| `src/core/agent_pulls.rs` | the pull request tools an agent has in `leo_run`: reading, opening, and merging when the person's message asked |
| `src/core/moves.rs` | moving a thread to another project, what keeps it where it is, and undoing the move |
| `src/core/programs.rs` | the agents' own programs: how each was installed, its newest version, updating it, and holding new turns meanwhile |
| `src/core/provider.rs` | what differs by provider: send, steer, answer, interrupt, ending processes, reset times, the model a task moves to |
| `src/confine.rs` | the macOS sandbox around a provider that cannot keep itself inside its folder |
| `src/compact.rs` | built-in Bash output compaction and the hidden hook modes that run it |
| `src/claude.rs` | `claude -p` stream-json adapter, one process per active thread, idle reap, `--resume` |
| `src/codex.rs` | one shared `codex app-server` (JSON-RPC stdio) for all Codex threads |
| `src/codex/held.rs` | the check Codex's own hook asks leo for, so rules also reach commands inside its sandbox |
| `src/agy.rs` | Antigravity through `agy acp` (JSON-RPC stdio), one process per active thread; a hook makes every tool ask leo's gate, and leo runs a confined thread's commands itself |
| `src/copilot.rs` | GitHub Copilot through `copilot-sdk`, one `copilot --server --stdio` per turn; its pre-tool hook is the gate |
| `src/mcp.rs` | loopback MCP endpoint with one Code Mode tool `leo_run` (QuickJS sandbox), tier routing, delegation limits |
| `src/memory.rs` | bounded per-project memory, per-lead swarm blackboard, each captain's note log and summary tree, secret filter, outcome-based routing trajectories |
| `src/gate.rs` | the gate on every agent action: Block (agent told why), Ask (person decides) or Allow; whether a message asked to merge |
| `src/gate/rules.rs` | the person's own rules: what a command or app action does (push, merge, install, deploy…), and whether it asks, is blocked or runs |
| `src/gate/shipped.rs` | the rules leo ships, as Settings lists them: what each covers, what may be changed, and the person's picks while a command is judged |
| `src/gate/merge.rs` | which pull request a person's message asked to merge, and holding a merge to that one |
| `src/viewed.rs` | the files a person ticked as viewed: a key made from a file's diff, and the saved ticks |
| `src/git_log.rs` | the Git history tab's data: commits, refs, each commit's state, and the lane layout |
| `src/tools.rs` | tools (MCP servers) added once for every agent: who gets them, each provider's shape, the trial call |
| `src/keychain.rs` | the one place Leo keeps keys: the Mac's Keychain |
| `src/trackers.rs` | reading Linear and Jira tickets, and connecting to them |
| `src/graph.rs` | built-in repository index, symbol queries, relevance ranking, repo maps |
| `src/machine.rs` | this computer's name, CPU, memory and disk |
| `src/env.rs` | login-shell PATH and executable resolution |
| `src/draft.rs` | commit messages and pull request text written by the provider's small model |
| `src/driver.rs` | scripted UI input, checks, reports and screenshots for user tests |
| `src/mac.rs` | macOS application hiding and window controls |
| `src/e2e.rs` | ignored real-provider integration tests and routing evals |
| `src/store.rs` | `state.json` + `threads/<id>.jsonl`, atomic writes |
| `src/chats.rs` | reads Claude Code, Codex, Antigravity and Copilot terminal chats from disk, read-only, for import |
| `src/search.rs` | finds words inside chats for ⌘K and the phone: reads open threads from memory and the rest from their files, never writes |
| `src/skills.rs` | `/` menu entries: Claude, Codex, Copilot and Antigravity skills, commands and enabled plugins, cached off the UI thread |
| `src/git.rs` | changes panel data, staging and discarding hunks, commit, PR via `gh` |
| `src/github.rs` | what leo reads from GitHub through `gh`: check logs, review comments, issues; marks and caps text strangers wrote |
| `src/terminal.rs` | egui_term drawer, and the running shells a paired phone can read and type into |
| `src/ui/mod.rs` | `App` state, shortcuts, frame loop, driver host, notifications |
| `src/ui/keys.rs` | every keyboard shortcut, its default and the person's changes |
| `src/ui/anywhere.rs` | shortcuts that work in every app: choosing and holding them, and what each one does |
| `src/ui/sidebar.rs` | the project bar, the project and thread list, and the fixed sidebar button |
| `src/ui/peek.rs` | the card beside a thread in the sidebar while the pointer rests on it: what it did, its branch, model and pull requests |
| `src/ui/peers.rs` | the small line in a chat about another thread: its change or message, what it opens to, and Open thread |
| `src/ui/popout.rs` | the small window for one thread that stays on top: its state beside the main window, its message box, and sending as another thread |
| `src/ui/beside.rs` | Open beside: a second chat in the side panel, which of the two chats has the keyboard, and swapping them |
| `src/ui/carry.rs` | dragging projects and threads in the sidebar: reordering, combining projects and splitting them up |
| `src/ui/later.rs` | the menu of times, the "Pick a time" card, snoozing from them, and the Send later menu and waiting rows |
| `src/ui/nav.rs` | back and forward between pages: mouse side buttons and two-finger swipes |
| `src/ui/limits.rs` | the sidebar's usage button and the Usage window: plan limits, weekly use, tokens |
| `src/ui/spend.rs` | the Usage window's Cost and Tokens pages |
| `src/usage_log.rs` | token counts and API-price estimates read from Claude, Codex and Antigravity logs on this Mac |
| `src/ui/schedules.rs` | the Scheduled tasks tab in Settings, its form and missed-run banners |
| `src/ui/history.rs` | settled and archived threads, searchable |
| `src/ui/avatar.rs` | a project's own icon from its folder, a lettered tile, or a stack of blocks for a project that holds several repos |
| `src/ui/thread.rs` | header, transcript, approvals, child cards |
| `src/ui/checks.rs` | the check's row in a chat and what it opens to, the row for a pull request an agent opened, and goal rounds |
| `src/ui/visit.rs` | where a thread opens, and the line above what came while you were away |
| `src/ui/composer.rs` | composer |
| `src/ui/drafts.rs` | message drafts kept after quitting, and the question before a secret key is sent |
| `src/ui/suggest.rs` | the gray suggested message in an empty message box: showing, taking and hiding it |
| `src/ui/spelling.rs` | red underlines under typos in the message boxes and the menu that fixes them |
| `src/ui/picker.rs` | model, effort and approvals picker, favorite models |
| `src/ui/media.rs` | pictures and HTML mockups shown inside replies |
| `src/ui/chart.rs` | charts in replies: reading a ```chart block's lines and drawing bars, a split total or lines |
| `src/ui/drawing.rs` | Mermaid diagrams (with `vendor/pele` in QuickJS, for the phone too) and formulas in replies, drawn off the UI thread in theme colors, and the big view |
| `src/ui/diagram.js` | runs pele on one diagram and turns its CSS into plain SVG attributes |
| `src/ui/draw.rs` | drawing on a picture: the editor, its marks and undo, and the new picture with the marks burned in |
| `src/ui/pictures.rs` | a changed picture before and after: reading both versions, sliding between them or showing both |
| `src/ui/preview.rs` | the Preview tab: a local server or HTML file in a native web view (`src/mac.rs`); pointing at its elements (`src/ui/point.js`) |
| `src/ui/compare.rs` | "Try two": the pair's comparison page and keeping one attempt |
| `src/ui/import.rs` | ⌘O picker: new project, local folder, clone and its progress, and making one project from chosen repos |
| `src/ui/issues.rs` | starting a thread from a GitHub issue or pull request, or a Linear or Jira ticket: the picker, the pick above the message, and a pasted link |
| `src/ui/rules.rs` | the Rules tab in Settings: what needs an OK, is blocked or allowed, everywhere or for one project |
| `src/ui/tools.rs` | the Connectors tab's tools: the shared ones, their form, and what each agent already has |
| `src/ui/tickets.rs` | the Connectors tab's tickets: connecting Linear and Jira |
| `src/ui/lists.rs` | the Pull requests and Issues pages: their shared list, search, filters, groups and 60-second refresh |
| `src/ui/filters.rs` | the outlined filter buttons and searchable menus shared by the lists: icons, project logos, faces and label bubbles |
| `src/ui/captains.rs` | captains: standing threads with a role; sidebar rows, the create form and the edit page |
| `src/ui/sprites.rs` | pixel-art captain and crew characters |
| `src/ui/animals.rs` | the pixel portrait for each thread's animal name |
| `src/ui/usage.rs` | CPU, memory and disk gauges and their graph over time |
| `src/ui/overview.rs` | what the Overview card shows and its menu, the branch selector, the thread's pull requests, local servers and other optional rows |
| `src/ui/sections.rs` | the Overview card's sections and dragging them into a new order |
| `src/ui/task.rs` | the Overview card's steps for the task in hand: build, check, fix, merge |
| `src/ui/repos.rs` | a project that holds several repos: the picked repo behind the Git views, its rows and picker, pull requests from all of them |
| `src/ui/setup.rs` | a project's setup check: agent instructions, whether work is checked, Git remote |
| `src/ui/lines.rs` | which lines an open diff draws: spacing changes hidden, more lines opened around a change; never what Git stages or discards |
| `src/ui/diff.rs` | diffs in the side panel: unified and split rows, line comments, hunk stage/unstage/discard and undo |
| `src/ui/review.rs` | a thread's review page: verdict, diffs with comments, fix, ask and dismiss |
| `src/ui/details.rs` | the Overview card: folder, editor, scripts, branch, PR checks and merge, agents, context, machine load |
| `src/ui/sky.rs` | pixel-art backgrounds behind threads, dark mode only |
| `src/ui/changes.rs` | the side panel (launcher, Changes, Files editor, full view), terminal drawer |
| `src/ui/ship.rs` | the Changes footer and the Overview card's button: commit, push and open a pull request in one press |
| `src/ui/shells.rs` | the side panel's terminals: tabs, splits, trash |
| `src/ui/git_history.rs` | the side panel's Git history: commit graph, search, folding, commit details and diffs |
| `src/ui/pr_helper.rs` | Pull request browser, answers, questions and GitHub preview dialog |
| `src/ui/pr_helper/blockers.rs` | the top of the pull request page: what stands in its way, each check, and the next step (fix, push, approve, merge) |
| `src/ui/pr_helper/answer.rs` | splits an Explain or Ask answer into parts and draws them |
| `src/ui/pr_helper/views.rs` | the failed check log, review comment and issue views inside the side panel |
| `src/ui/activity.rs` | the side panel's Agents, Pull requests and Usage views |
| `src/ui/settings.rs` | settings tabs, provider checks |
| `src/ui/environments.rs` | the Environments tab in Settings: phone access, paired devices, pairing and removal |
| `src/ui/widgets.rs` | shared widgets: blot, row, keycap, switch, choice, column |
| `src/ui/updates.rs` | the Update button and its list: agents one at a time, then leo |
| `src/ui/toast.rs` | toasts |
| `src/ui/palette.rs` | ⌘K command palette: commands, threads, files, pull requests and issues |
| `src/theme.rs` | the only place colors, fonts and widget styles are defined |
| `vendor/egui_commonmark*/` | upstream 0.24.0, patched for chat Markdown: bold weights, letter tracking, bullet size, block spacing and a line break kept where the text has one |
| `vendor/pele/` | upstream pele 1.13.0 browser build (MIT), which lays out Mermaid diagrams |
| `tests/fixtures/` | captured provider streams the parsers are tested against |

## Rules

- Smallest change that fully works; reuse what exists; no new dependency for a few lines.
- Never block the UI thread on a provider: spawn a thread. Never call `core.update`/`edit`/`new_thread` while holding `core.lock()` (std mutex, not reentrant).
- Provider failures become a per-thread `Notice` item and `Status::Failed`; there is no global error banner.
- Persist with `store` only; never write state files directly.
- UI colors and fonts come from `theme.rs` tokens; `p().running` (blue) marks work in progress and `p().warn` approvals; checks are `p().orange` while running, then `good` or `bad`; review findings go `bad`, `orange`, `warn`, `link` from critical to low; `good`, `bad`, `warn`, `merged` and `link` mark state (branches, PRs, checks, line counts, limits). Decorative icons stay muted, except the file-type icons in the file explorer. Commit authors in Git history each keep a color from `theme::author_color`.
- A project may hold several repos (`Project::parent`, `holds_repos`): `Core::reach` gives a thread its sibling repos and `Core::runs_free` says whether nobody is asked, a person is, or the command is refused. Walled, scout, fix and fork threads get no sibling repos, and fix and fork threads never count as watched. Read a project's overrides through `State::over`, so a repo follows its project.
- Global captains and their jobs are walled (`Thread.walled`): providers get `State::walls` as denied folders, and nothing auto-approves. Claude and Codex enforce this with their own sandboxes, Copilot with its sandbox and leo's hook, and Antigravity runs inside `confine`'s macOS sandbox, which lets it edit files in its folder and run no other program; leo runs the commands its gate allows, in a stricter sandbox of their own. Every new provider or way of creating a thread from another must keep this.
- While leo fixes a pull request (`Thread::fixing`), strangers' text drives the agent: its sandbox has no internet (Claude, Codex and Copilot may start and reach servers on this Mac, which includes any local proxy; a fork's code and a captain's walled job may not), `gate::fix_guard` refuses every way out of it, no project settings, hooks or rules load, and workers inherit all of it. The agent only edits files; leo commits (`git::commit_fix`) from the project's own Git folder, running nothing the agent could have written, and never pushes by itself: the person reviews it and clicks Push, which sends exactly that commit without hooks. Until the fix is pushed, and always on a fork's branch, every commit and push leo makes in that folder skips Git hooks (`Core::ship_hooks`) and says so. The next request starts a new session (`lift_fix`). Walled, fork and fix threads on Antigravity share one `confine` profile: no other program, writes only to the folder and the thread's own state (`agy/<thread id>` in the data folder, passed as `--gemini-dir`), and never the shared `~/.gemini`. That state holds no allow rules, asks leo before every command, edit and MCP tool, refuses URLs, and starts with only that thread's conversation (a fix gets no MCP server). Commands leo runs for them have no internet (and, outside a fix, no network at all), Keychain or other processes, and cannot write to `.git` (`Confine::commands`). Antigravity keeps network for its own service and web search. Every new provider or tool must keep this.
- Workers (threads with a parent) run lean: no user MCP servers unless the lead asks with `connectors`, and never for walled, fix or fork threads; their Bash output is compacted by the RTK hook when `rtk` is installed, else by leo's own.
- Tests use temp dirs they delete. Regular tests never spawn `claude` or `codex`. The ignored tests in `src/e2e.rs` exercise real providers.
- Commit messages: imperative summary, no `Co-Authored-By` or AI attribution trailers.

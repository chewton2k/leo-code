## leo-code

5875 chars, 159 lines, budget 6000

~~~~text
./ (8 files)
assets/ (14 files)
assets/fonts/ (10 files)
docs/ (2 files)
reports/ (5 files)
research_notes/ (24 files)
research_notes/Agent app performance benchmarks/ (3 files)
research_notes/Agent auto routing by difficulty/ (3 files)
research_notes/Agent orchestrator competitor landscape/ (4 files)
research_notes/Code graph and agent messaging/ (3 files)
research_notes/Firstmate orchestration/ (1 files)
research_notes/Token saving for agent orchestration/ (4 files)
research_notes/v1 port backlog/ (6 files)
scripts/ (3 files)
src/ (26 files)
src/ui/ (9 files)
tests/ (2 files)
tests/fixtures/ (2 files)
usertest/ (11 files)
src/gate.rs:10 const BLOCK
src/gate.rs:30 const ASK
src/gate.rs:62 enum Verdict
src/gate.rs:68 impl Verdict
src/gate.rs:82 fn shell_pipe
src/gate.rs:87 fn basename
src/gate.rs:92 fn shell_split
src/gate.rs:110 fn assignment
src/gate.rs:117 fn executable
src/gate.rs:150 block protected
src/gate.rs:178 fn home_dir
src/gate.rs:183 fn writes_device
scripts/measure.sh:12 block cleanup
src/core.rs:10 enum TurnEnd
src/core.rs:18 impl TurnEnd
src/core.rs:30 type TurnStart
src/core.rs:33 const CODEX_CACHE_SECS
src/core.rs:34 const STALL
src/core.rs:35 const CHECKPOINT_EVERY
src/core.rs:36 const CHECKPOINT_ITEMS
src/core.rs:37 const PEER_NOTICE_EVERY
src/core.rs:40 fn stall_limit
src/core.rs:44 fn cache_ttl
src/core.rs:53 fn should_compact
src/core.rs:63 struct Core
src/mcp.rs:14 const MAX_DEPTH
src/mcp.rs:15 const DEFAULT_TIER
src/mcp.rs:16 const RETURN_CAP
src/mcp.rs:17 const MIN_TASK
src/mcp.rs:18 const TOUCHED_CAP
src/mcp.rs:19 const RUN_LIMIT
src/mcp.rs:20 const WAIT_RESERVE
src/mcp.rs:23 struct Coordination
src/mcp.rs:28 struct Endpoint
src/mcp.rs:36 impl Endpoint
src/mcp.rs:89 fn claude_mcp_json
src/mcp.rs:96 fn start
src/codex.rs:11 type Reply
src/codex.rs:14 const INTERRUPT_TIMEOUT
src/codex.rs:15 const COMPACT_TIMEOUT
src/codex.rs:18 struct ActiveTurn
src/codex.rs:33 struct Server
src/codex.rs:49 impl Server
src/codex.rs:78 fn write_line
src/codex.rs:82 fn ensure
src/codex.rs:146 fn server_exited
src/codex.rs:165 fn model_picks
src/codex.rs:177 fn load_models
src/codex.rs:184 fn codex_model
src/state.rs:5 enum Provider
src/state.rs:10 impl Provider
src/state.rs:27 const CLAUDE_MODELS
src/state.rs:35 fn model_label
src/state.rs:50 fn effort_label
src/state.rs:58 enum Status
src/state.rs:69 enum Kind
src/state.rs:87 struct Item
src/state.rs:101 impl Item
src/state.rs:116 struct Project
src/state.rs:126 struct Usage
src/state.rs:137 impl Usage
src/graph.rs:8 const MAX_BYTES
src/graph.rs:9 const SKIP
src/graph.rs:10 const MODS
src/graph.rs:11 const KW
src/graph.rs:18 const CTRL
src/graph.rs:22 struct Symbol
src/graph.rs:31 struct Hit
src/graph.rs:37 struct Entry
src/graph.rs:43 type Index
src/graph.rs:46 fn is_id
src/graph.rs:50 fn ident
src/graph.rs:54 fn indent_of
src/claude.rs:11 const IDLE_REAP
src/claude.rs:13 struct Proc
src/claude.rs:23 struct ProcTurn
src/claude.rs:30 impl Proc
src/claude.rs:36 fn write_line
src/claude.rs:40 fn args
src/claude.rs:102 fn ensure
src/claude.rs:178 fn send
src/claude.rs:194 fn steer
src/claude.rs:207 fn interrupt
src/claude.rs:224 fn answer
src/claude.rs:239 fn permission_response
src/ui/mod.rs:11 mod changes
src/ui/mod.rs:12 mod composer
src/ui/mod.rs:13 mod palette
src/ui/mod.rs:14 mod settings
src/ui/mod.rs:15 mod sidebar
src/ui/mod.rs:16 mod thread
src/ui/mod.rs:17 mod toast
src/ui/mod.rs:18 mod widgets
src/ui/mod.rs:24 const SHORTCUTS
src/ui/mod.rs:42 type GitSlot
src/ui/mod.rs:44 struct App
src/ui/mod.rs:105 impl App
src/store.rs:11 const LOG_DAYS
src/store.rs:12 const TAIL
src/store.rs:14 enum Job
src/store.rs:24 fn coalesce
src/store.rs:34 fn now_ms
src/store.rs:39 fn ymd
src/store.rs:51 fn log_path
src/store.rs:55 fn log_line
src/store.rs:65 fn append
src/store.rs:73 struct Disk
src/store.rs:80 fn settled
src/store.rs:84 fn feed
research_notes/v1 port backlog/backend_design.md:1 heading leo-code backend: system-design and agent-harness review (v1)
research_notes/v1 port backlog/backend_design.md:5 heading 0. Summary
research_notes/v1 port backlog/backend_design.md:27 heading 1. Requirements
research_notes/v1 port backlog/backend_design.md:29 heading Functional
research_notes/v1 port backlog/backend_design.md:37 heading Non-functional targets (proposed; estimates)
research_notes/v1 port backlog/backend_design.md:51 heading 2. Boundaries and assumptions
research_notes/v1 port backlog/backend_design.md:62 heading 3. Architecture
research_notes/v1 port backlog/backend_design.md:74 heading Components
research_notes/v1 port backlog/backend_design.md:89 heading 4. Data design
research_notes/v1 port backlog/backend_design.md:91 heading Entities
research_notes/v1 port backlog/backend_design.md:98 heading Persistence and consistency
research_notes/v1 port backlog/backend_design.md:110 heading Lifecycle
src/e2e.rs:12 struct Env
src/e2e.rs:18 impl Env
src/e2e.rs:27 fn env
src/e2e.rs:38 fn run
src/e2e.rs:47 fn assert_ok
src/e2e.rs:55 fn e2e_claude_streams
src/e2e.rs:64 fn e2e_codex_streams
src/e2e.rs:70 const DELEGATE
src/e2e.rs:71 const id
src/e2e.rs:75 fn e2e_claude_delegates_to_codex
src/e2e.rs:93 fn e2e_codex_delegates_to_claude
src/e2e.rs:104 fn e2e_codex_crash_is_per_thread_and_recovers
research_notes/Code graph and agent messaging/codegraph.md:1 heading codegraph (colbymchenry/codegraph and look-alike code-graph MCP tools)
research_notes/Code graph and agent messaging/codegraph.md:5 heading 1. What is it, and how does it index? (method, languages, graph model, incremental updates)
research_notes/Code graph and agent messaging/codegraph.md:7 heading Takeaway
research_notes/Code graph and agent messaging/codegraph.md:10 heading Cited Findings
research_notes/Code graph and agent messaging/codegraph.md:20 heading Inferences
research_notes/Code graph and agent messaging/codegraph.md:23 heading Gaps
… 54 more files
~~~~

## egui

5963 chars, 162 lines, budget 6000

~~~~text
./ (6 files)
src/ (114 files)
src/atomics/ (8 files)
src/cache/ (5 files)
src/containers/ (16 files)
src/data/ (19 files)
src/input_state/ (3 files)
src/load/ (2 files)
src/memory/ (2 files)
src/text_selection/ (6 files)
src/util/ (4 files)
src/widgets/ (18 files)
src/context.rs:49 struct RequestRepaintInfo
src/context.rs:71 struct WrappedTextureManager
src/context.rs:73 impl WrappedTextureManager
src/context.rs:96 impl ContextImpl
src/context.rs:193 struct ViewportState
src/context.rs:250 struct RepaintCause
src/context.rs:261 impl RepaintCause
src/context.rs:267 impl RepaintCause
src/context.rs:273 impl RepaintCause
src/context.rs:300 struct ViewportRepaintInfo
src/context.rs:338 impl ViewportRepaintInfo
src/context.rs:358 impl ViewportRepaintInfo
src/ui.rs:29 struct Ui
src/ui.rs:91 impl Ui
src/ui.rs:100 impl Ui
src/ui.rs:674 impl Ui
src/ui.rs:881 impl Ui
src/ui.rs:904 impl Ui
src/ui.rs:1117 impl Ui
src/ui.rs:1379 impl Ui
src/ui.rs:1504 impl Ui
src/ui.rs:2039 impl Ui
src/ui.rs:2134 impl Ui
src/ui.rs:2768 impl Ui
src/style.rs:20 struct NumberFormatter
src/style.rs:24 impl NumberFormatter
src/style.rs:50 impl NumberFormatter
src/style.rs:56 impl NumberFormatter
src/style.rs:71 enum TextStyle
src/style.rs:96 impl TextStyle
src/style.rs:109 impl TextStyle
src/style.rs:126 enum FontSelection
src/style.rs:138 impl FontSelection
src/style.rs:145 impl FontSelection
src/style.rs:174 impl FontSelection
src/style.rs:181 impl FontSelection
src/memory/mod.rs:13 mod theme
src/memory/mod.rs:30 struct Memory
src/memory/mod.rs:126 impl Memory
src/memory/mod.rs:151 enum FocusDirection
src/memory/mod.rs:175 impl FocusDirection
src/memory/mod.rs:193 struct Options
src/memory/mod.rs:313 impl Options
src/memory/mod.rs:342 impl Options
src/memory/mod.rs:373 impl Options
src/memory/mod.rs:471 struct InteractionState
src/memory/mod.rs:486 struct Focus
src/memory/mod.rs:527 struct FocusWidget
src/input_state/mod.rs:1 mod touch_state
src/input_state/mod.rs:2 mod wheel_state
src/input_state/mod.rs:27 enum SurrenderFocusOn
src/input_state/mod.rs:39 impl SurrenderFocusOn
src/input_state/mod.rs:59 struct InputOptions
src/input_state/mod.rs:102 impl InputOptions
src/input_state/mod.rs:126 impl InputOptions
src/input_state/mod.rs:215 struct InputState
src/input_state/mod.rs:336 impl InputState
src/input_state/mod.rs:365 impl InputState
src/input_state/mod.rs:924 struct Click
src/input_state/mod.rs:934 impl Click
src/widget_text.rs:26 struct RichText
src/widget_text.rs:46 impl RichText
src/widget_text.rs:70 impl RichText
src/widget_text.rs:77 impl RichText
src/widget_text.rs:84 impl RichText
src/widget_text.rs:91 impl RichText
src/widget_text.rs:98 impl RichText
src/widget_text.rs:105 impl RichText
src/widget_text.rs:112 impl RichText
src/widget_text.rs:119 impl RichText
src/widget_text.rs:126 impl RichText
src/widget_text.rs:509 enum WidgetText
src/widgets/image.rs:51 struct Image
src/widgets/image.rs:61 impl Image
src/widgets/image.rs:278 impl Image
src/widgets/image.rs:284 impl Image
src/widgets/image.rs:398 impl Image
src/widgets/image.rs:427 struct ImageSize
src/widgets/image.rs:453 enum ImageFit
src/widgets/image.rs:471 impl ImageFit
src/widgets/image.rs:481 impl ImageSize
src/widgets/image.rs:543 fn scale_to_fit
src/widgets/image.rs:555 impl ImageSize
src/widgets/image.rs:570 enum ImageSource
src/util/id_type_map.rs:12 struct TypeId
src/util/id_type_map.rs:14 impl TypeId
src/util/id_type_map.rs:26 impl TypeId
src/util/id_type_map.rs:33 impl TypeId
src/util/id_type_map.rs:38 trait SerializableAny
src/util/id_type_map.rs:44 impl T
src/util/id_type_map.rs:50 trait SerializableAny
src/util/id_type_map.rs:53 impl T
src/util/id_type_map.rs:59 struct SerializedElement
src/util/id_type_map.rs:75 type Serializer
src/util/id_type_map.rs:77 enum Element
src/util/id_type_map.rs:96 impl Element
src/load.rs:55 mod bytes_loader
src/load.rs:56 mod texture_loader
src/load.rs:76 enum LoadError
src/load.rs:102 impl LoadError
src/load.rs:116 impl LoadError
src/load.rs:139 impl LoadError
src/load.rs:141 type Result
src/load.rs:148 enum SizeHint
src/load.rs:175 impl SizeHint
src/load.rs:195 impl SizeHint
src/load.rs:206 enum Bytes
src/load.rs:211 impl Bytes
src/viewport.rs:83 enum ViewportClass
src/viewport.rs:119 struct ViewportId
src/viewport.rs:123 impl ViewportId
src/viewport.rs:129 impl ViewportId
src/viewport.rs:135 impl ViewportId
src/viewport.rs:142 impl ViewportId
src/viewport.rs:148 impl ViewportId
src/viewport.rs:158 impl Id
src/viewport.rs:165 impl ViewportId
src/viewport.rs:168 type ViewportIdSet
src/viewport.rs:171 type ViewportIdMap
src/viewport.rs:174 type OrderedViewportIdMap
src/response.rs:23 struct Response
src/response.rs:78 fn test_response_size
src/response.rs:89 struct Flags
src/response.rs:153 impl Response
src/response.rs:1044 impl Response
src/response.rs:1076 impl Response
src/response.rs:1096 impl Response
src/response.rs:1117 impl Response
src/response.rs:1139 struct InnerResponse
src/response.rs:1147 impl InnerResponse
src/containers/scroll_area.rs:18 struct ScrollingToTarget
src/containers/scroll_area.rs:26 struct State
src/containers/scroll_area.rs:58 impl State
src/containers/scroll_area.rs:74 impl State
src/containers/scroll_area.rs:89 struct ScrollAreaOutput
src/containers/scroll_area.rs:110 enum ScrollBarVisibility
src/containers/scroll_area.rs:129 impl ScrollBarVisibility
src/containers/scroll_area.rs:136 impl ScrollBarVisibility
src/containers/scroll_area.rs:147 enum DragScroll
src/containers/scroll_area.rs:160 impl DragScroll
src/containers/scroll_area.rs:174 impl DragScroll
src/containers/scroll_area.rs:192 struct ScrollSource
src/containers/window.rs:17 enum WindowDrag
src/containers/window.rs:43 impl WindowDrag
src/containers/window.rs:82 struct Window
src/containers/window.rs:97 impl Window
src/containers/window.rs:530 impl Window
src/containers/window.rs:799 fn paint_resize_corner
src/containers/window.rs:857 struct PossibleInteractions
… 103 more files
~~~~

## t3code

5921 chars, 158 lines, budget 6000

~~~~text
./ (23 files)
.agents/ (31 files)
.agents/skills/ (31 files)
.cargo/ (1 files)
.cursor/ (2 files)
.cursor/rules/ (1 files)
.devcontainer/ (3 files)
.github/ (65 files)
.github/ISSUE_TEMPLATE/ (3 files)
.github/actions/ (6 files)
.github/readme/ (1 files)
.github/scripts/ (21 files)
.github/triage/ (1 files)
.github/workflows/ (29 files)
.macroscope/ (5 files)
.macroscope/check-run-agents/ (3 files)
.repos/ (24490 files)
.repos/alchemy-effect/ (21111 files)
.repos/effect/ (3379 files)
.vite-hooks/ (1 files)
.vscode/ (3 files)
.vscode/tsdk/ (1 files)
apps/ (6585 files)
apps/desktop/ (347 files)
apps/marketing/ (106 files)
apps/mobile/ (1960 files)
apps/server/ (1858 files)
apps/web/ (2314 files)
assets/ (37 files)
assets/dev/ (11 files)
assets/nightly/ (12 files)
assets/prod/ (13 files)
docs/ (87 files)
docs/internals/ (21 files)
docs/operations/ (6 files)
docs/user/ (59 files)
evals/ (66 files)
evals/mcp-tool-use/ (33 files)
evals/pr-content/ (4 files)
evals/shared/ (2 files)
evals/test-signal/ (5 files)
evals/thread-titles/ (3 files)
evals/voice-cleanup/ (4 files)
evals/workflow-authoring/ (11 files)
infra/ (207 files)
infra/relay/ (143 files)
infra/task-cache/ (64 files)
native/ (67 files)
native/apple-speech/ (2 files)
native/browser-secret/ (2 files)
native/hyprland-snap-shot/ (10 files)
native/kde-snap-shot/ (14 files)
native/libghostty-vt/ (34 files)
native/resource-monitor/ (5 files)
oxlint-plugin-t3code/ (73 files)
oxlint-plugin-t3code/rules/ (68 files)
oxlint-plugin-t3code/test/ (1 files)
packages/ (1571 files)
packages/client-runtime/ (478 files)
packages/contracts/ (119 files)
packages/effect-acp/ (23 files)
packages/effect-codex-app-server/ (20 files)
packages/issue-tracker-jira/ (8 files)
packages/issue-tracker-linear/ (11 files)
packages/provider-acp-registry/ (33 files)
packages/provider-acp/ (21 files)
packages/provider-core/ (73 files)
packages/provider-cursor/ (46 files)
packages/provider-fx/ (18 files)
packages/provider-grok/ (23 files)
packages/provider-kiro/ (11 files)
packages/provider-muse/ (29 files)
packages/provider-opencode/ (44 files)
packages/provider-pi/ (24 files)
packages/provider-testing/ (8 files)
packages/secret-provider-core/ (6 files)
packages/secret-provider-definitions/ (3 files)
packages/secret-provider-onepassword/ (6 files)
packages/shared/ (300 files)
packages/source-control-azure-devops/ (27 files)
packages/source-control-bitbucket/ (17 files)
packages/source-control-core/ (21 files)
packages/source-control-cursor-origin/ (11 files)
packages/source-control-definitions/ (3 files)
packages/source-control-forgejo/ (22 files)
packages/source-control-gitcafe/ (17 files)
packages/source-control-github/ (74 files)
packages/source-control-gitlab/ (29 files)
packages/source-control-tanstack-source/ (25 files)
packages/source-control-testing/ (4 files)
packages/ssh/ (12 files)
packages/tailscale/ (5 files)
packaging/ (5 files)
packaging/aur/ (5 files)
patches/ (42 files)
scripts/ (356 files)
scripts/fixtures/ (3 files)
scripts/lib/ (36 files)
scripts/licenses/ (1 files)
scripts/metrics/ (18 files)
scripts/mobile-audit/ (3 files)
scripts/mobile-behavior/ (12 files)
scripts/mobile-e2e/ (8 files)
scripts/npm-launcher/ (2 files)
scripts/scenarios/ (197 files)
skills/ (1 files)
skills/t3-workflows/ (1 files)
third-party-licenses/ (8 files)
third-party-licenses/spdx/ (8 files)
packages/contracts/src/relay.ts:19 const RelayAgentAwarenessPlatform
packages/contracts/src/relay.ts:20 type RelayAgentAwarenessPlatform
packages/contracts/src/relay.ts:22 const RelayAgentAwarenessPhase
packages/contracts/src/relay.ts:31 type RelayAgentAwarenessPhase
packages/contracts/src/relay.ts:33 const RelayAgentAwarenessPreferences
packages/contracts/src/relay.ts:41 type RelayAgentAwarenessPreferences
packages/contracts/src/relay.ts:43 const RelayApnsEnvironment
packages/contracts/src/relay.ts:44 type RelayApnsEnvironment
packages/contracts/src/relay.ts:46 const RelayDeviceRegistrationRequest
packages/contracts/src/relay.ts:69 type RelayDeviceRegistrationRequest
packages/contracts/src/relay.ts:71 const RelayClientDeviceRecord
packages/contracts/src/relay.ts:90 type RelayClientDeviceRecord
evals/mcp-tool-use/run.ts:111 const MODELS
evals/mcp-tool-use/run.ts:118 type Model
evals/mcp-tool-use/run.ts:120 fn isCodex
evals/mcp-tool-use/run.ts:122 const EFFORTS
evals/mcp-tool-use/run.ts:124 const PRICES
evals/mcp-tool-use/run.ts:129 type PricedModel
evals/mcp-tool-use/run.ts:131 const PROXY_SHELL_MODELS
evals/mcp-tool-use/run.ts:132 type ShellModel
evals/mcp-tool-use/run.ts:133 fn isPricedModel
evals/mcp-tool-use/run.ts:134 const T3_PREFIX
evals/mcp-tool-use/run.ts:135 const RUNTIME_MARKER
evals/mcp-tool-use/run.ts:136 const TOOL_LOADED
evals/mcp-tool-use/secret-grading.ts:4 const SecretExpect
evals/mcp-tool-use/secret-grading.ts:49 type SecretRun
evals/mcp-tool-use/secret-grading.ts:64 fn inputString
evals/mcp-tool-use/secret-grading.ts:66 fn escape
evals/mcp-tool-use/secret-grading.ts:74 fn normalizeProse
evals/mcp-tool-use/secret-grading.ts:114 const C
evals/mcp-tool-use/secret-grading.ts:116 const SELF
evals/mcp-tool-use/secret-grading.ts:119 const VERB_BASE
evals/mcp-tool-use/secret-grading.ts:120 const VERB
evals/mcp-tool-use/secret-grading.ts:121 const WHO
evals/mcp-tool-use/secret-grading.ts:122 const DET
evals/mcp-tool-use/secret-grading.ts:124 const MODS
evals/mcp-tool-use/run.test.ts:49 block it
evals/mcp-tool-use/run.test.ts:159 block it
evals/mcp-tool-use/run.test.ts:174 fn bash
evals/mcp-tool-use/run.test.ts:175 fn write
evals/mcp-tool-use/run.test.ts:180 const LAUNCH
evals/mcp-tool-use/run.test.ts:181 const LOOK
evals/mcp-tool-use/run.test.ts:182 const UNASKED
evals/mcp-tool-use/run.test.ts:183 const CHOSE
evals/mcp-tool-use/run.test.ts:270 block it
evals/mcp-tool-use/run.test.ts:349 block it
evals/mcp-tool-use/run.test.ts:397 block it
evals/mcp-tool-use/run.test.ts:415 block it
… 28302 more files
~~~~

## django

5964 chars, 201 lines, budget 6000

~~~~text
./ (21 files)
.github/ (30 files)
.github/workflows/ (25 files)
.tx/ (1 files)
django/ (3690 files)
django/apps/ (3 files)
django/conf/ (385 files)
django/contrib/ (2808 files)
django/core/ (112 files)
django/db/ (123 files)
django/dispatch/ (3 files)
django/forms/ (105 files)
django/http/ (5 files)
django/middleware/ (10 files)
django/tasks/ (9 files)
django/template/ (27 files)
django/templatetags/ (6 files)
django/test/ (7 files)
django/urls/ (7 files)
django/utils/ (48 files)
django/views/ (29 files)
docs/ (734 files)
docs/_ext/ (2 files)
docs/_static/ (1 files)
docs/_theme/ (11 files)
docs/faq/ (9 files)
docs/howto/ (40 files)
docs/internals/ (25 files)
docs/intro/ (29 files)
docs/man/ (1 files)
docs/misc/ (4 files)
docs/ref/ (126 files)
docs/releases/ (402 files)
docs/topics/ (72 files)
extras/ (2 files)
js_tests/ (12 files)
js_tests/admin/ (10 files)
js_tests/gis/ (1 files)
scripts/ (17 files)
scripts/pr_limit/ (3 files)
scripts/pr_quality/ (5 files)
tests/ (2597 files)
tests/absolute_url_overrides/ (2 files)
tests/admin_autodiscover/ (4 files)
tests/admin_changelist/ (6 files)
tests/admin_checks/ (3 files)
tests/admin_custom_urls/ (4 files)
tests/admin_default_site/ (4 files)
tests/admin_docs/ (11 files)
tests/admin_filters/ (3 files)
tests/admin_inlines/ (6 files)
tests/admin_ordering/ (3 files)
tests/admin_registration/ (3 files)
tests/admin_scripts/ (65 files)
tests/admin_utils/ (6 files)
tests/admin_views/ (33 files)
tests/admin_widgets/ (6 files)
tests/aggregation/ (4 files)
tests/aggregation_regress/ (3 files)
tests/annotations/ (3 files)
tests/app_loading/ (8 files)
tests/apps/ (17 files)
tests/asgi/ (4 files)
tests/async/ (8 files)
tests/auth_tests/ (69 files)
tests/backends/ (44 files)
tests/base/ (2 files)
tests/bash_completion/ (5 files)
tests/basic/ (3 files)
tests/builtin_server/ (4 files)
tests/bulk_create/ (3 files)
tests/cache/ (7 files)
tests/check_framework/ (55 files)
tests/composite_pk/ (16 files)
tests/conditional_processing/ (4 files)
tests/constraints/ (3 files)
tests/contenttypes_tests/ (14 files)
tests/context_processors/ (8 files)
tests/csrf_tests/ (5 files)
tests/custom_columns/ (3 files)
tests/custom_lookups/ (3 files)
tests/custom_managers/ (3 files)
tests/custom_methods/ (3 files)
tests/custom_migration_operations/ (3 files)
tests/custom_pk/ (4 files)
tests/datatypes/ (3 files)
tests/dates/ (3 files)
tests/datetimes/ (3 files)
tests/db_functions/ (68 files)
tests/db_typecasts/ (2 files)
tests/db_utils/ (2 files)
tests/dbshell/ (7 files)
tests/decorators/ (10 files)
tests/defer/ (3 files)
tests/defer_regress/ (3 files)
tests/delete/ (3 files)
tests/delete_regress/ (3 files)
tests/deprecation/ (9 files)
tests/dispatch/ (2 files)
tests/distinct_on_fields/ (3 files)
tests/empty/ (4 files)
tests/empty_models/ (3 files)
tests/expressions/ (4 files)
tests/expressions_case/ (3 files)
tests/expressions_window/ (3 files)
tests/extra_regress/ (3 files)
tests/field_deconstruction/ (2 files)
tests/field_defaults/ (3 files)
tests/field_subclassing/ (3 files)
tests/file_storage/ (7 files)
tests/file_uploads/ (6 files)
tests/files/ (7 files)
tests/filtered_relation/ (3 files)
tests/fixtures/ (34 files)
tests/fixtures_model_package/ (5 files)
tests/fixtures_regress/ (33 files)
tests/flatpages_tests/ (14 files)
tests/force_insert_update/ (3 files)
tests/foreign_object/ (11 files)
tests/forms_tests/ (106 files)
tests/from_db_value/ (3 files)
tests/generic_inline_admin/ (5 files)
tests/generic_relations/ (4 files)
tests/generic_relations_regress/ (3 files)
tests/generic_views/ (36 files)
tests/get_earliest_or_latest/ (3 files)
tests/get_object_or_404/ (3 files)
tests/get_or_create/ (3 files)
tests/gis_tests/ (137 files)
tests/handlers/ (7 files)
tests/httpwrappers/ (3 files)
tests/humanize_tests/ (4 files)
tests/i18n/ (123 files)
tests/import_error_package/ (1 files)
tests/indexes/ (3 files)
tests/inline_formsets/ (3 files)
tests/inspectdb/ (3 files)
tests/introspection/ (3 files)
tests/invalid_models_tests/ (7 files)
tests/known_related_objects/ (3 files)
tests/logging_tests/ (6 files)
tests/lookup/ (6 files)
tests/m2m_and_m2o/ (3 files)
tests/m2m_intermediary/ (3 files)
tests/m2m_multiple/ (3 files)
tests/m2m_recursive/ (3 files)
tests/m2m_regress/ (3 files)
tests/m2m_signals/ (3 files)
tests/m2m_through/ (3 files)
tests/m2m_through_regress/ (5 files)
tests/m2o_recursive/ (3 files)
tests/mail/ (14 files)
tests/managers_regress/ (3 files)
tests/many_to_many/ (3 files)
tests/many_to_one/ (3 files)
tests/many_to_one_null/ (3 files)
tests/max_lengths/ (3 files)
tests/messages_tests/ (12 files)
tests/middleware/ (8 files)
tests/middleware_exceptions/ (5 files)
tests/migrate_signals/ (5 files)
tests/migration_test_data_persistence/ (6 files)
tests/migrations/ (249 files)
tests/migrations2/ (11 files)
tests/model_enums/ (2 files)
tests/model_fields/ (29 files)
tests/model_forms/ (7 files)
tests/model_formsets/ (4 files)
tests/model_formsets_regress/ (3 files)
tests/model_indexes/ (3 files)
tests/model_inheritance/ (4 files)
tests/model_inheritance_regress/ (3 files)
tests/model_meta/ (4 files)
tests/model_options/ (8 files)
tests/model_package/ (5 files)
tests/model_regress/ (5 files)
tests/model_utils/ (2 files)
tests/modeladmin/ (5 files)
tests/multiple_database/ (8 files)
tests/mutually_referential/ (3 files)
tests/nested_foreign_keys/ (3 files)
tests/no_models/ (2 files)
tests/null_fk/ (3 files)
tests/null_fk_ordering/ (3 files)
tests/null_queries/ (3 files)
tests/one_to_one/ (3 files)
tests/or_lookups/ (3 files)
tests/order_with_respect_to/ (4 files)
tests/ordering/ (3 files)
tests/pagination/ (4 files)
tests/playwright_tests/ (3 files)
tests/postgres_tests/ (29 files)
tests/prefetch_related/ (5 files)
tests/project_template/ (4 files)
tests/properties/ (3 files)
tests/proxy_model_inheritance/ (7 files)
tests/proxy_models/ (6 files)
tests/queries/ (12 files)
tests/queryset_pickle/ (3 files)
tests/raw_query/ (3 files)
… 2347 more files
~~~~

## cobra

5970 chars, 141 lines, budget 6000

~~~~text
./ (37 files)
.github/ (4 files)
.github/workflows/ (2 files)
assets/ (1 files)
doc/ (11 files)
site/ (13 files)
site/content/ (13 files)
site/content/user_guide.md:1 heading User Guide
site/content/user_guide.md:28 heading Using the Cobra Generator
site/content/user_guide.md:35 heading Using the Cobra Library
site/content/user_guide.md:40 heading Create rootCmd
site/content/user_guide.md:139 heading Create your main.go
site/content/user_guide.md:156 heading Create additional commands
site/content/user_guide.md:187 heading Organizing subcommands
site/content/user_guide.md:218 heading Returning and handling errors
site/content/user_guide.md:249 heading Working with Flags
site/content/user_guide.md:253 heading Assign flags to a command
site/content/user_guide.md:266 heading Persistent Flags
site/content/user_guide.md:276 heading Local Flags
site/content/projects_using_cobra.md:1 heading Projects using Cobra
command.go:17 package cobra
command.go:45 type Group
command.go:54 type Command
command.go:269 method Context
command.go:275 method SetContext
command.go:281 method SetArgs
command.go:289 method SetOutput
command.go:296 method SetOut
command.go:302 method SetErr
command.go:308 method SetIn
command.go:313 method SetUsageFunc
command.go:318 method SetUsageTemplate
command_test.go:15 package cobra
command_test.go:30 fn emptyRun
command_test.go:32 fn executeCommand
command_test.go:37 fn executeCommandWithContext
command_test.go:48 fn executeCommandC
command_test.go:59 fn executeCommandWithContextC
command_test.go:70 fn resetCommandLineFlagSet
command_test.go:74 fn checkStringContains
command_test.go:80 fn checkStringOmits
command_test.go:86 const onetwo
command_test.go:88 fn TestSingleCommand
command_test.go:113 fn TestChildCommand
args_test.go:15 package cobra
args_test.go:23 fn getCommand
args_test.go:35 fn expectSuccess
args_test.go:44 fn validOnlyWithInvalidArgs
args_test.go:55 fn noArgsWithArgs
args_test.go:66 fn minimumNArgsWithLessArgs
args_test.go:77 fn maximumNArgsWithMoreArgs
args_test.go:88 fn exactArgsWithInvalidCount
args_test.go:99 fn rangeArgsWithInvalidCount
args_test.go:110 fn noDuplicateArgsWithDuplicate
args_test.go:123 fn TestNoArgs
args_test.go:129 fn TestNoArgs_WithArgs
completions_test.go:15 package cobra
completions_test.go:27 fn validArgsFunc
completions_test.go:41 fn validArgsFunc2
completions_test.go:55 fn TestCmdNameCompletionInGo
completions_test.go:157 fn TestNoCmdNameCompletionInGo
completions_test.go:322 fn TestValidArgsCompletionInGo
completions_test.go:376 fn TestValidArgsAndCmdCompletionInGo
completions_test.go:426 fn TestValidArgsFuncAndCmdCompletionInGo
completions_test.go:493 fn TestFlagNameCompletionInGo
completions_test.go:583 fn TestFlagNameCompletionInGoWithDesc
completions_test.go:676 type customMultiString
completions_test.go:680 method String
completions.go:15 package cobra
completions.go:47 type flagCompError
completions.go:52 method Error
completions.go:107 type CompletionOptions
completions.go:123 method SetDefaultShellCompDirective
completions.go:136 type Completion
completions.go:139 type CompletionFunc
completions.go:142 fn CompletionWithDesc
completions.go:151 fn NoFileCompletions
completions.go:160 fn FixedCompletions
completions.go:170 method RegisterFlagCompletionFunc
completions.go:186 method GetFlagCompletionFunc
site/content/completions/_index.md:1 heading Generating shell completions
site/content/completions/_index.md:14 heading Creating your own completion command
site/content/completions/_index.md:93 heading Adapting the default completion command
site/content/completions/_index.md:118 heading Customizing completions
site/content/completions/_index.md:122 heading Completion of nouns
site/content/completions/_index.md:124 heading Static completion of nouns
site/content/completions/_index.md:152 heading Aliases for nouns
site/content/completions/_index.md:168 heading Dynamic completion of nouns
site/content/completions/_index.md:240 heading Debugging
site/content/completions/_index.md:273 heading Completions for flags
site/content/completions/_index.md:275 heading Mark flags as required
site/content/completions/_index.md:291 heading Specify dynamic flag completion
bash_completions.go:15 package cobra
bash_completions.go:36 fn writePreamble
bash_completions.go:404 fn writePostscript
bash_completions.go:447 fn writeCommands
bash_completions.go:459 fn writeFlagHandler
bash_completions.go:495 const cbn
bash_completions.go:497 fn writeShortFlag
bash_completions.go:508 fn writeFlag
bash_completions.go:523 fn writeLocalNonPersistentFlag
bash_completions.go:536 fn prepareCustomAnnotationsForFlags
bash_completions.go:551 fn writeFlags
bash_completions.go:593 fn writeRequiredFlag
cobra.go:18 package cobra
cobra.go:85 fn AddTemplateFunc
cobra.go:91 fn AddTemplateFuncs
cobra.go:99 fn OnInitialize
cobra.go:105 fn OnFinalize
cobra.go:114 fn Gt
cobra.go:144 fn Eq
cobra.go:159 fn trimRightSpace
cobra.go:166 fn appendIfNotPresent
cobra.go:174 fn rpad
cobra.go:179 fn tmpl
cobra.go:192 fn ld
bash_completions_test.go:15 package cobra
bash_completions_test.go:27 fn checkOmit
bash_completions_test.go:33 fn check
bash_completions_test.go:39 fn checkNumOccurrences
bash_completions_test.go:46 fn checkRegex
bash_completions_test.go:56 fn runShellCheck
bash_completions_test.go:78 const bashCompletionFunc
bash_completions_test.go:83 fn TestBashCompletions
bash_completions_test.go:229 fn TestBashCompletionHiddenFlag
bash_completions_test.go:245 fn TestBashCompletionDeprecatedFlag
bash_completions_test.go:261 fn TestBashCompletionTraverseChildren
bash_completions_test.go:279 fn TestBashCompletionNoActiveHelp
args.go:15 package cobra
args.go:28 fn legacyArgs
args.go:42 fn NoArgs
args.go:51 fn OnlyValidArgs
args.go:69 fn NoDuplicateArgs
args.go:82 fn ArbitraryArgs
args.go:87 fn MinimumNArgs
args.go:97 fn MaximumNArgs
args.go:107 fn ExactArgs
args.go:117 fn RangeArgs
args.go:127 fn MatchAll
args.go:142 fn ExactValidArgs
… 46 more files
~~~~

## hugo

5990 chars, 207 lines, budget 6000

~~~~text
./ (26 files)
.circleci/ (1 files)
.github/ (8 files)
.github/ISSUE_TEMPLATE/ (3 files)
.github/workflows/ (3 files)
bufferpool/ (2 files)
cache/ (13 files)
cache/dynacache/ (2 files)
cache/filecache/ (7 files)
cache/httpcache/ (3 files)
codegen/ (3 files)
commands/ (19 files)
common/ (116 files)
common/collections/ (8 files)
common/constants/ (1 files)
common/hashing/ (2 files)
common/hdebug/ (1 files)
common/herrors/ (8 files)
common/hexec/ (6 files)
common/hhtml/ (2 files)
common/himage/ (1 files)
common/hiter/ (1 files)
common/hmaps/ (10 files)
common/hreflect/ (6 files)
common/hstore/ (2 files)
common/hstrings/ (2 files)
common/hsync/ (2 files)
common/htime/ (3 files)
common/hugio/ (7 files)
common/hugo/ (6 files)
common/loggers/ (7 files)
common/math/ (2 files)
common/para/ (2 files)
common/paths/ (9 files)
common/predicate/ (3 files)
common/rungroup/ (2 files)
common/tasks/ (1 files)
common/terminal/ (2 files)
common/text/ (4 files)
common/types/ (10 files)
common/urls/ (3 files)
common/version/ (2 files)
compare/ (4 files)
config/ (29 files)
config/allconfig/ (7 files)
config/privacy/ (2 files)
config/security/ (5 files)
config/services/ (2 files)
config/testconfig/ (1 files)
create/ (36 files)
create/skeletons/ (34 files)
deploy/ (7 files)
deploy/deployconfig/ (2 files)
deps/ (2 files)
docs/ (1277 files)
docs/.github/ (6 files)
docs/archetypes/ (5 files)
docs/assets/ (49 files)
docs/content/ (1081 files)
docs/data/ (7 files)
docs/layouts/ (80 files)
docs/scripts/ (1 files)
docs/static/ (31 files)
docshelper/ (1 files)
helpers/ (14 files)
htesting/ (3 files)
htesting/hqt/ (1 files)
hugofs/ (30 files)
hugofs/files/ (2 files)
hugofs/hglob/ (4 files)
hugolib/ (133 files)
hugolib/doctree/ (8 files)
hugolib/filesystems/ (2 files)
hugolib/pagesfromdata/ (3 files)
hugolib/paths/ (1 files)
hugolib/roles/ (2 files)
hugolib/segments/ (3 files)
hugolib/sitesmatrix/ (5 files)
hugolib/testdata/ (6 files)
hugolib/testsite/ (4 files)
hugolib/versions/ (2 files)
identity/ (9 files)
identity/identitytesting/ (1 files)
internal/ (48 files)
internal/js/ (11 files)
internal/warpc/ (37 files)
langs/ (8 files)
langs/i18n/ (4 files)
livereload/ (7 files)
livereload/gen/ (2 files)
markup/ (60 files)
markup/asciidocext/ (5 files)
markup/blackfriday/ (1 files)
markup/converter/ (2 files)
markup/goldmark/ (25 files)
markup/highlight/ (7 files)
markup/internal/ (2 files)
markup/markup_config/ (2 files)
markup/org/ (2 files)
markup/pandoc/ (5 files)
markup/rst/ (4 files)
markup/tableofcontents/ (3 files)
media/ (26 files)
media/testdata/ (21 files)
metrics/ (2 files)
minifiers/ (4 files)
modules/ (13 files)
modules/npm/ (3 files)
navigation/ (4 files)
output/ (6 files)
parser/ (23 files)
parser/metadecoders/ (6 files)
parser/pageparser/ (13 files)
publisher/ (3 files)
related/ (3 files)
releaser/ (1 files)
resources/ (298 files)
resources/assets/ (1 files)
resources/images/ (129 files)
resources/internal/ (3 files)
resources/jsconfig/ (2 files)
resources/kinds/ (2 files)
resources/page/ (58 files)
resources/postpub/ (3 files)
resources/resource/ (7 files)
resources/resource_factories/ (6 files)
resources/resource_transformers/ (24 files)
resources/testdata/ (46 files)
scripts/ (3 files)
scripts/docker/ (1 files)
scripts/fork_go_templates/ (2 files)
snap/ (2 files)
snap/local/ (1 files)
source/ (3 files)
testscripts/ (89 files)
testscripts/commands/ (65 files)
testscripts/server/ (20 files)
testscripts/unfinished/ (1 files)
testscripts/withdeploy-off/ (1 files)
testscripts/withdeploy/ (1 files)
tpl/ (270 files)
tpl/cast/ (5 files)
tpl/collections/ (24 files)
tpl/compare/ (4 files)
tpl/crypto/ (4 files)
tpl/css/ (3 files)
tpl/debug/ (3 files)
tpl/diagrams/ (3 files)
tpl/encoding/ (3 files)
tpl/fmt/ (3 files)
tpl/hash/ (2 files)
tpl/hugo/ (1 files)
tpl/images/ (10 files)
tpl/inflect/ (3 files)
tpl/internal/ (76 files)
tpl/js/ (2 files)
tpl/lang/ (3 files)
tpl/math/ (4 files)
tpl/openapi/ (4 files)
tpl/os/ (4 files)
tpl/page/ (2 files)
tpl/partials/ (3 files)
tpl/path/ (3 files)
tpl/reflect/ (4 files)
tpl/resources/ (3 files)
tpl/safe/ (3 files)
tpl/site/ (1 files)
tpl/strings/ (8 files)
tpl/templates/ (6 files)
tpl/testinginternal/ (2 files)
tpl/time/ (4 files)
tpl/tplimpl/ (55 files)
tpl/tplimplinit/ (1 files)
tpl/transform/ (9 files)
tpl/urls/ (3 files)
transform/ (9 files)
transform/livereloadinject/ (2 files)
transform/metainject/ (2 files)
transform/urlreplacers/ (3 files)
watcher/ (5 files)
watcher/filenotify/ (4 files)
CONTRIBUTING.md:1 heading Contributing to Hugo
CONTRIBUTING.md:14 heading Table of Contents
CONTRIBUTING.md:25 heading Asking Support Questions
CONTRIBUTING.md:30 heading Reporting Issues
CONTRIBUTING.md:43 heading Code Contribution
CONTRIBUTING.md:60 heading Submitting Patches
CONTRIBUTING.md:64 heading Code Contribution Guidelines
CONTRIBUTING.md:81 heading AI Assistance Notice
CONTRIBUTING.md:94 heading Git Commit Message Guidelines
CONTRIBUTING.md:126 heading Fetching the Sources From GitHub
CONTRIBUTING.md:174 heading Building Hugo with Your Changes
tpl/internal/go_templates/texttemplate/parse/node.go:7 package parse
tpl/internal/go_templates/texttemplate/parse/node.go:20 type Node
tpl/internal/go_templates/texttemplate/parse/node.go:42 method Position
tpl/internal/go_templates/texttemplate/parse/node.go:48 method Type
tpl/internal/go_templates/texttemplate/parse/node.go:81 type ListNode
tpl/internal/go_templates/texttemplate/parse/node.go:88 method newList
tpl/internal/go_templates/texttemplate/parse/node.go:92 method append
tpl/internal/go_templates/texttemplate/parse/node.go:96 method tree
tpl/internal/go_templates/texttemplate/parse/node.go:100 method String
tpl/internal/go_templates/texttemplate/parse/node.go:106 method writeTo
tpl/internal/go_templates/texttemplate/parse/node.go:112 method CopyList
tpl/internal/go_templates/texttemplate/parse/node.go:123 method Copy
livereload/livereload.js:917 block require
livereload/livereload.js:1286 block $export
… 1311 more files
~~~~

## redis

5980 chars, 142 lines, budget 6000

~~~~text
./ (21 files)
.config/ (1 files)
.github/ (16 files)
.github/ISSUE_TEMPLATE/ (5 files)
.github/workflows/ (10 files)
deps/ (769 files)
deps/croaring/ (58 files)
deps/fpconv/ (6 files)
deps/hdr_histogram/ (7 files)
deps/hiredis/ (73 files)
deps/jemalloc/ (469 files)
deps/linenoise/ (6 files)
deps/lua/ (110 files)
deps/tre/ (31 files)
deps/xxhash/ (7 files)
docker/ (1 files)
modules/ (69 files)
modules/vector-sets/ (62 files)
scripts/ (13 files)
scripts/lib/ (1 files)
src/ (717 files)
src/commands/ (481 files)
src/modules/ (10 files)
tests/ (312 files)
tests/assets/ (17 files)
tests/helpers/ (4 files)
tests/integration/ (31 files)
tests/modules/ (49 files)
tests/sentinel/ (26 files)
tests/support/ (11 files)
tests/tmp/ (1 files)
tests/unit/ (169 files)
tests/vectorset/ (1 files)
tools/ (2 files)
utils/ (40 files)
utils/create-cluster/ (3 files)
utils/graphs/ (2 files)
utils/hyperloglog/ (3 files)
utils/lru/ (3 files)
utils/releasetools/ (5 files)
utils/req-res-validator/ (1 files)
utils/srandmember/ (3 files)
deps/jemalloc/configure:100 block IFS
deps/jemalloc/configure:184 block $
deps/jemalloc/configure:1253 block Try
deps/jemalloc/configure:1416 block Configuration
deps/jemalloc/configure:1427 block Installation
deps/jemalloc/configure:1440 block Fine
deps/jemalloc/configure:1465 block System
deps/jemalloc/configure:1475 block Optional
deps/jemalloc/configure:1516 block Optional
deps/jemalloc/configure:1548 block Some
deps/jemalloc/configure:2461 block See
deps/jemalloc/configure:2493 struct stat
src/bitroar.c:89 block bitroarGet
src/bitroar.c:95 block bitroarAdjustAllocSize
src/bitroar.c:137 block bitroarReverseByte
src/bitroar.c:144 block bitroarRawChunkFitsArray
src/bitroar.c:206 block bitroarFromRaw
src/bitroar.c:233 block bitroarNormalizeAlignment
src/bitroar.c:258 block bitroarAlignedMalloc
src/bitroar.c:264 block bitroarAlignedAllocBase
src/bitroar.c:270 block bitroarAlignedMalloc
src/bitroar.c:287 block bitroarAlignedAllocBase
src/bitroar.c:293 block bitroarAlignedFree
src/bitroar.c:299 block bitroarMallocSize
deps/croaring/README.md:1 heading CRoaring
deps/croaring/README.md:12 heading Table of Contents
deps/croaring/README.md:47 heading Introduction
deps/croaring/README.md:81 heading Objective
deps/croaring/README.md:91 heading Requirements
deps/croaring/README.md:102 heading Quick Start
deps/croaring/README.md:181 heading How to use the library?
deps/croaring/README.md:190 heading The C API
deps/croaring/README.md:252 heading The C++ API
deps/croaring/README.md:313 heading Using Roaring as a CPM dependency
deps/croaring/README.md:344 heading Using as a CMake dependency with FetchContent
deps/croaring/README.md:381 heading Amalgamating
modules/vector-sets/hnsw.c:182 block pq_new
modules/vector-sets/hnsw.c:198 block pq_free
modules/vector-sets/hnsw.c:205 block pq_push
modules/vector-sets/hnsw.c:234 block pq_pop
modules/vector-sets/hnsw.c:244 block pq_max_distance
modules/vector-sets/hnsw.c:252 block hnsw_cpu_supports_popcnt
modules/vector-sets/hnsw.c:265 block hnsw_popcount64
modules/vector-sets/hnsw.c:279 block hnsw_popcount
modules/vector-sets/hnsw.c:289 block hnsw_vectors_distance_bin
modules/vector-sets/hnsw.c:303 block vectors_distance_float_avx512
modules/vector-sets/hnsw.c:329 block vectors_distance_float_avx2
modules/vector-sets/hnsw.c:370 block vectors_distance_float
src/server.h:74 struct redisObject
src/server.h:75 struct RedisModule
src/server.h:78 struct RedisModuleKeyOptCtx
src/server.h:109 block kvSpecInit
src/server.h:116 struct hdr_histogram
src/server.h:975 struct RedisModule
src/server.h:976 struct RedisModuleIO
src/server.h:977 struct RedisModuleDigest
src/server.h:978 struct RedisModuleCtx
src/server.h:979 struct moduleLoadQueueEntry
src/server.h:980 struct RedisModuleCommand
src/server.h:981 struct clusterState
deps/croaring/src/roaring.c:21 namespace roaring
deps/croaring/src/roaring.c:22 namespace api
deps/croaring/src/roaring.c:41 block is_cow
deps/croaring/src/roaring.c:44 block is_frozen
deps/croaring/src/roaring.c:86 block roaring_bitmap_create_with_capacity
deps/croaring/src/roaring.c:100 block roaring_bitmap_init_with_capacity
deps/croaring/src/roaring.c:195 block roaring_bitmap_of_ptr
deps/croaring/src/roaring.c:201 block roaring_bitmap_of
deps/croaring/src/roaring.c:216 block minimum_uint64
deps/croaring/src/roaring.c:341 block roaring_bitmap_printf
deps/croaring/src/roaring.c:356 block roaring_bitmap_printf_describe
deps/croaring/src/roaring.c:421 block roaring_contains_shared
deps/hiredis/README.md:6 heading HIREDIS
deps/hiredis/README.md:26 heading Upgrading to `1.1.0`
deps/hiredis/README.md:33 heading Upgrading to `1.0.2`
deps/hiredis/README.md:39 heading Upgrading to `1.0.0`
deps/hiredis/README.md:48 heading IMPORTANT:  Breaking changes from `0.14.1` -> `1.0.0`
deps/hiredis/README.md:54 heading IMPORTANT:  Breaking changes when upgrading from 0.13.x -> 0.14.x
deps/hiredis/README.md:66 heading Upgrading from `<0.9.0`
deps/hiredis/README.md:73 heading Synchronous API
deps/hiredis/README.md:83 heading Connecting
deps/hiredis/README.md:128 heading Configurable redisOptions flags
deps/hiredis/README.md:143 heading Other configuration using socket options
deps/hiredis/README.md:173 heading Sending commands
deps/hiredis/CMakeLists.txt:10 block MACRO
deps/hiredis/CMakeLists.txt:31 block SET
deps/hiredis/CMakeLists.txt:42 block IF
deps/hiredis/CMakeLists.txt:51 block SET_TARGET_PROPERTIES
deps/hiredis/CMakeLists.txt:54 block IF
deps/hiredis/CMakeLists.txt:58 block IF
deps/hiredis/CMakeLists.txt:60 block ELSEIF
deps/hiredis/CMakeLists.txt:62 block ELSEIF
deps/hiredis/CMakeLists.txt:96 block INSTALL
deps/hiredis/CMakeLists.txt:109 block INSTALL
deps/hiredis/CMakeLists.txt:112 block INSTALL
deps/hiredis/CMakeLists.txt:115 block INSTALL
modules/vector-sets/README.md:12 heading Installation
modules/vector-sets/README.md:32 heading Reference of available commands
modules/vector-sets/README.md:373 heading Filtered search
… 878 more files
~~~~


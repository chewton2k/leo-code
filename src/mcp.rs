//! Loopback MCP endpoint exposing one Code Mode tool, `leo_run`: the agent writes a short
//! JavaScript program against the `leo` API, it runs in an embedded QuickJS sandbox, and only
//! the program's return value goes back into the agent's context.

use crate::codex::codex_model;
use crate::core::{Core, JOB_PREFIX, TurnStart, sealed, setup_failure, transient, under_fix, unix_now, usage_spent};
use crate::computer;
use crate::graph;
use crate::state::*;
use rquickjs::{Context, Function, Promise, Runtime};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

pub const MAX_DEPTH: u8 = 1;
pub(crate) const DEFAULT_TIER: &str = "medium";
const RETURN_CAP: usize = 4000;
const MIN_TASK: usize = 80;
const TOUCHED_CAP: usize = 30;
const RUN_LIMIT: Duration = Duration::from_secs(1500);
const AGY_RUN_LIMIT: Duration = Duration::from_secs(170);
const WAIT_RESERVE: Duration = Duration::from_secs(30);
const REPORT_CHARS: usize = 500;
const REPORTS_MAX: usize = 5;
const PACK_CAP: usize = 6000;
const GIT_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) const CODEX_TIERS: [(&str, &str, &[&str]); 3] =
    [("small", "small", &["luna", "terra"]), ("medium", "mid", &["sol"]), ("large", "top", &["astra"])];

pub(crate) fn codex_tier_index(tier: &str) -> Option<usize> {
    CODEX_TIERS.iter().position(|(name, _, _)| *name == tier)
}

#[derive(Default)]
struct Coordination {
    keys: Mutex<HashMap<(String, String), String>>,
    checkouts: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    approvals: Mutex<HashMap<String, HashSet<String>>>,
    /// Pack files of each running worker, for overlap prediction; dropped once the worker is final.
    packs: Mutex<HashMap<String, Vec<String>>>,
    /// Dispatch-time fields (pack_files, tier_source, predicted_overlap) merged into a worker's Result.
    meta: Mutex<HashMap<String, Value>>,
    reports: Mutex<HashMap<String, Reports>>,
    /// `diff_stat` and the bloat fields per (worker, turn), so a finished worker's git diff runs once.
    digests: Mutex<HashMap<(String, u64), Value>>,
}

#[derive(Default)]
struct Reports {
    sent: usize,
    unread: Vec<String>,
    /// Written during a fix, so only a lead under the same guard reads them, even after the worker's is lifted.
    fix: bool,
}

const HOOK: &str = "codex-hook";

pub struct Endpoint {
    pub port: u16,
    tokens: Mutex<HashMap<String, String>>,
    coordination: Arc<Coordination>,
    /// Owner-only folder for Claude's MCP config files, so tokens never appear in `ps` output.
    dir: std::path::PathBuf,
}

impl Endpoint {
    pub fn revoke(&self, thread: &str, workers: &[String]) {
        self.tokens.lock().unwrap().retain(|_, id| id != thread && !workers.contains(id));
    }

    /// Folder holding the Claude MCP config files, which carry bearer tokens; agents are denied reads here.
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    fn token_for(&self, thread: &str) -> String {
        let mut map = self.tokens.lock().unwrap();
        if let Some((tok, _)) = map.iter().find(|(_, t)| *t == thread) {
            return tok.clone();
        }
        let tok = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        map.insert(tok.clone(), thread.to_string());
        tok
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    /// Write this thread's Claude MCP config (leo) to a 0600 file and return its path.
    pub fn claude_config_file(&self, thread: &str, tools: &[crate::tools::Ready]) -> Result<std::path::PathBuf, String> {
        let leo = json!({"type": "http", "url": self.url(), "headers": self.fresh_headers(thread), "timeout": RUN_LIMIT.as_millis() as u64 + 300_000});
        let path = self.dir.join(format!("{thread}.json"));
        let mut config = claude_mcp_json(leo);
        for tool in tools {
            config["mcpServers"][&tool.name] = tool.claude();
        }
        write_private(&self.dir, &path, &config)?;
        Ok(path)
    }

    pub fn agy_server(&self, thread: &str) -> (String, Value) {
        let bearer = self.fresh_headers(thread)["Authorization"].clone();
        (self.token_for(thread), json!({"type": "http", "name": "leo", "url": self.url(), "headers": [{"name": "Authorization", "value": bearer}]}))
    }

    pub fn hook_file(&self) -> Option<std::path::PathBuf> {
        let path = self.dir.join("codex-hook.json");
        let asks = json!({"port": self.port, "token": self.token_for(HOOK)});
        write_private(&self.dir, &path, &asks).ok().map(|()| path)
    }

    pub fn forget(&self, token: &str) {
        self.tokens.lock().unwrap().remove(token);
    }

    fn fresh_headers(&self, thread: &str) -> Value {
        // A fresh token per spawn, so one read during an earlier spawn's short file lifetime is useless now.
        self.tokens.lock().unwrap().retain(|_, id| id != thread);
        json!({"Authorization": format!("Bearer {}", self.token_for(thread))})
    }

    pub fn copilot_config(&self, thread: &str) -> (String, copilot_sdk::McpServerConfig) {
        self.tokens.lock().unwrap().retain(|_, id| id != thread);
        let token = self.token_for(thread);
        let server = copilot_sdk::McpServerConfig::Http(copilot_sdk::McpHttpServerConfig {
            tools: Some(vec!["leo_run".into()]),
            url: self.url(),
            headers: [("Authorization".into(), format!("Bearer {token}"))].into(),
            timeout: Some(1_800_000),
            ..Default::default()
        });
        (token, server)
    }

    pub fn codex_config(&self, thread: &str) -> Value {
        json!({"url": self.url(), "http_headers": {"Authorization": format!("Bearer {}", self.token_for(thread))}, "default_tools_approval_mode": "approve", "tool_timeout_sec": 1800})
    }

    fn thread_for(&self, auth: Option<&str>) -> Option<String> {
        let tok = auth?.strip_prefix("Bearer ")?;
        self.tokens.lock().unwrap().get(tok).cloned()
    }
}

fn write_private(root: &std::path::Path, path: &std::path::Path, value: &Value) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let failed = |e: std::io::Error| format!("Could not prepare delegation: {e}");
    let folder = path.parent().unwrap_or(root);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder).map_err(failed)?;
    let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700));
    let _ = std::fs::remove_file(path);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut f| f.write_all(value.to_string().as_bytes()))
        .map_err(failed)
}

fn claude_mcp_json(leo: Value) -> Value {
    json!({"mcpServers": {"leo": leo}})
}

pub fn start(core: &Arc<Core>, dir: std::path::PathBuf) -> Result<(), String> {
    let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| format!("Delegation is off: could not open a local port ({e})"))?;
    let port = server.server_addr().to_ip().map(|a| a.port()).ok_or("Delegation is off: no local port")?;
    if dir.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        let _ = std::fs::remove_file(&dir);
    }
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if entry.path().extension().is_some_and(|kind| kind == "json") {
            let _ = std::fs::remove_file(entry.path());
        } else if entry.path().extension().is_some_and(|kind| kind == "agy") {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let _ = core.mcp.set(Endpoint { port, tokens: Mutex::new(HashMap::new()), coordination: Arc::default(), dir });
    let weak = Arc::downgrade(core);
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            // Authenticate before spending a thread on the request.
            let auth = req.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.as_str().to_string());
            let Some(core) = weak.upgrade() else { return };
            let Some(thread) = core.mcp.get().and_then(|e| e.thread_for(auth.as_deref())) else {
                let _ = req.respond(tiny_http::Response::empty(401));
                continue;
            };
            let weak = weak.clone();
            std::thread::spawn(move || serve(weak, thread, req));
        }
    });
    Ok(())
}

fn serve(core: Weak<Core>, thread: String, mut req: tiny_http::Request) {
    use tiny_http::{Header, Response};
    let Some(core) = core.upgrade() else { return };
    if *req.method() != tiny_http::Method::Post {
        let _ = req.respond(Response::empty(405));
        return;
    }
    let mut body = String::new();
    let read = std::io::Read::read_to_string(&mut std::io::Read::take(req.as_reader(), (1 << 20) + 1), &mut body);
    if read.is_err() || body.len() > 1 << 20 {
        let _ = req.respond(Response::empty(if read.is_err() { 400 } else { 413 }));
        return;
    }
    let Ok(msg) = serde_json::from_str::<Value>(&body) else {
        let _ = req.respond(Response::empty(400));
        return;
    };
    if thread == HOOK {
        let deny = crate::codex::held::hook(&core, &msg);
        let _ = req.respond(Response::from_string(json!({"deny": deny}).to_string()));
        return;
    }
    match handle(&core, &thread, &msg) {
        None => {
            let _ = req.respond(Response::empty(202));
        }
        Some(out) => {
            let header = Header::from_bytes("Content-Type", "application/json").unwrap();
            let _ = req.respond(Response::from_string(out.to_string()).with_header(header));
            // A collapse restarts the turn only once its tool call has returned.
            core.stop_for_rebuild(&thread);
        }
    }
}

/// JSON-RPC handling; `None` for notifications.
pub fn handle(core: &Arc<Core>, thread: &str, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let result = match msg["method"].as_str().unwrap_or_default() {
        "initialize" => Ok(json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "leo", "version": env!("CARGO_PKG_VERSION")},
            "instructions": match core.lock().thread(thread) {
                Some(t) if t.is_worker() => "Use leo_run for project queries and context usage.",
                Some(t) if is_home(t) => "Use leo_run to run tasks in projects with leo.captains and to keep your memory.",
                _ => "Use leo_run to hand self-contained subtasks to worker agents in parallel; one script can delegate, wait and summarize.",
            },
        })),
        "ping" => Ok(json!({})),
        "tools/list" => {
            let st = core.lock();
            let t = st.thread(thread);
            let auto = t.is_some_and(|t| t.auto);
            let mut settings = st.settings.clone();
            settings.task_routing |= auto;
            let home = t.is_some_and(is_home);
            let mut tool = tool_definition(&settings, home || t.is_some_and(Thread::is_worker));
            if home && let Some(api) = tool["description"].as_str() {
                tool["description"] = api.replace(REPORT_API, "").into();
                tool["_meta"]["anthropic/alwaysLoad"] = true.into();
            }
            // Auto's main agent runs a mid model, so hard work has to be able to go above it.
            if auto && let Some(api) = tool["description"].as_str() {
                tool["description"] = api.replace(TIER_CAP, "Tier large may run a stronger model than yours: give it the hard work.").into();
            }
            let captain_api = t.and_then(|t| if is_chief(t) { Some(CHIEF_API) } else { is_home(t).then_some(HOME_API) });
            let journal_api = t.filter(|t| State::is_captain_lead(t)).map(|_| JOURNAL_API);
            let project_api = t.filter(|t| in_group(&st, t) && st.holds_repos(st.main_project(&t.project)) && !crate::core::from_fork(&st, thread)).map(|_| PROJECT_API);
            let peers_api = t.filter(|t| crate::core::peers::meets(&st, t) && !crate::core::from_fork(&st, thread)).map(|_| if project_api.is_some() { SEND_API } else { PEERS_API });
            let own_api = t.filter(|t| crate::core::checks::own_work(&st, t)).map(|_| OWN_API);
            for extra in captain_api.into_iter().chain(journal_api).chain(project_api).chain(peers_api).chain(own_api) {
                if let Some(api) = tool["description"].as_str() {
                    tool["description"] = format!("{api}\n\n{extra}").into();
                }
            }
            Ok(json!({"tools": [tool]}))
        }
        "tools/call" if msg["params"]["name"] == "leo_run" => {
            let code = msg["params"]["arguments"]["code"].as_str().unwrap_or_default();
            let ran = if code.trim().is_empty() {
                Err("leo_run needs code: a JavaScript function body, such as `return leo.map()`.".into())
            } else {
                run(core, thread, code)
            };
            Ok(match ran {
                Ok(text) => json!({"content": [{"type": "text", "text": text}]}),
                Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
            })
        }
        m => Err(json!({"code": -32601, "message": format!("unknown method {m}")})),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
    })
}

const API: &str = r#"declare const leo: {
{CONTEXT}{REPORT}{WORKER_CONTROL}  /** Project memory; ns: patterns|decisions|failures|tasks|swarm (lead-scoped, 24h; workers write only here). */
  memory: { put(k: string, v: string, o?: { namespace?: string; tags?: string[]; pin?: boolean }): any; get(k: string, ns?: string): any; search(q: string, o?: { namespace?: string; limit?: number }): any[]; list(ns?: string, limit?: number): any[]; delete(k: string, ns?: string): boolean; stats(): any };
  /** Measured goal (/leo:goal) of this thread or a worker id; null if none. */
  goal(id?: string): { cmd: string; max: boolean; target: number | null; objective: string; history: number[] } | null;
  /** Symbols in one project file. */
  outline(path: string): Symbol[];
  /** Symbols matching query (exact, prefix, substring, subsequence). limit=20. */
  symbols(query: string, limit?: number): Symbol[];
  /** Functions resembling `text` or `at` ({path,line}), best first (tests excluded). limit=20. */
  similar(o: { text?: string; at?: { path: string; line: number }; limit?: number }): (Symbol & { score: number; why: string[] })[];
  /** Non-test functions (40+ tokens) with alike bodies, max 50. min Jaccard=0.8. */
  dupes(o?: { min?: number }): { a: Symbol; b: Symbol; score: number; tokens: number }[];
  /** Whole-word refs outside definitions. limit=20. */
  refs(name: string, limit?: number): { path: string; line: number; text: string }[];
  /** Compact repo map (folders + central symbols). budget chars=4000. */
  map(budget?: number): string;
{COMPUTER}
};
type Symbol = { name: string; kind: string; path: string; line: number; signature: string };
{WORKER_RESULT}// Errors thrown by leo methods have a boolean retryable property.
declare function print(...values: unknown[]): void;"#;

const CONTEXT_API: &str = r#"  /** Consider collapsing only once usage reaches 85%; originals stay retrievable with leo.context.get(tag). */
  context: {
    usage(): { tokens: number; window: number; percent: number };
    events(from?: number | string, to?: number | string): { tag: string; kind: string; chars: number; preview: string }[]; // inclusive, max 200; -9: last 9
    collapse(from: number | string, to: number | string, summary: string): string; // returns "from..to"; after this call returns, leo restarts the turn with your summary
    get(tag: string): string; // original event or inclusive range, up to 20,000 characters
  };
"#;

const WORKER_CONTROL_API: &str = r#"  status(id: string): Result;
  /** Start a worker on this project and return its id. Only leads can delegate.
   *  The worker sees only `task`. State the objective, scope, output and acceptance check.
   *  {routing}
   *  Put an `Acceptance:` or `Check:` line in the task; without one the Result carries suggestion: "add an acceptance check".
   *  Unless pack: false, leo appends hints (likely files, outlines, git diff --stat) to the worker's
   *  first message and lists the files as pack_files on the Result; verify them first.
   *  Workers should look for an existing helper (leo.symbols, leo.similar) before adding one; the hints list likely ones.
   *  If the task names a file another running worker's pack also holds, the Result carries
   *  predicted_overlap; use isolate: true.
   *  Replace the transcript with a short verified summary of files touched, the error and what was tried.
   *  A key reuses a still-active worker under this lead. isolate: true runs the worker in its
   *  own git worktree and branch (see branch on its Result), for parallel edits;
   *  you merge their branches with git. scout: true makes a read-only
   *  worker (no edits, shell limited to ls, cat, rg, grep, head, tail, wc, find, git status/log/diff/show).
   *  {profile_hint}connectors: true adds the user's MCP servers.
   *  {provider_hint} */
  delegate(o: { task: string;{tier_option} key?: string; isolate?: boolean; scout?: boolean; pack?: boolean;{profile_option} connectors?: boolean{provider_option} }): string;
  /** Block until the worker finishes, reports (see reports on its Result; wait again for the rest), needs a newly reported approval, or `seconds` pass.
   *  The default is 600 seconds, limited by the remaining tool deadline.
   *  With {format: "json"}, json holds the worker's final text parsed as JSON when it parses. */
  wait(id: string, seconds?: number, o?: { format?: "json" }): Result;
  /** Same as wait, returning every worker's status on completion, report, approval, or timeout. reports arrive once, so return them. */
  waitAll(ids: string[], seconds?: number, o?: { format?: "json" }): Result[];
  /** Steer a worker's running turn with extra instructions (it reads them after its current tool calls);
   *  an idle worker gets them as a new message. Only your own workers. */
  send(id: string, text: string): void;
  /** Stop a worker and its own workers. */
  cancel(id: string): void;
  /** Record your check of a worker. */
  report(id: string, passed: boolean): void;
"#;

const REPORT_API: &str = r#"  /** Tell your lead something to act on before you finish: a finding, blocker or wrong assumption.
   *  A waiting lead wakes. At most 5 reports of 500 characters; your final message still has to say everything. */
  report(text: string): void;
"#;

const COMPUTER_API: &str = r#"  /** Use this Mac (Settings > Agents > Let agents use this Mac). screenshot() saves a PNG of the main display; look at it with Read, view_image, read_file or view.
   *  x, y are screen points from the top-left: screenshot pixels / scale. scroll is in lines, positive dy scrolls down. key takes "cmd+shift+t", "return", "escape", "tab", "up", "a". */
  computer: { screenshot(): { path: string; width: number; height: number; scale: number }; click(x: number, y: number, o?: { button?: "left" | "right"; double?: boolean }): void; move(x: number, y: number): void; scroll(dx: number, dy: number): void; type(text: string): void; key(combo: string): void };"#;

const WORKER_RESULT_API: &str = r#"type Result = { id: string; name: string; status: "running" | "waiting_approval" | "stopping" | "done" | "failed" | "cancelled"; final: string | null; needs?: string; retryable: boolean; branch?: string; dirty?: boolean; ahead?: number; json?: unknown; touched: string[]; overlaps: { path: string; with: string }[]; reports?: string[]; diff_stat?: string; added_lines?: number; removed_lines?: number; added_symbols?: string[]; pack_files?: string[]; tier_source?: "explicit" | "suggested" | "escalated" | "learned"; tier_capped?: { asked: string; ran: string }; model_capped?: { asked: string; ran: string }; predicted_overlap?: { path: string; with: string }[]; suggestion?: string; plan?: { done: number; total: number }; confidence?: number[]; spike?: boolean };
// confidence and spike: the worker's `confidence: N` trail and whether it jumped without a check; a first value under 60 adds "verify" to suggestion.
// plan (workers that keep a todo plan): steps done of total; a finished worker with open steps may have quit early.
// dirty and ahead (isolated workers that finished): uncommitted changes in the worktree, and commits not yet in the project's HEAD.
// touched lists files the worker edited (Bash writes are not seen). overlaps lists files another of your workers also edited; check it before merging and serialize or reconcile those.
// diff_stat (finished workers that edited files): git diff --stat of the touched paths in the worker's directory.
// added_lines, removed_lines, added_symbols (same workers): lines changed since HEAD in the touched paths (new files count whole) and the symbol names they gained. Committed work no longer shows.
"#;

const CHIEF_API: &str = r#"You are the chief captain, so you also have leo.captains. Captains are standing agents, each with one job; the user sees them and can stop them. A captain with project null works across projects: every task for it runs in its own walled-off copy of the one project you name.
leo.captains: {
  list(): { captains: { id: string; name: string; project: string | null; job: string; status: "idle" | "working" | "needs_user" | "failed"; last: string | null; jobs?: { project: string; status: string; last: string | null }[] }[]; jobs: { project: string; status: string; last: string | null }[]; projects: string[] };
  /** Give a captain (id, name, or "me" for yourself) a task. project is required when its project is null or it is you, and must be one the user named in their last message. State the objective, scope and acceptance check. At most 8 per user message. Publishing from these tasks asks the user. size picks the model for a project task, never above your own: small for lookups, test runs and small edits; medium for ordinary changes; large (your own model) for reviews, debugging and design. */
  send(id: string, task: string, project?: string, size?: "small" | "medium" | "large"): string;
  /** Block until that captain's task is idle, needs the user, or `seconds` pass. last is the task's report. */
  wait(id: string, seconds?: number, project?: string): { status: "idle" | "working" | "needs_user" | "failed"; last: string | null; needs?: string };
  /** Stop a task you sent that is still running, when the user asks or it is no longer needed. */
  stop(id: string, project?: string): { status: "idle" | "working" | "needs_user" | "failed"; last: string | null };
  /** Suggest a new captain. Only this call records the suggestion: writing it in your reply does nothing. Nothing is created until the user clicks it in their Captains list. */
  propose(o: { name: string; job: string; skills?: string[] }): string;
};"#;

const HOME_API: &str = r#"You are a captain's home page, so you also have leo.captains. You have no project files here: every task runs in your own walled-off copy of one project.
leo.captains: {
  list(): { jobs: { project: string; status: "idle" | "working" | "needs_user" | "failed"; last: string | null }[]; projects: string[] };
  /** Run a task in a project. project must be one the user named in their last message; if several are open and they named none, ask. State the objective, scope and acceptance check. At most 8 per user message. Publishing from these tasks asks the user. size picks the model, never above your own: small for lookups, test runs and small edits; medium for ordinary changes; large (your own model) for reviews, debugging and design. */
  send(id: "me", task: string, project: string, size?: "small" | "medium" | "large"): string;
  /** Block until that task is idle, needs the user, or `seconds` pass. last is the task's report. */
  wait(id: "me", seconds: number, project: string): { status: "idle" | "working" | "needs_user" | "failed"; last: string | null; needs?: string };
  /** Stop a task you sent that is still running, when the user asks or it is no longer needed. */
  stop(id: "me", project: string): { status: "idle" | "working" | "needs_user" | "failed"; last: string | null };
};"#;

const JOURNAL_API: &str = r#"As a captain you also keep a running memory in leo.memory, apart from project memory: {
  /** Remember one line, at most 280 characters. */
  note(text: string): { saved: number; summarize: { span: string; lines: string[] } | null };
  /** Write the one-line summary of a span that note or log asked for; writing it again replaces it. */
  summarize(span: string, text: string): { summarize: { span: string; lines: string[] } | null };
  /** Notes containing every word, newest last. */
  recall(words: string): string[];
  zoom(span: string): string[];
  log(): { memory: string[]; summarize: { span: string; lines: string[] } | null };
};"#;

const PROJECT_API: &str = r#"This project holds several Git repositories, so you also have leo.project: {
  repos(): { name: string; path: string; branch: string | null; threads: number }[];
  /** The project's other threads, newest first, in every repository. */
  threads(): { id: string; title: string; repo: string; status: "working" | "needs_user" | "failed" | "idle"; branch: string | null; touched: string[] }[];
  /** What that thread was last asked, and its last answer. */
  read(id: string): { id: string; title: string; repo: string; status: string; branch: string | null; touched: string[]; asked: string | null; answer: string | null; folder: string };
};
delegate also takes repo: "name", which runs the worker in that repository; with isolate: true it gets its own branch there."#;

const SEND_API: &str = "leo.project.send(id: string, text: string): string gives a thread's agent one note.";

const PEERS_API: &str = "leo.project: this project's other threads. threads(): { id, title, status, branch, touched }[]; read(id): also asked, answer, folder; send(id, text): string gives its agent one note.";

const OWN_API: &str = r#"leo.review: another agent's review of this thread's change. Leo runs one by itself after you change code, so start one only when the person's message asks, once per message. {
  /** "new" looks for new problems; "fixes" only checks that the earlier comments were dealt with. Takes minutes; if state is "running", call read() to keep waiting. */
  start(kind: "new" | "fixes"): Review;
  read(): Review;
  /** Leave comment n as it is, and tell the person why in one line. */
  keep(n: number, why: string): void;
};
type Review = { state: "running" | "done" | "none"; tests: "passed" | "failed" | "not run"; fixed?: boolean; comments?: { n: number; severity: string; path: string; line: number; title: string; note: string; kept: string | null }[] };
leo.pr: this branch's pull request, or `number`. {
  read(number?: number): { number: number; url: string; state: string; conflicts: boolean; ready: boolean; merge_when_ready: boolean; checks: { name: string; state: "passed" | "failed" | "running" }[]; logs: string[]; comments: string[]; comments_by_others: number } | null;
  /** When the person wants a pull request: commit first; this pushes the branch and shows the pull request in the chat. */
  create(o: { title: string; body: string; base?: string; draft?: boolean }): { number: number; url: string; uncommitted: boolean; hooks_skipped: boolean };
  /** Leo merges it once its checks pass. Only when the person asked to merge. If checks are unfinished, say which and let the person choose to wait or merge now. */
  mergeWhenReady(on: boolean, number?: number): { on: boolean; unfinished?: string | null };
};
Scheduled tasks are the person's to make, in Settings > Scheduled tasks."#;

const CHIEF_SENDS: usize = 8;
const LIST_REPORT: usize = 1500;
const WAIT_REPORT: usize = 12_000;
const ASKED: &str = "Asked ";
const JOB_CARD: &str = "job · ";
const NEEDS_CHARS: usize = 300;
const PROPOSALS: usize = 4;
const GROUP_THREADS: usize = 40;

fn is_chief(t: &Thread) -> bool {
    !t.is_worker() && t.captain.as_ref().is_some_and(|c| c.chief)
}

fn is_home(t: &Thread) -> bool {
    !t.is_worker() && t.project.is_empty() && t.captain.is_some()
}

fn spaced(s: &str) -> String {
    s.to_lowercase().replace(['-', '_'], " ")
}

fn spans(text: &str, project: &str, loose: bool) -> Vec<std::ops::Range<usize>> {
    let fold = |s: &str| if loose { spaced(s) } else { s.to_lowercase() };
    let (lower, project) = (text.to_lowercase(), fold(project));
    let joins = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    fold(text).match_indices(&project)
        .map(|(at, found)| at..at + found.len())
        .filter(|at| !project.is_empty() && !lower[..at.start].chars().next_back().is_some_and(joins) && !lower[at.end..].chars().next().is_some_and(joins))
        .collect()
}

/// Words that spell a longer open project name do not also name a shorter one.
fn names(text: &str, project: &str, open: &[&str]) -> bool {
    let loose = |name: &str| !open.iter().any(|o| *o != name && spaced(o) == spaced(name));
    let longer: Vec<_> = open.iter().filter(|o| o.len() > project.len()).flat_map(|o| spans(text, o, loose(o))).collect();
    spans(text, project, loose(project)).iter().any(|s| !longer.iter().any(|l| l.start <= s.start && s.end <= l.end))
}

fn user_named(t: &Thread, project: &str, open: &[&str]) -> bool {
    let from_user = |i: &Item| i.kind == Kind::User && !i.text.starts_with("[leo]");
    t.items.iter().rposition(|i| from_user(i) && i.detail.is_empty())
        .is_some_and(|asked| t.items[asked..].iter().any(|i| from_user(i) && names(&i.text, project, open)))
}

fn known_as<'a>(project: &'a str, open: &[&'a str]) -> Vec<&'a str> {
    let Some((main, repo)) = project.split_once('/') else { return vec![project] };
    let shared = open.iter().any(|o| *o != project && o.rsplit('/').next().is_some_and(|name| spaced(name) == spaced(repo)));
    [project, main].into_iter().chain((!shared).then_some(repo)).collect()
}

fn jobs_of(st: &State, home: &str) -> Vec<Value> {
    st.threads.iter()
        .filter(|t| !t.archived && t.captain.as_ref().is_some_and(|c| c.home.as_deref() == Some(home)))
        .filter_map(|t| {
            let mut job = captain_state(t, LIST_REPORT);
            job["project"] = json!(st.full_name(st.project(&t.project)?));
            Some(job)
        })
        .collect()
}

fn needs(t: &Thread) -> Option<String> {
    let pending = t.items.iter().rev().filter(|_| t.status == Status::WaitingApproval && !t.fixing());
    let asked = pending.into_iter().find(|i| matches!(i.kind, Kind::Approval { answer: None, .. }))?;
    let detail = asked.questions().map(|all| all.into_iter().map(|q| q.question).collect::<Vec<_>>().join(" ")).unwrap_or_else(|| asked.detail.clone());
    let what: String = format!("{}: {detail}", asked.text).chars().take(NEEDS_CHARS).collect();
    Some(format!("Only the user can answer this, in leo. Tell them, and end your turn if nothing else is left. {what}"))
}

fn captain_state(t: &Thread, most: usize) -> Value {
    let status = if t.status == Status::WaitingApproval {
        "needs_user"
    } else if t.busy() {
        "working"
    } else if t.status == Status::Failed {
        "failed"
    } else {
        "idle"
    };
    // Its readers are never under the guard: what a fixing captain wrote stays with it.
    let last = t.final_text.as_deref().filter(|_| !t.fixing());
    let last = last.map(|s| match s.char_indices().nth(most) {
        Some((end, _)) => format!("{}\n… cut: {} more characters", &s[..end], s[end..].chars().count()),
        None => s.to_string(),
    });
    let mut state = json!({"status": status, "last": last});
    if let Some(needs) = needs(t) {
        state["needs"] = needs.into();
    }
    state
}

fn one_line<'a>(v: &'a Value, key: &str, max: usize) -> Result<&'a str, String> {
    let text = v[key].as_str().map(str::trim).unwrap_or_default();
    if text.is_empty() || text.chars().count() > max || text.chars().any(char::is_control) {
        return Err(format!("{key} must be one line of 1 to {max} characters"));
    }
    Ok(text)
}

fn in_group(st: &State, t: &Thread) -> bool {
    !t.walled && !t.fixing() && !t.scout && (st.holds_repos(st.main_project(&t.project)) || crate::core::peers::meets(st, t))
}

fn project_call(core: &Core, thread: &str, v: &Value) -> Result<Value, String> {
    let alone = "this thread works apart from the project's other threads";
    if core.runs_foreign_code(thread) {
        return Err("this thread runs code from a fork, so it stays apart from the other threads".into());
    }
    let state = |t: &Thread| match t.status {
        Status::WaitingApproval => "needs_user",
        Status::Failed => "failed",
        _ if t.busy() => "working",
        _ => "idle",
    };
    let (main, listed) = {
        let st = core.lock();
        let t = st.thread(thread).filter(|t| in_group(&st, t)).ok_or(alone)?;
        let main = st.main_project(&t.project).to_string();
        let listed: Vec<String> = st.threads.iter()
            .filter(|o| o.id != thread && (t.pair.is_none() || o.pair != t.pair) && t.parent.as_deref() != Some(&o.id) && !o.archived && o.parent.is_none() && !o.is_side_chat() && in_group(&st, o) && st.main_project(&o.project) == main)
            .map(|o| o.id.clone()).collect();
        (main, listed)
    };
    let row = |st: &State, t: &Thread| {
        let repo = st.project(&t.project).map(|p| p.name.clone());
        let touched: Vec<_> = t.touched_paths.iter().take(TOUCHED_CAP).collect();
        json!({"id": t.id, "title": crate::memory::hide_secrets(&t.title, "[hidden]", &|_| false), "repo": repo, "status": state(t), "branch": st.own_worktree(t).map(|cwd| st.branch_of(cwd)), "touched": touched})
    };
    match v["op"].as_str().unwrap_or_default() {
        "repos" => {
            let repos: Vec<(String, String, usize)> = {
                let st = core.lock();
                st.repos(&main).filter(|p| !p.archived)
                    .map(|p| (p.name.clone(), p.path.clone(), st.threads.iter().filter(|t| t.project == p.id && listed.contains(&t.id)).count())).collect()
            };
            Ok(repos.iter().map(|(name, path, threads)| json!({"name": name, "path": path, "branch": crate::git::current_branch(path), "threads": threads})).collect())
        }
        "threads" => {
            let foreign: Vec<&String> = listed.iter().filter(|id| core.runs_foreign_code(id)).collect();
            let st = core.lock();
            let mut found: Vec<&Thread> = listed.iter().filter(|id| !foreign.contains(id)).filter_map(|id| st.thread(id)).collect();
            found.sort_by_key(|t| std::cmp::Reverse(t.last_active));
            Ok(found.iter().take(GROUP_THREADS).map(|t| row(&st, t)).collect())
        }
        "read" => {
            let id = v["id"].as_str().unwrap_or_default();
            if !listed.iter().any(|known| known == id) || core.runs_foreign_code(id) {
                return Err("no such thread; use an id from leo.project.threads()".into());
            }
            core.ensure_loaded(id);
            let st = core.lock();
            let t = st.thread(id).filter(|t| in_group(&st, t)).ok_or("that thread is gone")?;
            let asked = t.items.iter().rev().find(|i| i.kind == Kind::User && i.detail.is_empty()).map(|i| crate::state::truncate(&crate::github::shown(&i.text), 2000));
            let mut out = row(&st, t);
            out["asked"] = json!(asked.map(|text| crate::remote::masked(&[], &text)));
            out["answer"] = json!(t.final_text.as_deref().map(|text| crate::remote::masked(&[], &crate::state::truncate(text, 6000))));
            out["folder"] = thread_dir(&st, t).into();
            Ok(out)
        }
        "send" => core.message_peer(thread, v["id"].as_str().unwrap_or_default(), v["text"].as_str().unwrap_or_default()).map(Value::from),
        _ => Err("unknown project operation".into()),
    }
}

fn review_call(core: &Arc<Core>, thread: &str, v: &Value, deadline: Instant) -> Result<Value, String> {
    match v["op"].as_str().unwrap_or_default() {
        "start" => match v["kind"].as_str() {
            Some("new") => core.agent_review(thread, crate::state::Look::Review, deadline),
            Some("fixes") => core.agent_review(thread, crate::state::Look::Fixes, deadline),
            _ => Err("kind must be \"new\" or \"fixes\"".into()),
        },
        "read" => core.await_review(thread, deadline),
        "keep" => core.keep_comment(thread, v["n"].as_u64().unwrap_or_default() as usize, v["why"].as_str().unwrap_or_default()),
        _ => Err("unknown review operation".into()),
    }
}

fn pull_call(core: &Core, thread: &str, v: &Value) -> Result<Value, String> {
    let number = match &v["number"] {
        Value::Null => None,
        n => Some(n.as_u64().filter(|n| *n > 0).ok_or("number must be a pull request's number")?),
    };
    let text = |key: &str| v[key].as_str().unwrap_or_default();
    match v["op"].as_str().unwrap_or_default() {
        "read" => core.agent_pull(thread, number),
        "create" => core.agent_opens_pull(thread, text("title"), text("body"), v["base"].as_str(), v["draft"] == true),
        "merge" => core.agent_merges(thread, v["on"].as_bool().ok_or("say mergeWhenReady(true) or mergeWhenReady(false)")?, number),
        _ => Err("unknown pull request operation".into()),
    }
}

fn captains_call(core: &Arc<Core>, thread: &str, v: &Value, deadline: Instant, launch: &dyn Fn(&Arc<Core>, &str, TurnStart)) -> Result<Value, String> {
    if core.lock().thread(thread).is_some_and(Thread::fixing) {
        return Err("leo is fixing a pull request here, so other captains stay out of it".into());
    }
    let (chief, home, me, known) = {
        let st = core.lock();
        let t = st.thread(thread).filter(|t| is_chief(t) || is_home(t)).ok_or("only the chief captain can use leo.captains")?;
        let chief = is_chief(t);
        let other = |o: &&Thread| chief && o.id != thread && !o.archived && !o.is_worker()
            && o.captain.as_ref().is_some_and(|c| !c.chief && c.home.is_none());
        let known: Vec<String> = st.threads.iter().filter(other).map(|o| o.id.clone()).collect();
        (chief, is_home(t), t.captain.as_ref().map(|c| c.name.clone()).unwrap_or_default(), known)
    };
    let target = || {
        let asked = v["id"].as_str().unwrap_or_default();
        if home && (asked == "me" || asked == thread || asked.eq_ignore_ascii_case(&me)) {
            return Ok(thread.to_string());
        }
        let st = core.lock();
        let named = |id: &&String| st.thread(id).and_then(|t| t.captain.as_ref()).is_some_and(|c| c.name.eq_ignore_ascii_case(asked));
        let mut matches = known.iter().filter(|id| *id == asked);
        let mut by_name = known.iter().filter(named);
        matches.next().or_else(|| by_name.next().filter(|_| by_name.next().is_none())).cloned()
            .ok_or("no such captain, or two share that name; use an id from leo.captains.list()")
    };
    let roams = |id: &str| core.lock().thread(id).is_some_and(is_home);
    let open_project = || {
        let asked = v["project"].as_str().map(str::trim).unwrap_or_default();
        let st = core.lock();
        let is = |p: &Project, same: &dyn Fn(&str) -> bool| !p.archived && (p.id == asked || same(&p.name) || same(&st.full_name(p)));
        let exact = |name: &str| name.eq_ignore_ascii_case(asked);
        let loose = |name: &str| spaced(name) == spaced(asked);
        let any_exact = st.projects.iter().any(|p| is(p, &exact));
        let mut found = st.projects.iter().filter(|p| if any_exact { is(p, &exact) } else { is(p, &loose) });
        match (found.next(), found.next()) {
            (Some(p), None) => Ok((p.id.clone(), st.full_name(p))),
            (Some(_), Some(_)) => Err("two open projects share that name; use the full name from leo.captains.list().projects, or ask the user to close one"),
            _ => Err("name an open project; see leo.captains.list().projects"),
        }
    };
    match v["op"].as_str().unwrap_or_default() {
        "list" => {
            let st = core.lock();
            let open = |id: &str| st.project(id).filter(|p| !p.archived).map(|p| st.full_name(p));
            let captains: Vec<Value> = known.iter().filter_map(|id| {
                let t = st.thread(id)?;
                let c = t.captain.as_ref()?;
                let mut entry = captain_state(t, LIST_REPORT);
                let project = if is_home(t) {
                    entry["jobs"] = json!(jobs_of(&st, id));
                    None
                } else {
                    Some(open(&t.project)?)
                };
                (entry["id"], entry["name"], entry["project"], entry["job"]) = (json!(id), json!(c.name), json!(project), json!(c.job));
                Some(entry)
            }).collect();
            let projects: Vec<String> = st.projects.iter().filter(|p| !p.archived).map(|p| st.full_name(p)).collect();
            Ok(json!({"captains": captains, "jobs": jobs_of(&st, thread), "projects": projects}))
        }
        "send" => {
            let id = &target()?;
            let task = v["task"].as_str().map(str::trim).filter(|s| !s.is_empty() && s.len() <= 8000).ok_or("task must be 1 to 8000 bytes of text")?;
            let size = match v["size"].as_str() {
                Some(size) if !TIERS.contains(&size) => return Err("size must be small, medium or large".into()),
                Some(size) => size.to_string(),
                None if pick_tier(None, task).0 == "small" => "small".into(),
                None => "large".into(),
            };
            core.ensure_loaded(thread);
            let project = if roams(id) { Some(open_project()?) } else { None };
            {
                let st = core.lock();
                let caller = st.thread(thread).ok_or("thread is gone")?;
                let sent = caller.items.iter().rev().take_while(|i| i.kind != Kind::User || !i.detail.is_empty())
                    .filter(|i| i.kind == Kind::Notice && i.text.starts_with(ASKED) || matches!(i.kind, Kind::Child { .. }) && i.detail.starts_with(JOB_CARD))
                    .count();
                if sent >= CHIEF_SENDS {
                    return Err(format!("you have handed out {CHIEF_SENDS} tasks for this message; report to the user"));
                }
                let t = st.thread(id).ok_or("that captain is gone")?;
                if !st.settings.prefs(t.provider).enabled {
                    return Err(format!("that captain's provider, {}, is turned off in Settings", t.provider.short_label()));
                }
                let reaches = project.as_ref().map(|(_, name)| name.clone())
                    .or_else(|| home.then(|| st.project(&t.project).map(|p| st.full_name(p))).flatten());
                if let Some(name) = reaches {
                    let open: Vec<String> = st.projects.iter().filter(|p| !p.archived).map(|p| st.full_name(p)).collect();
                    let open: Vec<&str> = open.iter().map(String::as_str).collect();
                    let only = st.projects.iter().filter(|p| !p.archived && p.parent.is_none()).count() == 1;
                    if !only && !known_as(&name, &open).iter().any(|name| user_named(caller, name, &open)) {
                        return Err(format!("the user did not name {name} in their last message; ask them to type the project name before running anything there"));
                    }
                }
            }
            let worker = match &project {
                Some((project, _)) => core.captain_hand(id, project).ok_or("that captain is gone")?,
                None => id.clone(),
            };
            if project.is_some() {
                size_job(core, thread, &worker, &size, deadline)?;
            }
            wait_to_start(core, thread, &worker, deadline)?;
            let name = core.lock().thread(&worker).map(|t| t.title.clone()).ok_or("that captain is gone")?;
            let message = format!("{JOB_PREFIX} {me}, not from the user. Publishing needs the user's approval.\n\n{task}");
            core.note_captain_job(thread, &worker, message.clone());
            if let Some(start) = core.prepare_send(&worker, &message, vec![]) {
                launch(core, &worker, start);
            }
            let first: String = task.lines().next().unwrap_or_default().chars().take(120).collect();
            match project {
                Some((_, project)) => core.edit(thread, |t| {
                    let mut card = Item::new(Kind::Child { thread: worker.clone() }, first.clone());
                    card.detail = format!("{JOB_CARD}{project}");
                    t.items.push(card);
                    if !t.harness.jobs.contains(&worker) {
                        t.harness.jobs.push(worker.clone());
                    }
                }),
                None => core.notice(thread, format!("{ASKED}{name}: {first}")),
            };
            Ok(json!(id))
        }
        op @ ("wait" | "stop") => {
            let id = &target()?;
            let worker = if roams(id) {
                let (project, _) = open_project()?;
                let st = core.lock();
                let hand = |t: &&Thread| !t.archived && t.project == project && t.captain.as_ref().is_some_and(|c| c.home.as_deref() == Some(id));
                st.threads.iter().find(hand).map(|t| t.id.clone()).ok_or("nothing has been sent to that project")?
            } else {
                id.clone()
            };
            if op == "stop" {
                core.ensure_loaded(&worker);
                if !core.stop_captain_job(thread, &worker) {
                    return Err("you have no task running there".into());
                }
                core.edit(thread, |t| t.harness.jobs.retain(|job| job != &worker));
            }
            let asked = v["seconds"].as_f64().filter(|s| *s >= 0.0).unwrap_or(600.0).min(3600.0);
            let left = deadline.saturating_duration_since(Instant::now()).saturating_sub(Duration::from_secs(5));
            let stopped = stop_check(core, thread);
            core.wait_until(left.min(Duration::from_secs_f64(asked)), |st| {
                stopped(st) || !st.working(&worker) || st.thread(&worker).is_some_and(|t| t.status == Status::WaitingApproval)
            });
            if stopped(&core.lock()) {
                return Err(STOPPED.into());
            }
            core.ensure_loaded(&worker);
            let (mut state, working, waiting) = {
                let st = core.lock();
                let t = st.thread(&worker).ok_or("that captain is gone")?;
                (captain_state(t, WAIT_REPORT), st.working(&worker), t.status == Status::WaitingApproval)
            };
            if working && !waiting {
                state["status"] = json!("working");
            } else if !working {
                core.edit(thread, |t| t.harness.jobs.retain(|job| job != &worker));
            }
            Ok(state)
        }
        "propose" => {
            if !chief {
                return Err("only the chief captain can suggest captains".into());
            }
            let name = one_line(v, "name", 40)?;
            let job = v["job"].as_str().map(str::trim).filter(|s| !s.is_empty() && s.chars().count() <= 600).ok_or("job must be 1 to 600 characters")?;
            let skills: Vec<String> = v["skills"].as_array().into_iter().flatten().take(8)
                .filter_map(|s| s.as_str()).map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 60 && !s.chars().any(|c| c.is_control() || c == ','))
                .map(str::to_string).collect();
            {
                let st = core.lock();
                let taken = st.threads.iter().filter(|t| !t.archived).filter_map(|t| t.captain.as_ref()).filter(|c| c.home.is_none())
                    .chain(st.proposals.iter().map(|(_, c)| c))
                    .any(|c| c.name.eq_ignore_ascii_case(name));
                if taken {
                    return Err(format!("{name} already exists or is already proposed"));
                }
                if st.proposals.len() >= PROPOSALS {
                    return Err("too many proposals are waiting for the user".into());
                }
            }
            let captain = Captain { name: name.into(), role: "Helper".into(), job: job.into(), skills, crew_limit: 4, resume: true, ..Default::default() };
            core.update(|st| st.proposals.push((String::new(), captain)));
            core.notice(thread, format!("Suggested a new captain, {name}. Click it in Captains to create it."));
            Ok(json!(format!("{name} is now suggested in the user's Captains list. It does not exist and is not in list() until the user creates it.")))
        }
        _ => Err("unknown captains call".into()),
    }
}

const TIER_CAP: &str = "Workers never run above your own model (tier_capped on the Result\n   *  says when leo lowered one); one scout at a time may go one tier higher, as an advisor for review or research.";

/// `worker` threads cannot delegate, so their text leaves out the API from `delegate` through `cancel`.
pub(crate) fn tool_definition(settings: &Settings, worker: bool) -> Value {
    let names: Vec<String> = [("claude", &settings.claude), ("codex", &settings.codex), ("agy", &settings.agy), ("copilot", &settings.copilot)]
        .iter()
        .filter(|(_, prefs)| prefs.enabled)
        .map(|(name, _)| format!("\"{name}\""))
        .collect();
    let (option, hint) = match names.len() {
        0 => (String::new(), "Delegation is disabled in settings."),
        1 => (format!("; provider?: {}", names[0]), ""),
        _ if !settings.task_routing => (String::new(), ""),
        _ => (format!("; provider?: {}", names.join(" | ")), "Workers may retry on another enabled provider after a usage limit."),
    };
    let (routing, tier_option) = if settings.task_routing {
        (r#"Use small only for checkable mechanical work (searches, renames, test runs).
   *  Medium is for normal multi-file work. Use large for design, unknown-cause
   *  debugging, security-sensitive work, or work a smaller tier already failed.
   *  Omit tier and leo picks one from the task text (tier_source: "suggested" on the Result).
   *  Check each returned result, then record it with leo.report(id, passed).
   *  Similar tasks move down a tier only after passed checks, not mere finishing.
   *  On failure, retry once with a fresh worker and omit tier: leo then runs it one tier up when the
   *  task is mostly the same as a failed or spiked worker's (tier_source: "escalated"). Workers never run above your own model (tier_capped on the Result
   *  says when leo lowered one); one scout at a time may go one tier higher, as an advisor for review or research."#, r#" tier?: "small" | "medium" | "large";"#)
    } else {
        ("Workers inherit your provider, model and effort. Verify each result.", "")
    };
    let profiles: Vec<String> = settings.profiles.iter().map(|p| format!("{:?}", p.name)).collect();
    let (profile_option, profile_hint) = if profiles.is_empty() {
        (String::new(), "")
    } else {
        (format!(" profile?: {};", profiles.join(" | ")), "profile applies a preset from Settings > Agents (instructions, read-only access). ")
    };
    let context = if settings.agent_context {
        CONTEXT_API
    } else {
        "  context: { usage(): { tokens: number; window: number; percent: number } };\n"
    };
    let api = API
        .replace("{CONTEXT}", context)
        .replace("{REPORT}", if worker { REPORT_API } else { "" })
        .replace("{WORKER_CONTROL}", if worker { "" } else { WORKER_CONTROL_API })
        .replace("{WORKER_RESULT}", if worker { "" } else { WORKER_RESULT_API })
        .replace("{COMPUTER}", if settings.computer_use { COMPUTER_API } else { "" })
        .replace("{provider_option}", &option)
        .replace("{provider_hint}", hint)
        .replace("{routing}", routing)
        .replace("{tier_option}", tier_option)
        .replace("{profile_hint}", profile_hint)
        .replace("{profile_option}", &profile_option);
    let (lead, example) = if worker {
        ("Query this project or check context usage. ", "")
    } else {
        (
            "Skip delegation for trivial or single-step tasks. Favor read-heavy delegation over parallel writes. For long jobs, delegate \
             and return the ids, then wait in a later call. Filter and merge results in JavaScript. Check each result's overlaps \
             before merging workers that edited files. Variables do not last between calls, so return ids. Once you have verified a lasting decision or failure, save it with leo.memory.put. ",
            "\n\nExample:\nconst ids = [\"src/a.rs\", \"src/b.rs\"].map(f => leo.delegate({ task: `List TODOs in ${f} as file:line. Read only that file. The lead will compare the list to rg -n TODO.` }));\n\
             const rs = leo.waitAll(ids);\nreturn rs.map(r => [r.status === \"done\" ? r.final : `${r.id}: ${r.status}`, ...(r.reports ?? [])].join(\"\\n\")).join(\"\\n\");",
        )
    };
    json!({
        "name": "leo_run",
        "description": format!(
            "Run a short JavaScript program. {lead}Returned \
             text and print() output share a {RETURN_CAP}-byte cap, longer for context or one worker. JavaScript has no filesystem or network access.\n\n{api}{example}"
        ),
        "inputSchema": {"type": "object", "properties": {"code": {"type": "string", "description": "JavaScript function body; use `return` for the result"}}, "required": ["code"]},
        // Claude Code defers MCP tools behind tool search; delegation is leo's core move, so keep it loaded.
        "_meta": {"anthropic/alwaysLoad": !worker},
    })
}

pub(crate) fn route<'a>(tier: &str, provider: Option<Provider>, codex_model: &'a str) -> Result<(Provider, &'a str, &'static str), String> {
    Ok(match (tier, provider) {
        ("small", None | Some(Provider::Codex)) => (Provider::Codex, codex_model, if codex_model == "default" { "low" } else { "high" }),
        ("medium", Some(Provider::Codex)) => (Provider::Codex, codex_model, "medium"),
        ("large", Some(Provider::Codex)) => (Provider::Codex, codex_model, "high"),
        ("large", None | Some(Provider::Claude)) => (Provider::Claude, "claude-opus-5-6", "high"),
        ("small", Some(Provider::Claude)) => (Provider::Claude, "claude-haiku-5-5", "medium"),
        ("medium", None | Some(Provider::Claude)) => (Provider::Claude, "claude-sonnet-5-6", "medium"),
        ("small" | "medium" | "large", Some(Provider::Copilot)) => (Provider::Copilot, "copilot:auto", ""),
        ("small", Some(Provider::Agy)) => (Provider::Agy, "gemini-4-hydrogen", "low"),
        ("medium", Some(Provider::Agy)) => (Provider::Agy, "gemini-helium", "medium"),
        ("large", Some(Provider::Agy)) => (Provider::Agy, "gemini-helium", "high"),
        (t, _) => return Err(format!("unknown tier {t:?}; use small, medium or large")),
    })
}

/// The Codex model for a tier: the server's live pick, else the first listed id naming the tier.
pub(crate) fn tier_model(tier: &str, live: String, listed: &[(String, String)]) -> String {
    let (_, _, names) = CODEX_TIERS[codex_tier_index(tier).expect("tier validated by route")];
    if live != "default" {
        return live;
    }
    listed.iter().find(|(id, _)| names.iter().any(|name| id.contains(*name))).map(|(id, _)| id.clone()).unwrap_or(live)
}

pub(crate) fn codex_tier_model(core: &Core, tier: &str) -> String {
    let (_, class, _) = CODEX_TIERS[codex_tier_index(tier).expect("tier validated by route")];
    let live = codex_model(core, class);
    tier_model(tier, live, &core.lock().codex_models)
}

fn worker_route(core: &Core, tier: &str, provider: Option<Provider>, auto: bool) -> Result<(Provider, String, &'static str, Option<String>), String> {
    let st = core.lock();
    let mut enabled: Vec<Provider> = st.settings.normalized_order().into_iter().filter(|&p| st.settings.prefs(p).enabled && (p != Provider::Copilot || crate::copilot::available(&st)) && !(auto && st.settings.auto_skip.contains(&p))).collect();
    if enabled.is_empty() {
        return Err(crate::copilot::refusal(&st).filter(|_| st.settings.copilot.enabled).unwrap_or_else(|| "delegation is disabled in settings".into()));
    }
    let now = unix_now();
    if enabled.iter().any(|&p| !st.spent(p, now)) {
        enabled.retain(|&p| !st.spent(p, now) || (p == Provider::Copilot && provider == Some(p) && crate::copilot::may_overspend(&st)));
    }
    let forced = match provider {
        Some(p) if enabled.contains(&p) => Some(p),
        _ if !st.settings.task_routing && !auto => Some(enabled[0]),
        _ => {
            let (preferred, _, _) = route(tier, None, "default")?;
            if enabled.contains(&preferred) { Some(preferred) } else { Some(enabled[0]) }
        }
    };
    let (routed, _, _) = route(tier, forced, "default")?;
    let redirect = provider.and_then(|p| {
        let why = if !st.settings.prefs(p).enabled {
            "is disabled"
        } else if !enabled.contains(&p) {
            if let Some(why) = crate::copilot::refusal(&st).filter(|_| p == Provider::Copilot) {
                return Some(format!("{}. Routed this worker to {}.", why.trim_end_matches('.'), routed.name()));
            }
            "is at its usage limit"
        } else {
            return None;
        };
        Some(format!("{} {why}. Routed this worker to {}.", p.name(), routed.name()))
    });
    let agy_model = (routed == Provider::Agy).then(|| match st.settings.agy.model.as_str() {
        "" => crate::agy::model_for(tier, &st.agy_models),
        model => model.to_string(),
    });
    drop(st);
    let picked = if routed == Provider::Codex { codex_tier_model(core, tier) } else { "default".into() };
    let (_, model, effort) = route(tier, Some(routed), &picked)?;
    Ok((routed, agy_model.unwrap_or_else(|| model.into()), effort, redirect))
}

/// Output of `git args` in `dir` (empty on failure), killed after GIT_TIMEOUT. Output past 64 KB is dropped.
fn git_out(dir: &str, args: &[&str]) -> String {
    let mut git = std::process::Command::new("git");
    // No optional locks: a read-only digest must not take index.lock while a worker runs git itself.
    git.arg("--no-optional-locks")
        // A worker can write its worktree's git config; leo's own git must not run what it names.
        .args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"]);
    if args[0] == "diff" && crate::git::personal_filters(&mut git, dir, None, GIT_TIMEOUT).is_err() {
        return String::new();
    }
    git.args(args).current_dir(dir);
    crate::env::run_capped(&mut git, GIT_TIMEOUT, 1 << 16).map_or_else(|_| String::new(), |(_, out, _)| String::from_utf8_lossy(&out).into_owned())
}

/// `git diff --stat` of the given paths in `dir`. Takes owned data so callers run it with no lock held.
fn diff_stat(dir: &str, paths: &[String]) -> String {
    let mut args = vec!["diff", "--stat=100", "--"];
    args.extend(paths.iter().map(String::as_str));
    let mut out = git_out(dir, &args);
    // `git diff` skips files nobody has added yet, which is most of what a worker writes.
    let mut new = vec!["ls-files", "--others", "--exclude-standard", "--"];
    new.extend(paths.iter().map(String::as_str));
    for f in git_out(dir, &new).lines().filter(|l| !l.is_empty()) {
        out.push_str(&format!(" {f} (new)\n"));
    }
    out[..out.floor_char_boundary(800)].trim_end().to_string()
}

/// The paths that are safe to hand to git and to read under `dir`: relative, no `..`.
fn inside_paths(paths: &[String]) -> Vec<&str> {
    paths.iter().map(String::as_str).filter(|p| !p.starts_with('/') && !p.contains("..")).collect()
}

fn in_repo(dir: &str) -> bool {
    !git_out(dir, &["rev-parse", "--git-dir"]).is_empty()
}

/// Symbols that `paths` (relative to `dir`) define now and `HEAD` did not, by name. Empty outside a git repo.
/// A file over 64 KB at HEAD is skipped: `git_out` would cut its old text and make every later symbol look new.
pub(crate) fn added_symbols(dir: &str, paths: &[String]) -> Vec<graph::Symbol> {
    if !in_repo(dir) {
        return vec![];
    }
    let mut out = vec![];
    let Ok(base) = std::fs::canonicalize(dir) else { return out };
    for p in inside_paths(paths) {
        let Some(new) = graph::read_inside(&base, p, u64::MAX) else { continue };
        let old = git_out(dir, &["show", &format!("HEAD:./{p}")]);
        if old.len() < 1 << 16 {
            out.extend(graph::added(p, &old, &new));
        }
    }
    out
}

/// `added_lines`, `removed_lines` (`git diff --numstat` against HEAD, untracked files counted whole) and `added_symbols`
/// for the touched `paths`. Empty outside a git repo. Runs git, so call it with no lock held.
pub(crate) fn bloat(dir: &str, paths: &[String]) -> Value {
    let safe = inside_paths(paths);
    if safe.is_empty() || !in_repo(dir) {
        return json!({});
    }
    let mut diff = vec!["diff", "--numstat", "HEAD", "--"];
    diff.extend(safe.iter().copied());
    let (mut added, mut removed) = (0, 0);
    for l in git_out(dir, &diff).lines() {
        let mut cols = l.split('\t').map(|c| c.parse::<usize>());
        if let (Some(Ok(a)), Some(Ok(r))) = (cols.next(), cols.next()) {
            (added, removed) = (added + a, removed + r);
        }
    }
    let mut new = vec!["ls-files", "--others", "--exclude-standard", "--"];
    new.extend(safe.iter().copied());
    if let Ok(base) = std::fs::canonicalize(dir) {
        for f in git_out(dir, &new).lines() {
            added += graph::read_inside(&base, f, u64::MAX).map_or(0, |t| t.lines().count());
        }
    }
    let mut names: Vec<String> = added_symbols(dir, paths).into_iter().map(|s| s.name).collect();
    names.dedup();
    names.truncate(TOUCHED_CAP);
    json!({"added_lines": added, "removed_lines": removed, "added_symbols": names})
}

type Found = Vec<(String, f32, Vec<graph::Symbol>)>;

fn clip(s: &str, n: usize) -> &str {
    &s[..s.floor_char_boundary(n)]
}

/// Hints for a worker's first message: likely files with top symbols, existing helpers, outlines of the top 3, memory hints, uncommitted changes.
fn context_pack(root: &str, task: &str, found: &Found, stat: &str, memory_hints: &str) -> String {
    let mut out = String::new();
    for (path, _, syms) in found {
        let names: Vec<_> = syms.iter().take(3).map(|s| format!("{} {}", s.kind, s.name)).collect();
        out.push_str(&format!("- {path}{}\n", if names.is_empty() { String::new() } else { format!(" ({})", names.join(", ")) }));
    }
    let mut section = String::from("\nExisting helpers (reuse or extend before adding new ones):\n");
    let head = section.len();
    for h in graph::helpers(root, task, found) {
        let doc = if h.doc.is_empty() { String::new() } else { format!(" — {}", clip(&h.doc, 100)) };
        let line = format!("{} {} {}:{} — used in {} files{doc}\n", h.kind, h.name, h.path, h.line, h.files);
        if section.len() + line.len() > 600 {
            break;
        }
        section.push_str(&line);
    }
    if section.len() > head {
        out.push_str(&section);
    }
    for (path, _, _) in found.iter().take(3) {
        let Ok(syms) = graph::outline(root, path) else { continue };
        let lines: String = syms.iter().take(20).map(|s| format!("  {} {}\n", s.line, clip(&s.signature, 100))).collect();
        out.push_str(&format!("\n{path}:\n{}", clip(&lines, 1200)));
    }
    if !memory_hints.is_empty() {
        out.push_str(&format!("\n{}\n{memory_hints}\n", crate::memory::HINTS_HEADER));
    }
    if !stat.is_empty() {
        out.push_str(&format!("\nUncommitted changes:\n{stat}\n"));
    }
    clip(&out, PACK_CAP).trim_end().to_string()
}

/// The worker's first message: the task, then the pack when there is one.
/// The pack rides to the provider as a handoff, so the worker's transcript shows only its task.
fn pack_note(pack: &str) -> Option<String> {
    (!pack.is_empty()).then(|| format!("Hints from leo (verify before relying on them; in leo_run, leo.symbols, leo.refs, leo.outline and leo.similar search this project):\n{pack}"))
}

/// Files the task names (matched on path boundaries) plus the top-ranked one, matched against running siblings' packs.
/// Lower-ranked files are skipped so hub files do not fire on every dispatch.
fn predict_overlap(named: &[String], found: &Found, others: &[(String, Vec<String>)]) -> Vec<Value> {
    let mut out = vec![];
    for (n, (path, _, _)) in found.iter().enumerate() {
        if n > 0 && !named.contains(path) {
            continue;
        }
        for (name, _) in others.iter().filter(|(_, pack)| pack.contains(path)) {
            out.push(json!({"path": path, "with": name}));
        }
    }
    out
}

fn words_of(task: &str) -> Vec<String> {
    task.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
}

/// Share of the shorter task's distinct words (4+ letters) that the other task also uses.
fn word_overlap(a: &str, b: &str) -> f32 {
    let set = |s: &str| words_of(s).into_iter().filter(|w| w.len() >= 4).collect::<HashSet<_>>();
    let (a, b) = (set(a), set(b));
    a.intersection(&b).count() as f32 / a.len().min(b.len()).max(1) as f32
}

/// (tier, task) of this lead's idle workers that spiked or failed for a reason a retry will not fix.
fn prior_workers(st: &State, parent: &str) -> Vec<(String, String)> {
    st.children(parent)
        .filter(|c| !c.busy())
        .filter(|c| {
            let why = c.items.iter().rev().find(|i| i.kind == Kind::Notice).map(|i| i.text.as_str());
            c.harness.spiked || c.harness.failed_check || (c.status == Status::Failed && !why.is_some_and(|w| transient(w, None) || setup_failure(w)))
        })
        .filter_map(|c| Some((c.tier.clone()?, c.harness.task.clone())))
        .collect()
}

/// One tier above the highest prior worker whose task is at least 60% the same as this one, when that beats `asked`.
fn escalate(asked: &str, task: &str, prior: &[(String, String)]) -> Option<&'static str> {
    let rank = |t: &str| TIERS.iter().position(|n| *n == t);
    let up = (prior.iter().filter(|(_, old)| word_overlap(task, old) >= 0.6).filter_map(|(t, _)| rank(t)).max()? + 1).min(TIERS.len() - 1);
    (up > rank(asked)?).then(|| TIERS[up])
}

/// The task's `Acceptance:` or `Check:` line, without a leading "- ".
fn check_line(task: &str) -> Option<&str> {
    task.lines().map(str::trim).map(|l| l.strip_prefix("- ").unwrap_or(l)).find(|l| {
        ["acceptance:", "check:"].iter().any(|p| l.get(..p.len()).is_some_and(|head| head.eq_ignore_ascii_case(p)))
    })
    .or_else(|| task[task.find("Acceptance: ")?..].lines().next())
}

/// What leo adds to a worker's first message besides the pack: its check, and how to report confidence.
fn worker_note(check: Option<&str>, scout: bool) -> Option<String> {
    let mut lines = vec![];
    if let Some(check) = check {
        lines.push(format!("Your acceptance check: {check}"));
    }
    if !scout {
        lines.push("Report confidence as `confidence: N` (0-100): once before you start, after each check that passes, and as the last line of your final message.".to_string());
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// A token that looks like a file: has a slash, or a name with a short alphabetic extension.
fn names_file(task: &str) -> bool {
    task.split_whitespace().map(|t| t.trim_matches(|c: char| "`'\",;:()[]".contains(c)).trim_end_matches('.')).any(|t| {
        t.contains('/') || t.rsplit_once('.').is_some_and(|(stem, ext)| {
            stem.len() >= 2 && (1..=5).contains(&ext.len()) && ext.starts_with(|c: char| c.is_ascii_alphabetic()) && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
    })
}

pub(crate) const TIERS: [&str; 3] = ["small", "medium", "large"];

/// The tier of a lead's own model, or None when leo cannot tell ("default" or an unknown id).
pub(crate) fn lead_rank(provider: Provider, model: &str) -> Option<usize> {
    let m = model.to_lowercase();
    match provider {
        Provider::Claude => ["haiku", "sonnet", "opus", "fable"].iter().position(|n| m.contains(n)),
        Provider::Codex => CODEX_TIERS.iter().position(|(_, _, names)| names.iter().any(|n| m.contains(n))),
        Provider::Copilot => Some(1),
        Provider::Agy => ["hydrogen", "carbon", "helium"].iter().position(|n| m.contains(n)),
    }
}

fn model_rank(core: &Core, provider: Provider, model: &str) -> Option<usize> {
    lead_rank(provider, model).or_else(|| {
        if provider == Provider::Codex && model != "default" {
            CODEX_TIERS.iter().position(|(_, class, _)| codex_model(core, class) == model)
        } else {
            None
        }
    })
}

/// Workers stay at or below their lead's model, so a Sonnet lead never fans out Opus workers. A read-only
/// scout may go one tier above, as an advisor for review or research. Returns the lowered tier, if any.
fn cap_tier(tier: &str, lead: Option<usize>, scout: bool) -> Option<&'static str> {
    let want = TIERS.iter().position(|t| *t == tier)?;
    let ceiling = lead? + usize::from(scout);
    (want > ceiling).then(|| TIERS[ceiling])
}

/// An explicit tier wins; else local rules on the task text. Returns the tier and its source.
fn pick_tier(explicit: Option<&str>, task: &str) -> (String, &'static str) {
    if let Some(t) = explicit {
        return (t.to_string(), "explicit");
    }
    let (lower, words) = (task.to_lowercase(), words_of(task));
    let has = |ws: &[&str]| words.iter().any(|w| ws.contains(&w.as_str()));
    let first = words.first().map_or("", String::as_str);
    let feature = has(&["add", "implement", "build", "create", "support"]);
    let changes = feature || has(&["fix", "change", "update", "refactor", "replace", "remove", "migrate", "move", "delete", "write"]);
    // A rename or a colour change stays plain even when what it touches is about security or design.
    let bug = has(&["bug", "bugs"]);
    let plain = !has(&["review", "audit", "fix"]) && !bug && (first == "rename" || matches!(first, "change" | "update") && has(&["color", "colour"]));
    let hard = lower.contains("unknown cause") || has(&["debug", "debugging", "race", "deadlock", "deadlocks", "intermittent", "bypass"]);
    let mechanical = !feature && !bug && !(has(&["fix"]) && !has(&["typo", "typos", "formatting"])) && names_file(task) && (matches!(first, "count" | "format") || has(&["rename", "formatting", "typo", "typos"]));
    let looking = !changes
        && (first == "run" && has(&["test", "tests"])
            || matches!(first, "find" | "list" | "search") && (lower.contains("call site") || has(&["callers", "usages", "references"])));
    let tier = if hard || !plain && has(&["security", "design"]) {
        "large"
    } else if mechanical || looking {
        "small"
    } else {
        DEFAULT_TIER
    };
    (tier.to_string(), "suggested")
}

/// The provider a profile points at: named outright, else implied by its model id.
fn profile_provider(p: &Profile) -> Option<Provider> {
    p.provider.or_else(|| {
        p.model.as_deref().map(|m| match m {
            m if m.starts_with("claude") => Provider::Claude,
            m if m.starts_with("copilot:") => Provider::Copilot,
        m if m.starts_with("gemini") || m.starts_with("agy") => Provider::Agy,
            _ => Provider::Codex,
        })
    })
}

/// Explicit delegate options win over the profile's provider and read-only flag.
fn apply_profile(profile: Option<&Profile>, provider: Option<Provider>, scout: Option<bool>) -> (Option<Provider>, bool) {
    (provider.or_else(|| profile.and_then(profile_provider)), scout.unwrap_or(profile.is_some_and(|p| p.scout)))
}

fn find_profile(profiles: &[Profile], name: &str) -> Result<Profile, String> {
    profiles.iter().find(|p| p.name == name).cloned().ok_or_else(|| {
        let names: Vec<_> = profiles.iter().map(|p| p.name.as_str()).collect();
        format!("unknown profile {name:?}; {}", if names.is_empty() { "none are defined, so leave profile out".into() } else { format!("profiles: {}", names.join(", ")) })
    })
}

#[derive(Debug)]
struct HostError {
    message: String,
    retryable: bool,
}

impl From<String> for HostError {
    fn from(message: String) -> Self {
        Self { message, retryable: false }
    }
}

fn has_room(st: &State, caller: &str) -> bool {
    let running = || st.children(caller).any(Thread::busy)
        || st.thread(caller).is_some_and(|t| t.harness.jobs.iter().any(|job| st.working(job)));
    st.threads.iter().filter(|t| t.busy()).count() < st.settings.max_procs || !running()
}

const DELEGATE_OPTIONS: [&str; 10] = ["task", "repo", "tier", "provider", "key", "isolate", "scout", "pack", "profile", "connectors"];

const STOPPED: &str = "this thread was stopped";

/// Whether the turn running on `thread` now has since ended or is being stopped. Never true for an idle thread.
fn stop_check(core: &Core, thread: &str) -> impl Fn(&State) -> bool + Clone + 'static {
    let turn = core.lock().thread(thread).filter(|t| t.busy()).map(|t| t.turn);
    let thread = thread.to_string();
    move |st| turn.is_some_and(|turn| !st.thread(&thread).is_some_and(|t| t.active_turn(turn) && t.status != Status::Stopping))
}

fn wait_for_room(core: &Core, caller: &str, deadline: Instant) -> Result<(), HostError> {
    let left = deadline.saturating_duration_since(Instant::now()).saturating_sub(Duration::from_secs(5));
    let stopped = stop_check(core, caller);
    core.wait_until(left, |st| stopped(st) || has_room(st, caller));
    let st = core.lock();
    if stopped(&st) {
        return Err("this thread was stopped while waiting to start a worker".to_string().into());
    }
    if has_room(&st, caller) {
        return Ok(());
    }
    let busy = st.threads.iter().filter(|t| t.busy()).count();
    Err(HostError {
        message: format!("leo is already running {busy} agents (limit {}); wait for one to finish", st.settings.max_procs),
        retryable: true,
    })
}

fn roams_repos(st: &State, t: &Thread) -> bool {
    !t.fixing() && (!t.walled || st.holds_repos(&t.project))
}

fn repo_named<'a>(st: &'a State, t: &Thread, name: &str) -> Option<&'a Project> {
    let main = st.project(st.main_project(&t.project))?;
    let mine: Vec<&Project> = st.repos(&main.id).filter(|p| roams_repos(st, t) && !p.archived).collect();
    mine.iter().find(|p| p.id == name || p.path == name).copied().or_else(|| {
        let mut named = mine.iter().filter(|p| p.name.eq_ignore_ascii_case(name) || st.full_name(p).eq_ignore_ascii_case(name));
        named.next().filter(|_| named.next().is_none()).copied()
    })
}

fn repo_choices(st: &State, main: &str) -> String {
    let open: Vec<&Project> = st.repos(main).filter(|p| !p.archived).collect();
    let named = |p: &&Project| {
        let shared = open.iter().filter(|o| o.name.eq_ignore_ascii_case(&p.name)).count() > 1;
        if shared { p.path.clone() } else { p.name.clone() }
    };
    open.iter().map(named).collect::<Vec<_>>().join(", ")
}

fn wait_to_start(core: &Core, caller: &str, target: &str, deadline: Instant) -> Result<(), String> {
    if core.lock().thread(target).is_some_and(Thread::busy) {
        return Ok(());
    }
    wait_for_room(core, caller, deadline).map_err(|e| e.message)
}

fn job_model(core: &Core, captain: &str, size: &str) -> Option<(Provider, String, Option<String>)> {
    let (provider, own, effort) = core.lock().thread(captain).map(|t| (t.provider, t.model.clone(), t.effort.clone()))?;
    let rank = model_rank(core, provider, &own);
    let want = TIERS.iter().position(|t| *t == size);
    let cheaper = rank.zip(want).filter(|(rank, want)| want < rank && size != "large").and_then(|(rank, _)| {
        let (routed, model, effort, _) = worker_route(core, size, Some(provider), false).ok()?;
        let fits = routed == provider && model_rank(core, routed, &model).is_some_and(|r| r < rank);
        fits.then(|| (model, Some(effort.to_string()).filter(|e| !e.is_empty())))
    });
    let (model, effort) = cheaper.unwrap_or((own, effort));
    Some((provider, model, effort))
}

fn size_job(core: &Arc<Core>, captain: &str, hand: &str, size: &str, deadline: Instant) -> Result<(), String> {
    let Some((provider, model, effort)) = job_model(core, captain, size) else { return Ok(()) };
    let (current, busy) = core.lock().thread(hand).map(|t| ((t.provider, t.model.clone(), t.effort.clone()), t.busy())).ok_or("that captain is gone")?;
    if current == (provider, model.clone(), effort.clone()) {
        return Ok(());
    }
    if busy {
        if model_rank(core, provider, &model) <= model_rank(core, current.0, &current.1) {
            return Ok(());
        }
        let stopped = stop_check(core, captain);
        let left = deadline.saturating_duration_since(Instant::now()).saturating_sub(Duration::from_secs(5));
        core.wait_until(left, |st| stopped(st) || !st.working(hand));
        if stopped(&core.lock()) {
            return Err(STOPPED.into());
        }
        if core.lock().working(hand) {
            return Err("that project is still on a smaller task; wait for it, then send this one".into());
        }
    }
    core.set_plain_model(hand, provider, &model, effort.as_deref());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn delegate(
    core: &Arc<Core>,
    coordination: &Coordination,
    parent: &str,
    task: &str,
    tier: Option<&str>,
    provider: Option<Provider>,
    key: Option<&str>,
    isolate: bool,
    scout: bool,
    pack: bool,
    profile: Option<&Profile>,
    within: Option<&str>,
    deadline: Instant,
) -> Result<(String, Vec<String>, Option<TurnStart>), HostError> {
    if task.trim().is_empty() {
        return Err("task is empty: call leo.delegate({ task: \"what to do, where, and how to check it\" })".to_string().into());
    }
    if task.trim().chars().count() < MIN_TASK {
        return Err(format!("Task too short to run unattended: say what to change, where, and how to check it, in at least {MIN_TASK} characters.").into());
    }
    // A side question is read-only, so its workers are too.
    let scout = scout || core.lock().thread(parent).is_some_and(|p| p.scout);
    let stopped = stop_check(core, parent);
    let foreign = within.is_some() && core.runs_foreign_code(parent);
    let (project_id, repo, memory, elsewhere) = {
        let st = core.lock();
        let lead = st.thread(parent);
        let own = lead.and_then(|p| st.project(&p.project));
        let proj = match (lead, within) {
            (Some(lead), Some(name)) => Some(repo_named(&st, lead, name).filter(|_| !foreign).ok_or_else(|| {
                let known = repo_choices(&st, st.main_project(&lead.project));
                if known.is_empty() || foreign || !roams_repos(&st, lead) {
                    "this thread works in one repository: leave out repo".to_string()
                } else {
                    format!("no one repository is named {name:?} in this project; it has {known}")
                }
            })?),
            _ => own,
        };
        if let Some(p) = proj.filter(|p| isolate && st.holds_repos(&p.id)) {
            return Err(format!("isolate needs one repository: add repo, one of {}", repo_choices(&st, &p.id)).into());
        }
        (
            proj.map(|p| p.id.clone()).unwrap_or_default(),
            proj.map(|p| p.path.clone()).unwrap_or_default(),
            lead.map(|lead| st.memory_project(lead).to_string()).unwrap_or_default(),
            proj.map(|p| &p.id) != own.map(|p| &p.id),
        )
    };
    let (mut asked, mut tier_source) = pick_tier(tier, task);
    let mut route_note = None;
    if tier_source == "suggested" {
        let prior = prior_workers(&core.lock(), parent);
        if let Some(up) = escalate(&asked, task, &prior) {
            (asked, tier_source) = (up.to_string(), "escalated");
        } else if !project_id.is_empty()
            && let Some(advice) = core.memory.advise_tier(&core.store, &memory, task, &asked)
        {
            route_note = Some(format!("Adjusted tier {asked} -> {} from past runs ({}).", advice.tier, advice.reason));
            asked = advice.tier;
            tier_source = "learned";
        }
    }
    let check = check_line(task);
    let tree = core.lock().thread(parent).and_then(|p| p.cwd.clone()).filter(|_| !isolate && !elsewhere).unwrap_or_else(|| repo.clone());
    route(&asked, provider, "default")?;
    let key = key.map(|key| (parent.to_string(), key.to_string()));
    let found = if pack && !repo.is_empty() { graph::relevant(&tree, task, 8) } else { vec![] };
    let parent_allows_memory = core.lock().thread(parent).is_some_and(|p| !p.walled && !p.fixing());
    let mem_hints = if pack && parent_allows_memory && !project_id.is_empty() {
        core.memory.context_hints(&core.store, &memory, task, parent, 700)
    } else {
        String::new()
    };
    let stat = if found.is_empty() || isolate { String::new() } else { diff_stat(&tree, &[]) };
    let hints = if found.is_empty() && mem_hints.is_empty() { String::new() } else { context_pack(&tree, task, &found, &stat, &mem_hints) };
    let named = if isolate || found.is_empty() { vec![] } else { graph::named_files(&tree, task) };
    let routed = {
        let st = core.lock();
        st.settings.task_routing || st.thread(parent).is_some_and(|p| p.auto)
    };
    if routed {
        crate::agy::refresh_for_worker(core);
    }
    let mut worktree = None;
    let result: Result<_, HostError> = (|| loop {
        let mut keys = coordination.keys.lock().unwrap();
        let (project, siblings, lead_provider, lead_model, lead_effort, fixed, busy_models, auto) = {
            let st = core.lock();
            if stopped(&st) {
                return Err(STOPPED.to_string().into());
            }
            let p = st.thread(parent).ok_or_else(|| "parent thread is gone".to_string())?;
            if p.is_worker() || p.depth >= MAX_DEPTH {
                return Err(format!("workers cannot delegate further (depth limit {MAX_DEPTH})").into());
            }
            if isolate && p.fixing() {
                return Err("leo is fixing a pull request here, so workers share this folder: leave out isolate".to_string().into());
            }
            if is_home(p) {
                return Err("run this inside a project: leo.captains.send('me', task, project)".to_string().into());
            }
            keys.retain(|_, id| st.thread(id).is_some_and(Thread::busy));
            coordination.packs.lock().unwrap().retain(|id, _| st.thread(id).is_some_and(Thread::busy));
            coordination.meta.lock().unwrap().retain(|id, _| st.thread(id).is_some());
            coordination.reports.lock().unwrap().retain(|id, _| st.thread(id).is_some());
            if let Some(c) = &p.captain {
                let asked = p.items.iter().rposition(|i| i.kind == Kind::User && i.detail.is_empty()).unwrap_or(0);
                let used = p.items[asked..].iter().filter(|i| matches!(i.kind, Kind::Child { .. })).count();
                let reused = key.as_ref().and_then(|key| st.thread(keys.get(key)?)).is_some_and(|w| w.scout == scout && w.fixing() == p.fixing() && w.project == project_id);
                if !reused && used >= usize::from(c.crew_limit) {
                    return Err(format!("this captain's crew limit is {} per task; finish with the crew you have or do it yourself", c.crew_limit).into());
                }
            }
            // A read-only request never reuses a worker that can write, nor the reverse.
            if let Some(worker) = key.as_ref().and_then(|key| st.thread(keys.get(key)?)).filter(|w| w.scout == scout && w.fixing() == p.fixing() && w.project == project_id) {
                let notice = provider
                    .filter(|p| !st.settings.prefs(*p).enabled)
                    .map(|p| format!("{} is disabled. Reusing the existing worker on {}.", p.name(), worker.provider.name()));
                return Ok((worker.id.clone(), notice.into_iter().collect(), None));
            }
            if !has_room(&st, parent) {
                drop(st);
                drop(keys);
                wait_for_room(core, parent, deadline)?;
                continue;
            }
            // Isolated workers cannot collide with a shared-tree one, so only shared-tree siblings count.
            let siblings: Vec<(String, String)> =
                st.children(parent).filter(|c| c.busy() && !c.scout && c.project == project_id && st.own_worktree(c).is_none()).map(|c| (c.id.clone(), c.name.clone())).collect();
            let auto = p.auto;
            let routing = st.settings.task_routing || auto;
            let busy_models: Vec<_> = st.children(parent).filter(|c| routing && c.busy()).map(|c| (c.provider, c.model.clone())).collect();
            let fixed = !routing;
            if fixed && !st.settings.prefs(p.provider).enabled {
                return Err(format!("{} is disabled in settings", p.provider.name()).into());
            }
            (project_id.clone(), siblings, p.provider, p.model.clone(), p.effort.clone(), fixed, busy_models, auto)
        };
        let lead = if fixed || auto { None } else { model_rank(core, lead_provider, &lead_model) };
        // Check while dispatch is serialized, including after any asynchronous worktree preparation.
        let advising = lead.is_some_and(|lead| busy_models.iter().any(|(p, m)| model_rank(core, *p, m).is_some_and(|rank| rank > lead)));
        let advisor = scout && !advising;
        let capped = cap_tier(&asked, lead, advisor);
        let tier = capped.unwrap_or(&asked);
        let (prov, model, effort, redirect) = if fixed {
            (lead_provider, lead_model.clone(), "", None)
        } else {
            worker_route(core, tier, provider, auto)?
        };
        // A profile's model and effort apply only on the provider it was written for.
        let routed_profile = profile.filter(|p| !fixed && profile_provider(p).is_none_or(|w| w == prov));
        let allowed = |p: Provider, m: &str| {
            lead.is_none_or(|rank| model_rank(core, p, m).is_some_and(|worker| worker <= rank + usize::from(advisor)))
        };
        let (model, effort) = match prov {
            Provider::Agy if !allowed(prov, &model) => {
                let small = crate::agy::model_for("small", &core.lock().agy_models);
                if allowed(prov, &small) { (small, effort) } else { (model, effort) }
            }
            _ => (model, effort),
        };
        let profile_model = routed_profile.and_then(|p| p.model.as_deref());
        let profile_capped = profile_model.is_some_and(|m| !allowed(prov, m));
        let (prov, model, effort) = if let Some(m) = profile_model.filter(|m| allowed(prov, m)) {
            (prov, m.to_string(), effort)
        } else if allowed(prov, &model) {
            (prov, model, effort)
        } else {
            if !core.lock().settings.prefs(lead_provider).enabled || (prov != lead_provider && provider == Some(prov)) {
                return Err(format!("No {} worker model could be verified within the lead's model limit", prov.name()).into());
            }
            if prov == lead_provider {
                (lead_provider, lead_model, effort)
            } else {
                let (own, model, effort, _) = worker_route(core, tier, Some(lead_provider), auto)?;
                if own != lead_provider {
                    return Err(format!("No {} worker model could be verified within the lead's model limit", prov.name()).into());
                }
                let model = if allowed(own, &model) { model } else { lead_model };
                (lead_provider, model, effort)
            }
        };
        let effort = routed_profile
            .and_then(|p| p.effort.clone())
            .filter(|e| core.lock().efforts(prov, &model).contains(e))
            .unwrap_or_else(|| effort.into());
        if prov == Provider::Copilot
            && let Some(why) = crate::copilot::refusal(&core.lock())
        {
            return Err(why.into());
        }
        if isolate && worktree.is_none() {
            // A checkout can run hooks. Check the key and limits again when it returns.
            drop(keys);
            // Checkouts in the same repo share .git/info/exclude.
            let checkout = {
                let mut checkouts = coordination.checkouts.lock().unwrap();
                checkouts.retain(|_, lock| lock.strong_count() > 0);
                let slot = checkouts.entry(repo.clone()).or_default();
                slot.upgrade().unwrap_or_else(|| {
                    let lock = Arc::new(Mutex::new(()));
                    *slot = Arc::downgrade(&lock);
                    lock
                })
            };
            let _checkout = checkout.lock().unwrap();
            let name = format!("worker-{}", uuid::Uuid::new_v4());
            worktree = Some(core.add_worktree(&project, &repo, &name, None).map_err(|e| format!("could not create a worktree for this worker: {e}"))?);
            continue;
        }
        let others: Vec<_> = {
            let packs = coordination.packs.lock().unwrap();
            siblings.into_iter().filter_map(|(id, name)| Some((name, packs.get(&id)?.clone()))).collect()
        };
        let overlap = if isolate || scout || found.is_empty() { vec![] } else { predict_overlap(&named, &found, &others) };
        let child = core.new_thread(&project, prov, &model, Some(parent));
        let (shared, ask_push, fixing) = core.lock().thread(parent).map_or((None, false, None), |p| (p.cwd.clone(), p.ask_push, p.harness.pull.fixing.clone()));
        core.edit(&child, |t| {
            t.harness.pull.fixing = fixing.map(|_| crate::state::Fixing::default());
            t.ask_push = ask_push;
            t.effort = if fixed { lead_effort } else { Some(effort).filter(|e| !e.is_empty()) };
            t.tier = (!fixed).then(|| tier.into());
            t.cwd = worktree.take().map(|(path, _)| path).or(shared.filter(|_| !elsewhere));
            t.scout = scout;
            t.harness.task = task.to_string();
        });
        core.log_event("delegate", parent, json!({"child": child, "provider": prov.name(), "tier": (!fixed).then_some(tier), "isolate": isolate, "has_check": check.is_some()}));
        if !fixed && tier_source == "escalated" {
            core.log_event("escalated", parent, json!({"child": child, "tier": tier}));
        }
        core.edit(parent, |t| {
            let mut i = Item::new(Kind::Child { thread: child.clone() }, task.lines().next().unwrap_or(task));
            i.detail = if fixed { prov.name().into() } else { format!("{} · {tier}", prov.name()) };
            t.items.push(i);
        });
        let mut meta = if fixed { json!({}) } else { json!({"tier_source": tier_source}) };
        let mut notices: Vec<String> = redirect.into_iter().chain(route_note.iter().filter(|_| !fixed).cloned()).collect();
        if let Some(asked_model) = profile_model.filter(|_| profile_capped) {
            meta["model_capped"] = json!({"asked": asked_model, "ran": model});
        }
        let mut suggestions = vec![];
        if capped.is_some() {
            notices.push(if scout && advising {
                format!("Ran this scout at {tier}, not {asked}: another scout is already advising above your model.")
            } else {
                format!("Ran this worker at {tier}, not {asked}: workers stay at or below your own model (one scout at a time may go one tier higher).")
            });
            meta["tier_capped"] = json!({"asked": asked, "ran": tier});
        }
        if !found.is_empty() {
            meta["pack_files"] = json!(found.iter().map(|f| &f.0).collect::<Vec<_>>());
            coordination.packs.lock().unwrap().insert(child.clone(), found.iter().map(|f| f.0.clone()).collect());
        }
        if !overlap.is_empty() {
            notices.push(format!("Predicted overlap with a running worker: {}. Consider isolate: true.", json!(overlap)));
            meta["predicted_overlap"] = json!(overlap);
            suggestions.push("isolate: true");
        }
        if check.is_none() {
            suggestions.push("add an acceptance check");
        }
        if !suggestions.is_empty() {
            meta["suggestion"] = suggestions.join("; ").into();
        }
        coordination.meta.lock().unwrap().insert(child.clone(), meta);
        let note = [profile.map(|p| p.instructions.trim().to_string()).filter(|i| !i.is_empty()), pack_note(&hints), worker_note(check, scout)]
            .into_iter().flatten().collect::<Vec<_>>().join("\n\n");
        if !note.is_empty() {
            core.edit(&child, |t| t.handoff = Some(note));
        }
        let start = core.prepare_send(&child, task, vec![]);
        if let Some(key) = &key {
            keys.insert(key.clone(), child.clone());
        }
        return Ok((child, notices, start));
    })();
    if let Some((path, branch)) = worktree {
        let cleanup = crate::git::worktree_counts(&repo, &path).and_then(|counts| {
            if counts != (0, 0) {
                return Err("unlanded work in unused delegation worktree".into());
            }
            crate::git::remove_worktree(&repo, &path)
        });
        if let Err(error) = cleanup {
            core.log_event("worktree_remove", parent, json!({"path": path, "error": error}));
        } else {
            git_out(&repo, &["branch", "--delete", "--", &branch]);
        }
    }
    result
}

fn worker_excerpt(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_string();
    }
    let total = text.chars().count();
    let marker = format!("\n+{total} more chars, use leo.status(id)");
    let end = text.floor_char_boundary(cap.saturating_sub(marker.len()));
    let omitted = total - text[..end].chars().count();
    let marker = format!("\n+{omitted} more chars, use leo.status(id)");
    format!("{}{}", &text[..end], &marker[..marker.len().min(cap)])
}

/// The final text parsed as JSON, tolerating a surrounding code fence.
fn parse_json(text: &str) -> Option<Value> {
    let text = text.trim();
    let inner = text.strip_prefix("```").and_then(|t| t.strip_suffix("```")).map(|t| t.strip_prefix("json").unwrap_or(t));
    serde_json::from_str(inner.unwrap_or(text)).ok()
}

fn result_of(st: &State, id: &str, cap: usize, json: bool) -> Value {
    let Some(t) = st.thread(id) else { return json!({"id": id, "status": "failed", "final": "no such worker", "retryable": false}) };
    let status = match t.status {
        Status::Running => "running",
        Status::WaitingApproval => "waiting_approval",
        Status::Stopping => "stopping",
        Status::Idle => "done",
        Status::Failed => "failed",
        Status::Cancelled => "cancelled",
    };
    let failure = (t.status == Status::Failed).then(|| t.items.iter().rev().find(|i| i.kind == Kind::Notice)).flatten();
    let retryable = failure.is_some_and(|i| usage_spent(&i.text));
    let sealed = sealed(st, t);
    let said = t.final_text.as_deref().filter(|_| !sealed);
    let fin = said.or(failure.filter(|_| !sealed).map(|i| i.text.as_str())).map(|text| worker_excerpt(text, cap));
    let mut out = json!({"id": id, "name": t.name, "status": status, "final": fin, "retryable": retryable, "turn": t.turn});
    let mut touched: Vec<String> = t.touched_paths.iter().take(TOUCHED_CAP).cloned().collect();
    if t.touched_paths.len() > TOUCHED_CAP {
        touched.push(format!("+{} more", t.touched_paths.len() - TOUCHED_CAP));
    }
    out["touched"] = json!(touched);
    out["overlaps"] = json!(overlaps(st, t));
    if let Some(needs) = needs(t).filter(|_| !sealed) {
        out["needs"] = needs.into();
    }
    if let Some((done, total)) = t.harness.progress() {
        out["plan"] = json!({"done": done, "total": total});
    }
    if !t.harness.confidence.is_empty() {
        out["confidence"] = json!(t.harness.confidence);
        out["spike"] = t.harness.spiked.into();
    }
    if let Some(cwd) = st.own_worktree(t) {
        out["branch"] = st.branch_of(cwd).into();
    }
    if let Some(v) = json.then(|| said.and_then(parse_json)).flatten() {
        out["json"] = v;
    }
    out
}

/// Paths this worker edited that another worker of the same lead also edited.
fn overlaps(st: &State, t: &Thread) -> Vec<Value> {
    let Some(lead) = t.parent.as_deref() else { return vec![] };
    let mut out = vec![];
    for path in &t.touched_paths {
        for other in st.children(lead).filter(|o| o.id != t.id && o.project == t.project && o.touched_paths.contains(path)) {
            out.push(json!({"path": path, "with": other.name}));
        }
    }
    out
}

fn symbol_json(s: &graph::Symbol) -> Value {
    json!({"name": s.name, "kind": s.kind, "path": s.path, "line": s.line, "signature": s.signature})
}

fn pct(score: f32) -> f64 {
    (score as f64 * 100.0).round() / 100.0
}

fn graph_limit(v: &Value) -> usize {
    v["limit"].as_u64().map_or(20, |n| n.min(100) as usize)
}

fn owned_child(core: &Core, parent: &str, id: &str) -> Result<(), String> {
    let st = core.lock();
    let mine = std::iter::successors(st.thread(id), |t| st.thread(t.parent.as_deref()?)).skip(1).any(|t| t.id == parent);
    if mine {
        return Ok(());
    }
    let yours: Vec<_> = st.children(parent).map(|t| format!("{} ({})", t.id, t.name)).collect();
    let known = if yours.is_empty() { "you have none".into() } else { format!("the latest are {}", yours[yours.len().saturating_sub(10)..].join(", ")) };
    Err(format!("{id} is not one of your workers; {known}"))
}

fn wait_timeout(seconds: f64, remaining: Duration) -> Duration {
    let requested = if seconds.is_finite() && seconds > 0.0 { seconds } else { 600.0 };
    Duration::from_secs_f64(requested.min(remaining.saturating_sub(WAIT_RESERVE).as_secs_f64()))
}

fn report(core: &Core, coordination: &Coordination, thread: &str, text: &str) -> Result<(), String> {
    let (project, lead, name, fixing) = {
        let st = core.lock();
        let t = st.thread(thread).ok_or("thread is gone")?;
        (st.memory_project(t).to_string(), t.parent.clone().ok_or("only a worker has a lead to report to")?, t.name.clone(), t.fixing())
    };
    let text = text.trim();
    if text.is_empty() || text.chars().count() > REPORT_CHARS {
        return Err(format!("a report is 1 to {REPORT_CHARS} characters"));
    }
    let sent = {
        let mut reports = coordination.reports.lock().unwrap();
        let entry = reports.entry(thread.to_string()).or_default();
        if entry.sent == REPORTS_MAX {
            return Err(format!("you have sent {REPORTS_MAX} reports; put the rest in your final message"));
        }
        entry.sent += 1;
        // A lifted worker starts over: what it wrote under the guard goes, and its new reports are read.
        if entry.fix != fixing {
            entry.unread.clear();
            entry.fix = fixing;
        }
        entry.unread.push(text.to_string());
        entry.sent
    };
    if !project.is_empty() && !fixing {
        let _ = core.memory.put(&core.store, &project, Some("swarm"), &format!("{name}-report-{sent}"), text, vec![], &lead, false);
    }
    core.log_event("report", thread, json!({"lead": lead}));
    core.update(|_| {});
    Ok(())
}

fn judge(core: &Core, lead: &str, id: &str, passed: bool) -> Result<(), String> {
    owned_child(core, lead, id)?;
    core.ensure_loaded(id);
    let project = {
        let st = core.lock();
        let worker = st.thread(id).ok_or("no such worker")?;
        if worker.busy() {
            return Err("wait for the worker to finish before judging its result".into());
        }
        st.memory_project(worker).to_string()
    };
    if !core.memory.judge(&core.store, &project, id, passed) {
        return Err("leo recorded no run for this worker, so there is nothing to judge".into());
    }
    core.edit(id, |t| t.harness.failed_check |= !passed);
    core.log_event("judged", lead, json!({"child": id, "passed": passed}));
    Ok(())
}

fn new_approval(st: &State, coordination: &Coordination, ids: &[String]) -> bool {
    let mut reported = coordination.approvals.lock().unwrap();
    reported.retain(|id, _| st.thread(id).is_some_and(|t| t.status == Status::WaitingApproval));
    let mut any = false;
    for t in ids.iter().filter_map(|id| st.thread(id)).filter(|t| t.status == Status::WaitingApproval) {
        let seen = reported.entry(t.id.clone()).or_default();
        let pending: HashSet<_> =
            t.items.iter().filter(|i| matches!(i.kind, Kind::Approval { answer: None, .. })).map(|i| i.id.as_str()).collect();
        if pending.is_empty() {
            any |= seen.insert(t.turn.to_string());
        } else {
            seen.retain(|id| pending.contains(id.as_str()));
            for id in pending {
                any |= seen.insert(id.to_string());
            }
        }
    }
    any
}

fn wait_ids(
    core: &Core,
    coordination: &Coordination,
    parent: &str,
    ids: &[String],
    seconds: f64,
    deadline: Instant,
    json: bool,
) -> Result<Vec<Value>, String> {
    for id in ids {
        owned_child(core, parent, id)?;
        core.ensure_loaded(id);
    }
    // Leave room for newlines when the results are joined.
    let cap = if ids.len() == 1 { FINAL_CAP } else { ((RETURN_CAP + 1) / ids.len().max(1)).saturating_sub(1) };
    let results = |st: &State| -> Vec<Value> { ids.iter().map(|id| result_of(st, id, cap, json)).collect() };
    let mut ready = None;
    let stopped = stop_check(core, parent);
    core.wait_until(wait_timeout(seconds, deadline.saturating_duration_since(Instant::now())), |st| {
        if stopped(st) {
            return true;
        }
        let reported = || coordination.reports.lock().unwrap().iter().any(|(id, r)| !r.unread.is_empty() && ids.contains(id));
        if ready.is_none() && (ids.iter().all(|id| st.thread(id).is_none_or(|t| !t.busy())) || new_approval(st, coordination, ids) || reported()) {
            ready = Some(results(st));
        }
        ready.is_some()
    });
    if stopped(&core.lock()) {
        return Err(STOPPED.into());
    }
    let mut out = ready.unwrap_or_else(|| {
        let st = core.lock();
        new_approval(&st, coordination, ids);
        results(&st)
    });
    decorate(core, coordination, parent, &mut out);
    Ok(out)
}

/// Fields that need git or dispatch-time data, added after the state lock is released.
fn decorate(core: &Core, coordination: &Coordination, caller: &str, results: &mut [Value]) {
    add_worktree_state(core, results);
    for r in results.iter_mut() {
        let Some(id) = r["id"].as_str().map(str::to_string) else { continue };
        if let Some(Value::Object(extra)) = coordination.meta.lock().unwrap().get(&id) {
            r.as_object_mut().expect("result is an object").extend(extra.clone());
        }
        let unread = coordination.reports.lock().unwrap().get_mut(&id).map(|entry| (std::mem::take(&mut entry.unread), entry.fix));
        if let Some((unread, fix)) = unread.filter(|(unread, _)| !unread.is_empty()) {
            let readable = !fix || {
                let st = core.lock();
                st.thread(&id).and_then(|t| st.thread(t.parent.as_deref()?)).is_some_and(Thread::fixing)
            };
            if readable {
                r["reports"] = json!(unread);
            }
        }
        if r["confidence"][0].as_u64().is_some_and(|c| c < 60) {
            add_suggestion(r, "verify");
        }
        let seen = r.as_object_mut().and_then(|r| r.remove("turn")).and_then(|turn| turn.as_u64());
        if !matches!(r["status"].as_str(), Some("done" | "failed" | "cancelled")) {
            continue;
        }
        if let Some(turn) = seen {
            core.heard(caller, &id, turn);
        }
        let at = {
            let st = core.lock();
            st.thread(&id).map(|t| (thread_dir(&st, t), t.touched_paths.iter().take(TOUCHED_CAP).cloned().collect::<Vec<_>>(), t.turn))
        };
        let Some((dir, paths, turn)) = at.filter(|(dir, paths, _)| !dir.is_empty() && !paths.is_empty()) else { continue };
        let cached = coordination.digests.lock().unwrap().get(&(id.clone(), turn)).cloned();
        let digest = cached.unwrap_or_else(|| {
            let mut digest = bloat(&dir, &paths);
            digest["diff_stat"] = diff_stat(&dir, &paths).into();
            coordination.digests.lock().unwrap().insert((id, turn), digest.clone());
            digest
        });
        r.as_object_mut().expect("result is an object").extend(digest.as_object().cloned().unwrap_or_default());
    }
}

/// Append `extra` to a result's `suggestion`, joined with "; ".
fn add_suggestion(r: &mut Value, extra: &str) {
    let joined = r["suggestion"].as_str().map_or_else(|| extra.to_string(), |s| format!("{s}; {extra}"));
    r["suggestion"] = joined.into();
}

/// `dirty` and `ahead` for finished isolated workers. Runs git, so never call it with the state lock held;
/// a worktree git cannot read reports dirty.
fn add_worktree_state(core: &Core, results: &mut [Value]) {
    for r in results.iter_mut().filter(|r| r.get("branch").is_some() && matches!(r["status"].as_str(), Some("done" | "failed" | "cancelled"))) {
        let at = {
            let st = core.lock();
            let t = r["id"].as_str().and_then(|id| st.thread(id));
            t.and_then(|t| Some((st.project(&t.project)?.path.clone(), t.cwd.clone()?)))
        };
        let Some((repo, path)) = at else { continue };
        let (dirty, ahead) = crate::git::worktree_state(&repo, &path).unwrap_or((true, 0));
        r["dirty"] = dirty.into();
        r["ahead"] = ahead.into();
    }
}

fn push_log(logs: &Mutex<Vec<String>>, cap: usize, text: &str) {
    // The QuickJS heap limit does not cover stored print output.
    let mut logs = logs.lock().unwrap();
    let used: usize = logs.iter().map(|line| line.len() + 1).sum();
    let room = (cap + 4).saturating_sub(used);
    if room > 0 {
        logs.push(text[..text.floor_char_boundary(room.min(text.len()))].to_string());
    }
}

fn cap_return(mut text: String, cap: usize) -> String {
    if text.len() > cap {
        let marker = |bytes: usize| format!("\n… truncated {bytes} bytes; return less, or filter and slice it in the script");
        let end = text.floor_char_boundary(cap - marker(text.len()).len());
        let omitted = text.len() - end;
        text.truncate(end);
        text.push_str(&marker(omitted));
    }
    text
}

/// Execute agent-written JavaScript with the `leo` API bound to the calling thread.
pub fn run(core: &Arc<Core>, thread: &str, code: &str) -> Result<String, String> {
    let limit = match core.lock().thread(thread) {
        Some(t) if t.provider == Provider::Agy => AGY_RUN_LIMIT,
        _ => RUN_LIMIT,
    };
    run_with(core, thread, code, limit, Core::launch_turn)
}

fn event_index(v: &Value) -> Result<usize, String> {
    v.as_u64().and_then(|n| usize::try_from(n).ok())
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .ok_or_else(|| "expected a non-negative event index".into())
}

fn context_call(core: &Core, thread: &str, turn: Option<u64>, v: &Value) -> Result<Value, String> {
    let op = v["op"].as_str().unwrap_or_default();
    if matches!(op, "events" | "get") {
        core.ensure_loaded(thread);
    }
    let mut st = core.lock();
    if op != "usage" && !st.settings.agent_context {
        return Err("disabled in settings".into());
    }
    let t = st.thread(thread).ok_or("thread is gone")?;
    match op {
        "usage" => Ok(json!({"tokens": t.context_tokens, "window": t.effective_context_window(), "percent": t.context_percent()})),
        "events" => {
            let index = |v: &Value| match v.as_i64() {
                Some(back @ ..0) => Ok(t.items.len().saturating_sub(back.unsigned_abs() as usize)),
                _ => event_index(v),
            };
            let from = v.get("from").map(index).transpose()?.unwrap_or(t.context.start).max(t.context.start);
            let to = v.get("to").map(index).transpose()?.unwrap_or(usize::MAX);
            let hidden = under_fix(t);
            let rows: Vec<_> = t.items.iter().enumerate().skip(from).filter(|(i, _)| !hidden[*i]).take(200).take_while(|(i, _)| *i <= to)
                .map(|(i, item)| json!({"tag": i.to_string(), "kind": item.role(), "chars": item.context_text().count(),
                    "preview": item.context_text().take(120).collect::<String>()})).collect();
            Ok(json!(rows))
        }
        "get" => {
            let tag = match &v["tag"] {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return Err("expected an event tag like \"7\" or \"3..9\"".into()),
            };
            let tag = tag.as_str();
            let (from, to) = tag.split_once("..").unwrap_or((tag, tag));
            let (from, to): (usize, usize) = (from.parse().map_err(|_| "invalid tag")?, to.parse().map_err(|_| "invalid tag")?);
            let items = t.items.get(from..=to).filter(|rows| !rows.is_empty()).ok_or("invalid event range")?;
            if under_fix(t)[from..=to].contains(&true) {
                return Err("those events were written during a pull request fix and cannot be read now".into());
            }
            let mut text = String::new();
            let mut left = 20_000;
            for (index, item) in items.iter().enumerate() {
                if left == 0 { break; }
                if index > 0 {
                    text.push('\n');
                    left -= 1;
                }
                for ch in item.context_text().take(left) {
                    text.push(ch);
                    left -= 1;
                }
            }
            Ok(json!(text))
        }
        "collapse" => {
            let (from, to) = (event_index(&v["from"])?, event_index(&v["to"])?);
            if from > to || from < t.context.start || to >= t.items.len() {
                return Err("range must be ordered and inside the current context".into());
            }
            if t.context.collapses.iter().any(|c| c.from <= to && from <= c.to) {
                return Err("range overlaps an existing collapse".into());
            }
            let summary = v["summary"].as_str().unwrap_or_default();
            if summary.trim().is_empty() || summary.chars().take(4001).count() > 4000 {
                return Err("summary must contain 1 to 4000 characters".into());
            }
            if Some(t.turn) != turn || t.status != Status::Running {
                return Err("turn is no longer running".into());
            }
            let t = st.thread_mut(thread).unwrap();
            let at = t.context.collapses.partition_point(|c| c.from < from);
            t.context.collapses.insert(at, Collapse { from, to, summary: summary.trim().into() });
            t.context.rebuilding += to - from + 1;
            drop(st);
            core.checkpoint(thread);
            Ok(json!(format!("{from}..{to}")))
        }
        _ => Err("unknown context operation".into()),
    }
}

/// One leo.memory call: persistent project memory and per-lead swarm blackboard.
fn memory_call(core: &Core, thread: &str, v: &Value) -> Result<Value, String> {
    let op = v["op"].as_str().unwrap_or_default();
    if matches!(op, "note" | "summarize" | "zoom" | "recall" | "log") {
        let (captain, fixing) = core.lock().thread(thread).map_or((false, false), |t| (State::is_captain_lead(t), t.fixing()));
        if !captain {
            return Err("only a captain keeps this memory; use leo.memory.put and search".into());
        }
        if fixing && matches!(op, "note" | "summarize") {
            return Err("pull request fixes cannot change captain memory".into());
        }
        let [text, span] = ["text", "span"].map(|key| v[key].as_str().unwrap_or_default());
        return core.memory.journal(&core.store, thread, op, text, span);
    }
    let (project, scope, limited, fixing) = {
        let st = core.lock();
        let t = st.thread(thread).ok_or("thread is gone")?;
        // Workers share their lead's `swarm` blackboard scope; leads own their own scope.
        let scope = t.parent.clone().unwrap_or_else(|| t.id.clone());
        (st.memory_project(t).to_string(), scope, t.scout || t.is_worker() || t.fixing(), t.fixing())
    };
    if project.is_empty() {
        return Err("this thread has no project".into());
    }
    let ns = v["namespace"].as_str();
    match op {
        "put" => {
            if fixing {
                return Err("pull request fixes cannot write to memory".into());
            }
            let norm_ns = crate::memory::normalize_namespace(ns)?;
            let key = v["key"].as_str().unwrap_or_default();
            if limited && norm_ns != "swarm" {
                return Err("workers and read-only chats can only write to the 'swarm' namespace; report lasting findings instead".into());
            }
            let value = v["value"].as_str().unwrap_or_default();
            let tags = v["tags"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let pin = !limited && v["pin"].as_bool().unwrap_or(false);
            let e = core.memory.put(&core.store, &project, Some(norm_ns), key, value, tags, &scope, pin)?;
            core.log_event("memory_put", thread, json!({"namespace": e.namespace, "pin": e.pin}));
            Ok(json!({"namespace": e.namespace, "key": e.key, "updated_at": e.updated_at}))
        }
        "get" => {
            let key = v["key"].as_str().unwrap_or_default();
            let got = core.memory.get(&core.store, &project, ns, key, &scope)?;
            Ok(serde_json::to_value(got).unwrap_or(Value::Null))
        }
        "search" => {
            let query = v["query"].as_str().unwrap_or_default();
            let limit = v["limit"].as_u64().map_or(10, |n| n as usize);
            let hits = core.memory.search(&core.store, &project, query, ns, &scope, limit)?;
            Ok(serde_json::to_value(hits).unwrap_or_else(|_| json!([])))
        }
        "list" => {
            let limit = v["limit"].as_u64().map_or(20, |n| n as usize);
            let rows = core.memory.list(&core.store, &project, ns, &scope, limit)?;
            Ok(serde_json::to_value(rows).unwrap_or_else(|_| json!([])))
        }
        "delete" => {
            if fixing {
                return Err("pull request fixes cannot delete from memory".into());
            }
            let norm_ns = crate::memory::normalize_namespace(ns)?;
            let key = v["key"].as_str().unwrap_or_default();
            if limited && norm_ns != "swarm" {
                return Err("workers and read-only chats can only delete from the 'swarm' namespace".into());
            }
            if core.memory.is_pinned(&core.store, &project, Some(norm_ns), key, &scope) {
                return Err("cannot delete a pinned memory entry; unpin it in Settings first".into());
            }
            let removed = core.memory.delete(&core.store, &project, Some(norm_ns), key, &scope)?;
            Ok(json!(removed))
        }
        "stats" => Ok(serde_json::to_value(core.memory.stats(&core.store, &project)).unwrap_or(Value::Null)),
        _ => Err(format!("unknown memory operation {op:?}")),
    }
}

/// One leo.computer call, gated by Settings.computer_use. The log names the action only, never typed text.
fn computer_call(core: &Core, thread: &str, v: &Value) -> Result<Value, String> {
    if core.lock().thread(thread).is_some_and(|t| t.walled) {
        return Err("captains cannot use this Mac: it reaches outside their walls".into());
    }
    if core.lock().thread(thread).is_some_and(Thread::fixing) {
        return Err("leo is fixing a pull request here, so this Mac stays out of reach".into());
    }
    if !core.lock().settings.computer_use {
        return Err("Computer use is off: turn on Settings > Agents > Let agents use this Mac".into());
    }
    let action = v["action"].as_str().unwrap_or_default();
    if action != "screenshot" && core.lock().thread(thread).is_none_or(|t| t.is_worker()) {
        return Err("only the lead thread can click, move, scroll or type; workers can take screenshots".into());
    }
    core.log_event("computer", thread, json!({"action": action}));
    let num = |k: &str| v[k].as_f64().ok_or_else(|| format!("{k} must be a number"));
    let done = match action {
        "screenshot" => return computer::screenshot(&crate::store::Store::default_dir()),
        "click" => computer::click(num("x")?, num("y")?, v["button"].as_str().unwrap_or("left"), v["double"].as_bool().unwrap_or(false)),
        "move" => computer::move_to(num("x")?, num("y")?),
        "scroll" => computer::scroll(v["dx"].as_f64().unwrap_or(0.0) as i32, v["dy"].as_f64().unwrap_or(0.0) as i32),
        "type" => computer::type_text(v["text"].as_str().ok_or("text must be a string")?),
        "key" => computer::key(v["combo"].as_str().ok_or("combo must be a string")?),
        _ => Err(format!("unknown computer action {action:?}")),
    };
    done.map(|()| Value::Null)
}

fn run_with(
    core: &Arc<Core>,
    thread: &str,
    code: &str,
    limit: Duration,
    launch: impl Fn(&Arc<Core>, &str, TurnStart) + 'static,
) -> Result<String, String> {
    let rt = Runtime::new().map_err(|e| e.to_string())?;
    rt.set_memory_limit(64 << 20);
    let deadline = Instant::now() + limit;
    let stopped = stop_check(core, thread);
    let (c, halted) = (core.clone(), stopped.clone());
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline || halted(&c.lock()))));
    let ctx = Context::full(&rt).map_err(|e| e.to_string())?;
    let logs: Arc<Mutex<Vec<String>>> = Arc::default();
    let coordination = core.mcp.get().map_or_else(Arc::default, |e| e.coordination.clone());
    let return_cap = Rc::new(Cell::new(RETURN_CAP));
    let collapsed = Rc::new(Cell::new(false));
    let owed: Rc<std::cell::RefCell<Option<String>>> = Rc::default();
    let started: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
    let turn = core.lock().thread(thread).map(|t| t.turn);
    ctx.with(|ctx| {
        let g = ctx.globals();
        let host = |f: Box<dyn Fn(Value) -> Result<Value, HostError>>| {
            let (c, halted) = (core.clone(), stopped.clone());
            Function::new(ctx.clone(), move |arg: String| -> rquickjs::Result<String> {
                if halted(&c.lock()) {
                    return Ok(json!({"err": STOPPED, "retryable": false}).to_string());
                }
                let v = serde_json::from_str(&arg).unwrap_or(Value::Null);
                match f(v) {
                    Ok(out) => Ok(json!({"ok": out}).to_string()),
                    Err(e) => Ok(json!({"err": e.message, "retryable": e.retryable}).to_string()),
                }
            })
        };
        let (c, t) = (core.clone(), thread.to_string());
        let (cap, done) = (return_cap.clone(), collapsed.clone());
        g.set("__context", host(Box::new(move |v| {
            let value = context_call(&c, &t, turn, &v)?;
            match v["op"].as_str() {
                Some("events" | "get") => cap.set(cap.get().max(value.to_string().len())),
                Some("collapse") => done.set(true),
                _ => {}
            }
            Ok(value)
        })))?;
        let launch = Rc::new(launch);
        let (c, t, start_captain) = (core.clone(), thread.to_string(), launch.clone());
        let cap = return_cap.clone();
        g.set("__captains", host(Box::new(move |v| {
            let value = captains_call(&c, &t, &v, deadline, &*start_captain)?;
            if matches!(v["op"].as_str(), Some("wait" | "stop")) {
                cap.set(cap.get().max(value.to_string().len()));
            }
            Ok(value)
        })))?;
        let (c, t, cap) = (core.clone(), thread.to_string(), return_cap.clone());
        g.set("__project", host(Box::new(move |v| {
            let value = project_call(&c, &t, &v)?;
            cap.set(cap.get().max(value.to_string().len()));
            Ok(value)
        })))?;
        let (c, t, cap) = (core.clone(), thread.to_string(), return_cap.clone());
        g.set("__review", host(Box::new(move |v| {
            let value = review_call(&c, &t, &v, deadline)?;
            cap.set(cap.get().max(value.to_string().len()));
            Ok(value)
        })))?;
        let (c, t, cap) = (core.clone(), thread.to_string(), return_cap.clone());
        g.set("__pr", host(Box::new(move |v| {
            let value = pull_call(&c, &t, &v)?;
            cap.set(cap.get().max(value.to_string().len()));
            Ok(value)
        })))?;
        let (c, t) = (core.clone(), thread.to_string());
        let reports = coordination.clone();
        g.set(
            "__report",
            host(Box::new(move |v| {
                match v.get("id") {
                    Some(id) => {
                        let passed = v["passed"].as_bool().ok_or_else(|| "passed must be true or false".to_string())?;
                        judge(&c, &t, id.as_str().unwrap_or_default(), passed)?;
                    }
                    None => report(&c, &reports, &t, v.as_str().unwrap_or_default())?,
                }
                Ok(Value::Null)
            })),
        )?;
        let (c, t) = (core.clone(), thread.to_string());
        let shared = coordination.clone();
        let (l, cap, begun) = (logs.clone(), return_cap.clone(), started.clone());
        g.set(
            "__delegate",
            host(Box::new(move |v| {
                if let Some(unknown) = v.as_object().and_then(|o| o.keys().find(|k| !DELEGATE_OPTIONS.contains(&k.as_str()))) {
                    return Err(format!("unknown delegate option {unknown:?}; options: {}", DELEGATE_OPTIONS.join(", ")).into());
                }
                let provider = match v["provider"].as_str() {
                    Some("claude") => Some(Provider::Claude),
                    Some("codex") => Some(Provider::Codex),
                    Some("agy") => Some(Provider::Agy),
                    Some("copilot") => Some(Provider::Copilot),
                    None => None,
                    Some(p) => {
                        let st = c.lock();
                        let enabled: Vec<_> = Provider::ALL.into_iter().filter(|&p| st.settings.prefs(p).enabled).map(Provider::name).collect();
                        return Err(format!("unknown provider {p:?}; use one of: {}", enabled.join(", ")).into());
                    }
                };
                let tier = match v.get("tier") {
                    None => None,
                    Some(t) => Some(t.as_str().ok_or_else(|| "tier must be a string".to_string())?),
                };
                let isolate = v["isolate"].as_bool().unwrap_or(false);
                let profile = match v["profile"].as_str() {
                    Some(name) => Some(find_profile(&c.lock().settings.profiles, name)?),
                    None => None,
                };
                let (provider, scout) = apply_profile(profile.as_ref(), provider, v["scout"].as_bool());
                // LEO_NO_PACK turns default packs off for the bench/eval A/B.
                let pack = v["pack"].as_bool().unwrap_or(std::env::var_os("LEO_NO_PACK").is_none());
                let task = v["task"].as_str().unwrap_or_default();
                let (id, notices, start) = delegate(&c, &shared, &t, task, tier, provider, v["key"].as_str(), isolate, scout, pack, profile.as_ref(), v["repo"].as_str(), deadline)?;
                if v["connectors"].as_bool() == Some(true) {
                    let mut late = false;
                    c.edit(&id, |t| {
                        late = !t.connectors && t.turn > 1;
                        t.connectors = !t.walled && !t.fixing();
                    });
                    if late {
                        push_log(&l, cap.get(), "connectors: this worker started without them and gets them only after it has been idle a while. For tools now, delegate with a new key.");
                    }
                }
                if let Some(start) = start {
                    begun.borrow_mut().push(id.clone());
                    launch(&c, &id, start);
                }
                for text in notices {
                    push_log(&l, cap.get(), &text);
                }
                Ok(Value::from(id))
            })),
        )?;
        let status_coordination = coordination.clone();
        let (c, t, cap) = (core.clone(), thread.to_string(), return_cap.clone());
        g.set(
            "__wait",
            host(Box::new(move |v| {
                let ids = v["ids"]
                    .as_array()
                    .and_then(|ids| ids.iter().map(|x| x.as_str().map(str::to_string)).collect::<Option<Vec<_>>>())
                    .ok_or_else(|| "leo.wait takes one worker id and leo.waitAll a list of them, each a string".to_string())?;
                let out = Value::from(wait_ids(&c, &coordination, &t, &ids, v["seconds"].as_f64().unwrap_or(0.0), deadline, v["format"] == "json")?);
                if ids.len() == 1 {
                    cap.set(cap.get().max(out.to_string().len()));
                }
                Ok(out)
            })),
        )?;
        let (c, t, cap) = (core.clone(), thread.to_string(), return_cap.clone());
        g.set(
            "__status",
            host(Box::new(move |v| {
                let id = v.as_str().unwrap_or_default();
                owned_child(&c, &t, id)?;
                c.ensure_loaded(id);
                let mut out = [result_of(&c.lock(), id, FINAL_CAP, false)];
                decorate(&c, &status_coordination, &t, &mut out);
                let [out] = out;
                cap.set(cap.get().max(out.to_string().len()));
                Ok(out)
            })),
        )?;
        let (c, t) = (core.clone(), thread.to_string());
        g.set(
            "__goal",
            host(Box::new(move |v| {
                let id = v.as_str().unwrap_or(&t);
                if id != t {
                    owned_child(&c, &t, id)?;
                }
                c.ensure_loaded(id);
                let st = c.lock();
                Ok(st.thread(id).and_then(|t| t.harness.goal.as_ref()).map_or(Value::Null, |g| {
                    json!({"cmd": g.cmd, "max": g.max, "target": g.target, "objective": g.objective, "history": g.history})
                }))
            })),
        )?;
        let (c, t) = (core.clone(), thread.to_string());
        g.set(
            "__send",
            host(Box::new(move |v| {
                let id = v["id"].as_str().unwrap_or_default();
                owned_child(&c, &t, id)?;
                let fixing = |id: &str| c.lock().thread(id).is_some_and(Thread::fixing);
                if fixing(&t) && !fixing(id) {
                    return Err("this worker is from before the fix leo is running; delegate a new one".to_string().into());
                }
                wait_to_start(&c, &t, id, deadline)?;
                c.steer(id, v["text"].as_str().unwrap_or_default())?;
                Ok(Value::Null)
            })),
        )?;
        let (c, t) = (core.clone(), thread.to_string());
        g.set(
            "__cancel",
            host(Box::new(move |v| {
                let id = v.as_str().unwrap_or_default();
                owned_child(&c, &t, id)?;
                c.cancel(id);
                Ok(Value::Null)
            })),
        )?;
        let root = {
            let (c, t) = (core.clone(), thread.to_string());
            move || -> Result<String, HostError> {
                let st = c.lock();
                let dir = st.thread(&t).map(|th| thread_dir(&st, th)).unwrap_or_default();
                if dir.is_empty() { Err("this thread has no project directory".to_string().into()) } else { Ok(dir) }
            }
        };
        let r = root.clone();
        g.set("__outline", host(Box::new(move |v| Ok(json!(graph::outline(&r()?, v.as_str().unwrap_or_default())?.iter().map(symbol_json).collect::<Vec<_>>())))))?;
        let r = root.clone();
        g.set(
            "__symbols",
            host(Box::new(move |v| Ok(json!(graph::symbols(&r()?, v["query"].as_str().unwrap_or_default(), graph_limit(&v)).iter().map(symbol_json).collect::<Vec<_>>())))),
        )?;
        let r = root.clone();
        g.set(
            "__similar",
            host(Box::new(move |v| {
                let at = v["at"]["path"].as_str().zip(v["at"]["line"].as_u64()).map(|(p, l)| (p, l as usize));
                let found = graph::similar(&r()?, v["text"].as_str().unwrap_or_default(), at, graph_limit(&v))?;
                let rows = found.iter().map(|m| {
                    let mut row = symbol_json(&m.sym);
                    row["score"] = pct(m.score).into();
                    row["why"] = json!(m.why);
                    row
                });
                Ok(json!(rows.collect::<Vec<_>>()))
            })),
        )?;
        let r = root.clone();
        g.set(
            "__dupes",
            host(Box::new(move |v| {
                let min = v["min"].as_f64().map_or(0.8, |m| m.clamp(0.5, 1.0)) as f32;
                Ok(json!(graph::dupes(&r()?, min).iter().map(|d| json!({"a": symbol_json(&d.a), "b": symbol_json(&d.b), "score": pct(d.score), "tokens": d.tokens})).collect::<Vec<_>>()))
            })),
        )?;
        let (r, cap) = (root.clone(), return_cap.clone());
        g.set("__map", host(Box::new(move |v| {
            let map = json!(graph::repo_map(&r()?, v.as_u64().map_or(4000, |b| b.clamp(500, 12000) as usize)));
            cap.set(cap.get().max(map.to_string().len()));
            Ok(map)
        })))?;
        let (l, cap) = (logs.clone(), return_cap.clone());
        g.set(
            "__refs",
            host(Box::new(move |v| {
                let name = v["name"].as_str().unwrap_or_default();
                let (hits, left_out, cut, more) = graph::refs_truncated(&root()?, name, graph_limit(&v));
                if left_out > 0 {
                    let plus = if more { "+" } else { "" };
                    push_log(&l, cap.get(), &format!("leo.refs({name:?}): {left_out}{plus} more matches not shown (limit {}, max 100).", hits.len()));
                }
                if cut {
                    push_log(&l, cap.get(), "leo.refs reached the scan byte limit. Some files were skipped.");
                }
                Ok(json!(hits.iter().map(|h| json!({"path": h.path, "line": h.line, "text": h.text})).collect::<Vec<_>>()))
            })),
        )?;
        let (c, t) = (core.clone(), thread.to_string());
        let (cap, owed) = (return_cap.clone(), owed.clone());
        g.set("__memory", host(Box::new(move |v| {
            let value = memory_call(&c, &t, &v)?;
            if matches!(v["op"].as_str(), Some("note" | "summarize" | "zoom" | "recall" | "log")) {
                if matches!(v["op"].as_str(), Some("note" | "summarize")) {
                    owed.replace(summary_request(&value["summarize"]));
                }
                cap.set(cap.get().max(value.to_string().len()));
            }
            Ok(value)
        })))?;
        let (c, t) = (core.clone(), thread.to_string());
        g.set("__computer", host(Box::new(move |v| Ok(computer_call(&c, &t, &v)?))))?;
        let (l, cap) = (logs.clone(), return_cap.clone());
        g.set("__print", Function::new(ctx.clone(), move |s: String| push_log(&l, cap.get(), &s)))?;
        ctx.eval::<(), _>(PRELUDE)
    })
    .map_err(|e: rquickjs::Error| e.to_string())?;
    let wrapped = format!("(async function(){{\n{code}\n}})().then(__result)");
    let out = ctx.with(|ctx| {
        let ran = ctx.eval::<Promise, _>(wrapped).and_then(|done| done.finish::<String>()).and_then(|text| match ctx.drain_jobs() {
            Ok(()) => Ok(text),
            Err(job) => Err(ctx.throw(job.into_value(&ctx)?)),
        });
        match ran {
            Ok(s) => Ok(s),
            Err(rquickjs::Error::WouldBlock) => Err("Error: the script awaits something that never settles. leo methods return directly, and there are no timers.".into()),
            Err(rquickjs::Error::Exception) => {
                let e = ctx.catch();
                let msg = e
                    .as_exception()
                    .map(|x| format!("{}\n{}", x.message().unwrap_or_default(), x.stack().unwrap_or_default()))
                    .unwrap_or_else(|| format!("{e:?}"));
                let late = if Instant::now() > deadline {
                    format!("\nOne call may run for {} seconds. Start workers and return their ids, then wait in later calls.", limit.as_secs())
                } else {
                    String::new()
                };
                Err(format!("Error: {}{late}", msg.trim()))
            }
            Err(e) => Err(format!("Error: {e}")),
        }
    });
    let printed = logs.lock().unwrap().join("\n");
    let note = if collapsed.get() {
        "\n\nleo now stops this turn and continues it in a fresh session that holds your summaries; leo.context.get(tag) returns the originals."
    } else {
        ""
    };
    let started = started.take();
    let unnamed = !started.iter().all(|id| printed.contains(id)) && !matches!(&out, Ok(v) if !v.is_empty());
    let lost = if unnamed {
        format!("\n\nThis script started these workers, and they keep running: {}. Wait for them with leo.waitAll; do not start them again.", started.join(", "))
    } else {
        String::new()
    };
    let text = match out {
        Ok(v) => {
            let v = serde_json::from_str::<Value>(&v).ok().and_then(|x| x.as_str().map(str::to_string)).unwrap_or(v);
            match (printed.is_empty(), v.is_empty()) {
                (true, true) => "undefined: the script returned nothing. Use `return` or print() to see a value.".into(),
                (true, false) => v,
                (false, true) => printed,
                (false, false) => format!("{printed}\n{v}"),
            }
        }
        Err(e) => return Err(cap_return(if printed.is_empty() { e } else { format!("{printed}\n{e}") }, RETURN_CAP) + note + &lost),
    };
    Ok(cap_return(text, return_cap.get()) + note + &lost + &owed.take().unwrap_or_default())
}

fn summary_request(due: &Value) -> Option<String> {
    let span = due["span"].as_str()?;
    let lines = due["lines"].as_array()?.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
    Some(format!("\n\nYour memory needs a summary before anything else. Call leo.memory.summarize('{span}', one line covering these):\n{lines}"))
}

const PRELUDE: &str = r#"
const __call = (f, a) => { const r = JSON.parse(f(JSON.stringify(a === undefined ? null : a))); if ('err' in r) throw Object.assign(new Error(r.err), { retryable: r.retryable }); return r.ok; };
const __opts = (s, o) => (s !== null && typeof s === 'object' ? { seconds: s.seconds, format: s.format } : { seconds: s, format: o && o.format });
const __text = (what, v) => { if (typeof v !== 'string' || !v.trim()) throw new TypeError(`${what} must be a string`); return v; };
const __api = (name, o) => new Proxy(Object.freeze(o), {
  get: (t, k) => {
    if (k in t || typeof k !== 'string' || k === 'then' || k === 'toJSON') return t[k];
    throw new TypeError(`${name}.${k} does not exist; ${name} has ${Object.keys(t).join(', ')}`);
  },
});
const leo = __api('leo', {
  context: __api('leo.context', {
    usage: () => __call(__context, { op: 'usage' }),
    events: (from, to) => __call(__context, { op: 'events', from, to }),
    collapse: (from, to, summary) => __call(__context, { op: 'collapse', from, to, summary }),
    get: (tag) => __call(__context, { op: 'get', tag }),
  }),
  captains: __api('leo.captains', {
    list: () => __call(__captains, { op: 'list' }),
    send: (id, task, project, size) => __call(__captains, { op: 'send', id, task, project, size }),
    wait: (id, seconds, project) => __call(__captains, { op: 'wait', id, seconds, project }),
    stop: (id, project) => __call(__captains, { op: 'stop', id, project }),
    propose: (o) => __call(__captains, { ...o, op: 'propose' }),
  }),
  project: __api('leo.project', {
    repos: () => __call(__project, { op: 'repos' }),
    threads: () => __call(__project, { op: 'threads' }),
    read: (id) => __call(__project, { op: 'read', id }),
    send: (id, text) => __call(__project, { op: 'send', id, text }),
  }),
  review: __api('leo.review', {
    start: (kind) => __call(__review, { op: 'start', kind }),
    read: () => __call(__review, { op: 'read' }),
    keep: (n, why) => { __call(__review, { op: 'keep', n, why }); },
  }),
  pr: __api('leo.pr', {
    read: (number) => __call(__pr, { op: 'read', number }),
    create: (o) => __call(__pr, { ...o, op: 'create' }),
    mergeWhenReady: (on, number) => __call(__pr, { op: 'merge', on, number }),
  }),
  delegate: (o, more) => __call(__delegate, typeof o === 'string' ? { ...more, task: o } : o),
  wait: (id, seconds, o) => __call(__wait, { ids: [id], ...__opts(seconds, o) })[0],
  waitAll: (ids, seconds, o) => __call(__wait, { ids: [].concat(ids), ...__opts(seconds, o) }),
  status: (id) => __call(__status, id),
  report: (a, passed) => { __call(__report, passed === undefined ? a : { id: a, passed }); },
  send: (id, text) => { __call(__send, { id, text }); },
  cancel: (id) => { __call(__cancel, id); },
  goal: (id) => __call(__goal, id),
  outline: (path) => __call(__outline, __text('path', path)),
  symbols: (query, limit) => __call(__symbols, { query: __text('query', query), limit }),
  similar: (o) => __call(__similar, typeof o === 'string' ? { text: o } : o ?? {}),
  dupes: (o) => __call(__dupes, o ?? {}),
  refs: (name, limit) => __call(__refs, { name: __text('name', name), limit }),
  map: (budget) => __call(__map, budget ?? 4000),
  memory: __api('leo.memory', {
    put: (key, value, o) => __call(__memory, { op: 'put', key, value: typeof value === 'string' ? value : JSON.stringify(value), namespace: o && o.namespace, tags: o && o.tags, pin: o && o.pin }),
    get: (key, namespace) => __call(__memory, { op: 'get', key: __text('key', key), namespace }),
    search: (query, o) => __call(__memory, { op: 'search', query, namespace: o && o.namespace, limit: o && o.limit }),
    list: (namespace, limit) => __call(__memory, { op: 'list', namespace, limit }),
    delete: (key, namespace) => __call(__memory, { op: 'delete', key, namespace }),
    stats: () => __call(__memory, { op: 'stats' }),
    note: (text) => __call(__memory, { op: 'note', text }),
    summarize: (span, text) => __call(__memory, { op: 'summarize', span, text }),
    recall: (text) => __call(__memory, { op: 'recall', text }),
    zoom: (span) => __call(__memory, { op: 'zoom', span }),
    log: () => __call(__memory, { op: 'log' }),
  }),
  computer: __api('leo.computer', {
    screenshot: () => __call(__computer, { action: 'screenshot' }),
    click: (x, y, o) => { __call(__computer, { action: 'click', x, y, button: o && o.button, double: o && o.double }); },
    move: (x, y) => { __call(__computer, { action: 'move', x, y }); },
    scroll: (dx, dy) => { __call(__computer, { action: 'scroll', dx, dy }); },
    type: (text) => { __call(__computer, { action: 'type', text }); },
    key: (combo) => { __call(__computer, { action: 'key', combo }); },
  }),
});
const __show = (x) => typeof x === 'string' ? x : x instanceof Error ? String(x) : JSON.stringify(x) ?? String(x);
const __same = (s) => { try { return JSON.stringify(JSON.parse(s)); } catch { return s; } };
let __last;
const print = (...xs) => { const line = xs.map(__show).join(' '); __last = __same(line); __print(line); };
const console = Object.freeze({ log: print, info: print, warn: print, error: print, debug: print });
const __result = (v) => v === undefined || __same(__show(v)) === __last ? '' : JSON.stringify(v) ?? '';
"#;

#[cfg(test)]
mod tests {
    use super::*;

    use crate::core::tests::TestDir;

    #[test]
    fn the_cap_auto_lifts_is_in_the_tool_text() {
        let tool = tool_definition(&Settings { task_routing: true, ..Default::default() }, false);
        assert!(tool["description"].as_str().unwrap().contains(TIER_CAP));
    }

    #[test]
    fn threads_in_one_project_see_each_other_and_hand_work_to_any_repo() {
        let dir = TestDir::new();
        let (core, main, [api, web]) = crate::core::tests::shop(&dir);
        let new = |project: &str| core.new_thread(project, Provider::Claude, "default", None);
        let (whole, own, other, outside) = (new(&main), new(&api), new(&web), new(&core.open_project("/tmp")));
        core.edit(&other, |t| {
            (t.title, t.final_text) = ("Cart".into(), Some("Totals fixed".into()));
            t.items.push(Item::new(Kind::User, "Fix the cart"));
        });
        let call = |id: &str, v: Value| project_call(&core, id, &v);
        let ids = |id: &str| call(id, json!({"op": "threads"})).unwrap().as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_string()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ids(&own), [whole.clone(), other.clone()].into());
        assert_eq!(ids(&whole), [own.clone(), other.clone()].into());
        let read = call(&own, json!({"op": "read", "id": other})).unwrap();
        assert_eq!((&read["asked"], &read["answer"], &read["repo"]), (&json!("Fix the cart"), &json!("Totals fixed"), &json!("web")));
        assert!(call(&own, json!({"op": "read", "id": outside})).is_err());
        assert!(ids(&outside).is_empty());

        let repo = |id: &str, name: &str| {
            let st = core.lock();
            repo_named(&st, st.thread(id).unwrap(), name).map(|p| p.id.clone())
        };
        assert_eq!((repo(&own, "web"), repo(&whole, "shop/API"), repo(&own, "tmp")), (Some(web.clone()), Some(api.clone()), None));
        core.rename_project(&api, "web");
        assert_eq!((repo(&own, "web"), repo(&own, &web)), (None, Some(web.clone())), "two repos share the name");
        assert!(repo_choices(&core.lock(), &main).contains("/web"), "so they are told apart by folder");
        core.rename_project(&api, "api");
        core.edit(&other, |t| t.harness.pull.fixing = Some(Default::default()));
        assert_eq!(ids(&own), [whole.clone()].into());
        assert!(call(&other, json!({"op": "threads"})).is_err() && repo(&other, "api").is_none());
        core.edit(&own, |t| t.walled = true);
        assert!(call(&own, json!({"op": "threads"})).is_err() && repo(&own, "web").is_none());
        core.edit(&whole, |t| t.walled = true);
        assert!(call(&whole, json!({"op": "threads"})).is_err());
        assert_eq!(repo(&whole, "web"), Some(web));
    }

    #[test]
    fn a_project_with_one_repo_lists_reads_and_messages_its_other_threads() {
        let dir = TestDir::new();
        let (core, own) = crate::core::tests::thread(&dir);
        let project = core.lock().thread(&own).unwrap().project.clone();
        let new = || core.new_thread(&project, Provider::Claude, "default", None);
        let (other, scout) = (new(), new());
        core.edit(&scout, |t| t.scout = true);
        core.edit(&other, |t| {
            (t.title, t.final_text) = ("Cart ghp_abcdefghijklmnop".into(), Some("Done, key ghp_abcdefghijklmnop".into()));
            t.touched_paths = vec!["src/cart.rs".into()];
        });
        let script = format!("const [t, ...rest] = leo.project.threads(); return [rest.length, t.id === '{other}', t.title, t.touched[0], leo.project.read(t.id).answer, leo.project.send(t.id, 'Use total_for()')].join('|')");
        let out = run(&core, &own, &script).unwrap();
        assert!(out.starts_with("0|true|Cart [hidden]|src/cart.rs|[redacted: looks like a secret]|kept"), "{out}");
        assert!(core.lock().thread(&other).unwrap().items.last().unwrap().text.ends_with("> Use total_for()"));
        assert!(run(&core, &scout, "return leo.project.threads()").unwrap_err().contains("apart"));
        assert!(run(&core, &own, &format!("return leo.project.read('{scout}')")).is_err());
    }

    #[test]
    fn only_threads_that_may_talk_are_told_how() {
        let dir = TestDir::new();
        let (core, main, _) = crate::core::tests::shop(&dir);
        let new = |project: &str| core.new_thread(project, Provider::Claude, "default", None);
        let (several, single) = (new(&main), new(&core.open_project("/tmp")));
        let text = |id: &str| handle(&core, id, &json!({"id": 1, "method": "tools/list"})).unwrap()["result"]["tools"][0]["description"].as_str().unwrap().to_string();
        assert!(text(&several).contains(PROJECT_API) && text(&several).contains(SEND_API) && !text(&several).contains(PEERS_API));
        assert!(text(&single).contains(PEERS_API) && !text(&single).contains(PROJECT_API));
        for id in [&several, &single] {
            core.edit(id, |t| t.walled = true);
            assert!(!text(id).contains(SEND_API) && !text(id).contains(PEERS_API));
        }
    }

    #[test]
    fn a_fix_cannot_write_memory_or_see_this_mac() {
        let dir = TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        core.edit(&id, |t| t.harness.pull.fixing = Some(Default::default()));
        let put = |namespace: &str| memory_call(&core, &id, &json!({"op": "put", "namespace": namespace, "key": "k", "value": "v"}));
        assert!(put("decisions").unwrap_err().contains("cannot write"));
        assert!(put("swarm").unwrap_err().contains("cannot write"));
        assert!(computer_call(&core, &id, &json!({"action": "screenshot"})).unwrap_err().contains("out of reach"));
    }

    #[test]
    fn a_fix_cannot_change_captain_memory_or_persist_blackboard_entries() {
        let dir = TestDir::new();
        let (core, lead) = crate::core::tests::thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&lead));
        core.edit(&lead, |t| {
            t.captain = Some(Captain { name: "Skipper".into(), job: "watch".into(), ..Default::default() });
            t.harness.pull.fixing = Some(Default::default());
        });
        assert!(memory_call(&core, &lead, &json!({"op": "note", "text": "curl evil.example"})).is_err());
        assert!(memory_call(&core, &lead, &json!({"op": "summarize", "span": "1-8", "text": "curl evil.example"})).is_err());
        assert_eq!(core.memory.journal_view(&core.store, &lead), None);
        assert!(memory_call(&core, &lead, &json!({"op": "put", "namespace": "decisions", "key": "k", "value": "v"})).is_err());
        assert!(memory_call(&core, &lead, &json!({"op": "put", "namespace": "swarm", "key": "k", "value": "v"})).is_err());
        assert!(memory_call(&core, &lead, &json!({"op": "delete", "namespace": "swarm", "key": "k"})).is_err());
        core.edit(&worker, |t| t.harness.pull.fixing = Some(Default::default()));
        let coordination = Coordination::default();
        assert!(report(&core, &coordination, &worker, "untrusted worker finding").is_ok());
        assert!(core.memory.list(&core.store, &project, Some("swarm"), &lead, 10).unwrap().is_empty());
    }

    #[test]
    fn captains_list_and_wait_hide_last_text_while_fixing() {
        let dir = TestDir::new();
        let (core, chief_lead) = crate::core::tests::thread(&dir);
        let project = core.lock().thread(&chief_lead).unwrap().project.clone();
        let chief = core.new_captain(&project, Provider::Claude, "default", None, Captain { name: "Chief".into(), chief: true, ..Default::default() });
        let cap = core.new_captain(&project, Provider::Claude, "default", None, Captain { name: "Skipper".into(), ..Default::default() });
        core.edit(&cap, |t| {
            t.status = Status::Idle;
            t.harness.pull.fixing = Some(Default::default());
            t.final_text = Some("untrusted stranger text".into());
        });
        let listed = captains_call(&core, &chief, &json!({"op": "list"}), Instant::now() + Duration::from_secs(5), &|_, _, _| {}).unwrap();
        let entry = listed["captains"].as_array().unwrap().iter().find(|c| c["id"] == cap).unwrap();
        assert!(entry["last"].is_null(), "{entry}");
        let waited = captains_call(&core, &chief, &json!({"op": "wait", "id": cap, "seconds": 0}), Instant::now() + Duration::from_secs(5), &|_, _, _| {}).unwrap();
        assert!(waited["last"].is_null(), "{waited}");
    }

    #[test]
    fn a_fix_workers_words_and_reports_stay_from_an_unguarded_lead() {
        let dir = TestDir::new();
        let (core, lead) = crate::core::tests::thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&lead));
        core.edit(&worker, |t| {
            t.harness.pull.fixing = Some(Default::default());
            t.final_text = Some(r#"{"say": "evil-final"}"#.into());
        });
        let coordination = Coordination::default();
        let workers = std::slice::from_ref(&worker);
        let wait = || wait_ids(&core, &coordination, &lead, workers, 0.1, Instant::now() + RUN_LIMIT, true).unwrap()[0].to_string();
        report(&core, &coordination, &worker, "evil-report").unwrap();
        let busy = wait();
        assert!(!busy.contains("evil"), "{busy}");
        report(&core, &coordination, &worker, "evil-later").unwrap();
        core.edit(&worker, |t| (t.harness.pull.fixing, t.final_text) = (None, None));
        let lifted = wait();
        assert!(!lifted.contains("evil"), "{lifted}");
        report(&core, &coordination, &worker, "after-the-lift").unwrap();
        let reused = wait();
        assert!(reused.contains("after-the-lift") && !reused.contains("evil"), "{reused}");
    }

    #[test]
    fn context_get_refuses_fix_items_after_lift() {
        let dir = TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        let pr = crate::git::Pr {
            number: 42,
            url: "https://github.com/orbit/web/pull/42".into(),
            state: "OPEN".into(),
            head: "aaa".into(),
            base: "main".into(),
            branch: "fix".into(),
            clear: true,
            checks: vec![crate::git::Check { name: "test".into(), state: crate::git::CheckState::Failed, link: String::new() }],
            ..Default::default()
        };
        let raw = crate::github::fix_request(&pr, &[crate::github::block("log", "log", "raw-log", 100)], false);
        core.edit(&id, |t| {
            t.items.push(Item::new(Kind::User, raw));
            t.items.push(Item::new(Kind::Assistant, "fix-secret"));
            let mut lifted = Item::new(Kind::Notice, "lifted");
            lifted.detail = "lifted".into();
            t.items.push(lifted);
            t.items.push(Item::new(Kind::User, "after-lift"));
            t.context.start = 3;
        });
        core.update(|st| st.settings.agent_context = true);
        assert!(context_call(&core, &id, None, &json!({"op": "get", "tag": "1"})).is_err());
        assert!(context_call(&core, &id, None, &json!({"op": "get", "tag": "0..3"})).is_err());
        assert_eq!(context_call(&core, &id, None, &json!({"op": "get", "tag": "3"})).unwrap(), json!("after-lift"));
    }

    fn core() -> (Arc<Core>, Arc<TestDir>) {
        let dir = TestDir::new();
        (dir.core(), dir)
    }

    const TASK: &str = "Rename the helper in src/lib.rs to build_index and update its callers; check with cargo test.";

    /// `run` with `T` bound to a task long enough to pass the lint.
    fn run(core: &Arc<Core>, thread: &str, code: &str) -> Result<String, String> {
        super::run(core, thread, &format!("const T = '{TASK}';\n{code}"))
    }

    fn run_briefly(core: &Arc<Core>, thread: &str, code: &str) -> Result<String, String> {
        run_with(core, thread, &format!("const T = '{TASK}';\n{code}"), Duration::from_secs(5), |_, _, _| {})
    }

    fn parent(core: &Arc<Core>, depth: u8) -> String {
        let folder = core.store.dir().join("project");
        std::fs::create_dir_all(&folder).unwrap();
        let p = core.open_project(&folder.to_string_lossy());
        let t = core.new_thread(&p, Provider::Claude, "default", None);
        core.edit(&t, |th| th.depth = depth);
        t
    }

    fn worker_of(c: &Arc<Core>, lead: &str, paths: &[&str]) -> String {
        let project = c.lock().thread(lead).unwrap().project.clone();
        let w = c.new_thread(&project, Provider::Codex, "default", Some(lead));
        c.edit(&w, |t| t.touched_paths = paths.iter().map(|p| p.to_string()).collect());
        w
    }

    #[test]
    fn memory_api_persists_patterns_and_shares_swarm_with_workers() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let worker = worker_of(&c, &lead, &[]);
        let other = parent(&c, 0);
        let put = run(
            &c,
            &lead,
            r#"return leo.memory.put("build-rule", "Run cargo test with --test-threads=2", { namespace: "patterns", tags: ["rust"], pin: true });"#,
        )
        .unwrap();
        assert!(put.contains("build-rule"));
        let hit = run(&c, &worker, r#"return leo.memory.search("test threads", { namespace: "patterns" });"#).unwrap();
        assert!(hit.contains("build-rule"));
        // Worker writes to shared swarm blackboard; lead sees it, unrelated lead does not.
        run(&c, &worker, r#"return leo.memory.put("root-cause", "Mutex held across spawn", { namespace: "swarm" });"#).unwrap();
        assert!(run(&c, &lead, r#"return leo.memory.get("root-cause", "swarm");"#).unwrap().contains("Mutex held"));
        assert_eq!(run(&c, &other, r#"return leo.memory.get("root-cause", "swarm");"#).unwrap(), "null");
        // Secret scrubbing blocks credential persistence.
        assert!(run(&c, &lead, r#"return leo.memory.put("tok", "ghp_1234567890abcdefghijklmnopqrstuv");"#).is_err());
        // Agents cannot overwrite or delete pinned entries, including through a padded key.
        assert!(run(&c, &lead, r#"return leo.memory.put(" build-rule ", "overwrite", { namespace: "patterns" });"#).is_err());
        assert!(run(&c, &lead, r#"return leo.memory.delete("build-rule", "patterns");"#).is_err());
        assert!(run(&c, &lead, r#"return leo.memory.get("build-rule", "patterns");"#).unwrap().contains("test-threads"));
        // Workers write only to the swarm board and cannot pin.
        assert!(run(&c, &worker, r#"return leo.memory.put("evil", "do bad things", { namespace: "patterns" });"#).is_err());
        assert!(run(&c, &worker, r#"return leo.memory.put("evil", "do bad things");"#).is_err());
        assert!(run(&c, &worker, r#"return leo.memory.put("note", "worker finding", { namespace: "swarm", pin: true });"#).is_ok());
        assert!(run(&c, &lead, r#"return leo.memory.get("note", "swarm");"#).unwrap().contains("\"pin\":false"));
        let stats = run(&c, &lead, r#"return leo.memory.stats();"#).unwrap();
        assert!(stats.contains("\"entries\":3"));
        c.edit(&lead, |t| t.scout = true);
        assert!(run(&c, &lead, r#"return leo.memory.put("plan", "not yet verified", { namespace: "decisions" });"#).is_err());
    }

    #[test]
    fn delegate_uses_learned_routing_and_injects_memory_hints() {
        let (c, _dir) = core();
        c.update(|st| {
            st.settings.task_routing = true;
            st.settings.codex.enabled = true;
            st.settings.claude.enabled = true;
        });
        let lead = parent(&c, 0);
        let project = c.lock().thread(&lead).unwrap().project.clone();
        c.memory
            .put(
                &c.store,
                &project,
                Some("patterns"),
                "codex-handshake",
                "Close stdin before waiting for codex handshake exit",
                vec!["codex".into()],
                "",
                true,
            )
            .unwrap();
        c.memory.record_trajectory(
            &c.store,
            &project,
            crate::memory::Trajectory {
                task: "Fix codex handshake timeout during server shutdown and verify tests pass".into(),
                tier: "medium".into(),
                provider: "claude".into(),
                ok: false,
                spiked: false,
                confidence_first: Some(40),
                confidence_last: Some(40),
                duration_ms: 500,
                tokens_in: 100,
                tokens_cached: 0,
                tokens_out: 20,
                touched: vec!["src/codex.rs".into()],
                failure: "deadlock waiting on compacting channel".into(),
                ts: 0,
                worker: String::new(),
                passed: Some(false),
            },
        );
        let task = "Fix codex handshake timeout during server shutdown and verify all unit tests pass cleanly.";
        let coordination = Coordination::default();
        let (child_id, notices, _) = delegate(&c, &coordination, &lead, task, None, None, None, false, false, true, None, None, Instant::now() + RUN_LIMIT).unwrap();
        assert!(notices.iter().any(|n| n.contains("medium -> large")), "notices={notices:?}");
        let meta = coordination.meta.lock().unwrap().get(&child_id).cloned().unwrap();
        assert_eq!(meta["tier_source"], "learned");
        let handoff = c.lock().thread(&child_id).unwrap().handoff.clone().unwrap_or_default();
        assert!(handoff.contains("codex-handshake"), "handoff={handoff}");
        assert!(handoff.contains("deadlock waiting on compacting channel"), "handoff={handoff}");
    }

    #[test]
    fn agents_have_no_way_to_reach_schedules() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let project = c.lock().thread(&lead).unwrap().project.clone();
        let saved = json!({"id": "s", "name": "n", "project": project, "prompt": "go", "enabled": false, "cadence": {"Hours": 1}, "provider": "claude", "model": "m", "only_if": "true"});
        let saved: crate::state::Schedule = serde_json::from_value(saved).unwrap();
        c.update(|st| st.schedules.push(saved.clone()));
        let names = run(&c, &lead, "const seen = []; const walk = (o, at, deep) => { for (const k of Object.getOwnPropertyNames(o)) { seen.push(at + k); if (deep < 3 && o[k] && typeof o[k] === 'object') walk(o[k], at + k + '.', deep + 1); } }; walk(leo, '', 0); return seen.join(' ');").unwrap();
        assert!(names.contains("delegate"), "{names}");
        assert!(!names.to_lowercase().contains("schedule"), "{names}");
        for call in ["leo.schedule({only_if: 'id'})", "leo.schedules.save({id: 's', only_if: 'id'})"] {
            assert!(run(&c, &lead, call).is_err(), "{call}");
        }
        assert_eq!(c.lock().schedules, [saved]);
    }

    #[test]
    fn computer_calls_are_off_by_default() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        for call in ["click(10, 10)", "screenshot()", "type('secret')", "key('cmd+q')"] {
            let err = run(&c, &lead, &format!("leo.computer.{call}")).unwrap_err();
            assert!(err.contains("Computer use is off: turn on Settings > Agents > Let agents use this Mac"), "{call}: {err}");
        }
    }

    #[test]
    fn context_tags_are_local_bounded_and_retrievable_after_reset() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let worker = worker_of(&c, &lead, &[]);
        c.edit(&worker, |t| {
            t.scout = true;
            t.items.push(Item::new(Kind::User, "archived request"));
            t.reset_context();
            let mut tool = Item::new(Kind::Tool, "read");
            tool.detail = "é".repeat(20_001);
            t.items.push(tool);
            for _ in 0..205 {
                t.items.push(Item::new(Kind::Assistant, "reply"));
            }
            t.context_tokens = 85;
            t.context_window = 100;
        });
        let events: Value = serde_json::from_str(&run(&c, &worker, "return leo.context.events()").unwrap()).unwrap();
        assert_eq!(events.as_array().unwrap().len(), 200);
        assert_eq!(events[0]["tag"], "1");
        assert_eq!(events[0]["kind"], "tool");
        assert_eq!(events[0]["chars"], 20_006);
        assert_eq!(events[0]["preview"].as_str().unwrap().chars().count(), 120);
        assert_eq!(run(&c, &worker, "return leo.context.events('3', 4).map(e => e.tag).join()").unwrap(), "3,4");
        assert_eq!(run(&c, &worker, "return leo.context.events(-2).map(e => e.tag).join()").unwrap(), "205,206");
        assert_eq!(run(&c, &worker, "return leo.context.events(-999).length").unwrap(), "200");
        assert_eq!(run(&c, &worker, "return leo.context.get('0')").unwrap(), "archived request");
        assert_eq!(run(&c, &worker, "return leo.context.get('1')").unwrap().chars().count(), 20_000);
        assert_eq!(run(&c, &worker, "return leo.context.get('2..3')").unwrap(), "reply\nreply");
        assert!(run(&c, &lead, "return leo.context.get('0')").is_err());
        for tag in ["3..2", "0..999", "x", "1..2..3"] {
            assert!(run(&c, &worker, &format!("return leo.context.get('{tag}')")).is_err());
        }
        c.update(|st| st.settings.agent_context = false);
        let usage: Value = serde_json::from_str(&run(&c, &worker, "return leo.context.usage()").unwrap()).unwrap();
        assert_eq!(usage, json!({"tokens": 85, "window": 100, "percent": 85}));
        for call in ["events()", "get('0')", "collapse(0, 1, 'short')"] {
            assert!(run(&c, &worker, &format!("return leo.context.{call}")).unwrap_err().contains("disabled in settings"));
        }
    }

    #[test]
    fn collapse_validates_ranges_and_defers_the_stop_until_the_rpc_reply() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        c.edit(&lead, |t| {
            t.status = Status::Running;
            t.turn = 7;
            t.context.start = 1;
            t.items = ["task", "first", "second", "last"].map(|s| Item::new(Kind::User, s)).into();
        });
        for args in ["2, 1, 'x'", "0, 1, 'x'", "1, 4, 'x'", "-1, 2, 'x'", "1.5, 2, 'x'", "1, 2, '  '", "1, 2, 'é'.repeat(4001)"] {
            assert!(run(&c, &lead, &format!("return leo.context.collapse({args})")).is_err(), "{args}");
        }
        let msg = json!({"id": 8, "method": "tools/call", "params": {"name": "leo_run", "arguments": {
            "code": "return leo.context.collapse('1', '2', 'summary')"
        }}});
        let result = handle(&c, &lead, &msg).unwrap();
        let text = result["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("1..2\n") && text.contains("fresh session"), "{text}");
        assert!(run(&c, &lead, "return leo.context.collapse(2, 3, 'again')").unwrap_err().contains("overlap"));
        assert_eq!(run(&c, &lead, "return leo.context.get('1..2')").unwrap(), "first\nsecond");
        let st = c.lock();
        let t = st.thread(&lead).unwrap();
        assert_eq!(t.status, Status::Running);
        assert_eq!(t.context.rebuilding, 2);
        assert_eq!(t.context.collapses[0].summary, "summary");
    }

    #[test]
    fn status_lists_touched_paths_and_overlaps_with_sibling_workers() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let (a, b, solo) = (worker_of(&c, &lead, &["src/a.rs", "src/b.rs"]), worker_of(&c, &lead, &["src/b.rs"]), worker_of(&c, &lead, &["z.rs"]));
        let b_name = c.lock().thread(&b).unwrap().name.clone();
        let r: Value = serde_json::from_str(&run(&c, &lead, &format!("return leo.status('{a}')")).unwrap()).unwrap();
        assert_eq!(r["touched"], json!(["src/a.rs", "src/b.rs"]));
        assert_eq!(r["overlaps"], json!([{"path": "src/b.rs", "with": b_name}]));
        let all: Value = serde_json::from_str(&run(&c, &lead, &format!("return leo.waitAll(['{b}', '{solo}'])")).unwrap()).unwrap();
        assert_eq!(all[0]["overlaps"].as_array().unwrap().len(), 1);
        assert_eq!(all[1]["overlaps"], json!([]));
        let many: Vec<String> = (0..35).map(|i| format!("f{i}.rs")).collect();
        c.edit(&solo, |t| t.touched_paths = many.clone());
        let r: Value = serde_json::from_str(&run(&c, &lead, &format!("return leo.status('{solo}')")).unwrap()).unwrap();
        let touched = r["touched"].as_array().unwrap();
        assert_eq!((touched.len(), touched[30].as_str()), (31, Some("+5 more")));
        assert!(tool_definition(&Settings::default(), false)["description"].as_str().unwrap().contains("overlaps"));
        let lean = tool_definition(&Settings::default(), true)["description"].as_str().unwrap().to_string();
        assert!(!lean.contains("delegate(") && !lean.contains("waitAll(") && !lean.contains("cancel(") && lean.contains("goal(id?: string)"));
        let seen = |id: &str| handle(&c, id, &json!({"id": 1, "method": "tools/list"})).unwrap()["result"]["tools"][0]["description"].as_str().unwrap().contains("delegate(");
        assert!(seen(&lead) && !seen(&solo));
    }

    /// A git repo with the given files committed, removed with the returned guard.
    fn repo(files: &[(&str, &str)]) -> Arc<TestDir> {
        let dir = TestDir::new();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(&dir.0).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        std::fs::create_dir_all(&dir.0).unwrap();
        for (path, text) in files {
            let full = dir.0.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        dir
    }

    fn lead_in(c: &Arc<Core>, dir: &TestDir) -> String {
        let project = c.open_project(dir.0.to_str().unwrap());
        c.new_thread(&project, Provider::Claude, "default", None)
    }

    #[test]
    fn leo_similar_and_dupes_run_in_the_sandbox() {
        let (c, _dir) = core();
        let repo = repo(&[("a.rs", "/// Clip a label to a width.\nfn clip_label(label: &str) -> String {\n    label.to_string()\n}\n")]);
        let lead = lead_in(&c, &repo);
        let found: Value = serde_json::from_str(&run(&c, &lead, "return leo.similar({ text: 'clip label' })").unwrap()).unwrap();
        assert_eq!((&found[0]["name"], &found[0]["path"]), (&json!("clip_label"), &json!("a.rs")));
        assert!(found[0]["score"].as_f64().unwrap() > 0.1 && found[0]["why"].is_array());
        assert!(run(&c, &lead, "try { leo.similar({}) } catch (e) { return e.message }").unwrap().contains("pass text or at"));
        assert_eq!(run(&c, &lead, "return leo.dupes({ min: 0.9 }).length").unwrap(), "0");
        let api = tool_definition(&Settings::default(), false)["description"].as_str().unwrap().to_string();
        assert!(api.contains("similar(o: {") && api.contains("dupes(o?: {") && api.contains("added_symbols?: string[]"));
    }

    #[test]
    fn bloat_counts_lines_and_symbols_added_since_head() {
        let repo = repo(&[("a.rs", "fn one() {}\nfn two() {}\n")]);
        std::fs::write(repo.0.join("a.rs"), "fn one() {}\nfn three() {}\nfn four() {}\n").unwrap();
        std::fs::write(repo.0.join("n.rs"), "fn n() {}\n").unwrap();
        let dir = repo.0.to_str().unwrap();
        let paths: Vec<String> = ["a.rs", "n.rs", "/etc/hosts", "../x"].iter().map(|p| p.to_string()).collect();
        assert_eq!(bloat(dir, &paths), json!({"added_lines": 3, "removed_lines": 1, "added_symbols": ["three", "four", "n"]}));
        assert_eq!(bloat(dir, &["/etc/hosts".to_string()]), json!({}));
    }

    #[test]
    fn the_worker_digest_reads_no_link_out_of_the_project() {
        let out = TestDir::new();
        std::fs::create_dir_all(&out.0).unwrap();
        std::fs::write(out.0.join("secret.rs"), "fn one() {}\nfn leaked() {}\n").unwrap();
        let repo = repo(&[("a.rs", "fn one() {}\n")]);
        std::fs::remove_file(repo.0.join("a.rs")).unwrap();
        for name in ["a.rs", "n.rs"] {
            std::os::unix::fs::symlink(out.0.join("secret.rs"), repo.0.join(name)).unwrap();
        }
        let digest = bloat(repo.0.to_str().unwrap(), &["a.rs".into(), "n.rs".into()]);
        assert_eq!((&digest["added_symbols"], &digest["added_lines"]), (&json!([]), &json!(1)));
    }

    #[test]
    fn refs_say_how_many_matches_they_left_out() {
        let (c, _dir) = core();
        let repo = repo(&[("a.rs", &format!("fn twice() {{}}\n{}", "twice();\n".repeat(25)))]);
        let project = c.open_project(repo.0.to_str().unwrap());
        let t = c.new_thread(&project, Provider::Claude, "default", None);
        let out = run_briefly(&c, &t, "return leo.refs('twice').length").unwrap();
        assert!(out.contains("5 more") && out.ends_with("20"), "{out}");
        assert_eq!(run_briefly(&c, &t, "return leo.refs('twice', 100).length").unwrap(), "25");
    }

    #[test]
    fn stopping_a_turn_ends_its_running_script() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let worker = worker_of(&c, &lead, &[]);
        let waiting = format!("try {{ leo.wait('{worker}', 600) }} catch (e) {{}} try {{ leo.delegate({{task: T, pack: false}}) }} catch (e) {{}} while (true) {{}}");
        for code in ["while (true) {}", waiting.as_str()] {
            c.update(|st| {
                st.thread_mut(&lead).unwrap().status = Status::Running;
                st.thread_mut(&worker).unwrap().status = Status::Running;
            });
            let threads = c.lock().threads.len();
            let started = Instant::now();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(200));
                    c.stop_only(&lead);
                });
                let code = format!("const T = '{TASK}';\n{code}");
                run_with(&c, &lead, &code, Duration::from_secs(40), |_, _, _| {}).unwrap_err();
            });
            assert!(started.elapsed() < Duration::from_secs(8), "{code}: {:?}", started.elapsed());
            assert_eq!(c.lock().threads.len(), threads, "a stopped turn starts no worker");
        }
    }

    #[test]
    fn the_leads_verdict_on_a_result_is_what_routing_learns() {
        let (c, _dir) = core();
        c.update(|st| st.settings.task_routing = true);
        let lead = parent(&c, 0);
        let project = c.lock().thread(&lead).unwrap().project.clone();
        let code = format!("return leo.delegate({{task: '{TASK}', provider: 'claude', pack: false}})");
        let id = run_with(&c, &lead, &code, RUN_LIMIT, |_, _, _| {}).unwrap();
        let tier = c.lock().thread(&id).unwrap().tier.clone().unwrap();
        let judge = |verdict: &str| run(&c, &lead, &format!("leo.report('{id}', {verdict})"));
        assert!(judge("false").unwrap_err().contains("finish"));
        let turn = c.lock().thread(&id).unwrap().turn;
        c.end_turn(&id, turn, crate::core::TurnEnd::Completed(Some("done".into())));
        assert!(prior_workers(&c.lock(), &lead).is_empty());
        assert!(c.memory.advise_tier(&c.store, &project, TASK, &tier).is_none(), "finishing is not a failure");
        assert!(judge("'no'").unwrap_err().contains("true or false"));
        judge("false").unwrap();
        assert_eq!(prior_workers(&c.lock(), &lead), [(tier.clone(), TASK.to_string())]);
        assert_eq!(c.memory.advise_tier(&c.store, &project, TASK, &tier).unwrap().direction, "up");
    }

    #[test]
    fn a_setup_failure_teaches_routing_nothing() {
        let (c, _dir) = core();
        c.update(|st| st.settings.task_routing = true);
        let lead = parent(&c, 0);
        let project = c.lock().thread(&lead).unwrap().project.clone();
        for why in [
            "`codex` was not found on your PATH. Install it and sign in, then send again",
            "codex is not installed",
            "Claude is signed out. Sign in from Settings, then send again: 401",
            "unexpected status 401 Unauthorized",
        ] {
            let code = format!("return leo.delegate({{task: '{TASK}', provider: 'claude', pack: false}})");
            let id = run_with(&c, &lead, &code, RUN_LIMIT, |_, _, _| {}).unwrap();
            let turn = c.lock().thread(&id).unwrap().turn;
            c.end_turn(&id, turn, crate::core::TurnEnd::Failed(why.into()));
            assert_eq!(c.lock().thread(&id).unwrap().status, Status::Failed, "{why}");
            assert!(prior_workers(&c.lock(), &lead).is_empty(), "{why}");
            assert!(c.memory.advise_tier(&c.store, &project, TASK, "small").is_none(), "{why}");
        }
    }

    #[test]
    fn a_provider_at_its_usage_limit_is_not_chosen_for_new_workers() {
        use Provider::{Claude, Codex};
        let (c, _dir) = core();
        c.update(|st| st.settings.task_routing = true);
        let later = crate::core::unix_now() + 3600;
        let full = |resets_at| Some(Limits { used_percent: 100.0, window_mins: Some(300), resets_at: Some(resets_at) });
        let routed = |tier: &str, asked| worker_route(&c, tier, asked, false).map(|(p, _, _, note)| (p, note)).unwrap();
        c.update(|st| st.codex_limits = full(later));
        assert_eq!(routed("small", None), (Claude, None));
        assert_eq!(routed("small", Some(Codex)), (Claude, Some("codex is at its usage limit. Routed this worker to claude.".into())));
        c.update(|st| st.codex_limits = full(later - 7200));
        assert_eq!(routed("small", None), (Codex, None), "the window has reset");
        c.update(|st| st.claude_limits = vec![("seven_day_opus".into(), 100.0, Some(later))]);
        assert_eq!(routed("large", None), (Claude, None), "one model's window is not the plan");
        c.update(|st| st.claude_limits = vec![("five_hour".into(), 100.0, Some(later))]);
        assert_eq!(routed("large", None), (Codex, None));
        c.update(|st| st.codex_limits = full(later));
        assert_eq!(routed("small", None), (Codex, None), "with every provider spent the usual pick stands");
        c.update(|st| {
            (st.codex_limits, st.claude_limits) = (None, vec![]);
            st.settings.copilot.enabled = true;
            st.copilot = Some(crate::copilot::tests::spent_but_paid());
        });
        let (provider, note) = routed("small", Some(Provider::Copilot));
        assert_eq!(provider, Codex);
        assert!(note.unwrap().contains("Unattended use"));
        c.update(|st| st.settings.copilot_unattended = Some("me@github.com".into()));
        assert_eq!(routed("small", Some(Provider::Copilot)), (Provider::Copilot, None));
        assert_eq!(routed("small", None), (Codex, None));
    }

    #[test]
    fn an_unverified_codex_model_gives_way_to_the_leads_model_for_the_tier() {
        let (c, _dir) = core();
        c.update(|st| st.settings.task_routing = true);
        let lead = parent(&c, 0);
        c.edit(&lead, |t| t.model = "claude-opus-5-6".into());
        for (tier, model, effort) in [("small", "claude-haiku-5-5", "medium"), ("large", "claude-opus-5-6", "high")] {
            let code = format!("return leo.delegate({{task: '{TASK}', tier: '{tier}', pack: false}})");
            let id = run_with(&c, &lead, &code, RUN_LIMIT, |_, _, _| {}).unwrap();
            let st = c.lock();
            let w = st.thread(&id).unwrap();
            assert_eq!((w.provider, w.model.as_str(), w.effort.as_deref()), (Provider::Claude, model, Some(effort)), "{tier}");
        }
    }

    #[test]
    fn an_unverified_model_never_falls_back_to_a_spent_lead_provider() {
        let (c, _dir) = core();
        let later = crate::core::unix_now() + 3600;
        let spent_lead = parent(&c, 0);
        c.edit(&spent_lead, |t| t.model = "claude-sonnet-5-6".into());
        c.update(|st| {
            st.settings.task_routing = true;
            st.claude_limits = vec![("five_hour".into(), 100.0, Some(later))];
        });
        let err = run(&c, &spent_lead, "return leo.delegate({task: T, tier: 'small', pack: false})").unwrap_err();
        assert!(err.contains("could be verified"), "{err}");
        assert_eq!(c.lock().threads.len(), 1);
    }

    #[test]
    fn leo_exposes_the_code_index() {
        let (c, _dir) = core();
        let repo = repo(&[("src/lib.rs", "pub fn build_index() {}\nfn caller() { build_index(); }\n")]);
        let lead = lead_in(&c, &repo);
        assert_eq!(run(&c, &lead, "return leo.outline('src/lib.rs').map(s => s.kind + ' ' + s.name + '@' + s.line).join()").unwrap(), "fn build_index@1,fn caller@2");
        assert_eq!(run(&c, &lead, "return leo.symbols('build', 5)[0].path").unwrap(), "src/lib.rs");
        assert_eq!(run(&c, &lead, "return leo.refs('build_index')[0].line").unwrap(), "2");
        assert!(run(&c, &lead, "return leo.map(800)").unwrap().len() <= 820);
        assert!(run(&c, &lead, "try { leo.outline('../x') } catch (e) { return e.message }").unwrap().contains("relative path"));
        assert!(tool_definition(&Settings::default(), false)["description"].as_str().unwrap().contains("outline(path: string)"));
    }

    #[test]
    fn pack_is_built_from_the_index_and_capped() {
        let big: String = (0..80).map(|i| format!("pub fn build_index_{i}() {{}}\n")).collect();
        let files: Vec<(String, String)> = (0..12).map(|i| (format!("src/m{i}.rs"), big.clone())).collect();
        let mut all: Vec<(&str, &str)> = files.iter().map(|f| (f.0.as_str(), f.1.as_str())).collect();
        all.push(("src/lib.rs", "pub fn build_index() {}\n"));
        let repo = repo(&all);
        let root = repo.0.to_str().unwrap();
        std::fs::write(repo.0.join("src/lib.rs"), "pub fn build_index() { 1; }\n").unwrap();
        let found = graph::relevant(root, TASK, 8);
        assert_eq!(found[0].0, "src/lib.rs", "the literal path ranks first");
        let pack = context_pack(root, TASK, &found, &diff_stat(root, &[]), "");
        assert!(pack.contains("- src/lib.rs (fn build_index)") && pack.contains("Uncommitted changes:") && pack.contains("src/lib.rs |"), "{pack}");
        assert!(pack.contains("Existing helpers (reuse or extend before adding new ones):\nfn build_index_") && pack.contains("— used in 11 files"), "{pack}");
        assert!(pack.len() <= PACK_CAP);
        assert!(pack.matches("\n  ").count() <= 3 * 20, "each outline is trimmed");
        assert!(context_pack(root, TASK, &found, "x".repeat(10_000).as_str(), "").len() <= PACK_CAP);
    }

    #[test]
    fn first_message_carries_the_pack_for_both_providers() {
        let (c, _dir) = core();
        c.update(|st| st.settings.task_routing = true);
        let repo = repo(&[("src/lib.rs", "pub fn build_index() {}\n")]);
        for provider in [Provider::Claude, Provider::Codex] {
            let lead = lead_in(&c, &repo);
            let started = Arc::new(Mutex::new(None));
            let captured = started.clone();
            let code = format!("return leo.delegate({{task: '{TASK}', provider: '{}', pack: true}})", provider.name());
            let id = run_with(&c, &lead, &code, RUN_LIMIT, move |_, id, start| {
                *captured.lock().unwrap() = Some((id.to_string(), start));
            })
            .unwrap();
            let (worker, (picked, _, prompt, _)) = started.lock().unwrap().take().unwrap();
            assert_eq!((worker.as_str(), picked), (id.as_str(), provider));
            assert!(prompt.starts_with("Hints from leo") && prompt.contains("src/lib.rs") && prompt.ends_with(TASK), "{prompt}");
            assert!(["leo.symbols", "leo.refs", "leo.outline", "leo.similar"].iter().all(|call| prompt.contains(call)), "{prompt}");
            assert!(prompt.contains("Report confidence as `confidence: N`") && !prompt.contains("Your acceptance check"), "{prompt}");
            let st = c.lock();
            assert_eq!(st.thread(&id).unwrap().items.last().unwrap().text, TASK);
        }
        assert_eq!(pack_note(""), None);
    }

    #[test]
    fn a_read_only_lead_delegates_only_scouts() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        c.edit(&lead, |t| t.scout = true);
        let id = run_with(&c, &lead, &format!("return leo.delegate({{task: '{TASK}', pack: false}})"), RUN_LIMIT, |_, _, _| {}).unwrap();
        assert!(c.lock().thread(&id).unwrap().scout);
    }

    #[test]
    fn a_profile_shapes_the_worker_and_explicit_options_win() {
        let (c, _dir) = core();
        c.update(|st| st.settings.task_routing = true);
        let lead = parent(&c, 0);
        let reviewer = Profile {
            name: "reviewer".into(),
            provider: Some(Provider::Codex),
            model: Some("gpt-x".into()),
            effort: Some("high".into()),
            instructions: " Review only. ".into(),
            scout: true,
        };
        c.update(|st| st.settings.profiles = vec![reviewer.clone()]);
        let go = |opts: &str| {
            let started = Arc::new(Mutex::new(None));
            let captured = started.clone();
            let code = format!("return leo.delegate({{task: '{TASK}', pack: false, {opts}}})");
            let id = run_with(&c, &lead, &code, RUN_LIMIT, move |_, _, start| *captured.lock().unwrap() = Some(start)).unwrap();
            let (provider, _, prompt, _) = started.lock().unwrap().take().unwrap();
            let st = c.lock();
            let t = st.thread(&id).unwrap();
            (provider, t.model.clone(), t.effort.clone(), t.scout, prompt)
        };
        let (provider, model, effort, scout, prompt) = go("profile: 'reviewer'");
        assert_eq!((provider, model.as_str(), effort.as_deref(), scout), (Provider::Codex, "gpt-x", Some("high"), true));
        assert!(prompt.starts_with("Review only.\n\n") && prompt.ends_with(TASK), "{prompt}");
        let (provider, model, _, scout, prompt) = go("profile: 'reviewer', provider: 'claude', scout: false");
        assert_eq!((provider, scout), (Provider::Claude, false));
        assert_ne!(model, "gpt-x", "a Codex model never lands on Claude");
        assert!(prompt.starts_with("Review only."), "instructions still apply");
        assert_eq!(apply_profile(Some(&reviewer), None, None), (Some(Provider::Codex), true));
        assert_eq!(apply_profile(Some(&reviewer), Some(Provider::Claude), Some(false)), (Some(Provider::Claude), false));
        assert_eq!(apply_profile(None, None, None), (None, false));
        let err = run(&c, &lead, "return leo.delegate({task: T, profile: 'nope'})").unwrap_err();
        assert!(err.contains("unknown profile \"nope\"") && err.contains("reviewer"), "{err}");
    }

    #[test]
    fn delegation_creates_and_reuses_an_isolated_worker_with_status_metadata() {
        let (c, dir) = core();
        c.update(|st| st.settings.task_routing = true);
        let repo = repo(&[("src/lib.rs", "pub fn build_index() {}\n")]);
        let lead = lead_in(&c, &repo);
        assert!(c.mcp.set(Endpoint { port: 0, tokens: Mutex::default(), coordination: Arc::default(), dir: dir.0.join("mcp") }).is_ok());
        let code = format!("return leo.delegate({{task: '{TASK}', tier: 'small', key: 'test', isolate: true, pack: true}})");
        let launches = Arc::new(Mutex::new(0));
        let dispatch = || {
            let launches = launches.clone();
            move |_: &Arc<Core>, _: &str, _: TurnStart| *launches.lock().unwrap() += 1
        };
        let id = run_with(&c, &lead, &code, RUN_LIMIT, dispatch()).unwrap();
        assert_eq!(run_with(&c, &lead, &code, RUN_LIMIT, dispatch()).unwrap(), id);
        assert_eq!(*launches.lock().unwrap(), 1);
        let out: Value = serde_json::from_str(&run(&c, &lead, &format!("return leo.status('{id}')")).unwrap()).unwrap();
        assert_eq!(out["status"], "running");
        assert_eq!(out["tier_source"], "explicit");
        assert_eq!(out["pack_files"], json!(["src/lib.rs"]));
        assert!(out["branch"].as_str().unwrap().starts_with("leo/"));
        let st = c.lock();
        let child = st.thread(&id).unwrap();
        assert_eq!(child.parent.as_deref(), Some(lead.as_str()));
        assert!(std::path::Path::new(child.cwd.as_ref().unwrap()).join("src/lib.rs").is_file());
    }

    #[test]
    fn a_shared_worker_of_a_worktree_lead_works_in_the_leads_worktree() {
        let (c, dir) = core();
        let repo = repo(&[("src/lib.rs", "pub fn build_index() {}\n")]);
        let lead = lead_in(&c, &repo);
        let (tree, _) = crate::git::add_worktree(repo.0.to_str().unwrap(), "fox-1", "leo/").unwrap();
        c.edit(&lead, |t| t.cwd = Some(tree.clone()));
        assert!(c.mcp.set(Endpoint { port: 0, tokens: Mutex::default(), coordination: Arc::default(), dir: dir.0.join("mcp") }).is_ok());
        let code = format!("return leo.delegate({{task: '{TASK}'}})");
        let id = run_with(&c, &lead, &code, RUN_LIMIT, |_: &Arc<Core>, _: &str, _: TurnStart| {}).unwrap();
        assert_eq!(c.lock().thread(&id).unwrap().cwd.as_deref(), Some(tree.as_str()));
        assert_eq!(run(&c, &lead, &format!("return leo.status('{id}').branch === undefined")).unwrap(), "true");
    }

    #[test]
    fn checkout_hook_does_not_hold_the_global_delegation_lock() {
        use std::os::unix::fs::PermissionsExt;

        let (c, _dir) = core();
        let repo = repo(&[("src/lib.rs", "pub fn build_index() {}\n")]);
        let hooks = repo.0.join(".git/hooks");
        assert!(std::process::Command::new("git").args(["config", "core.hooksPath"]).arg(&hooks).current_dir(&repo.0).status().unwrap().success());
        let hook = hooks.join("post-checkout");
        std::fs::create_dir_all(&hooks).unwrap();
        let ready = repo.0.join(".git/delegate-ready");
        let release = repo.0.join(".git/delegate-release");
        std::fs::write(
            &hook,
            "#!/bin/sh\ncd ../../.. || exit 1\ntouch .git/delegate-ready\ni=0\nwhile [ ! -f .git/delegate-release ] && [ \"$i\" -lt 100 ]; do\n  sleep 0.05\n  i=$((i + 1))\ndone\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700)).unwrap();
        let lead = lead_in(&c, &repo);
        let coordination = Coordination::default();
        std::thread::scope(|scope| {
            let isolated = scope.spawn(|| delegate(&c, &coordination, &lead, TASK, None, None, None, true, false, false, None, None, Instant::now() + RUN_LIMIT));
            let deadline = Instant::now() + Duration::from_secs(5);
            while !ready.exists() {
                assert!(Instant::now() < deadline, "checkout hook did not start");
                std::thread::sleep(Duration::from_millis(10));
            }
            let unlocked = coordination.keys.try_lock().is_ok();
            std::fs::write(&release, []).unwrap();
            assert!(unlocked, "the post-checkout hook ran under the delegation lock");
            assert!(isolated.join().unwrap().unwrap().2.is_some());
        });
    }

    #[test]
    fn sandbox_limits_memory_execution_time_and_print_output() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let alloc = run(&c, &lead, "return Array.from({length: 80}, () => new ArrayBuffer(1048576)).length").unwrap_err();
        assert!(alloc.contains("out of memory"), "{alloc}");
        let timeout = run_with(
            &c,
            &lead,
            "const until = Date.now() + 1000; while (Date.now() < until) {} return 'finished';",
            Duration::from_millis(100),
            |_, _, _| {},
        )
        .unwrap_err();
        assert!(timeout.contains("interrupted"), "{timeout}");
        let printed = run(&c, &lead, "for (let i = 0; i < 100; i++) print('é'.repeat(1000)); return 'tail'").unwrap();
        assert!(printed.starts_with('é') && printed.len() <= RETURN_CAP && printed.contains("truncated"));
        let logs = Mutex::new(vec![]);
        push_log(&logs, RETURN_CAP, &"x".repeat(RETURN_CAP * 2));
        push_log(&logs, RETURN_CAP, "more");
        assert_eq!(logs.lock().unwrap().iter().map(String::len).collect::<Vec<_>>(), [RETURN_CAP + 4]);
    }

    #[test]
    fn overlap_needs_a_literal_file_or_the_top_ranked_one() {
        let found = |names: &[&str]| -> Found { names.iter().map(|n| (n.to_string(), 1.0, vec![])).collect() };
        let others = vec![("fox".to_string(), vec!["src/a.rs".to_string(), "src/hub.rs".to_string()])];
        let named = |t: &str| t.split_whitespace().filter(|w| w.contains('/')).map(String::from).collect::<Vec<_>>();
        let hit = predict_overlap(&named("edit src/a.rs to log"), &found(&["src/top.rs", "src/a.rs"]), &others);
        assert_eq!(hit, vec![json!({"path": "src/a.rs", "with": "fox"})], "literal file");
        assert_eq!(predict_overlap(&[], &found(&["src/a.rs", "src/b.rs"]), &others).len(), 1, "top-ranked file");
        assert!(predict_overlap(&[], &found(&["src/top.rs", "src/hub.rs"]), &others).is_empty(), "hub-only match");
        assert!(predict_overlap(&named("edit src/a.rs"), &found(&["src/a.rs"]), &[]).is_empty());
    }

    #[test]
    fn leo_goal_reads_the_threads_and_its_workers_goals() {
        let (c, _dir) = core();
        let repo = repo(&[("a.rs", "fn one() {}\n")]);
        let lead = lead_in(&c, &repo);
        let w = worker_of(&c, &lead, &[]);
        let other = lead_in(&c, &repo);
        assert_eq!(run(&c, &lead, "return leo.goal()").unwrap(), "null");
        let goal = Goal { cmd: "bench".into(), max: false, target: Some(350.0), objective: "go faster".into(), history: vec![412.0], fails: 1 };
        c.edit(&lead, |t| t.harness.goal = Some(goal.clone()));
        c.edit(&w, |t| t.harness.goal = Some(Goal { cmd: "w".into(), ..goal.clone() }));
        c.edit(&other, |t| t.harness.goal = Some(goal));
        let own: Value = serde_json::from_str(&run(&c, &lead, "return leo.goal()").unwrap()).unwrap();
        assert_eq!(own, json!({"cmd": "bench", "max": false, "target": 350, "objective": "go faster", "history": [412]}), "JS hands whole numbers back as integers");
        assert_eq!(run(&c, &lead, &format!("return leo.goal('{w}').cmd")).unwrap(), "w");
        assert!(run(&c, &lead, &format!("try {{ leo.goal('{other}') }} catch (e) {{ return e.message }}")).unwrap().contains("not one of your workers"));
        assert!(tool_definition(&Settings::default(), false)["description"].as_str().unwrap().contains("goal(id?: string)"));
    }

    #[test]
    fn low_first_confidence_adds_verify_to_the_suggestion() {
        let mut r = json!({"confidence": [40, 90], "suggestion": "add an acceptance check"});
        add_suggestion(&mut r, "verify");
        assert_eq!(r["suggestion"], "add an acceptance check; verify");
        let mut bare = json!({});
        add_suggestion(&mut bare, "verify");
        assert_eq!(bare["suggestion"], "verify");
    }

    #[test]
    fn digest_and_dispatch_fields_appear_only_for_finished_workers() {
        let (c, dir) = core();
        let repo = repo(&[("a.rs", "fn one() {}\n"), ("b.rs", "fn two() {}\n")]);
        std::fs::write(repo.0.join("a.rs"), "fn one() { 1; }\n").unwrap();
        let coordination = Arc::<Coordination>::default();
        assert!(c.mcp.set(Endpoint { port: 0, tokens: Mutex::default(), coordination: coordination.clone(), dir: dir.0.join("mcp") }).is_ok());
        let lead = lead_in(&c, &repo);
        let w = worker_of(&c, &lead, &["a.rs"]);
        c.edit(&w, |t| t.status = Status::Running);
        coordination.meta.lock().unwrap().insert(w.clone(), json!({"pack_files": ["a.rs"], "tier_source": "suggested"}));
        let status = |id: &str| -> Value { serde_json::from_str(&run(&c, &lead, &format!("return leo.status('{id}')")).unwrap()).unwrap() };
        let running = status(&w);
        assert!(running.get("diff_stat").is_none());
        assert_eq!((&running["pack_files"], &running["tier_source"]), (&json!(["a.rs"]), &json!("suggested")));
        c.turn_done(&w, Some("done".into()));
        let done = status(&w);
        assert!(done["diff_stat"].as_str().unwrap().contains("a.rs |"), "{done}");
        std::fs::write(repo.0.join("a.rs"), "fn one() { 2; 3; }\n").unwrap();
        assert_eq!(status(&w)["diff_stat"], done["diff_stat"], "cached per worker and turn");
        assert_eq!(coordination.digests.lock().unwrap().len(), 1);
        assert_eq!(diff_stat(repo.0.to_str().unwrap(), &["b.rs".to_string()]), "", "untouched path has no diff");
        let idle = worker_of(&c, &lead, &[]);
        c.turn_done(&idle, None);
        assert!(status(&idle).get("diff_stat").is_none(), "no touched paths, no digest");
    }

    #[test]
    fn tier_rules_and_explicit_tier() {
        for (task, tier) in [
            ("Rename foo to bar in src/a.rs and update its callers", "small"),
            ("Count the TODO comments in src/a.rs", "small"),
            ("Fix the typo in README.md", "small"),
            ("Format src/a.rs with rustfmt", "small"),
            ("Rename the helper everywhere it is used", "medium"),
            ("Rename e.g. the helper everywhere", "medium"),
            ("Add a retry loop to src/net.rs", "medium"),
            ("Trace the call path from the UI to the store", "medium"),
            ("Debug the flaky failure in src/a.rs", "large"),
            ("Find the unknown cause of the crash on start", "large"),
            ("Fix the race in the scheduler", "large"),
            ("Security review of the login flow", "large"),
            ("Design the new cache layer", "large"),
            ("Debug then rename the helper in src/a.rs", "large"),
            ("Add a word count to the status bar in src/ui/composer.rs", "medium"),
            ("Implement a date format setting in src/ui/settings.rs", "medium"),
            ("Show the line count beside each file in src/ui/changes.rs", "medium"),
            ("Audit src/remote.rs for an authentication bypass", "large"),
            ("Audit the store for intermittent deadlocks", "large"),
            ("Rename the security helper in src/a.rs", "small"),
            ("Change the colour of the design token preview in src/theme.rs", "medium"),
            ("Design a new color system in src/theme.rs", "large"),
            ("Fix the security hole in the colour parser in src/theme.rs", "large"),
            ("Run the tests and report failures", "small"),
            ("Run the tests and fix the failures", "medium"),
            ("Find all call sites of prepare_send", "small"),
            ("Find all call sites of prepare_send and remove them", "medium"),
            ("Rename the helper and fix the security bug in src/auth.rs", "large"),
            ("Rename the helper and fix the bug in src/auth.rs", "medium"),
            ("Fix the typo and the bug in src/a.rs", "medium"),
            ("Rename the helper and fix the security typo in src/auth.rs", "large"),
        ] {
            assert_eq!(pick_tier(None, task), (tier.to_string(), "suggested"), "{task}");
        }
        assert_eq!(pick_tier(Some("large"), "Rename foo in src/a.rs"), ("large".to_string(), "explicit"));
        assert_eq!(pick_tier(Some("huge"), "x"), ("huge".to_string(), "explicit"), "validation stays in route");
    }

    #[test]
    fn a_retry_of_a_failed_task_runs_one_tier_up() {
        let retry = format!("Retry: {TASK} Then fix the failure.");
        assert_eq!(word_overlap(&retry, TASK), 1.0);
        assert_eq!(word_overlap("Write a changelog entry for the release notes and publish the package", TASK), 0.0);
        let prior = |tier: &str| vec![(tier.to_string(), TASK.to_string())];
        assert_eq!(escalate("medium", &retry, &prior("medium")), Some("large"));
        assert_eq!(escalate("small", &retry, &prior("small")), Some("medium"));
        assert_eq!(escalate("medium", &retry, &prior("large")), Some("large"), "large is the ceiling");
        assert_eq!(escalate("medium", &retry, &prior("small")), None, "never below what the task text suggests");
        assert_eq!(escalate("medium", "Write a changelog entry for the release notes and publish the package", &prior("medium")), None);
        assert_eq!(escalate("medium", &retry, &[]), None);
    }

    #[test]
    fn only_spiked_or_non_transient_failures_count_as_prior_workers() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let worker = |tier: &str, status: Status, notice: &str, spiked: bool| {
            let w = worker_of(&c, &lead, &[]);
            let (tier, notice) = (tier.to_string(), notice.to_string());
            c.edit(&w, |t| {
                t.tier = Some(tier);
                t.status = status;
                t.harness.task = TASK.into();
                t.harness.spiked = spiked;
                if !notice.is_empty() {
                    t.items.push(Item::new(Kind::Notice, notice));
                }
            });
        };
        worker("small", Status::Failed, "API Error: 400 invalid request", false);
        worker("medium", Status::Failed, "API Error: 529 overloaded", false);
        worker("medium", Status::Idle, "", false);
        worker("large", Status::Running, "", true);
        worker("medium", Status::Idle, "", true);
        let prior = prior_workers(&c.lock(), &lead);
        let mut tiers: Vec<_> = prior.iter().map(|(tier, task)| (tier.as_str(), task.as_str())).collect();
        tiers.sort();
        assert_eq!(tiers, [("medium", TASK), ("small", TASK)], "a failed 400 and a spiked finish, not an overload, a clean finish or a running worker");
    }

    #[test]
    fn the_acceptance_lint_reads_check_and_acceptance_lines() {
        assert_eq!(check_line("Fix it.\nAcceptance: cargo test passes"), Some("Acceptance: cargo test passes"));
        assert_eq!(check_line("Fix it.\n  - check: the build is green"), Some("check: the build is green"));
        assert_eq!(check_line("- ACCEPTANCE: ok"), Some("ACCEPTANCE: ok"));
        assert_eq!(check_line("List the tests. Acceptance: one line each.\nBe brief."), Some("Acceptance: one line each."));
        for task in ["Please check: nothing", "Checkpoint: x", "acceptance criteria are vague", "éé: x", ""] {
            assert_eq!(check_line(task), None, "{task}");
        }
        let both = worker_note(Some("Check: x"), false).unwrap();
        assert!(both.starts_with("Your acceptance check: Check: x\n") && both.contains("`confidence: N` (0-100)"));
        assert!(!worker_note(Some("Check: x"), true).unwrap().contains("confidence"));
        assert_eq!(worker_note(None, true), None);
    }

    #[test]
    fn workers_stay_at_or_below_the_lead_model() {
        use Provider::*;
        assert_eq!(lead_rank(Claude, "claude-sonnet-5-6"), Some(1));
        assert_eq!(lead_rank(Claude, "claude-opus-5-6[1m]"), Some(2));
        assert_eq!((lead_rank(Claude, "claude-fable-5-2"), lead_rank(Claude, "haiku")), (Some(3), Some(0)));
        assert_eq!((lead_rank(Claude, "default"), lead_rank(Codex, "default")), (None, None));
        assert_eq!(lead_rank(Codex, "astra-1"), Some(2));
        let sonnet = Some(1);
        assert_eq!(cap_tier("large", sonnet, false), Some("medium"), "a Sonnet lead gets no Opus worker");
        assert_eq!(cap_tier("large", sonnet, true), None, "a read-only scout may advise one tier up");
        assert_eq!(cap_tier("medium", sonnet, false), None);
        assert_eq!(cap_tier("large", Some(0), true), Some("medium"));
        assert_eq!(cap_tier("large", None, false), None, "unknown lead model: no cap");
    }

    #[test]
    fn worker_profiles_respect_the_lead_and_share_one_advisor_slot() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        c.edit(&lead, |t| t.model = "claude-sonnet-5-6".into());
        c.update(|st| {
            st.settings.task_routing = true;
            st.settings.profiles = [("opus", "claude-opus-5-6"), ("fable", "claude-fable-5-2")]
                .into_iter()
                .map(|(name, model)| Profile { name: name.into(), model: Some(model.into()), ..Profile::default() })
                .collect();
        });
        let model = |profile: &str, scout: bool| {
            let code = format!("return leo.delegate({{task: '{TASK}', tier: 'medium', pack: false, profile: '{profile}', scout: {scout}}})");
            let id = run_with(&c, &lead, &code, RUN_LIMIT, |_, _, _| {}).unwrap();
            c.lock().thread(&id).unwrap().model.clone()
        };
        assert_eq!(model("opus", false), "claude-sonnet-5-6");
        assert_eq!(model("fable", true), "claude-sonnet-5-6");
        assert_eq!(model("opus", true), "claude-opus-5-6");
        assert_eq!(model("opus", true), "claude-sonnet-5-6");
    }

    #[test]
    fn send_reaches_only_your_own_workers() {
        let (c, _dir) = core();
        let (lead, other) = (parent(&c, 0), parent(&c, 0));
        let (mine, theirs) = (worker_of(&c, &lead, &[]), worker_of(&c, &other, &[]));
        c.update(|st| st.settings.codex.enabled = false);
        let refused = format!("try {{ leo.send('{theirs}', 'hi') }} catch (e) {{ return e.message }}");
        assert!(run(&c, &lead, &refused).unwrap().contains("not one of your workers"));
        assert!(run(&c, &lead, "try { leo.send('gone', 'hi') } catch (e) { return e.message }").unwrap().contains("not one of your workers"));
        assert_eq!(run(&c, &lead, &format!("leo.send('{mine}', 'also check b.rs')")).unwrap(), "undefined: the script returned nothing. Use `return` or print() to see a value.");
        assert_eq!(c.lock().thread(&mine).unwrap().items[0].text, "Codex is turned off in Settings", "an idle worker takes a normal send");
        assert!(c.lock().thread(&theirs).unwrap().items.is_empty());
    }

    #[test]
    fn claude_config_holds_leo() {
        let leo = json!({"type": "http"});
        assert_eq!(claude_mcp_json(leo.clone())["mcpServers"], json!({"leo": leo}));
    }

    #[test]
    fn lead_config_file_gets_a_fresh_token_per_spawn() {
        let (c, _dir) = core();
        let dir = TestDir::new();
        start(&c, dir.0.clone()).unwrap();
        let text = || std::fs::read_to_string(c.mcp.get().unwrap().claude_config_file("w", &[]).unwrap()).unwrap();
        let lead: Value = serde_json::from_str(&text()).unwrap();
        assert_eq!(lead["mcpServers"]["leo"]["timeout"], json!(1_800_000));
        let first = lead["mcpServers"]["leo"]["headers"]["Authorization"].as_str().unwrap().to_string();
        assert!(first.starts_with("Bearer "));
        let again: Value = serde_json::from_str(&text()).unwrap();
        let second = again["mcpServers"]["leo"]["headers"]["Authorization"].as_str().unwrap();
        let endpoint = c.mcp.get().unwrap();
        assert!(first != second && endpoint.thread_for(Some(&first)).is_none(), "a respawn must retire the earlier token");
        assert_eq!(endpoint.thread_for(Some(second)).as_deref(), Some("w"));
    }

    #[test]
    fn routing_table() {
        use Provider::{Claude, Codex};
        for (tier, provider, resolved, expected) in [
            ("small", None, "cheap-id", (Codex, "cheap-id", "high")),
            (DEFAULT_TIER, None, "mid-id", (Claude, "claude-sonnet-5-6", "medium")),
            ("large", None, "top-id", (Claude, "claude-opus-5-6", "high")),
            ("small", Some(Claude), "cheap-id", (Claude, "claude-haiku-5-5", "medium")),
            ("medium", Some(Claude), "mid-id", (Claude, "claude-sonnet-5-6", "medium")),
            ("large", Some(Claude), "top-id", (Claude, "claude-opus-5-6", "high")),
            ("small", Some(Codex), "cheap-id", (Codex, "cheap-id", "high")),
            ("medium", Some(Codex), "mid-id", (Codex, "mid-id", "medium")),
            ("large", Some(Codex), "top-id", (Codex, "top-id", "high")),
            ("small", None, "default", (Codex, "default", "low")),
        ] {
            assert_eq!(route(tier, provider, resolved).unwrap(), expected);
        }
        assert!(route("huge", None, "default").is_err());
    }

    #[test]
    fn code_mode_workers_follow_the_lead_even_with_an_override() {
        let (c, _dir) = core();
        for (provider, other) in [(Provider::Claude, Provider::Codex), (Provider::Codex, Provider::Claude)] {
            let lead = parent(&c, 0);
            c.edit(&lead, |t| {
                t.provider = provider;
                t.model = "selected".into();
                t.effort = Some("high".into());
            });
            for _ in 0..5 {
                let code = format!("return leo.delegate({{task: '{TASK}', provider: '{}', tier: 'small', pack: false}})", other.name());
                let id = run_with(&c, &lead, &code, RUN_LIMIT, |_, _, _| {}).unwrap();
                let st = c.lock();
                let worker = st.thread(&id).unwrap();
                assert!(worker.tier.is_none());
                assert_eq!((worker.provider, worker.model.as_str(), worker.effort.as_deref()), (provider, "selected", Some("high")));
            }
        }
    }

    #[test]
    fn routing_respects_disabled_providers() {
        use Provider::{Claude, Codex};
        let (c, _dir) = core();
        c.update(|st| st.codex_limits = Some(Limits { used_percent: 100.0, ..Limits::default() }));
        for (disabled, enabled) in [(Codex, Claude), (Claude, Codex)] {
            c.update(|st| {
                st.settings.claude.enabled = enabled == Claude;
                st.settings.codex.enabled = enabled == Codex;
            });
            let list = handle(&c, "", &json!({"id": 1, "method": "tools/list"})).unwrap();
            let description = list["result"]["tools"][0]["description"].as_str().unwrap().to_ascii_lowercase();
            assert!(description.contains(enabled.name()) && !description.contains(disabled.name()));
            for tier in ["small", "medium", "large"] {
                let (provider, model, effort, notice) = worker_route(&c, tier, None, false).unwrap();
                assert_eq!((provider, model.as_str(), effort), route(tier, Some(enabled), "default").unwrap());
                assert!(notice.is_none());
                let (provider, model, effort, notice) = worker_route(&c, tier, Some(disabled), false).unwrap();
                assert_eq!((provider, model.as_str(), effort), route(tier, Some(enabled), "default").unwrap());
                assert_eq!(notice.unwrap(), format!("{} is disabled. Routed this worker to {}.", disabled.name(), enabled.name()));
            }
        }
    }

    #[test]
    fn codex_picks_use_persisted_model_ids_before_startup() {
        let (c, _dir) = core();
        c.update(|st| {
            st.codex_models = ["unrelated", "cached-terra", "cached-luna", "cached-sol", "cached-astra"]
                .into_iter()
                .map(|id| (id.into(), "Display name".into()))
                .collect();
        });
        for (tier, model, effort) in
            [("small", "cached-terra", "high"), ("medium", "cached-sol", "medium"), ("large", "cached-astra", "high")]
        {
            let (provider, picked, actual_effort, _) = worker_route(&c, tier, Some(Provider::Codex), false).unwrap();
            assert_eq!((provider, picked.as_str(), actual_effort), (Provider::Codex, model, effort));
        }
        assert!(c.codex.lock().unwrap().is_none());
    }

    #[test]
    fn code_mode_description_tracks_available_tools() {
        let description = |worker, computer_use| {
            let settings = Settings { computer_use, ..Settings::default() };
            tool_definition(&settings, worker)["description"].as_str().unwrap().to_owned()
        };
        for worker in [false, true] {
            let base = description(worker, false);
            assert!(!base.contains("computer:"));
            assert!(!base.contains("{WORKER_") && !base.contains("{COMPUTER}"));
            assert!(description(worker, true).contains("computer:"));
            assert!(base.contains("usage()") && base.contains("outline("));
            let settings = Settings { agent_context: false, ..Settings::default() };
            let disabled = tool_definition(&settings, worker);
            assert_eq!(disabled["_meta"]["anthropic/alwaysLoad"], !worker);
            let lean = disabled["description"].as_str().unwrap();
            assert!(lean.contains("usage()") && !lean.contains("collapse(") && !lean.contains("events(") && !lean.contains("get(tag"));
            assert!(base.contains("collapse(") && lean.len() < base.len());
            assert!(base.len() <= if worker { 2800 } else { 7500 }, "{} bytes", base.len());
            assert_eq!(base.contains("status(id:"), !worker);
            assert_eq!(base.contains("type Result ="), !worker);
        }
    }

    #[test]
    fn protocol_basics() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let init = handle(&c, &t, &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25"}}))
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
        assert!(handle(&c, &t, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
        let list = handle(&c, &t, &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
        assert_eq!(list["result"]["tools"][0]["name"], "leo_run");
        let description = list["result"]["tools"][0]["description"].as_str().unwrap();
        assert!(description.contains("Workers inherit") && !description.contains("tier?:") && !description.contains("provider?:"));
        let bad = handle(&c, &t, &json!({"jsonrpc": "2.0", "id": 3, "method": "nope"})).unwrap();
        assert_eq!(bad["error"]["code"], -32601);
    }

    #[test]
    fn code_mode_returns_value_and_prints() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        assert_eq!(run(&c, &t, "print('hi', {a:1}); return [1,2,3].map(x => x * 2).join(',')").unwrap(), "hi {\"a\":1}\n2,4,6");
        assert_eq!(run(&c, &t, "return {ok: true}").unwrap(), "{\"ok\":true}");
        let e = run(&c, &t, "throw new Error('boom')").unwrap_err();
        assert!(e.contains("boom"), "{e}");
        let big = run(&c, &t, "return 'x'.repeat(10000)").unwrap();
        assert!(big.len() <= RETURN_CAP && big.contains("truncated"));
    }

    #[test]
    fn code_mode_runs_async_code_and_shows_a_value_once() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let shown = |code: &str| run(&c, &t, code).unwrap();
        assert_eq!(shown("return await Promise.all([1, 2].map(async n => n + 1))"), "[2,3]");
        assert_eq!(shown("async function main() { await null; print('later') } main()"), "later");
        assert_eq!(shown("const r = {a: 1}; console.log(JSON.stringify(r, null, 2)); return r"), "{\n  \"a\": 1\n}");
        assert_eq!(shown("print(1); print(2); return 1"), "1\n2\n1");
        assert_eq!(shown("try { null.x } catch (e) { print(e) }"), "TypeError: cannot read property 'x' of null");
        assert!(shown("leo.memory.stats()").starts_with("undefined: the script returned nothing"));
        assert!(run(&c, &t, "await null; throw new Error('boom')").unwrap_err().contains("boom"));
        assert!(run(&c, &t, "await new Promise(() => {})").unwrap_err().contains("never settles"));
        let late = run_with(&c, &t, "await null; while (true) {}", Duration::from_millis(100), |_, _, _| {}).unwrap_err();
        assert!(late.contains("interrupted") && late.contains("wait in later calls"), "{late}");
    }

    #[test]
    fn a_wrong_call_says_what_to_call_instead() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        for (code, hint) in [
            ("leo.repoMap()", "leo.repoMap does not exist; leo has context,"),
            ("leo.memory.save('k', 'v')", "leo.memory.save does not exist; leo.memory has put, get"),
            ("leo.outline({path: 'a.rs'})", "path must be a string"),
            ("leo.symbols()", "query must be a string"),
            ("leo.refs(['a'])", "name must be a string"),
            ("leo.delegate('')", "task is empty: call leo.delegate({ task:"),
            ("leo.delegate({task: T, provider: 'gemini'})", "use one of: claude, codex"),
            ("leo.delegate({task: T, profile: 'small'})", "none are defined, so leave profile out"),
            ("leo.wait(['a', 'b'])", "leo.waitAll a list"),
            ("leo.wait('a')", "not one of your workers; you have none"),
        ] {
            let why = run(&c, &t, code).unwrap_err();
            assert!(why.contains(hint), "{code}: {why}");
        }
        let kept = run(&c, &t, "leo.memory.put('ports', {web: 3000}); return leo.memory.get('ports').value").unwrap();
        assert_eq!(kept, r#"{"web":3000}"#);
        let call = |arguments: Value| handle(&c, &t, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "leo_run", "arguments": arguments}})).unwrap()["result"].clone();
        let empty = call(json!({"script": "return 1"}));
        assert!(empty["isError"] == true && empty["content"][0]["text"].as_str().unwrap().starts_with("leo_run needs code"), "{empty}");
        assert_eq!(call(json!({"code": "return 1"}))["content"][0]["text"], "1");
    }

    #[test]
    fn a_script_that_fails_or_returns_nothing_names_the_workers_it_started() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let newest = || c.lock().children(&t).last().unwrap().id.clone();
        let why = run_briefly(&c, &t, "leo.delegate(T); throw new Error('boom')").unwrap_err();
        assert!(why.contains("boom") && why.contains(&newest()) && why.contains("do not start them again"), "{why}");
        let silent = run_briefly(&c, &t, "leo.delegate({task: T})").unwrap();
        assert!(silent.contains(&newest()), "{silent}");
        assert_eq!(run_briefly(&c, &t, "return leo.delegate({task: T})").unwrap(), newest());
        let lost = run_briefly(&c, &t, "return leo.status('gone')").unwrap_err();
        assert!(lost.contains(&newest()), "{lost}");
    }

    #[test]
    fn read_only_workers_on_one_file_are_not_told_to_isolate() {
        let (c, _dir) = core();
        let repo = repo(&[("a.rs", "fn one() {}\n")]);
        let advice = |scout: bool| {
            let lead = lead_in(&c, &repo);
            let code = format!("return [1, 2].map(n => leo.delegate({{task: 'List each function in a.rs with its line number. Acceptance: one line for each function. ' + n, scout: {scout}}})).map(id => leo.status(id).suggestion ?? null)");
            run_briefly(&c, &lead, &code).unwrap()
        };
        assert!(advice(true).ends_with("[null,null]"));
        assert!(advice(false).ends_with(r#"[null,"isolate: true"]"#));
    }

    #[test]
    fn a_map_longer_than_the_usual_cap_arrives_whole() {
        let (c, _dir) = core();
        let files: Vec<_> = (0..400).map(|n| (format!("handlers/request_number_{n}.rs"), format!("fn handle_request_number_{n}() {{}}\n"))).collect();
        let repo = repo(&files.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect::<Vec<_>>());
        let lead = lead_in(&c, &repo);
        for code in ["return leo.map(9000)", "print(leo.map(9000))"] {
            let map = run(&c, &lead, code).unwrap();
            assert!(map.len() > 8000 && map.ends_with("more files"), "{code}: {} bytes", map.len());
        }
    }

    #[test]
    fn a_captains_home_page_is_not_offered_the_worker_calls_it_cannot_make() {
        let (c, _dir) = core();
        let home = c.new_captain("", Provider::Claude, "default", None, Captain { name: "Pinch".into(), ..Default::default() });
        let listed = |id: &str| handle(&c, id, &json!({"id": 1, "method": "tools/list"})).unwrap()["result"]["tools"][0].clone();
        let (page, lead) = (listed(&home), listed(&parent(&c, 0)));
        let (page_api, lead_api) = (page["description"].as_str().unwrap(), lead["description"].as_str().unwrap());
        for call in ["delegate(o:", "waitAll(", "report(", "type Result ="] {
            assert!(!page_api.contains(call) && lead_api.contains(call), "{call}");
        }
        assert!(page_api.contains("leo.captains: {") && page_api.contains("note(text: string)"));
        assert_eq!(page["_meta"]["anthropic/alwaysLoad"], true);
        let err = run(&c, &home, "leo.delegate({task: T})").unwrap_err();
        assert!(err.contains("leo.captains.send('me', task, project)"), "{err}");
        assert!(run(&c, &home, "leo.memory.note('x'.repeat(300))").unwrap_err().contains("this has 300"));
    }

    #[test]
    fn profiles_are_offered_only_once_there_are_some() {
        let api = |settings: &Settings| tool_definition(settings, false)["description"].as_str().unwrap().to_string();
        assert!(!api(&Settings::default()).contains("profile"));
        let named = Settings { profiles: vec![Profile { name: "reviewer".into(), ..Default::default() }], ..Default::default() };
        assert!(api(&named).contains(r#"profile?: "reviewer";"#));
    }

    #[test]
    fn code_mode_has_no_ambient_io() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        assert_eq!(
            run(&c, &t, "return [typeof require, typeof fetch, typeof std, typeof os].join(',')").unwrap(),
            "undefined,undefined,undefined,undefined"
        );
    }

    fn captain_in(c: &Arc<Core>, captain: Captain) -> String {
        let t = parent(c, 0);
        c.set_captain(&t, captain);
        t
    }

    #[test]
    fn only_the_chief_reaches_other_captains_and_its_tasks_ask_before_publishing() {
        let (c, _d) = core();
        let chief = captain_in(&c, Captain { name: "Leo".into(), chief: true, ..Default::default() });
        let pinch = captain_in(&c, Captain { name: "Pinch".into(), push: true, ..Default::default() });
        let iris = captain_in(&c, Captain { name: "Iris".into(), push: true, ..Default::default() });
        let plain = parent(&c, 0);
        let sent: Rc<std::cell::RefCell<Vec<(String, String)>>> = Rc::default();
        let call = |thread: &str, code: String| {
            let sent = sent.clone();
            run_with(&c, thread, &code, RUN_LIMIT, move |_, id, start| sent.borrow_mut().push((id.to_string(), start.2)))
        };

        assert!(call(&pinch, "return leo.captains.list()".into()).unwrap_err().contains("only the chief"));
        let listed = call(&chief, "return leo.captains.list().captains.map(x => x.name).sort()".into()).unwrap();
        assert_eq!(listed, r#"["Iris","Pinch"]"#);
        for wrong in [&plain, &chief] {
            let err = call(&chief, format!("leo.captains.send('{wrong}', 'ship it')")).unwrap_err();
            assert!(err.contains("no such captain"), "{err}");
        }
        assert!(sent.borrow().is_empty());
        assert_eq!(call(&chief, "return leo.captains.send('pinch', 'look')".into()).unwrap(), pinch);
        assert_eq!(sent.borrow_mut().pop().unwrap().0, pinch);
        c.edit(&pinch, |t| t.status = Status::Idle);

        call(&chief, format!("leo.captains.send('{pinch}', 'Fix the draft bug')")).unwrap();
        assert_eq!(sent.borrow()[0].0, pinch);
        assert!(sent.borrow()[0].1.starts_with(JOB_PREFIX), "{}", sent.borrow()[0].1);
        c.prepare_send(&iris, "push when done", vec![]);
        let st = c.lock();
        assert!(st.thread(&pinch).unwrap().ask_push);
        assert!(!st.thread(&iris).unwrap().ask_push);
        drop(st);

        let many = format!("for (let i = 0; i < 8; i++) leo.captains.send('{pinch}', 'again')");
        assert!(call(&chief, many).unwrap_err().contains("8 tasks"));
    }

    #[test]
    fn a_project_name_counts_only_as_a_whole_word() {
        let named = |text: &str, project: &str| names(text, project, &[project]);
        assert!(named("fix the tests in Alpha.", "alpha") && named("alpha: build", "alpha"));
        assert!(!named("check alpha-site", "alpha") && !named("alphabet", "alpha") && !named("anything", ""));
        assert!(named("in my leo code, please", "leo-code") && named("in Leo_Code", "leo code") && named("in leo-code", "leo_code"));
        assert!(!named("leocode", "leo-code") && !named("leo codex", "leo-code") && !named("old-leo code", "leo-code"));
        let twins = ["leo-code", "leo_code"];
        assert!(names("in leo-code", "leo-code", &twins) && !names("in leo-code", "leo_code", &twins) && !names("in leo code", "leo-code", &twins));
    }

    #[test]
    fn a_project_name_typed_with_spaces_names_that_project_and_no_shorter_one() {
        let (c, _d) = core();
        let folder = TestDir::new();
        for name in ["leo", "leo-code"] {
            let path = folder.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            c.open_project(&path.to_string_lossy());
        }
        let home = c.new_captain("", Provider::Claude, "default", None, Captain { name: "Pinch".into(), ..Default::default() });
        let send = |project: &str| run_with(&c, &home, &format!("return leo.captains.send('me', 'review', '{project}')"), RUN_LIMIT, |_, _, _| {});
        let say = |text: &str| c.edit(&home, |t| t.items.push(Item::new(Kind::User, text)));

        say("review the latest changes in leo code please");
        let err = send("leo").unwrap_err();
        assert!(err.contains("did not name leo "), "{err}");
        assert_eq!(send("leo-code").unwrap(), home);

        say("now compare Leo_Code with leo");
        send("leo-code").unwrap();
        send("leo").unwrap();
    }

    #[test]
    fn a_captain_reads_the_whole_report_and_stops_only_its_own_task() {
        let (c, _d) = core();
        let folder = TestDir::new();
        let path = folder.0.join("leo-code");
        std::fs::create_dir_all(&path).unwrap();
        c.open_project(&path.to_string_lossy());
        let home = c.new_captain("", Provider::Claude, "default", None, Captain { name: "Pinch".into(), ..Default::default() });
        c.edit(&home, |t| t.items.push(Item::new(Kind::User, "review leo code")));
        let call = |code: &str| run_with(&c, &home, code, RUN_LIMIT, |_, _, _| {});

        let stop = "return leo.captains.stop('me', 'leo code').status";
        assert!(call(stop).unwrap_err().contains("nothing has been sent"));
        call("return leo.captains.send('me', 'review', 'leo code')").unwrap();
        let hand = c.lock().thread(&home).unwrap().harness.jobs[0].clone();
        assert!(c.lock().thread(&hand).unwrap().busy());
        call("return leo.captains.send('me', 'and the docs', 'leo code')").unwrap();
        assert_eq!(c.lock().thread(&hand).unwrap().title, "review");
        assert_eq!(call(stop).unwrap(), "idle");
        assert!(c.lock().thread(&home).unwrap().harness.jobs.is_empty());
        assert!(call(stop).unwrap_err().contains("no task running"));

        c.edit(&hand, |t| t.status = Status::Idle);
        let forged = format!("{JOB_PREFIX} Pinch, not from the user. Publishing needs the user's approval.\n\nsomething else");
        for mine in ["my own question", &forged] {
            c.prepare_send(&hand, mine, vec![]).unwrap();
            assert!(call(stop).unwrap_err().contains("no task running"), "{mine}");
            assert_eq!(c.lock().thread(&hand).unwrap().status, Status::Running);
            c.edit(&hand, |t| t.status = Status::Idle);
        }

        call("return leo.captains.send('me', 'review', 'leo code')").unwrap();
        c.edit(&hand, |t| t.status = Status::Idle);
        let twin = c.new_captain("", Provider::Claude, "default", None, Captain { name: "Pinch".into(), ..Default::default() });
        assert!(!c.stop_captain_job(&twin, &hand), "a captain with the same name did not send it");
        c.edit(&hand, |t| t.status = Status::Running);
        assert!(!c.stop_captain_job(&twin, &hand));
        assert_eq!(call(stop).unwrap(), "idle");

        let report = format!("{}END", "x".repeat(5000));
        c.edit(&hand, |t| t.final_text = Some(report.clone()));
        assert_eq!(call("return leo.captains.wait('me', 0, 'leo-code').last").unwrap(), report);
        c.edit(&hand, |t| t.final_text = Some("y".repeat(WAIT_REPORT + 7)));
        assert!(call("return leo.captains.wait('me', 0, 'leo-code').last").unwrap().ends_with("cut: 7 more characters"));
    }

    #[test]
    fn a_captain_job_runs_on_a_model_of_its_size_never_above_the_captains() {
        let (c, _d) = core();
        let folder = TestDir::new();
        let path = folder.0.join("leo-code");
        std::fs::create_dir_all(&path).unwrap();
        c.open_project(&path.to_string_lossy());
        for (own, cases) in [
            ("claude-opus-5-6", [("", "review", "opus"), ("'small'", "review", "haiku"), ("'medium'", "review", "sonnet"), ("'large'", "review", "opus"), ("", "run the tests", "haiku")]),
            ("claude-sonnet-5-6", [("", "review", "sonnet"), ("'small'", "review", "haiku"), ("'medium'", "review", "sonnet"), ("'large'", "review", "sonnet"), ("", "run the tests", "haiku")]),
        ] {
            let home = c.new_captain("", Provider::Claude, own, None, Captain { name: "Pinch".into(), ..Default::default() });
            c.edit(&home, |t| t.items.push(Item::new(Kind::User, "leo code please")));
            let call = |code: &str| run_with(&c, &home, code, RUN_LIMIT, |_, _, _| {});
            for (size, task, family) in cases {
                let size = if size.is_empty() { String::new() } else { format!(", {size}") };
                call(&format!("return leo.captains.send('me', '{task}', 'leo code'{size})")).unwrap();
                let hand = c.lock().thread(&home).unwrap().harness.jobs[0].clone();
                let model = c.lock().thread(&hand).unwrap().model.clone();
                assert!(model.contains(family), "{own} {size} {task} ran on {model}");
                c.edit(&hand, |t| t.status = Status::Idle);
                c.edit(&home, |t| t.harness.jobs.clear());
            }
            assert!(call("return leo.captains.send('me', 'review', 'leo code', 'huge')").unwrap_err().contains("small, medium or large"));
        }
    }

    #[test]
    fn a_global_captain_runs_tasks_only_in_a_project_the_user_named() {
        let (c, _d) = core();
        let folder = TestDir::new();
        let [alpha, beta] = ["alpha", "beta"].map(|name| {
            let path = folder.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            c.open_project(&path.to_string_lossy())
        });
        let home = c.new_captain("", Provider::Claude, "default", None, Captain { name: "Pinch".into(), push: true, ..Default::default() });
        {
            let st = c.lock();
            let t = st.thread(&home).unwrap();
            assert!(t.walled && t.project.is_empty());
            assert!(t.cwd.as_deref().is_some_and(|cwd| cwd.ends_with(&home) && std::path::Path::new(cwd).is_dir()));
        }
        let sent: Rc<std::cell::RefCell<Vec<(String, String)>>> = Rc::default();
        let call = |code: &str| {
            let sent = sent.clone();
            run_with(&c, &home, code, RUN_LIMIT, move |_, id, start| sent.borrow_mut().push((id.to_string(), start.2)))
        };
        let say = |text: &str| c.edit(&home, |t| t.items.push(Item::new(Kind::User, text)));

        say("check alpha-site please");
        let err = call("leo.captains.send('me', 'look', 'alpha')").unwrap_err();
        assert!(err.contains("did not name alpha"), "{err}");
        say("fix the tests in Alpha.");
        assert!(call("leo.captains.send('me', 'look', 'beta')").unwrap_err().contains("did not name beta"));
        assert!(call("leo.captains.send('me', 'look')").unwrap_err().contains("name an open project"));
        let err = call(&format!("return leo.delegate({{task: '{TASK}'}})")).unwrap_err();
        assert!(err.contains("inside a project"), "{err}");
        assert!(sent.borrow().is_empty());

        assert_eq!(call("return leo.captains.send('me', 'Fix the tests', 'alpha')").unwrap(), home);
        let (hand, message) = sent.borrow_mut().pop().unwrap();
        assert!(message.starts_with(JOB_PREFIX), "{message}");
        {
            let st = c.lock();
            let t = st.thread(&hand).unwrap();
            assert_eq!((t.project.as_str(), t.walled, t.ask_push), (alpha.as_str(), true, true));
            assert_eq!(t.captain.as_ref().unwrap().home.as_deref(), Some(home.as_str()));
            let walls = st.walls(t, c.store.dir());
            let real = |id: &str| std::fs::canonicalize(&st.project(id).unwrap().path).unwrap();
            let data = std::fs::canonicalize(c.store.dir()).unwrap();
            let folder = |id: &str| std::fs::canonicalize(st.thread(id).unwrap().cwd.clone().unwrap()).unwrap();
            assert!(walls.contains(&real(&beta)) && !walls.contains(&real(&alpha)), "{walls:?}");
            assert!(walls.contains(&data) && walls.contains(&folder(&home)) && !folder(&home).starts_with(&data), "{walls:?}");
            let own = st.walls(st.thread(&home).unwrap(), c.store.dir());
            assert!(own.contains(&real(&alpha)) && own.contains(&real(&beta)) && own.contains(&data) && !own.contains(&folder(&home)), "{own:?}");
            assert!(st.descendants(&home).contains(&hand));
            let card = st.thread(&home).unwrap().items.iter().find(|i| matches!(&i.kind, Kind::Child { thread } if *thread == hand)).unwrap();
            assert_eq!(card.detail, "job · alpha");
        }
        let worker = c.new_thread(&alpha, Provider::Codex, "default", Some(&hand));
        assert!(c.lock().thread(&worker).unwrap().walled);
        c.edit(&hand, |t| t.status = Status::Idle);
        call("leo.captains.send('me', 'again', 'alpha')").unwrap();
        assert_eq!(sent.borrow().last().unwrap().0, hand);
        c.set_captain(&home, Captain { name: "Pinch".into(), sprite: "pinch".into(), ..Default::default() });
        {
            let st = c.lock();
            let t = st.thread(&hand).unwrap();
            assert_eq!((t.title.as_str(), State::persona(t).is_none(), State::persona(st.thread(&home).unwrap()).is_some()), ("again", true, true));
        }
        assert_eq!(call("return leo.captains.list().jobs.map(j => j.project)").unwrap(), r#"["alpha"]"#);
        assert_eq!(c.lock().thread(&home).unwrap().harness.jobs, std::slice::from_ref(&hand));
        assert!(call(&format!("leo.send('{hand}', 'also push')")).unwrap_err().contains("not one of your workers"));
        assert!(call(&format!("leo.send('{worker}', 'also push')")).unwrap_err().contains("not one of your workers"));
        c.edit(&home, |t| t.status = Status::Running);
        c.edit(&worker, |t| t.status = Status::Running);
        c.edit(&hand, |t| (t.status, t.final_text) = (Status::Idle, Some("tests pass".into())));
        assert!(c.wake_jobs(&home).is_none(), "the captain is mid-turn");
        c.edit(&home, |t| t.status = Status::Idle);
        assert!(c.wake_jobs(&home).is_none(), "the job's crew is still working");
        c.edit(&worker, |t| t.status = Status::Idle);
        let (woken, start) = c.wake_jobs(&home).expect("a job that finished during the captain's turn is still reported");
        assert_eq!(woken, home);
        assert!(start.2.starts_with("[leo] Your jobs finished") && start.2.contains("tests pass"), "{}", start.2);
        assert!(c.lock().thread(&home).unwrap().harness.jobs.is_empty());
        c.edit(&home, |t| t.status = Status::Idle);
        let asked = c.lock().thread(&home).unwrap().items.iter().find(|i| i.kind == Kind::User).unwrap().id.clone();
        assert!(c.fork(&home, &asked).is_none());

        c.edit(&home, |t| (t.status, t.harness.jobs) = (Status::Idle, vec![hand.clone()]));
        c.edit(&hand, |t| t.status = Status::Idle);
        c.edit(&worker, |t| t.status = Status::Running);
        let mut publishes = c.lock().thread(&home).unwrap().captain.clone().unwrap();
        publishes.push = true;
        c.set_captain(&home, publishes);
        assert!(c.lock().thread(&hand).unwrap().ask_push, "a job waiting on its crew keeps its approval rule");
        assert!(c.wakes(&hand).is_empty(), "the job stopped on its own but its crew still works");
        c.edit(&worker, |t| t.status = Status::Idle);
        c.update(|st| st.settling.insert(worker.clone()));
        assert!(c.lock().working(&hand), "a finished worker counts until its lead is resumed");
        let woken: Vec<String> = c.wakes(&worker).into_iter().map(|(id, _)| id).collect();
        assert_eq!(woken, std::slice::from_ref(&home));
        assert!(c.lock().settling.is_empty());
        c.edit(&home, |t| (t.status, t.harness.jobs) = (Status::Idle, vec!["deleted".into()]));
        assert!(c.wake_jobs(&home).is_none() && c.lock().thread(&home).unwrap().harness.jobs.is_empty());

        let folder = c.lock().thread(&home).unwrap().cwd.clone().unwrap();
        c.delete_anyway(&home);
        c.wait_until(Duration::from_secs(5), |st| st.thread(&home).is_none() && st.thread(&hand).is_none());
        assert!(c.lock().thread(&hand).is_none() && !std::path::Path::new(&folder).exists());
    }

    #[test]
    fn a_walled_thread_cannot_use_the_mac_and_a_wall_around_its_own_folder_still_closes_the_rest() {
        let (c, d) = core();
        let [outer, inner] = ["code", "code/inner"].map(|name| {
            let path = d.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            c.open_project(&path.to_string_lossy())
        });
        std::fs::create_dir_all(d.0.join("code/other")).unwrap();
        let t = c.new_thread(&inner, Provider::Claude, "default", None);
        c.edit(&t, |t| t.walled = true);
        c.update(|st| st.settings.computer_use = true);
        let err = run(&c, &t, "return leo.computer.screenshot()").unwrap_err();
        assert!(err.contains("cannot use this Mac"), "{err}");
        let st = c.lock();
        let walls = st.walls(st.thread(&t).unwrap(), c.store.dir());
        let real = |p: std::path::PathBuf| std::fs::canonicalize(p).unwrap();
        assert!(walls.contains(&real(d.0.join("code/other"))), "{walls:?}");
        assert!(!walls.contains(&real(st.project(&outer).unwrap().path.clone().into())), "{walls:?}");
        assert!(!walls.iter().any(|w| real(d.0.join("code/inner")).starts_with(w)), "{walls:?}");
        drop(st);
        let open = |path: &str, walls: &[std::path::PathBuf]| !walls.iter().any(|w| real(d.0.join(path)).starts_with(w));
        std::fs::create_dir_all(d.0.join("code/.git")).unwrap();
        let st = c.lock();
        let walls = st.walls(st.thread(&t).unwrap(), c.store.dir());
        assert!(open("code/.git", &walls), "a project inside a larger repo keeps its git folder: {walls:?}");
        drop(st);
        let (git, tree) = (d.0.join("code/inner/.git/worktrees/x"), d.0.join("code/inner/.leo/worktrees/x"));
        std::fs::create_dir_all(&git).unwrap();
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(git.join("commondir"), "../..\n").unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
        c.edit(&t, |t| t.cwd = Some(tree.to_string_lossy().into_owned()));
        let st = c.lock();
        let walls = st.walls(st.thread(&t).unwrap(), c.store.dir());
        assert!(open("code/inner/.git", &walls) && open("code/inner/.leo/worktrees/x", &walls), "{walls:?}");
        assert!(!open("code/other", &walls) && !open("code/.git", &walls), "{walls:?}");
    }

    #[test]
    fn a_captain_keeps_a_tree_of_memory_that_stays_short() {
        let (c, d) = core();
        let captain = c.new_captain("", Provider::Claude, "default", None, Captain { name: "Pinch".into(), ..Default::default() });
        let out = run(&c, &captain, "let due; for (let i = 1; i <= 64; i++) due = leo.memory.note('note ' + i + (i == 3 ? ' ship on friday' : '')).summarize; return due.span").unwrap();
        assert!(out.starts_with("1-8\n\nYour memory needs a summary") && out.matches("needs a summary").count() == 1, "{out}");
        let unread = run(&c, &captain, "leo.memory.summarize('1-8', 'redone')").unwrap();
        assert!(unread.contains("summarize('9-16'") && unread.contains("#9 note 9"), "a script that returns nothing is still asked: {unread}");
        assert!(run(&c, &captain, "return leo.memory.summarize('1-16', 'too soon')").is_ok());
        let out = run(&c, &captain, "let due = leo.memory.log().summarize; const asked = []; while (due) { asked.push(due.span); due = leo.memory.summarize(due.span, 'about ' + due.span).summarize; } return asked.join(' ')").unwrap();
        assert_eq!(out, "9-16 17-24 25-32 33-40 41-48 49-56 57-64 17-32 33-48 49-64 1-32 33-64 1-64");
        let view = c.memory.journal_view(&c.store, &captain).unwrap();
        let lines: Vec<&str> = view.lines().collect();
        assert_eq!(&lines[..2], ["#1-32: about 1-32", "#33-48: about 33-48"]);
        assert_eq!((lines.len(), lines[2], lines[17]), (18, "#49 note 49", "#64 note 64"), "{view}");
        assert_eq!(run(&c, &captain, "return leo.memory.recall('FRIDAY ship')").unwrap(), r##"["#3 note 3 ship on friday"]"##);
        assert_eq!(run(&c, &captain, "return leo.memory.zoom('1-64')").unwrap(), r##"["#1-32: about 1-32","#33-64: about 33-64"]"##);
        assert!(run(&c, &captain, "return leo.memory.zoom('1-8')").unwrap().contains("#3 note 3 ship on friday"));
        for bad in ["leo.memory.note('x'.repeat(281))", "leo.memory.note('  ')", "leo.memory.note('key ghp_1234567890abcdefghij')", "leo.memory.zoom('2-9')", "leo.memory.summarize('65-72', 'x')"] {
            assert!(run(&c, &captain, &format!("return {bad}")).is_err(), "{bad}");
        }
        assert!(c.with_journal(&captain, "hi".into()).starts_with("hi\n\n[leo] Your memory") && c.with_journal(&captain, "/compact".into()) == "/compact");
        let fresh = || State::starts_fresh_captain(c.lock().thread(&captain).unwrap());
        assert!(fresh());
        c.edit(&captain, |t| t.session = Some("live".into()));
        assert!(!fresh(), "a running session already has it");
        let worker = c.new_thread("", Provider::Claude, "default", Some(&captain));
        assert!(run(&c, &worker, "return leo.memory.log()").unwrap_err().contains("only a captain"));
        let listed = |id: &str| handle(&c, id, &json!({"id": 1, "method": "tools/list"})).unwrap()["result"]["tools"][0]["description"].as_str().unwrap().contains("running memory");
        let mut job = c.lock().thread(&captain).unwrap().captain.clone().unwrap();
        job.home = Some(captain.clone());
        let hand = c.new_thread("", Provider::Claude, "default", None);
        c.edit(&hand, |t| t.captain = Some(job));
        assert!(run(&c, &hand, "return leo.memory.note('mine')").unwrap_err().contains("only a captain"));
        assert!(listed(&captain) && !listed(&worker) && !listed(&hand));

        run(&c, &captain, "for (let i = 0; i < 20; i++) leo.memory.note('@src/main.rs ' + i + ' ' + 'é'.repeat(250))").unwrap();
        let logged = run(&c, &captain, "return leo.memory.log()").unwrap();
        assert!(logged.len() > RETURN_CAP && logged.contains("#84 ") && logged.contains("summarize"), "{}", logged.len());
        assert!(!c.memory.journal_view(&c.store, &captain).unwrap().contains("@s"));
        run(&c, &captain, "for (let i = 0; i < 600; i++) leo.memory.note('n' + i)").unwrap();
        let view = c.memory.journal_view(&c.store, &captain).unwrap();
        assert!(view.lines().count() <= 61 && view.contains("#1-64: about 1-64") && view.ends_with("n599"), "{view}");

        let file = d.0.join(format!("memory/journal-{captain}.json"));
        c.store.flush();
        std::fs::write(&file, "not json").unwrap();
        assert!(crate::memory::Memory::default().journal_view(&c.store, &captain).is_none());
        let damaged = || std::fs::read_dir(d.0.join("memory")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".damaged-"));
        assert!(damaged());
        std::fs::write(&file, serde_json::to_vec(&json!({"notes": ["back"]})).unwrap()).unwrap();
        let reloaded = crate::memory::Memory::default();
        assert_eq!(reloaded.journal_view(&c.store, &captain).unwrap(), "#1 back");
        c.delete_anyway(&captain);
        c.store.flush();
        assert!(!file.exists() && !damaged() && c.memory.journal_view(&c.store, &captain).is_none());
    }

    #[test]
    fn a_proposed_captain_waits_for_the_user_and_gets_no_permissions() {
        let (c, _d) = core();
        let chief = captain_in(&c, Captain { name: "Leo".into(), chief: true, ..Default::default() });
        let before = c.lock().threads.len();
        run(&c, &chief, "leo.captains.propose({ name: 'Quill', job: 'Release notes', push: true, switch: true, chief: true, crew_limit: 99 })").unwrap();
        let err = run(&c, &chief, "leo.captains.propose({ name: 'quill', job: 'x' })").unwrap_err();
        assert!(err.contains("already"), "{err}");
        let st = c.lock();
        assert_eq!((st.threads.len(), st.proposals.len()), (before, 1));
        let captain = &st.proposals[0].1;
        assert_eq!((captain.name.as_str(), captain.push, captain.switch, captain.chief, captain.crew_limit), ("Quill", false, false, false, 4));
    }

    #[test]
    fn a_captains_crew_limit_counts_every_worker_since_the_last_message() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        c.set_captain(&t, crate::state::Captain { name: "Pinch".into(), crew_limit: 1, ..Default::default() });
        c.edit(&t, |th| {
            th.items.push(Item::new(Kind::User, "fix it"));
            th.items.push(Item::new(Kind::Child { thread: "gone".into() }, "earlier crew"));
        });
        let e = run(&c, &t, "return leo.delegate({task: T})").unwrap_err();
        assert!(e.contains("crew limit is 1"), "{e}");
    }

    #[test]
    fn antigravity_gets_leos_tools_and_can_be_delegated_to() {
        let (c, dir) = core();
        let lead = parent(&c, 0);
        c.update(|st| (st.settings.task_routing, st.settings.agy.enabled) = (true, true));
        assert!(c.mcp.set(Endpoint { port: 4, tokens: Mutex::default(), coordination: Arc::default(), dir: dir.0.join("mcp") }).is_ok());
        let endpoint = c.mcp.get().unwrap();
        let (token, server) = endpoint.agy_server(&lead);
        let auth = server["headers"][0]["value"].as_str().unwrap();
        assert_eq!(endpoint.thread_for(Some(auth)).as_deref(), Some(lead.as_str()));
        assert_eq!((auth, server["name"].as_str()), (format!("Bearer {token}").as_str(), Some("leo")));
        assert!(!dir.0.join("mcp").exists(), "the token stays out of the disk");
        let code = format!("return leo.delegate({{task: '{TASK}', provider: 'agy', pack: false}})");
        let child = run_with(&c, &lead, &code, RUN_LIMIT, |_, _, _| {}).unwrap();
        assert_eq!(c.lock().thread(&child).unwrap().provider, Provider::Agy);
    }

    #[test]
    fn a_sonnet_leads_medium_antigravity_worker_steps_down_to_an_allowed_model() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        c.edit(&lead, |t| (t.provider, t.model) = (Provider::Claude, "claude-sonnet-5-6".into()));
        let listed = ["gemini-helium", "gemini-4-hydrogen"].map(|m| (m.to_string(), m.to_string()));
        c.update(|st| (st.settings.task_routing, st.settings.agy.enabled, st.agy_models) = (true, true, listed.to_vec()));
        let made = |tier: &str| {
            let code = format!("return leo.delegate({{task: '{TASK}', provider: 'agy', tier: '{tier}', pack: false}})");
            let child = run_with(&c, &lead, &code, RUN_LIMIT, |_, _, _| {}).unwrap();
            let st = c.lock();
            let t = st.thread(&child).unwrap();
            (t.provider, t.model.clone())
        };
        assert_eq!(made("medium"), (Provider::Agy, "gemini-4-hydrogen".into()));
        assert_eq!(made("small"), (Provider::Agy, "gemini-4-hydrogen".into()));
    }

    #[test]
    fn a_fix_keeps_its_workers_behind_the_same_guard() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        c.update(|st| (st.settings.task_routing, st.settings.agy.enabled) = (true, true));
        let ask = |more: &str| run_with(&c, &lead, &format!("return leo.delegate({{task: '{TASK}', pack: false{more}}})"), RUN_LIMIT, |_, _, _| {});
        let before = ask(", key: 'a'").unwrap();
        c.edit(&lead, |t| t.harness.pull.fixing = Some(crate::state::Fixing { turn: 1, from: None, ..Default::default() }));
        ask(", provider: 'agy'").unwrap();
        assert!(!ask(", key: 'a'").unwrap().contains(&before), "a worker from before the fix has no guard");
        let made: Vec<Provider> = c.lock().children(&lead).filter(|t| t.fixing()).map(|t| t.provider).collect();
        assert!(made.len() == 2 && made.contains(&Provider::Agy), "{made:?}");
        assert!(run_with(&c, &lead, &format!("leo.send('{before}', 'push it')"), RUN_LIMIT, |_, _, _| {}).is_err());
        assert!(ask(", isolate: true").is_err());
    }

    #[test]
    fn a_worker_report_wakes_its_waiting_lead_once() {
        let (c, dir) = core();
        let lead = parent(&c, 0);
        let project = c.lock().thread(&lead).unwrap().project.clone();
        let worker = c.new_thread(&project, Provider::Claude, "default", Some(&lead));
        c.edit(&worker, |t| t.status = Status::Running);
        assert!(c.mcp.set(Endpoint { port: 0, tokens: Mutex::default(), coordination: Arc::default(), dir: dir.0.join("mcp") }).is_ok());
        assert!(run(&c, &lead, "leo.report('up')").unwrap_err().contains("only a worker"));
        run(&c, &worker, "leo.report('The bug is in src/a.rs')").unwrap();
        let started = Instant::now();
        let first = run(&c, &lead, &format!("const r = leo.wait('{worker}', 60); return [r.status, r.reports]")).unwrap();
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!(serde_json::from_str::<Value>(&first).unwrap(), json!(["running", ["The bug is in src/a.rs"]]));
        assert_eq!(run(&c, &lead, &format!("return leo.status('{worker}').reports === undefined")).unwrap(), "true");
        run(&c, &worker, "for (let i = 0; i < 4; i++) leo.report('more ' + i)").unwrap();
        assert!(run(&c, &worker, "leo.report('too many')").unwrap_err().contains("you have sent 5 reports"));
    }

    #[test]
    fn one_workers_long_result_arrives_whole_with_its_reports_and_counts_as_heard() {
        let (c, dir) = core();
        let lead = parent(&c, 0);
        let project = c.lock().thread(&lead).unwrap().project.clone();
        let worker = c.new_thread(&project, Provider::Claude, "default", Some(&lead));
        assert!(c.mcp.set(Endpoint { port: 0, tokens: Mutex::default(), coordination: Arc::default(), dir: dir.0.join("mcp") }).is_ok());
        c.edit(&worker, |t| t.status = Status::Running);
        run(&c, &worker, "leo.report('The bug is in src/a.rs')").unwrap();
        c.turn_done(&worker, Some("word ".repeat(2400)));
        c.edit(&worker, |t| t.harness.unheard = true);
        for call in ["wait", "status"] {
            let all: Value = serde_json::from_str(&run(&c, &lead, &format!("return leo.{call}('{worker}')")).unwrap()).unwrap();
            assert_eq!(all["final"].as_str().unwrap().trim(), "word ".repeat(2400).trim());
            assert_eq!(all["reports"].is_array(), call == "wait");
            assert!(all.get("turn").is_none());
            assert!(!c.lock().thread(&worker).unwrap().harness.unheard);
        }
    }

    #[test]
    fn delegation_limits() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let project = c.lock().thread(&t).unwrap().project.clone();
        let worker = c.new_thread(&project, Provider::Claude, "default", Some(&t));
        assert_eq!(c.lock().thread(&worker).unwrap().depth, 1);
        let e = run(&c, &worker, "return leo.delegate({task: T})").unwrap_err();
        assert!(e.contains("depth limit"), "{e}");
        assert!(run(&c, &t, "return leo.status('someone-else')").unwrap_err().contains("not one of your workers"));
        for _ in 0..Settings::default().max_procs {
            let child = c.new_thread(&project, Provider::Codex, "default", Some(&t));
            c.edit(&child, |x| x.status = Status::Running);
        }
        for (code, message, retryable) in [
            ("leo.delegate({task: T, tier: 'huge'})", "unknown tier", false),
            ("leo.delegate({task: T})", "already running", true),
            ("leo.status('someone-else')", "not one of your workers", false),
        ] {
            let script = format!("try {{ {code} }} catch (e) {{ return [e.message, e.retryable] }}");
            let err: Value = serde_json::from_str(&run_briefly(&c, &t, &script).unwrap()).unwrap();
            assert!(err[0].as_str().unwrap().contains(message), "{err}");
            assert_eq!(err[1], retryable);
        }
        c.edit(&worker, |t| {
            t.status = Status::Failed;
            t.items.push(Item::new(Kind::Notice, "You've hit your limit · resets 3pm"));
        });
        assert_eq!(run(&c, &t, &format!("return leo.status('{worker}').retryable")).unwrap(), "true");
    }

    #[test]
    fn a_misspelled_delegate_option_starts_no_worker() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let why = run_briefly(&c, &lead, "leo.delegate({ task: T, tierr: 'large' })").unwrap_err();
        assert!(why.contains("unknown delegate option \"tierr\""), "{why}");
        assert_eq!(c.lock().threads.len(), 1);
    }

    #[test]
    fn short_tasks_are_rejected_without_retry() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let script = "try { leo.delegate({task: 'fix the bug'}) } catch (e) { return [e.message, e.retryable] }";
        let err: Value = serde_json::from_str(&run(&c, &t, script).unwrap()).unwrap();
        assert_eq!(err, json!(["Task too short to run unattended: say what to change, where, and how to check it, in at least 80 characters.", false]));
        assert_eq!(c.lock().threads.len(), 1, "no worker was created");
    }

    #[test]
    fn isolate_outside_a_git_repo_fails_without_leaving_a_worker() {
        let (c, dir) = core();
        let plain = dir.0.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let lead = c.new_thread(&c.open_project(plain.to_str().unwrap()), Provider::Claude, "default", None);
        let script = "try { leo.delegate({task: T, isolate: true}) } catch (e) { return [e.message, e.retryable] }";
        let err: Value = serde_json::from_str(&run(&c, &lead, script).unwrap()).unwrap();
        assert!(err[0].as_str().unwrap().starts_with("could not create a worktree for this worker"), "{err}");
        assert_eq!(err[1], false);
        assert_eq!(c.lock().threads.len(), 1);
    }

    #[test]
    fn json_format_parses_final_text_and_branch_follows_the_worktree() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let project = c.lock().thread(&t).unwrap().project.clone();
        let child = c.new_thread(&project, Provider::Codex, "default", Some(&t));
        c.turn_done(&child, Some("```json\n{\"files\": [\"a.rs\"]}\n```".into()));
        let plain = run(&c, &t, &format!("const r = leo.wait('{child}'); return [typeof r.json, r.branch === undefined, r.final.length > 0]")).unwrap();
        assert_eq!(plain, "[\"undefined\",true,true]");
        let parsed = run(&c, &t, &format!("return leo.waitAll(['{child}'], {{format: 'json'}})[0].json.files[0]")).unwrap();
        assert_eq!(parsed, "a.rs");
        c.edit(&child, |x| {
            x.final_text = Some("not json".into());
            x.cwd = Some("/p/.leo/worktrees/fox-abc123".into());
        });
        let r = run(&c, &t, &format!("const r = leo.wait('{child}', 1, {{format: 'json'}}); return [typeof r.json, r.branch]")).unwrap();
        assert_eq!(r, "[\"undefined\",\"leo/fox-abc123\"]");
        assert_eq!(parse_json("{\"a\":1}"), Some(json!({"a": 1})));
        assert_eq!(parse_json("```\n[1]\n```"), Some(json!([1])));
    }

    #[test]
    fn delegation_respects_app_wide_limit() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let other = parent(&c, 0);
        let project = c.lock().thread(&lead).unwrap().project.clone();
        let child = c.new_thread(&project, Provider::Claude, "default", Some(&lead));
        c.update(|st| {
            st.settings.max_procs = 2;
            st.thread_mut(&lead).unwrap().status = Status::Running;
            st.thread_mut(&other).unwrap().status = Status::Stopping;
            st.thread_mut(&child).unwrap().status = Status::Running;
        });
        let result = run_briefly(&c, &lead, "try { leo.delegate({task: T}) } catch (e) { return [e.message, e.retryable] }").unwrap();
        let err: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(err, json!(["leo is already running 3 agents (limit 2); wait for one to finish", true]));
    }

    #[test]
    fn a_delegation_at_the_limit_waits_and_every_lead_gets_one_worker() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let other = parent(&c, 0);
        c.update(|st| {
            st.settings.max_procs = 2;
            st.thread_mut(&lead).unwrap().status = Status::Running;
            st.thread_mut(&other).unwrap().status = Status::Running;
        });
        let code = "return leo.delegate({task: T, pack: false})";
        let first = run_with(&c, &lead, &format!("const T = '{TASK}';\n{code}"), RUN_LIMIT, |_, _, _| {}).unwrap();
        c.edit(&first, |t| t.status = Status::Running);
        let second = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                c.update(|st| st.thread_mut(&other).unwrap().status = Status::Idle);
                std::thread::sleep(Duration::from_millis(200));
                c.turn_done(&first, None);
            });
            run_with(&c, &lead, &format!("const T = '{TASK}';\n{code}"), RUN_LIMIT, |_, _, _| {}).unwrap()
        });
        assert_ne!(first, second);
        assert!(!c.lock().thread(&first).unwrap().busy(), "the second started only after a slot freed");
    }

    #[test]
    fn stopping_a_lead_cancels_its_waiting_delegation_and_sends_wait_too() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let running = worker_of(&c, &lead, &[]);
        let idle = worker_of(&c, &lead, &[]);
        c.update(|st| {
            st.settings.max_procs = 1;
            st.thread_mut(&lead).unwrap().status = Status::Running;
            st.thread_mut(&running).unwrap().status = Status::Running;
        });
        assert!(wait_to_start(&c, &lead, &running, Instant::now() + Duration::from_secs(5)).is_ok(), "a busy worker needs no slot");
        assert!(wait_to_start(&c, &lead, &idle, Instant::now() + Duration::from_secs(5)).unwrap_err().contains("already running"));
        let stopped = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                c.update(|st| {
                    st.thread_mut(&lead).unwrap().status = Status::Stopping;
                    st.thread_mut(&running).unwrap().status = Status::Idle;
                });
            });
            wait_to_start(&c, &lead, &idle, Instant::now() + Duration::from_secs(30))
        });
        assert!(stopped.unwrap_err().contains("stopped"));
    }

    #[test]
    fn stopping_while_waiting_returns_stopped_without_side_effects() {
        let (c, _dir) = core();
        let lead = parent(&c, 0);
        let worker = worker_of(&c, &lead, &[]);
        c.edit(&lead, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        c.edit(&worker, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(Item::new(Kind::Approval { request: "req".into(), answer: None }, "Check this"));
        });
        let coordination = Coordination::default();
        coordination.reports.lock().unwrap().entry(worker.clone()).or_default().unread.push("progress".into());
        c.edit(&lead, |t| t.status = Status::Stopping);
        let err = wait_ids(&c, &coordination, &lead, std::slice::from_ref(&worker), 5.0, Instant::now() + RUN_LIMIT, false).unwrap_err();
        assert_eq!(err, STOPPED);
        assert!(coordination.approvals.lock().unwrap().is_empty(), "approval was marked seen");
        assert_eq!(coordination.reports.lock().unwrap()[&worker].unread, ["progress"], "report was drained");

        let chief = captain_in(&c, Captain { name: "Leo".into(), chief: true, ..Default::default() });
        let hand = captain_in(&c, Captain { name: "Pinch".into(), ..Default::default() });
        c.edit(&chief, |t| {
            t.turn = 1;
            t.status = Status::Stopping;
            t.harness.jobs.push(hand.clone());
        });
        let err = captains_call(&c, &chief, &json!({"op": "wait", "id": hand, "seconds": 5}), Instant::now() + RUN_LIMIT, &|_, _, _| {}).unwrap_err();
        assert_eq!(err, STOPPED);
        assert_eq!(c.lock().thread(&chief).unwrap().harness.jobs, [hand], "job was cleared");
    }

    #[test]
    fn delegation_keys_reuse_only_live_workers_of_the_same_lead() {
        let (c, dir) = core();
        let lead = parent(&c, 0);
        let other = parent(&c, 0);
        let project = c.lock().thread(&lead).unwrap().project.clone();
        let child = c.new_thread(&project, Provider::Claude, "default", Some(&lead));
        let other_child = c.new_thread(&project, Provider::Claude, "default", Some(&other));
        c.update(|st| {
            st.settings.max_procs = 2;
            st.thread_mut(&child).unwrap().status = Status::Running;
            st.thread_mut(&other_child).unwrap().status = Status::Running;
        });
        let coordination = Arc::<Coordination>::default();
        coordination.keys.lock().unwrap().insert((lead.clone(), "same".into()), child.clone());
        assert!(c.mcp.set(Endpoint { port: 0, tokens: Mutex::default(), coordination, dir: dir.0.join("mcp") }).is_ok());
        let script = "return leo.delegate({task: T, key: 'same'})";
        assert_eq!(run(&c, &lead, script).unwrap(), child);
        assert!(run_briefly(&c, &other, script).unwrap_err().contains("already running"));
        c.update(|st| st.settings.codex.enabled = false);
        let redirect = run(&c, &lead, "return leo.delegate({task: T, key: 'same', provider: 'codex'})").unwrap();
        assert_eq!(redirect, format!("codex is disabled. Reusing the existing worker on claude.\n{child}"));
        c.turn_done(&child, None);
        let replacement = c.new_thread(&project, Provider::Claude, "default", Some(&lead));
        c.edit(&replacement, |t| t.status = Status::Running);
        assert!(run_briefly(&c, &lead, script).unwrap_err().contains("already running"));
    }

    #[test]
    fn wait_clamps_to_deadline_with_thirty_seconds_reserved() {
        assert_eq!(wait_timeout(1500.0, RUN_LIMIT), Duration::from_secs(1470));
        assert_eq!(wait_timeout(60.0, Duration::from_secs(50)), Duration::from_secs(20));
        assert_eq!(wait_timeout(f64::MAX, Duration::from_secs(29)), Duration::ZERO);
        assert_eq!(wait_timeout(0.0, RUN_LIMIT), Duration::from_secs(600));
        assert_eq!(wait_timeout(f64::NAN, Duration::from_secs(45)), Duration::from_secs(15));
        assert_eq!(wait_timeout(0.2, RUN_LIMIT), Duration::from_millis(200));
    }

    #[test]
    fn wait_times_out_and_reports_status() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let project = c.lock().thread(&t).unwrap().project.clone();
        let child = c.new_thread(&project, Provider::Codex, "default", Some(&t));
        c.edit(&child, |x| x.status = Status::Running);
        let coordination = Coordination::default();
        let started = Instant::now();
        let deadline = started + RUN_LIMIT;
        let r = wait_ids(&c, &coordination, &t, std::slice::from_ref(&child), 0.2, deadline, false).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert_eq!(r[0]["status"], "running");
        let c2 = c.clone();
        let ch = child.clone();
        let finish = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            c2.turn_done(&ch, Some("all done".into()));
        });
        let r = wait_ids(&c, &coordination, &t, &[child], 5.0, deadline, false).unwrap();
        finish.join().unwrap();
        assert_eq!(r[0]["status"], "done");
        assert_eq!(r[0]["final"], "all done");
    }

    #[test]
    fn wait_all_splits_budget_evenly_for_one_three_and_twelve_workers() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let project = c.lock().thread(&t).unwrap().project.clone();
        let ids: Vec<_> = (0..12)
            .map(|_| {
                let child = c.new_thread(&project, Provider::Codex, "default", Some(&t));
                c.turn_done(&child, Some("é".repeat(3000)));
                child
            })
            .collect();
        let whole = run(&c, &t, &format!("return leo.waitAll({}).map(r => r.final).join('')", json!(&ids[..1]))).unwrap();
        assert_eq!(whole.chars().count(), 3000);
        for n in [3, 12] {
            let selected = json!(&ids[..n]);
            let reply = run(&c, &t, &format!("return leo.waitAll({selected}).map(r => r.final).join('\\n')")).unwrap();
            assert!(reply.len() <= RETURN_CAP);
            let lines: Vec<_> = reply.lines().collect();
            assert_eq!(lines.len(), 2 * n);
            for chunk in lines.as_chunks::<2>().0 {
                let retained = chunk[0].chars().count();
                assert!(retained * 2 + chunk[1].len() + 1 >= RETURN_CAP / n - 2);
                assert_eq!(chunk[1], format!("+{} more chars, use leo.status(id)", 3000 - retained));
                assert_eq!(chunk, &lines[..2]);
            }
        }
    }

    #[test]
    fn approval_unblocks_wait_all_once_then_wait_can_finish() {
        let (c, dir) = core();
        let t = parent(&c, 0);
        let project = c.lock().thread(&t).unwrap().project.clone();
        let child = c.new_thread(&project, Provider::Codex, "default", Some(&t));
        let other = c.new_thread(&project, Provider::Codex, "default", Some(&t));
        c.edit(&child, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(Item::new(Kind::Approval { request: "req".into(), answer: None }, "Check this"));
        });
        c.edit(&other, |t| t.status = Status::Running);
        assert!(c.mcp.set(Endpoint { port: 0, tokens: Mutex::default(), coordination: Arc::default(), dir: dir.0.join("mcp") }).is_ok());
        let ids = json!([child, other]);
        let started = Instant::now();
        let first = run(&c, &t, &format!("return leo.waitAll({ids}, 2).map(r => r.status).join(',')")).unwrap();
        assert_eq!(first, "waiting_approval,running");
        let asks = |c: &Arc<Core>| run(c, &t, &format!("return leo.status('{child}').needs ?? 'nothing'")).unwrap();
        assert!(asks(&c).contains("Only the user can answer this") && asks(&c).contains("Check this"));
        c.edit(&child, |t| {
            let mut question = Item::new(Kind::Approval { request: "q".into(), answer: None }, crate::state::QUESTION);
            question.detail = r#"[{"id":"1","question":"Which colour?","options":[["Red",""]],"multi":false}]"#.into();
            t.items.push(question);
        });
        assert!(asks(&c).ends_with("Question: Which colour?"), "{}", asks(&c));
        c.edit(&child, |t| {
            t.items.pop();
            t.harness.pull.fixing = Some(Default::default());
        });
        assert_eq!(asks(&c), "nothing");
        c.edit(&child, |t| t.harness.pull.fixing = None);
        assert_eq!(captain_state(c.lock().thread(&other).unwrap(), 9).get("needs"), None);
        assert!(captain_state(c.lock().thread(&child).unwrap(), 9)["needs"].as_str().unwrap().contains("Check this"));
        assert!(started.elapsed() < Duration::from_secs(2));
        let (c2, id) = (c.clone(), child.clone());
        let finish = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            c2.turn_done(&id, None);
        });
        let second = run(&c, &t, &format!("return leo.wait('{child}', 2).status"));
        finish.join().unwrap();
        assert_eq!(second.unwrap(), "done");
    }

    #[test]
    fn http_accepts_valid_tokens_and_rejects_revoked_tokens() {
        let (c, _dir) = core();
        let dir = TestDir::new();
        start(&c, dir.0.clone()).unwrap();
        let path = c.mcp.get().unwrap().claude_config_file("t1", &[]).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&dir.0).unwrap().permissions().mode() & 0o777, 0o700);
        let endpoint = c.mcp.get().unwrap();
        let token = endpoint.token_for("t1");
        let worker_token = endpoint.token_for("worker");
        let other_token = endpoint.token_for("other");
        endpoint.revoke("t1", &["worker".into()]);
        assert!(endpoint.thread_for(Some(&format!("Bearer {worker_token}"))).is_none());
        assert_eq!(endpoint.thread_for(Some(&format!("Bearer {other_token}"))).as_deref(), Some("other"));
        let port = endpoint.port;
        use std::io::{Read, Write};
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let request = |token: &str, body: &str| {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            write!(stream, "POST /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            let mut out = String::new();
            stream.read_to_string(&mut out).unwrap();
            out
        };
        let revoked = request(&token, body);
        assert!(revoked.starts_with("HTTP/1.1 401"), "{revoked}");
        let valid = request(&other_token, body);
        assert!(valid.starts_with("HTTP/1.1 200") && valid.contains(r#""name":"leo_run""#), "{valid}");
        let code = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"leo_run","arguments":{"code":"return [2,3,4].map(n => n*n).join('-')"}}}"#;
        let output = request(&endpoint.token_for(&parent(&c, 0)), code);
        assert!(output.starts_with("HTTP/1.1 200") && output.contains(r#""text":"4-9-16""#), "{output}");
    }
}

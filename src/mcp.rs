//! Loopback MCP endpoint exposing one Code Mode tool, `leo_run`: the agent writes a short
//! JavaScript program against the `leo` API, it runs in an embedded QuickJS sandbox, and only
//! the program's return value goes back into the agent's context.

use crate::codex::codex_model;
use crate::core::Core;
use crate::state::*;
use rquickjs::{Context, Function, Runtime};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

pub const MAX_DEPTH: u8 = 1;
const DEFAULT_TIER: &str = "medium";
const RETURN_CAP: usize = 4000;
const FINAL_CAP: usize = 16_000;
const RUN_LIMIT: Duration = Duration::from_secs(1500);

pub struct Endpoint {
    pub port: u16,
    tokens: Mutex<HashMap<String, String>>,
    /// Owner-only folder for Claude's MCP config files, so tokens never appear in `ps` output.
    dir: std::path::PathBuf,
}

impl Endpoint {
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

    /// Write this thread's Claude MCP config to a 0600 file and return its path.
    pub fn claude_config_file(&self, thread: &str) -> Result<std::path::PathBuf, String> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
        let cfg = json!({"mcpServers": {"leo": {"type": "http", "url": self.url(), "headers": {"Authorization": format!("Bearer {}", self.token_for(thread))}}}});
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|e| format!("Could not prepare delegation: {e}"))?;
        let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
        let path = self.dir.join(format!("{thread}.json"));
        let _ = std::fs::remove_file(&path);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| f.write_all(cfg.to_string().as_bytes()))
            .map_err(|e| format!("Could not prepare delegation: {e}"))?;
        Ok(path)
    }

    pub fn codex_config(&self, thread: &str) -> Value {
        json!({"url": self.url(), "http_headers": {"Authorization": format!("Bearer {}", self.token_for(thread))}, "default_tools_approval_mode": "approve", "tool_timeout_sec": 1800})
    }

    fn thread_for(&self, auth: Option<&str>) -> Option<String> {
        let tok = auth?.strip_prefix("Bearer ")?;
        self.tokens.lock().unwrap().get(tok).cloned()
    }
}

pub fn start(core: &Arc<Core>, dir: std::path::PathBuf) -> Result<(), String> {
    let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| format!("Delegation is off: could not open a local port ({e})"))?;
    let port = server.server_addr().to_ip().map(|a| a.port()).ok_or("Delegation is off: no local port")?;
    let _ = std::fs::remove_dir_all(&dir);
    let _ = core.mcp.set(Endpoint { port, tokens: Mutex::new(HashMap::new()), dir });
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
    match handle(&core, &thread, &msg) {
        None => {
            let _ = req.respond(Response::empty(202));
        }
        Some(out) => {
            let header = Header::from_bytes("Content-Type", "application/json").unwrap();
            let _ = req.respond(Response::from_string(out.to_string()).with_header(header));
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
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": [tool_definition()]})),
        "tools/call" if msg["params"]["name"] == "leo_run" => {
            let code = msg["params"]["arguments"]["code"].as_str().unwrap_or_default();
            Ok(match run(core, thread, code) {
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
  /** Start a worker on this project and return its id. Only leads can delegate.
   *  The worker sees only `task`. State the objective, scope, output and acceptance check.
   *  Use small only for checkable mechanical work (searches, renames, test runs).
   *  Medium is the default for normal multi-file work. Use large for design, unknown-cause
   *  debugging, security-sensitive work, or work a smaller tier already failed.
   *  The lead runs the acceptance check after the worker returns. On failure, retry once with
   *  a fresh worker one tier up (large is the ceiling). Replace the transcript with a short
   *  verified summary of files touched, the error and what was tried. If Codex hit a usage
   *  or rate limit, pass provider: "claude" on retry. */
  delegate(o: { task: string; tier?: "small" | "medium" | "large"; provider?: "claude" | "codex" }): string;
  /** Block until the worker finishes or `seconds` pass (default 600, max 1500). */
  wait(id: string, seconds?: number): Result;
  /** Block until every worker finishes or `seconds` pass. */
  waitAll(ids: string[], seconds?: number): Result[];
  status(id: string): Result;
  /** Stop a worker and its own workers. */
  cancel(id: string): void;
};
type Result = { id: string; name: string; status: "running" | "waiting_approval" | "done" | "failed" | "cancelled"; final: string | null };
declare function print(...values: unknown[]): void;"#;

fn tool_definition() -> Value {
    json!({
        "name": "leo_run",
        "description": format!(
            "Run a short JavaScript program to coordinate workers. Skip leo_run and delegation for trivial \
             or single-step tasks. Favor read-heavy delegation over parallel writes. For long jobs, delegate \
             and return the ids, then wait in a later call. Filter and merge results in JavaScript. Returned \
             text and print() output share a {RETURN_CAP}-byte cap. JavaScript has no filesystem or network access.\n\n{API}\n\n\
             Example:\nconst ids = [\"src/a.rs\", \"src/b.rs\"].map(f => leo.delegate({{ task: `List TODOs in ${{f}} as file:line. Read only that file. The lead will compare the list to rg -n TODO.`, tier: \"small\" }}));\n\
             const rs = leo.waitAll(ids);\nreturn rs.map(r => r.status === \"done\" ? r.final : `${{r.id}}: ${{r.status}}`).join(\"\\n\");"
        ),
        "inputSchema": {"type": "object", "properties": {"code": {"type": "string", "description": "JavaScript function body; use `return` for the result"}}, "required": ["code"]},
    })
}

fn route<'a>(tier: &str, provider: Option<Provider>, codex_model: &'a str) -> Result<(Provider, &'a str, &'static str), String> {
    Ok(match (tier, provider) {
        ("small", None | Some(Provider::Codex)) => (Provider::Codex, codex_model, "high"),
        ("medium", Some(Provider::Codex)) => (Provider::Codex, codex_model, "medium"),
        ("large", Some(Provider::Codex)) => (Provider::Codex, codex_model, "high"),
        ("large", None | Some(Provider::Claude)) => (Provider::Claude, "claude-opus-5-5", "high"),
        ("small", Some(Provider::Claude)) => (Provider::Claude, "claude-haiku-5-5", "medium"),
        ("medium", None | Some(Provider::Claude)) => (Provider::Claude, "claude-sonnet-5-5", "medium"),
        (t, _) => return Err(format!("unknown tier {t:?}; use small, medium or large")),
    })
}

fn use_claude_fallback(routed: Provider, forced: Option<Provider>, used_percent: Option<f64>, threshold: u8) -> bool {
    threshold > 0 && routed == Provider::Codex && forced.is_none() && used_percent.is_some_and(|used| used >= threshold as f64)
}

pub fn delegate(core: &Arc<Core>, parent: &str, task: &str, tier: &str, provider: Option<Provider>) -> Result<String, String> {
    if task.trim().is_empty() {
        return Err("task is empty".into());
    }
    let (project, used_percent, threshold) = {
        let st = core.lock();
        let p = st.thread(parent).ok_or("parent thread is gone")?;
        if p.is_worker() || p.depth >= MAX_DEPTH {
            return Err(format!("workers cannot delegate further (depth limit {MAX_DEPTH})"));
        }
        let max_workers = st.settings.max_workers.max(1);
        if st.children(parent).filter(|c| c.busy()).count() >= max_workers {
            return Err(format!("at most {max_workers} workers can run at once; wait for one first"));
        }
        (p.project.clone(), st.codex_limits.as_ref().map(|limits| limits.used_percent), st.settings.codex_fallback)
    };
    let resolved_model = match (tier, provider) {
        ("small", None | Some(Provider::Codex)) => codex_model(core, "small"),
        ("medium", Some(Provider::Codex)) => codex_model(core, "mid"),
        ("large", Some(Provider::Codex)) => codex_model(core, "top"),
        _ => "default".into(),
    };
    let (prov, model, effort) = route(tier, provider, &resolved_model)?;
    let (prov, model, effort) = if use_claude_fallback(prov, provider, used_percent, threshold) {
        route(tier, Some(Provider::Claude), &resolved_model)?
    } else {
        (prov, model, effort)
    };
    let child = core.new_thread(&project, prov, model, Some(parent));
    core.edit(&child, |t| {
        t.effort = Some(effort.into());
        t.tier = Some(tier.into());
    });
    core.edit(parent, |t| {
        let mut i = Item::new(Kind::Child { thread: child.clone() }, task.lines().next().unwrap_or(task));
        i.detail = format!("{} · {tier}", prov.name());
        t.items.push(i);
    });
    core.send(&child, task);
    Ok(child)
}

fn result_of(core: &Core, id: &str, cap: usize) -> Value {
    let st = core.lock();
    let Some(t) = st.thread(id) else { return json!({"id": id, "status": "failed", "final": "no such worker"}) };
    let status = match t.status {
        Status::Running => "running",
        Status::WaitingApproval => "waiting_approval",
        Status::Stopping => "stopping",
        Status::Idle => "done",
        Status::Failed => "failed",
        Status::Cancelled => "cancelled",
    };
    let fin = t.final_text.as_deref().or_else(|| {
        (t.status == Status::Failed).then(|| t.items.iter().rev().find(|i| i.kind == Kind::Notice).map(|i| i.text.as_str())).flatten()
    });
    let fin = fin.map(|f| {
        if f.len() <= cap {
            return f.to_string();
        }
        let marker = format!("\n… truncated; full answer in thread {}", t.name);
        let marker = &marker[..marker.floor_char_boundary(cap)];
        let end = f.floor_char_boundary(cap - marker.len());
        format!("{}{marker}", &f[..end])
    });
    json!({"id": id, "name": t.name, "status": status, "final": fin})
}

fn owned_child(core: &Core, parent: &str, id: &str) -> Result<(), String> {
    let st = core.lock();
    if st.descendants(parent).iter().any(|d| d == id) { Ok(()) } else { Err(format!("{id} is not one of your workers")) }
}

fn wait_ids(core: &Core, parent: &str, ids: &[String], seconds: f64) -> Result<Vec<Value>, String> {
    for id in ids {
        owned_child(core, parent, id)?;
    }
    let secs = if seconds.is_finite() && seconds > 0.0 { seconds.min(RUN_LIMIT.as_secs_f64()) } else { 600.0 };
    core.wait_until(Duration::from_secs_f64(secs), |st| ids.iter().all(|id| st.thread(id).is_none_or(|t| t.status != Status::Running)));
    // Leave room for newlines when the results are joined.
    let share = (RETURN_CAP + 1) / ids.len().max(1);
    let cap = share.saturating_sub(1).max(500);
    Ok(ids.iter().map(|id| result_of(core, id, cap)).collect())
}

/// Execute agent-written JavaScript with the `leo` API bound to the calling thread.
pub fn run(core: &Arc<Core>, thread: &str, code: &str) -> Result<String, String> {
    let rt = Runtime::new().map_err(|e| e.to_string())?;
    rt.set_memory_limit(64 << 20);
    let deadline = Instant::now() + RUN_LIMIT;
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
    let ctx = Context::full(&rt).map_err(|e| e.to_string())?;
    let logs: Arc<Mutex<Vec<String>>> = Arc::default();
    ctx.with(|ctx| {
        let g = ctx.globals();
        let host = |f: Box<dyn Fn(Value) -> Result<Value, String>>| {
            Function::new(ctx.clone(), move |arg: String| -> rquickjs::Result<String> {
                let v = serde_json::from_str(&arg).unwrap_or(Value::Null);
                match f(v) {
                    Ok(out) => Ok(json!({"ok": out}).to_string()),
                    Err(e) => Ok(json!({"err": e}).to_string()),
                }
            })
        };
        let (c, t) = (core.clone(), thread.to_string());
        g.set(
            "__delegate",
            host(Box::new(move |v| {
                let provider = match v["provider"].as_str() {
                    Some("claude") => Some(Provider::Claude),
                    Some("codex") => Some(Provider::Codex),
                    None => None,
                    Some(p) => return Err(format!("unknown provider {p:?}")),
                };
                delegate(&c, &t, v["task"].as_str().unwrap_or_default(), v["tier"].as_str().unwrap_or(DEFAULT_TIER), provider)
                    .map(Value::from)
            })),
        )?;
        let (c, t) = (core.clone(), thread.to_string());
        g.set(
            "__wait",
            host(Box::new(move |v| {
                let ids: Vec<String> = v["ids"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
                wait_ids(&c, &t, &ids, v["seconds"].as_f64().unwrap_or(0.0)).map(Value::from)
            })),
        )?;
        let (c, t) = (core.clone(), thread.to_string());
        g.set(
            "__status",
            host(Box::new(move |v| {
                let id = v.as_str().unwrap_or_default();
                owned_child(&c, &t, id)?;
                Ok(result_of(&c, id, FINAL_CAP / 4))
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
        let l = logs.clone();
        g.set(
            "__print",
            Function::new(ctx.clone(), move |s: String| {
                // Budget print() output before keeping it; the QuickJS heap limit does not cover it.
                let mut logs = l.lock().unwrap();
                let used: usize = logs.iter().map(String::len).sum();
                if used < RETURN_CAP {
                    logs.push(truncate(&s, RETURN_CAP - used));
                }
            }),
        )?;
        ctx.eval::<(), _>(PRELUDE)
    })
    .map_err(|e: rquickjs::Error| e.to_string())?;
    let wrapped = format!("JSON.stringify((function(){{\n{code}\n}})()) ?? \"undefined\"");
    let out = ctx.with(|ctx| match ctx.eval::<String, _>(wrapped) {
        Ok(s) => Ok(s),
        Err(rquickjs::Error::Exception) => {
            let e = ctx.catch();
            let msg = e
                .as_exception()
                .map(|x| format!("{}\n{}", x.message().unwrap_or_default(), x.stack().unwrap_or_default()))
                .unwrap_or_else(|| format!("{e:?}"));
            Err(format!("Error: {}", msg.trim()))
        }
        Err(e) => Err(format!("Error: {e}")),
    });
    let printed = logs.lock().unwrap().join("\n");
    let text = match out {
        Ok(v) => {
            let v = serde_json::from_str::<Value>(&v).ok().and_then(|x| x.as_str().map(str::to_string)).unwrap_or(v);
            if printed.is_empty() { v } else { format!("{printed}\n{v}") }
        }
        Err(e) => return Err(truncate(&if printed.is_empty() { e } else { format!("{printed}\n{e}") }, RETURN_CAP)),
    };
    Ok(truncate(&text, RETURN_CAP))
}

const PRELUDE: &str = r#"
const __call = (f, a) => { const r = JSON.parse(f(JSON.stringify(a === undefined ? null : a))); if ('err' in r) throw new Error(r.err); return r.ok; };
const leo = Object.freeze({
  delegate: (o) => __call(__delegate, o),
  wait: (id, seconds) => __call(__wait, { ids: [id], seconds })[0],
  waitAll: (ids, seconds) => __call(__wait, { ids, seconds }),
  status: (id) => __call(__status, id),
  cancel: (id) => { __call(__cancel, id); },
});
const print = (...xs) => __print(xs.map(x => typeof x === 'string' ? x : JSON.stringify(x)).join(' '));
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    struct TestDir(std::path::PathBuf);

    impl TestDir {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("leo-mcp-{}", uuid::Uuid::new_v4())))
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn core() -> (Arc<Core>, TestDir) {
        let dir = TestDir::new();
        (Core::new(Store::open(dir.0.clone()), || {}), dir)
    }

    fn parent(core: &Arc<Core>, depth: u8) -> String {
        let p = core.open_project("/tmp");
        let t = core.new_thread(&p, Provider::Claude, "default", None);
        core.edit(&t, |th| th.depth = depth);
        t
    }

    #[test]
    fn routing_table() {
        use Provider::{Claude, Codex};
        for (tier, provider, resolved, expected) in [
            ("small", None, "cheap-id", (Codex, "cheap-id", "high")),
            (DEFAULT_TIER, None, "mid-id", (Claude, "claude-sonnet-5-5", "medium")),
            ("large", None, "top-id", (Claude, "claude-opus-5-5", "high")),
            ("small", Some(Claude), "cheap-id", (Claude, "claude-haiku-5-5", "medium")),
            ("medium", Some(Claude), "mid-id", (Claude, "claude-sonnet-5-5", "medium")),
            ("large", Some(Claude), "top-id", (Claude, "claude-opus-5-5", "high")),
            ("small", Some(Codex), "cheap-id", (Codex, "cheap-id", "high")),
            ("medium", Some(Codex), "mid-id", (Codex, "mid-id", "medium")),
            ("large", Some(Codex), "top-id", (Codex, "top-id", "high")),
            ("small", None, "default", (Codex, "default", "high")),
        ] {
            assert_eq!(route(tier, provider, resolved).unwrap(), expected);
        }
        assert!(route("huge", None, "default").is_err());
    }

    #[test]
    fn codex_quota_fallback_respects_provider_override() {
        use Provider::{Claude, Codex};
        assert!(use_claude_fallback(Codex, None, Some(90.0), 90));
        assert!(!use_claude_fallback(Codex, None, Some(89.9), 90));
        assert!(!use_claude_fallback(Codex, None, None, 90));
        assert!(!use_claude_fallback(Codex, Some(Codex), Some(100.0), 90));
        assert!(!use_claude_fallback(Claude, None, Some(100.0), 90));
        assert!(!use_claude_fallback(Codex, None, Some(100.0), 0), "0 turns the fallback off");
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
        assert!(big.len() < RETURN_CAP + 64 && big.contains("truncated"));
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

    #[test]
    fn delegation_limits() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let project = c.lock().thread(&t).unwrap().project.clone();
        let worker = c.new_thread(&project, Provider::Claude, "default", Some(&t));
        assert_eq!(c.lock().thread(&worker).unwrap().depth, 1);
        let e = run(&c, &worker, "return leo.delegate({task: 'x'})").unwrap_err();
        assert!(e.contains("depth limit"), "{e}");
        assert!(run(&c, &t, "return leo.delegate({task: 'x', tier: 'huge'})").unwrap_err().contains("unknown tier"));
        assert!(run(&c, &t, "return leo.status('someone-else')").unwrap_err().contains("not one of your workers"));
        for _ in 0..Settings::default().max_workers {
            let child = c.new_thread(&project, Provider::Codex, "default", Some(&t));
            c.edit(&child, |x| x.status = Status::Running);
        }
        assert!(delegate(&c, &t, "x", "small", None).unwrap_err().contains("at most"));
    }

    #[test]
    fn wait_times_out_and_reports_status() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let project = c.lock().thread(&t).unwrap().project.clone();
        let child = c.new_thread(&project, Provider::Codex, "default", Some(&t));
        c.edit(&child, |x| x.status = Status::Running);
        let started = Instant::now();
        let r = wait_ids(&c, &t, &[child.clone()], 0.2).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert_eq!(r[0]["status"], "running");
        let c2 = c.clone();
        let ch = child.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            c2.edit(&ch, |x| x.status = Status::Running);
            c2.turn_done(&ch, Some("all done".into()));
        });
        let r = wait_ids(&c, &t, &[child], 5.0).unwrap();
        assert_eq!(r[0]["status"], "done");
        assert_eq!(r[0]["final"], "all done");
    }

    #[test]
    fn wait_all_keeps_both_worker_finals() {
        let (c, _dir) = core();
        let t = parent(&c, 0);
        let project = c.lock().thread(&t).unwrap().project.clone();
        let first = c.new_thread(&project, Provider::Codex, "default", Some(&t));
        let second = c.new_thread(&project, Provider::Codex, "default", Some(&t));
        c.turn_done(&first, Some(format!("first worker: {}", "é".repeat(3000))));
        c.turn_done(&second, Some(format!("second worker: {}", "b".repeat(3000))));
        let ids = json!([first, second]);
        let reply = run(&c, &t, &format!("return leo.waitAll({ids}).map(r => r.final).join('\\n')")).unwrap();
        assert!(reply.len() <= RETURN_CAP);
        assert!(reply.starts_with("first worker:") && reply.contains("\nsecond worker:"));
        assert_eq!(reply.matches("… truncated; full answer in thread ").count(), 2);
    }

    #[test]
    fn http_rejects_unknown_token() {
        let (c, _dir) = core();
        let dir = TestDir::new();
        start(&c, dir.0.clone()).unwrap();
        let path = c.mcp.get().unwrap().claude_config_file("t1").unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&dir.0).unwrap().permissions().mode() & 0o777, 0o700);
        let port = c.mcp.get().unwrap().port;
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        write!(s, "POST /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer nope\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 401"), "{out}");
    }
}

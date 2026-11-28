use crate::core::{Core, kill_group, spawn, with_stderr};
use crate::state::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::ChildStdin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(test)]
const IDLE_REAP: Duration = Duration::from_secs(600);

pub struct Proc {
    pid: u32,
    stdin: Mutex<ChildStdin>,
    last_used: Mutex<Instant>,
    /// Text item currently being streamed, if any.
    streaming: Mutex<Option<String>>,
    /// Set when the user stops the turn, so its error result reads as a stop.
    stopping: std::sync::atomic::AtomicBool,
}

impl Proc {
    fn write(&self, v: &Value) -> Result<(), String> {
        let mut w = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
        writeln!(w, "{v}").and_then(|_| w.flush()).map_err(|e| format!("Claude stopped accepting input: {e}"))
    }
}

pub fn args(t: &Thread, mcp_config: Option<&std::path::Path>, rtk: bool) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompts",
        "host",
        "--permission-prompt-tool",
        "stdio",
        // Explicit, so a user-level defaultMode (auto, bypass) can't pre-approve commands
        // before leo's own check and sandbox rules see them.
        "--permission-mode",
        "default",
    ]
    .map(String::from)
    .into();
    if t.model != "default" {
        a.extend(["--model".into(), t.model.clone()]);
    }
    if let Some(s) = &t.session {
        a.extend(["--resume".into(), s.clone()]);
    }
    if let Some(path) = mcp_config {
        a.extend(["--mcp-config".into(), path.to_string_lossy().into_owned()]);
    }
    // Bash runs in Claude's OS sandbox (writes confined to the project); every command still
    // reaches leo, which answers in Auto mode unless crate::safety flags it.
    let mut settings = json!({"sandbox": {"enabled": true, "autoAllowBashIfSandboxed": false}});
    if t.is_worker() {
        if let Some(effort) = &t.effort {
            a.extend(["--effort".into(), effort.clone()]);
        }
        // Lean worker: none of the user's MCP servers or personal settings in its context.
        a.extend(["--strict-mcp-config".into(), "--setting-sources".into(), "project".into()]);
        if rtk {
            settings["hooks"] = json!({"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "rtk hook claude"}]}]});
        }
    } else {
        settings["promptCacheTtl"] = json!("1h");
        settings["idleCompaction"] = json!(false);
    }
    a.extend(["--settings".into(), settings.to_string()]);
    a
}

fn ensure(core: &Arc<Core>, id: &str) -> Result<Arc<Proc>, String> {
    if let Some(p) = core.claude.lock().unwrap().get(id) {
        return Ok(p.clone());
    }
    let (t, cwd) = {
        let st = core.lock();
        let t = st.thread(id).ok_or("thread is gone")?.clone();
        let cwd = st.project(&t.project).map(|p| p.path.clone()).ok_or("project is gone")?;
        (t, cwd)
    };
    let cfg = match core.mcp.get() {
        Some(m) => Some(m.claude_config_file(id)?),
        None => None,
    };
    let a = args(&t, cfg.as_deref(), crate::env::which("rtk"));
    let (mut child, stderr) = spawn(core, "claude", &a, &cwd, &[("MCP_TOOL_TIMEOUT", "1800000".into())])?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let proc = Arc::new(Proc {
        pid: child.id(),
        stdin: Mutex::new(child.stdin.take().ok_or("no stdin")?),
        last_used: Mutex::new(Instant::now()),
        streaming: Mutex::new(None),
        stopping: Default::default(),
    });
    core.claude.lock().unwrap().insert(id.to_string(), proc.clone());
    let (core2, id2, proc2) = (core.clone(), id.to_string(), proc.clone());
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                handle(&core2, &id2, &proc2, &v);
            }
        }
        let _ = child.wait();
        core2.remove_pid(proc2.pid);
        let mine = {
            let mut map = core2.claude.lock().unwrap();
            let mine = map.get(&id2).is_some_and(|p| Arc::ptr_eq(p, &proc2));
            if mine {
                map.remove(&id2);
            }
            mine
        };
        let gone = session_missing(&stderr.lock().unwrap_or_else(|e| e.into_inner()));
        if mine && gone {
            core2.edit(&id2, |t| t.session = None);
        }
        let busy = core2.lock().thread(&id2).is_some_and(|t| t.busy());
        if mine && busy {
            let base = if gone {
                "Claude could not find the earlier conversation, so the next send starts fresh"
            } else {
                "Claude stopped during this turn. Send again to continue"
            };
            core2.turn_failed(&id2, &with_stderr(base, &stderr));
        }
    });
    let init = json!({"type": "control_request", "request_id": uuid::Uuid::new_v4().to_string(), "request": {"subtype": "initialize"}});
    if let Err(e) = proc.write(&init) {
        // The reader thread sees EOF, reaps the child and clears the map entry.
        kill_group(proc.pid);
        return Err(e);
    }
    Ok(proc)
}

pub fn send(core: &Arc<Core>, id: &str, text: &str) -> Result<(), String> {
    let p = ensure(core, id)?;
    *p.last_used.lock().unwrap() = Instant::now();
    p.write(&json!({"type": "user", "message": {"role": "user", "content": text}}))
}

pub fn interrupt(core: &Arc<Core>, id: &str) {
    let p = core.claude.lock().unwrap().get(id).cloned();
    if let Some(p) = p {
        p.stopping.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = p.write(
            &json!({"type": "control_request", "request_id": uuid::Uuid::new_v4().to_string(), "request": {"subtype": "interrupt"}}),
        );
    }
}

/// Approve with the original tool input echoed back, as Claude requires.
pub fn answer(core: &Arc<Core>, id: &str, request: &str, allow: bool) {
    let input = INPUTS.lock().unwrap().remove(request);
    let p = core.claude.lock().unwrap().get(id).cloned();
    if let Some(p) = p {
        let _ = p.write(&permission_response(request, allow, input.as_ref()));
    }
}

fn permission_response(request: &str, allow: bool, input: Option<&Value>) -> Value {
    if allow {
        control_response(request, json!({"behavior": "allow", "updatedInput": input.cloned().unwrap_or(json!({}))}))
    } else {
        deny_response(request, "The user denied this action.")
    }
}

fn deny_response(request: &str, message: &str) -> Value {
    control_response(request, json!({"behavior": "deny", "message": message}))
}

fn control_response(request: &str, response: Value) -> Value {
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": request, "response": response}})
}

/// Pending tool inputs, needed because Claude expects `updatedInput` echoed back on allow.
static INPUTS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, Value>>> = std::sync::LazyLock::new(Default::default);

fn handle(core: &Arc<Core>, id: &str, proc: &Proc, v: &Value) {
    for ev in events(v) {
        match ev {
            Ev::Session(s) => {
                core.edit(id, |t| t.session = Some(s));
                core.checkpoint(id);
            }
            Ev::TextDelta(d) => {
                let mut cur = proc.streaming.lock().unwrap();
                let item_id = cur.get_or_insert_with(|| uuid::Uuid::new_v4().to_string()).clone();
                core.edit(id, |t| match t.item_mut(&item_id) {
                    Some(i) => i.text.push_str(&d),
                    None => {
                        let mut i = Item::new(Kind::Assistant, d);
                        i.id = item_id;
                        i.done = false;
                        t.items.push(i);
                    }
                });
            }
            Ev::Text(full) => {
                let streamed = proc.streaming.lock().unwrap().take();
                core.edit(id, |t| match streamed.and_then(|s| t.item_mut(&s).map(|i| i.id.clone())) {
                    Some(sid) => {
                        let i = t.item_mut(&sid).unwrap();
                        i.text = full;
                        i.done = true;
                    }
                    None => t.items.push(Item::new(Kind::Assistant, full)),
                });
            }
            Ev::ToolUse { id: tid, name, input } => core.edit(id, |t| {
                let mut i = Item::new(Kind::Tool, tool_summary(&name, &input));
                i.id = tid;
                i.detail = serde_json::to_string_pretty(&input).unwrap_or_default();
                i.done = false;
                t.items.push(i);
            }),
            Ev::ToolResult { id: tid, output } => core.edit(id, |t| {
                if let Some(i) = t.item_mut(&tid) {
                    i.detail = truncate(&format!("{}\n\n{}", i.detail, output), 8192);
                    i.done = true;
                }
            }),
            Ev::Permission { request, name, input } => {
                let cwd = {
                    let st = core.lock();
                    st.thread(id).and_then(|t| st.project(&t.project)).map(|p| p.path.clone()).unwrap_or_default()
                };
                if name == "AskUserQuestion" {
                    let msg = "No one can answer questions here. Decide, state your assumption in your reply, and continue.";
                    let _ = proc.write(&deny_response(&request, msg));
                    continue;
                }
                if !crate::safety::needs_person(&name, &input, &cwd) {
                    let _ = proc.write(&permission_response(&request, true, Some(&input)));
                    continue;
                }
                INPUTS.lock().unwrap().insert(request.clone(), input.clone());
                core.edit(id, |t| {
                    let mut i = Item::new(Kind::Approval { request, answer: None }, approval_title(&name));
                    i.detail = tool_summary(&name, &input);
                    t.items.push(i);
                    t.status = Status::WaitingApproval;
                });
            }
            Ev::Usage { input, cached, output } => core.edit(id, |t| {
                t.usage.input = t.usage.input.saturating_add(input);
                t.usage.cached = t.usage.cached.saturating_add(cached);
                t.usage.output = t.usage.output.saturating_add(output);
                t.usage.turns = t.usage.turns.saturating_add(1);
            }),
            Ev::Result { text, error } => {
                *proc.last_used.lock().unwrap() = Instant::now();
                proc.streaming.lock().unwrap().take();
                let stopped = proc.stopping.swap(false, std::sync::atomic::Ordering::Relaxed);
                match error {
                    Some(_) if stopped => {
                        core.edit(id, |t| t.items.push(Item::new(Kind::Notice, "Stopped")));
                        core.turn_done(id, text);
                    }
                    Some(e) if session_missing(&e) => {
                        core.edit(id, |t| t.session = None);
                        core.turn_failed(id, &format!("{e}. The earlier conversation is gone, so the next send starts fresh"));
                    }
                    Some(e) => core.turn_failed(id, &e),
                    None => core.turn_done(id, text),
                }
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Ev {
    Session(String),
    TextDelta(String),
    Text(String),
    ToolUse { id: String, name: String, input: Value },
    ToolResult { id: String, output: String },
    Permission { request: String, name: String, input: Value },
    Usage { input: u64, cached: u64, output: u64 },
    Result { text: Option<String>, error: Option<String> },
}

/// Normalize one stream-json line into zero or more events.
pub fn events(v: &Value) -> Vec<Ev> {
    let s = |p: &str| v.pointer(p).and_then(Value::as_str).map(str::to_string);
    match v["type"].as_str() {
        Some("system") if v["subtype"] == "init" => s("/session_id").map(Ev::Session).into_iter().collect(),
        Some("stream_event") => {
            let e = &v["event"];
            if e["type"] == "content_block_delta" && e["delta"]["type"] == "text_delta" {
                e["delta"]["text"].as_str().map(|t| Ev::TextDelta(t.into())).into_iter().collect()
            } else {
                vec![]
            }
        }
        Some("assistant") => v["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| match b["type"].as_str()? {
                "text" => Some(Ev::Text(b["text"].as_str()?.into())),
                "tool_use" => {
                    Some(Ev::ToolUse { id: b["id"].as_str()?.into(), name: b["name"].as_str()?.into(), input: b["input"].clone() })
                }
                _ => None,
            })
            .collect(),
        Some("user") => v["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                if b["type"] != "tool_result" {
                    return None;
                }
                let output = match &b["content"] {
                    Value::String(s) => s.clone(),
                    Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                    _ => String::new(),
                };
                Some(Ev::ToolResult { id: b["tool_use_id"].as_str()?.into(), output })
            })
            .collect(),
        Some("control_request") if v["request"]["subtype"] == "can_use_tool" => vec![Ev::Permission {
            request: s("/request_id").unwrap_or_default(),
            name: s("/request/tool_name").unwrap_or_default(),
            input: v["request"]["input"].clone(),
        }],
        Some("result") => {
            let failed = v["is_error"].as_bool().unwrap_or(false) || v["subtype"].as_str().is_some_and(|s| s.starts_with("error"));
            let text = s("/result");
            let error = failed.then(|| failure_text(v, text.as_deref()));
            let tokens = |name: &str| v["usage"][name].as_u64().unwrap_or_default();
            vec![
                Ev::Usage {
                    input: tokens("input_tokens").saturating_add(tokens("cache_creation_input_tokens")),
                    cached: tokens("cache_read_input_tokens"),
                    output: tokens("output_tokens"),
                },
                Ev::Result { error, text: if failed { None } else { text } },
            ]
        }
        _ => vec![],
    }
}

fn session_missing(s: &str) -> bool {
    let s = s.to_lowercase();
    s.contains("no conversation found") || s.contains("session not found")
}

/// Failure text for an error `result`: its text, `errors[]` and subtype, with a hint for limits and sign-in.
fn failure_text(v: &Value, text: Option<&str>) -> String {
    let errors: Vec<&str> = v["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let errors: String = errors.join("; ").chars().take(300).collect();
    let mut body = [text.unwrap_or(""), errors.as_str()].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(": ");
    if body.is_empty() {
        body = "Claude ended the turn with an error".into();
    }
    if let Some(sub) = v["subtype"].as_str().filter(|s| !s.is_empty()) {
        body = format!("{body} ({sub})");
    }
    let low = body.to_lowercase();
    if ["rate limit", "rate_limit", "usage limit", "429"].iter().any(|k| low.contains(k)) {
        format!("Usage limit reached: {body}")
    } else if ["authentication", "login", "401"].iter().any(|k| low.contains(k)) {
        format!("Claude is signed out. Sign in from Settings, then send again: {body}")
    } else {
        body
    }
}

pub fn tool_summary(name: &str, input: &Value) -> String {
    let field = ["command", "file_path", "path", "pattern", "url", "query", "description"].iter().find_map(|k| input[*k].as_str());
    match field {
        Some(f) => format!("{name} {}", f.lines().next().unwrap_or("")),
        None => name.to_string(),
    }
}

fn approval_title(name: &str) -> String {
    match name {
        "Bash" => "Run a command".into(),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => "Edit a file".into(),
        "WebFetch" | "WebSearch" => "Use the web".into(),
        n => format!("Use {n}"),
    }
}

pub fn start_reaper(core: &Arc<Core>) {
    let weak = Arc::downgrade(core);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(60));
            let Some(core) = weak.upgrade() else { return };
            let limit = Duration::from_secs(core.lock().settings.idle_minutes.max(1) * 60);
            let idle: Vec<(String, u32)> = {
                let st = core.lock();
                core.claude
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(id, p)| should_reap(p.last_used.lock().unwrap().elapsed(), limit, st.thread(id).is_some_and(|t| t.busy())))
                    .map(|(id, p)| (id.clone(), p.pid))
                    .collect()
            };
            core.collect_garbage(Duration::from_secs(300));
            crate::codex::reap_idle(&core, limit);
            for (id, pid) in idle {
                // Re-check under both locks: a send may have reused this process since the snapshot.
                let st = core.lock();
                let mut map = core.claude.lock().unwrap();
                let still_idle = map.get(&id).is_some_and(|p| {
                    p.pid == pid && should_reap(p.last_used.lock().unwrap().elapsed(), limit, st.thread(&id).is_some_and(|t| t.busy()))
                });
                if still_idle {
                    map.remove(&id);
                    kill_group(pid);
                }
            }
        }
    });
}

pub fn should_reap(idle_for: Duration, limit: Duration, busy: bool) -> bool {
    !busy && idle_for >= limit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<Value> {
        include_str!("../tests/fixtures/claude.jsonl").lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    #[test]
    fn parses_captured_stream() {
        let evs: Vec<Ev> = fixture().iter().flat_map(events).collect();
        assert!(matches!(evs.first(), Some(Ev::Session(_))));
        assert!(evs.iter().any(|e| matches!(e, Ev::TextDelta(_))));
        assert!(evs.iter().any(|e| matches!(e, Ev::ToolUse { name, .. } if name == "Bash")));
        assert!(evs.iter().any(|e| matches!(e, Ev::Permission { name, .. } if name == "Bash")));
        assert!(evs.iter().any(|e| matches!(e, Ev::ToolResult { .. })));
        assert!(matches!(evs.last(), Some(Ev::Result { error: None, text: Some(_) })));
    }

    #[test]
    fn parses_result_usage() {
        let result = fixture().into_iter().find(|v| v["type"] == "result").unwrap();
        assert_eq!(events(&result)[0], Ev::Usage { input: 24_757, cached: 77_826, output: 294 });
    }

    #[test]
    fn error_result_is_failure() {
        let v = json!({"type": "result", "subtype": "error_during_execution", "is_error": true});
        assert!(matches!(events(&v).last(), Some(Ev::Result { error: Some(_), text: None })));
    }

    #[test]
    fn error_result_names_cause() {
        let failure = |v: Value| match events(&v).pop() {
            Some(Ev::Result { error: Some(e), .. }) => e,
            other => panic!("{other:?}"),
        };
        let v = json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "errors": ["boom", "bang"]});
        assert_eq!(failure(v), "boom; bang (error_during_execution)");
        let v = json!({"type": "result", "subtype": "success", "is_error": true, "result": "API Error: 429 rate limit"});
        assert!(failure(v).starts_with("Usage limit reached: API Error: 429"));
        let v = json!({"type": "result", "is_error": true, "result": "Invalid authentication credentials. Please run /login"});
        assert!(failure(v).starts_with("Claude is signed out. Sign in from Settings, then send again: "));
        let v = json!({"type": "result", "is_error": true, "errors": ["x".repeat(500)]});
        assert!(failure(v).len() == 300);
        assert!(session_missing("Error: No conversation found with session ID: abc"));
    }

    #[test]
    fn worker_args_are_lean() {
        let mut t = Thread {
            id: "t".into(),
            name: String::new(),
            project: "p".into(),
            parent: Some("parent".into()),
            title: String::new(),
            provider: Provider::Claude,
            model: "haiku".into(),
            effort: Some("medium".into()),
            tier: None,
            status: Status::Idle,
            session: Some("s".into()),
            depth: 1,
            final_text: None,
            usage: Default::default(),
            items: vec![],
            loaded: true,
            touched: None,
        };
        let a = args(&t, None, true);
        assert!(a.windows(2).any(|w| w == ["--resume", "s"]));
        assert!(a.windows(2).any(|w| w == ["--permission-mode", "default"]));
        assert!(a.windows(2).any(|w| w == ["--effort", "medium"]));
        assert!(a.contains(&"--strict-mcp-config".to_string()));
        assert!(a.iter().any(|x| x.contains("rtk hook claude") && x.contains("\"sandbox\"")));
        let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
        assert!(settings.get("promptCacheTtl").is_none());
        assert!(settings.get("idleCompaction").is_none());
        t.parent = None;
        let a = args(&t, None, true);
        assert!(!a.contains(&"--strict-mcp-config".to_string()));
        let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
        assert_eq!(settings["promptCacheTtl"], "1h");
        assert_eq!(settings["idleCompaction"], false);
    }

    #[test]
    fn reap_only_idle() {
        assert!(should_reap(IDLE_REAP, IDLE_REAP, false));
        assert!(!should_reap(IDLE_REAP, IDLE_REAP, true));
        assert!(!should_reap(Duration::from_secs(5), IDLE_REAP, false));
    }
}

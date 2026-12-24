//! Antigravity (`agy`) CLI adapter: one `agy -p --input-format stream-json --output-format stream-json`
//! process per active thread, mirroring `claude.rs` with `--resume`, `--model`, `--effort`, and live
//! model/quota discovery via `agy models` and `agy usage`.

use crate::core::{Core, TurnEnd, kill_group, kill_group_and_wait};
use crate::state::{Item, Kind, Question, Settings, Status, Thread, thread_dir, truncate};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CLI_TIMEOUT: Duration = Duration::from_secs(10);
const MODEL_REFRESH_SECS: u64 = 300;

pub struct AgyProc {
    pub pid: u32,
    stdin: Arc<Mutex<ChildStdin>>,
    last_used: Arc<Mutex<Instant>>,
    turn: Arc<Mutex<u64>>,
    streaming: Arc<Mutex<Option<(String, String)>>>,
}

impl AgyProc {
    fn write(&self, value: &Value) -> Result<(), String> {
        let mut w = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
        let line = serde_json::to_string(value).map_err(|e| e.to_string())?;
        w.write_all(line.as_bytes()).and_then(|_| w.write_all(b"\n")).and_then(|_| w.flush()).map_err(|e| format!("could not write to agy: {e}"))
    }
}

/// CLI arguments for an Antigravity headless stream-json session.
pub fn args(t: &Thread, settings: &Settings, leo: Option<(&Path, &Value)>) -> Vec<String> {
    let mut out = vec![
        "-p".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--output-format".into(),
        "stream-json".into(),
    ];
    if !t.model.is_empty() && t.model != "default" {
        out.extend(["--model".into(), t.model.clone()]);
    }
    if let Some(effort) = t.effort.as_deref().filter(|e| !e.is_empty() && *e != "default") {
        out.extend(["--effort".into(), effort.to_string()]);
    }
    if t.scout {
        out.extend(["--mode".into(), "plan".into()]);
    } else if settings.autonomous && !t.ask_push {
        out.extend(["--mode".into(), "auto".into()]);
    } else {
        out.extend(["--mode".into(), "accept-edits".into()]);
    }
    if let Some(session) = t.session.as_deref().filter(|s| !s.is_empty()) {
        out.extend(["--resume".into(), session.to_string()]);
    }
    if let Some((folder, rules)) = leo {
        out.extend(["--add-dir".into(), folder.display().to_string(), "--settings".into(), rules.to_string()]);
    }
    out
}

fn allowing_leo(saved: Option<&str>) -> Value {
    let saved = saved.and_then(|text| serde_json::from_str::<Value>(text).ok());
    let mut rules = saved.map(|v| v["permissions"].clone()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let mut allow = rules["allow"].as_array().cloned().unwrap_or_default();
    allow.push("mcp(leo/leo_run)".into());
    rules["allow"] = allow.into();
    json!({"permissions": rules})
}

fn with_images(text: &str, folder: Option<&Path>, images: &[String]) -> String {
    if images.is_empty() {
        return text.to_string();
    }
    let shared = folder.map(|folder| folder.join("images"));
    let paths: Vec<String> = images.iter().map(|path| {
        let copy = shared.as_ref().zip(Path::new(path).file_name()).and_then(|(dir, name)| {
            let to = dir.join(name);
            (std::fs::create_dir_all(dir).is_ok() && std::fs::copy(path, &to).is_ok()).then_some(to)
        });
        copy.map_or_else(|| path.clone(), |to| to.display().to_string())
    }).collect();
    format!("{text}\n\nThe user attached these images. Open each one with view_file:\n{}", paths.join("\n"))
}

/// Normalized events parsed from an `agy` stream-json line.
#[derive(Debug, PartialEq)]
pub enum AgyEv {
    Session(String),
    TextDelta { id: String, text: String },
    Text(String),
    ThinkingDelta(String),
    Thinking(String),
    ToolUse { id: String, name: String, input: Value },
    ToolResult { id: String, output: String, error: bool },
    Usage { input: u64, cached: u64, output: u64, context: Option<u64> },
    Result { ok: bool, text: String },
    Error(String),
}

pub fn events(v: &Value) -> Vec<AgyEv> {
    let mut out = Vec::new();
    if let Some(sid) = v["session_id"].as_str().or_else(|| v["conversation_id"].as_str()).filter(|s| !s.is_empty()) {
        out.push(AgyEv::Session(sid.to_string()));
    }
    let kind = v["type"].as_str().unwrap_or("");
    match kind {
        "system" | "init" => {}
        "stream_event" => {
            let ev = &v["event"];
            if ev["type"] == "content_block_delta" {
                let d = &ev["delta"];
                match d["type"].as_str() {
                    Some("text_delta") => {
                        if let Some(t) = d["text"].as_str() {
                            let id = format!("agy-{}", ev["index"].as_u64().unwrap_or(0));
                            out.push(AgyEv::TextDelta { id, text: t.to_string() });
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(t) = d["thinking"].as_str() {
                            out.push(AgyEv::ThinkingDelta(t.to_string()));
                        }
                    }
                    _ => {}
                }
            }
        }
        "assistant" => {
            if let Some(content) = v["message"]["content"].as_array() {
                for block in content {
                    match block["type"].as_str() {
                        Some("text") => {
                            if let Some(t) = block["text"].as_str() {
                                out.push(AgyEv::Text(t.to_string()));
                            }
                        }
                        Some("thinking") => {
                            if let Some(t) = block["thinking"].as_str() {
                                out.push(AgyEv::Thinking(t.to_string()));
                            }
                        }
                        Some("tool_use") => {
                            let id = block["id"].as_str().unwrap_or("").to_string();
                            let name = block["name"].as_str().unwrap_or("tool").to_string();
                            out.push(AgyEv::ToolUse { id, name, input: block["input"].clone() });
                        }
                        _ => {}
                    }
                }
            } else if let Some(t) = v["text"].as_str().or_else(|| v["message"]["text"].as_str()) {
                out.push(AgyEv::Text(t.to_string()));
            }
            if let Some(u) = v["message"]["usage"].as_object() {
                let input = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                let cached = u.get("cache_read_input_tokens").and_then(Value::as_u64).unwrap_or(0);
                let output = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                let ctx = Some(input.saturating_add(cached));
                if input > 0 || cached > 0 || output > 0 {
                    out.push(AgyEv::Usage { input, cached, output, context: ctx });
                }
            }
        }
        "user" => {
            if let Some(content) = v["message"]["content"].as_array() {
                for block in content.iter().filter(|b| b["type"] == "tool_result") {
                    let id = block["tool_use_id"].as_str().unwrap_or("").to_string();
                    let error = block["is_error"] == true;
                    let output = match &block["content"] {
                        Value::String(s) => s.clone(),
                        Value::Array(arr) => arr.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                        other if !other.is_null() => other.to_string(),
                        _ => String::new(),
                    };
                    out.push(AgyEv::ToolResult { id, output, error });
                }
            }
        }
        "result" => {
            let is_err = v["is_error"] == true || v["subtype"] == "error";
            let text = v["result"]
                .as_str()
                .or_else(|| v["error"].as_str())
                .or_else(|| v["message"].as_str())
                .unwrap_or("")
                .to_string();
            if let Some(u) = v["usage"].as_object() {
                let input = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                let cached = u.get("cache_read_input_tokens").and_then(Value::as_u64).unwrap_or(0);
                let output = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                if input > 0 || cached > 0 || output > 0 {
                    out.push(AgyEv::Usage { input, cached, output, context: Some(input.saturating_add(cached)) });
                }
            }
            out.push(AgyEv::Result { ok: !is_err, text });
        }
        "error" => {
            let msg = v["error"].as_str().or_else(|| v["message"].as_str()).unwrap_or("Antigravity error");
            out.push(AgyEv::Error(msg.to_string()));
        }
        _ => {}
    }
    out
}

/// Parse `agy models` stdout into `(id, display_name)` pairs.
pub fn parse_models(text: &str) -> Vec<(String, String)> {
    let mut models = Vec::new();
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        let items = v.as_array().or_else(|| v["models"].as_array());
        if let Some(list) = items {
            for item in list {
                let id = item["id"].as_str().or_else(|| item["name"].as_str()).unwrap_or("").trim();
                if !id.is_empty() {
                    let label = item["display_name"].as_str().or_else(|| item["label"].as_str()).unwrap_or(id).trim();
                    models.push((id.to_string(), label.to_string()));
                }
            }
            return models;
        }
    }
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("Fetching")
            || line.starts_with("Error:")
            || line.starts_with("Available")
            || line.starts_with("---")
        {
            continue;
        }
        let line = line.trim_start_matches(['*', '-', '•', ' ']);
        if let Some((id, label)) = line.split_once('\t').or_else(|| line.split_once("  ")) {
            let (id, label) = (id.trim(), label.trim());
            if !id.is_empty() && !id.contains(' ') {
                models.push((id.to_string(), if label.is_empty() { id.to_string() } else { label.to_string() }));
            }
        } else if !line.contains(' ') && line.chars().any(|c| c.is_ascii_alphanumeric()) {
            models.push((line.to_string(), line.to_string()));
        }
    }
    models
}

/// Parse `agy usage` percentages (best-effort; empty when signed out or unrecognized).
pub fn parse_usage(text: &str) -> Vec<(String, f64, Option<i64>)> {
    let mut limits = Vec::new();
    if let Ok(v) = serde_json::from_str::<Value>(text.trim())
        && let Some(arr) = v["windows"].as_array().or_else(|| v.as_array())
    {
        for w in arr {
            let name = w["label"].as_str().or_else(|| w["window"].as_str()).unwrap_or("plan");
            if let Some(used) = w["used_percent"].as_f64() {
                let reset = w["resets_at"].as_i64();
                limits.push((name.to_string(), used, reset));
            }
        }
        return limits;
    }
    for line in text.lines() {
        let lower = line.to_lowercase();
        if let Some(pct_idx) = line.find('%') {
            let before = line[..pct_idx].trim_end();
            let num: String = before.chars().rev().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>().chars().rev().collect();
            if let Ok(val) = num.parse::<f64>() {
                let label = if lower.contains("5h") || lower.contains("five") {
                    "5h"
                } else if lower.contains("week") || lower.contains("7d") {
                    "7d"
                } else if lower.contains("day") || lower.contains("daily") {
                    "24h"
                } else {
                    "plan"
                };
                let used = if lower.contains("remaining") || lower.contains("left") { (100.0 - val).clamp(0.0, 100.0) } else { val.clamp(0.0, 100.0) };
                limits.push((label.to_string(), used, None));
            }
        }
    }
    limits
}

/// Best-effort reset timestamp extraction from an AGY quota error message.
pub(crate) fn reset_at(why: &str, now: i64) -> Option<i64> {
    crate::claude::reset_at(why, now)
}

/// Fetch live models and quota off the UI thread; leaves fallback table intact when signed out.
pub fn load_models(core: &Arc<Core>) {
    let core = core.clone();
    std::thread::spawn(move || {
        let override_path = core.lock().settings.agy.path.clone();
        let Some(binary) = crate::env::resolve("agy", &override_path) else { return };
        if let Ok((out, stdout, _)) = crate::env::run_capped(
            Command::new(&binary).arg("models").stdin(Stdio::null()),
            CLI_TIMEOUT,
            64 * 1024,
        ) && out.success()
        {
            let text = String::from_utf8_lossy(&stdout);
            let parsed = parse_models(&text);
            if !parsed.is_empty() {
                core.update(|st| st.agy_models = parsed);
            }
        }
        if let Ok((out, stdout, _)) = crate::env::run_capped(
            Command::new(&binary).arg("usage").stdin(Stdio::null()),
            CLI_TIMEOUT,
            32 * 1024,
        ) && out.success()
        {
            let text = String::from_utf8_lossy(&stdout);
            let limits = parse_usage(&text);
            if !limits.is_empty() {
                core.update(|st| st.agy_limits = limits);
            }
        }
    });
}

fn ensure(core: &Arc<Core>, id: &str, turn: u64) -> Result<Option<Arc<AgyProc>>, String> {
    if let Some(p) = core.agy.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned() {
        *p.turn.lock().unwrap_or_else(|e| e.into_inner()) = turn;
        return Ok(Some(p));
    }
    let (thread, settings, cwd) = {
        let st = core.lock();
        let Some(t) = st.thread(id) else { return Ok(None) };
        (t.clone(), st.settings.clone(), thread_dir(&st, t))
    };
    let dir = if Path::new(&cwd).is_dir() { cwd } else { std::env::var("HOME").unwrap_or_else(|_| "/".into()) };
    let folder = core.mcp.get().map(|endpoint| endpoint.agy_config(id)).transpose()?;
    let saved = std::env::var_os("HOME").and_then(|home| std::fs::read_to_string(Path::new(&home).join(".gemini/antigravity-cli/settings.json")).ok());
    let rules = allowing_leo(saved.as_deref());
    let leo = folder.as_deref().map(|folder| (folder, &rules));
    let (mut child, stderr) = crate::core::spawn(core, "agy", &args(&thread, &settings, leo), &dir, &[])?;
    let pid = child.id();
    let stdin = Arc::new(Mutex::new(child.stdin.take().ok_or("agy stdin missing")?));
    let stdout = child.stdout.take().ok_or("agy stdout missing")?;
    let proc = Arc::new(AgyProc {
        pid,
        stdin,
        last_used: Arc::new(Mutex::new(Instant::now())),
        turn: Arc::new(Mutex::new(turn)),
        streaming: Arc::new(Mutex::new(None)),
    });
    core.agy.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), proc.clone());

    let core_out = core.clone();
    let tid = id.to_string();
    let proc_out = proc.clone();
    std::thread::spawn(move || {
        let mut answered = 0;
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else { continue };
            let cur_turn = *proc_out.turn.lock().unwrap_or_else(|e| e.into_inner());
            *proc_out.last_used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            for ev in events(&v) {
                match ev {
                    AgyEv::Session(sid) => {
                        core_out.edit_turn(&tid, cur_turn, |t| t.session = Some(sid));
                    }
                    AgyEv::TextDelta { id: block, text } => {
                        let item_id = {
                            let mut current = proc_out.streaming.lock().unwrap_or_else(|e| e.into_inner());
                            if current.as_ref().is_none_or(|(at, _)| *at != block) {
                                *current = Some((block, uuid::Uuid::new_v4().to_string()));
                            }
                            current.as_ref().map(|(_, item)| item.clone()).unwrap_or_default()
                        };
                        core_out.edit_turn(&tid, cur_turn, |t| match t.item_mut(&item_id) {
                            Some(i) => i.text.push_str(&text),
                            None => {
                                let mut i = Item::new(Kind::Assistant, text);
                                i.id = item_id;
                                i.done = false;
                                t.items.push(i);
                            }
                        });
                    }
                    AgyEv::Text(full) => {
                        let streamed = proc_out.streaming.lock().unwrap_or_else(|e| e.into_inner()).take();
                        core_out.edit_turn(&tid, cur_turn, |t| match streamed.and_then(|(_, s)| t.item_mut(&s).map(|i| i.id.clone())) {
                            Some(sid) => {
                                if let Some(i) = t.item_mut(&sid) {
                                    i.text = full;
                                    i.done = true;
                                }
                            }
                            None => t.items.push(Item::new(Kind::Assistant, full)),
                        });
                    }
                    AgyEv::ThinkingDelta(d) => {
                        core_out.edit_turn(&tid, cur_turn, |t| match t.items.last_mut().filter(|i| i.kind == Kind::Thinking && !i.done) {
                            Some(i) => i.text.push_str(&d),
                            None => {
                                let mut i = Item::new(Kind::Thinking, d);
                                i.done = false;
                                t.items.push(i);
                            }
                        });
                    }
                    AgyEv::Thinking(text) => {
                        core_out.edit_turn(&tid, cur_turn, |t| match t.items.iter_mut().find(|i| i.kind == Kind::Thinking && !i.done) {
                            Some(i) => {
                                i.text = text;
                                i.done = true;
                            }
                            None => t.items.push(Item::new(Kind::Thinking, text)),
                        });
                    }
                    AgyEv::ToolUse { id: tool_id, name, input } => {
                        let mut i = Item::new(Kind::Tool, crate::claude::tool_summary(&name, &input));
                        i.id = tool_id.clone();
                        i.detail = truncate(&serde_json::to_string_pretty(&input).unwrap_or_default(), 8192);
                        i.done = false;
                        core_out.edit_turn(&tid, cur_turn, |t| match t.item_mut(&tool_id) {
                            Some(old) => *old = i,
                            None => t.items.push(i),
                        });
                    }
                    AgyEv::ToolResult { id: tool_id, output, error } => {
                        core_out.edit_turn(&tid, cur_turn, |t| {
                            if let Some(i) = t.item_mut(&tool_id) {
                                i.done = true;
                                if error {
                                    let body = if output.is_empty() { i.detail.clone() } else { truncate(&output, 8192) };
                                    i.detail = format!("[tool failed]\n{body}");
                                } else if !output.is_empty() {
                                    i.detail = truncate(&output, 8192);
                                }
                            }
                        });
                    }
                    AgyEv::Usage { input, cached, output, context } => {
                        core_out.edit_turn(&tid, cur_turn, |t| {
                            t.usage.input = t.usage.input.saturating_add(input);
                            t.usage.cached = t.usage.cached.saturating_add(cached);
                            t.usage.output = t.usage.output.saturating_add(output);
                            if let Some(c) = context.filter(|c| *c > 0) {
                                t.context_tokens = c;
                            }
                        });
                    }
                    AgyEv::Result { ok, text } => {
                        answered = cur_turn;
                        proc_out.streaming.lock().unwrap_or_else(|e| e.into_inner()).take();
                        let end = if ok {
                            TurnEnd::Completed((!text.is_empty()).then_some(text))
                        } else {
                            TurnEnd::Failed(if text.is_empty() { "Antigravity turn failed".into() } else { text })
                        };
                        core_out.end_turn(&tid, cur_turn, end);
                    }
                    AgyEv::Error(msg) => {
                        core_out.edit_turn(&tid, cur_turn, |t| t.items.push(Item::new(Kind::Notice, msg)));
                    }
                }
            }
        }
        {
            let mut procs = core_out.agy.lock().unwrap_or_else(|e| e.into_inner());
            if procs.get(&tid).is_some_and(|p| Arc::ptr_eq(p, &proc_out)) {
                procs.remove(&tid);
            }
        }
        kill_group_and_wait(&mut child);
        core_out.update(|st| st.procs.retain(|(p, _)| *p != pid));
        let cur_turn = *proc_out.turn.lock().unwrap_or_else(|e| e.into_inner());
        if answered != cur_turn && core_out.lock().thread(&tid).is_some_and(|t| t.active_turn(cur_turn)) {
            let msg = crate::core::with_stderr("Antigravity exited unexpectedly", &stderr);
            core_out.end_turn(&tid, cur_turn, TurnEnd::Failed(msg));
        }
    });
    Ok(Some(proc))
}

pub fn send(core: &Arc<Core>, id: &str, turn: u64, text: &str, images: &[String]) -> Result<(), String> {
    if text.is_empty() && images.is_empty() {
        return Err("empty message".into());
    }
    if core.lock().thread(id).is_some_and(|t| t.walled) {
        return Err("Antigravity cannot keep a captain inside its project. Switch this thread to Claude or Codex.".into());
    }
    let Some(p) = ensure(core, id, turn)? else { return Ok(()) };
    *p.last_used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    let folder = core.mcp.get().map(|endpoint| endpoint.agy_folder(id));
    let text = with_images(text, folder.as_deref(), images);
    p.write(&json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]}}))
}

pub fn steer(core: &Core, id: &str, turn: u64, text: &str) -> Result<(), String> {
    let p = core.agy.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned().ok_or("Antigravity is not running this turn")?;
    if !core.lock().thread(id).is_some_and(|t| t.active_turn(turn) && t.status != Status::Stopping) {
        return Err("Antigravity is not accepting input for this turn".into());
    }
    p.write(&json!({"type": "user", "message": {"role": "user", "content": text}}))
}

pub fn interrupt(core: &Core, id: &str, turn: u64) {
    let removed = {
        let mut procs = core.agy.lock().unwrap_or_else(|e| e.into_inner());
        let matches = procs.get(id).is_some_and(|p| *p.turn.lock().unwrap_or_else(|e| e.into_inner()) == turn);
        if matches { procs.remove(id) } else { None }
    };
    if let Some(p) = removed {
        kill_group(p.pid);
    }
}

pub fn answer(_core: &Core, _id: &str, _turn: u64, _request: &str, _allow: bool) {}
pub fn answer_question(_core: &Core, _id: &str, _turn: u64, _request: &str, _asked: &[Question], _answers: &[Vec<String>]) {}

pub fn start_reaper(core: &Arc<Core>) {
    let weak = Arc::downgrade(core);
    std::thread::spawn(move || {
        let mut refreshed = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(30));
            let Some(core) = weak.upgrade() else { break };
            let limit = Duration::from_secs(core.lock().settings.idle_minutes.max(1) * 60);
            let stale: Vec<u32> = {
                let st = core.lock();
                let mut procs = core.agy.lock().unwrap_or_else(|e| e.into_inner());
                let ids: Vec<String> = procs
                    .iter()
                    .filter(|(id, p)| {
                        let busy = st.thread(id).is_some_and(Thread::busy);
                        !busy && p.last_used.lock().unwrap_or_else(|e| e.into_inner()).elapsed() >= limit
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
                ids.into_iter().filter_map(|id| procs.remove(&id)).map(|p| p.pid).collect()
            };
            stale.into_iter().for_each(kill_group);
            if refreshed.elapsed() >= Duration::from_secs(MODEL_REFRESH_SECS) {
                refreshed = Instant::now();
                if core.lock().settings.agy.enabled {
                    load_models(&core);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::state::Provider;
    #[test]
    fn args_include_model_effort_mode_and_resume() {
        let mut t = Thread {
            id: "t".into(),
            name: String::new(),
            project: "p".into(),
            parent: None,
            title: String::new(),
            provider: Provider::Agy,
            model: "gemini-helium".into(),
            effort: Some("high".into()),
            cwd: None,
            worktree_pending: false,
            tier: None,
            status: Status::Idle,
            session: Some("conv-42".into()),
            depth: 0,
            final_text: None,
            last_turn_stopped: false,
            usage: Default::default(),
            turn: 0,
            archived: false,
            queue: vec![],
            queue_images: vec![],
            last_active: 0,
            context_tokens: 0,
            context_window: 0,
            context: Default::default(),
            touched_paths: vec![],
            change_trees: Default::default(),
            scout: false,
            walled: false,
            captain: None,
            ask_push: false,
            routed_note: None,
            tried_providers: vec![],
            resume_at: None,
            resume_text: None,
            handoff: None,
            inherited: None,
            recall: None,
            pair: None,
            harness: Default::default(),
            rev: 0,
            items: vec![],
            loaded: true,
            touched: None,
        };
        let s = Settings { autonomous: true, ..Settings::default() };
        let a = args(&t, &s, None);
        assert!(a.contains(&"-p".to_string()));
        assert!(a.windows(2).any(|w| w == ["--input-format", "stream-json"]));
        assert!(a.windows(2).any(|w| w == ["--output-format", "stream-json"]));
        assert!(a.windows(2).any(|w| w == ["--model", "gemini-helium"]));
        assert!(a.windows(2).any(|w| w == ["--effort", "high"]));
        assert!(a.windows(2).any(|w| w == ["--mode", "auto"]));
        assert!(a.windows(2).any(|w| w == ["--resume", "conv-42"]));
        t.scout = true;
        assert!(args(&t, &s, None).windows(2).any(|w| w == ["--mode", "plan"]));
        assert!(!args(&t, &s, None).iter().any(|a| a == "--add-dir" || a == "--settings"));
        let rules = allowing_leo(None);
        let with_leo = args(&t, &s, Some((Path::new("/leo/t.agy"), &rules)));
        assert!(with_leo.windows(2).any(|w| w == ["--add-dir", "/leo/t.agy"]));
        assert!(with_leo.windows(2).any(|w| w[0] == "--settings" && w[1] == r#"{"permissions":{"allow":["mcp(leo/leo_run)"]}}"#));
    }

    #[test]
    fn leo_adds_its_rule_to_the_saved_ones_and_shares_attached_images() {
        let saved = r#"{"model":"x","permissions":{"deny":["command(rm)"],"allow":["command(ls)"]}}"#;
        assert_eq!(allowing_leo(Some(saved)), json!({"permissions": {"deny": ["command(rm)"], "allow": ["command(ls)", "mcp(leo/leo_run)"]}}));
        assert_eq!(allowing_leo(Some("not json")), allowing_leo(None));
        let dir = crate::core::tests::TestDir::new();
        let image = dir.file("shot.png", b"png");
        let folder = dir.0.join("t.agy");
        let text = with_images("look", Some(&folder), std::slice::from_ref(&image));
        let copy = folder.join("images/shot.png");
        assert!(text.starts_with("look\n\n") && text.ends_with(&copy.display().to_string()), "{text}");
        assert_eq!(std::fs::read(copy).unwrap(), b"png");
        assert_eq!(with_images("look", Some(&folder), &[]), "look");
    }

    #[test]
    fn parses_stream_json_events_models_and_usage() {
        let line = json!({
            "type": "assistant",
            "session_id": "s-1",
            "message": {
                "content": [
                    {"type": "thinking", "thinking": "checking"},
                    {"type": "text", "text": "hello world"},
                    {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "src/main.rs"}}
                ],
                "usage": {"input_tokens": 120, "cache_read_input_tokens": 40, "output_tokens": 25}
            }
        });
        let evs = events(&line);
        assert_eq!(evs[0], AgyEv::Session("s-1".into()));
        assert!(evs.contains(&AgyEv::Thinking("checking".into())));
        assert!(evs.contains(&AgyEv::Text("hello world".into())));
        assert!(evs.contains(&AgyEv::Usage { input: 120, cached: 40, output: 25, context: Some(160) }));

        let res = json!({"type": "result", "is_error": false, "result": "done"});
        assert!(events(&res).contains(&AgyEv::Result { ok: true, text: "done".into() }));

        let parsed = parse_models("Fetching available models...\n- gemini-helium\tGemini Helium\n- gemini-carbon  Gemini Carbon\n");
        assert_eq!(parsed, vec![("gemini-helium".into(), "Gemini Helium".into()), ("gemini-carbon".into(), "Gemini Carbon".into())]);

        let json_models = parse_models(r#"[{"id":"gemini-hydrogen","display_name":"Gemini Hydrogen"}]"#);
        assert_eq!(json_models, vec![("gemini-hydrogen".into(), "Gemini Hydrogen".into())]);

        let usage = parse_usage("5h window: 40% used\n7d window: 80% remaining\n");
        assert_eq!(usage, vec![("5h".into(), 40.0, None), ("7d".into(), 20.0, None)]);
    }

    #[test]
    fn a_rewind_ends_the_live_antigravity_process() {
        use std::os::unix::process::CommandExt;
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project("/tmp");
        let id = core.new_thread(&project, Provider::Agy, "default", None);
        core.edit(&id, |t| t.items.push(Item::new(Kind::User, "ask")));
        let item = core.lock().thread(&id).unwrap().items[0].id.clone();
        let mut child = Command::new("cat").stdin(Stdio::piped()).stdout(Stdio::null()).process_group(0).spawn().unwrap();
        let proc = AgyProc {
            pid: child.id(),
            stdin: Arc::new(Mutex::new(child.stdin.take().unwrap())),
            last_used: Arc::new(Mutex::new(Instant::now())),
            turn: Default::default(),
            streaming: Default::default(),
        };
        core.agy.lock().unwrap().insert(id.clone(), Arc::new(proc));
        core.rewind(&id, &item).unwrap();
        assert!(core.agy.lock().unwrap().is_empty(), "the next send must start a fresh agent");
        child.wait().unwrap();
    }

    fn fake_agy(core: &Arc<Core>, dir: &crate::core::tests::TestDir, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.0.join("agy");
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(&script, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        core.update(|st| (st.settings.agy.enabled, st.settings.agy.path) = (true, script.to_string_lossy().into_owned()));
        let project = core.open_project("/tmp");
        core.new_thread(&project, Provider::Agy, "default", None)
    }

    fn wait_until_idle(core: &Core, id: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while core.lock().thread(id).is_some_and(Thread::busy) {
            assert!(Instant::now() < deadline, "the turn never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_walled_thread_is_refused_before_antigravity_starts() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project("/tmp");
        let id = core.new_thread(&project, Provider::Agy, "default", None);
        core.edit(&id, |t| t.walled = true);
        let err = send(&core, &id, 1, "hi", &[]).unwrap_err();
        assert!(err.contains("Claude or Codex"), "{err}");
    }

    #[test]
    fn a_later_turn_fails_when_antigravity_exits_and_a_noisy_one_does_not_hang() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let id = fake_agy(&core, &dir, r#"read line
head -c 300000 /dev/zero | tr '\0' x >&2
echo >&2
echo '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"one"}}}'
echo '{"type":"result","result":"one"}'
read line
echo 'fatal: out of luck' >&2
"#);
        core.send(&id, "first");
        wait_until_idle(&core, &id);
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Idle);
        core.send(&id, "second");
        wait_until_idle(&core, &id);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.status, Status::Failed);
        assert!(t.items.iter().any(|i| i.kind == Kind::Notice && i.text.contains("out of luck")), "{:?}", t.items.last());
    }

    #[test]
    fn a_second_streamed_reply_leaves_the_first_alone() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let id = fake_agy(&core, &dir, r#"for word in one two; do
read line
echo '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"'$word'"}}}'
echo '{"type":"result","result":""}'
done
read line
"#);
        for word in ["first", "second"] {
            core.send(&id, word);
            wait_until_idle(&core, &id);
        }
        let st = core.lock();
        let replies: Vec<&str> = st.thread(&id).unwrap().items.iter().filter(|i| i.kind == Kind::Assistant).map(|i| i.text.as_str()).collect();
        assert_eq!(replies, ["one", "two"]);
        drop(st);
        core.set_model(&id, Provider::Agy, "another", None);
        assert!(core.agy.lock().unwrap().is_empty(), "a new model needs a new process");
    }
}

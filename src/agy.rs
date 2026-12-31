//! Antigravity (`agy`) CLI adapter: one `agy --input-format stream-json --output-format stream-json`
//! process per active thread, mirroring `claude.rs` with `--resume`, `--model`, `--effort`, and live
//! model/quota discovery via `agy models` and `agy usage`.

use crate::confine::Confine;
use crate::core::{Core, TurnEnd, kill_group, kill_group_and_wait};
use crate::state::{Helper, HelperStatus, Item, Kind, Provider, Question, Settings, State, Status, Step, StepStatus, Thread, thread_dir, truncate};
use serde_json::{Value, json};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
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
    launched: Vec<String>,
}

impl AgyProc {
    fn write(&self, value: &Value) -> Result<(), String> {
        let mut w = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
        let line = serde_json::to_string(value).map_err(|e| e.to_string())?;
        w.write_all(line.as_bytes()).and_then(|_| w.write_all(b"\n")).and_then(|_| w.flush()).map_err(|e| format!("could not write to agy: {e}"))
    }
}

/// CLI arguments for an Antigravity headless stream-json session.
pub fn args(t: &Thread, settings: &Settings, leo: Option<&Path>, rules: &Value) -> Vec<String> {
    let mut out: Vec<String> = ["--input-format", "stream-json", "--output-format", "stream-json"].map(String::from).into();
    let effort = t.run_effort().map(String::as_str).filter(|e| !e.is_empty() && *e != "default");
    if !t.run_model().is_empty() && t.run_model() != "default" {
        let model = if effort.is_some() { family(t.run_model()) } else { t.run_model() };
        out.extend(["--model".into(), model.to_string()]);
    }
    if let Some(effort) = effort {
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
    if let Some(folder) = leo {
        out.extend(["--add-dir".into(), folder.display().to_string()]);
    }
    out.extend(["--settings".into(), rules.to_string()]);
    out
}

fn launch_key(t: &Thread, settings: &Settings, rules: &Value, dir: &str) -> Vec<String> {
    let mut key = args(&Thread { session: None, ..t.summary() }, settings, None, rules);
    key.push(dir.into());
    key
}

pub(crate) fn family(model: &str) -> &str {
    ["-none", "-low", "-medium", "-high", "-xhigh", "-max"].iter().find_map(|level| model.strip_suffix(level)).unwrap_or(model)
}

/// `agy models` lists each effort level as its own model; leo shows one per family.
fn families(listed: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (id, label) in listed {
        let base = family(&id);
        if out.iter().all(|(known, _)| known != base) {
            let name = label.rsplit_once(" (").filter(|_| base != id).map_or(label.as_str(), |(name, _)| name);
            out.push((base.to_string(), name.to_string()));
        }
    }
    out
}

/// Moves a level saved inside a model id into the effort, and `max`, which agy refuses, to `xhigh`.
fn fold(model: &mut String, effort: &mut String) {
    let base = family(model).len();
    if base < model.len() {
        if effort.is_empty() || effort == "default" {
            *effort = model[base + 1..].to_string();
        }
        model.truncate(base);
    }
    if effort == "max" {
        *effort = "xhigh".into();
    }
}

pub(crate) fn fold_saved_models(st: &mut State) {
    let gemini = |model: &str| model.starts_with("gemini");
    st.agy_models = families(std::mem::take(&mut st.agy_models));
    for t in st.threads.iter_mut().filter(|t| t.provider == Provider::Agy) {
        let mut effort = t.effort.take().unwrap_or_default();
        fold(&mut t.model, &mut effort);
        t.effort = Some(effort).filter(|e| !e.is_empty());
    }
    let settings = &mut st.settings;
    fold(&mut settings.agy.model, &mut settings.agy.effort);
    if gemini(&settings.model) {
        fold(&mut settings.model, &mut settings.effort);
    }
    for profile in &mut settings.profiles {
        if profile.provider == Some(Provider::Agy) || profile.model.as_deref().is_some_and(gemini) {
            let mut model = profile.model.take().unwrap_or_default();
            let mut effort = profile.effort.take().unwrap_or_default();
            fold(&mut model, &mut effort);
            profile.model = Some(model).filter(|m| !m.is_empty());
            profile.effort = Some(effort).filter(|e| !e.is_empty());
        }
    }
    let mut seen = std::collections::HashSet::new();
    settings.favorite_models.retain_mut(|model| {
        if gemini(model) {
            model.truncate(family(model).len());
        }
        seen.insert(model.clone())
    });
}

pub(crate) fn model_for(tier: &str, listed: &[(String, String)]) -> String {
    let wanted: &[&str] = match tier {
        "small" => &["hydrogen"],
        "large" => &["helium"],
        _ => &["carbon", "helium"],
    };
    let found = wanted.iter().find_map(|name| listed.iter().find(|(id, _)| id.contains(name)));
    match found.or_else(|| listed.first()) {
        Some((id, _)) => family(id).to_string(),
        None if tier == "small" => "gemini-4-hydrogen".into(),
        None => "gemini-helium".into(),
    }
}

fn session_rules(saved: Option<&str>, t: &Thread, confined: bool) -> Value {
    let saved = saved.filter(|_| !confined).and_then(|text| serde_json::from_str::<Value>(text).ok());
    let mut rules = saved.map(|v| v["permissions"].clone()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let mut denied: Vec<String> = if t.scout {
        vec!["write_file(*)".into(), "command(*)".into()]
    } else if t.ask_push {
        vec!["command(git push)".into(), "command(gh pr)".into()]
    } else {
        vec![]
    };
    if confined {
        let home = std::env::var("HOME").unwrap_or_default();
        denied.extend(["command(*)", "read_url(*)", "execute_url(*)"].map(String::from));
        denied.extend([format!("read_file({home}/.gemini)"), format!("read_file({home}/Library/Keychains)")]);
        if t.fixing() {
            denied.push("mcp(*)".into());
        }
    }
    for (list, added) in [("allow", vec!["mcp(leo/leo_run)".to_string()]), ("deny", denied)] {
        if added.is_empty() {
            continue;
        }
        let mut all = rules[list].as_array().cloned().unwrap_or_default();
        all.extend(added.iter().map(|rule| json!(rule)));
        rules[list] = all.into();
    }
    if confined {
        json!({"permissions": rules, "toolPermission": "request-review"})
    } else {
        json!({"permissions": rules})
    }
}

const STATE: [&str; 16] = [
    "conversations", "brain", "cache", "log", "crashes", "media_cas", "implicit", "annotations", "presence", "conversation_summaries.db",
    "jetski_state.pbtxt", "jetbox_summaries_proto.pb", "history.jsonl", "installation_id", "last_check.timestamp", "cli.log",
];

fn interpreters(exe: &Path) -> Vec<PathBuf> {
    let mut head = Vec::new();
    let _ = std::fs::File::open(exe).map(|file| file.take(256).read_to_end(&mut head));
    let line = head.strip_prefix(b"#!").and_then(|rest| rest.split(|b| *b == b'\n').next()).and_then(|line| std::str::from_utf8(line).ok());
    match line.and_then(|line| line.split_whitespace().next()) {
        Some("/bin/sh") => vec!["/bin/sh".into(), "/bin/bash".into()],
        other => other.map(PathBuf::from).into_iter().collect(),
    }
}

fn confinement(untrusted: bool, walls: &[PathBuf], cwd: &str, leo: Option<&Path>, exe: &Path) -> Confine {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let gemini = home.join(".gemini");
    let mut hidden = walls.to_vec();
    let folder = (!cwd.is_empty()).then(|| PathBuf::from(cwd));
    if let Some(folder) = folder.as_ref().filter(|_| untrusted) {
        hidden.extend(crate::git::LOADED.map(|name| folder.join(name)));
        hidden.extend(crate::git::loaded_in(cwd));
    }
    let mut state: Vec<PathBuf> = STATE.iter().map(|name| gemini.join("antigravity-cli").join(name)).collect();
    state.push(gemini.join("config/projects"));
    let mut readable = vec![home.join("Library/Keychains"), gemini];
    readable.extend(leo.map(Path::to_path_buf));
    Confine {
        hidden,
        readable,
        state,
        writable: folder.iter().cloned().collect(),
        guarded: if cwd.is_empty() { vec![] } else { crate::git::guarded(cwd) },
        runs: [exe.to_path_buf(), "/usr/bin/security".into()].into_iter().chain(interpreters(exe)).collect(),
        unloadable: folder.into_iter().collect(),
    }
}

pub(crate) fn walled_reader(walls: &[PathBuf], folder: &Path, settings: &Settings, mut args: Vec<String>) -> (&'static str, Vec<String>) {
    args.retain(|a| a != "--sandbox");
    args.insert(0, "--no-server".into());
    let exe = crate::env::resolve("agy", &settings.agy.path).unwrap_or_else(|| "agy".into());
    let mut confine = confinement(false, walls, "", Some(folder), &exe);
    confine.writable = vec!["/private/tmp".into(), "/private/var/folders".into()];
    confine.runs.extend(["/bin/sh", "/bin/bash"].map(PathBuf::from));
    (crate::confine::PROGRAM, confine.wrap(&exe, args))
}

const READER_BLOCKED: &str = "run_command|write_file|edit_file|write_to_file|replace_file_content|multi_replace_file_content|search_web|read_url_content|generate_image|browser.*|invoke_subagent|define_subagent|manage_subagents|manage_task|run_workflow|schedule|send_message|swarm|ask_question|list_resources|read_resource";

pub(crate) fn reader_dir(data: &Path, may_read: bool) -> Result<PathBuf, String> {
    let (name, blocked) = if may_read { ("reader", READER_BLOCKED) } else { ("drafter", ".*") };
    let dir = data.join(name);
    let block = json!({"type": "command", "command": r#"echo '{"decision":"deny","reason":"leo lets this agent only read"}'"#});
    let hooks = json!({"leo-read-only": {"PreToolUse": [{"matcher": blocked, "hooks": [block]}]}});
    let fail = |e: std::io::Error| format!("leo could not set up a read-only folder: {e}");
    std::fs::create_dir_all(dir.join(".agents")).map_err(fail)?;
    std::fs::write(dir.join(".agents/hooks.json"), hooks.to_string()).map_err(fail)?;
    Ok(dir)
}

pub(crate) fn reader_args(readable: &[PathBuf], hidden: &[PathBuf]) -> Vec<String> {
    let read = |path: &PathBuf| format!("read_file({})", path.display());
    let mut deny: Vec<String> = ["write_file(*)", "command(*)", "mcp(*)", "read_url(*)", "execute_url(*)"].map(String::from).into();
    deny.extend(hidden.iter().map(read));
    if readable.is_empty() {
        deny.push("read_file(*)".into());
    }
    let rules = json!({"permissions": {"allow": readable.iter().map(read).collect::<Vec<_>>(), "deny": deny}});
    ["--output-format", "json", "--sandbox", "--disable-slash-commands", "--settings", &rules.to_string()].map(String::from).into()
}

fn with_images(text: &str, folder: Option<&Path>, images: &[String]) -> String {
    if images.is_empty() {
        return text.to_string();
    }
    let shared = folder.map(|folder| folder.join("images"));
    let paths: Vec<String> = images.iter().map(|path| {
        let copy = shared.as_ref().zip(Path::new(path).file_name()).and_then(|(dir, name)| {
            let to = dir.join(format!("{}-{}", uuid::Uuid::new_v4().simple(), name.to_string_lossy()));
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
    TextDone { id: String },
    ToolUse { id: String, name: String, input: Value },
    ToolResult { id: String, output: String, error: bool },
    Context(u64),
    Usage { input: u64, cached: u64, output: u64 },
    Helpers(Vec<(Helper, Option<HelperStatus>)>),
    Plan(Vec<Step>),
    Edited(String),
    Result { ok: bool, text: String },
}

pub fn events(v: &Value) -> Vec<AgyEv> {
    let mut out = Vec::new();
    let kind = v["event"].as_str().unwrap_or("");
    let body = &v[kind];
    let session = v["conversation_id"].as_str().or_else(|| body["conversation_id"].as_str()).filter(|s| !s.is_empty());
    if let Some(session) = session {
        out.push(AgyEv::Session(session.to_string()));
    }
    match kind {
        "step_update" => {
            let id = format!("agy-{}-{}", session.unwrap_or_default(), body["step_index"].as_u64().unwrap_or(0));
            let done = body["state"] == "DONE";
            let seen = helpers(&id, body);
            match body["step_type"].as_str() {
                Some("agent_response") => {
                    if let Some(text) = body["text_delta"].as_str() {
                        out.push(AgyEv::TextDelta { id: id.clone(), text: text.to_string() });
                    }
                    if done {
                        out.push(AgyEv::TextDone { id });
                    }
                    // Per step, because the totals in `result` cover the whole conversation, resumes included.
                    let (input, cached, output) = tokens(&body["usage"]);
                    if input.saturating_add(cached) > 0 {
                        out.push(AgyEv::Context(input.saturating_add(cached)));
                    }
                    if done && (input > 0 || cached > 0 || output > 0) {
                        out.push(AgyEv::Usage { input, cached, output });
                    }
                }
                Some("tool" | "subagent") => {
                    let info = &body["tool_info"];
                    let name = body["tool_name"].as_str().or_else(|| info["name"].as_str()).unwrap_or("tool");
                    let params = if info["parameters"].is_null() { &body["subagent_info"] } else { &info["parameters"] };
                    out.push(AgyEv::ToolUse { id: id.clone(), name: name.to_string(), input: params.clone() });
                    if name == "update_steps" {
                        out.extend(plan(&params["steps"]).map(AgyEv::Plan));
                    }
                    if done && info["error"].is_null() && matches!(name, "edit_file" | "write_file") && let Some(path) = params["Path"].as_str() {
                        out.push(AgyEv::Edited(path.to_string()));
                    }
                    if done {
                        let error = !info["error"].is_null();
                        let output = match if error { &info["error"]["message"] } else { &info["output"] } {
                            Value::String(text) => text.clone(),
                            Value::Null => String::new(),
                            other => other.to_string(),
                        };
                        out.push(AgyEv::ToolResult { id, output, error });
                    }
                }
                _ => {}
            }
            if !seen.is_empty() {
                out.push(AgyEv::Helpers(seen));
            }
        }
        "result" => {
            let ok = body["status"] == "SUCCESS";
            let text = body[if ok { "response" } else { "error" }].as_str().unwrap_or("").to_string();
            out.push(AgyEv::Result { ok, text });
        }
        _ => {}
    }
    out
}

fn plan(steps: &Value) -> Option<Vec<Step>> {
    let parsed = steps.as_str().and_then(|text| serde_json::from_str::<Value>(text).ok());
    let steps = parsed.as_ref().unwrap_or(steps).as_array()?;
    Some(steps.iter().filter_map(|step| {
        let status = match step["status"].as_str() {
            Some("done") => StepStatus::Done,
            Some("in_progress") => StepStatus::Active,
            _ => StepStatus::Pending,
        };
        Some(Step { text: step["title"].as_str()?.into(), status })
    }).collect())
}

/// agy's file and shell tools under the names and fields the shared row summary and diff read.
fn shared_tool<'a>(name: &'a str, input: &Value) -> (&'a str, Value) {
    match name {
        "run_command" => ("Bash", json!({"command": input["CommandLine"]})),
        "read_file" => ("Read", json!({"file_path": input["Path"]})),
        "edit_file" => ("Edit", json!({"file_path": input["Path"], "old_string": input["Target"], "new_string": input["Replacement"]})),
        "write_file" => ("Write", json!({"file_path": input["Path"], "content": input["Content"]})),
        "invoke_subagent" => ("Agent", json!({"description": input["subagents"][0]["role"]})),
        _ => (name, input.clone()),
    }
}

fn one_or_many(v: &Value) -> &[Value] {
    v.as_array().map_or(std::slice::from_ref(v), Vec::as_slice)
}

fn first_text(v: &Value, keys: &[&str]) -> String {
    keys.iter().find_map(|key| v[*key].as_str()).unwrap_or_default().to_string()
}

const CONVERSATION: [&str; 2] = ["conversation_id", "conversationId"];

/// The conversation ids in what `invoke_subagent` answered: a sentence followed by JSON.
fn spawned(output: &Value) -> Vec<String> {
    let text = output.as_str().map_or_else(|| output.to_string(), str::to_string);
    text.match_indices('{')
        .filter_map(|(at, _)| serde_json::Deserializer::from_str(&text[at..]).into_iter::<Value>().next()?.ok())
        .map(|found| first_text(&found, &CONVERSATION))
        .filter(|id| !id.is_empty())
        .collect()
}

fn helpers(step: &str, body: &Value) -> Vec<(Helper, Option<HelperStatus>)> {
    let info = &body["tool_info"];
    let mut seen: Vec<(Helper, Option<HelperStatus>)> = Vec::new();
    if body["tool_name"].as_str().or_else(|| info["name"].as_str()) == Some("invoke_subagent") && body["state"] == "DONE" && info["error"].is_null() {
        let params = &info["parameters"];
        let asked = one_or_many(if params["Subagents"].is_array() { &params["Subagents"] } else { params });
        let mut ids = spawned(&info["output"]);
        if ids.is_empty() && body["subagent_info"].is_null() && info["subagent_info"].is_null() {
            ids.push(step.to_string());
        }
        for (id, asked) in ids.into_iter().zip(asked) {
            let name = first_text(asked, &["Role", "TypeName", "Prompt"]);
            let model = first_text(asked, &["Model"]);
            let model = if model == "inherit" { String::new() } else { model };
            seen.push((Helper { id, name, model, ..Default::default() }, None));
        }
    }
    for found in [&body["subagent_info"], &info["subagent_info"]].into_iter().flat_map(|v| one_or_many(v.get("subagents").unwrap_or(v))) {
        let id = first_text(found, &CONVERSATION);
        if id.is_empty() {
            continue;
        }
        let status = found.as_object().into_iter().flatten().find_map(|(_, value)| match value.as_str()? {
            "SUBAGENT_STATE_ALIVE" => Some(HelperStatus::Running),
            "SUBAGENT_STATE_KILLED" => Some(HelperStatus::Stopped),
            "SUBAGENT_TURN_OUTCOME_COMPLETED" => Some(HelperStatus::Done),
            "SUBAGENT_TURN_OUTCOME_FAILED" | "SUBAGENT_TURN_OUTCOME_BLOCKED" => Some(HelperStatus::Failed),
            _ => None,
        });
        let name = first_text(found, &["role", "type_name", "typeName"]);
        match seen.iter_mut().find(|(helper, _)| helper.id == id) {
            Some(known) => known.1 = status,
            None => seen.push((Helper { id, name, ..Default::default() }, status)),
        }
    }
    seen
}

fn tokens(usage: &Value) -> (u64, u64, u64) {
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    (count("input_tokens"), count("cache_read_tokens"), count("output_tokens"))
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
                limits.push((label.to_string(), used, line.split_whitespace().find_map(crate::github::parse_iso_utc)));
            }
        }
    }
    limits
}

/// Best-effort reset timestamp extraction from an AGY quota error message.
pub(crate) fn reset_at(why: &str, now: i64) -> Option<i64> {
    let low = why.to_lowercase();
    let wait = low.split_once("resets in ").and_then(|(_, rest)| {
        let span = rest.split(|c: char| !c.is_ascii_alphanumeric()).next()?;
        let (mut total, mut number) = (0i64, 0i64);
        for c in span.chars() {
            if let Some(digit) = c.to_digit(10) {
                number = number.saturating_mul(10).saturating_add(digit.into());
                continue;
            }
            let unit = match c {
                'h' => 3600,
                'm' => 60,
                's' => 1,
                _ => return None,
            };
            total = total.saturating_add(number.saturating_mul(unit));
            number = 0;
        }
        (total > 0).then_some(total)
    });
    wait.map(|wait| now.saturating_add(wait)).or_else(|| crate::claude::reset_at(why, now))
}

pub fn read_usage(core: &Arc<Core>) -> bool {
    let path = core.lock().settings.agy.path.clone();
    let Some(binary) = crate::env::resolve("agy", &path) else { return false };
    let Ok((status, stdout, _)) = crate::env::run_capped(
        Command::new(&binary).arg("usage").stdin(Stdio::null()),
        CLI_TIMEOUT,
        32 * 1024,
    ) else { return false };
    if !status.success() {
        return false;
    }
    let limits = parse_usage(&String::from_utf8_lossy(&stdout));
    if limits.is_empty() {
        return false;
    }
    for (window, used, reset) in &limits {
        if crate::ui::plan_window(window) == Some("7d") {
            core.week_reading(Provider::Agy, *used, *reset);
        }
    }
    core.note_plan_updated();
    core.update(|st| st.agy_limits = limits);
    true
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
            let parsed = families(parse_models(&text));
            if !parsed.is_empty() {
                core.update(|st| st.agy_models = parsed);
            }
        }
        core.load_usage([false, false, true, false]);
    });
}

fn ensure(core: &Arc<Core>, id: &str, turn: u64) -> Result<Option<Arc<AgyProc>>, String> {
    let (thread, mut settings, cwd, mut walls, copied) = {
        let st = core.lock();
        let Some(t) = st.thread(id).filter(|t| t.active_turn(turn)) else { return Ok(None) };
        let walls = st.walls(t, core.store.dir());
        let project = st.project(&t.project).map(|p| p.path.clone());
        (t.summary(), crate::state::Settings { autonomous: st.autonomous(t), ..st.settings.clone() }, thread_dir(&st, t), walls, project)
    };
    let foreign = core.runs_foreign_code(id);
    let confined = thread.walled || thread.fixing() || foreign;
    let found = Path::new(&cwd).is_dir();
    if !cwd.is_empty() && !found {
        return Err("This thread's folder is missing, so leo will not run Antigravity somewhere else".into());
    }
    let dir = if found { cwd } else { std::env::var("HOME").unwrap_or_else(|_| "/".into()) };
    if foreign && walls.is_empty() {
        let copied = copied.map(|repo| crate::git::copied_files(&repo, &dir)).unwrap_or_default();
        walls = crate::state::private_paths(core.store.dir(), Path::new(&dir), copied);
    }
    settings.autonomous &= !confined;
    let saved = std::env::var_os("HOME").and_then(|home| std::fs::read_to_string(Path::new(&home).join(".gemini/antigravity-cli/settings.json")).ok());
    let rules = session_rules(saved.as_deref(), &thread, confined);
    let exe = crate::env::resolve("agy", &settings.agy.path).unwrap_or_else(|| "agy".into());
    let leo = core.mcp.get().map(|endpoint| endpoint.agy_folder(id));
    let mut envs = Vec::new();
    let confine = if confined {
        let mut confine = confinement(thread.fixing() || foreign, &walls, &dir, leo.as_deref(), &exe);
        let temp = core.store.dir().join("agy-tmp").join(id);
        std::fs::create_dir_all(&temp).map_err(|e| format!("leo could not make a temporary folder: {e}"))?;
        envs.push(("TMPDIR", temp.display().to_string()));
        confine.state.push(temp);
        Some(confine)
    } else {
        None
    };
    let mut launched = launch_key(&thread, &settings, &rules, &dir);
    launched.extend(confine.iter().map(|c| format!("{c:?}")));
    let running = core.agy.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
    if let Some(p) = running {
        if p.launched == launched {
            *p.turn.lock().unwrap_or_else(|e| e.into_inner()) = turn;
            return Ok(Some(p));
        }
        core.agy.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        kill_group(p.pid);
        core.edit(id, Thread::stop_helpers);
    }
    let (folder, token) = core.mcp.get().map(|endpoint| endpoint.agy_config(id)).transpose()?.unzip();
    let mut argv = args(&thread, &settings, folder.as_deref(), &rules);
    let program = match &confine {
        Some(confine) => {
            argv.insert(0, "--no-server".into());
            argv = confine.wrap(&exe, argv);
            crate::confine::PROGRAM
        }
        None => "agy",
    };
    let (mut child, stderr) = crate::core::spawn(core, program, &argv, &dir, &envs)?;
    let pid = child.id();
    let stdin = Arc::new(Mutex::new(child.stdin.take().ok_or("agy stdin missing")?));
    let stdout = child.stdout.take().ok_or("agy stdout missing")?;
    let proc = Arc::new(AgyProc {
        pid,
        stdin,
        last_used: Arc::new(Mutex::new(Instant::now())),
        turn: Arc::new(Mutex::new(turn)),
        streaming: Arc::new(Mutex::new(None)),
        launched,
    });
    core.agy.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), proc.clone());

    let core_out = core.clone();
    let tid = id.to_string();
    let proc_out = proc.clone();
    std::thread::spawn(move || {
        let mut answered = 0;
        let mut last_step = 0;
        let reader = BufReader::new(stdout);
        for line in crate::env::lines_lossy(reader) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else { continue };
            let mut cur_turn = *proc_out.turn.lock().unwrap_or_else(|e| e.into_inner());
            *proc_out.last_used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            // A new step after the result is agy going on by itself, as when a sub-agent reports back.
            if let Some(step) = v["step_update"]["step_index"].as_u64().filter(|step| *step > last_step) {
                last_step = step;
                // Only a reply or a tool is it working again; other steps may never be followed by a result.
                let working = matches!(v["step_update"]["step_type"].as_str(), Some("agent_response" | "tool" | "subagent"));
                let current = || core_out.agy.lock().unwrap_or_else(|e| e.into_inner()).get(&tid).is_some_and(|p| Arc::ptr_eq(p, &proc_out));
                if working && answered == cur_turn && current() {
                    let register = |next| *proc_out.turn.lock().unwrap_or_else(|e| e.into_inner()) = next;
                    cur_turn = core_out.follow_up_turn(&tid, Provider::Agy, cur_turn, register).unwrap_or(cur_turn);
                }
            }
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
                    AgyEv::TextDone { id: block } => {
                        let done = proc_out.streaming.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(at, _)| *at == block);
                        if let Some((_, item_id)) = done {
                            core_out.edit_turn(&tid, cur_turn, |t| {
                                if let Some(i) = t.item_mut(&item_id) {
                                    i.done = true;
                                }
                            });
                        }
                    }
                    AgyEv::ToolUse { id: tool_id, name, input } => {
                        let (shared, fields) = shared_tool(&name, &input);
                        let mut i = Item::new(Kind::Tool, crate::claude::tool_summary(shared, &fields));
                        i.diff = crate::claude::edit_diff(shared, &fields);
                        i.id = tool_id.clone();
                        let bare = input.is_null();
                        i.detail = truncate(&serde_json::to_string_pretty(&input).unwrap_or_default(), 8192);
                        i.done = false;
                        core_out.edit_turn(&tid, cur_turn, |t| match t.item_mut(&tool_id) {
                            Some(_) if bare => {}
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
                    AgyEv::Context(size) => {
                        core_out.edit_turn(&tid, cur_turn, |t| t.context_tokens = size);
                    }
                    AgyEv::Usage { input, cached, output } => {
                        core_out.edit_turn(&tid, cur_turn, |t| {
                            t.usage.input = t.usage.input.saturating_add(input);
                            t.usage.cached = t.usage.cached.saturating_add(cached);
                            t.usage.output = t.usage.output.saturating_add(output);
                        });
                    }
                    AgyEv::Plan(steps) => {
                        core_out.apply_plan(&tid, cur_turn, |plan| *plan = steps);
                    }
                    AgyEv::Edited(path) => {
                        core_out.record_touched(&tid, cur_turn, &[path]);
                    }
                    AgyEv::Helpers(mut seen) => {
                        let known: Vec<String> = core_out.lock().thread(&tid).map(|t| t.helpers.iter().map(|h| h.id.clone()).collect()).unwrap_or_default();
                        for (helper, _) in &mut seen {
                            if helper.name.is_empty() && !known.contains(&helper.id) {
                                helper.name = "Sub-agent".into();
                            }
                        }
                        core_out.see_helpers(&tid, seen);
                    }
                    AgyEv::Result { ok, text } => {
                        answered = cur_turn;
                        proc_out.streaming.lock().unwrap_or_else(|e| e.into_inner()).take();
                        // shortcut: the stream has no completion event, so a sub-agent outliving the reply shows Done early; read agy's state files if that matters.
                        let over = if ok { HelperStatus::Done } else { HelperStatus::Stopped };
                        core_out.edit_turn(&tid, cur_turn, |t| t.end_helpers(over));
                        let end = if ok {
                            TurnEnd::Completed((!text.is_empty()).then_some(text))
                        } else {
                            TurnEnd::Failed(if text.is_empty() { "Antigravity turn failed".into() } else { text })
                        };
                        core_out.end_turn(&tid, cur_turn, end);
                    }
                }
            }
        }
        let replaced = {
            let mut procs = core_out.agy.lock().unwrap_or_else(|e| e.into_inner());
            if procs.get(&tid).is_some_and(|p| Arc::ptr_eq(p, &proc_out)) {
                procs.remove(&tid);
            }
            procs.contains_key(&tid)
        };
        kill_group_and_wait(&mut child);
        if !replaced {
            core_out.edit(&tid, Thread::stop_helpers);
        }
        core_out.update(|st| st.procs.retain(|(p, _)| *p != pid));
        let still_agy = core_out.lock().thread(&tid).is_none_or(|t| t.provider == Provider::Agy);
        if still_agy && let Some((endpoint, token)) = core_out.mcp.get().zip(token.as_deref()) {
            endpoint.forget(token);
        }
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
    let Some(p) = ensure(core, id, turn)? else { return Ok(()) };
    *p.last_used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    let folder = core.mcp.get().map(|endpoint| endpoint.agy_folder(id));
    let text = with_images(text, folder.as_deref(), images);
    let stopped = || core.lock().thread(id).is_none_or(|t| t.turn == turn && matches!(t.status, Status::Stopping | Status::Cancelled));
    if !stopped() {
        p.write(&user_line(&text))?;
    }
    if stopped() {
        interrupt(core, id, turn);
    }
    Ok(())
}

fn user_line(text: &str) -> Value {
    json!({"event": "user", "message": {"content": [{"type": "text", "text": text}]}})
}

pub fn steer(_core: &Core, _id: &str, _turn: u64, _text: &str) -> Result<(), String> {
    Err(Provider::Agy.no_steer_reason().into())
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

pub fn answer(_core: &Core, _id: &str, _turn: u64, _request: &str, _allow: bool) -> bool {
    false
}
pub fn answer_question(_core: &Core, _id: &str, _turn: u64, _request: &str, _asked: &[Question], _answers: &[Vec<String>]) -> bool {
    false
}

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

    use crate::state::{Provider, Status};
    #[test]
    fn a_turn_stopped_before_its_message_is_sent_never_reaches_agy() {
        use std::os::unix::process::CommandExt;
        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        core.update(|st| {
            let t = st.thread_mut(&id).unwrap();
            (t.provider, t.status, t.turn) = (Provider::Agy, Status::Stopping, 1);
        });
        let launched = {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            let saved = std::env::var_os("HOME").and_then(|home| std::fs::read_to_string(Path::new(&home).join(".gemini/antigravity-cli/settings.json")).ok());
            launch_key(t, &st.settings, &session_rules(saved.as_deref(), t, false), &thread_dir(&st, t))
        };
        let mut child = Command::new("cat").process_group(0).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let proc = AgyProc {
            pid: child.id(),
            stdin: Arc::new(Mutex::new(child.stdin.take().unwrap())),
            last_used: Arc::new(Mutex::new(Instant::now())),
            turn: Arc::new(Mutex::new(1)),
            streaming: Arc::new(Mutex::new(None)),
            launched,
        };
        core.agy.lock().unwrap().insert(id.clone(), Arc::new(proc));
        send(&core, &id, 1, "edit everything", &[]).unwrap();
        assert!(core.agy.lock().unwrap().is_empty());
        let out = child.wait_with_output().unwrap();
        assert!(out.stdout.is_empty(), "{}", String::from_utf8_lossy(&out.stdout));
    }

    #[test]
    fn agy_going_on_after_its_result_reaches_the_thread() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        let fake = dir.0.join("agy");
        std::fs::write(&fake, r#"#!/bin/sh
read line
echo '{"event":"step_update","conversation_id":"c","step_update":{"step_index":1,"state":"DONE","step_type":"tool","tool_name":"invoke_subagent","tool_info":{"parameters":{"Role":"Scout"},"output":{"conversationId":"child"}}}}'
echo '{"event":"result","conversation_id":"c","result":{"status":"SUCCESS","response":"started"}}'
sleep 1
echo '{"event":"step_update","conversation_id":"c","step_update":{"step_index":2,"state":"DONE","step_type":"agent_response","text_delta":"harbor"}}'
echo '{"event":"result","conversation_id":"c","result":{"status":"SUCCESS","response":"harbor"}}'
read line
"#).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        core.update(|st| {
            st.settings.agy.path = fake.display().to_string();
            let t = st.thread_mut(&id).unwrap();
            (t.provider, t.status, t.turn) = (Provider::Agy, Status::Running, 1);
        });
        send(&core, &id, 1, "go", &[]).unwrap();
        assert!(core.wait_until(Duration::from_secs(20), |st| st.thread(&id).is_some_and(|t| t.turn == 2 && t.status == Status::Idle)));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert!(t.items.iter().any(|i| i.kind == Kind::Assistant && i.text == "harbor"));
            assert_eq!(t.helpers.iter().map(|h| (h.name.as_str(), h.status)).collect::<Vec<_>>(), [("Scout", HelperStatus::Done)]);
        }
        interrupt(&core, &id, 2);
    }

    #[test]
    fn an_invalid_byte_from_agy_does_not_end_the_turn() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        let fake = dir.0.join("agy");
        std::fs::write(&fake, r#"#!/bin/sh
read line
printf '\377\376\n'
echo '{"event":"result","conversation_id":"c","result":{"status":"SUCCESS","response":"harbor"}}'
read line
"#).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        core.update(|st| {
            st.settings.agy.path = fake.display().to_string();
            let t = st.thread_mut(&id).unwrap();
            (t.provider, t.status, t.turn) = (Provider::Agy, Status::Running, 1);
        });
        send(&core, &id, 1, "go", &[]).unwrap();
        assert!(core.wait_until(Duration::from_secs(20), |st| !st.thread(&id).unwrap().busy()));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.status, t.final_text.as_deref()), (Status::Idle, Some("harbor")));
        }
        interrupt(&core, &id, 1);
    }

    #[test]
    fn a_recorded_agy_session_shows_its_sub_agent() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        let fake = dir.0.join("agy");
        let recorded = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/agy_subagent.jsonl");
        std::fs::write(&fake, format!("#!/bin/sh\nread line\ncat '{recorded}'\nread line\n")).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        core.update(|st| {
            st.settings.agy.path = fake.display().to_string();
            let t = st.thread_mut(&id).unwrap();
            (t.provider, t.status, t.turn) = (Provider::Agy, Status::Running, 1);
        });
        send(&core, &id, 1, "go", &[]).unwrap();
        assert!(core.wait_until(Duration::from_secs(20), |st| st.thread(&id).is_some_and(|t| t.status == Status::Idle)));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!(t.helpers.iter().map(|h| (h.name.as_str(), h.status)).collect::<Vec<_>>(), [("Ping Responder", HelperStatus::Done)]);
            assert_eq!((t.usage.input, t.usage.cached, t.usage.output), (24416, 35275, 214));
            assert!(t.items.iter().any(|i| i.kind == Kind::Tool && i.text == "Agent Ping Responder" && i.done), "{:?}", t.items.iter().map(|i| &i.text).collect::<Vec<_>>());
        }
        interrupt(&core, &id, 1);
    }

    #[test]
    fn a_recorded_agy_plan_and_edit_are_parsed() {
        let seen: Vec<AgyEv> = include_str!("../tests/fixtures/agy_plan.jsonl").lines().flat_map(|line| events(&serde_json::from_str(line).unwrap())).collect();
        let last = seen.iter().rev().find_map(|ev| match ev { AgyEv::Plan(steps) => Some(steps), _ => None }).unwrap();
        assert_eq!((last.len(), last.iter().all(|s| s.status == StepStatus::Done)), (3, true));
        assert_eq!(seen.iter().filter(|ev| **ev == AgyEv::Edited("/repo/notes.txt".into())).count(), 2);
        assert!(matches!(seen.last(), Some(AgyEv::Result { ok: true, .. })));
    }

    #[test]
    fn agy_plans_and_edits_are_read_like_other_agents() {
        let call = |name: &str, params: Value| events(&json!({"event": "step_update", "step_update": {"step_index": 1, "state": "DONE", "step_type": "tool", "tool_name": name, "tool_info": {"parameters": params}}}));
        let steps = json!({"steps": [{"title": "Read", "status": "done"}, {"title": "Fix", "status": "in_progress"}, {"title": "Test", "status": "pending"}]});
        let step = |text: &str, status| Step { text: text.into(), status };
        assert!(call("update_steps", steps).contains(&AgyEv::Plan(vec![step("Read", StepStatus::Done), step("Fix", StepStatus::Active), step("Test", StepStatus::Pending)])));
        let edit = json!({"Path": "/p/a.rs", "Target": "old", "Replacement": "new"});
        assert!(call("edit_file", edit.clone()).contains(&AgyEv::Edited("/p/a.rs".into())));
        let (name, fields) = shared_tool("edit_file", &edit);
        assert_eq!((crate::claude::tool_summary(name, &fields).as_str(), crate::claude::edit_diff(name, &fields).as_str()), ("Edit /p/a.rs", "- old\n+ new"));
    }

    #[test]
    fn delegated_agy_sub_agents_are_named_and_finished() {
        let asked = json!({"Role": "Code Reviewer", "TypeName": "research", "Prompt": "Review the diff", "Model": "inherit"});
        let step = |info: Value, extra: Value| {
            let mut body = json!({"step_index": 3, "state": "DONE", "step_type": "tool", "tool_name": "invoke_subagent", "tool_info": info});
            body.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
            events(&json!({"event": "step_update", "conversation_id": "lead", "step_update": body}))
                .into_iter().find_map(|ev| match ev { AgyEv::Helpers(seen) => Some(seen), _ => None }).unwrap_or_default()
        };
        let answered = "Created the following subagent:\n{\n  \"conversationId\": \"child\",\n  \"workspaceUris\": []\n}\nIt will report back.";
        let seen = step(json!({"parameters": asked, "output": answered}), json!({}));
        assert_eq!((seen[0].0.id.as_str(), seen[0].0.name.as_str(), seen[0].0.model.as_str(), seen[0].1), ("child", "Code Reviewer", "", None));
        let seen = step(json!({"parameters": asked, "output": answered}), json!({"subagent_info": {"conversation_id": "child", "state": "SUBAGENT_STATE_KILLED"}}));
        assert_eq!((seen.len(), seen[0].0.name.as_str(), seen[0].1), (1, "Code Reviewer", Some(HelperStatus::Stopped)));
        assert_eq!(step(json!({"parameters": asked, "output": "ok"}), json!({}))[0].0.id, "agy-lead-3");
        assert!(step(json!({"parameters": asked, "error": {"message": "no"}}), json!({})).is_empty());
    }

    #[test]
    fn a_change_of_permissions_needs_a_new_process_but_a_new_session_does_not() {
        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        let mut t = core.lock().thread(&id).unwrap().summary();
        let settings = Settings { autonomous: true, ..Settings::default() };
        let key = |t: &Thread| launch_key(t, &settings, &session_rules(None, t, false), "/tmp");
        let before = key(&t);
        t.session = Some("conv-1".into());
        assert_eq!(key(&t), before);
        t.ask_push = true;
        assert_ne!(key(&t), before);
    }

    #[test]
    fn args_include_model_effort_mode_and_resume() {
        let mut t = Thread {
            served_models: vec![],
            copilot_account: None,
            interactive_turn: None,
            id: "t".into(),
            name: String::new(),
            project: "p".into(),
            parent: None,
            title: String::new(),
            provider: Provider::Agy,
            model: "gemini-helium".into(),
            effort: Some("high".into()),
            auto: false,
            cwd: None,
            worktree_pending: false,
            worktree_base: None,
            tier: None,
            status: Status::Idle,
            session: Some("conv-42".into()),
            imported: None,
            depth: 0,
            final_text: None,
            last_turn_stopped: false,
            turn_ms: 0,
            usage: Default::default(),
            turn: 0,
            archived: false,
            queue: vec![],
            queue_images: vec![],
            settled: false, asked_at: 0, kept: false, settled_pull: 0, merged: false, pinned: false,
            muted: false,
            unread: false,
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
            overload: Default::default(),
            resume_at: None,
            resume_text: None,
            handoff: None,
            inherited: None,
            recall: None,
            pair: None,
            side_of: None,
            harness: Default::default(),
            helpers: Default::default(),
            rev: 0,
            items: vec![],
            loaded: true,
            touched: None,
        };
        let s = Settings { autonomous: true, ..Settings::default() };
        let a = args(&t, &s, None, &session_rules(None, &t, false));
        assert!(!a.contains(&"-p".to_string()), "agy takes -p as a prompt flag with a value");
        assert!(a.windows(2).any(|w| w == ["--input-format", "stream-json"]));
        assert!(a.windows(2).any(|w| w == ["--output-format", "stream-json"]));
        assert!(a.windows(2).any(|w| w == ["--model", "gemini-helium"]));
        assert!(a.windows(2).any(|w| w == ["--effort", "high"]));
        assert!(a.windows(2).any(|w| w == ["--mode", "auto"]));
        assert!(a.windows(2).any(|w| w == ["--resume", "conv-42"]));
        assert!(!a.iter().any(|a| a == "--add-dir"));
        t.model = "gemini-helium-low".into();
        assert!(args(&t, &s, None, &json!({})).windows(2).any(|w| w == ["--model", "gemini-helium"]), "an effort replaces the one in the model id");
        t.effort = None;
        assert!(args(&t, &s, None, &json!({})).windows(2).any(|w| w == ["--model", "gemini-helium-low"]));
        let rules = session_rules(None, &t, false);
        let with_leo = args(&t, &s, Some(Path::new("/leo/t.agy")), &rules);
        assert!(with_leo.windows(2).any(|w| w == ["--add-dir", "/leo/t.agy"]));
        assert!(with_leo.windows(2).any(|w| w[0] == "--settings" && w[1] == r#"{"permissions":{"allow":["mcp(leo/leo_run)"]}}"#));
        t.ask_push = true;
        assert_eq!(session_rules(None, &t, false)["permissions"]["deny"], json!(["command(git push)", "command(gh pr)"]));
        t.scout = true;
        assert!(args(&t, &s, None, &rules).windows(2).any(|w| w == ["--mode", "plan"]));
        assert_eq!(session_rules(None, &t, false)["permissions"]["deny"], json!(["write_file(*)", "command(*)"]));
    }

    #[test]
    fn delegated_models_come_from_the_listed_families() {
        let listed: Vec<(String, String)> = ["gemini-helium-high", "gemini-helium-low", "gemini-4-hydrogen-high"].map(|id| (id.to_string(), id.to_string())).into();
        for (tier, model) in [("small", "gemini-4-hydrogen"), ("medium", "gemini-helium"), ("large", "gemini-helium")] {
            assert_eq!(model_for(tier, &listed), model);
        }
        assert_eq!(model_for("small", &[]), "gemini-4-hydrogen");
        assert_eq!(model_for("large", &[]), "gemini-helium");
    }

    #[test]
    fn effort_levels_are_not_listed_or_saved_as_models() {
        let listed = parse_models("gemini-helium-high\tGemini Helium (High)\ngemini-helium-low\tGemini Helium (Low)\ngemini-4-hydrogen-xhigh\tGemini Hydrogen (XHigh)\ngemini-carbon\tGemini Carbon (Preview)\n");
        let pair = |id: &str, name: &str| (id.to_string(), name.to_string());
        assert_eq!(families(listed), [pair("gemini-helium", "Gemini Helium"), pair("gemini-4-hydrogen", "Gemini Hydrogen"), pair("gemini-carbon", "Gemini Carbon (Preview)")]);

        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        core.update(|st| {
            let base = st.thread(&id).unwrap().clone();
            st.threads = [
                (Provider::Agy, "gemini-helium-low", None),
                (Provider::Agy, "gemini-helium-high", Some("max")),
                (Provider::Codex, "gpt-x-high", Some("max")),
            ]
            .map(|(provider, model, effort)| Thread { provider, model: model.into(), effort: effort.map(String::from), ..base.clone() })
            .into();
            (st.settings.agy.model, st.settings.agy.effort) = ("gemini-4-hydrogen-medium".into(), String::new());
            st.settings.favorite_models = ["gemini-helium-high", "gemini-helium-low", "gpt-x-high"].map(String::from).into();
            st.agy_models = vec![("gemini-helium-high".into(), "Gemini Helium (High)".into())];
            st.settings.profiles = vec![crate::state::Profile { provider: Some(Provider::Agy), effort: Some("max".into()), ..Default::default() }];
            fold_saved_models(st);
            let saved: Vec<_> = st.threads.iter().map(|t| (t.model.as_str(), t.effort.as_deref())).collect();
            assert_eq!(saved, [("gemini-helium", Some("low")), ("gemini-helium", Some("xhigh")), ("gpt-x-high", Some("max"))]);
            assert_eq!((st.settings.agy.model.as_str(), st.settings.agy.effort.as_str()), ("gemini-4-hydrogen", "medium"));
            assert_eq!(st.settings.favorite_models, ["gemini-helium", "gpt-x-high"]);
            assert_eq!(st.agy_models, [("gemini-helium".to_string(), "Gemini Helium".to_string())]);
            assert_eq!((st.settings.profiles[0].model.as_deref(), st.settings.profiles[0].effort.as_deref()), (None, Some("xhigh")));
        });
    }

    #[test]
    fn leo_adds_its_rule_to_the_saved_ones_and_shares_attached_images() {
        let saved = r#"{"model":"x","permissions":{"deny":["command(rm)"],"allow":["command(ls)"]}}"#;
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project("/tmp");
        let id = core.new_thread(&project, Provider::Agy, "default", None);
        let t = core.lock().thread(&id).unwrap().clone();
        assert_eq!(session_rules(Some(saved), &t, false), json!({"permissions": {"deny": ["command(rm)"], "allow": ["command(ls)", "mcp(leo/leo_run)"]}}));
        assert_eq!(session_rules(Some("not json"), &t, false), session_rules(None, &t, false));
        let image = dir.file("shot.png", b"png");
        let folder = dir.0.join("t.agy");
        let text = with_images("look", Some(&folder), &[image.clone(), image.clone()]);
        let copies: Vec<&str> = text.lines().rev().take(2).collect();
        assert!(text.starts_with("look\n\n") && copies[0] != copies[1], "{text}");
        for copy in copies {
            assert!(copy.starts_with(&folder.join("images").display().to_string()) && copy.ends_with("-shot.png"), "{copy}");
            assert_eq!(std::fs::read(copy).unwrap(), b"png");
        }
        assert_eq!(with_images("look", Some(&folder), &[]), "look");
    }

    #[test]
    fn parses_stream_json_events_models_and_usage() {
        let step = |step_type: &str, extra: Value| {
            let mut body = json!({"conversation_id": "s-1", "step_index": 2, "state": "DONE", "step_type": step_type});
            body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            events(&json!({"event": "step_update", "step_update": body}))
        };
        let reply = step("agent_response", json!({"text_delta": "hello", "usage": {"input_tokens": 120, "cache_read_tokens": 40}}));
        assert_eq!(reply, vec![
            AgyEv::Session("s-1".into()),
            AgyEv::TextDelta { id: "agy-s-1-2".into(), text: "hello".into() },
            AgyEv::TextDone { id: "agy-s-1-2".into() },
            AgyEv::Context(160),
            AgyEv::Usage { input: 120, cached: 40, output: 0 },
        ]);
        let tool = step("tool", json!({"tool_name": "run_command", "tool_info": {"parameters": {"CommandLine": "ls"}, "error": {"message": "denied"}}}));
        assert!(tool.contains(&AgyEv::ToolUse { id: "agy-s-1-2".into(), name: "run_command".into(), input: json!({"CommandLine": "ls"}) }));
        assert!(tool.contains(&AgyEv::ToolResult { id: "agy-s-1-2".into(), output: "denied".into(), error: true }));

        let done = json!({"event": "result", "result": {"status": "SUCCESS", "response": "done", "usage": {"input_tokens": 5, "output_tokens": 2}}});
        assert_eq!(events(&done), vec![AgyEv::Result { ok: true, text: "done".into() }]);

        let captured: Vec<AgyEv> = include_str!("../tests/fixtures/agy_quota.jsonl").lines().flat_map(|line| events(&serde_json::from_str(line).unwrap())).collect();
        let Some(AgyEv::Result { ok: false, text }) = captured.last() else { panic!("{captured:?}") };
        assert_eq!(reset_at(text, 1000), Some(1000 + 63 * 3600 + 28 * 60 + 28));

        let parsed = parse_models("Fetching available models...\n- gemini-helium\tGemini Helium\n- gemini-carbon  Gemini Carbon\n");
        assert_eq!(parsed, vec![("gemini-helium".into(), "Gemini Helium".into()), ("gemini-carbon".into(), "Gemini Carbon".into())]);

        let json_models = parse_models(r#"[{"id":"gemini-hydrogen","display_name":"Gemini Hydrogen"}]"#);
        assert_eq!(json_models, vec![("gemini-hydrogen".into(), "Gemini Hydrogen".into())]);

        let usage = parse_usage("5h window: 40% used\n7d window: 80% remaining\n");
        assert_eq!(usage, vec![("5h".into(), 40.0, None), ("7d".into(), 20.0, None)]);
        let usage = parse_usage("Gemini Models\tWeekly Limit Remaining\t62%\t2027-01-03T08:42:05Z\nGemini Models\tFive Hour Limit Remaining\t0%\t2026-12-29T11:29:24Z\n");
        assert_eq!(usage, vec![("7d".into(), 38.0, Some(1_798_965_725)), ("5h".into(), 100.0, Some(1_798_543_764))]);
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
            launched: vec![],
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
    fn a_walled_thread_runs_antigravity_that_cannot_read_another_project() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::core::tests::TestDir::new();
        let projects = crate::core::tests::TestDir::new();
        let core = dir.core();
        let (own, other) = (projects.0.join("own"), projects.0.join("other"));
        for folder in [&own, &other] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("notes"), "n\n").unwrap();
        }
        let script = own.join("agy");
        let reads = |as_name: &str, folder: &Path| format!("{as_name}=no; read x 2>/dev/null < '{}' && {as_name}=yes", folder.join("notes").display());
        std::fs::write(&script, format!("#!/bin/sh\nread line\n{}\n{}\necho '{{\"event\":\"step_update\",\"step_update\":{{\"step_index\":1,\"state\":\"DONE\",\"step_type\":\"agent_response\",\"text_delta\":\"mine='\"$mine\"' theirs='\"$theirs\"'\"}}}}'\necho '{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"\"}}}}'\nread line\n", reads("mine", &own), reads("theirs", &other))).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        core.update(|st| (st.settings.agy.enabled, st.settings.agy.path) = (true, script.to_string_lossy().into_owned()));
        core.open_project(&other.to_string_lossy());
        let project = core.open_project(&own.to_string_lossy());
        let id = core.new_thread(&project, Provider::Agy, "default", None);
        core.edit(&id, |t| t.walled = true);
        core.send(&id, "read both");
        wait_until_idle(&core, &id);
        let st = core.lock();
        let said: Vec<&str> = st.thread(&id).unwrap().items.iter().map(|i| i.text.as_str()).collect();
        assert!(said.contains(&"mine=yes theirs=no"), "{said:?}");
    }

    #[test]
    fn a_confined_antigravity_runs_nothing_and_keeps_none_of_the_saved_allow_rules() {
        let exe = Path::new("/usr/local/bin/agy");
        let gemini = Path::new(&std::env::var_os("HOME").unwrap()).join(".gemini");
        let walled = confinement(false, &["/other".into()], "/work", None, exe);
        assert!(walled.hidden.contains(&"/other".into()) && !walled.hidden.contains(&"/work/AGENTS.md".into()));
        assert_eq!(walled.writable, [PathBuf::from("/work")]);
        assert_eq!(walled.runs, [exe.to_path_buf(), "/usr/bin/security".into()]);
        assert!(walled.guarded.contains(&"/work/.git".into()) && walled.unloadable == [PathBuf::from("/work")]);
        assert!(walled.state.iter().all(|path| path.starts_with(gemini.join("antigravity-cli")) || path.starts_with(gemini.join("config/projects"))));
        assert!(!walled.state.contains(&gemini.join("antigravity-cli/settings.json")));
        let untrusted = confinement(true, &[], "/work", None, exe);
        for name in ["AGENTS.md", "GEMINI.md", ".agents", ".agent", ".gemini"] {
            assert!(untrusted.hidden.contains(&Path::new("/work").join(name)), "{name}");
        }

        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let id = core.new_thread(&core.open_project("/tmp"), Provider::Agy, "default", None);
        let mut t = core.lock().thread(&id).unwrap().summary();
        let saved = r#"{"permissions": {"allow": ["command(*)", "mcp(github/*)"]}}"#;
        let rules = session_rules(Some(saved), &t, true);
        assert_eq!(rules["permissions"]["allow"], json!(["mcp(leo/leo_run)"]));
        assert_eq!(rules["toolPermission"], "request-review");
        let denied = |t: &Thread, confined| session_rules(None, t, confined)["permissions"]["deny"].to_string();
        assert!(!denied(&t, false).contains("command(*)"));
        for need in ["command(*)", "read_url(*)", "execute_url(*)", ".gemini", "Library/Keychains"] {
            assert!(denied(&t, true).contains(need), "{need}");
        }
        assert!(!denied(&t, true).contains("mcp(*)"));
        t.harness.pull.fixing = Some(Default::default());
        assert!(denied(&t, true).contains("mcp(*)"));
    }

    #[test]
    fn a_later_turn_fails_when_antigravity_exits_and_a_noisy_one_does_not_hang() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let id = fake_agy(&core, &dir, r#"read line
head -c 300000 /dev/zero | tr '\0' x >&2
echo >&2
echo '{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"one"}}'
echo '{"event":"result","result":{"status":"SUCCESS","response":"one"}}'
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
echo '{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"'$word'"}}'
echo '{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response"}}'
echo '{"event":"result","result":{"status":"SUCCESS","response":""}}'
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

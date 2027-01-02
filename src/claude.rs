use crate::core::{Core, LOST_SESSION, TurnEnd, kill_group, spawn, with_stderr};
use crate::options;
use crate::state::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Write};
use std::process::ChildStdin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(test)]
const IDLE_REAP: Duration = Duration::from_secs(600);

pub struct Proc {
    pub(crate) pid: u32,
    stdin: Mutex<ChildStdin>,
    last_used: Mutex<Instant>,
    /// Text item currently being streamed, if any.
    streaming: Mutex<Option<String>>,
    turn: Mutex<ProcTurn>,
    background: Mutex<BackgroundTasks>,
    walls: Vec<std::path::PathBuf>,
    reach: crate::state::Reach,
    temp_closed: bool,
    fixing: bool,
    foreign: bool,
    backup: Option<(String, String)>,
    suggests: bool,
    tools: Vec<crate::tools::Tool>,
}

#[derive(Default)]
struct BackgroundTasks {
    // Tool-use ID -> task ID, once Claude reports it.
    running: HashMap<String, Option<String>>,
    finished: HashSet<String>,
    // Tool-use ID -> what it runs, for the list the person can open.
    labels: HashMap<String, String>,
    blocking: HashMap<String, (String, String)>,
}

/// A background task or terminal the person can see: its id and what it runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BgTask {
    pub id: String,
    pub label: String,
    pub can_stop: bool,
    pub item_id: Option<String>,
}

impl BackgroundTasks {
    fn end(&mut self, task: Option<&str>, tool: Option<&str>) -> bool {
        if task.is_some_and(|id| self.blocking.remove(id).is_some() || self.finished.contains(id)) {
            return false;
        }
        let key = if let Some(tool) = tool {
            Some(tool.to_owned())
        } else {
            self.running.iter().find(|(key, id)| task.is_some_and(|task| key.as_str() == task || id.as_deref() == Some(task)))
                .map(|(key, _)| key.clone())
                // shortcut: older messages can lack correlation IDs, so infer only when one unidentified task remains.
                .or_else(|| {
                    let mut pending = self.running.iter().filter(|(_, id)| id.is_none());
                    let (key, _) = pending.next()?;
                    (pending.next().is_none()).then(|| key.clone())
                })
        };
        let Some(key) = key else { return false };
        let Some(id) = self.running.remove(&key) else { return false };
        self.labels.remove(&key);
        if let Some(id) = id.or_else(|| task.map(str::to_owned)) {
            self.finished.insert(id);
        }
        true
    }
}

#[derive(Default)]
struct ProcTurn {
    number: u64,
    ready: bool,
    answered: bool,
    interrupt: Option<String>,
    inputs: HashMap<String, Value>,
    /// Edit tool-use id -> file, noted once the tool result says the edit succeeded.
    edits: HashMap<String, String>,
    /// Files whose overwrite was refused once this turn; the retry after a Read goes through.
    clashed: std::collections::HashSet<String>,
}

impl Proc {
    pub(crate) fn has_background(&self) -> bool {
        !self.background.lock().unwrap().running.is_empty()
    }

    pub(crate) fn can_reap(&self, limit: Duration, unattended: bool, busy: bool) -> bool {
        let idle = self.last_used.lock().unwrap().elapsed();
        let timeout = if unattended { limit.min(Duration::from_secs(30)) } else { limit };
        should_reap(idle, timeout, busy)
            && !self.background.lock().unwrap().running.values().any(|task| task.is_some() || idle < limit)
    }

    /// Running background tasks. The CLI needs its own task ID to stop one.
    pub(crate) fn background_list(&self) -> Vec<BgTask> {
        let background = self.background.lock().unwrap();
        let mut list: Vec<BgTask> = background
            .running
            .iter()
            .map(|(tool, task)| BgTask {
                id: task.clone().unwrap_or_else(|| tool.clone()),
                label: background.labels.get(tool).cloned().unwrap_or_default(),
                can_stop: task.is_some(),
                item_id: None,
            })
            .collect();
        list.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.id.cmp(&b.id)));
        list
    }

    fn write(&self, v: &Value) -> Result<(), String> {
        write_line(&mut self.stdin.lock().unwrap_or_else(|e| e.into_inner()), v)
    }
}

fn write_line(w: &mut ChildStdin, v: &Value) -> Result<(), String> {
    writeln!(w, "{v}").and_then(|_| w.flush()).map_err(|e| format!("Claude stopped accepting input: {e}"))
}

/// What a thread's folder makes off limits.
#[derive(Default)]
pub struct Fence {
    pub walls: Vec<std::path::PathBuf>,
    pub reach: crate::state::Reach,
    /// The Git folder and link that a fix may read but not change.
    pub git: Vec<std::path::PathBuf>,
    /// A stranger wrote the code in the folder.
    pub foreign: bool,
    pub temp_closed: bool,
}

pub(crate) const TEMP_FOLDERS: [&str; 2] = ["/tmp", "/private/tmp"];

pub(crate) const PACKAGE_CACHES: [&str; 23] = [
    "~/.cargo/registry", "~/.cargo/git", "~/.cargo/.package-cache", "~/.cargo/.package-cache-mutate", "~/.cargo/.global-cache", "~/.cargo/.global-cache-journal",
    "~/.npm/_cacache", "~/.npm/_logs", "~/.npm/_npx", "~/.cache/uv", "~/.cache/pip", "~/.cache/node-gyp", "~/.bun/install/cache", "~/go/pkg/mod", "~/.gradle/caches", "~/.m2/repository",
    "~/Library/pnpm/store", "~/Library/Caches/pip", "~/Library/Caches/pnpm", "~/Library/Caches/Yarn", "~/Library/Caches/go-build", "~/Library/Caches/node-gyp", "~/Library/Caches/org.swift.swiftpm",
];

pub fn args(t: &Thread, prefs: &Settings, mcp_config: Option<&std::path::Path>, token_dir: Option<&std::path::Path>, fence: &Fence, rtk: bool) -> Vec<String> {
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
    if t.run_model() != "default" {
        a.extend(["--model".into(), t.run_model().to_string()]);
    }
    if let Some(s) = &t.session {
        a.extend(["--resume".into(), s.clone()]);
    }
    if t.on_borrowed_session() {
        a.push("--fork-session".into());
    }
    if let Some(path) = mcp_config {
        a.extend(["--mcp-config".into(), path.to_string_lossy().into_owned()]);
    }
    // Bash runs in Claude's OS sandbox (writes confined to the project); every command still
    // reaches leo, which answers in Auto mode unless crate::gate flags it.
    let mut settings = json!({"sandbox": {"enabled": true, "autoAllowBashIfSandboxed": false}});
    // Leads' MCP tokens live here; a Read deny also binds sandboxed Bash, so no thread can act as another.
    let tokens = token_dir.map(|dir| dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()));
    let mut denied_paths: Vec<String> = tokens.iter().map(|dir| format!("Read(/{}/**)", dir.display())).collect();
    for path in &fence.git {
        denied_paths.push(format!("Edit(/{})", path.display()));
        denied_paths.push(format!("Edit(/{}/**)", path.display()));
    }
    for wall in &fence.walls {
        for rule in ["Read", "Edit"] {
            denied_paths.push(format!("{rule}(/{})", wall.display()));
            denied_paths.push(format!("{rule}(/{}/**)", wall.display()));
        }
    }
    denied_paths.push("CronCreate".into());
    settings["permissions"] = json!({"deny": denied_paths, "ask": ["Bash", "Monitor", "mcp__*", "RemoteTrigger"]});
    if !fence.reach.open.is_empty() {
        settings["permissions"]["additionalDirectories"] = json!(fence.reach.open);
    }
    let kept: Vec<_> = fence.reach.read_only(&[".git/hooks", ".git/config"]).collect();
    if !kept.is_empty() {
        settings["sandbox"]["filesystem"]["denyWrite"] = json!(kept);
    }
    if t.walled {
        settings["permissions"]["ask"] = json!(["Bash", "Monitor", "mcp__*", "Edit", "Write", "NotebookEdit", "RemoteTrigger"]);
    }
    let picks = options::picks(t, options::claude(t.run_model()));
    let ultracode = !fence.foreign && options::ultracode(&picks);
    if let Some(effort) = if ultracode { Some("xhigh") } else { t.run_effort().map(String::as_str) } {
        a.extend(["--effort".into(), effort.into()]);
    }
    for (option, value) in picks {
        match option.as_str() {
            options::SPEED => settings["fastMode"] = json!(value == options::FAST),
            options::ULTRACODE if !fence.foreign => settings["ultracode"] = json!(ultracode),
            _ => {}
        }
    }
    if let Some(hints) = system_hints(prefs.terse_replies, t.is_worker()) {
        a.extend(["--append-system-prompt".into(), hints]);
    }
    if !t.walled && !t.fixing() && !fence.foreign {
        let temp = format!("tmp/claude-{}", unsafe { libc::getuid() });
        settings["sandbox"]["network"] = json!({"allowLocalBinding": true, "allowUnixSockets": [format!("/private/{temp}"), format!("/{temp}")]});
        settings["sandbox"]["enableWeakerNetworkIsolation"] = json!(true);
        settings["sandbox"]["filesystem"]["allowWrite"] = json!([if fence.temp_closed { &[] } else { &TEMP_FOLDERS[..] }, &PACKAGE_CACHES].concat());
    }
    if t.fixing() {
        // Strangers' text started this: no internet and no way out of the sandbox, whatever the person's or the project's settings allow.
        settings["sandbox"]["allowUnsandboxedCommands"] = json!(false);
        settings["sandbox"]["network"] = json!({"deniedDomains": ["*"], "allowLocalBinding": t.fix_serves(fence.foreign)});
        settings["sandbox"]["failIfUnavailable"] = json!(true);
        // What it read must not reach later sessions as something Claude remembers.
        settings["autoMemoryEnabled"] = json!(false);
    }
    if (t.walled || t.fixing() || fence.foreign) && !t.is_worker() {
        a.push("--strict-mcp-config".into());
    }
    // A project's settings run hooks and helpers outside the sandbox, so never those a stranger could have written.
    // A lean worker has none of the user's MCP servers or personal settings in its context.
    let sources = match (t.is_worker(), fence.foreign) {
        _ if t.fixing() => Some(""),
        (true, true) => Some(""),
        (true, false) => Some("project"),
        (false, true) => Some("user"),
        (false, false) => None,
    };
    if let Some(sources) = sources {
        a.extend(["--setting-sources".into(), sources.into()]);
    }
    settings["promptCacheTtl"] = json!(if prefs.lead_cache_1h && !t.is_worker() { "1h" } else { "5m" });
    if t.is_worker() {
        if !t.connectors || t.walled || t.fixing() || fence.foreign {
            a.push("--strict-mcp-config".into());
        }
        // The user's rtk when installed, else leo's own output compaction.
        let hook = if rtk { Some("rtk hook claude".to_string()) } else { crate::compact::hook_command() };
        if !t.scout && let Some(command) = hook {
            settings["hooks"] = json!({"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": command}]}]});
        }
    } else {
        // Leads keep the user's own settings, rtk hook included; without rtk they get leo's.
        if !rtk && let Some(command) = crate::compact::hook_command() {
            settings["hooks"] = json!({"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": command}]}]});
        }
    }
    if let Some(command) = crate::compact::hook_command_for("claude-output") {
        settings["hooks"]["PostToolUse"] = json!([{"matcher": "^Bash$", "hooks": [{"type": "command", "command": command, "timeout": 10}]}]);
    }
    // Captains and confined threads delegate only through leo (the tool is `Agent`, once `Task`); scouts cannot edit.
    let mut denied = vec![];
    if t.leads_only_through_leo() || !t.is_worker() && fence.foreign {
        denied.push("Agent,Task");
    }
    if t.is_worker() && t.scout {
        denied.push("Write,Edit,MultiEdit,NotebookEdit");
    }
    if t.fixing() {
        denied.push("WebFetch,WebSearch");
    }
    if !denied.is_empty() {
        a.extend(["--disallowedTools".into(), denied.join(",")]);
    }
    a.extend(["--settings".into(), settings.to_string()]);
    a
}

/// What a fix may not edit. The globs also stop its shell from creating an instruction file in a new place.
fn fix_denials(cwd: &str) -> Vec<std::path::PathBuf> {
    let anywhere = crate::git::LOADED.iter().map(|name| std::path::Path::new(cwd).join("**").join(name));
    crate::git::guarded(cwd).into_iter().chain(anywhere).collect()
}

fn knows_suggestions(path: &str) -> bool {
    static KNOWN: Mutex<Option<(String, bool)>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, knows)) = known.as_ref().filter(|(seen, _)| seen == path) {
        return *knows;
    }
    let Some(program) = crate::env::resolve("claude", path) else { return false };
    let mut help = std::process::Command::new(program);
    help.arg("--help").env("PATH", crate::env::login_path());
    let Ok((status, out, _)) = crate::env::run_capped(&mut help, Duration::from_secs(10), 256 << 10) else { return false };
    let knows = String::from_utf8_lossy(&out).contains("--prompt-suggestions");
    if status.success() {
        *known = Some((path.to_owned(), knows));
    }
    knows
}

fn wants_suggestions(core: &Core, id: &str) -> bool {
    let path = {
        let st = core.lock();
        let wanted = st.settings.suggest_next && st.thread(id).is_some_and(crate::core::suggest::may_suggest);
        wanted.then(|| st.settings.claude.path.clone())
    };
    path.is_some_and(|path| knows_suggestions(&path)) && !core.runs_foreign_code(id)
}

fn ensure(core: &Arc<Core>, id: &str, turn: u64) -> Result<Option<Arc<Proc>>, String> {
    let (reach, temp_closed) = (core.reach(id), core.temp_closed());
    let suggests = wants_suggestions(core, id);
    let tools = crate::tools::given(core, id);
    let (t, cwd, prefs, walls) = {
        let st = core.lock();
        let Some(t) = st.thread(id).filter(|t| t.active_turn(turn)) else { return Ok(None) };
        let walls = st.walls(t, core.store.dir());
        if let Some(p) = core.claude.lock().unwrap().get(id).filter(|p| p.walls == walls && p.reach == reach && p.temp_closed == temp_closed && p.fixing == t.fixing() && p.backup == t.overload.backup && (p.tools == tools && p.suggests == suggests || p.has_background() && p.tools.iter().all(|tool| tools.contains(tool)))) {
            *p.turn.lock().unwrap() = ProcTurn { number: turn, ..ProcTurn::default() };
            return Ok(Some(p.clone()));
        }
        let cwd = thread_dir(&st, t);
        if cwd.is_empty() {
            return Err("project is gone".into());
        }
        (t.summary(), cwd, st.settings.clone(), walls)
    };
    let backup = t.overload.backup.clone();
    core.kill_agent(id);
    core.edit(id, Thread::stop_helpers);
    // Every thread gets leo's tools: workers for leo.context, leads also to delegate.
    let cfg = match core.mcp.get() {
        Some(m) => {
            let theirs = if tools.is_empty() { vec![] } else { crate::tools::claude_own(Some(std::path::Path::new(&cwd))) };
            Some(m.claude_config_file(id, &crate::tools::ready(&tools, &theirs))?)
        }
        _ => None,
    };
    let git = if t.fixing() { fix_denials(&cwd) } else { vec![] };
    let fence = Fence { walls: walls.clone(), reach: reach.clone(), git, foreign: core.runs_foreign_code(id), temp_closed };
    let mut a = args(&t, &prefs, cfg.as_deref(), core.mcp.get().map(|m| m.dir()), &fence, crate::env::resolve("rtk", "").is_some());
    if suggests {
        a.push("--prompt-suggestions=true".into());
    }
    let (mut child, stderr) = match spawn(core, "claude", &a, &cwd, &[("MCP_TOOL_TIMEOUT", "1800000".into()), ("CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS", "0".into())]) {
        Ok(pair) => pair,
        Err(e) => {
            if let Some(path) = cfg {
                let _ = std::fs::remove_file(path);
            }
            return Err(e);
        }
    };
    core.log_event("proc_spawn", id, json!({"program": "claude", "pid": child.id()}));
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let proc = Arc::new(Proc {
        pid: child.id(),
        stdin: Mutex::new(child.stdin.take().ok_or("no stdin")?),
        last_used: Mutex::new(Instant::now()),
        streaming: Mutex::new(None),
        turn: Mutex::new(ProcTurn { number: turn, ..ProcTurn::default() }),
        background: Mutex::default(),
        walls,
        reach,
        temp_closed,
        foreign: fence.foreign,
        fixing: t.fixing(),
        backup,
        suggests,
        tools,
    });
    let registered = {
        let st = core.lock();
        let active = st.thread(id).is_some_and(|t| t.active_turn(turn));
        if active {
            core.claude.lock().unwrap().insert(id.to_string(), proc.clone());
        }
        active
    };
    let (core2, id2, proc2, mut token_file) = (core.clone(), id.to_string(), proc.clone(), cfg);
    std::thread::spawn(move || {
        for line in crate::env::lines_lossy(BufReader::new(stdout)) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                // A retry frame is not progress: an endless reconnect loop must still reach the stall check.
                if v["subtype"] != "api_retry" {
                    let turn = proc2.turn.lock().unwrap().number;
                    core2.alive(&id2, turn);
                }
                // Claude has read its MCP config by the time it reports init; the token stays only in its memory.
                if v["type"] == "system" && v["subtype"] == "init" && let Some(path) = token_file.take() {
                    let _ = std::fs::remove_file(path);
                }
                handle(&core2, &id2, &proc2, &v);
            }
        }
        // Stdout closed: remove any unread MCP token file, then end the group and reap safely.
        if let Some(path) = token_file.take() {
            let _ = std::fs::remove_file(path);
        }
        let code = crate::core::kill_group_and_wait(&mut child);
        core2.log_event("proc_exit", &id2, json!({"program": "claude", "pid": proc2.pid, "code": code}));
        core2.remove_pid(proc2.pid);
        let (turn, replaced) = {
            let mut map = core2.claude.lock().unwrap();
            let turn = map.get(&id2).is_some_and(|p| Arc::ptr_eq(p, &proc2)).then(|| {
                map.remove(&id2);
                proc2.turn.lock().unwrap().number
            });
            (turn, map.contains_key(&id2))
        };
        if !replaced {
            core2.edit(&id2, Thread::stop_helpers);
        }
        if let Some(turn) = turn {
            let gone = session_missing(&stderr.lock().unwrap_or_else(|e| e.into_inner()));
            let base = if gone {
                format!("Claude could not find the earlier conversation, {LOST_SESSION}")
            } else {
                "Claude stopped during this turn. Send again to continue".into()
            };
            core2.end_turn(&id2, turn, TurnEnd::Failed(with_stderr(&base, &stderr)));
        }
    });
    if !registered {
        kill_group(proc.pid);
        return Ok(None);
    }
    let init = json!({"type": "control_request", "request_id": uuid::Uuid::new_v4().to_string(), "request": {"subtype": "initialize"}});
    if let Err(e) = proc.write(&init) {
        let mut map = core.claude.lock().unwrap();
        if map.get(id).is_some_and(|p| Arc::ptr_eq(p, &proc)) {
            map.remove(id);
        }
        drop(map);
        kill_group(proc.pid);
        return Err(e);
    }
    Ok(Some(proc))
}

/// Largest image file sent to Claude, in bytes.
pub(crate) const IMAGE_CAP: u64 = 5 * 1024 * 1024;

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// One image content block per readable file; a file that is too big or unreadable is skipped with a notice.
pub(crate) fn image_blocks(paths: &[String], cap: u64) -> (Vec<Value>, Vec<String>) {
    let (mut blocks, mut notices) = (vec![], vec![]);
    for p in paths {
        let name = std::path::Path::new(p).file_name().map_or(p.clone(), |n| n.to_string_lossy().into_owned());
        let ext = p.rsplit('.').next().unwrap_or("").to_lowercase();
        let Some(media) = [("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp")]
            .iter()
            .find_map(|(e, m)| (*e == ext).then_some(*m))
        else {
            notices.push(format!("{name} is not a PNG, JPEG, GIF or WebP image, so it was not sent"));
            continue;
        };
        match std::fs::metadata(p).map(|m| m.len()) {
            Ok(len) if len > cap => notices.push(format!("{name} is over {} MB, so it was not sent", cap >> 20)),
            Ok(_) => match std::fs::read(p) {
                Ok(b) => blocks.push(json!({"type": "image", "source": {"type": "base64", "media_type": media, "data": base64(&b)}})),
                Err(e) => notices.push(format!("{name} could not be read ({e}), so it was not sent")),
            },
            Err(e) => notices.push(format!("{name} could not be read ({e}), so it was not sent")),
        }
    }
    (blocks, notices)
}

/// The stream-json user message: plain text, or text plus image blocks. Claude expands `@path` mentions itself.
fn user_message(text: &str, images: Vec<Value>) -> Value {
    if images.is_empty() {
        return json!({"type": "user", "message": {"role": "user", "content": text}});
    }
    let text = (!text.is_empty()).then(|| json!({"type": "text", "text": text}));
    json!({"type": "user", "message": {"role": "user", "content": text.into_iter().chain(images).collect::<Vec<_>>()}})
}

pub fn send(core: &Arc<Core>, id: &str, turn: u64, text: &str, images: &[String]) -> Result<(), String> {
    let (blocks, notices) = image_blocks(images, IMAGE_CAP);
    if !notices.is_empty() {
        core.edit_turn(id, turn, |t| t.items.extend(notices.iter().map(|n| Item::new(Kind::Notice, n.clone()))));
    }
    if text.is_empty() && blocks.is_empty() {
        return Err("no image could be sent".into());
    }
    let Some(p) = ensure(core, id, turn)? else { return Ok(()) };
    *p.last_used.lock().unwrap() = Instant::now();
    {
        let mut w = p.stdin.lock().unwrap_or_else(|e| e.into_inner());
        if !core.lock().thread(id).is_some_and(|t| t.active_turn(turn)) {
            return Ok(());
        }
        p.turn.lock().unwrap().ready = true;
        write_line(&mut w, &user_message(text, blocks))?;
    }
    interrupt(core, id, turn);
    Ok(())
}

/// Write a user message into the running turn; Claude reads it once its current tool calls finish.
pub fn steer(core: &Core, id: &str, turn: u64, text: &str) -> Result<(), String> {
    let p = core.claude.lock().unwrap().get(id).cloned().ok_or("Claude is not running this turn")?;
    let mut w = p.stdin.lock().unwrap_or_else(|e| e.into_inner());
    let live = {
        let active = p.turn.lock().unwrap();
        active.number == turn && active.ready && active.interrupt.is_none()
    };
    if !live || !core.lock().thread(id).is_some_and(|t| t.active_turn(turn) && t.status != Status::Stopping) {
        return Err("Claude is not accepting input for this turn".into());
    }
    write_line(&mut w, &json!({"type": "user", "message": {"role": "user", "content": text}}))
}

pub fn interrupt(core: &Core, id: &str, turn: u64) {
    let Some(p) = core.claude.lock().unwrap().get(id).cloned() else { return };
    let mut w = p.stdin.lock().unwrap_or_else(|e| e.into_inner());
    if !core.lock().thread(id).is_some_and(|t| t.turn == turn && t.status == Status::Stopping) {
        return;
    }
    let request = {
        let mut active = p.turn.lock().unwrap();
        if active.number != turn || !active.ready || active.interrupt.is_some() {
            return;
        }
        active.interrupt.insert(uuid::Uuid::new_v4().to_string()).clone()
    };
    let _ = write_line(&mut w, &json!({"type": "control_request", "request_id": request, "request": {"subtype": "interrupt"}}));
}

pub(crate) fn stop_task(core: &Core, id: &str, task: &str) {
    let Some(proc) = core.claude.lock().unwrap().get(id).cloned() else { return };
    if proc.background.lock().unwrap().running.values().any(|id| id.as_deref() == Some(task)) {
        let request = uuid::Uuid::new_v4().to_string();
        if let Err(error) = proc.write(&json!({"type": "control_request", "request_id": request, "request": {"subtype": "stop_task", "task_id": task}})) {
            core.notice(id, format!("Could not stop Claude task: {error}"));
        }
    }
}

/// Approve with the original tool input echoed back, as Claude requires.
pub fn answer(core: &Core, id: &str, turn: u64, request: &str, allow: bool) -> bool {
    respond(core, id, turn, request, |input| permission_response(request, allow, Some(input)))
}

/// Leads the reason, which has the first line of an approval's detail to itself.
pub const NEEDS_APPROVAL: &str = "Needs approval because it ";
pub(crate) const NOBODY: &str = "No one can answer questions here. Decide, state your assumption in your reply, and continue.";

/// Answer an `AskUserQuestion` by denying the tool with the person's answers as the reason, which the model reads.
pub fn answer_question(core: &Core, id: &str, turn: u64, request: &str, asked: &[Question], answers: &[Vec<String>]) -> bool {
    respond(core, id, turn, request, |_| deny_response(request, &question_reply(asked, answers)))
}

fn question_reply(asked: &[Question], answers: &[Vec<String>]) -> String {
    match Question::summary(asked, answers) {
        s if s.is_empty() => "The user chose not to answer. Decide, state your assumption in your reply, and continue.".into(),
        s => format!("The user answered your question in leo; do not ask again. Their answers:\n{s}\nContinue with these answers."),
    }
}

/// The questions in an `AskUserQuestion` tool input.
fn questions_of(input: &Value) -> Vec<Question> {
    let asked = input["questions"].as_array().into_iter().flatten();
    asked.enumerate().filter_map(|(n, q)| Question::from_json(n.to_string(), q)).collect()
}

fn respond(core: &Core, id: &str, turn: u64, request: &str, reply: impl FnOnce(&Value) -> Value) -> bool {
    let Some(p) = core.claude.lock().unwrap().get(id).cloned() else { return false };
    let mut w = p.stdin.lock().unwrap_or_else(|e| e.into_inner());
    let input = {
        let mut active = p.turn.lock().unwrap();
        if active.number != turn {
            return false;
        }
        active.inputs.remove(request)
    };
    input.is_some_and(|input| write_line(&mut w, &reply(&input)).is_ok())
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

fn upsert_limit(limits: &mut Vec<(String, f64, Option<i64>)>, window: String, percent: f64, resets_at: Option<i64>) {
    if let Some(limit) = limits.iter_mut().find(|limit| limit.0 == window) {
        *limit = (window, percent, resets_at);
    } else {
        limits.push((window, percent, resets_at));
    }
}

fn record_window(core: &Core, window: String, percent: f64, resets_at: Option<i64>) {
    core.usage_warn("Claude", &window, percent, resets_at);
    if window == "seven_day" {
        core.week_reading(Provider::Claude, percent, resets_at);
    }
    core.note_plan_updated();
    core.update(|st| upsert_limit(&mut st.claude_limits, window, percent, resets_at));
}

fn handle(core: &Arc<Core>, id: &str, proc: &Proc, v: &Value) {
    for (window, percent, resets_at) in rate_windows(v) {
        record_window(core, window, percent, resets_at);
    }
    if v["type"] == "prompt_suggestion" {
        let turn = proc.turn.lock().unwrap().number;
        if let Some(text) = v["suggestion"].as_str().filter(|_| proc.suggests) {
            core.suggested(id, turn, text);
        }
        return;
    }
    // Claude starts a turn of its own when a background task finishes after the last one ended.
    if v["type"] == "system" && v["subtype"] == "init" {
        let ended = {
            let last = proc.turn.lock().unwrap();
            (last.answered && !last.ready).then_some(last.number)
        };
        let current = core.claude.lock().unwrap().get(id).is_some_and(|p| std::ptr::eq(p.as_ref(), proc));
        if current && let Some(turn) = ended {
            let shown = core.follow_up_turn(id, Provider::Claude, turn, |number| *proc.turn.lock().unwrap() = ProcTurn { number, ready: true, ..ProcTurn::default() });
            // A turn leo will not show must not keep running tools or waiting on an approval nobody sees.
            let idle = !core.lock().thread(id).is_some_and(Thread::busy);
            if shown.is_none() && idle && proc.turn.lock().unwrap().number == turn {
                let hidden = core.claude.lock().unwrap().remove(id);
                if let Some(hidden) = hidden {
                    crate::core::kill_group(hidden.pid);
                }
                return;
            }
        }
    }
    let (turn, ready) = {
        let active = proc.turn.lock().unwrap();
        (active.number, active.ready)
    };
    let active = (ready || v["type"] == "system") && core.lock().thread(id).is_some_and(|t| t.active_turn(turn));
    if !active && !matches!(v["type"].as_str(), Some("user" | "system")) {
        return;
    }
    for ev in events(v) {
        match ev {
            Ev::ForegroundStarted { task, tool, description } => {
                proc.background.lock().unwrap().blocking.insert(task, (tool, description));
            }
            Ev::BackgroundMoved(task) => {
                let mut background = proc.background.lock().unwrap();
                if let Some((tool, description)) = background.blocking.remove(&task) {
                    background.running.insert(tool.clone(), Some(task));
                    background.labels.insert(tool, description);
                    drop(background);
                    core.update(|_| ());
                }
            }
            Ev::BackgroundStarted { task, tool, description } => {
                let mut background = proc.background.lock().unwrap();
                if !background.finished.contains(&task) {
                    background.running.insert(tool.clone(), Some(task));
                    background.labels.entry(tool).or_insert(description);
                    drop(background);
                    core.update(|_| ());
                }
            }
            Ev::Helpers(seen) => core.see_helpers(id, seen),
            Ev::BackgroundEnded { task, tool } => {
                let changed = proc.background.lock().unwrap().end(task.as_deref(), tool.as_deref());
                if changed {
                    // The follow-up turn is about to start, so this process is not idle.
                    *proc.last_used.lock().unwrap() = Instant::now();
                    core.update(|_| ());
                }
            }
            _ if !active => continue,
            Ev::Session(s) => {
                if core.lock().thread(id).is_some_and(|t| t.on_borrowed_session() && t.imported.as_ref() == Some(&s)) {
                    core.claude.lock().unwrap().remove(id);
                    kill_group(proc.pid);
                    core.end_turn(id, turn, TurnEnd::Failed("Claude did not copy the terminal chat, so this turn was stopped".into()));
                    return;
                }
                if core.edit_turn(id, turn, |t| {
                    if t.session.as_ref() != Some(&s) {
                        *proc.background.lock().unwrap() = BackgroundTasks::default();
                    }
                    t.hold_session(s, crate::core::unix_now());
                }) {
                    core.checkpoint(id);
                }
            }
            Ev::TextDelta(d) => {
                let mut cur = proc.streaming.lock().unwrap();
                let item_id = cur.get_or_insert_with(|| uuid::Uuid::new_v4().to_string()).clone();
                core.edit_turn(id, turn, |t| match t.item_mut(&item_id) {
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
                core.edit_turn(id, turn, |t| match streamed.and_then(|s| t.item_mut(&s).map(|i| i.id.clone())) {
                    Some(sid) => {
                        let i = t.item_mut(&sid).unwrap();
                        i.text = full;
                        i.done = true;
                    }
                    None => t.items.push(Item::new(Kind::Assistant, full)),
                });
            }
            Ev::ThinkingDelta(d) => {
                core.edit_turn(id, turn, |t| match t.items.iter_mut().rev().find(|i| i.peer.is_none()).filter(|i| i.kind == Kind::Thinking && !i.done) {
                    Some(i) => i.text.push_str(&d),
                    None => {
                        let mut i = Item::new(Kind::Thinking, d);
                        i.done = false;
                        t.items.push(i);
                    }
                });
            }
            Ev::Thinking(text) => {
                // The final block replaces the live one; blocks finish in the order they started.
                core.edit_turn(id, turn, |t| match t.items.iter_mut().find(|i| i.kind == Kind::Thinking && !i.done) {
                    Some(i) => {
                        i.text = text;
                        i.done = true;
                    }
                    None => t.items.push(Item::new(Kind::Thinking, text)),
                });
            }
            // The question card is its record, and the tool reads as failed because the answer rides a denial.
            Ev::Preparing { name, .. } | Ev::ToolUse { name, .. } if name == "AskUserQuestion" => {}
            Ev::Preparing { id: tid, name } => {
                core.edit_turn(id, turn, |t| {
                    if t.item_mut(&tid).is_none() {
                        let mut i = Item::new(Kind::Tool, format!("Preparing {name}…"));
                        i.id = tid;
                        i.done = false;
                        t.items.push(i);
                    }
                });
            }
            Ev::Plan(steps) => {
                core.apply_plan(id, turn, |plan| *plan = steps);
            }
            Ev::PlanAdd(text) => {
                core.apply_plan(id, turn, |plan| {
                    if !plan.iter().any(|s| s.text == text) {
                        plan.push(Step { text, status: StepStatus::Pending });
                    }
                });
            }
            // shortcut: Claude numbers tasks 1, 2, … in creation order, so the id is read as a plan index; a plan mixing TodoWrite and Task* may map wrong.
            Ev::PlanSet(task, status) => {
                core.apply_plan(id, turn, |plan| {
                    if let Some(step) = task.parse::<usize>().ok().and_then(|n| plan.get_mut(n.checked_sub(1)?)) {
                        step.status = status;
                    }
                });
            }
            Ev::ToolUse { id: tid, name, input } => {
                if name == "Monitor" || (name == "Bash" && input["run_in_background"] == true) {
                    let mut background = proc.background.lock().unwrap();
                    background.running.entry(tid.clone()).or_default();
                    background.labels.insert(tid.clone(), tool_summary(&name, &input));
                } else if matches!(name.as_str(), "KillShell" | "TaskStop") {
                    let task = input["task_id"].as_str().or(input["shell_id"].as_str());
                    proc.background.lock().unwrap().end(task, None);
                }
                if let Some(path) = edited_path(&name, &input) {
                    proc.turn.lock().unwrap().edits.insert(tid.clone(), path);
                }
                let mut i = Item::new(Kind::Tool, tool_summary(&name, &input));
                i.id = tid.clone();
                // Capped now, not only at the result: a Write's input is the whole file, held and checkpointed until then.
                i.detail = truncate(&serde_json::to_string_pretty(&input).unwrap_or_default(), 8192);
                i.diff = edit_diff(&name, &input);
                i.done = false;
                i.running = crate::state::Running::now();
                core.edit_turn(id, turn, |t| match t.item_mut(&tid) {
                    Some(old) => *old = i,
                    None => t.items.push(i),
                });
            }
            Ev::ToolResult { id: tid, output, error } => {
                {
                    let mut background = proc.background.lock().unwrap();
                    let result = &v["tool_use_result"];
                    let task = result["backgroundTaskId"].as_str().or(result["taskId"].as_str());
                    if error || task.is_some_and(|id| background.finished.contains(id)) {
                        background.running.remove(&tid);
                        background.labels.remove(&tid);
                    } else if let Some(task) = task
                        && let Some(id) = background.running.get_mut(&tid)
                    {
                        *id = Some(task.to_owned());
                    }
                }
                let edited = proc.turn.lock().unwrap().edits.remove(&tid);
                if let Some(path) = edited.filter(|_| !error) {
                    core.record_touched(id, turn, &[path]);
                }
                core.edit_turn(id, turn, |t| {
                    if let Some(i) = t.item_mut(&tid) {
                        // The transcript marks a failed Claude tool by this prefix, as Codex's exit code does.
                        let mark = if error && !i.detail.starts_with("[tool failed]\n") { "[tool failed]\n" } else { "" };
                        i.detail = truncate(&format!("{mark}{}\n\n{}", i.detail, output), 8192);
                        i.done = true;
                    }
                });
                core.note_pictures(id, turn, &tid, &output, None);
            }
            Ev::Permission { request, name, input } => {
                let name = if name == "Monitor" && input["command"].is_string() { "Bash".into() } else { name };
                let (cwd, who) = {
                    let st = core.lock();
                    let Some(t) = st.thread(id).filter(|t| t.active_turn(turn)) else { continue };
                    if t.status == Status::Stopping {
                        continue;
                    }
                    (thread_dir(&st, t), t.summary())
                };
                if name == "AskUserQuestion" {
                    let asked = if core.lock().may_ask(id) { questions_of(&input) } else { vec![] };
                    if asked.is_empty() {
                        core.log_event("approval", id, json!({"how": "deny", "rule": name}));
                        let _ = proc.write(&deny_response(&request, NOBODY));
                        continue;
                    }
                    core.log_event("approval", id, json!({"how": "ask", "rule": name}));
                    core.edit_turn(id, turn, |t| {
                        if t.status == Status::Stopping {
                            return;
                        }
                        proc.turn.lock().unwrap().inputs.insert(request.clone(), input.clone());
                        let mut i = Item::new(Kind::Approval { request, answer: None }, QUESTION);
                        i.detail = serde_json::to_string(&asked).unwrap_or_default();
                        t.items.push(i);
                        t.status = Status::WaitingApproval;
                    });
                    continue;
                }
                if let Some(file) = input["file_path"].as_str().filter(|f| name == "Write" && std::path::Path::new(&cwd).join(f).is_file())
                    && let Some(other) = core.write_clash(id, file)
                    && proc.turn.lock().unwrap().clashed.insert(file.to_string())
                {
                    core.log_event("approval", id, json!({"how": "block", "rule": "overwrite"}));
                    let msg = format!("{file} was just edited by {other}. Read it again and use Edit, so both changes are kept.");
                    core.edit_turn(id, turn, |t| t.items.push(Item::new(Kind::Notice, format!("Stopped a rewrite of {file} that would drop {other}'s edit"))));
                    let _ = proc.write(&deny_response(&request, &msg));
                    continue;
                }
                let verdict = crate::gate::under(&core.picks(id), || crate::gate::judge_for(&who, &name, &input, crate::gate::Bounds::new(&cwd, &proc.reach.open).closed(proc.foreign)));
                let free = core.runs_free(id);
                let folder = cwd.clone();
                let verdict = crate::gate::settle(verdict, free);
                let left = input["command"].as_str().filter(|_| input["dangerouslyDisableSandbox"] == true && proc.foreign);
                let verdict = verdict.max(left.map_or(crate::gate::Verdict::Allow, |cmd| crate::gate::foreign_guard(true, free, cmd, &cwd)));
                let verdict = verdict.max(crate::gate::publish_guard(&who, &name, input["command"].as_str().unwrap_or_default())).max(crate::gate::fix_guard(&who, &name, &input, &cwd));
                let verdict = core.decide(id, verdict, free, &name, std::slice::from_ref(&input), &cwd);
                let shell = input["command"].as_str().filter(|cmd| name == "Bash" && !cmd.trim().is_empty() && matches!(verdict, crate::gate::Verdict::Ask(_)))
                    .map(|cmd| crate::state::ShellCommand {
                        provider: Provider::Claude, command: cmd.into(), cwd, outside_sandbox: input["dangerouslyDisableSandbox"] == true,
                    });
                if let Some(cmd) = &shell
                    && core.lock().thread(id).is_some_and(|t| t.active_turn(turn) && t.status != Status::Stopping && t.command_allowed(cmd))
                {
                    core.log_event("approval", id, json!({"how": "auto", "rule": "allowed here"}));
                    let _ = proc.write(&permission_response(&request, true, Some(&input)));
                    continue;
                }
                let why = match verdict {
                    crate::gate::Verdict::Allow => {
                        core.log_event("approval", id, json!({"how": "auto", "rule": name}));
                        let _ = proc.write(&permission_response(&request, true, Some(&input)));
                        continue;
                    }
                    crate::gate::Verdict::Block(why) => {
                        core.log_event("approval", id, json!({"how": "block", "rule": why}));
                        core.edit_turn(id, turn, |t| t.items.push(Item::new(Kind::Notice, format!("Blocked a command that {why}"))));
                        let _ = proc.write(&deny_response(&request, &crate::gate::refusal(why)));
                        continue;
                    }
                    crate::gate::Verdict::Ask(why) => why,
                };
                let asked = crate::asked::Edit::of_tool(&name, &input, &folder, why).map_or_else(String::new, |edit| edit.saved());
                core.edit_turn(id, turn, |t| {
                    if t.status == Status::Stopping {
                        return;
                    }
                    proc.turn.lock().unwrap().inputs.insert(request.clone(), input.clone());
                    let mut i = Item::new(Kind::Approval { request, answer: None }, approval_title(&name));
                    if let Some(cmd) = shell.filter(|_| t.can_remember_command()) {
                        t.context.pending_commands.insert(i.id.clone(), cmd);
                    }
                    i.detail = if name == "Bash" {
                        let raw = input["command"].as_str().unwrap_or_default();
                        let command = truncate(&crate::compact::unwrap(raw).unwrap_or_else(|| raw.to_string()), 8192);
                        let sandbox = if input["dangerouslyDisableSandbox"] == true { "\n(outside the sandbox)" } else { "" };
                        format!("{NEEDS_APPROVAL}{why}\n{command}{sandbox}")
                    } else {
                        tool_summary(&name, &input)
                    };
                    i.diff = asked;
                    t.items.push(i);
                    t.status = Status::WaitingApproval;
                });
            }
            Ev::Compacted { pre, post } => {
                core.log_event("compact", id, json!({"pre": pre, "post": post}));
                core.edit_turn(id, turn, |t| t.compacted(Some(pre), Some(post)));
            }
            Ev::Retry(msg) => {
                core.retry_notice(id, turn, "Claude is retrying: ", &msg);
            }
            Ev::Window(window) if window > 0 => {
                core.edit_turn(id, turn, |t| t.context_window = window);
            }
            Ev::Window(_) => {}
            Ev::ContextTokens(tokens) => {
                core.edit_turn(id, turn, |t| t.context_tokens = tokens);
                core.warn_context(id, turn);
            }
            Ev::Usage { input, writes, cached, output } => {
                core.edit_turn(id, turn, |t| {
                    t.usage.input = t.usage.input.saturating_add(input);
                    t.usage.claude_cache_writes = t.usage.claude_cache_writes.saturating_add(writes);
                    t.usage.cached = t.usage.cached.saturating_add(cached);
                    t.usage.output = t.usage.output.saturating_add(output);
                    t.usage.turns = t.usage.turns.saturating_add(1);
                });
            }
            Ev::Result { text, error } => {
                *proc.last_used.lock().unwrap() = Instant::now();
                proc.streaming.lock().unwrap().take();
                {
                    let mut finished = proc.turn.lock().unwrap();
                    (finished.ready, finished.answered) = (false, true);
                }
                let end = match error {
                    Some(e) if session_missing(&e) => TurnEnd::Failed(format!("{e}. The earlier conversation is gone, {LOST_SESSION}")),
                    Some(e) => TurnEnd::Failed(e),
                    None => TurnEnd::Completed(text),
                };
                core.end_turn(id, turn, end);
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Ev {
    Session(String),
    TextDelta(String),
    Text(String),
    Thinking(String),
    ThinkingDelta(String),
    /// A tool_use block began streaming; its full `ToolUse` follows.
    Preparing { id: String, name: String },
    ToolUse { id: String, name: String, input: Value },
    ToolResult { id: String, output: String, error: bool },
    BackgroundStarted { task: String, tool: String, description: String },
    ForegroundStarted { task: String, tool: String, description: String },
    BackgroundMoved(String),
    BackgroundEnded { task: Option<String>, tool: Option<String> },
    Permission { request: String, name: String, input: Value },
    Usage { input: u64, writes: u64, cached: u64, output: u64 },
    ContextTokens(u64),
    /// The model's context window from the result's `modelUsage`; 0 when absent.
    Window(u64),
    Compacted { pre: u64, post: u64 },
    /// The CLI is retrying a failed API call itself (`system/api_retry`).
    Retry(String),
    Result { text: Option<String>, error: Option<String> },
    Helpers(Vec<(Helper, Option<HelperStatus>)>),
    /// TodoWrite: the agent's whole plan.
    Plan(Vec<Step>),
    /// TaskCreate: one new pending step.
    PlanAdd(String),
    /// TaskUpdate: a task id and its new status.
    PlanSet(String, StepStatus),
}

fn step_status(s: &str) -> Option<StepStatus> {
    match s {
        "pending" => Some(StepStatus::Pending),
        "in_progress" => Some(StepStatus::Active),
        "completed" => Some(StepStatus::Done),
        _ => None,
    }
}

/// Claude's todo tools as plan changes instead of tool rows; `None` for any other tool or an input that does not parse.
fn plan_event(name: &str, input: &Value) -> Option<Ev> {
    let status = |v: &Value| v.as_str().and_then(step_status);
    match name {
        "TodoWrite" => {
            let todos = input["todos"].as_array()?;
            Some(Ev::Plan(todos.iter().filter_map(|t| Some(Step { text: t["content"].as_str()?.into(), status: status(&t["status"])? })).collect()))
        }
        "TaskCreate" => Some(Ev::PlanAdd(input["subject"].as_str().or(input["content"].as_str())?.into())),
        "TaskUpdate" => Some(Ev::PlanSet(input["taskId"].as_str().or(input["id"].as_str())?.into(), status(&input["status"])?)),
        _ => None,
    }
}

/// Fetch the plan windows off the UI thread; `/usage` answers without a model call.
pub fn read_usage(core: &Arc<Core>) -> bool {
    let path = core.lock().settings.claude.path.clone();
    let Some(binary) = crate::env::resolve("claude", &path) else { return false };
    let mut command = std::process::Command::new(binary);
    command
        .args(["-p", "/usage", "--output-format", "json", "--setting-sources", "", "--strict-mcp-config", "--no-session-persistence", "--tools", ""])
        .env("PATH", crate::env::login_path())
        .current_dir(std::env::temp_dir());
    let Ok((status, stdout, _)) = crate::env::run_capped(&mut command, Duration::from_secs(30), 64 * 1024) else { return false };
    let Ok(v) = serde_json::from_slice::<Value>(&stdout) else { return false };
    if !status.success() {
        return false;
    }
    let windows = usage_windows(v["result"].as_str().unwrap_or_default(), crate::core::unix_now());
    if windows.is_empty() {
        return false;
    }
    for (window, percent, resets_at) in windows {
        record_window(core, window, percent, resets_at);
    }
    true
}

/// (window, percent used, reset unix seconds) from the text of `/usage`.
fn usage_windows(text: &str, now: i64) -> Vec<(String, f64, Option<i64>)> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let window = match name {
                "Current session" => "five_hour",
                "Current week (all models)" => "seven_day",
                _ => return None,
            };
            let percent = rest.split_once("% used")?.0.trim().parse().ok()?;
            let resets_at = rest.split_once("resets ").and_then(|(_, at)| dated_reset(at, now));
            Some((window.to_string(), percent, resets_at))
        })
        .collect()
}

/// `Dec 28 at 4am` on the local clock, or a bare clock time.
fn dated_reset(at: &str, now: i64) -> Option<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut words = at.split_whitespace();
    let month = words.next()?;
    match MONTHS.iter().position(|m| *m == month) {
        Some(month) => {
            let day = words.next()?.trim_end_matches(',').parse().ok()?;
            let (hour, min) = clock_of(at.split_once(" at ")?.1)?;
            Some(crate::core::local_date(now, month as i32, day, hour, min))
        }
        None => clock_of(at).map(|(hour, min)| crate::core::next_local(now, hour, min)),
    }
}

/// (window, percent used, reset unix seconds) of a `rate_limit_event`; `utilization` is a 0..1 fraction.
fn rate_windows(v: &Value) -> Vec<(String, f64, Option<i64>)> {
    let info = &v["rate_limit_info"];
    let one = |name: &str, w: &Value| Some((name.to_string(), w["utilization"].as_f64()? * 100.0, w["resetsAt"].as_i64()));
    match info["unifiedWindows"].as_object() {
        Some(ws) => ws.iter().filter_map(|(name, w)| one(name, w)).collect(),
        None => one(info["rateLimitType"].as_str().unwrap_or_default(), info).into_iter().collect(),
    }
}

fn task_notification(text: &str) -> Option<Ev> {
    let (_, body) = text.split_once("<task-notification>")?;
    let (body, _) = body.split_once("</task-notification>")?;
    let tag = |name: &str| {
        let (_, rest) = body.split_once(format!("<{name}>").as_str())?;
        let (value, _) = rest.split_once(format!("</{name}>").as_str())?;
        Some(value.trim())
    };
    matches!(tag("status"), Some("completed" | "failed" | "killed" | "stopped")).then(|| Ev::BackgroundEnded {
        task: tag("task-id").map(str::to_owned),
        tool: tag("tool-use-id").map(str::to_owned),
    })
}

fn helper_events(v: &Value) -> Option<Ev> {
    let task = v["task_id"].as_str().filter(|_| v["type"] == "system")?;
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let ended = |value: &Value| match value.as_str()? {
        "completed" => Some(HelperStatus::Done),
        "failed" => Some(HelperStatus::Failed),
        "killed" | "stopped" => Some(HelperStatus::Stopped),
        _ => None,
    };
    let usage = &v["usage"];
    let totals = Helper {
        id: task.into(),
        tokens: usage["total_tokens"].as_u64().unwrap_or_default(),
        millis: usage["duration_ms"].as_u64().unwrap_or_default(),
        ..Default::default()
    };
    let seen = match v["subtype"].as_str()? {
        "task_started" if matches!(v["task_type"].as_str(), Some("local_agent" | "local_workflow")) => {
            let name = v["workflow_name"].as_str().or(v["description"].as_str()).unwrap_or("Agent");
            vec![(Helper { name: name.into(), ..totals }, Some(HelperStatus::Running))]
        }
        "task_updated" => vec![(totals, Some(ended(&v["patch"]["status"])?))],
        "task_progress" | "task_notification" => {
            let report = if v["summary_is_report"] == true { text(&v["summary"]) } else { String::new() };
            let mut seen = vec![(Helper { report, ..totals }, ended(&v["status"]))];
            let agents = v["workflow_progress"].as_array().into_iter().flatten().filter(|a| a["type"] == "workflow_agent");
            seen.extend(agents.filter_map(|a| {
                let helper = Helper {
                    id: format!("{task}/{}", a["index"].as_u64()?),
                    parent: Some(task.into()),
                    name: a["label"].as_str().filter(|l| !l.is_empty()).unwrap_or("Agent").into(),
                    model: text(&a["model"]),
                    tokens: a["tokens"].as_u64().unwrap_or_default(),
                    millis: a["durationMs"].as_u64().unwrap_or_default(),
                    report: text(&a["resultPreview"]),
                    ..Default::default()
                };
                let status = match a["state"].as_str() {
                    Some("done") => HelperStatus::Done,
                    Some("error" | "failed") => HelperStatus::Failed,
                    _ => HelperStatus::Running,
                };
                Some((helper, Some(status)))
            }));
            seen
        }
        _ => return None,
    };
    Some(Ev::Helpers(seen))
}

/// Normalize one stream-json line into zero or more events.
pub fn events(v: &Value) -> Vec<Ev> {
    let mut evs: Vec<Ev> = helper_events(v).into_iter().chain(turn_events(v)).collect();
    // A sub-agent's words and context size are its own, not this thread's.
    if v["parent_tool_use_id"].is_string() {
        evs.retain(|ev| !matches!(ev, Ev::Text(_) | Ev::TextDelta(_) | Ev::Thinking(_) | Ev::ThinkingDelta(_) | Ev::ContextTokens(_) | Ev::Plan(_) | Ev::PlanAdd(_) | Ev::PlanSet(..)));
    }
    evs
}

fn turn_events(v: &Value) -> Vec<Ev> {
    let s = |p: &str| v.pointer(p).and_then(Value::as_str).map(str::to_string);
    match v["type"].as_str() {
        Some("system") if v["subtype"] == "init" => s("/session_id").map(Ev::Session).into_iter().collect(),
        Some("system") if v["subtype"] == "task_started" && v["task_type"] == "local_bash" => {
            let description = s("/description").unwrap_or_default();
            match (s("/task_id"), s("/tool_use_id")) {
                (Some(task), Some(tool)) if v["is_backgrounded"] == false => vec![Ev::ForegroundStarted { task, tool, description }],
                (Some(task), Some(tool)) => vec![Ev::BackgroundStarted { task, tool, description }],
                _ => vec![],
            }
        }
        Some("system") if v["subtype"] == "task_updated" && v["patch"]["is_backgrounded"] == true => s("/task_id").map(Ev::BackgroundMoved).into_iter().collect(),
        Some("system") if (v["subtype"] == "task_notification" && matches!(v["status"].as_str(), Some("completed" | "failed" | "killed" | "stopped")))
            || (v["subtype"] == "task_updated" && matches!(v["patch"]["status"].as_str(), Some("completed" | "failed" | "killed"))) =>
        {
            vec![Ev::BackgroundEnded { task: s("/task_id"), tool: s("/tool_use_id") }]
        }
        Some("system") if v["subtype"] == "compact_boundary" => {
            let meta = &v["compact_metadata"];
            match (meta["pre_tokens"].as_u64(), meta["post_tokens"].as_u64()) {
                (Some(pre), Some(post)) => vec![Ev::Compacted { pre, post }],
                _ => vec![],
            }
        }
        Some("system") if v["subtype"] == "api_retry" => {
            let why = v["error"].as_str().unwrap_or("API error");
            let status = v["error_status"].as_u64().map(|c| format!(" {c}")).unwrap_or_default();
            let tries = match (v["attempt"].as_u64(), v["max_retries"].as_u64()) {
                (Some(a), Some(m)) => format!(" ({a}/{m})"),
                _ => String::new(),
            };
            vec![Ev::Retry(format!("{why}{status}{tries}"))]
        }
        Some("stream_event") => {
            let e = &v["event"];
            let block = &e["content_block"];
            match (e["type"].as_str(), e["delta"]["type"].as_str()) {
                (Some("content_block_delta"), Some("text_delta")) => e["delta"]["text"].as_str().map(|t| Ev::TextDelta(t.into())).into_iter().collect(),
                // Empty deltas come from redacted thinking and would only leave a blank row.
                (Some("content_block_delta"), Some("thinking_delta")) => {
                    e["delta"]["thinking"].as_str().filter(|t| !t.is_empty()).map(|t| Ev::ThinkingDelta(t.into())).into_iter().collect()
                }
                (Some("content_block_start"), _) if block["type"] == "tool_use" && !matches!(block["name"].as_str(), Some("TodoWrite" | "TaskCreate" | "TaskUpdate")) => {
                    match (block["id"].as_str(), block["name"].as_str()) {
                        (Some(id), Some(name)) => vec![Ev::Preparing { id: id.into(), name: name.into() }],
                        _ => vec![],
                    }
                }
                _ => vec![],
            }
        }
        Some("assistant") => {
            let message = &v["message"];
            let usage = &message["usage"];
            let context = usage["input_tokens"].as_u64().map(|input| {
                Ev::ContextTokens(
                    input
                        .saturating_add(usage["cache_read_input_tokens"].as_u64().unwrap_or_default())
                        .saturating_add(usage["cache_creation_input_tokens"].as_u64().unwrap_or_default()),
                )
            });
            context
                .into_iter()
                .chain(message["content"].as_array().into_iter().flatten().filter_map(|b| match b["type"].as_str()? {
                    "text" => Some(Ev::Text(b["text"].as_str()?.into())),
                    // Redacted or empty thinking blocks carry nothing to show.
                    "thinking" => Some(Ev::Thinking(b["thinking"].as_str().filter(|t| !t.trim().is_empty())?.into())),
                    "tool_use" => {
                        let (id, name, input) = (b["id"].as_str()?, b["name"].as_str()?, &b["input"]);
                        Some(plan_event(name, input).unwrap_or_else(|| Ev::ToolUse { id: id.into(), name: name.into(), input: input.clone() }))
                    }
                    _ => None,
                }))
                .collect()
        }
        Some("user") if v["message"]["content"].is_string() => {
            v["message"]["content"].as_str().and_then(task_notification).into_iter().collect()
        }
        Some("user") => v["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                if b["type"] == "text" {
                    return task_notification(b["text"].as_str()?);
                }
                if b["type"] != "tool_result" {
                    return None;
                }
                let output = match &b["content"] {
                    Value::String(s) => s.clone(),
                    Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                    _ => String::new(),
                };
                Some(Ev::ToolResult { id: b["tool_use_id"].as_str()?.into(), output, error: b["is_error"] == true })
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
            let window = v["modelUsage"].as_object().and_then(|m| m.values().filter_map(|u| u["contextWindow"].as_u64()).max());
            vec![
                Ev::Window(window.unwrap_or_default()),
                Ev::Usage {
                    input: tokens("input_tokens").saturating_add(tokens("cache_creation_input_tokens")),
                    writes: tokens("cache_creation_input_tokens"),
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
    if let Some(sub) = v["subtype"].as_str().filter(|s| !matches!(*s, "" | "success")) {
        body = format!("{body} ({sub})");
    }
    let low = body.to_lowercase();
    let word = |w| low.split(|c: char| !c.is_ascii_alphanumeric()).any(|x| x == w);
    if crate::core::usage_spent(&body) {
        format!("Usage limit reached: {body}")
    } else if word("401") || ["authentication", "login"].iter().any(|k| low.contains(k)) {
        format!("Claude is signed out. Sign in from Settings, then send again: {body}")
    } else {
        body
    }
}

/// When a usage-limit failure says the plan resets ("try again at 6:02 AM", "resets 3pm"): the next
/// local occurrence of that clock time after `now`.
pub(crate) fn reset_at(why: &str, now: i64) -> Option<i64> {
    let low = why.to_lowercase();
    ["try again at", "resets at", "reset at", "resets"].iter().find_map(|marker| {
        low.match_indices(marker).find_map(|(i, _)| {
            let (hour, min) = clock_of(&low[i + marker.len()..])?;
            Some(crate::core::next_local(now, hour, min))
        })
    })
}

/// `6:02 am`, `3pm` or `15:30` at the start of `s`, as (hour, minute).
fn clock_of(s: &str) -> Option<(i32, i32)> {
    let s = s.trim_start();
    let s = s.strip_prefix("at ").unwrap_or(s).trim_start();
    let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let n = digits(s).min(2);
    let hour: i32 = s[..n].parse().ok()?;
    let (min, colon, rest) = match s[n..].strip_prefix(':') {
        Some(r) => (r[..digits(r).min(2)].parse().ok()?, true, &r[digits(r).min(2)..]),
        None => (0, false, &s[n..]),
    };
    let rest = rest.trim_start();
    let pm = rest.starts_with("pm");
    let hour = if pm || rest.starts_with("am") {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour % 12 + if pm { 12 } else { 0 }
    } else if colon && hour < 24 {
        hour
    } else {
        return None;
    };
    (min < 60).then_some((hour, min))
}

/// The file one of Claude's edit tools writes.
fn edited_path(name: &str, input: &Value) -> Option<String> {
    if !matches!(name, "Write" | "Edit" | "MultiEdit" | "NotebookEdit") {
        return None;
    }
    input["file_path"].as_str().or(input["notebook_path"].as_str()).map(str::to_string)
}

/// "- " old lines and "+ " new lines of an Edit, MultiEdit or Write input, for the transcript row.
pub(crate) fn edit_diff(name: &str, input: &Value) -> String {
    let mut out = String::new();
    let mut add = |sign: &str, text: &Value| text.as_str().unwrap_or_default().lines().for_each(|l| out.push_str(&format!("{sign} {l}\n")));
    match name {
        "Edit" => {
            add("-", &input["old_string"]);
            add("+", &input["new_string"]);
        }
        "MultiEdit" => {
            for e in input["edits"].as_array().into_iter().flatten() {
                add("-", &e["old_string"]);
                add("+", &e["new_string"]);
            }
        }
        "Write" => add("+", &input["content"]),
        _ => {}
    }
    truncate(out.trim_end(), 8192)
}

pub fn tool_summary(name: &str, input: &Value) -> String {
    let field = ["command", "file_path", "path", "pattern", "url", "query", "description"].iter().find_map(|k| input[*k].as_str());
    match field {
        Some(f) => format!("{name} {}", f.lines().next().unwrap_or("")),
        None => name.to_string(),
    }
}

pub(crate) fn approval_title(name: &str) -> String {
    match name {
        "Bash" => "Run a command".into(),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => "Edit a file".into(),
        "WebFetch" | "WebSearch" => "Use the web".into(),
        n => format!("Use {n}"),
    }
}

pub fn start_reaper(core: &Arc<Core>) {
    core.wake_due(crate::core::unix_now(), true);
    let weak = Arc::downgrade(core);
    std::thread::spawn(move || {
        let mut swept = Instant::now();
        let mut housekept = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let Some(core) = weak.upgrade() else { return };
            core.resume_due(crate::core::unix_now());
            core.wake_due(crate::core::unix_now(), false);
            let limit = Duration::from_secs(core.lock().settings.idle_minutes.max(1) * 60);
            core.reap_claude(limit);
            if swept.elapsed() < Duration::from_secs(60) {
                continue;
            }
            swept = Instant::now();
            core.collect_garbage(Duration::from_secs(300));
            core.check_stalls(crate::core::stall_limit());
            // Codex keeps its turn-time memory (hundreds of MiB) until the process exits, and restarting it costs under a second.
            crate::codex::reap_idle(&core, limit.min(Duration::from_secs(120)));
            if housekept.elapsed() >= Duration::from_secs(86_400) {
                housekept = Instant::now();
                core.housekeep();
            }
        }
    });
}

pub fn should_reap(idle_for: Duration, limit: Duration, busy: bool) -> bool {
    !busy && idle_for >= limit
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::BufRead;
    use crate::core::tests::{TestDir, thread};

    fn fixture() -> Vec<Value> {
        include_str!("../tests/fixtures/claude.jsonl").lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    #[test]
    fn user_message_carries_image_blocks_and_skips_oversized_ones() {
        let dir = TestDir::new();
        let small = dir.file("s.PNG", &[0, 1, 2, 250]);
        let big = dir.file("b.png", &[7; 40]);
        let odd = dir.file("n.txt", b"x");
        let (blocks, notices) = image_blocks(&[small, big, odd, "/nope/x.png".into()], 32);
        assert_eq!(notices.len(), 3, "{notices:?}");
        assert!(notices[0].starts_with("b.png is over") && notices[1].starts_with("n.txt is not"), "{notices:?}");
        assert_eq!(blocks, [json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAEC+g=="}})]);
        let msg = user_message("what is this", blocks.clone());
        assert_eq!(msg["message"]["content"], json!([{"type": "text", "text": "what is this"}, blocks[0]]));
        assert_eq!(user_message("hi", vec![])["message"]["content"], "hi");
        assert_eq!(user_message("", blocks.clone())["message"]["content"], json!([blocks[0]]));
        assert_eq!([base64(b"M"), base64(b"Ma"), base64(b"Man")], ["TQ==", "TWE=", "TWFu"]);
    }

    #[test]
    fn captured_sub_agents_are_tracked_and_stay_out_of_the_thread() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let lines = include_str!("../tests/fixtures/claude_subagents.jsonl").lines();
        for ev in lines.flat_map(|line| events(&serde_json::from_str(line).unwrap())) {
            match ev {
                Ev::Helpers(seen) => core.see_helpers(&id, seen),
                Ev::BackgroundEnded { .. } | Ev::ForegroundStarted { .. } | Ev::BackgroundMoved(_) => {}
                other => panic!("a sub-agent line reached the thread: {other:?}"),
            }
        }
        let helpers = core.lock().thread(&id).unwrap().helpers.clone();
        let seen: Vec<_> = helpers.iter().map(|h| (h.name.as_str(), h.parent.as_deref(), h.status, h.tokens)).collect();
        assert_eq!(
            seen,
            [
                ("two-ok-check", None, HelperStatus::Done, 48_452),
                ("check:1", Some("task1"), HelperStatus::Done, 24_226),
                ("check:2", Some("task1"), HelperStatus::Done, 24_226),
                ("Reply ok", None, HelperStatus::Done, 26_138),
            ]
        );
        assert_eq!(helpers[3].report, "ok");
    }

    #[test]
    fn a_prompt_suggestion_reaches_the_thread_after_its_turn_ended() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (_reader, writer) = std::io::pipe().unwrap();
        let proc = Proc {
            pid: u32::MAX >> 1,
            stdin: Mutex::new(ChildStdin::from(std::os::fd::OwnedFd::from(writer))),
            last_used: Mutex::new(Instant::now()),
            streaming: Mutex::new(None),
            turn: Mutex::new(ProcTurn { number: 1, answered: true, ..ProcTurn::default() }),
            background: Mutex::default(),
            walls: vec![], reach: Default::default(), temp_closed: false,
            fixing: false,
            foreign: false,
            backup: None,
            suggests: true, tools: Default::default(),
        };
        core.update(|st| st.settings.suggest_next = true);
        core.edit(&id, |t| {
            (t.provider, t.status, t.turn) = (Provider::Claude, Status::Idle, 1);
            t.items.push(Item::new(Kind::Assistant, "Done."));
        });
        handle(&core, &id, &proc, &json!({"type": "prompt_suggestion", "suggestion": "Now add a test for it", "session_id": "s"}));
        let t = core.lock().thread(&id).cloned().unwrap();
        assert_eq!(core.suggestion(&t).as_deref(), Some("Now add a test for it"));
        assert_eq!(t.items.len(), 1);
    }

    #[test]
    fn a_captured_follow_up_after_a_background_task_reaches_the_thread() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (_reader, writer) = std::io::pipe().unwrap();
        let proc = Arc::new(Proc {
            pid: u32::MAX >> 1,
            stdin: Mutex::new(ChildStdin::from(std::os::fd::OwnedFd::from(writer))),
            last_used: Mutex::new(Instant::now()),
            streaming: Mutex::new(None),
            turn: Mutex::new(ProcTurn { number: 1, ready: true, ..ProcTurn::default() }),
            background: Mutex::default(),
            walls: vec![], reach: Default::default(), temp_closed: false,
            fixing: false,
            foreign: false,
            backup: None,
            suggests: true,
            tools: vec![],
        });
        core.claude.lock().unwrap().insert(id.clone(), proc.clone());
        core.edit(&id, |t| (t.provider, t.status, t.turn) = (Provider::Claude, Status::Running, 1));
        for line in include_str!("../tests/fixtures/claude_followup.jsonl").lines() {
            handle(&core, &id, &proc, &serde_json::from_str(line).unwrap());
        }
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        let said: Vec<&str> = t.items.iter().filter(|i| i.kind == Kind::Assistant).map(|i| i.text.as_str()).collect();
        assert_eq!(said, ["started", "harbor"]);
        assert_eq!((t.status, t.turn, t.final_text.as_deref()), (Status::Idle, 2, Some("harbor")));
    }

    #[test]
    fn lifting_a_fix_ends_its_workers_process() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&id));
        core.edit(&worker, |t| t.harness.pull.fixing = Some(Default::default()));
        let (_reader, writer) = std::io::pipe().unwrap();
        let proc = Arc::new(Proc {
            pid: u32::MAX >> 1,
            stdin: Mutex::new(ChildStdin::from(std::os::fd::OwnedFd::from(writer))),
            last_used: Mutex::new(Instant::now()),
            streaming: Mutex::new(None),
            turn: Mutex::new(ProcTurn::default()),
            background: Mutex::default(),
            walls: vec![], reach: Default::default(), temp_closed: false,
            fixing: true,
            foreign: false,
            backup: None,
            suggests: true,
            tools: vec![],
        });
        core.claude.lock().unwrap().insert(worker.clone(), proc);
        core.lift_workers(&id);
        assert!(!core.claude.lock().unwrap().contains_key(&worker));
    }

    #[test]
    fn interrupt_ack_waits_for_result_and_keeps_the_process() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (_reader, writer) = std::io::pipe().unwrap();
        let proc = Arc::new(Proc {
            pid: u32::MAX >> 1,
            stdin: Mutex::new(ChildStdin::from(std::os::fd::OwnedFd::from(writer))),
            last_used: Mutex::new(Instant::now()),
            streaming: Mutex::new(None),
            turn: Mutex::new(ProcTurn { number: 1, ready: true, interrupt: Some("stop".into()), ..ProcTurn::default() }),
            background: Mutex::default(),
            walls: vec![], reach: Default::default(), temp_closed: false,
            fixing: false,
            foreign: false,
            backup: None,
            suggests: true,
            tools: vec![],
        });
        core.claude.lock().unwrap().insert(id.clone(), proc.clone());
        core.edit(&id, |t| {
            t.provider = Provider::Claude;
            t.status = Status::Stopping;
            t.turn = 1;
        });
        handle(&core, &id, &proc, &control_response("stop", json!({})));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Stopping);
        handle(&core, &id, &proc, &json!({"type": "result", "subtype": "error_during_execution", "is_error": true}));
        assert!(Arc::ptr_eq(&core.claude.lock().unwrap()[&id], &proc));
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.usage.turns, 1);
        assert_eq!(t.status, Status::Idle);
        assert_eq!(t.items.last().unwrap().text, "Stopped");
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
    fn edit_inputs_become_short_diffs() {
        let edit = json!({"old_string": "a\nb", "new_string": "c"});
        assert_eq!(edit_diff("Edit", &edit), "- a\n- b\n+ c");
        let multi = json!({"edits": [edit, {"old_string": "x", "new_string": "y"}]});
        assert_eq!(edit_diff("MultiEdit", &multi), "- a\n- b\n+ c\n- x\n+ y");
        assert_eq!(edit_diff("Write", &json!({"content": "one\ntwo\n"})), "+ one\n+ two");
        assert_eq!(edit_diff("Bash", &json!({"command": "ls"})), "");
        let big = edit_diff("Write", &json!({"content": "x".repeat(20_000)}));
        assert!(big.len() < 8300 && big.contains("\n… truncated"));
    }

    #[test]
    fn streamed_blocks_parse_into_events() {
        let stream = |event: Value| json!({"type": "stream_event", "event": event});
        assert_eq!(
            events(&stream(json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "t1", "name": "Edit", "input": {}}}))),
            vec![Ev::Preparing { id: "t1".into(), name: "Edit".into() }]
        );
        let todo = stream(json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "t2", "name": "TodoWrite"}}));
        assert!(events(&todo).is_empty());
        let thought = |text: &str| stream(json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": text}}));
        assert_eq!(events(&thought("hm")), vec![Ev::ThinkingDelta("hm".into())]);
        assert!(events(&thought("")).is_empty());
    }

    #[test]
    fn streamed_rows_are_replaced_by_the_final_blocks() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (proc, _reader) = live_proc(&core, &id, true);
        let stream = |event: Value| json!({"type": "stream_event", "event": event});
        let thought = |text: &str| stream(json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": text}}));
        handle(&core, &id, &proc, &thought("let me "));
        handle(&core, &id, &proc, &thought("think"));
        handle(&core, &id, &proc, &stream(json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "t1", "name": "Edit"}})));
        {
            let st = core.lock();
            let items = &st.thread(&id).unwrap().items;
            assert_eq!((items[0].text.as_str(), items[0].done), ("let me think", false));
            assert_eq!((items[1].text.as_str(), items[1].done), ("Preparing Edit…", false));
        }
        let input = json!({"file_path": "/p/a.rs", "old_string": "a", "new_string": "b"});
        let message = json!({"type": "assistant", "message": {"content": [
            {"type": "thinking", "thinking": "let me think."},
            {"type": "tool_use", "id": "t1", "name": "Edit", "input": input}]}});
        handle(&core, &id, &proc, &message);
        let st = core.lock();
        let items = &st.thread(&id).unwrap().items;
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!((items[0].kind.clone(), items[0].text.as_str(), items[0].done), (Kind::Thinking, "let me think.", true));
        assert_eq!((items[1].text.as_str(), items[1].diff.as_str(), items[1].done), ("Edit /p/a.rs", "- a\n+ b", false));
        assert!(items[1].detail.contains("old_string"));
    }

    #[test]
    fn a_note_from_another_thread_does_not_split_a_thought() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (proc, _reader) = live_proc(&core, &id, true);
        let thought = |text: &str| json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": text}}});
        handle(&core, &id, &proc, &thought("let me "));
        let from = crate::state::Peer { thread: "x".into(), art: String::new(), who: "octopus".into(), what: crate::state::PeerNote::Said("See src/cart.rs".into()) };
        core.edit(&id, |t| t.items.push(Item { peer: Some(from), ..Item::new(Kind::Notice, "> See src/cart.rs") }));
        handle(&core, &id, &proc, &thought("think"));
        let st = core.lock();
        let items = &st.thread(&id).unwrap().items;
        assert_eq!((items.len(), items[0].text.as_str()), (2, "let me think"));
    }

    #[test]
    fn upsert_limit_replaces_an_existing_window() {
        let mut limits = Vec::new();
        upsert_limit(&mut limits, "five_hour".into(), 32.0, None);
        upsert_limit(&mut limits, "five_hour".into(), 77.0, Some(1_795_884_600));
        assert_eq!(limits, vec![("five_hour".to_string(), 77.0, Some(1_795_884_600))]);
    }

    #[test]
    fn usage_text_gives_both_windows_and_their_reset_times() {
        let text = "You are currently using your subscription to power your Claude Code usage\n\nCurrent session: 2% used · 4m of 5h · resets Dec 24 at 6:50pm (America/Los_Angeles)\nCurrent week (all models): 31% used · day 4 of 7 · resets Dec 28 at 4am (America/Los_Angeles)\n\nWhat's contributing: 80% of requests";
        let now = crate::core::local_date(1_798_149_000, 11, 24, 14, 0);
        assert_eq!(usage_windows(text, now), [
            ("five_hour".to_string(), 2.0, Some(crate::core::local_date(now, 11, 24, 18, 50))),
            ("seven_day".to_string(), 31.0, Some(crate::core::local_date(now, 11, 28, 4, 0))),
        ]);
        let december = crate::core::local_date(1_798_149_000, 11, 30, 23, 0);
        assert!(dated_reset("Jan 2 at 4am", december).unwrap() > december);
        assert!(usage_windows("Claude is signed out", now).is_empty());
    }

    #[test]
    fn rate_limit_event_carries_utilization_per_window() {
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/claude_rate_limit.jsonl")).unwrap();
        let mut ws = rate_windows(&v);
        ws.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(ws.len(), 2);
        assert_eq!((ws[0].0.as_str(), ws[0].1.round(), ws[0].2), ("five_hour", 32.0, Some(1_795_884_600)));
        assert_eq!((ws[1].0.as_str(), ws[1].1.round(), ws[1].2), ("seven_day", 77.0, Some(1_796_040_000)));
        assert!(rate_windows(&json!({"type": "result"})).is_empty());
    }

    #[test]
    fn parses_thinking_blocks() {
        let line = |thinking: &str| json!({"type": "assistant", "message": {"content": [{"type": "thinking", "thinking": thinking, "signature": "x"}]}});
        assert_eq!(events(&line("Check the tests first.")), vec![Ev::Thinking("Check the tests first.".into())]);
        assert!(events(&line("")).is_empty());
        assert!(!fixture().iter().flat_map(events).any(|e| matches!(e, Ev::Thinking(_))));
    }

    #[test]
    fn parses_result_usage() {
        let result = fixture().into_iter().find(|v| v["type"] == "result").unwrap();
        let evs = events(&result);
        assert_eq!(evs[0], Ev::Window(1_000_000), "the window comes from modelUsage");
        assert_eq!(evs[1], Ev::Usage { input: 24_757, writes: 24_753, cached: 77_826, output: 294 });
    }

    #[test]
    fn parses_latest_assistant_prompt_size() {
        let tokens =
            fixture().iter().flat_map(events).filter_map(|ev| if let Ev::ContextTokens(tokens) = ev { Some(tokens) } else { None }).next_back();
        assert_eq!(tokens, Some(54_984));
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
        assert!(failure(json!({"type": "result", "is_error": true, "result": "API Error: 429"})).starts_with("Usage limit reached:"));
        assert!(failure(json!({"type": "result", "is_error": true, "result": "API Error: 401"})).starts_with("Claude is signed out."));
        let unrelated = "API Error: 400 prompt is too long: 205429 tokens in request 34012";
        assert_eq!(failure(json!({"type": "result", "is_error": true, "result": unrelated})), unrelated);
        let v = json!({"type": "result", "is_error": true, "result": "Invalid authentication credentials. Please run /login"});
        assert!(failure(v).starts_with("Claude is signed out. Sign in from Settings, then send again: "));
        let v = json!({"type": "result", "is_error": true, "errors": ["x".repeat(500)]});
        assert!(failure(v).len() == 300);
        assert!(session_missing("Error: No conversation found with session ID: abc"));
    }

    #[test]
    fn api_retry_becomes_a_retry_event() {
        let v = json!({"type": "system", "subtype": "api_retry", "attempt": 2, "max_retries": 10, "retry_delay_ms": 4000, "error_status": 529, "error": "overloaded_error"});
        assert_eq!(events(&v), vec![Ev::Retry("overloaded_error 529 (2/10)".into())]);
        assert_eq!(events(&json!({"type": "system", "subtype": "api_retry"})), vec![Ev::Retry("API error".into())]);
    }

    #[test]
    fn compact_boundary_updates_context_tokens() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (_reader, writer) = std::io::pipe().unwrap();
        let proc = Proc {
            pid: u32::MAX >> 1,
            stdin: Mutex::new(ChildStdin::from(std::os::fd::OwnedFd::from(writer))),
            last_used: Mutex::new(Instant::now()),
            streaming: Mutex::new(None),
            turn: Mutex::new(ProcTurn { number: 1, ready: true, ..ProcTurn::default() }),
            background: Mutex::default(),
            walls: vec![], reach: Default::default(), temp_closed: false,
            fixing: false,
            foreign: false,
            backup: None,
            suggests: true,
            tools: vec![],
        };
        core.edit(&id, |t| {
            t.provider = Provider::Claude;
            t.status = Status::Running;
            t.turn = 1;
            t.context_tokens = 33_755;
        });
        let boundary = json!({"type": "system", "subtype": "compact_boundary", "compact_metadata": {"trigger": "manual", "pre_tokens": 33755, "post_tokens": 4695}});
        handle(&core, &id, &proc, &boundary);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.context_tokens, 4695);
        assert_eq!(t.items.last().unwrap().text, "Context compacted 34K → 5K tokens");
    }

    fn worker() -> Thread {
        Thread {
            served_models: vec![],
            copilot_account: None,
            interactive_turn: None,
            id: "t".into(),
            name: String::new(),
            project: "p".into(),
            parent: Some("parent".into()),
            title: String::new(),
            provider: Provider::Claude,
            model: "haiku".into(),
            effort: Some("medium".into()),
            options: Default::default(),
            auto: false,
            cwd: None,
            worktree_pending: false,
            worktree_base: None,
            tier: None,
            status: Status::Idle,
            session: Some("s".into()),
            imported: None,
            left: None,
            depth: 1,
            final_text: None,
            last_turn_stopped: false,
            read_turn: 0,
            read_to: None,
            turn_ms: 0,
            usage: Default::default(),
            turn: 0,
            archived: false,
            later: vec![],
            queue: vec![],
            queue_images: vec![],
            settled: false, snooze: None, folder: None, asked_at: 0, kept: false, settled_pull: 0, merged: false, pinned: false, place: 0,
            muted: false,
            unread: false,
            last_active: 0,
            context_tokens: 0,
            context_window: 0,
            context: Default::default(),
            touched_paths: vec![],
            change_trees: Default::default(),
            scout: false,
            connectors: false,
            walled: false,
            captain: None,
            ask_push: false,
            approvals: None,
            sessions: vec![],
            routed_note: None,
            tried_providers: Vec::new(),
            overload: Default::default(),
            resume_at: None,
            resume_text: None,
            handoff: None,
            inherited: None,
            recall: None, project_note: None, rebrief: None,
            pair: None,
            side_of: None,
            harness: Default::default(),
            helpers: Default::default(),
            rev: 0,
            items: vec![],
            loaded: true,
            touched: None,
        }
    }

    #[test]
    fn speed_and_ultracode_follow_the_pick_and_never_reach_a_confined_thread() {
        let mut t = Thread { parent: None, tier: None, model: "claude-opus-5-5".into(), ..worker() };
        let sent = |t: &Thread, fence: &Fence| -> (Value, Value) {
            let settings: Value = serde_json::from_str(args(t, &Settings::default(), None, None, fence, true).last().unwrap()).unwrap();
            (settings["fastMode"].clone(), settings["ultracode"].clone())
        };
        assert_eq!(sent(&t, &Fence::default()), (json!(false), json!(false)));
        t.options = [(options::SPEED, options::FAST), (options::ULTRACODE, options::ON)].map(|(id, value)| (id.to_string(), value.to_string())).into();
        assert_eq!(sent(&t, &Fence::default()), (json!(true), json!(true)));
        let level = |t: &Thread, fence: &Fence| args(t, &Settings::default(), None, None, fence, true).windows(2).find(|w| w[0] == "--effort").map(|w| w[1].clone());
        t.effort = Some("low".into());
        assert_eq!(level(&t, &Fence::default()).as_deref(), Some("xhigh"), "Ultracode is a level of its own");
        assert_eq!(level(&t, &Fence { foreign: true, ..Default::default() }).as_deref(), Some("low"));
        assert_eq!(sent(&t, &Fence { foreign: true, ..Default::default() }).1, Value::Null);
        t.model = "claude-opus-5-6".into();
        assert_eq!(sent(&t, &Fence::default()), (Value::Null, json!(true)), "this model has no fast speed");
        t.walled = true;
        assert_eq!(sent(&t, &Fence::default()).1, Value::Null);
        assert_eq!(level(&t, &Fence::default()).as_deref(), Some("low"));
    }

    #[test]
    fn worker_args_are_lean() {
        let a = args(&worker(), &Settings::default(), None, None, &Fence::default(), true);
        assert!(!a.contains(&"--mcp-config".to_string()));
        assert!(a.windows(2).any(|w| w == ["--resume", "s"]));
        assert!(!a.contains(&"--fork-session".to_string()));
        let borrowed = Thread { imported: Some("s".into()), ..worker() };
        assert!(args(&borrowed, &Settings::default(), None, None, &Fence::default(), true).contains(&"--fork-session".to_string()));
        assert!(a.windows(2).any(|w| w == ["--permission-mode", "default"]));
        assert!(a.windows(2).any(|w| w == ["--effort", "medium"]));
        assert!(a.contains(&"--strict-mcp-config".to_string()));
        assert!(a.iter().any(|x| x.contains("rtk hook claude") && x.contains("\"sandbox\"")));
        let built_in = args(&worker(), &Settings::default(), None, None, &Fence::default(), false);
        let hooks: Value = serde_json::from_str(built_in.last().unwrap()).unwrap();
        let command = hooks["hooks"]["PreToolUse"][0]["hooks"][0]["command"].as_str().unwrap();
        assert_eq!(Some(command), crate::compact::hook_command().as_deref());
        assert!(command.starts_with("'/") && command.ends_with("' --leo-hook claude"));
        let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
        assert!(settings["hooks"]["PostToolUse"][0]["hooks"][0]["command"].as_str().unwrap().ends_with(" --leo-hook claude-output"));
        assert_eq!(settings["promptCacheTtl"], "5m");
        assert!(settings.get("idleCompaction").is_none());
    }

    #[test]
    fn a_sibling_repo_opens_for_writing_but_not_its_hooks() {
        let dir = crate::core::tests::TestDir::new();
        let (core, _, [api, _]) = crate::core::tests::shop(&dir);
        let id = core.new_thread(&api, Provider::Claude, "default", None);
        let web = dir.0.join("shop/web").canonicalize().unwrap();
        let settings = || -> Value {
            let fence = Fence { reach: core.reach(&id), ..Default::default() };
            serde_json::from_str(args(&worker(), &Settings::default(), None, None, &fence, false).last().unwrap()).unwrap()
        };
        let open = settings();
        assert_eq!(open["permissions"]["additionalDirectories"], json!([web]));
        let kept = open["sandbox"]["filesystem"]["denyWrite"].as_array().unwrap().clone();
        assert!(kept.contains(&json!(web.join(".git/hooks"))) && kept.contains(&json!(web.join(".claude"))));
        core.edit(&id, |t| t.walled = true);
        assert!(settings()["permissions"].get("additionalDirectories").is_none());
    }

    #[test]
    fn lead_cleans_output_even_when_rtk_is_installed_without_a_user_hook() {
        let mut lead = worker();
        lead.parent = None;
        let a = args(&lead, &Settings::default(), None, None, &Fence::default(), true);
        let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
        assert_eq!(settings["hooks"]["PostToolUse"][0]["matcher"], "^Bash$");
    }

    #[test]
    fn short_replies_reach_the_system_prompt_only_when_on() {
        let on = args(&worker(), &Settings::default(), None, None, &Fence::default(), false);
        assert!(on.windows(2).any(|w| w == ["--append-system-prompt", TERSE_REPLIES]));
        let off = args(&worker(), &Settings { terse_replies: false, ..Settings::default() }, None, None, &Fence::default(), false);
        assert!(!off.contains(&"--append-system-prompt".to_string()));
        assert_eq!(system_hints(false, false).as_deref(), Some(format!("{SHOW_FILES}\n{OWN_TOOLS}").as_str()));
        assert_eq!(system_hints(true, false), Some(format!("{TERSE_REPLIES}\n{SHOW_FILES}\n{OWN_TOOLS}")));
    }

    #[test]
    fn only_confined_leads_and_captains_lose_subagents_and_scouts_cannot_edit() {
        let denied = |t: &Thread| args(t, &Settings::default(), None, None, &Fence::default(), false).windows(2).find(|w| w[0] == "--disallowedTools").map(|w| w[1].clone());
        let mut lead = worker();
        lead.parent = None;
        assert_eq!(denied(&lead), None);
        for confine in [|t: &mut Thread| t.walled = true, |t: &mut Thread| t.captain = Some(Default::default()), |t: &mut Thread| t.harness.pull.fixing = Some(Default::default())] {
            let mut t = lead.clone();
            confine(&mut t);
            assert!(denied(&t).is_some_and(|tools| tools.contains("Agent,Task")));
        }
        let foreign = Fence { foreign: true, ..Default::default() };
        assert!(args(&lead, &Settings::default(), None, None, &foreign, false).windows(2).any(|w| w[0] == "--disallowedTools" && w[1].contains("Agent,Task")));
        assert_eq!(denied(&worker()), None);
        let mut scout = worker();
        scout.scout = true;
        assert_eq!(denied(&scout).as_deref(), Some("Write,Edit,MultiEdit,NotebookEdit"));
        for rtk in [false, true] {
            let a = args(&scout, &Settings::default(), None, None, &Fence::default(), rtk);
            let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
            assert!(settings["hooks"].get("PreToolUse").is_none());
            assert_eq!(settings["hooks"]["PostToolUse"][0]["matcher"], "^Bash$");
        }
    }

    #[test]
    fn a_worker_reaches_the_users_servers_only_when_asked_and_never_from_a_strangers_code() {
        let strict = |t: &Thread, foreign| args(t, &Settings::default(), None, None, &Fence { foreign, ..Default::default() }, false).contains(&"--strict-mcp-config".to_string());
        let asked = Thread { connectors: true, ..worker() };
        assert_eq!([strict(&worker(), false), strict(&asked, false), strict(&asked, true)], [true, false, true]);
        for confine in [|t: &mut Thread| t.walled = true, |t: &mut Thread| t.harness.pull.fixing = Some(Default::default())] {
            let mut t = asked.clone();
            confine(&mut t);
            assert!(strict(&t, false));
        }
    }

    #[test]
    fn worker_with_a_config_still_ignores_user_servers() {
        let a = args(&worker(), &Settings::default(), Some(std::path::Path::new("/tmp/graph.json")), Some(std::path::Path::new("/leo-tokens")), &Fence::default(), false);
        assert!(a.windows(2).any(|w| w == ["--mcp-config", "/tmp/graph.json"]));
        assert!(a.contains(&"--strict-mcp-config".to_string()));
        let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
        assert_eq!(settings["permissions"]["deny"], json!(["Read(//leo-tokens/**)", "CronCreate"]));
    }

    pub(crate) fn asking_proc(core: &Core, id: &str, requests: &[&str]) -> std::io::PipeReader {
        let (proc, reader) = live_proc(core, id, true);
        proc.turn.lock().unwrap().inputs.extend(requests.iter().map(|r| (r.to_string(), json!({}))));
        reader
    }

    fn live_proc(core: &Core, id: &str, ready: bool) -> (Arc<Proc>, std::io::PipeReader) {
        let (reader, writer) = std::io::pipe().unwrap();
        let proc = Arc::new(Proc {
            pid: u32::MAX >> 1,
            stdin: Mutex::new(ChildStdin::from(std::os::fd::OwnedFd::from(writer))),
            last_used: Mutex::new(Instant::now()),
            streaming: Mutex::new(None),
            turn: Mutex::new(ProcTurn { number: 1, ready, ..ProcTurn::default() }),
            background: Mutex::default(),
            walls: vec![], reach: Default::default(), temp_closed: false,
            fixing: false,
            foreign: false,
            backup: None,
            suggests: true,
            tools: vec![],
        });
        core.claude.lock().unwrap().insert(id.into(), proc.clone());
        core.edit(id, |t| {
            t.provider = Provider::Claude;
            t.status = Status::Running;
            t.turn = 1;
        });
        (proc, reader)
    }

    #[test]
    fn a_risky_edit_shows_its_lines_until_it_is_answered() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.autonomous = false);
        let (proc, _reader) = live_proc(&core, &id, true);
        handle(&core, &id, &proc, &json!({"type": "control_request", "request_id": "first", "request": {
            "subtype": "can_use_tool", "tool_name": "Edit", "input": {"file_path": ".env", "old_string": "A=1", "new_string": "A=2"}}}));
        let item = core.lock().thread(&id).unwrap().items.last().unwrap().clone();
        assert_eq!(crate::asked::Edit::on(&item).unwrap().files[0].lines, ["-A=1", "+A=2"]);
        assert!(core.answer_approval(&id, &item.id, false, None));
        assert!(core.lock().thread(&id).unwrap().items.iter().all(|i| i.diff.is_empty()));
    }

    #[test]
    fn remembered_shell_approval_is_exact_local_and_ephemeral() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.autonomous = false);
        let (proc, _reader) = live_proc(&core, &id, true);
        let ask = |request: &str, command: &str| {
            handle(&core, &id, &proc, &json!({"type": "control_request", "request_id": request,
                "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": command}}}));
        };
        let cmd = "git reset --hard";
        ask("first", cmd);
        let item = core.lock().thread(&id).unwrap().items.last().unwrap().id.clone();
        assert!(core.allow_here(&id, &item));
        assert!(!core.allow_here(&id, &item));
        ask("same", cmd);
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Running);
        ask("different", "git reset --hard ");
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::WaitingApproval);
        let t = core.lock().thread(&id).unwrap().clone();
        let saved = serde_json::to_string(&t).unwrap();
        assert!(!saved.contains(cmd));
        let restored: Thread = serde_json::from_str(&saved).unwrap();
        assert!(restored.context.allowed_commands.is_empty());
        let last = || core.lock().thread(&id).unwrap().items.last().unwrap().clone();
        let other = core.new_thread(&t.project, Provider::Claude, "default", None);
        let (other_proc, _other_reader) = live_proc(&core, &other, true);
        handle(&core, &other, &other_proc, &json!({"type": "control_request", "request_id": "other",
            "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": cmd}}}));
        assert!(matches!(core.lock().thread(&other).unwrap().items.last().unwrap().kind, Kind::Approval { ref request, answer: None } if request == "other"));
        handle(&core, &id, &proc, &json!({"type": "control_request", "request_id": "sandbox",
            "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": cmd, "dangerouslyDisableSandbox": true}}}));
        assert!(matches!(last().kind, Kind::Approval { ref request, answer: None } if request == "sandbox"));
        handle(&core, &id, &proc, &json!({"type": "control_request", "request_id": "edit",
            "request": {"subtype": "can_use_tool", "tool_name": "Edit", "input": {"file_path": "/etc/hosts", "old_string": "a", "new_string": "b"}}}));
        assert!(matches!(last().kind, Kind::Approval { ref request, answer: None } if request == "edit"));
        assert!(!core.allow_here(&id, &last().id));
        core.edit(&id, |t| t.walled = true);
        ask("walled", cmd);
        assert!(matches!(last().kind, Kind::Approval { ref request, answer: None } if request == "walled"));
        assert!(!core.allow_here(&id, &last().id));
        core.edit(&id, |t| {
            t.walled = false;
            t.harness.pull.fixing = Some(Default::default());
        });
        ask("fix", cmd);
        assert!(matches!(last().kind, Kind::Approval { ref request, answer: None } if request == "fix"));
        assert!(!core.allow_here(&id, &last().id));
    }

    #[test]
    fn permission_requests_receive_the_gate_decision_or_wait_for_an_answer() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        // These cases are about the approval card; autonomous mode never shows one.
        core.update(|st| st.settings.autonomous = false);
        let (proc, reader) = live_proc(&core, &id, true);
        let marker = dir.file("marker", b"");
        core.edit(&id, |t| t.cwd = Some(std::path::Path::new(&marker).parent().unwrap().to_string_lossy().into_owned()));
        let request = |id, name, input: Value| {
            json!({"type": "control_request", "request_id": id, "request": {"subtype": "can_use_tool", "tool_name": name, "input": input}})
        };
        let ls = json!({"command": "ls"});
        handle(&core, &id, &proc, &request("blocked", "Bash", json!({"command": "rm -rf /"})));
        handle(&core, &id, &proc, &request("watched", "Monitor", json!({"command": "rm -rf /"})));
        handle(&core, &id, &proc, &request("allowed", "Bash", ls.clone()));
        handle(&core, &id, &proc, &request("question", "AskUserQuestion", json!({})));
        let ask = json!({"command": "echo ready\ngit reset --hard", "dangerouslyDisableSandbox": true});
        handle(&core, &id, &proc, &request("ask", "Bash", ask.clone()));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!(t.status, Status::WaitingApproval);
            assert!(t.items.iter().any(|i| i.kind == Kind::Notice && i.text.starts_with("Blocked a command")));
            let approval = t.items.last().unwrap();
            assert!(matches!(&approval.kind, Kind::Approval { request, answer: None } if request == "ask"));
            assert_eq!(approval.detail, "Needs approval because it discards uncommitted work\necho ready\ngit reset --hard\n(outside the sandbox)");
        }
        answer(&core, &id, 2, "ask", true);
        answer(&core, &id, 1, "ask", true);
        answer(&core, &id, 1, "ask", false);
        handle(&core, &id, &proc, &request("ask-deny", "Bash", ask.clone()));
        answer(&core, &id, 1, "ask-deny", false);
        core.edit(&id, |t| t.status = Status::Stopping);
        handle(&core, &id, &proc, &request("stopped", "Bash", ls.clone()));

        core.claude.lock().unwrap().remove(&id);
        drop(proc);
        let written: Vec<Value> = BufReader::new(reader).lines().map(|l| serde_json::from_str(&l.unwrap()).unwrap()).collect();
        assert_eq!(written.len(), 6);
        let expected = [("blocked", "deny"), ("watched", "deny"), ("allowed", "allow"), ("question", "deny"), ("ask", "allow"), ("ask-deny", "deny")];
        for (v, (id, behavior)) in written.iter().zip(expected) {
            assert_eq!(v["response"]["request_id"], id);
            assert_eq!(v["response"]["response"]["behavior"], behavior);
        }
        assert_eq!(written[2]["response"]["response"]["updatedInput"], ls);
        assert_eq!(written[4]["response"]["response"]["updatedInput"], ask);
    }

    #[test]
    fn a_walled_thread_is_denied_every_wall_and_loads_no_user_mcp_servers() {
        let mut t = worker();
        (t.parent, t.walled) = (None, true);
        let a = args(&t, &Settings::default(), None, None, &Fence { walls: vec!["/other".into()], ..Default::default() }, false);
        assert!(a.contains(&"--strict-mcp-config".to_string()));
        let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
        assert_eq!(settings["permissions"]["deny"], json!(["Read(//other)", "Read(//other/**)", "Edit(//other)", "Edit(//other/**)", "CronCreate"]));
        assert_eq!(settings["permissions"]["ask"], json!(["Bash", "Monitor", "mcp__*", "Edit", "Write", "NotebookEdit", "RemoteTrigger"]));
    }

    #[test]
    fn a_fix_runs_without_internet_user_settings_or_user_mcp_servers() {
        let mut t = worker();
        let sandbox = |t: &Thread| serde_json::from_str::<Value>(args(t, &Settings::default(), None, None, &Fence::default(), false).last().unwrap()).unwrap()["sandbox"].clone();
        assert_eq!((&sandbox(&t)["network"]["allowLocalBinding"], &sandbox(&t)["enableWeakerNetworkIsolation"]), (&json!(true), &json!(true)));
        let sockets = sandbox(&t)["network"]["allowUnixSockets"].clone();
        assert!(sockets.as_array().unwrap().iter().all(|path| path.as_str().unwrap().contains("tmp/claude-")), "{sockets}");
        let writes = sandbox(&t)["filesystem"]["allowWrite"].as_array().unwrap().clone();
        assert!(TEMP_FOLDERS.iter().chain(&PACKAGE_CACHES).all(|path| writes.contains(&json!(path))), "{writes:?}");
        let closed = Fence { temp_closed: true, ..Default::default() };
        let closed: Value = serde_json::from_str(args(&t, &Settings::default(), None, None, &closed, false).last().unwrap()).unwrap();
        assert_eq!(closed["sandbox"]["filesystem"]["allowWrite"], json!(PACKAGE_CACHES));
        t.harness.pull.fixing = Some(Default::default());
        for parent in [None, Some("lead".to_string())] {
            t.parent = parent;
            let a = args(&t, &Settings::default(), None, None, &Fence::default(), false);
            assert_eq!(a.iter().filter(|a| *a == "--strict-mcp-config").count(), 1);
            assert_eq!(a.windows(2).filter(|w| w[0] == "--setting-sources").map(|w| w[1].as_str()).collect::<Vec<_>>(), [""]);
            assert!(a.windows(2).any(|w| w[0] == "--disallowedTools" && w[1].contains("WebFetch,WebSearch")));
            assert_eq!((&sandbox(&t)["allowUnsandboxedCommands"], &sandbox(&t)["network"]["deniedDomains"]), (&json!(false), &json!(["*"])));
            assert_eq!(sandbox(&t)["failIfUnavailable"], json!(true));
            assert!(sandbox(&t)["network"].get("allowUnixSockets").is_none() && sandbox(&t)["filesystem"].get("allowWrite").is_none());
            let serves = |t: &Thread, foreign| {
                let settings: Value = serde_json::from_str(args(t, &Settings::default(), None, None, &Fence { foreign, ..Default::default() }, false).last().unwrap()).unwrap();
                settings["sandbox"]["network"]["allowLocalBinding"] == true
            };
            let walled = Thread { walled: true, ..t.summary() };
            assert_eq!((serves(&t, false), serves(&t, true), serves(&walled, false)), (true, false, false));
            assert!(sandbox(&t).get("enableWeakerNetworkIsolation").is_none());
            let fence = Fence { git: fix_denials("/web"), ..Default::default() };
            let a = args(&t, &Settings::default(), None, None, &fence, false);
            let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
            assert_eq!(settings["autoMemoryEnabled"], json!(false));
            for rule in ["Edit(//web/**/AGENTS.md)", "Edit(//web/**/CLAUDE.local.md)", "Edit(//web/**/.claude/**)", "Edit(//web/CLAUDE.md)"] {
                assert!(settings["permissions"]["deny"].as_array().unwrap().contains(&json!(rule)), "{rule}: {settings}");
            }
        }
    }

    #[test]
    fn a_strangers_worktree_loads_no_project_settings_and_a_fix_cannot_write_git() {
        let mut t = worker();
        let fence = Fence { git: vec!["/web/.git".into()], foreign: true, ..Default::default() };
        let sources = |t: &Thread| args(t, &Settings::default(), None, None, &fence, false).windows(2).find(|w| w[0] == "--setting-sources").map(|w| w[1].clone());
        assert_eq!(sources(&t).as_deref(), Some(""));
        t.parent = None;
        assert_eq!(sources(&t).as_deref(), Some("user"));
        let settings: Value = serde_json::from_str(args(&t, &Settings::default(), None, None, &fence, false).last().unwrap()).unwrap();
        assert_eq!(settings["permissions"]["deny"], json!(["Edit(//web/.git)", "Edit(//web/.git/**)", "CronCreate"]));
    }

    #[test]
    fn a_walled_thread_asks_even_when_agents_run_on_their_own() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        assert!(core.lock().settings.autonomous);
        core.edit(&id, |t| (t.walled, t.cwd) = (true, Some("/tmp/leo-walled".into())));
        let (proc, _reader) = live_proc(&core, &id, true);
        let input = json!({"file_path": "/tmp/leo-elsewhere/x"});
        handle(&core, &id, &proc, &json!({"type": "control_request", "request_id": "out", "request": {"subtype": "can_use_tool", "tool_name": "Write", "input": input}}));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::WaitingApproval);
        core.claude.lock().unwrap().remove(&id);
    }

    #[test]
    fn a_question_card_is_answered_by_denying_the_tool_with_the_choices() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.autonomous = false);
        let (proc, reader) = live_proc(&core, &id, true);
        let input = json!({"questions": [
            {"question": "Which db?", "header": "DB", "multiSelect": false, "options": [
                {"label": "sqlite", "description": "embedded"}, {"label": "postgres", "description": "server"}]},
            {"question": "Which extras?", "multiSelect": true, "options": [{"label": "tls", "description": ""}]}]});
        let message = json!({"type": "control_request", "request_id": "q", "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": input}});
        handle(&core, &id, &proc, &message);
        let asked = {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!(t.status, Status::WaitingApproval);
            t.items.last().unwrap().questions().unwrap()
        };
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0].options[1], ("postgres".to_string(), "server".to_string()));
        assert!(!asked[0].multi && asked[1].multi);
        answer_question(&core, &id, 1, "q", &asked, &[vec!["postgres".into()], vec!["tls".into(), "ipv6".into()]]);
        core.claude.lock().unwrap().remove(&id);
        drop(proc);
        let written: Vec<Value> = BufReader::new(reader).lines().map(|l| serde_json::from_str(&l.unwrap()).unwrap()).collect();
        assert_eq!(written.len(), 1);
        let reply = &written[0]["response"]["response"];
        assert_eq!(reply["behavior"], "deny");
        let text = reply["message"].as_str().unwrap();
        assert!(text.contains("- Which db? postgres\n- Which extras? tls, ipv6"), "{text}");
        assert!(question_reply(&asked, &[]).contains("chose not to answer"));
    }

    #[test]
    fn background_tasks_survive_turn_completion_and_end_once() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (proc, reader) = live_proc(&core, &id, true);
        let send = |message: Value, count| {
            handle(&core, &id, &proc, &message);
            assert_eq!(proc.background_list().len(), count, "{message}");
        };
        let tool = |id, name, input: Value| {
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}})
        };
        let notification = |task, status| {
            let text = format!("<task-notification><task-id>{task}</task-id><status>{status}</status></task-notification>");
            json!({"type": "user", "message": {"content": [{"type": "text", "text": text}]}})
        };
        core.set_focus(Some(&id));
        send(json!({"type": "system", "subtype": "init", "session_id": "first"}), 0);
        send(tool("foreground", "Bash", json!({"run_in_background": false})), 0);
        send(tool("bash", "Bash", json!({"run_in_background": true, "command": "sleep 9\nmore"})), 1);
        send(tool("monitor", "Monitor", json!({})), 2);
        let listed: Vec<_> = proc.background_list().into_iter().map(|t| (t.id, t.label)).collect();
        assert_eq!(listed, [("bash".to_string(), "Bash sleep 9".to_string()), ("monitor".to_string(), "Monitor".to_string())]);
        send(json!({"type": "system", "subtype": "task_started", "task_type": "local_bash", "task_id": "shell", "tool_use_id": "bash"}), 2);
        stop_task(&core, &id, "shell");
        send(tool("denied", "Monitor", json!({})), 3);
        send(json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "denied", "is_error": true, "content": "Denied"}
        ]}}), 2);
        send(json!({"type": "user", "tool_use_result": {"taskId": "watch"}, "message": {"content": [
            {"type": "tool_result", "tool_use_id": "monitor", "content": "Monitor started"}
        ]}}), 2);
        send(tool("stop", "TaskStop", json!({"task_id": "watch"})), 1);
        send(notification("watch", "killed"), 1);
        send(json!({"type": "result", "subtype": "success"}), 1);
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Idle);
        send(notification("shell", "running"), 1);
        send(json!({"type": "system", "subtype": "task_updated", "task_id": "shell", "patch": {"status": "killed"}}), 0);
        send(notification("shell", "completed"), 0);

        core.edit(&id, |t| t.status = Status::Running);
        proc.turn.lock().unwrap().ready = true;
        let blocking = |task, tool| json!({"type": "system", "subtype": "task_started", "task_type": "local_bash", "task_id": task, "tool_use_id": tool, "description": "Sleep", "is_backgrounded": false});
        send(tool("front", "Bash", json!({"command": "sleep 25"})), 0);
        send(blocking("front1", "front"), 0);
        send(json!({"type": "system", "subtype": "task_updated", "task_id": "front1", "patch": {"status": "completed"}}), 0);
        send(blocking("front2", "moved"), 0);
        send(json!({"type": "system", "subtype": "task_updated", "task_id": "front2", "patch": {"is_backgrounded": true}}), 1);
        send(json!({"type": "system", "subtype": "task_updated", "task_id": "front2", "patch": {"status": "completed"}}), 0);
        send(tool("shell2", "Bash", json!({"run_in_background": true})), 1);
        send(tool("kill", "KillShell", json!({"shell_id": "shell2"})), 0);
        send(tool("watch2", "Monitor", json!({})), 1);
        send(json!({"type": "system", "subtype": "task_notification", "status": "failed", "tool_use_id": "watch2"}), 0);
        send(tool("watch3", "Monitor", json!({})), 1);
        send(json!({"type": "system", "subtype": "init", "session_id": "second"}), 0);

        core.claude.lock().unwrap().remove(&id);
        drop(proc);
        let mut request = String::new();
        std::io::BufRead::read_line(&mut BufReader::new(reader), &mut request).unwrap();
        let request: Value = serde_json::from_str(&request).unwrap();
        assert_eq!(request["request"], json!({"subtype": "stop_task", "task_id": "shell"}));
    }

    #[test]
    fn edit_tools_record_touched_paths() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (proc, _reader) = live_proc(&core, &id, true);
        let tool = |n: u32, name: &str, input: Value| {
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": format!("tu{n}"), "name": name, "input": input}]}})
        };
        for (name, input) in [
            ("Edit", json!({"file_path": "/tmp/src/a.rs", "old_string": "x", "new_string": "y"})),
            ("Write", json!({"file_path": "/tmp/src/a.rs", "content": "z"})),
            ("MultiEdit", json!({"file_path": "src/b.rs", "edits": []})),
            ("NotebookEdit", json!({"notebook_path": "/tmp/n.ipynb"})),
            ("Bash", json!({"command": "echo hi > c.txt"})),
            ("Read", json!({"file_path": "/tmp/read.rs"})),
        ] {
            handle(&core, &id, &proc, &tool(1, name, input));
            let result = json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "tu1", "content": "ok"}]}});
            handle(&core, &id, &proc, &result);
        }
        assert_eq!(core.lock().thread(&id).unwrap().touched_paths, ["src/a.rs", "src/b.rs", "n.ipynb"]);
    }

    #[test]
    fn a_failed_or_unfinished_edit_is_not_recorded() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (proc, _reader) = live_proc(&core, &id, true);
        let tool = |n: &str, path: &str| {
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": n, "name": "Edit", "input": {"file_path": path}}]}})
        };
        let result = |n: &str, error: bool| {
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": n, "is_error": error, "content": "x"}]}})
        };
        handle(&core, &id, &proc, &tool("denied", "src/denied.rs"));
        handle(&core, &id, &proc, &result("denied", true));
        handle(&core, &id, &proc, &tool("pending", "src/pending.rs"));
        handle(&core, &id, &proc, &tool("done", "src/done.rs"));
        handle(&core, &id, &proc, &result("done", false));
        assert_eq!(core.lock().thread(&id).unwrap().touched_paths, ["src/done.rs"]);
    }

    #[test]
    fn steer_writes_a_user_message_only_into_a_ready_turn() {
        use std::io::Read;
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (proc, mut reader) = live_proc(&core, &id, true);
        steer(&core, &id, 1, "also update the docs").unwrap();
        assert!(steer(&core, &id, 2, "wrong turn").is_err());
        proc.turn.lock().unwrap().ready = false;
        assert!(steer(&core, &id, 1, "too early").is_err());
        core.claude.lock().unwrap().remove(&id);
        assert!(steer(&core, &id, 1, "no process").is_err());
        drop(proc);
        let mut written = String::new();
        reader.read_to_string(&mut written).unwrap();
        let line: Value = serde_json::from_str(written.trim()).unwrap();
        assert_eq!(line, json!({"type": "user", "message": {"role": "user", "content": "also update the docs"}}));
    }

    #[test]
    fn lead_args_follow_cache_settings_and_pass_effort() {
        let mut t = worker();
        t.parent = None;
        let mut prefs = Settings { lead_cache_1h: true, ..Settings::default() };
        let a = args(&t, &prefs, None, None, &Fence::default(), true);
        assert!(!a.contains(&"--strict-mcp-config".to_string()));
        assert!(a.windows(2).any(|w| w == ["--effort", "medium"]));
        let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
        assert_eq!(settings["promptCacheTtl"], "1h");
        assert!(settings.get("idleCompaction").is_none());
        prefs.lead_cache_1h = false;
        let a = args(&t, &prefs, None, None, &Fence::default(), true);
        let settings: Value = serde_json::from_str(a.last().unwrap()).unwrap();
        assert_eq!(settings["promptCacheTtl"], "5m");
    }

    #[test]
    fn idle_worker_releases_only_when_resumable_unwatched_and_quiet() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (proc, _reader) = live_proc(&core, &id, true);
        core.edit(&id, |t| t.parent = Some("lead".into()));
        let retained = || {
            core.reap_claude(IDLE_REAP);
            core.claude.lock().unwrap().contains_key(&id)
        };
        handle(&core, &id, &proc, &json!({"type":"result", "subtype":"success", "result":"done"}));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Idle);
        *proc.last_used.lock().unwrap() = Instant::now() - Duration::from_secs(45);
        assert!(retained(), "no session to resume");
        core.set_focus(Some(&id));
        core.edit(&id, |t| t.session = Some("saved".into()));
        assert!(retained());
        core.set_focus(None);
        for status in [Status::Running, Status::WaitingApproval, Status::Stopping] {
            core.edit(&id, |t| t.status = status);
            assert!(retained());
        }
        core.edit(&id, |t| t.status = Status::Idle);
        proc.background.lock().unwrap().running.insert("shell".into(), None);
        assert!(retained());
        *proc.last_used.lock().unwrap() = Instant::now() - IDLE_REAP;
        assert!(proc.can_reap(IDLE_REAP, true, false));
        proc.background.lock().unwrap().running.insert("shell".into(), Some("job".into()));
        assert!(retained());
        proc.background.lock().unwrap().end(Some("job"), None);
        *proc.last_used.lock().unwrap() = Instant::now() - Duration::from_secs(45);
        assert!(!retained());
        let st = core.lock();
        let argv = args(st.thread(&id).unwrap(), &st.settings, None, None, &Fence::default(), false);
        assert!(argv.windows(2).any(|a| a == ["--resume", "saved"]));
    }

    #[test]
    fn reap_only_idle() {
        assert!(should_reap(IDLE_REAP, IDLE_REAP, false));
        assert!(!should_reap(IDLE_REAP, IDLE_REAP, true));
        assert!(!should_reap(Duration::from_secs(5), IDLE_REAP, false));
    }

    #[test]
    fn reads_the_reset_clock_of_a_usage_limit() {
        use crate::core::next_local;
        let at = |h, m| next_local(1_800_000_000, h, m);
        let (morning, noon) = (at(7, 0), at(12, 0));
        let r = reset_at("Usage limit reached: Claude usage limit reached. Try again at 6:02 AM.", morning).unwrap();
        assert!(r > morning && r - morning < 25 * 3600 && r - morning > 22 * 3600, "past time means tomorrow");
        assert_eq!(crate::core::clock(r), "6:02 am");
        let r = reset_at("You've hit your limit, resets 3pm", morning).unwrap();
        assert_eq!(crate::core::clock(r), "3:00 pm");
        assert!(r - morning < 9 * 3600);
        assert_eq!(reset_at("resets at 12am", noon), Some(next_local(noon, 0, 0)));
        assert_eq!(reset_at("resets 15:30", morning), Some(next_local(morning, 15, 30)));
        for none in ["Usage limit reached: x", "resets in 5 hours", "resets 13pm", "try again at 7", "resets Dec 1"] {
            assert_eq!(reset_at(none, morning), None, "{none}");
        }
    }

    #[test]
    fn todo_tools_become_plan_events_instead_of_tool_rows() {
        let tool = |name: &str, input: Value| json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": name, "input": input}]}});
        let todos = json!({"todos": [
            {"content": "Read the parser", "status": "completed", "activeForm": "Reading the parser"},
            {"content": "Fix the bug", "status": "in_progress", "activeForm": "Fixing the bug"},
            {"content": "Run the tests", "status": "pending", "activeForm": "Running the tests"}
        ]});
        let step = |text: &str, status| Step { text: text.into(), status };
        assert_eq!(
            events(&tool("TodoWrite", todos)),
            vec![Ev::Plan(vec![step("Read the parser", StepStatus::Done), step("Fix the bug", StepStatus::Active), step("Run the tests", StepStatus::Pending)])]
        );
        assert_eq!(events(&tool("TaskCreate", json!({"subject": "Write docs", "description": "for the parser"}))), vec![Ev::PlanAdd("Write docs".into())]);
        assert_eq!(events(&tool("TaskUpdate", json!({"taskId": "2", "status": "completed"}))), vec![Ev::PlanSet("2".into(), StepStatus::Done)]);
        assert!(matches!(&events(&tool("TaskUpdate", json!({"taskId": "2", "status": "deleted"})))[..], [Ev::ToolUse { .. }]));
        assert!(matches!(&events(&tool("Bash", json!({"command": "ls"})))[..], [Ev::ToolUse { name, .. }] if name == "Bash"));
    }

    #[test]
    fn a_fork_that_names_the_terminal_chat_itself_stops_the_turn() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (proc, _reader) = live_proc(&core, &id, true);
        core.edit(&id, |t| (t.session, t.imported) = (Some("original".into()), Some("original".into())));
        handle(&core, &id, &proc, &json!({"type": "system", "subtype": "init", "session_id": "original"}));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Failed);
        assert!(core.claude.lock().unwrap().get(&id).is_none());
    }
}

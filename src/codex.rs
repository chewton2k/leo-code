use crate::core::{Core, TurnEnd, spawn, with_stderr};
use crate::options::{self, Choice, Extra, Offer, Picks};
use crate::state::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Write};
use std::path::Path;
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

type Reply = mpsc::Sender<Result<Value, String>>;

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(10);
const COMPACT_TIMEOUT: Duration = Duration::from_secs(300);

pub(crate) mod held;

const HOOKED: &str = "^(Bash|mcp__.*)$";
const HOOK_SECONDS: u64 = 3600;

#[derive(Default)]
struct ActiveTurn {
    leo_id: String,
    number: u64,
    request: u64,
    remote_id: Option<String>,
    announced_id: Option<String>,
    interrupt_requested: bool,
    interrupted_id: Option<String>,
    start_unconfirmed: bool,
    early: Vec<Value>,
    /// fileChange item id -> the paths it edits, to judge its approval request by path.
    files: HashMap<String, Vec<String>>,
    asked: HashMap<String, crate::asked::Edit>,
}

const TOOL_NOTICE: Duration = Duration::from_millis(500);

const TIMED_OUT: &str = "Codex timed out answering ";

type Opened = (Vec<std::path::PathBuf>, crate::state::Reach, bool, Vec<crate::tools::Tool>);

/// One shared `codex app-server` hosts every Codex thread.
pub struct Server {
    stdin: Mutex<ChildStdin>,
    pub(crate) generation: u64,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Reply>>,
    turns: Mutex<HashMap<String, ActiveTurn>>,
    closed: AtomicBool,
    /// codex threads loaded in this server process (resumed or started), with the walls, reach, fix and tools each was opened for
    loaded: Mutex<HashMap<String, Opened>>,
    restored_usage: Mutex<HashMap<String, [u64; 3]>>,
    tool_starts: Mutex<HashMap<String, HashMap<String, bool>>>,
    early_notices: Mutex<HashMap<String, Vec<String>>>,
    told: Mutex<HashSet<String>>,
    read_only_web: OnceLock<bool>,
    shell_hook: OnceLock<Value>,
    models: OnceLock<HashMap<&'static str, String>>,
    pub(crate) pid: u32,
    last_used: Mutex<std::time::Instant>,
    /// Codex thread id -> waiter for the end of a `thread/compact/start`.
    compacting: Mutex<HashMap<String, mpsc::Sender<Result<(), String>>>>,
    /// Leo thread id -> its background terminals, as of the last turn end or refresh.
    held: Mutex<held::Held>,
    shells: Mutex<HashMap<String, Vec<crate::claude::BgTask>>>,
}

impl Server {
    fn write(&self, v: &Value) -> Result<(), String> {
        write_line(&mut self.stdin.lock().unwrap_or_else(|e| e.into_inner()), v)
    }

    fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        *self.last_used.lock().unwrap() = std::time::Instant::now();
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let r = self
            .write(&json!({"id": id, "method": method, "params": params}))
            .and_then(|_| rx.recv_timeout(timeout).map_err(|_| format!("{TIMED_OUT}{method}")));
        self.pending.lock().unwrap().remove(&id);
        r?
    }

    fn retire_turn(&self, is_target: impl Fn(&ActiveTurn) -> bool) -> bool {
        let turns = self.turns.lock().unwrap();
        if !turns.values().any(is_target) {
            return false;
        }
        self.kill();
        true
    }

    fn kill(&self) {
        if !self.closed.swap(true, Ordering::Relaxed) && self.pid != 0 {
            unsafe { libc::kill(-(self.pid as i32), libc::SIGKILL) };
        }
    }
}

fn write_line(w: &mut ChildStdin, v: &Value) -> Result<(), String> {
    writeln!(w, "{v}").and_then(|_| w.flush()).map_err(|e| format!("Codex stopped accepting input: {e}"))
}

fn ensure(core: &Arc<Core>, load_models: bool) -> Result<Arc<Server>, String> {
    let _starting = core.codex_starting.lock().unwrap();
    let existing = core.codex.lock().unwrap().clone();
    let server = match existing {
        Some(server) => server,
        None => start_server(core)?,
    };
    if load_models && server.models.get().is_none() {
        refresh_models(core, &server);
    }
    if server.closed.load(Ordering::Relaxed) {
        return Err("Codex stopped while starting up. Send again to continue".into());
    }
    Ok(server)
}

pub fn list_skills(core: &Arc<Core>, cwd: &str) -> Option<Vec<crate::skills::Skill>> {
    let server = ensure(core, false).ok()?;
    let listed = server.request("skills/list", json!({"cwds": [cwd], "forceReload": true}), Duration::from_secs(10)).ok()?;
    skill_menu(&listed)
}

fn skill_menu(listed: &Value) -> Option<Vec<crate::skills::Skill>> {
    listed["data"].as_array()?;
    Some(enabled_skills(listed).filter_map(|s| Some(crate::skills::Skill {
        name: s["name"].as_str()?.to_owned(),
        description: s["description"].as_str().unwrap_or_default().chars().take(240).collect(),
        source: match s["scope"].as_str() {
            Some("repo") => "project",
            _ => "codex",
        },
    })).collect())
}

/// Trust only the exact hook Leo declared in session flags, without changing Codex's user config.
fn trusted_shell_hook(list: &Value, command: &str) -> Option<Value> {
    const KEY: &str = "/<session-flags>/config.toml:pre_tool_use:0:0";
    let hook = list["data"].as_array()?.iter()
        .flat_map(|cwd| cwd["hooks"].as_array().into_iter().flatten())
        .find(|h| h["key"] == KEY
            && h["source"] == "sessionFlags"
            && h["eventName"] == "preToolUse"
            && h["handlerType"] == "command"
            && h["matcher"] == HOOKED
            && h["command"] == command
            && h["timeoutSec"] == HOOK_SECONDS
            && h["async"] == false
            && h["enabled"] == true)?;
    let hash = hook["currentHash"].as_str()?;
    Some(json!({
        "PreToolUse": [{"matcher": HOOKED, "hooks": [{"type": "command", "command": command, "timeout": HOOK_SECONDS}]}],
        "state": { (KEY): {"trusted_hash": hash} },
    }))
}

fn start_server(core: &Arc<Core>) -> Result<Arc<Server>, String> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let hook = crate::compact::hook_command_for("codex")
        .zip(core.mcp.get().and_then(crate::mcp::Endpoint::hook_file))
        .map(|(command, file)| format!("{command} {}", crate::compact::quote(&file.to_string_lossy())));
    // Codex otherwise offers its question tool only in plan mode.
    let mut args = vec!["app-server".into(), "-c".into(), "features.default_mode_request_user_input=true".into()];
    if let Some(command) = &hook {
        args.extend(["-c".into(), format!(
            r#"hooks.PreToolUse=[{{matcher="{HOOKED}",hooks=[{{type="command",command={},timeout={HOOK_SECONDS}}}]}}]"#,
            json!(command),
        )]);
    }
    let (mut child, stderr) = spawn(core, "codex", &args, &home, &[])?;
    let pid = child.id();
    core.log_event("proc_spawn", "", json!({"program": "codex", "pid": pid}));
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let server = Arc::new(Server {
        stdin: Mutex::new(child.stdin.take().ok_or("no stdin")?),
        generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
        next: AtomicU64::new(1),
        pending: Mutex::new(HashMap::new()),
        turns: Mutex::new(HashMap::new()),
        closed: AtomicBool::new(false),
        loaded: Mutex::new(HashMap::new()),
        restored_usage: Default::default(),
        tool_starts: Default::default(),
        early_notices: Default::default(),
        told: Default::default(),
        read_only_web: OnceLock::new(),
        shell_hook: OnceLock::new(),
        models: OnceLock::new(),
        pid,
        last_used: Mutex::new(std::time::Instant::now()),
        compacting: Mutex::new(HashMap::new()),
        shells: Mutex::new(HashMap::new()),
        held: Default::default(),
    });
    let (core2, srv) = (core.clone(), server.clone());
    std::thread::spawn(move || {
        for line in crate::env::lines_lossy(BufReader::new(stdout)) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                dispatch(&core2, &srv, &v);
            }
        }
        // Stdout closed: end the group (MCP servers, commands) and reap while the leader still reserves its pid.
        let code = crate::core::kill_group_and_wait(&mut child);
        core2.log_event("proc_exit", "", json!({"program": "codex", "pid": pid, "code": code}));
        srv.closed.store(true, Ordering::Relaxed);
        server_exited(&core2, &srv, &stderr);
        core2.remove_pid(pid);
    });
    let init = server
        // experimentalApi: `thread/backgroundTerminals/*` are experimental methods.
        .request("initialize", json!({"clientInfo": {"name": "leo-code", "version": env!("CARGO_PKG_VERSION")}, "capabilities": {"experimentalApi": true}}), Duration::from_secs(30))
        .and_then(|_| server.write(&json!({"method": "initialized"})));
    if let Err(e) = init {
        // The reader thread reaps the child once it exits; never leave a half-started server running.
        crate::core::kill_group(pid);
        return Err(e);
    }
    if let Some(command) = hook
        && let Ok(list) = server.request("hooks/list", json!({"cwds": [home]}), Duration::from_secs(10))
        && let Some(config) = trusted_shell_hook(&list, &command)
    {
        let _ = server.shell_hook.set(config);
    } else {
        core.log_event("codex_hook_missing", "", json!({"pid": pid}));
    }
    let mut slot = core.codex.lock().unwrap();
    if server.closed.load(Ordering::Relaxed) {
        return Err("Codex stopped while starting up. Send again to continue".into());
    }
    *slot = Some(server.clone());
    Ok(server)
}

fn refresh_models(core: &Core, server: &Server) {
    let models = match server.request("model/list", json!({}), Duration::from_secs(10)) {
        Ok(models) => models,
        Err(error) => {
            core.log_event("codex_model_list_failed", "", json!({"error": error}));
            return;
        }
    };
    server.models.get_or_init(|| model_picks(&models));
    let listed: Vec<(String, String)> = models["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["hidden"] != true)
        .filter_map(|m| Some((m["id"].as_str()?.to_string(), m["displayName"].as_str().or(m["id"].as_str())?.to_string())))
        .collect();
    if !listed.is_empty() {
        let offers = model_offers(&models);
        core.update(|st| {
            for (gone, _) in std::mem::replace(&mut st.codex_models, listed) {
                st.offers.remove(&gone);
            }
            st.offers.extend(offers);
        });
    }
}

fn model_offers(models: &Value) -> Vec<(String, Offer)> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let offer = |m: &Value| {
        let efforts: Vec<Choice> = list(&m["supportedReasoningEfforts"])
            .iter()
            .filter_map(|e| Some(Choice::level(e["reasoningEffort"].as_str()?, e["description"].as_str().unwrap_or_default())))
            .collect();
        let mut extras = vec![];
        let mut tiers: Vec<Choice> =
            list(&m["serviceTiers"]).iter().filter_map(|t| Some(Choice::new(t["id"].as_str()?, t["name"].as_str()?, t["description"].as_str().unwrap_or_default()))).collect();
        if tiers.is_empty() {
            tiers = list(&m["additionalSpeedTiers"]).iter().filter_map(Value::as_str).map(|id| Choice::level(id, "")).collect();
        }
        if !tiers.is_empty() {
            let default = tiers.iter().find(|t| m["defaultServiceTier"] == t.id.as_str()).map_or("default", |t| &t.id).to_string();
            let choices = std::iter::once(Choice::new("default", "Standard", "")).chain(tiers.into_iter().filter(|t| t.id != "default")).collect();
            extras.push(Extra { id: options::SPEED.into(), label: "Speed".into(), choices, default, ..Default::default() });
        }
        let access: Vec<Choice> = list(&m["availableAccessPrograms"]["cyber"]).iter().filter_map(Value::as_str).map(|id| Choice::new(id, &access_label(id), "")).collect();
        if let Some(first) = access.first() {
            let default = access.iter().find(|c| c.id == "standard").unwrap_or(first).id.clone();
            let note = "How much security work Codex will do. Your OpenAI account decides what is listed.".into();
            extras.push(Extra { id: options::CYBER.into(), label: "Cyber access".into(), note, choices: access, default });
        }
        Offer { efforts, default: text(&m["defaultReasoningEffort"]), extras }
    };
    list(&models["data"]).iter().filter(|m| m["supportedReasoningEfforts"].is_array()).filter_map(|m| Some((m["id"].as_str()?.to_string(), offer(m)))).collect()
}

fn access_label(id: &str) -> String {
    let words = id.split(['_', '-']).filter(|word| !word.is_empty()).map(effort_label);
    words.collect::<Vec<_>>().join(" ")
}

fn server_exited(core: &Arc<Core>, srv: &Arc<Server>, stderr: &Mutex<String>) {
    let turns = {
        let mut slot = core.codex.lock().unwrap();
        let mut turns = srv.turns.lock().unwrap();
        srv.closed.store(true, Ordering::Relaxed);
        if slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, srv)) {
            *slot = None;
        }
        std::mem::take(&mut *turns)
    };
    for (_, tx) in srv.pending.lock().unwrap().drain() {
        let _ = tx.send(Err("Codex stopped".into()));
    }
    for (_, tx) in srv.compacting.lock().unwrap().drain() {
        let _ = tx.send(Err("Codex stopped".into()));
    }
    for (_, turn) in turns {
        let why = with_stderr("Codex stopped during this turn. Send again to continue", stderr);
        core.end_turn(&turn.leo_id, turn.number, TurnEnd::Failed(why));
    }
}

fn model_picks(result: &Value) -> HashMap<&'static str, String> {
    let ids = result["data"].as_array().into_iter().flatten().filter_map(|model| model["id"].as_str());
    crate::mcp::CODEX_TIERS
        .into_iter()
        .filter_map(|(_, class, names)| {
            let id = ids.clone().find(|id| names.iter().any(|name| id.contains(*name)))?;
            Some((class, id.to_string()))
        })
        .collect()
}

fn record_limits(core: &Core, snapshot: &Value) -> bool {
    let windows: Vec<_> = ["primary", "secondary"]
        .into_iter()
        .filter_map(|name| rate_window(&snapshot[name]).map(|limits| (name, limits)))
        .map(|(name, limits)| {
            core.usage_warn("Codex", name, limits.used_percent, limits.resets_at);
            if limits.window_mins.is_some_and(|mins| mins >= 10_000) {
                core.week_reading(Provider::Codex, limits.used_percent, limits.resets_at);
            }
            limits
        })
        .collect();
    let Some(binding) = windows.iter().max_by(|a, b| a.used_percent.total_cmp(&b.used_percent)).cloned() else { return false };
    core.note_plan_updated();
    core.update(|st| { st.codex_limits = Some(binding); st.codex_windows = windows; });
    true
}

pub fn read_usage(core: &Arc<Core>) -> bool {
    let Ok(server) = ensure(core, true) else { return false };
    let Ok(reply) = server.request("account/rateLimits/read", Value::Null, Duration::from_secs(20)) else { return false };
    record_limits(core, &reply["rateLimits"])
}

/// Start Codex in the background so its model list fills the picker.
pub fn load_models(core: &Arc<Core>) {
    let core = core.clone();
    std::thread::spawn(move || {
        let _ = ensure(&core, true);
    });
}

pub fn codex_model(core: &Core, class: &str) -> String {
    let slot = core.codex.lock().unwrap();
    slot.as_ref().and_then(|server| server.models.get()?.get(class)).map_or_else(|| "default".into(), String::clone)
}

fn keeps_out_servers(t: &Thread, foreign: bool) -> bool {
    t.is_worker() && !t.connectors || t.walled || t.fixing() || foreign
}

pub fn thread_config(t: &Thread, mcp: Option<&crate::mcp::Endpoint>, unused_servers: &[String]) -> Value {
    let mut servers = serde_json::Map::new();
    for name in unused_servers {
        servers.insert(name.clone(), json!({"enabled": false}));
    }
    if let Some(m) = mcp {
        servers.insert("leo".into(), m.codex_config(&t.id));
    }
    let mut config = json!({"mcp_servers": servers});
    if t.leads_only_through_leo() {
        config["features"] = json!({"multi_agent": false, "multi_agent_v2": false});
    }
    if t.fixing() {
        // ChatGPT connectors and plugins reach GitHub without a command leo sees.
        for feature in ["apps", "plugins"] {
            config["features"][feature] = json!(false);
        }
        config["web_search"] = json!("disabled");
        // What it read must not reach later sessions as something Codex remembers.
        config["features"]["memories"] = json!(false);
        config["memories"] = json!({"generate_memories": false, "use_memories": false});
    }
    config
}

// Codex runs what the person's allow rules name outside its sandbox, unless the profile hides something.
const SANDBOX_ANCHOR: &str = "/private/var/empty/leo";

/// Codex then loads no settings, hooks or rules from the project, which it finds by any of these folders.
fn distrust(params: &mut Value, cwd: &str) {
    let real = Path::new(cwd).canonicalize().unwrap_or_else(|_| cwd.into());
    for folder in real.ancestors().chain(Path::new(cwd).ancestors()) {
        params["config"]["projects"][folder.to_string_lossy().as_ref()] = json!({"trust_level": "untrusted"});
    }
}

fn limits_web(features: &Value, rules: &Value) -> bool {
    let listed = features["data"].as_array().into_iter().flatten().any(|f| f["name"] == "network_proxy" && f["stage"] != "removed");
    listed && rules["requirements"]["featureRequirements"]["network_proxy"] != false
}

impl Server {
    fn limits_web(&self) -> bool {
        if let Some(known) = self.read_only_web.get() {
            return *known;
        }
        let ask = |method, params| self.request(method, params, Duration::from_secs(5)).ok();
        let Some(features) = ask("experimentalFeature/list", json!({"names": ["network_proxy"]})) else { return false };
        let Some(rules) = ask("configRequirements/read", Value::Null) else { return false };
        *self.read_only_web.get_or_init(|| limits_web(&features, &rules))
    }
}

fn open_up(config: &mut Value, home: &Path, web: bool) {
    let leo = &mut config["permissions"]["leo"];
    for cache in crate::claude::PACKAGE_CACHES {
        leo["filesystem"][cache] = json!("write");
    }
    for path in crate::state::login_files(home) {
        leo["filesystem"][path.to_string_lossy().as_ref()] = json!("none");
    }
    if web {
        leo["network"] = json!({"enabled": true, "mode": "limited", "allow_local_binding": true, "domains": {"*": "allow"}});
        config["features"]["network_proxy"] = json!(true);
    }
}

fn serve_here(config: &mut Value) {
    config["permissions"]["leo"]["network"] = json!({"enabled": true, "mode": "limited", "allow_local_binding": true, "domains": {}});
    config["features"]["network_proxy"] = json!(true);
}

fn thread_params(t: &Thread, cwd: &str, mcp: Option<&crate::mcp::Endpoint>, user_servers: &[String], walls: &[std::path::PathBuf], reach: &crate::state::Reach) -> Value {
    let mut p = json!({
        "cwd": cwd,
        // Commands run in Codex's OS sandbox without asking; Codex asks only to leave the sandbox,
        // and leo always shows that to the user.
        "approvalPolicy": "on-request",
        "approvalsReviewer": "user",
        "config": thread_config(t, mcp, user_servers),
    });
    // A permission profile instead of the plain sandbox mode, so it can also keep agent config
    // read-only (a Codex-written .claude/settings.json would run hooks outside any sandbox in a
    // Claude thread) and hide leo's MCP tokens. The profile does not protect .git on its own.
    let mut files = json!({":project_roots": {".git": "read", ".codex": "read", ".agents": "read", ".claude": "read"}});
    if let Some(m) = mcp {
        files[m.dir().to_string_lossy().as_ref()] = json!("none");
    }
    for wall in walls {
        files[wall.to_string_lossy().as_ref()] = json!("none");
    }
    for repo in &reach.open {
        files[repo.to_string_lossy().as_ref()] = json!("write");
    }
    for path in reach.read_only(&[".git"]) {
        files[path.to_string_lossy().as_ref()] = json!("read");
    }
    if t.fixing() {
        files[SANDBOX_ANCHOR] = json!("none");
        for path in crate::git::guarded(cwd) {
            files[path.to_string_lossy().as_ref()] = json!("read");
        }
        distrust(&mut p, cwd);
    }
    p["config"]["default_permissions"] = json!("leo");
    p["config"]["permissions"] = json!({"leo": {"extends": if t.scout { ":read-only" } else { ":workspace" }, "filesystem": files}});
    if t.model != "default" {
        p["model"] = json!(t.model);
    }
    if let Some(effort) = t.run_effort() {
        p["config"]["model_reasoning_effort"] = json!(effort);
    }
    p
}

fn set_reply_style(params: &mut Value, terse: bool, worker: bool) {
    if let Some(hints) = system_hints(terse, worker) {
        params["developerInstructions"] = json!(hints);
    }
}

fn user_mcp_servers(srv: &Server, cwd: &str) -> Result<Vec<String>, String> {
    let config = srv.request("config/read", json!({"cwd": cwd}), Duration::from_secs(10))?;
    let config = config["config"].as_object().ok_or("Codex did not return its effective config")?;
    match config.get("mcp_servers") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Object(servers)) => Ok(servers.keys().cloned().collect()),
        _ => Err("Codex returned an invalid MCP server configuration".into()),
    }
}

type Session = (Arc<Server>, Thread, String, Option<String>);

/// Start the shared server if needed and open the thread's Codex session in it.
fn open(core: &Arc<Core>, id: &str, number: u64) -> Result<Option<Session>, String> {
    let (mut t, cwd) = {
        let st = core.lock();
        let Some(t) = st.thread(id).filter(|t| t.active_turn(number)) else { return Ok(None) };
        let cwd = thread_dir(&st, t);
        if cwd.is_empty() {
            return Err("project is gone".into());
        }
        (t.summary(), cwd)
    };
    let srv = ensure(core, true)?;
    core.lock().fit_run_effort(&mut t);
    if !core.lock().thread(id).is_some_and(|t| t.active_turn(number)) {
        return Ok(None);
    }
    let plan = core.lock().wall_plan(&t, core.store.dir());
    let walls = plan.find();
    let reach = core.reach(id);
    let tools = crate::tools::given(core, id);
    let names: Vec<String> = tools.iter().map(|tool| crate::tools::slug(&tool.name)).collect();
    let opened = (walls.clone(), reach.clone(), t.fixing(), tools.clone());
    let live = t.session.as_ref().and_then(|sid| srv.loaded.lock().unwrap().get(sid).map(|seen| (sid.clone(), *seen == opened)));
    let borrowed = t.on_borrowed_session();
    if let Some((sid, true)) = &live
        && !borrowed
    {
        await_tools(core, &srv, id, number, sid, &names, Duration::ZERO);
        core.checkpoint(id);
        return Ok(Some((srv, t, sid.clone(), None)));
    }
    let foreign = core.runs_foreign_code(id);
    let unused_servers = if keeps_out_servers(&t, foreign) { user_mcp_servers(&srv, &cwd)? } else { Vec::new() };
    let mut params = thread_params(&t, &cwd, core.mcp.get(), &unused_servers, &walls, &reach);
    if !tools.is_empty()
        && let Ok(theirs) = user_mcp_servers(&srv, &cwd)
    {
        for tool in crate::tools::ready(&tools, &theirs) {
            params["config"]["mcp_servers"][&tool.name] = tool.codex();
        }
    }
    if foreign {
        params["config"]["features"]["multi_agent"] = json!(false);
        params["config"]["features"]["multi_agent_v2"] = json!(false);
        params["config"]["permissions"]["leo"]["filesystem"][SANDBOX_ANCHOR] = json!("none");
        distrust(&mut params, &cwd);
    } else if !t.walled && !t.fixing() {
        params["config"]["web_search"] = json!("live");
        if !t.scout {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            open_up(&mut params["config"], home.as_deref().unwrap_or(Path::new("/")), home.is_some() && srv.limits_web());
        }
    }
    if t.fix_serves(foreign) && srv.limits_web() {
        serve_here(&mut params["config"]);
    }
    set_reply_style(&mut params, core.lock().settings.terse_replies, t.is_worker());
    if !t.scout {
        match srv.shell_hook.get() {
            Some(hook) => params["config"]["hooks"] = hook.clone(),
            None => params["approvalPolicy"] = json!("untrusted"),
        }
    }
    let mut fresh = None;
    let codex_id = match &t.session {
        Some(sid) => {
            params["threadId"] = json!(sid);
            let fork = live.is_some() || borrowed;
            let method = if fork { "thread/fork" } else { "thread/resume" };
            match request_thread(core, &srv, method, params.clone()) {
                Ok(r) if fork => {
                    let new = r["thread"]["id"].as_str().map(str::to_string).ok_or("Codex did not return a thread id")?;
                    if borrowed && new == *sid {
                        return Err("Codex did not copy the terminal chat, so nothing was sent".into());
                    }
                    new
                }
                Ok(_) => sid.clone(),
                Err(e) if live.is_some() || thread_missing(&e) => {
                    params.as_object_mut().unwrap().remove("threadId");
                    t.session = None;
                    let Some((_, _, prompt, _)) = core.start_over(id, number) else {
                        return Err(format!("Codex could not reopen the earlier conversation, {}", crate::core::LOST_SESSION));
                    };
                    fresh = Some(prompt);
                    start(core, &srv, params)?
                }
                Err(e) => return Err(e),
            }
        }
        None => start(core, &srv, params)?,
    };
    srv.loaded.lock().unwrap().insert(codex_id.clone(), opened);
    let opened_at = std::time::Instant::now();
    if !core.edit_turn(id, number, |t| {
        if t.session.as_deref() != Some(codex_id.as_str()) {
            t.usage.seen = srv.restored_usage.lock().unwrap().remove(&codex_id).unwrap_or_default();
        }
        t.hold_session(codex_id.clone(), crate::core::unix_now());
    }) {
        return Ok(None);
    }
    let early = srv.early_notices.lock().unwrap().remove(&codex_id).unwrap_or_default();
    early.into_iter().for_each(|text| notice_once(core, &srv, id, text));
    // A resumed session was stored before the fix, so its settings alone do not keep it out of Codex's memories.
    if t.fixing() && t.session.is_some() && srv.request("thread/memoryMode/set", json!({"threadId": codex_id, "mode": "disabled"}), Duration::from_secs(10)).is_err() {
        core.notice(id, "Codex could not keep this fix out of its memories. Turn Codex memories off if you use them.");
    }
    await_tools(core, &srv, id, number, &codex_id, &names, TOOL_NOTICE.saturating_sub(opened_at.elapsed()));
    core.checkpoint(id);
    Ok(Some((srv, t, codex_id, fresh)))
}

fn await_tools(core: &Core, srv: &Server, id: &str, number: u64, session: &str, names: &[String], notice: Duration) {
    let began = std::time::Instant::now();
    while began.elapsed() < crate::tools::COMMAND_LIMIT && !srv.closed.load(Ordering::Relaxed) {
        let waiting = {
            let starts = srv.tool_starts.lock().unwrap();
            let of = starts.get(session);
            names.iter().any(|name| of.and_then(|of| of.get(name)).map_or(began.elapsed() < notice, |settled| !settled))
        };
        if !waiting || !core.lock().thread(id).is_some_and(|t| t.active_turn(number) && t.status != Status::Stopping) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Compact the thread's context and end the turn once Codex reports it done.
pub fn compact(core: &Arc<Core>, id: &str, number: u64) -> Result<(), String> {
    let Some((srv, _, codex_id, _)) = open(core, id, number)? else { return Ok(()) };
    let (tx, rx) = mpsc::channel();
    srv.compacting.lock().unwrap().insert(codex_id.clone(), tx);
    let done = srv
        .request("thread/compact/start", json!({"threadId": codex_id}), Duration::from_secs(60))
        .and_then(|_| rx.recv_timeout(COMPACT_TIMEOUT).map_err(|_| "Codex did not finish compacting in time".to_string())?);
    srv.compacting.lock().unwrap().remove(&codex_id);
    done?;
    // Codex does not report the new size; the next turn's usage sets it.
    core.edit_turn(id, number, |t| t.compacted(None, None));
    core.end_turn(id, number, TurnEnd::Completed(None));
    Ok(())
}

/// Files named as `@path` or `@"path with spaces"` in `text` that exist under `cwd`, one prompt line. Claude expands these itself; Codex does not.
fn mentioned_files(text: &str, cwd: &str) -> Option<String> {
    let mut found: Vec<String> = vec![];
    let own: Vec<&str> = text.lines().filter(|line| !line.starts_with("> ")).collect();
    let own = own.join("\n");
    let mut rest = own.as_str();
    let mut at_boundary = true;
    while !rest.is_empty() {
        if at_boundary && let Some(after) = rest.strip_prefix("@\"") {
            let (raw, tail) = parse_quoted_mention(after);
            let word = raw.unwrap_or_default();
            push_existing_mention(&mut found, cwd, &word);
            rest = tail;
            at_boundary = false;
            continue;
        }
        if at_boundary && let Some(after) = rest.strip_prefix('@') {
            let end = after.find(char::is_whitespace).unwrap_or(after.len());
            let word = after[..end].trim_end_matches([',', ';', ':', ')', '!', '?', '"', '\'']);
            push_existing_mention(&mut found, cwd, word);
            rest = &after[end..];
            at_boundary = false;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        at_boundary = ch.is_whitespace();
        rest = &rest[ch.len_utf8()..];
    }
    (!found.is_empty()).then(|| format!("Files the user referenced: {}", found.join(", ")))
}

fn parse_quoted_mention(after_quote: &str) -> (Option<String>, &str) {
    let mut escaped = false;
    for (idx, ch) in after_quote.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            let slice = format!("\"{}\"", &after_quote[..idx]);
            let decoded = serde_json::from_str::<String>(&slice).ok();
            return (decoded, &after_quote[idx + 1..]);
        }
    }
    (None, "")
}

fn push_existing_mention(found: &mut Vec<String>, cwd: &str, word: &str) {
    if word.is_empty() {
        return;
    }
    let path = std::path::Path::new(cwd).join(word.strip_prefix("~/").map_or(word.into(), |r| format!("{}/{r}", std::env::var("HOME").unwrap_or_default())));
    let hit = [path.clone(), path.to_string_lossy().trim_end_matches('.').into()].into_iter().find(|p| p.exists());
    if let Some(p) = hit.map(|p| p.to_string_lossy().into_owned())
        && !found.contains(&p)
    {
        found.push(p);
    }
}

/// The `turn/start` input items: the text, any skill the message names, then one local image per file.
fn turn_input(text: &str, skill: Option<Value>, images: &[String]) -> Value {
    let text = (!text.is_empty()).then(|| json!({"type": "text", "text": text}));
    let images = images.iter().map(|p| json!({"type": "localImage", "path": p}));
    json!(text.into_iter().chain(skill).chain(images).collect::<Vec<_>>())
}

/// A `skill` input item when the message starts `/name` and Codex lists a skill by that name.
fn skill_item(text: &str, listed: &Value) -> Option<Value> {
    let name = text.strip_prefix('/')?.split_whitespace().next()?;
    let skill = enabled_skills(listed).find(|s| s["name"] == name)?;
    Some(json!({"type": "skill", "name": name, "path": skill["path"].as_str()?}))
}

fn enabled_skills(listed: &Value) -> impl Iterator<Item = &Value> {
    listed["data"].as_array().into_iter().flatten().flat_map(|e| e["skills"].as_array().into_iter().flatten()).filter(|s| s["enabled"] != false)
}

pub fn send(core: &Arc<Core>, id: &str, number: u64, text: &str, images: &[String]) -> Result<(), String> {
    let Some((srv, t, codex_id, fresh)) = open(core, id, number)? else { return Ok(()) };
    let text = fresh.as_deref().unwrap_or(text);
    let cwd = thread_dir(&core.lock(), &t);
    let skill = text
        .starts_with('/')
        .then(|| srv.request("skills/list", json!({"cwds": [cwd]}), Duration::from_secs(10)).ok())
        .flatten()
        .and_then(|listed| skill_item(text, &listed));
    let prompt = mentioned_files(text, &cwd).map_or(text.to_string(), |files| format!("{text}\n\n{files}"));
    let prompt = if State::starts_fresh_captain(&t) { core.with_journal(id, prompt) } else { prompt };
    let picks = core.lock().picks_for(&t);
    submit_turn(core, &srv, id, number, &codex_id, turn_params(&t, &codex_id, turn_input(&prompt, skill, images), core.runs_foreign_code(id), &picks))
}

fn turn_params(t: &Thread, codex_id: &str, input: Value, foreign: bool, picks: &Picks) -> Value {
    let mut turn = json!({"threadId": codex_id, "input": input, "approvalsReviewer": "user"});
    if let Some(e) = t.run_effort() {
        turn["effort"] = json!(e);
    }
    if let Some(tier) = picks.get(options::SPEED) {
        turn["serviceTier"] = json!(tier);
    }
    if let Some(access) = picks.get(options::CYBER).filter(|_| !foreign && t.options.contains_key(options::CYBER)) {
        turn["cyberAccessProgram"] = json!(access);
    }
    // A model picked mid-thread applies from this turn on, in the same session.
    if t.run_model() != "default" {
        turn["model"] = json!(t.run_model());
    }
    // The server may still hold the loaded thread with its old sandbox, so a scout asks per turn.
    // A walled or fixing one, or one among a fork's files, keeps its profile, whose hidden paths this would drop.
    if t.scout && !t.walled && !t.fixing() && !foreign {
        turn["sandboxPolicy"] = json!({"type": "readOnly"});
    }
    turn
}

fn submit_turn(core: &Arc<Core>, srv: &Arc<Server>, id: &str, number: u64, session: &str, params: Value) -> Result<(), String> {
    *srv.last_used.lock().unwrap() = std::time::Instant::now();
    let request = srv.next.fetch_add(1, Ordering::Relaxed);
    let (rx, written) = {
        let mut w = srv.stdin.lock().unwrap_or_else(|e| e.into_inner());
        let (tx, rx) = mpsc::channel();
        let message = json!({"id": request, "method": "turn/start", "params": params});
        {
            let st = core.lock();
            if !st.thread(id).is_some_and(|t| t.active_turn(number) && t.status != Status::Stopping) {
                return Ok(());
            }
            let mut turns = srv.turns.lock().unwrap();
            if srv.closed.load(Ordering::Relaxed) {
                return Err("Codex stopped during this turn. Send again to continue".into());
            }
            let std::collections::hash_map::Entry::Vacant(entry) = turns.entry(session.into()) else {
                return Err("Codex is still finishing the previous turn. Send again when it stops.".into());
            };
            // A stop after registration must account for the write even if it is still in progress.
            entry.insert(ActiveTurn { leo_id: id.into(), number, request, ..ActiveTurn::default() });
            srv.pending.lock().unwrap().insert(request, tx);
        }
        let written = write_line(&mut w, &message);
        (rx, written)
    };
    let reply = written.ok().and_then(|_| rx.recv_timeout(Duration::from_secs(60)).ok());
    srv.pending.lock().unwrap().remove(&request);
    match reply {
        Some(Ok(r)) if r["turn"]["id"].as_str().is_some() => {}
        Some(Err(_)) => {}
        _ => recover_start(core, srv, session, request, INTERRUPT_TIMEOUT),
    }
    Ok(())
}

fn recover_start(core: &Arc<Core>, srv: &Arc<Server>, session: &str, request: u64, timeout: Duration) {
    let (id, number, recovered) = {
        let mut turns = srv.turns.lock().unwrap();
        let Some(turn) = turns.get_mut(session).filter(|t| t.request == request) else { return };
        turn.start_unconfirmed = true;
        turn.interrupt_requested = true;
        (turn.leo_id.clone(), turn.number, take_announced_completion(&mut turns, session))
    };
    if let Some(turn) = recovered {
        apply_announced_completion(core, srv, turn);
        return;
    }
    interrupt_turn(srv, &id, number, false);
    if !core.wait_until(timeout, |_| !srv.turns.lock().unwrap().get(session).is_some_and(|t| t.request == request)) {
        srv.retire_turn(|t| t.request == request);
    }
}

fn thread_missing(e: &str) -> bool {
    let e = e.to_lowercase();
    ["not found", "no such", "unknown thread", "no rollout found"].iter().any(|k| e.contains(k))
}

/// Open a thread; a Codex that refuses leo's hook config gets the same request without it.
/// A server that times out here is hung: kill it so the next attempt starts a fresh one.
fn request_thread(core: &Core, srv: &Arc<Server>, method: &str, mut params: Value) -> Result<Value, String> {
    let error = match srv.request(method, params.clone(), Duration::from_secs(60)) {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    if error.starts_with(TIMED_OUT) {
        srv.kill();
        let mut slot = core.codex.lock().unwrap();
        if slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, srv)) {
            *slot = None;
        }
        return Err(error);
    }
    if params["config"].as_object_mut().and_then(|c| c.remove("hooks")).is_none() {
        return Err(error);
    }
    srv.request(method, params, Duration::from_secs(60))
}

fn start(core: &Core, srv: &Arc<Server>, params: Value) -> Result<String, String> {
    let r = request_thread(core, srv, "thread/start", params)?;
    r["thread"]["id"].as_str().map(str::to_string).ok_or_else(|| "Codex did not return a thread id".into())
}

fn steer_params(session: &str, remote_turn: &str, text: &str) -> Value {
    json!({"threadId": session, "expectedTurnId": remote_turn, "input": [{"type": "text", "text": text}]})
}

/// Append `text` to the in-flight turn with `turn/steer`. Blocks for the reply: never call it from `dispatch`.
pub fn steer(core: &Core, id: &str, number: u64, text: &str) -> Result<(), String> {
    let srv = core.codex.lock().unwrap().clone().ok_or("Codex is not running")?;
    let cwd = {
        let st = core.lock();
        st.thread(id).map(|t| thread_dir(&st, t))
    };
    let text = &cwd.and_then(|cwd| mentioned_files(text, &cwd)).map_or(text.to_string(), |files| format!("{text}\n\n{files}"));
    let params = {
        let turns = srv.turns.lock().unwrap();
        let (session, turn) = turns.iter().find(|(_, t)| t.leo_id == id && t.number == number).ok_or("Codex is not running this turn")?;
        if turn.interrupt_requested {
            return Err("Codex is stopping this turn".into());
        }
        if turn.start_unconfirmed {
            return Err("Codex has not confirmed this turn yet".into());
        }
        steer_params(session, turn.remote_id.as_deref().ok_or("Codex has not started this turn yet")?, text)
    };
    srv.request("turn/steer", params, Duration::from_secs(10)).map(|_| ())
}

fn explain_block(core: &Arc<Core>, id: &str, number: u64, why: &'static str) {
    let (core, id) = (core.clone(), id.to_string());
    std::thread::spawn(move || {
        let _ = steer(&core, &id, number, &crate::gate::refusal(why));
    });
}

pub fn interrupt(core: &Core, id: &str, number: u64) {
    let Some(srv) = core.codex.lock().unwrap().clone() else { return };
    interrupt_turn(&srv, id, number, true);
}

pub fn retire_stalled_turn(core: &Core, id: &str, number: u64) -> bool {
    core.codex.lock().unwrap().as_ref().is_some_and(|srv| srv.retire_turn(|t| t.leo_id == id && t.number == number))
}

fn interrupt_turn(srv: &Arc<Server>, id: &str, number: u64, requested: bool) {
    let params = {
        let mut turns = srv.turns.lock().unwrap();
        let Some((session, turn)) = turns.iter_mut().find(|(_, t)| t.leo_id == id && t.number == number) else { return };
        turn.interrupt_requested |= requested;
        if !turn.interrupt_requested {
            return;
        }
        let Some(remote) = turn.remote_id.as_ref().or(turn.announced_id.as_ref()) else { return };
        if turn.interrupted_id.as_ref() == Some(remote) {
            return;
        }
        turn.interrupted_id = Some(remote.clone());
        json!({"threadId": session, "turnId": remote})
    };
    let srv = srv.clone();
    std::thread::spawn(move || {
        let id = srv.next.fetch_add(1, Ordering::Relaxed);
        let _ = srv.write(&json!({"id": id, "method": "turn/interrupt", "params": params}));
    });
}

const TOOL_CALL: &str = "tool:";

pub fn answer(srv: &Server, request: &str, allow: bool) -> bool {
    if request.starts_with(held::PREFIX) {
        return srv.let_go(request, allow);
    }
    let (id, field) = request.strip_prefix(TOOL_CALL).map_or((request, "decision"), |id| (id, "action"));
    let Ok(id) = serde_json::from_str::<Value>(id) else { return false };
    let verdict = if allow { "accept" } else { "decline" };
    let mut result = json!({field: verdict});
    if field == "action" {
        result["content"] = json!({});
    }
    srv.write(&json!({"id": id, "result": result})).is_ok()
}

/// Answer `item/tool/requestUserInput`: each question's chosen labels or typed text, keyed by its id.
pub fn answer_question(srv: &Server, request: &str, asked: &[Question], answers: &[Vec<String>]) -> bool {
    serde_json::from_str::<Value>(request).is_ok_and(|id| srv.write(&json!({"id": id, "result": question_response(asked, answers)})).is_ok())
}

fn question_response(asked: &[Question], answers: &[Vec<String>]) -> Value {
    let answers = asked.iter().enumerate().map(|(n, q)| (q.id.clone(), json!({"answers": answers.get(n).cloned().unwrap_or_default()})));
    json!({"answers": answers.collect::<serde_json::Map<_, _>>()})
}

/// (process id, command) of each terminal in a `thread/backgroundTerminals/list` result.
/// shortcut: the first page only, a thread rarely has more background terminals than that.
fn parse_shells(result: &Value) -> Vec<crate::claude::BgTask> {
    let one = |s: &Value| Some(crate::claude::BgTask {
        id: s["processId"].as_str()?.into(),
        label: s["command"].as_str()?.into(),
        can_stop: true,
        item_id: s["itemId"].as_str().map(str::to_string),
    });
    result["data"].as_array().into_iter().flatten().filter_map(one).collect()
}

/// The thread's background terminals as last read.
pub(crate) fn shells(core: &Core, id: &str) -> Vec<crate::claude::BgTask> {
    core.codex.lock().unwrap().as_ref().and_then(|srv| srv.shells.lock().unwrap().get(id).cloned()).unwrap_or_default()
}

/// Ask Codex for the thread's background terminals; one it does not know the method for reads as none.
pub(crate) fn refresh_shells(core: &Arc<Core>, id: &str) {
    let srv = core.codex.lock().unwrap().clone();
    let session = core.lock().thread(id).and_then(|t| t.session.clone());
    let (Some(srv), Some(session)) = (srv, session) else { return };
    let listed = srv.request("thread/backgroundTerminals/list", json!({"threadId": session}), Duration::from_secs(10));
    srv.shells.lock().unwrap().insert(id.into(), listed.map(|v| parse_shells(&v)).unwrap_or_default());
    core.update(|_| ());
}

/// End every background terminal of `session`, without waiting for Codex to answer.
pub(crate) fn clean_shells(core: &Core, session: &str) {
    let Some(srv) = core.codex.lock().unwrap().clone() else { return };
    let request = srv.next.fetch_add(1, Ordering::Relaxed);
    let message = json!({"id": request, "method": "thread/backgroundTerminals/clean", "params": {"threadId": session}});
    let _ = write_line(&mut srv.stdin.lock().unwrap_or_else(|e| e.into_inner()), &message);
}

/// Terminate one background terminal, then re-read the list.
pub(crate) fn stop_shell(core: &Arc<Core>, id: &str, process: &str) {
    let srv = core.codex.lock().unwrap().clone();
    let session = core.lock().thread(id).and_then(|t| t.session.clone());
    if let (Some(srv), Some(session)) = (srv, session)
        && let Err(error) = srv.request("thread/backgroundTerminals/terminate", json!({"threadId": session, "processId": process}), Duration::from_secs(10))
    {
        core.notice(id, format!("Could not stop Codex terminal: {error}"));
    }
    refresh_shells(core, id);
}

fn unfinished_command(t: &crate::state::Thread) -> Option<String> {
    t.last_own_item().filter(|i| i.kind == Kind::Tool && !i.done).map(|i| i.id.clone())
}

fn runs_shells(srv: &Server) -> bool {
    let sessions: Vec<String> = srv.loaded.lock().unwrap().keys().cloned().collect();
    for session in sessions {
        match srv.request("thread/backgroundTerminals/list", json!({"threadId": session}), Duration::from_secs(10)) {
            Ok(listed) if !parse_shells(&listed).is_empty() => return true,
            Err(why) if why.starts_with(TIMED_OUT) => return true,
            _ => {}
        }
    }
    false
}

/// Stop the shared app-server when no Codex thread has used it for `idle`; the next send restarts
/// it and resumes each thread from its saved id.
pub fn reap_idle(core: &Arc<Core>, idle: Duration) {
    let quiet = core.codex.lock().unwrap().clone().filter(|s| s.last_used.lock().unwrap().elapsed() >= idle);
    let held = core.program_held(Provider::Codex);
    let busy = |st: &State| !held && st.threads.iter().any(|t| t.provider == Provider::Codex && t.busy());
    let Some(quiet) = quiet.filter(|_| !busy(&core.lock())).filter(|s| !runs_shells(s)) else { return };
    let mut slot = core.codex.lock().unwrap();
    let state = core.lock();
    if !busy(&state)
        && let Some(s) = slot.as_ref().filter(|s| Arc::ptr_eq(s, &quiet))
    {
        let turns = s.turns.lock().unwrap();
        if !s.closed.swap(true, Ordering::Relaxed) {
            crate::core::kill_group(s.pid);
            drop(turns);
            *slot = None;
        }
    }
}

fn warning(v: &Value) -> Option<String> {
    let p = &v["params"];
    let home = std::env::var("HOME").unwrap_or_default();
    let said = |text: &Value| {
        let text = text.as_str().unwrap_or_default();
        let short = if home.is_empty() { text.into() } else { text.replace(&home, "~") };
        crate::memory::hide_secrets(&crate::github::one_line(&short, 200), "••••", &|_| false)
    };
    let text = match v["method"].as_str()? {
        "warning" | "guardianWarning" => said(&p["message"]),
        "mcpServer/startupStatus/updated" if p["status"] == "failed" => {
            let why = said(&p["error"]);
            let why = why.split(" failed: ").last().and_then(|why| why.split(" [").next()).unwrap_or_default();
            let why = why.get(..why.len().saturating_sub(2) / 2).filter(|half| format!("{half}: {half}") == why).unwrap_or(why);
            format!("could not start the tool {}{}{why}", crate::github::one_line(p["name"].as_str()?, 60), if why.is_empty() { "" } else { ": " })
        }
        _ => return None,
    };
    (!text.is_empty()).then(|| if text.starts_with("Codex ") { text } else { format!("Codex: {text}") })
}

fn notice_once(core: &Core, srv: &Server, id: &str, text: String) {
    let new = core.lock().thread(id).is_some_and(|t| t.loaded && !t.items.iter().any(|i| i.kind == Kind::Notice && i.text == text));
    if new {
        srv.told.lock().unwrap().insert(text.clone());
        core.notice(id, text);
    }
}

fn warn(core: &Core, srv: &Server, session: &str, text: String) {
    let known = {
        let mut early = srv.early_notices.lock().unwrap();
        let known = core.lock().threads.iter().find(|t| t.provider == Provider::Codex && t.session.as_deref() == Some(session)).map(|t| t.id.clone());
        if known.is_none() {
            let held = early.entry(session.into()).or_default();
            if held.len() < 20 {
                held.push(text.clone());
            }
        }
        known
    };
    if let Some(id) = known {
        notice_once(core, srv, &id, text);
    }
}

fn dispatch(core: &Arc<Core>, srv: &Arc<Server>, v: &Value) {
    *srv.last_used.lock().unwrap() = std::time::Instant::now();
    // An unloaded thread must be resumed again before its next turn.
    if v["method"] == "thread/closed"
        && let Some(sid) = v["params"]["threadId"].as_str()
    {
        srv.loaded.lock().unwrap().remove(sid);
        srv.tool_starts.lock().unwrap().remove(sid);
        srv.early_notices.lock().unwrap().remove(sid);
    }
    if let (Some(session), Some(text)) = (v["params"]["threadId"].as_str(), warning(v)) {
        let about_settings = v["method"] == "warning" && !srv.turns.lock().unwrap().contains_key(session);
        if !about_settings || !srv.told.lock().unwrap().contains(&text) {
            warn(core, srv, session, text);
        }
    }
    if v["method"] == "mcpServer/startupStatus/updated" {
        if let (Some(sid), Some(name)) = (v["params"]["threadId"].as_str(), v["params"]["name"].as_str()) {
            let settled = v["params"]["status"] != "starting";
            srv.tool_starts.lock().unwrap().entry(sid.into()).or_default().insert(name.into(), settled);
        }
        return;
    }
    // Response to one of our requests.
    if v.get("method").is_none() {
        if let Some(id) = v["id"].as_u64() {
            let r = match v.get("error") {
                Some(e) => Err(e["message"].as_str().unwrap_or("Codex returned an error").to_string()),
                None => Ok(v["result"].clone()),
            };
            match &r {
                Ok(v) => {
                    if let Some(remote) = v["turn"]["id"].as_str() {
                        bind_turn(core, srv, id, Ok(remote));
                    }
                }
                Err(e) => bind_turn(core, srv, id, Err(e)),
            }
            if let Some(tx) = srv.pending.lock().unwrap().remove(&id) {
                let _ = tx.send(r);
            }
        }
        return;
    }
    if v["method"] == "account/rateLimits/updated" {
        record_limits(core, &v["params"]["rateLimits"]);
        return;
    }
    if let Some(done) = compaction_done(v)
        && let Some(tx) = srv.compacting.lock().unwrap().remove(v["params"]["threadId"].as_str().unwrap_or_default())
    {
        let _ = tx.send(done);
    }
    let (route, recovered) = {
        let mut turns = srv.turns.lock().unwrap();
        let route = route_turn(&mut turns, v);
        let recovered = if v["method"] == "turn/completed" || v["method"] == "turn/started" {
            v["params"]["threadId"].as_str().and_then(|session| take_announced_completion(&mut turns, session))
        } else {
            None
        };
        (route, recovered)
    };
    if let Some(turn) = recovered {
        apply_announced_completion(core, srv, turn);
        return;
    }
    let Some((id, number, bound)) = route else {
        if v["method"] == "thread/tokenUsage/updated" {
            restore_usage(core, srv, &v["params"]);
        }
        if v["method"] == "turn/started" {
            follow_up(core, srv, v);
        }
        reject_request(srv, v);
        return;
    };
    if bound {
        // A retry notice is not progress: an endless reconnect loop must still reach the stall check.
        if !(v["method"] == "error" && v["params"]["willRetry"] == true) {
            core.alive(&id, number);
        }
        note_files(core, srv, &id, number, v);
        for ev in events(v) {
            apply(core, srv, &id, number, ev);
        }
    } else if v["method"] == "turn/started" {
        interrupt_if_stopping(core, srv, &id, number);
    }
}

fn usage_totals(total: &Value) -> Option<[u64; 3]> {
    let cached = total["cachedInputTokens"].as_u64()?;
    Some([total["inputTokens"].as_u64()?.saturating_sub(cached), cached, total["outputTokens"].as_u64()?])
}

fn restore_usage(core: &Core, srv: &Server, params: &Value) {
    let (Some(session), Some(total)) = (params["threadId"].as_str(), usage_totals(&params["tokenUsage"]["total"])) else { return };
    core.update(|st| match st.threads.iter_mut().find(|t| t.provider == Provider::Codex && t.session.as_deref() == Some(session)) {
        Some(t) if t.usage.seen == [0; 3] => t.usage.seen = total,
        Some(_) => {}
        None => {
            srv.restored_usage.lock().unwrap().insert(session.into(), total);
        }
    });
}

/// Codex starting a turn leo never asked for, as when a sub-agent reports back after the last one ended.
/// Its events are held like those of a turn whose start reply is still coming, while the reader goes on.
fn follow_up(core: &Arc<Core>, srv: &Arc<Server>, v: &Value) {
    let (Some(session), Some(remote)) = (v["params"]["threadId"].as_str(), remote_turn_id(v)) else { return };
    if srv.compacting.lock().unwrap().contains_key(session) {
        return;
    }
    let known = core.lock().threads.iter().find(|t| t.provider == Provider::Codex && t.session.as_deref() == Some(session)).map(|t| (t.id.clone(), t.turn));
    let Some((id, last)) = known else { return };
    let request = srv.next.fetch_add(1, Ordering::Relaxed);
    {
        let mut turns = srv.turns.lock().unwrap();
        if turns.contains_key(session) {
            return;
        }
        let held = ActiveTurn { leo_id: id.clone(), number: last + 1, request, announced_id: Some(remote.to_string()), ..ActiveTurn::default() };
        turns.insert(session.to_string(), held);
    }
    let (core, srv, session, remote) = (core.clone(), srv.clone(), session.to_string(), remote.to_string());
    std::thread::spawn(move || {
        let started = core.follow_up_turn(&id, Provider::Codex, last, |number| {
            if let Some(turn) = srv.turns.lock().unwrap().values_mut().find(|t| t.request == request) {
                turn.number = number;
            }
            drain_held(&core, &srv, request, &remote);
        });
        if started.is_none() {
            srv.turns.lock().unwrap().retain(|_, t| t.request != request);
            let stop = json!({"id": srv.next.fetch_add(1, Ordering::Relaxed), "method": "turn/interrupt", "params": {"threadId": session, "turnId": remote}});
            let _ = srv.write(&stop);
        }
    });
}

/// `remote_id` stays unset until the held events are applied, so the reader queues new ones behind them.
fn drain_held(core: &Arc<Core>, srv: &Arc<Server>, request: u64, remote: &str) {
    loop {
        let (id, number, held) = {
            let mut turns = srv.turns.lock().unwrap();
            let Some(turn) = turns.values_mut().find(|t| t.request == request) else { return };
            let held = std::mem::take(&mut turn.early);
            if held.is_empty() {
                turn.remote_id = Some(remote.to_string());
            }
            (turn.leo_id.clone(), turn.number, held)
        };
        if held.is_empty() {
            interrupt_if_stopping(core, srv, &id, number);
            return;
        }
        for v in held {
            if remote_turn_id(&v) != Some(remote) && v["method"] != "serverRequest/resolved" {
                reject_request(srv, &v);
                continue;
            }
            note_files(core, srv, &id, number, &v);
            for ev in events(&v) {
                apply(core, srv, &id, number, ev);
            }
            if v["method"] == "turn/completed" {
                srv.turns.lock().unwrap().retain(|_, t| t.request != request);
                return;
            }
        }
        interrupt_if_stopping(core, srv, &id, number);
    }
}

/// Remember the paths a fileChange item edits, so its approval request can be judged by path.
fn note_files(core: &Core, srv: &Server, id: &str, number: u64, v: &Value) {
    let item = &v["params"]["item"];
    let started = v["method"] == "item/started";
    if item["type"] != "fileChange" || !started && v["method"] != "item/completed" {
        return;
    }
    let key = item["id"].as_str().unwrap_or_default().to_string();
    let edit = started.then(|| {
        let folder = {
            let st = core.lock();
            st.thread(id).map(|t| thread_dir(&st, t)).unwrap_or_default()
        };
        crate::asked::Edit::of_changes(&item["changes"], &folder)
    });
    let mut turns = srv.turns.lock().unwrap();
    let Some(turn) = turns.values_mut().find(|t| t.leo_id == id && t.number == number) else { return };
    match edit {
        Some(edit) => {
            turn.files.insert(key.clone(), changed_path_list(item));
            turn.asked.insert(key, edit);
        }
        None => {
            turn.asked.remove(&key);
        }
    }
}

/// The gate's verdict on a file-change approval; paths leo never saw or a session-wide grant need a person.
fn file_verdict(paths: Option<&[String]>, grant_root: bool, project: crate::gate::Bounds) -> crate::gate::Verdict {
    match paths {
        Some(p) if !p.is_empty() && !grant_root => {
            p.iter().map(|path| crate::gate::judge("Edit", &json!({"file_path": path}), project)).fold(crate::gate::Verdict::Allow, crate::gate::Verdict::max)
        }
        _ => crate::gate::Verdict::Ask("edits files leo cannot see"),
    }
}

/// Whether a notification ends a compaction: its turn ending. The compaction item completes first,
/// while the compact turn is still active and would refuse the next turn/start.
fn compaction_done(v: &Value) -> Option<Result<(), String>> {
    let p = &v["params"];
    match v["method"].as_str()? {
        "turn/completed" if p["turn"]["status"] == "failed" => {
            Some(Err(p["turn"]["error"]["message"].as_str().unwrap_or("Codex could not compact").into()))
        }
        "turn/completed" => Some(Ok(())),
        _ => None,
    }
}

fn route_turn(turns: &mut HashMap<String, ActiveTurn>, v: &Value) -> Option<(String, u64, bool)> {
    let params = &v["params"];
    let session = params["threadId"].as_str()?;
    let turn = turns.get_mut(session)?;
    let remote = remote_turn_id(v);
    let method = v["method"].as_str()?;
    let resolved = method == "serverRequest/resolved";
    if turn.remote_id.is_none() {
        if method == "turn/started" {
            turn.announced_id = remote.map(str::to_string);
        } else {
            // shortcut: cap early streaming events at 512, increase if real streams reach this limit.
            if !(remote.is_some() || resolved) {
                return None;
            }
            if method == "turn/completed" && remote == turn.announced_id.as_deref() && turn.early.len() == 513 {
                turn.early.pop();
            }
            let limit = if method == "turn/completed" { 513 } else { 512 };
            if turn.early.len() >= limit {
                return None;
            }
            turn.early.push(v.clone());
        }
        return Some((turn.leo_id.clone(), turn.number, false));
    }
    if !resolved && turn.remote_id.as_deref() != remote {
        return None;
    }
    let route = (turn.leo_id.clone(), turn.number, true);
    if method == "turn/completed" {
        turns.remove(session);
    }
    Some(route)
}

fn remote_turn_id(v: &Value) -> Option<&str> {
    let params = &v["params"];
    params["turnId"].as_str().or_else(|| params["turn"]["id"].as_str())
}

fn take_announced_completion(turns: &mut HashMap<String, ActiveTurn>, session: &str) -> Option<ActiveTurn> {
    let turn = turns.get(session)?;
    let remote = turn.announced_id.as_deref()?;
    if turn.start_unconfirmed
        && turn.remote_id.is_none()
        && turn.early.iter().any(|v| v["method"] == "turn/completed" && remote_turn_id(v) == Some(remote))
    {
        return turns.remove(session);
    }
    None
}

fn apply_announced_completion(core: &Arc<Core>, srv: &Server, turn: ActiveTurn) {
    for v in turn.early {
        if remote_turn_id(&v) == turn.announced_id.as_deref() || v["method"] == "serverRequest/resolved" {
            let terminal = v["method"] == "turn/completed";
            for ev in events(&v) {
                apply(core, srv, &turn.leo_id, turn.number, ev);
            }
            if terminal {
                break;
            }
        } else {
            reject_request(srv, &v);
        }
    }
}

fn bind_turn(core: &Arc<Core>, srv: &Arc<Server>, request: u64, remote: Result<&str, &str>) {
    let (id, number, early) = {
        let mut turns = srv.turns.lock().unwrap();
        let Some((session, turn)) = turns.iter_mut().find(|(_, t)| t.request == request) else { return };
        let early = std::mem::take(&mut turn.early);
        if let Ok(remote) = remote {
            turn.remote_id = Some(remote.to_string());
            (turn.leo_id.clone(), turn.number, early)
        } else {
            let session = session.clone();
            let turn = turns.remove(&session).unwrap();
            drop(turns);
            core.end_turn(&turn.leo_id, turn.number, TurnEnd::Failed(remote.unwrap_err().into()));
            for v in early {
                reject_request(srv, &v);
            }
            return;
        }
    };
    interrupt_if_stopping(core, srv, &id, number);
    for v in early {
        dispatch(core, srv, &v);
    }
}

fn interrupt_if_stopping(core: &Core, srv: &Arc<Server>, id: &str, number: u64) {
    let keep_running = core.lock().thread(id).is_some_and(|t| t.active_turn(number) && t.status != Status::Stopping);
    interrupt_turn(srv, id, number, !keep_running);
}

fn reject_request(srv: &Server, v: &Value) {
    if let Some(id) = v.get("id") {
        let _ = srv.write(&json!({"id": id, "error": {"code": -32601, "message": "unsupported by leo"}}));
    }
}

fn rate_window(window: &Value) -> Option<Limits> {
    Some(Limits {
        used_percent: window["usedPercent"].as_f64()?,
        window_mins: window["windowDurationMins"].as_i64(),
        resets_at: window["resetsAt"].as_i64(),
    })
}

#[derive(Debug, PartialEq)]
pub enum ApprovalKind {
    Command { cwd: Option<String>, actions: Vec<String>, typed: bool, escalates: bool },
    FileChange { item: String, root: Option<String> },
}

#[derive(Debug, PartialEq)]
pub enum Ev {
    Started { id: String, kind: Kind, text: String },
    Delta { id: String, text: String },
    Completed { id: String, text: Option<String>, detail: Option<String> },
    /// Files a fileChange item edits.
    Edited(Vec<String>),
    /// The patch text of a fileChange item.
    Diff { id: String, diff: String },
    /// Command output so far.
    Output { id: String, text: String },
    /// Reasoning summary text so far.
    Reasoning { id: String, text: String },
    Compacted,
    Usage { input: u64, cached: u64, output: u64, context: Option<u64>, window: Option<u64> },
    TurnDone { status: String, error: Option<String>, final_text: Option<String> },
    Approval { request: String, kind: ApprovalKind, detail: String },
    ToolCall { request: String, name: String, detail: String },
    Unsupported { request: Value },
    /// `item/tool/requestUserInput`: the agent asks the person to choose.
    Question { request: Value, asked: Vec<Question> },
    Error(String),
    Retry(String),
    Resolved(String),
    /// `turn/plan/updated`: the agent's whole plan.
    Plan(Vec<Step>),
    Helpers(Vec<(Helper, Option<HelperStatus>)>),
}

fn helpers(item: &Value) -> Vec<Ev> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let seen: Vec<(Helper, Option<HelperStatus>)> = if item["type"] == "subAgentActivity" {
        let status = match item["kind"].as_str() {
            Some("started") => Some(HelperStatus::Running),
            Some("completed") => Some(HelperStatus::Done),
            Some("interrupted") => Some(HelperStatus::Stopped),
            _ => None,
        };
        let helper = item["agentThreadId"].as_str().map(|id| Helper { id: id.into(), name: text(&item["agentPath"]), model: text(&item["model"]), ..Default::default() });
        helper.map(|h| (h, status)).into_iter().collect()
    } else {
        let spawned = item["tool"] == "spawnAgent";
        let states = item["agentsStates"].as_object();
        let mut ids: Vec<&str> = item["receiverThreadIds"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        ids.extend(states.into_iter().flat_map(|s| s.keys()).map(String::as_str));
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter()
            .map(|id| {
                let state = states.and_then(|s| s.get(id));
                let status = match state.and_then(|s| s["status"].as_str()) {
                    Some("pendingInit" | "running") => Some(HelperStatus::Running),
                    Some("completed") => Some(HelperStatus::Done),
                    Some("errored") => Some(HelperStatus::Failed),
                    Some("interrupted" | "shutdown" | "notFound") => Some(HelperStatus::Stopped),
                    _ => None,
                };
                let helper = Helper {
                    id: id.into(),
                    name: if spawned { item["prompt"].as_str().filter(|p| !p.trim().is_empty()).unwrap_or("Agent").into() } else { String::new() },
                    model: if spawned { text(&item["model"]) } else { String::new() },
                    report: state.map(|s| text(&s["message"])).unwrap_or_default(),
                    ..Default::default()
                };
                (helper, status)
            })
            .collect()
    };
    if seen.is_empty() { vec![] } else { vec![Ev::Helpers(seen)] }
}

/// A tool call's arguments, kept in the transcript as Claude's are.
fn call_input(item: &Value, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let Some(args) = item.get("arguments").filter(|a| !a.is_null()) else { return String::new() };
    let text = serde_json::to_string_pretty(args).unwrap_or_default();
    if text.len() <= max {
        return text;
    }
    let mut limit = max;
    for _ in 0..3 {
        let cut = truncate(&text, limit);
        if cut.len() <= max {
            return cut;
        }
        let Some(next) = limit.checked_sub(cut.len() - max) else { return String::new() };
        limit = next;
    }
    String::new()
}

fn web_row(item: &Value) -> String {
    let action = &item["action"];
    if let Some(url) = action["url"].as_str() {
        return format!("WebFetch {url}");
    }
    let asked = [&item["query"], &action["query"], &action["queries"][0]].into_iter().find_map(|q| q.as_str().filter(|q| !q.is_empty()));
    format!("Search {}", asked.unwrap_or_default())
}

pub fn events(v: &Value) -> Vec<Ev> {
    let p = &v["params"];
    let item = &p["item"];
    let id = item["id"].as_str().unwrap_or_default().to_string();
    match v["method"].as_str().unwrap_or_default() {
        "item/started" => match item["type"].as_str().unwrap_or_default() {
            "agentMessage" => vec![Ev::Started { id, kind: Kind::Assistant, text: item["text"].as_str().unwrap_or_default().into() }],
            "commandExecution" => vec![Ev::Started { id, kind: Kind::Tool, text: format!("$ {}", command_of(item)) }],
            "fileChange" => {
                let mut evs = vec![Ev::Started { id: id.clone(), kind: Kind::Tool, text: format!("Edit {}", changed_paths(item)) }];
                evs.extend(change_diff(&id, item));
                evs.push(Ev::Edited(changed_path_list(item)));
                evs
            }
            "mcpToolCall" => {
                let mut evs = vec![Ev::Started {
                    id: id.clone(),
                    kind: Kind::Tool,
                    text: format!("{}.{}", item["server"].as_str().unwrap_or("mcp"), item["tool"].as_str().unwrap_or("")),
                }];
                let input = call_input(item, 8192);
                if !input.is_empty() {
                    evs.push(Ev::Output { id, text: input });
                }
                evs
            }
            "webSearch" => vec![Ev::Started { id, kind: Kind::Tool, text: web_row(item) }],
            "imageView" => vec![Ev::Started { id, kind: Kind::Tool, text: format!("View {}", item["path"].as_str().unwrap_or("")) }],
            "imageGeneration" => vec![Ev::Started { id, kind: Kind::Tool, text: "Create picture".into() }],
            "collabAgentToolCall" | "subAgentActivity" => helpers(item),
            _ => vec![],
        },
        "item/commandExecution/outputDelta" => {
            vec![Ev::Output { id: p["itemId"].as_str().unwrap_or_default().into(), text: p["delta"].as_str().unwrap_or_default().into() }]
        }
        "item/reasoning/summaryTextDelta" => {
            vec![Ev::Reasoning { id: p["itemId"].as_str().unwrap_or_default().into(), text: p["delta"].as_str().unwrap_or_default().into() }]
        }
        "item/agentMessage/delta" => {
            vec![Ev::Delta { id: p["itemId"].as_str().unwrap_or_default().into(), text: p["delta"].as_str().unwrap_or_default().into() }]
        }
        "item/completed" => match item["type"].as_str().unwrap_or_default() {
            "contextCompaction" => vec![Ev::Compacted],
            "collabAgentToolCall" | "subAgentActivity" => helpers(item),
            "agentMessage" => vec![Ev::Completed { id, text: item["text"].as_str().map(str::to_string), detail: None }],
            "commandExecution" => {
                let out = item["aggregatedOutput"].as_str().unwrap_or("");
                let code = item["exitCode"].as_i64().map(|c| format!("exit {c}")).unwrap_or_default();
                let mark = if item["status"] == "declined" { "[tool failed]\n" } else { "" };
                vec![Ev::Completed { id, text: None, detail: Some(format!("{mark}{}", format!("{out}\n{code}").trim())) }]
            }
            "imageView" => vec![Ev::Completed { id, text: None, detail: None }],
            "imageGeneration" => {
                let text = item["savedPath"].as_str().map(|path| format!("Create {path}"));
                let failed = text.is_none() || item["status"] == "failed";
                vec![Ev::Completed { id, text, detail: failed.then(|| "[tool failed]\nNo picture was saved".into()) }]
            }
            "reasoning" => {
                let summary = item["summary"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n\n");
                if summary.trim().is_empty() {
                    return vec![];
                }
                vec![Ev::Started { id: id.clone(), kind: Kind::Thinking, text: summary }, Ev::Completed { id, text: None, detail: None }]
            }
            "fileChange" | "mcpToolCall" | "webSearch" => {
                let mut detail = item.get("result").or(item.get("error")).filter(|r| !r.is_null()).map(|r| r.to_string());
                if item["type"] == "mcpToolCall" {
                    detail = detail.map(|result| {
                        let input = call_input(item, 8192usize.saturating_sub(result.len() + 16));
                        if input.is_empty() { result } else { format!("{input}\n\n{result}") }
                    });
                }
                let status = item["status"].as_str().unwrap_or_default();
                if matches!(status, "failed" | "declined") || !item["error"].is_null() {
                    detail = Some(format!("[tool failed]\n{}", detail.unwrap_or_else(|| status.into())));
                }
                let text = (item["type"] == "webSearch").then(|| web_row(item));
                let mut evs = vec![Ev::Completed { id: id.clone(), text, detail }];
                if item["type"] == "fileChange" {
                    evs.extend(change_diff(&id, item));
                    evs.push(Ev::Edited(changed_path_list(item)));
                }
                evs
            }
            _ => vec![],
        },
        "thread/tokenUsage/updated" => {
            let Some([input, cached, output]) = usage_totals(&p["tokenUsage"]["total"]) else { return vec![] };
            vec![Ev::Usage {
                input,
                cached,
                output,
                context: p["tokenUsage"]["last"]["totalTokens"].as_u64(),
                window: p["tokenUsage"]["modelContextWindow"].as_u64().or(p["modelContextWindow"].as_u64()),
            }]
        }
        "turn/completed" => {
            let turn = &p["turn"];
            let final_text = turn["items"]
                .as_array()
                .and_then(|items| items.iter().rev().find(|i| i["type"] == "agentMessage"))
                .and_then(|i| i["text"].as_str())
                .map(str::to_string);
            vec![Ev::TurnDone {
                status: turn["status"].as_str().unwrap_or("completed").into(),
                error: turn_error(&turn["error"]),
                final_text,
            }]
        }
        "item/commandExecution/requestApproval" => vec![Ev::Approval {
            request: v["id"].to_string(),
            kind: ApprovalKind::Command {
                cwd: p["cwd"].as_str().map(str::to_string),
                actions: command_actions(p).map(str::to_string).collect(),
                typed: p["kind"].as_str().is_some_and(|kind| kind != "command"),
                escalates: !p["networkApprovalContext"].is_null() || !p["additionalPermissions"].is_null(),
            },
            detail: p["command"].as_str().unwrap_or_default().into(),
        }],
        "item/fileChange/requestApproval" => vec![Ev::Approval {
            request: v["id"].to_string(),
            kind: ApprovalKind::FileChange { item: p["itemId"].as_str().unwrap_or_default().into(), root: p["grantRoot"].as_str().map_or_else(|| (!p["grantRoot"].is_null()).then(String::new), |root| Some(root.into())) },
            detail: p["reason"].as_str().unwrap_or("").into(),
        }],
        "item/tool/requestUserInput" => {
            let asked = p["questions"].as_array().into_iter().flatten();
            vec![Ev::Question { request: v["id"].clone(), asked: asked.filter_map(|q| Question::from_json(q["id"].as_str()?.into(), q)).collect() }]
        }
        "mcpServer/elicitation/request" if p["_meta"]["codex_approval_kind"] == "mcp_tool_call" => {
            let name = format!("mcp__{}__{}", p["serverName"].as_str().unwrap_or_default(), p["_meta"]["tool_name"].as_str().unwrap_or_default());
            let detail = format!("{name}\n{}", p["_meta"]["tool_params"]);
            vec![Ev::ToolCall { request: format!("{TOOL_CALL}{}", v["id"]), name, detail }]
        }
        "serverRequest/resolved" => vec![Ev::Resolved(p["requestId"].to_string())],
        "turn/plan/updated" => {
            let status = |s: &Value| -> Option<StepStatus> {
                match s.as_str()? {
                    "pending" => Some(StepStatus::Pending),
                    "inProgress" => Some(StepStatus::Active),
                    "completed" => Some(StepStatus::Done),
                    _ => None,
                }
            };
            let steps = p["plan"].as_array().into_iter().flatten();
            vec![Ev::Plan(steps.filter_map(|s| Some(Step { text: s["step"].as_str()?.into(), status: status(&s["status"])? })).collect())]
        }
        "model/rerouted" => {
            let name = |key: &str, unknown: &str| crate::github::one_line(p[key].as_str().unwrap_or(unknown), 60);
            let (from, to) = (name("fromModel", "the picked model"), name("toModel", "another model"));
            vec![Ev::Error(format!("Codex used {to} instead of {from}, because this looked like security work"))]
        }
        "error" if p["willRetry"] == true => vec![Ev::Retry(p["error"]["message"].as_str().unwrap_or("Codex reported an error").into())],
        "error" => vec![Ev::Error(p["error"]["message"].as_str().unwrap_or("Codex reported an error").into())],
        _ if v.get("id").is_some() => vec![Ev::Unsupported { request: v["id"].clone() }],
        _ => vec![],
    }
}

/// A failed turn's message plus a plain word for its `codexErrorInfo`, so `core::transient` can tell
/// a dropped connection or overload (retry) from auth or usage limits (don't).
fn turn_error(e: &Value) -> Option<String> {
    let msg = e["message"].as_str()?;
    let info = &e["codexErrorInfo"];
    let name = info.as_str().or_else(|| info.as_object().and_then(|o| o.keys().next()).map(String::as_str)).unwrap_or_default();
    let label = match name {
        "serverOverloaded" => "overloaded",
        "internalServerError" => "internal server error",
        "httpConnectionFailed" | "responseStreamConnectionFailed" | "responseStreamDisconnected" => "connection failed",
        "usageLimitExceeded" => "usage limit",
        "unauthorized" => return Some(format!("Codex is signed out. Sign in, then send again: {msg}")),
        _ => return Some(msg.to_string()),
    };
    Some(if msg.to_lowercase().contains(label) { msg.to_string() } else { format!("{msg} ({label})") })
}

fn command_actions(item: &Value) -> impl Iterator<Item = &str> {
    item["commandActions"].as_array().into_iter().flatten().filter_map(|a| a["command"].as_str())
}

fn command_of(item: &Value) -> String {
    let actions: Vec<_> = command_actions(item).collect();
    if actions.is_empty() { item["command"].as_str().unwrap_or("").to_string() } else { actions.join("\n") }
}

fn changed_path_list(item: &Value) -> Vec<String> {
    let paths = |x: &Value| [x["path"].as_str(), x["kind"]["move_path"].as_str()].into_iter().flatten().map(str::to_string).collect::<Vec<_>>();
    item["changes"].as_array().map(|c| c.iter().flat_map(paths).collect()).unwrap_or_default()
}

/// A fileChange item's patches as one diff; an add or delete carries bare content, shown as all added or removed.
fn change_diff(id: &str, item: &Value) -> Option<Ev> {
    let changes = item["changes"].as_array()?;
    let mut diff = String::new();
    for c in changes {
        let Some(text) = c["diff"].as_str().filter(|d| !d.is_empty()) else { continue };
        if changes.len() > 1 {
            diff.push_str(&format!("@@ {}\n", c["path"].as_str().unwrap_or_default()));
        }
        let sign = match c["kind"]["type"].as_str() {
            Some("add") => "+ ",
            Some("delete") => "- ",
            _ => "",
        };
        for line in text.lines() {
            diff.push_str(sign);
            diff.push_str(line);
            diff.push('\n');
        }
    }
    (!diff.is_empty()).then(|| Ev::Diff { id: id.into(), diff: truncate(diff.trim_end(), 8192) })
}

fn changed_paths(item: &Value) -> String {
    changed_path_list(item).join(", ")
}

#[allow(clippy::needless_return)]
fn apply(core: &Arc<Core>, srv: &Server, id: &str, number: u64, ev: Ev) {
    match ev {
        Ev::Started { id: item_id, kind, text } => core.edit_turn(id, number, |t| match t.item_mut(&item_id) {
            // A reasoning item streamed live is replaced by its completed summary.
            Some(i) if i.kind == Kind::Thinking => i.text = text,
            Some(_) => {}
            None => {
                let mut i = Item::new(kind, text);
                i.id = item_id;
                i.done = false;
                i.running = crate::state::Running::now();
                t.items.push(i);
            }
        }),
        Ev::Output { id: item_id, text } => core.edit_turn(id, number, |t| {
            if let Some(i) = t.item_mut(&item_id).filter(|i| !i.done) {
                i.detail.push_str(&text);
                if let Some(running) = &mut i.running {
                    running.output = true;
                }
                if let Some(mut cut) = i.detail.len().checked_sub(8192).filter(|c| *c > 0) {
                    while !i.detail.is_char_boundary(cut) {
                        cut += 1;
                    }
                    i.detail.drain(..cut);
                }
            }
        }),
        Ev::Reasoning { id: item_id, text } => core.edit_turn(id, number, |t| match t.item_mut(&item_id) {
            Some(i) => i.text.push_str(&text),
            None => {
                let mut i = Item::new(Kind::Thinking, text);
                i.id = item_id;
                i.done = false;
                t.items.push(i);
            }
        }),
        Ev::Diff { id: item_id, diff } => core.edit_turn(id, number, |t| {
            if let Some(i) = t.item_mut(&item_id) {
                i.diff = diff;
            }
        }),
        Ev::Delta { id: item_id, text } => core.edit_turn(id, number, |t| match t.item_mut(&item_id) {
            Some(i) => i.text.push_str(&text),
            None => {
                let mut i = Item::new(Kind::Assistant, text);
                i.id = item_id;
                i.done = false;
                t.items.push(i);
            }
        }),
        Ev::Completed { id: item_id, text, detail } => {
            let output = detail.clone().unwrap_or_default();
            let edited = core.edit_turn(id, number, |t| {
                if let Some(i) = t.item_mut(&item_id) {
                    if let Some(x) = text {
                        i.text = x;
                    }
                    if let Some(d) = detail {
                        i.detail = truncate(&d, 8192);
                    }
                    i.done = true;
                }
            });
            core.note_pictures(id, number, &item_id, &output, None);
            edited
        }
        Ev::Compacted => core.edit_turn(id, number, |t| t.compacted(None, None)),
        Ev::Edited(paths) => {
            if !paths.is_empty() {
                core.record_touched(id, number, &paths);
            }
            return;
        }
        Ev::Usage { input, cached, output, context, window } => {
            core.edit_turn(id, number, |t| {
                t.usage.add_cumulative([input, cached, output]);
                if let Some(w) = window.filter(|w| *w > 0) {
                    t.context_window = w;
                }
                if let Some(tokens) = context {
                    t.measure_context(tokens);
                }
            });
            core.warn_context(id, number);
            return;
        }
        Ev::TurnDone { status, error, final_text } => {
            core.edit_turn(id, number, |t| t.usage.turns = t.usage.turns.saturating_add(1));
            let (owner, thread) = (core.clone(), id.to_string());
            let waited_on = (status == "interrupted").then(|| core.lock().thread(id).and_then(unfinished_command)).flatten();
            std::thread::spawn(move || {
                refresh_shells(&owner, &thread);
                if let Some(shell) = shells(&owner, &thread).into_iter().find(|s| s.item_id.is_some() && s.item_id == waited_on) {
                    stop_shell(&owner, &thread, &shell.id);
                }
            });
            let end = match status.as_str() {
                "failed" => TurnEnd::Failed(error.unwrap_or_else(|| "Codex could not finish this turn".into())),
                "interrupted" => TurnEnd::Stopped(final_text),
                _ => TurnEnd::Completed(final_text),
            };
            core.end_turn(id, number, end);
            return;
        }
        Ev::Approval { request, kind, detail } => {
            use crate::gate::{Verdict, judge_command_in};
            // Codex asks only to leave its sandbox; the gate still refuses the catastrophic ones outright.
            let (project, scout, stopping) = {
                let st = core.lock();
                let t = st.thread(id);
                (t.map(|t| thread_dir(&st, t)).unwrap_or_default(), t.is_some_and(|t| t.scout), t.is_none_or(|t| t.status == Status::Stopping))
            };
            let (reach, picks) = (core.reach(id), core.picks(id));
            let foreign = core.runs_foreign_code(id);
            let closed = foreign || core.lock().thread(id).is_some_and(|t| t.walled || t.fixing());
            let bounds = crate::gate::Bounds::new(&project, &reach.open).closed(closed);
            if scout {
                core.log_event("approval", id, json!({"how": "scout"}));
                core.edit_turn(id, number, |t| t.items.push(Item::new(Kind::Notice, "Declined: this worker is read-only")));
                answer(srv, &request, false);
                explain_block(core, id, number, "needs more than this read-only task allows");
                return;
            }
            let fixing = core.lock().thread(id).filter(|t| t.fixing()).map(Thread::summary);
            let mut contained = Verdict::Allow;
            let mut at = project.clone();
            let mut asked = Vec::new();
            let mut whole = None;
            let mut shell = None;
            let mut change = None;
            let shell_asked = matches!(kind, ApprovalKind::Command { .. });
            let (title, detail, verdict, auto_rule) = match kind {
                ApprovalKind::Command { cwd, actions, typed, escalates } => {
                    let cwd = cwd.as_deref().filter(|cwd| !cwd.is_empty());
                    let base = Path::new(&project).join(cwd.unwrap_or(""));
                    at = base.to_string_lossy().into_owned();
                    // Codex asks only to leave its sandbox, so git here would run the repo's hooks unsandboxed.
                    let walled = core.lock().thread(id).is_some_and(|t| t.walled);
                    let escape = |cmd: &str| {
                        let at = base.to_string_lossy();
                        if walled { crate::gate::walled_escape(cmd, &at, bounds) } else { crate::gate::sandbox_escape(cmd, &at, bounds) }
                    };
                    let outside = !base.canonicalize().is_ok_and(|b| Path::new(&project).canonicalize().is_ok_and(|own| b.starts_with(own)));
                    let judge = |cmd: &str| judge_command_in(cmd, bounds, Some(base.as_path())).max(escape(cmd));
                    let verdict = crate::gate::under(&picks, || {
                        let verdict = if detail.trim().is_empty() && actions.iter().all(|a| a.trim().is_empty()) {
                            Verdict::Ask("runs an unspecified command")
                        } else {
                            actions.iter().fold(judge(&detail), |verdict, action| verdict.max(judge(action)))
                        };
                        let verdict = if typed { verdict.max(Verdict::Ask("runs a command leo cannot read")) } else { verdict };
                        if walled && outside { verdict.max(Verdict::Ask("runs outside the sandbox")) } else { verdict }
                    });
                    asked = actions.iter().cloned().chain([detail.clone()]).collect();
                    if let Some(t) = &fixing {
                        contained = crate::gate::fix_guard(t, "Bash", &json!({"dangerouslyDisableSandbox": true}), &project);
                    }
                    if !typed && !escalates && !detail.trim().is_empty() {
                        whole = Some(json!({"command": detail}));
                        shell = Some(crate::state::ShellCommand {
                            provider: Provider::Codex, command: detail.clone(), cwd: base.to_string_lossy().into_owned(), outside_sandbox: true,
                        });
                    }
                    let detail = if detail.is_empty() { actions.join("\n") } else { detail };
                    let mut detail = truncate(&detail, 8192);
                    if let Some(cwd) = cwd.filter(|cwd| *cwd != project) {
                        detail.push_str(&format!("\nWorking directory: {}", truncate(cwd, 1024)));
                    }
                    ("Run a command", detail, verdict, "gate allow")
                }
                ApprovalKind::FileChange { item, root } => {
                    let edit = srv.turns.lock().unwrap().values().find(|t| t.leo_id == id && t.number == number).and_then(|t| t.asked.get(&item).cloned());
                    change = Some((edit.unwrap_or_default(), detail.clone(), root.clone()));
                    let files = srv.turns.lock().unwrap().values().find(|t| t.leo_id == id && t.number == number).and_then(|t| t.files.get(&item).cloned());
                    let verdict = crate::gate::under(&picks, || file_verdict(files.as_deref(), root.is_some(), bounds));
                    if let Some(t) = &fixing {
                        let edited = |path: &String| crate::gate::fix_guard(t, "Edit", &json!({"file_path": path}), &project);
                        contained = files.iter().flatten().map(edited).fold(contained, Verdict::max);
                        if verdict != Verdict::Allow {
                            contained = contained.max(crate::gate::fix_guard(t, "", &Value::Null, &project));
                        }
                    }
                    let detail = files.into_iter().flatten().chain((!detail.is_empty()).then_some(detail)).collect::<Vec<_>>().join("\n");
                    ("Edit files", truncate(&detail, 8192), verdict, "file edit")
                }
            };
            let free = core.runs_free(id);
            let foreign = shell_asked && foreign;
            let verdict = asked.iter().fold(crate::gate::settle(verdict, free), |verdict, cmd| verdict.max(crate::gate::foreign_guard(foreign, free, cmd, &project)));
            let inputs: Vec<Value> = asked.iter().filter(|cmd| !cmd.trim().is_empty()).map(|cmd| json!({"command": cmd})).collect();
            let verdict = core.decide(id, verdict, free, "Bash", &inputs, &at);
            let verdict = verdict.max(core.lock().thread(id).map_or(Verdict::Allow, |t| crate::gate::publish_guard(t, "Bash", &asked.join("\n")))).max(contained);
            if verdict == Verdict::Allow {
                core.log_event("approval", id, json!({"how": "auto", "rule": auto_rule}));
                answer(srv, &request, !stopping);
                return;
            }
            if let Verdict::Block(why) = verdict {
                core.log_event("approval", id, json!({"how": "block", "rule": why}));
                core.edit_turn(id, number, |t| t.items.push(Item::new(Kind::Notice, format!("Blocked a command that {why}"))));
                answer(srv, &request, false);
                explain_block(core, id, number, why);
                return;
            }
            let told = !foreign && matches!(verdict, Verdict::Ask(why) if whole.as_ref().is_some_and(|input| srv.cleared(id, number, ("Bash", input), &at, why)))
                && core.lock().thread(id).is_some_and(Thread::can_remember_command);
            if told && !stopping || shell.as_ref().is_some_and(|cmd| core.lock().thread(id).is_some_and(|t| t.active_turn(number) && t.status != Status::Stopping && t.command_allowed(cmd))) {
                core.log_event("approval", id, json!({"how": "auto", "rule": "allowed here"}));
                answer(srv, &request, true);
                return;
            }
            let Verdict::Ask(why) = verdict else { return };
            let diff = change.map_or_else(String::new, |(edit, said, folder)| edit.because(why, &said, folder.as_deref()).saved());
            let mut presented = false;
            core.edit_turn(id, number, |t| {
                if t.status == Status::Stopping {
                    return;
                }
                let mut i = Item::new(Kind::Approval { request: request.clone(), answer: None }, title);
                if let Some(cmd) = shell.filter(|_| t.can_remember_command()) {
                    t.context.pending_commands.insert(i.id.clone(), cmd);
                }
                (i.detail, i.diff) = (detail, diff);
                i.approval_generation = Some(srv.generation);
                t.items.push(i);
                t.status = Status::WaitingApproval;
                presented = true;
            });
            if !presented {
                answer(srv, &request, false);
            }
            return;
        }
        Ev::ToolCall { request, name, detail } => {
            let free = core.runs_free(id);
            let input: Value = detail.split_once('\n').and_then(|(_, input)| serde_json::from_str(input).ok()).unwrap_or_default();
            let picks = core.picks(id);
            let (settled, guards, stopping, cwd) = {
                let st = core.lock();
                let t = st.thread(id);
                let settled = t.map_or(crate::gate::Verdict::Allow, |t| crate::gate::settle(crate::gate::under(&picks, || crate::gate::judge_for(t, &name, &Value::Null, "")), free));
                let guards = t.map_or(crate::gate::Verdict::Allow, |t| crate::gate::publish_guard(t, &name, "").max(crate::gate::fix_guard(t, &name, &Value::Null, "")));
                (settled, guards, t.is_none_or(|t| t.status == Status::Stopping), t.map(|t| thread_dir(&st, t)).unwrap_or_default())
            };
            let verdict = match core.decide(id, settled, free, &name, std::slice::from_ref(&input), &cwd).max(guards) {
                crate::gate::Verdict::Ask(why) if srv.cleared(id, number, (&name, &input), &cwd, why) && core.lock().thread(id).is_some_and(Thread::can_remember_command) => crate::gate::Verdict::Allow,
                verdict => verdict,
            };
            match verdict {
                crate::gate::Verdict::Allow => {
                    answer(srv, &request, !stopping);
                }
                crate::gate::Verdict::Block(why) => {
                    core.edit_turn(id, number, |t| t.items.push(Item::new(Kind::Notice, format!("Blocked a tool that {why}"))));
                    answer(srv, &request, false);
                    explain_block(core, id, number, why);
                }
                crate::gate::Verdict::Ask(_) => {
                    let mut presented = false;
                    core.edit_turn(id, number, |t| {
                        if t.status == Status::Stopping {
                            return;
                        }
                        let mut i = Item::new(Kind::Approval { request: request.clone(), answer: None }, "Use an outside tool");
                        i.detail = truncate(&detail, 8192);
                        i.approval_generation = Some(srv.generation);
                        t.items.push(i);
                        t.status = Status::WaitingApproval;
                        presented = true;
                    });
                    if !presented {
                        answer(srv, &request, false);
                    }
                }
            }
            return;
        }
        Ev::Unsupported { request } => {
            let _ = srv.write(&json!({"id": request, "error": {"code": -32601, "message": "unsupported by leo"}}));
            return;
        }
        Ev::Question { request, asked } => {
            let mut presented = false;
            if !asked.is_empty() && !core.lock().may_ask(id) {
                let nobody = vec![crate::claude::NOBODY.to_string()];
                let _ = srv.write(&json!({"id": request, "result": question_response(&asked, &vec![nobody; asked.len()])}));
                return;
            }
            if !asked.is_empty() {
                core.edit_turn(id, number, |t| {
                    if t.status == Status::Stopping {
                        return;
                    }
                    let mut i = Item::new(Kind::Approval { request: request.to_string(), answer: None }, QUESTION);
                    i.detail = serde_json::to_string(&asked).unwrap_or_default();
                    i.approval_generation = Some(srv.generation);
                    t.items.push(i);
                    t.status = Status::WaitingApproval;
                    presented = true;
                });
            }
            if !presented {
                let _ = srv.write(&json!({"id": request, "error": {"code": -32601, "message": "unsupported by leo"}}));
            }
            return;
        }
        Ev::Error(msg) => core.edit_turn(id, number, |t| t.items.push(Item::new(Kind::Notice, msg))),
        Ev::Retry(msg) => core.retry_notice(id, number, "Codex is retrying: ", &msg),
        Ev::Plan(steps) => core.apply_plan(id, number, |plan| *plan = steps),
        Ev::Helpers(seen) => return core.see_helpers(id, seen),
        Ev::Resolved(req) => core.edit_turn(id, number, |t| {
            let start = t.items.iter().rposition(|i| i.kind == Kind::User).map_or(0, |n| n + 1);
            for i in &mut t.items[start..] {
                if let Kind::Approval { request, answer: answer @ None } = &mut i.kind
                    && request.trim_start_matches(TOOL_CALL) == req
                    && i.approval_generation == Some(srv.generation)
                {
                    *answer = Some(false);
                    i.diff.clear();
                }
            }
            if !t.items.iter().any(|i| matches!(i.kind, Kind::Approval { answer: None, .. })) && t.status == Status::WaitingApproval {
                t.status = Status::Running;
            }
        }),
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use crate::core::tests::{TestDir, thread};
    use std::io::{PipeReader, Read};

    #[test]
    fn turn_input_has_text_skill_and_local_images_and_mentions_become_a_line() {
        let dir = TestDir::new();
        let file = dir.file("note.txt", b"x");
        let root = std::path::Path::new(&file).parent().unwrap().to_string_lossy().into_owned();
        let skill = json!({"type": "skill", "name": "x", "path": "/s/x/SKILL.md"});
        assert_eq!(
            turn_input("hi", Some(skill.clone()), &["/a/b.png".into()]),
            json!([{"type": "text", "text": "hi"}, skill, {"type": "localImage", "path": "/a/b.png"}])
        );
        assert_eq!(turn_input("", None, &["/a/b.png".into()]), json!([{"type": "localImage", "path": "/a/b.png"}]));
        assert_eq!(mentioned_files("read @note.txt, and @note.txt. also @gone.rs", &root), Some(format!("Files the user referenced: {file}")));
        assert_eq!(mentioned_files(&format!("see @{file}."), "/nowhere"), Some(format!("Files the user referenced: {file}")));
        let spaced_dir = dir.0.join("Application Support").join("leo-code");
        std::fs::create_dir_all(&spaced_dir).unwrap();
        let spaced_file = spaced_dir.join("notes.md");
        std::fs::write(&spaced_file, b"hi").unwrap();
        let quoted = format!("check @{}, and again @{}", serde_json::Value::String(spaced_file.to_string_lossy().into_owned()), serde_json::Value::String(spaced_file.to_string_lossy().into_owned()));
        assert_eq!(mentioned_files(&quoted, "/nowhere"), Some(format!("Files the user referenced: {}", spaced_file.display())));
        assert_eq!(mentioned_files("mail me@home.com", &root), None);
        assert_eq!(mentioned_files("octopus says:\n> See @note.txt", &root), None);
        let listed = json!({"data": [{"cwd": "/p", "errors": [], "skills": [
            {"name": "off", "enabled": false, "path": "/s/off/SKILL.md"}, {"name": "x", "enabled": true, "path": "/s/x/SKILL.md"}]}]});
        assert_eq!(skill_item("/x do it", &listed), Some(skill));
        assert_eq!((skill_item("/off", &listed), skill_item("/y", &listed), skill_item("x", &listed)), (None, None, None));
    }

    #[test]
    fn codex_skill_menu_keeps_enabled_synced_and_namespaced_skills() {
        let listed = json!({"data": [{"skills": [
            {"name": "technical-workflow", "path": "/.agents/skills/synced/group/technical-workflow/SKILL.md", "enabled": true},
            {"name": "anthropic-skills:deep-research", "path": "/plugins/deep-research/SKILL.md", "description": "Research", "enabled": true},
            {"name": "disabled", "path": "/disabled/SKILL.md", "enabled": false}
        ]}]});
        let menu = skill_menu(&listed).unwrap();
        assert_eq!(menu.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["technical-workflow", "anthropic-skills:deep-research"]);
        assert_eq!(menu[1].description, "Research");
        assert_eq!(skill_item("/anthropic-skills:deep-research", &listed).unwrap()["path"], "/plugins/deep-research/SKILL.md");
    }

    #[test]
    fn trusts_only_the_registered_leo_shell_hook() {
        let command = "'/My Apps/Leo Code' --leo-hook codex";
        let key = "/<session-flags>/config.toml:pre_tool_use:0:0";
        let mut hook = json!({
            "key": key, "source": "sessionFlags", "eventName": "preToolUse", "handlerType": "command",
            "command": command, "matcher": HOOKED, "timeoutSec": HOOK_SECONDS, "async": false, "enabled": true,
            "currentHash": "sha256:leo",
        });
        let list = |hook: &Value| json!({"data": [{"hooks": [hook]}]});
        let config = trusted_shell_hook(&list(&hook), command).unwrap();
        assert_eq!(config["state"], json!({(key): {"trusted_hash": "sha256:leo"}}));
        assert_eq!(config["PreToolUse"][0]["hooks"][0]["command"], command);
        assert!(trusted_shell_hook(&list(&hook), "another command").is_none());
        hook["source"] = json!("project");
        assert!(trusted_shell_hook(&list(&hook), command).is_none());
    }

    #[test]
    fn background_terminals_list_is_read_from_the_protocol_result() {
        let result = json!({"data": [
            {"command": "npm run dev", "cwd": "/w", "itemId": "i1", "processId": "41540", "osPid": 41540},
            {"command": "no process id", "cwd": "/w", "itemId": "i2"}
        ], "nextCursor": null});
        let listed = parse_shells(&result);
        assert_eq!(listed, [crate::claude::BgTask {
            id: "41540".into(),
            label: "npm run dev".into(),
            can_stop: true,
            item_id: Some("i1".into()),
        }]);
        assert!(parse_shells(&json!({})).is_empty());
    }

    pub(super) fn fake_server() -> (Arc<Server>, PipeReader) {
        let (reader, writer) = std::io::pipe().unwrap();
        let srv = Arc::new(Server {
            stdin: Mutex::new(ChildStdin::from(std::os::fd::OwnedFd::from(writer))),
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
            next: AtomicU64::new(10),
            pending: Mutex::new(HashMap::new()),
            turns: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            loaded: Mutex::new(HashMap::new()),
            restored_usage: Default::default(),
        tool_starts: Default::default(),
            early_notices: Default::default(),
            told: Default::default(),
            read_only_web: OnceLock::from(true),
            shell_hook: OnceLock::new(),
            models: OnceLock::new(),
            pid: 0,
            last_used: Mutex::new(std::time::Instant::now()),
            compacting: Mutex::new(HashMap::new()),
            shells: Mutex::new(HashMap::new()),
            held: Default::default(),
        });
        (srv, reader)
    }

    pub(super) fn active(srv: &Server, session: &str, id: &str, number: u64, request: u64) {
        srv.turns.lock().unwrap().insert(session.into(), ActiveTurn { leo_id: id.into(), number, request, ..ActiveTurn::default() });
    }

    #[test]
    fn a_first_message_waits_for_the_tools_codex_is_starting() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        core.edit(&id, |t| (t.turn, t.status) = (1, Status::Running));
        let told = |status: &str| dispatch(&core, &srv, &json!({"method": "mcpServer/startupStatus/updated", "params": {"threadId": "s", "name": "pantry", "status": status}}));
        let names = ["pantry".to_string()];
        let waited = |notice: u64| {
            let began = std::time::Instant::now();
            await_tools(&core, &srv, &id, 1, "s", &names, Duration::from_millis(notice));
            began.elapsed()
        };
        assert!(waited(200) >= Duration::from_millis(200), "the notice may still be on its way");
        told("starting");
        std::thread::scope(|scope| {
            let wait = scope.spawn(|| waited(0));
            std::thread::sleep(Duration::from_millis(300));
            told("ready");
            assert!(wait.join().unwrap() >= Duration::from_millis(300));
        });
        assert!(waited(5_000) < Duration::from_secs(1));
        told("starting");
        told("failed");
        assert!(waited(5_000) < Duration::from_secs(1));
        told("starting");
        core.edit(&id, |t| t.status = Status::Stopping);
        assert!(waited(5_000) < Duration::from_secs(1), "a stop ends the wait");
    }

    #[test]
    fn lifting_a_fix_ends_its_background_terminals() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&id));
        core.edit(&worker, |t| (t.session, t.harness.pull.fixing) = (Some("fix-session".into()), Some(Default::default())));
        let (srv, mut reader) = fake_server();
        *core.codex.lock().unwrap() = Some(srv.clone());
        core.lift_workers(&id);
        core.end_fix_shells();
        core.codex.lock().unwrap().take();
        drop(srv);
        let mut written = String::new();
        reader.read_to_string(&mut written).unwrap();
        assert!(written.contains("thread/backgroundTerminals/clean") && written.contains("fix-session"), "{written}");
    }

    #[test]
    fn loaded_worker_reuses_server_without_setup_requests() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, mut reader) = fake_server();
        srv.models.get_or_init(HashMap::new);
        srv.loaded.lock().unwrap().insert("warm".into(), Default::default());
        *core.codex.lock().unwrap() = Some(srv.clone());
        core.edit(&id, |t| {
            t.parent = Some("lead".into());
            t.session = Some("warm".into());
            t.turn = 2;
            t.status = Status::Running;
            t.usage.seen = [10, 4, 2];
        });
        assert!(open(&core, &id, 1).unwrap().is_none());
        let (reused, _, session, _) = open(&core, &id, 2).unwrap().unwrap();
        assert!(Arc::ptr_eq(&reused, &srv));
        assert_eq!(session, "warm");
        assert_eq!(core.lock().thread(&id).unwrap().usage.seen, [10, 4, 2]);
        core.codex.lock().unwrap().take();
        drop((reused, srv));
        let mut written = String::new();
        reader.read_to_string(&mut written).unwrap();
        assert!(written.is_empty());
    }

    #[test]
    fn a_tool_from_settings_joins_codex_unless_codex_has_its_own() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let tool = |name: &str| crate::tools::Tool { id: name.into(), name: name.into(), url: "https://example.com/mcp".into(), on: true, ..Default::default() };
        core.update(|st| st.settings.tools = vec![tool("Linear"), tool("Notes")]);
        let (srv, reader) = fake_server();
        srv.models.get_or_init(HashMap::new);
        *core.codex.lock().unwrap() = Some(srv.clone());
        core.edit(&id, |t| (t.turn, t.status) = (1, Status::Running));
        let (weak, replies) = (Arc::downgrade(&srv), core.clone());
        let server = std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let start = request["method"] == "thread/start";
                let result = if start { json!({"thread": {"id": "new"}}) } else { json!({"config": {"mcp_servers": {"linear": {}}}}) };
                dispatch(&replies, &weak.upgrade().unwrap(), &json!({"id": request["id"], "result": result}));
                if start {
                    return request["params"]["config"]["mcp_servers"].clone();
                }
            }
            Value::Null
        });
        assert_eq!(open(&core, &id, 1).unwrap().unwrap().2, "new");
        let sent = server.join().unwrap();
        assert!(sent["linear"].is_null() && sent["notes"]["url"] == "https://example.com/mcp", "{sent}");
        core.codex.lock().unwrap().take();
    }

    #[test]
    fn only_an_ordinary_thread_gets_the_package_caches_and_the_web() {
        for (walled, scout, fixing) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true)] {
            let dir = TestDir::new();
            let (core, id) = thread(&dir);
            let (srv, reader) = fake_server();
            srv.models.get_or_init(HashMap::new);
            *core.codex.lock().unwrap() = Some(srv.clone());
            core.edit(&id, |t| {
                (t.turn, t.status, t.walled, t.scout) = (1, Status::Running, walled, scout);
                t.harness.pull.fixing = fixing.then(Default::default);
            });
            let (weak, replies) = (Arc::downgrade(&srv), core.clone());
            let server = std::thread::spawn(move || {
                for line in BufReader::new(reader).lines() {
                    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    dispatch(&replies, &weak.upgrade().unwrap(), &json!({"id": request["id"], "result": {"thread": {"id": "new"}, "config": {}}}));
                    if request["method"] == "thread/start" {
                        let config = &request["params"]["config"];
                        let leo = &config["permissions"]["leo"];
                        return (leo["filesystem"]["~/.cache/uv"] == "write", leo["network"]["enabled"] == true && leo["network"]["domains"]["*"] == "allow", config["web_search"] == "live");
                    }
                }
                (false, false, false)
            });
            open(&core, &id, 1).unwrap().unwrap();
            let ordinary = !walled && !scout && !fixing;
            assert_eq!(server.join().unwrap(), (ordinary, ordinary, !walled && !fixing), "{walled} {scout} {fixing}");
            core.codex.lock().unwrap().take();
        }
    }

    #[test]
    fn a_message_is_sent_with_the_speed_that_was_picked() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, reader) = fake_server();
        srv.models.get_or_init(HashMap::new);
        *core.codex.lock().unwrap() = Some(srv.clone());
        let listed = json!({"data": [{"id": "fast-one", "supportedReasoningEfforts": [{"reasoningEffort": "high"}], "serviceTiers": [{"id": "priority", "name": "Fast"}]}]});
        core.update(|st| st.offers = model_offers(&listed).into_iter().collect());
        core.edit(&id, |t| {
            (t.turn, t.status, t.model, t.effort) = (1, Status::Running, "fast-one".into(), Some("ultra".into()));
            t.options.insert(options::SPEED.into(), "priority".into());
        });
        let (weak, replies) = (Arc::downgrade(&srv), core.clone());
        let server = std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                if request["method"] == "turn/start" {
                    dispatch(&replies, &weak.upgrade().unwrap(), &json!({"id": request["id"], "result": {"turn": {"id": "one"}}}));
                    return json!([request["params"]["serviceTier"], request["params"]["effort"]]);
                }
                dispatch(&replies, &weak.upgrade().unwrap(), &json!({"id": request["id"], "result": {"thread": {"id": "new"}, "config": {}}}));
            }
            Value::Null
        });
        send(&core, &id, 1, "hi", &[]).unwrap();
        assert_eq!(server.join().unwrap(), json!(["priority", "high"]), "a level the model never listed is not sent");
        core.codex.lock().unwrap().take();
    }

    #[test]
    fn turn_start_rechecks_local_turn_before_writing() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, mut reader) = fake_server();
        core.edit(&id, |t| {
            t.turn = 2;
            t.status = Status::Stopping;
        });
        submit_turn(&core, &srv, &id, 2, "session", json!({})).unwrap();
        core.edit(&id, |t| t.status = Status::Running);
        submit_turn(&core, &srv, &id, 1, "session", json!({})).unwrap();
        assert!(srv.turns.lock().unwrap().is_empty());
        drop(srv);
        let mut written = String::new();
        reader.read_to_string(&mut written).unwrap();
        assert!(written.is_empty());
    }

    #[test]
    fn stop_deadline_retires_only_the_generation_hosting_the_turn() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let sibling = core.new_thread(&project, Provider::Codex, "default", None);
        let (srv, _reader) = fake_server();
        *core.codex.lock().unwrap() = Some(srv.clone());
        core.edit(&id, |t| {
            t.turn = 2;
            t.status = Status::Stopping;
        });
        core.edit(&sibling, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        active(&srv, "target", &id, 2, 1);
        active(&srv, "sibling", &sibling, 1, 2);

        core.expire_stop(&id, Provider::Codex, 1);
        assert!(!srv.closed.load(Ordering::Relaxed));
        core.expire_stop(&id, Provider::Codex, 2);
        assert!(srv.closed.load(Ordering::Relaxed));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Stopping);
        server_exited(&core, &srv, &Mutex::new(String::new()));
        assert!(core.codex.lock().unwrap().is_none());
        let st = core.lock();
        assert_eq!(st.thread(&id).unwrap().status, Status::Idle);
        assert_eq!(st.thread(&sibling).unwrap().status, Status::Failed);
    }

    #[test]
    fn late_start_reply_writes_interrupt_recorded_without_remote_id() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, mut reader) = fake_server();
        core.edit(&id, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        active(&srv, "session", &id, 1, 3);
        interrupt_turn(&srv, &id, 1, true);
        assert!(srv.turns.lock().unwrap()["session"].interrupt_requested);
        dispatch(&core, &srv, &json!({"id": 3, "result": {"turn": {"id": "late"}}}));
        assert_eq!(srv.turns.lock().unwrap()["session"].interrupted_id.as_deref(), Some("late"));
        drop(srv);
        let mut written = String::new();
        reader.read_to_string(&mut written).unwrap();
        let request: Value = serde_json::from_str(&written).unwrap();
        assert_eq!(request["method"], "turn/interrupt");
        assert_eq!(request["params"], json!({"threadId": "session", "turnId": "late"}));
    }

    #[test]
    fn a_turn_codex_starts_on_its_own_is_shown_and_finished() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        core.edit(&id, |t| (t.provider, t.turn, t.status, t.session) = (Provider::Codex, 1, Status::Idle, Some("session".into())));
        let notify = |method, thread| json!({"method": method, "params": {"threadId": thread, "turn": {"id": "own", "status": "completed"}}});
        dispatch(&core, &srv, &notify("turn/started", "stranger"));
        assert_eq!(core.lock().thread(&id).unwrap().turn, 1);
        dispatch(&core, &srv, &notify("turn/started", "session"));
        for method in ["item/started", "item/completed"] {
            dispatch(&core, &srv, &json!({"method": method, "params": {"threadId": "session", "turnId": "own", "item": {"id": "m", "type": "agentMessage", "text": "harbor"}}}));
        }
        dispatch(&core, &srv, &notify("turn/completed", "session"));
        assert!(core.wait_until(Duration::from_secs(5), |st| st.thread(&id).is_some_and(|t| t.turn == 2 && !t.busy())));
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.items.iter().any(|i| i.kind == Kind::Assistant && i.text == "harbor"));
        assert_eq!(t.status, Status::Idle);
    }

    #[test]
    fn missing_start_reply_recovers_buffered_announced_completion() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        core.edit(&id, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        active(&srv, "session", &id, 1, 3);
        let notify = |method, remote| json!({"method": method, "params": {"threadId": "session", "turn": {"id": remote}}});
        dispatch(&core, &srv, &notify("turn/started", "current"));
        dispatch(&core, &srv, &notify("turn/completed", "old"));
        dispatch(&core, &srv, &notify("turn/completed", "current"));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Running);
        recover_start(&core, &srv, "session", 3, Duration::ZERO);
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Idle);
        assert!(srv.turns.lock().unwrap().is_empty());
        assert!(!srv.closed.load(Ordering::Relaxed));
    }

    #[test]
    fn uncorrelated_start_retires_its_server_after_the_recovery_deadline() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        core.edit(&id, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        active(&srv, "session", &id, 1, 3);
        dispatch(&core, &srv, &json!({"method": "turn/completed", "params": {"threadId": "session", "turn": {"id": "old"}}}));
        recover_start(&core, &srv, "session", 3, Duration::ZERO);
        assert!(srv.closed.load(Ordering::Relaxed));
        server_exited(&core, &srv, &Mutex::new(String::new()));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Failed);
    }

    #[test]
    fn model_picks_use_first_matching_ids() {
        let picks = model_picks(&json!({"data": [
            {"id": "cheap-terra", "model": "different-slug"},
            {"id": "cheap-luna"},
            {"id": "mid-sol"},
            {"id": "unrelated"}
        ], "nextCursor": null}));
        assert_eq!(picks.get("small").map(String::as_str), Some("cheap-terra"));
        assert_eq!(picks.get("mid").map(String::as_str), Some("mid-sol"));
        assert_eq!(picks.get("top"), None);
        let picks = model_picks(&json!({"data": [{"id": "top-astra"}]}));
        assert_eq!(picks.get("top").map(String::as_str), Some("top-astra"));
    }

    #[test]
    fn model_list_failure_leaves_default_and_the_next_ensure_retries() {
        let dir = TestDir::new();
        let (core, _) = thread(&dir);
        let (srv, reader) = fake_server();
        *core.codex.lock().unwrap() = Some(srv.clone());
        let weak = Arc::downgrade(&srv);
        std::thread::scope(|scope| {
            let replies = scope.spawn(|| {
                BufReader::new(reader).lines().enumerate().for_each(|(i, line)| {
                    let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    assert_eq!(req["method"], "model/list");
                    let reply = if i == 0 {
                        json!({"id": req["id"], "error": {"message": "try again"}})
                    } else {
                        json!({"id": req["id"], "result": {"data": [
                            {"id": "top-astra", "displayName": "Astra", "supportedReasoningEfforts": [{"reasoningEffort": "low", "description": ""}, {"reasoningEffort": "medium", "description": ""}]},
                            {"id": "old", "hidden": true, "supportedReasoningEfforts": []}
                        ]}})
                    };
                    dispatch(&core, &weak.upgrade().unwrap(), &reply);
                });
            });
            let first = ensure(&core, true).map(|_| codex_model(&core, "top"));
            let second = ensure(&core, true).map(|_| codex_model(&core, "top"));
            core.codex.lock().unwrap().take();
            drop(srv);
            replies.join().unwrap();
            assert_eq!(first.as_deref(), Ok("default"));
            assert_eq!(second.as_deref(), Ok("top-astra"));
            assert_eq!(core.lock().codex_models, [("top-astra".to_string(), "Astra".to_string())]);
            let st = core.lock();
            assert_eq!(st.efforts(Provider::Codex, "top-astra"), ["low", "medium"]);
            assert_eq!((st.fit_effort(Provider::Codex, "top-astra", "ultra").as_str(), st.fit_effort(Provider::Codex, "top-astra", "low").as_str()), ("medium", "low"));
            assert!(st.efforts(Provider::Codex, "old").is_empty(), "a model that lists no levels shows none");
            assert_eq!(st.fit_effort(Provider::Codex, "unlisted", "none"), "high");
        });
    }

    #[test]
    fn the_first_turn_waits_for_the_model_list_to_fit_its_level() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            (t.model, t.effort, t.session) = ("top-astra".into(), Some("ultra".into()), Some("s".into()));
            (t.turn, t.status) = (1, Status::Running);
        });
        let (srv, reader) = fake_server();
        *core.codex.lock().unwrap() = Some(srv.clone());
        let plan = {
            let st = core.lock();
            st.wall_plan(st.thread(&id).unwrap(), core.store.dir())
        };
        let walls = plan.find();
        srv.loaded.lock().unwrap().insert("s".into(), (walls, core.reach(&id), false, crate::tools::given(&core, &id)));
        let weak = Arc::downgrade(&srv);
        std::thread::scope(|scope| {
            let replies = scope.spawn(|| {
                BufReader::new(reader).lines().for_each(|line| {
                    let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    assert_eq!(req["method"], "model/list");
                    let models = json!({"data": [{"id": "top-astra", "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "medium"}]}]});
                    dispatch(&core, &weak.upgrade().unwrap(), &json!({"id": req["id"], "result": models}));
                });
            });
            let opened = open(&core, &id, 1).map(|session| session.unwrap().1.effort);
            core.codex.lock().unwrap().take();
            drop(srv);
            replies.join().unwrap();
            assert_eq!(opened.unwrap().as_deref(), Some("medium"));
        });
    }

    #[test]
    fn an_idle_server_stays_while_a_background_terminal_runs() {
        for running in [true, false] {
            let dir = TestDir::new();
            let (core, _) = thread(&dir);
            let (srv, reader) = fake_server();
            *core.codex.lock().unwrap() = Some(srv.clone());
            srv.loaded.lock().unwrap().insert("s".into(), Default::default());
            let (weak, replies) = (Arc::downgrade(&srv), core.clone());
            let server = std::thread::spawn(move || {
                for line in BufReader::new(reader).lines() {
                    let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                    assert_eq!((request["method"].as_str(), request["params"]["threadId"].as_str()), (Some("thread/backgroundTerminals/list"), Some("s")));
                    let shells = if running { json!([{"processId": "1", "command": "npm run dev"}]) } else { json!([]) };
                    dispatch(&replies, &weak.upgrade().unwrap(), &json!({"id": request["id"], "result": {"data": shells}}));
                }
            });
            assert_eq!(runs_shells(&srv), running);
            if running {
                reap_idle(&core, Duration::ZERO);
                assert!(core.codex.lock().unwrap().is_some() && !srv.closed.load(Ordering::Relaxed));
            }
            core.codex.lock().unwrap().take();
            drop(srv);
            server.join().unwrap();
        }
    }

    #[test]
    fn stopping_a_turn_ends_the_command_it_waited_on_and_leaves_the_dev_server() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, reader) = fake_server();
        *core.codex.lock().unwrap() = Some(srv.clone());
        core.edit(&id, |t| {
            t.session = Some("s".into());
            t.status = Status::Stopping;
            for id in ["dev", "tests"] {
                t.items.push(Item { id: id.into(), done: false, ..Item::new(Kind::Tool, "Bash") });
            }
        });
        let number = core.lock().thread(&id).unwrap().turn;
        let (weak, replies) = (Arc::downgrade(&srv), core.clone());
        let (ended, heard) = mpsc::channel();
        let server = std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let result = match request["method"].as_str().unwrap() {
                    "thread/backgroundTerminals/list" => json!({"data": [
                        {"processId": "1", "command": "npm run dev", "itemId": "dev"},
                        {"processId": "2", "command": "sleep 60", "itemId": "tests"},
                    ]}),
                    "thread/backgroundTerminals/terminate" => {
                        ended.send(request["params"]["processId"].as_str().unwrap().to_string()).unwrap();
                        json!({})
                    }
                    other => panic!("{other}"),
                };
                dispatch(&replies, &weak.upgrade().unwrap(), &json!({"id": request["id"], "result": result}));
            }
        });
        apply(&core, &srv, &id, number, Ev::TurnDone { status: "interrupted".into(), error: None, final_text: None });
        assert_eq!(heard.recv_timeout(Duration::from_secs(5)).unwrap(), "2");
        assert!(heard.recv_timeout(Duration::from_millis(200)).is_err());
        core.codex.lock().unwrap().take();
        drop(srv);
        server.join().unwrap();
    }

    #[test]
    fn dispatch_warns_for_both_rate_windows_and_stores_the_binding_one() {
        let dir = TestDir::new();
        let (core, _) = thread(&dir);
        let (srv, _reader) = fake_server();
        core.update(|st| st.settings.usage_warn = 80);
        let now = crate::core::unix_now();
        let primary = json!({"usedPercent": 90, "windowDurationMins": 300, "resetsAt": now + 3600});
        let secondary = json!({"usedPercent": 97, "windowDurationMins": 10_080, "resetsAt": now + 86_400});
        let notice = |primary: Value, secondary: Value| {
            json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {"primary": primary, "secondary": secondary}}})
        };
        dispatch(&core, &srv, &notice(primary.clone(), secondary));
        assert_eq!(core.lock().codex_limits, Some(Limits { used_percent: 97.0, window_mins: Some(10_080), resets_at: Some(now + 86_400) }));
        assert_eq!(crate::ui::plan_limits(&core.lock(), Provider::Codex).iter().map(|(label, remaining, _)| (label.as_str(), *remaining)).collect::<Vec<_>>(), [("5h", Some(10.0)), ("7d", Some(3.0))]);
        let warnings = core.take_usage_warnings();
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].0.starts_with("Codex plan has 10% left") && warnings[1].0.starts_with("Codex plan has 3% left"));
        dispatch(&core, &srv, &notice(primary, Value::Null));
        assert_eq!(core.lock().codex_limits, Some(Limits { used_percent: 90.0, window_mins: Some(300), resets_at: Some(now + 3600) }));
        assert!(core.take_usage_warnings().is_empty());
    }

    #[test]
    fn parses_captured_stream() {
        let evs: Vec<Ev> = include_str!("../tests/fixtures/codex.jsonl")
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .flat_map(|v| events(&v))
            .collect();
        assert!(evs.iter().any(|e| matches!(e, Ev::Started { kind: Kind::Tool, text, .. } if text == "$ echo leo-fixture > out.txt")));
        assert!(
            evs.iter()
                .any(|e| matches!(e, Ev::Approval { request, detail, .. } if request == "0" && detail == "/bin/zsh -lc 'echo leo-fixture > out.txt'"))
        );
        assert!(evs.iter().any(|e| matches!(e, Ev::Started { kind: Kind::Tool, text, .. } if text == "leo.ping")));
        assert!(evs.iter().any(|e| matches!(e, Ev::Delta { .. })));
        assert!(matches!(evs.last(), Some(Ev::TurnDone { status, final_text: Some(f), .. }) if status == "completed" && f == "banana42"));
    }

    #[test]
    fn a_leo_run_script_stays_in_the_transcript() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        core.edit(&id, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        for (method, result) in [("item/started", Value::Null), ("item/completed", json!({"content": [{"type": "text", "text": "banana42"}]}))] {
            let item = json!({"type": "mcpToolCall", "id": "m1", "server": "leo", "tool": "leo_run", "arguments": {"code": "return leo.map()"}, "result": result});
            for ev in events(&json!({"method": method, "params": {"item": item}})) {
                apply(&core, &srv, &id, 1, ev);
            }
            let detail = core.lock().thread(&id).unwrap().items.last().unwrap().detail.clone();
            assert!(detail.starts_with('{') && detail.contains("return leo.map()"), "{method}: {detail}");
            assert_eq!(detail.contains("banana42"), method == "item/completed");
        }
    }

    #[test]
    fn mcp_tool_call_budgets_arguments_and_omits_absent_input() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        core.edit(&id, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        let run = |v: Value| {
            for ev in events(&v) {
                apply(&core, &srv, &id, 1, ev);
            }
        };
        let big_args = json!({"payload": "x".repeat(9000)});
        let result = json!({"content": [{"type": "text", "text": "result-marker"}]});
        run(json!({"method": "item/started", "params": {"item": {"type": "mcpToolCall", "id": "m2", "server": "leo", "tool": "leo_run", "arguments": big_args}}}));
        run(json!({"method": "item/completed", "params": {"item": {"type": "mcpToolCall", "id": "m2", "server": "leo", "tool": "leo_run", "arguments": big_args, "result": result}}}));
        let detail_of = |item_id: &str| {
            core.lock().thread(&id).unwrap().items.iter().find(|i| i.id == item_id).unwrap().detail.clone()
        };
        let detail = detail_of("m2");
        assert!(detail.len() <= 8192 && detail.contains("result-marker"), "len={} detail_end={}", detail.len(), &detail[detail.len().saturating_sub(80)..]);

        run(json!({"method": "item/started", "params": {"item": {"type": "mcpToolCall", "id": "m3", "server": "leo", "tool": "ping"}}}));
        assert_eq!(detail_of("m3"), "");
        run(json!({"method": "item/completed", "params": {"item": {"type": "mcpToolCall", "id": "m3", "server": "leo", "tool": "ping", "arguments": null, "error": "boom"}}}));
        assert_eq!(detail_of("m3"), "[tool failed]\n\"boom\"");
    }

    #[test]
    fn collaborators_become_sub_agents() {
        let item = |method, status| {
            json!({"method": method, "params": {"threadId": "s", "item": {"type": "collabAgentToolCall", "id": "c1", "tool": "spawnAgent", "status": "completed",
                "prompt": "Check the parser\nthoroughly", "model": "m", "receiverThreadIds": ["a1"], "agentsStates": {"a1": {"status": status, "message": null}}}}})
        };
        let Some(Ev::Helpers(seen)) = events(&item("item/completed", "running")).pop() else { panic!("no sub-agent") };
        assert_eq!((seen[0].0.id.as_str(), seen[0].0.model.as_str(), seen[0].1), ("a1", "m", Some(HelperStatus::Running)));
        let Some(Ev::Helpers(seen)) = events(&item("item/started", "errored")).pop() else { panic!("no sub-agent") };
        assert_eq!(seen[0].1, Some(HelperStatus::Failed));
        let activity = json!({"method": "item/completed", "params": {"item": {"type": "subAgentActivity", "id": "x", "kind": "completed", "agentThreadId": "a1", "agentPath": "root/checker"}}});
        let Some(Ev::Helpers(seen)) = events(&activity).pop() else { panic!("no sub-agent") };
        assert_eq!((seen[0].0.name.as_str(), seen[0].1), ("root/checker", Some(HelperStatus::Done)));
    }

    #[test]
    fn reasoning_summary_becomes_a_thinking_item() {
        let done = |summary: Value| json!({"method": "item/completed", "params": {"item": {"type": "reasoning", "id": "r1", "summary": summary, "content": []}}});
        assert_eq!(
            events(&done(json!(["Plan the edit.", "Then run tests."]))),
            vec![
                Ev::Started { id: "r1".into(), kind: Kind::Thinking, text: "Plan the edit.\n\nThen run tests.".into() },
                Ev::Completed { id: "r1".into(), text: None, detail: None },
            ]
        );
        assert!(events(&done(json!([]))).is_empty());
    }

    #[test]
    fn stale_events_cannot_route_to_the_current_turn() {
        let fixture: Vec<Value> =
            include_str!("../tests/fixtures/codex.jsonl").lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        let delta = fixture.iter().find(|v| v["method"] == "item/agentMessage/delta").unwrap();
        let done = fixture.iter().find(|v| v["method"] == "turn/completed").unwrap();
        let session = delta["params"]["threadId"].as_str().unwrap();
        let mut turns =
            HashMap::from([(session.to_string(), ActiveTurn { leo_id: "leo".into(), number: 2, request: 4, ..ActiveTurn::default() })]);
        assert_eq!(route_turn(&mut turns, delta), Some(("leo".into(), 2, false)));
        assert_eq!(route_turn(&mut turns, done), Some(("leo".into(), 2, false)));
        let turn = turns.get_mut(session).unwrap();
        turn.remote_id = Some("new".into());
        let early = std::mem::take(&mut turn.early);
        for event in &early {
            assert_eq!(route_turn(&mut turns, event), None);
        }
        assert_eq!(route_turn(&mut turns, delta), None);
        assert_eq!(route_turn(&mut turns, done), None);
        let mut done = (*done).clone();
        done["params"]["turn"]["id"] = json!("new");
        assert_eq!(route_turn(&mut turns, &done), Some(("leo".into(), 2, true)));
        assert!(turns.is_empty());
    }

    #[test]
    fn retry_resolved_and_resume_errors() {
        let retry = json!({"method": "error", "params": {"threadId": "c", "willRetry": true, "error": {"message": "stream dropped"}}});
        assert_eq!(events(&retry), vec![Ev::Retry("stream dropped".into())]);
        let fatal = json!({"method": "error", "params": {"threadId": "c", "willRetry": false, "error": {"message": "dead"}}});
        let dropped = json!({"message": "stream ended", "codexErrorInfo": {"responseStreamDisconnected": {"httpStatusCode": null}}});
        assert_eq!(turn_error(&dropped).as_deref(), Some("stream ended (connection failed)"));
        assert!(crate::core::transient(&turn_error(&dropped).unwrap(), None));
        let limit = json!({"message": "You've hit your usage limit", "codexErrorInfo": "usageLimitExceeded"});
        assert_eq!(turn_error(&limit).as_deref(), Some("You've hit your usage limit"));
        let refused = turn_error(&json!({"message": "Your session has ended", "codexErrorInfo": "unauthorized"})).unwrap();
        assert!(crate::core::signed_out(&refused) && !crate::core::transient(&refused, None), "{refused}");
        assert_eq!(turn_error(&json!(null)), None);
        assert_eq!(events(&fatal), vec![Ev::Error("dead".into())]);
        let resolved = json!({"method": "serverRequest/resolved", "params": {"threadId": "c", "requestId": 7}});
        assert_eq!(events(&resolved), vec![Ev::Resolved("7".into())]);
        let plan = json!({"method": "turn/plan/updated", "params": {"threadId": "c", "turnId": "r", "explanation": "First look", "plan": [
            {"step": "Inspect the parser", "status": "completed"}, {"step": "Patch it", "status": "inProgress"}, {"step": "Test", "status": "pending"}
        ]}});
        let step = |text: &str, status| Step { text: text.into(), status };
        assert_eq!(
            events(&plan),
            vec![Ev::Plan(vec![step("Inspect the parser", StepStatus::Done), step("Patch it", StepStatus::Active), step("Test", StepStatus::Pending)])]
        );
        assert!(thread_missing("Thread not found: abc") && thread_missing("No such thread") && thread_missing("no rollout found for thread id 01a2"));
        assert!(!thread_missing(&format!("{TIMED_OUT}thread/resume")));
    }

    #[test]
    fn dispatch_updates_total_usage_and_context_window() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        bound_turn(&core, &srv, &id);
        let v = json!({
            "method": "thread/tokenUsage/updated",
            "params": {"threadId": "s", "turnId": "r", "tokenUsage": {
                "total": {"totalTokens": 150, "inputTokens": 120, "cachedInputTokens": 20, "outputTokens": 30},
                "last": {"totalTokens": 33, "inputTokens": 30, "cachedInputTokens": 10, "outputTokens": 3},
                "modelContextWindow": 128_000,
            }},
        });
        dispatch(&core, &srv, &v);
        dispatch(&core, &srv, &v);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!((t.usage.input, t.usage.cached, t.usage.output), (100, 20, 30));
        assert_eq!((t.context_tokens, t.context_window), (33, 128_000));
    }

    #[test]
    fn a_compaction_codex_starts_itself_shows_the_size_before_and_after() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        bound_turn(&core, &srv, &id);
        let used = |tokens: u64| {
            json!({"method": "thread/tokenUsage/updated", "params": {"threadId": "s", "turnId": "r", "tokenUsage": {
                "total": {"totalTokens": tokens, "inputTokens": tokens, "cachedInputTokens": 0, "outputTokens": 0},
                "last": {"totalTokens": tokens, "inputTokens": tokens, "cachedInputTokens": 0, "outputTokens": 0},
                "modelContextWindow": 400_000,
            }}})
        };
        let notices = |core: &Core| {
            let st = core.lock();
            st.thread(&id).unwrap().items.iter().filter(|i| i.kind == Kind::Notice).map(|i| i.text.clone()).collect::<Vec<_>>()
        };
        dispatch(&core, &srv, &used(377_000));
        dispatch(&core, &srv, &json!({"method": "item/completed", "params": {"threadId": "s", "turnId": "r", "item": {"type": "contextCompaction", "id": "c"}}}));
        assert_eq!(notices(&core), ["Context compacted"]);
        dispatch(&core, &srv, &used(99_000));
        dispatch(&core, &srv, &used(120_000));
        assert_eq!(notices(&core), ["Context compacted 377K \u{2192} 99K tokens"]);
    }

    #[test]
    fn server_names_come_from_the_effective_project_config() {
        let dir = TestDir::new();
        let (core, _) = thread(&dir);
        let (srv, reader) = fake_server();
        let weak = Arc::downgrade(&srv);
        let mut reader = BufReader::new(reader);
        std::thread::scope(|scope| {
            let names = scope.spawn(move || user_mcp_servers(&srv, "/tmp/project"));
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["method"], "config/read");
            assert_eq!(req["params"]["cwd"], "/tmp/project");
            dispatch(&core, &weak.upgrade().unwrap(), &json!({"id": req["id"], "result": {"config": {"mcp_servers": {"acme.tools": {}, "gmail": {}}}}}));
            let mut names = names.join().unwrap().unwrap();
            names.sort();
            assert_eq!(names, ["acme.tools", "gmail"]);
        });
    }

    #[test]
    fn worker_config_disables_user_servers() {
        let t = Thread {
            served_models: vec![],
            copilot_account: None,
            interactive_turn: None,
            id: "t".into(),
            name: String::new(),
            project: "p".into(),
            parent: Some("x".into()),
            title: String::new(),
            provider: Provider::Codex,
            model: "default".into(),
            effort: None,
            options: Default::default(),
            auto: false,
            cwd: None,
            worktree_pending: false,
            worktree_base: None,
            tier: None,
            status: Status::Idle,
            session: None,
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
        };
        let c = thread_config(&t, None, &["rea".into()]);
        assert_eq!(c["mcp_servers"]["rea"]["enabled"], false);
    }

    fn bound_turn(core: &Arc<Core>, srv: &Server, id: &str) {
        core.edit(id, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        srv.turns.lock().unwrap().insert(
            "s".into(),
            ActiveTurn { leo_id: id.into(), number: 1, request: 1, remote_id: Some("r".into()), ..ActiveTurn::default() },
        );
    }

    fn edit_started(paths: &[&str]) -> Value {
        let changes: Vec<Value> = paths.iter().map(|p| json!({"path": p, "kind": {"type": "update"}})).collect();
        json!({"method": "item/started", "params": {"threadId": "s", "turnId": "r", "item": {"type": "fileChange", "id": "f1", "changes": changes}}})
    }

    fn edit_ask(item: &str, grant_root: Value) -> Value {
        json!({"id": 7, "method": "item/fileChange/requestApproval", "params": {"threadId": "s", "turnId": "r", "itemId": item, "grantRoot": grant_root}})
    }

    /// What dispatching `messages` made leo write back to Codex.
    fn replies(core: &Arc<Core>, srv: Arc<Server>, mut reader: PipeReader, messages: &[Value]) -> String {
        for m in messages {
            dispatch(core, &srv, m);
        }
        drop(srv);
        let mut written = String::new();
        reader.read_to_string(&mut written).unwrap();
        written
    }

    #[test]
    fn remembered_commands_never_override_a_block_or_apply_to_other_requests() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.autonomous = false);
        let (srv, reader) = fake_server();
        bound_turn(&core, &srv, &id);
        *core.codex.lock().unwrap() = Some(srv.clone());
        let request = |n, kind, action| json!({"id": n, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": "s", "turnId": "r", "kind": kind, "command": "git reset --hard", "commandActions": [{"command": action}]
        }});
        dispatch(&core, &srv, &request(1, "command", "git reset --hard"));
        let last = || core.lock().thread(&id).unwrap().items.last().unwrap().id.clone();
        assert!(core.allow_here(&id, &last()));
        dispatch(&core, &srv, &request(2, "command", "git reset --hard"));
        for (n, extra) in [(5, "networkApprovalContext"), (6, "additionalPermissions")] {
            let mut wider = request(n, "command", "git reset --hard");
            wider["params"][extra] = json!({"host": "example.com"});
            dispatch(&core, &srv, &wider);
            assert!(!core.allow_here(&id, &last()), "{extra}");
        }
        dispatch(&core, &srv, &request(3, "command", "rm -rf /"));
        dispatch(&core, &srv, &request(4, "writeStdin", ""));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::WaitingApproval);
        assert!(!core.allow_here(&id, &last()));
        dispatch(&core, &srv, &edit_ask("unknown", Value::Null));
        assert!(!core.allow_here(&id, &last()));
        core.codex.lock().unwrap().take();
        let written = replies(&core, srv, reader, &[]);
        let (steered, replies): (Vec<Value>, Vec<Value>) = written.lines().map(|s| serde_json::from_str(s).unwrap()).partition(|v: &Value| v["method"] == "turn/steer");
        assert!(steered.iter().all(|v| v.to_string().contains("leo blocked this because it deletes files outside the project")));
        assert_eq!(replies, [
            json!({"id": 1, "result": {"decision": "accept"}}),
            json!({"id": 2, "result": {"decision": "accept"}}),
            json!({"id": 3, "result": {"decision": "decline"}}),
        ]);
    }

    #[test]
    fn command_approvals_use_the_raw_command_actions_and_working_directory() {
        use std::os::unix::fs::symlink;
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        // These cases are about the approval card; autonomous mode never shows one.
        core.update(|st| st.settings.autonomous = false);
        let repo = Path::new(&dir.file("marker", b"")).with_file_name("repo");
        std::fs::create_dir(&repo).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(&repo).status().unwrap().success());
        let cwd = repo.to_str().unwrap();
        core.edit(&id, |t| t.cwd = Some(cwd.into()));
        let run = |command: &str, cwd: Option<&str>, action: &str| {
            let (srv, reader) = fake_server();
            core.edit(&id, |t| t.items.clear());
            bound_turn(&core, &srv, &id);
            let request = json!({"id": 8, "method": "item/commandExecution/requestApproval", "params": {
                "threadId": "s", "turnId": "r", "cwd": cwd, "command": command, "commandActions": [{"command": action}]
            }});
            let written = replies(&core, srv, reader, &[request]);
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            let card = t.items.iter().find(|i| matches!(i.kind, Kind::Approval { answer: None, .. })).map(|i| i.detail.clone());
            let blocked = t.items.iter().any(|i| i.kind == Kind::Notice && i.text.starts_with("Blocked a command"));
            (written.trim().to_string(), t.status, card, blocked)
        };
        let git_commit = "git commit -m x";
        let accept = r#"{"id":8,"result":{"decision":"accept"}}"#;
        let decline = r#"{"id":8,"result":{"decision":"decline"}}"#;
        let (written, status, card, blocked) = run(git_commit, Some(cwd), git_commit);
        assert_eq!((written.as_str(), status, card, blocked), (accept, Status::Running, None, false));

        assert_eq!(run(git_commit, None, git_commit).0, accept);
        assert_eq!(run("rm -rf target", Some(cwd), "rm -rf target").1, Status::WaitingApproval);
        assert_eq!(run("", Some(cwd), "ls").1, Status::WaitingApproval);
        core.update(|st| st.settings.autonomous = true);
        assert_eq!(run("rm -rf target", Some(cwd), "rm -rf target").0, accept);
        assert_eq!(run("", Some(cwd), "ls").0, accept);
        core.edit(&id, |t| t.harness.pull.fixing = Some(Default::default()));
        for (command, at) in [(git_commit, cwd), ("gh pr merge 42", cwd), ("git push", cwd), ("npm test", cwd), ("", cwd), (git_commit, "/")] {
            assert_eq!(run(command, Some(at), command).0, decline, "{command} in {at}");
        }
        core.edit(&id, |t| t.harness.pull.fixing = None);
        core.update(|st| st.settings.autonomous = false);
        assert_eq!(run("", Some(cwd), "").1, Status::WaitingApproval);
        for autonomous in [true, false] {
            core.update(|st| st.settings.autonomous = autonomous);
            let (srv, reader) = fake_server();
            core.edit(&id, |t| t.items.clear());
            bound_turn(&core, &srv, &id);
            let typed = json!({"id": 8, "method": "item/commandExecution/requestApproval", "params": {
                "threadId": "s", "turnId": "r", "kind": "writeStdin", "command": "write_stdin --session-id 1 'rm -rf ~/Documents\\n'"
            }});
            let written = replies(&core, srv, reader, &[typed]);
            let status = core.lock().thread(&id).unwrap().status;
            if autonomous {
                assert_eq!((written.trim(), status), (decline, Status::Running));
            } else {
                assert_eq!((written.trim(), status), ("", Status::WaitingApproval));
            }
        }

        let sub = repo.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let other_cwd = sub.to_str().unwrap();
        let reset = "git reset --hard";
        let (written, status, card, _) = run(reset, Some(other_cwd), "git status");
        assert_eq!((written.as_str(), status), ("", Status::WaitingApproval));
        assert_eq!(card.unwrap(), format!("{reset}\nWorking directory: {other_cwd}"));
        assert_eq!(run("ls", Some(cwd), reset).1, Status::WaitingApproval);
        assert_eq!(run("rm -rf ..", Some(other_cwd), "ls").1, Status::WaitingApproval);

        let outside = repo.parent().unwrap();
        symlink(outside, sub.join("alias")).unwrap();
        for (command, cwd, action) in [("sudo ls", cwd, "ls"), ("ls", cwd, "sudo ls"), ("rm -rf alias", other_cwd, "ls"),
            ("rm -rf target", "/usr", "ls")] {
            let (written, status, card, blocked) = run(command, Some(cwd), action);
            assert_eq!((written.as_str(), status, card, blocked), (decline, Status::Running, None, true));
        }

        use std::os::unix::fs::PermissionsExt;
        let hook = repo.join(".git/hooks/pre-commit");
        std::fs::write(&hook, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(run(git_commit, Some(cwd), git_commit).1, Status::WaitingApproval);
    }

    #[test]
    fn user_input_requests_become_a_question_card_answered_by_question_id() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let request = json!({"id": 5, "method": "item/tool/requestUserInput", "params": {"threadId": "s", "turnId": "r", "itemId": "i", "isBlocking": true, "questions": [
            {"id": "db", "header": "DB", "question": "Which db?", "options": [{"label": "sqlite", "description": "embedded"}]},
            {"id": "name", "header": "Name", "question": "Name it", "options": null}]}});
        let asked = vec![
            Question { id: "db".into(), question: "Which db?".into(), options: vec![("sqlite".into(), "embedded".into())], multi: false },
            Question { id: "name".into(), question: "Name it".into(), options: vec![], multi: false },
        ];
        assert_eq!(events(&request), vec![Ev::Question { request: json!(5), asked: asked.clone() }]);
        let answers = [vec!["sqlite".to_string()], vec!["leo".to_string()]];
        assert_eq!(question_response(&asked, &answers), json!({"answers": {"db": {"answers": ["sqlite"]}, "name": {"answers": ["leo"]}}}));
        assert_eq!(question_response(&asked, &[]), json!({"answers": {"db": {"answers": []}, "name": {"answers": []}}}));

        core.update(|st| st.settings.autonomous = true);
        core.edit(&id, |t| t.parent = Some("lead".into()));
        let (srv, reader) = fake_server();
        bound_turn(&core, &srv, &id);
        let written = replies(&core, srv, reader, std::slice::from_ref(&request));
        assert_eq!(written.matches("No one can answer questions here").count(), 2, "{written}");
        assert!(written.contains(r#""id":5"#) && written.contains(r#""db":{"answers""#), "{written}");
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Running);

        core.edit(&id, |t| t.parent = None);
        let (srv, reader) = fake_server();
        bound_turn(&core, &srv, &id);
        let written = replies(&core, srv, reader, &[request]);
        assert_eq!(written, "");
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.status, Status::WaitingApproval);
        let card = t.items.last().unwrap();
        assert!(matches!(&card.kind, Kind::Approval { request, answer: None } if request == "5"));
        assert_eq!(card.questions(), Some(asked));
    }

    #[test]
    fn file_approvals_are_judged_by_path() {
        let home = std::env::var("HOME").unwrap();
        let (inside, rc, git) = ("/tmp/src/a.rs", format!("{home}/.zshrc"), "/tmp/.git/hooks/pre-commit");
        let project = "/tmp";
        let kind = |v| match v {
            crate::gate::Verdict::Allow => "allow",
            crate::gate::Verdict::Ask(_) => "ask",
            crate::gate::Verdict::Block(_) => "block",
        };
        let paths = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(kind(file_verdict(Some(&paths(&[inside])), false, project.into())), "allow");
        assert_eq!(kind(file_verdict(Some(&paths(&[inside, git])), false, project.into())), "ask");
        assert_eq!(kind(file_verdict(Some(&paths(&[inside, &rc])), false, project.into())), "block");
        assert_eq!(kind(file_verdict(None, false, project.into())), "ask");
        assert_eq!(kind(file_verdict(Some(&[]), false, project.into())), "ask");
        assert_eq!(kind(file_verdict(Some(&paths(&[inside])), true, project.into())), "ask");
    }

    #[test]
    fn file_approval_requests_are_answered_from_the_started_item() {
        let home = std::env::var("HOME").unwrap();
        let run = |started: Option<Value>, ask: Value| {
            let dir = TestDir::new();
            let (core, id) = thread(&dir);
            // These cases are about the approval card; autonomous mode never shows one.
            core.update(|st| st.settings.autonomous = false);
            let (srv, reader) = fake_server();
            bound_turn(&core, &srv, &id);
            let sent: Vec<Value> = started.into_iter().chain([ask]).collect();
            let written = replies(&core, srv, reader, &sent);
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            let card = t.items.iter().find(|i| matches!(i.kind, Kind::Approval { .. })).map(|i| i.detail.clone());
            (written, t.status, card)
        };
        let (w, status, _) = run(Some(edit_started(&["/tmp/src/a.rs"])), edit_ask("f1", Value::Null));
        assert_eq!((w.trim(), status), (r#"{"id":7,"result":{"decision":"accept"}}"#, Status::Running));
        let (w, _, _) = run(Some(edit_started(&[&format!("{home}/.zshrc")])), edit_ask("f1", Value::Null));
        assert_eq!(w.trim(), r#"{"id":7,"result":{"decision":"decline"}}"#);
        for (started, ask) in [
            (Some(edit_started(&["/tmp/.git/config"])), edit_ask("f1", Value::Null)),
            (None, edit_ask("f1", Value::Null)),
            (Some(edit_started(&["/tmp/src/a.rs"])), edit_ask("other", Value::Null)),
            (Some(edit_started(&["/tmp/src/a.rs"])), edit_ask("f1", json!("/tmp"))),
        ] {
            let (w, status, _) = run(started, ask);
            assert_eq!((w.as_str(), status), ("", Status::WaitingApproval));
        }
        let mut ask = edit_ask("f1", json!("/tmp"));
        ask["params"]["reason"] = json!("Update both files");
        let (_, _, card) = run(Some(edit_started(&["/tmp/src/a.rs", "/tmp/src/b.rs"])), ask);
        assert_eq!(card.as_deref(), Some("/tmp/src/a.rs\n/tmp/src/b.rs\nUpdate both files"));

        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.autonomous = false);
        let (srv, reader) = fake_server();
        bound_turn(&core, &srv, &id);
        let mut started = edit_started(&["/tmp/.git/config"]);
        started["params"]["item"]["changes"][0]["diff"] = json!("@@ -1 +1 @@\n-old\n+new\n");
        let _ = replies(&core, srv, reader, &[started, edit_ask("f1", json!("/tmp/wide"))]);
        let st = core.lock();
        let asked = st.thread(&id).unwrap().items.iter().find_map(crate::asked::Edit::on).unwrap();
        assert_eq!((asked.folder.as_str(), asked.files[0].lines.join("\n").as_str()), ("/tmp/wide", "@@ -1 +1 @@\n-old\n+new"));
    }

    #[test]
    fn approvals_come_to_leo_and_outside_tools_are_answered_in_their_own_shape() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        assert_eq!(thread_params(core.lock().thread(&id).unwrap(), "/tmp", None, &[], &[], &Default::default())["approvalsReviewer"], "user");
        let call = json!({"id": 9, "method": "mcpServer/elicitation/request", "params": {"threadId": "s", "turnId": "r", "serverName": "notes",
            "_meta": {"codex_approval_kind": "mcp_tool_call", "tool_name": "create_pull_request", "tool_params": {"title": "x"}}}});
        let (srv, reader) = fake_server();
        bound_turn(&core, &srv, &id);
        let written = replies(&core, srv, reader, std::slice::from_ref(&call));
        assert_eq!(written.trim(), r#"{"id":9,"result":{"action":"accept","content":{}}}"#);

        core.edit(&id, |t| t.harness.pull.fixing = Some(Default::default()));
        let (srv, reader) = fake_server();
        bound_turn(&core, &srv, &id);
        assert_eq!(replies(&core, srv, reader, std::slice::from_ref(&call)).trim(), r#"{"id":9,"result":{"action":"decline","content":{}}}"#);

        core.edit(&id, |t| (t.ask_push, t.harness.pull.fixing) = (true, None));
        let (srv, reader) = fake_server();
        bound_turn(&core, &srv, &id);
        let resolved = json!({"method": "serverRequest/resolved", "params": {"threadId": "s", "requestId": 9}});
        assert_eq!(replies(&core, srv, reader, &[call, resolved]), "");
        let st = core.lock();
        let card = st.thread(&id).unwrap().items.iter().find(|i| matches!(i.kind, Kind::Approval { .. })).unwrap();
        assert!(card.detail.starts_with("mcp__notes__create_pull_request"));
        assert!(matches!(card.kind, Kind::Approval { answer: Some(false), .. }));
    }

    #[test]
    fn ordinary_threads_read_the_web_with_logins_hidden() {
        let listed = |data: Value| limits_web(&json!({"data": data}), &json!({"requirements": null}));
        assert!(listed(json!([{"name": "network_proxy", "stage": "underDevelopment", "enabled": false}])));
        assert!(!listed(json!([])) && !listed(json!([{"name": "network_proxy", "stage": "removed"}])));
        let pinned = |on: bool| limits_web(&json!({"data": [{"name": "network_proxy", "stage": "beta"}]}), &json!({"requirements": {"featureRequirements": {"network_proxy": on}}}));
        assert!(pinned(true) && !pinned(false), "a company that turns the limit off gets no web at all");
        let config = |web| {
            let mut config = json!({"permissions": {"leo": {"filesystem": {}}}});
            open_up(&mut config, Path::new("/home"), web);
            config
        };
        let (open, closed) = (config(true), config(false));
        assert_eq!(open["permissions"]["leo"]["network"], json!({"enabled": true, "mode": "limited", "allow_local_binding": true, "domains": {"*": "allow"}}));
        assert_eq!(open["features"]["network_proxy"], true);
        for secret in crate::state::SECRETS {
            for config in [&open, &closed] {
                assert_eq!(config["permissions"]["leo"]["filesystem"][format!("/home/{secret}")], "none");
            }
        }
        let mut fix = json!({"permissions": {"leo": {"filesystem": {}}}});
        serve_here(&mut fix);
        assert_eq!(fix["permissions"]["leo"]["network"]["domains"], json!({}), "a fix reaches this Mac and no website");
        assert!(closed["permissions"]["leo"].get("network").is_none() && closed.get("features").is_none(), "without the limit, the web stays closed");
        assert_eq!(closed["permissions"]["leo"]["filesystem"]["~/.npm/_cacache"], "write");
    }

    #[test]
    fn a_warning_shows_once_even_before_its_session_is_known() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        let warned = json!({"method": "warning", "params": {"threadId": "s", "message": "Two\nlines"}});
        let elsewhere = json!({"method": "warning", "params": {"threadId": "s2", "message": "Two lines"}});
        let failed = json!({"method": "mcpServer/startupStatus/updated", "params": {"threadId": "s", "name": "notes", "status": "failed", "error": "MCP client for `notes` failed to start: MCP startup failed: no such file [a::b::C]"}});
        let ready = json!({"method": "mcpServer/startupStatus/updated", "params": {"threadId": "s", "name": "docs", "status": "ready"}});
        let notices = || core.lock().thread(&id).unwrap().items.iter().filter(|i| i.kind == Kind::Notice).map(|i| i.text.clone()).collect::<Vec<_>>();
        dispatch(&core, &srv, &warned);
        assert!(notices().is_empty());
        assert_eq!(srv.early_notices.lock().unwrap()["s"], ["Codex: Two lines"]);
        assert!(srv.told.lock().unwrap().is_empty(), "nobody has seen it yet");
        core.edit(&id, |t| (t.provider, t.session) = (Provider::Codex, Some("s".into())));
        dispatch(&core, &srv, &warned);
        dispatch(&core, &srv, &elsewhere);
        assert!(!srv.early_notices.lock().unwrap().contains_key("s2"), "one about your settings is not repeated in every chat");
        active(&srv, "s", &id, 1, 1);
        for v in [&warned, &failed, &ready, &warned, &failed] {
            dispatch(&core, &srv, v);
        }
        assert_eq!(notices(), ["Codex: Two lines", "Codex: could not start the tool notes: no such file"]);
        let leaky = json!({"method": "warning", "params": {"message": format!("bad key ghp_{}", "a1".repeat(18))}});
        assert_eq!(warning(&leaky).unwrap(), "Codex: bad key ••••");
        assert_eq!(warning(&json!({"method": "warning", "params": {"message": "Codex is ignoring 2 settings"}})).unwrap(), "Codex is ignoring 2 settings");
        let twice = json!({"method": "mcpServer/startupStatus/updated", "params": {"name": "notes", "status": "failed", "error": "MCP startup failed: closed: hello: closed: hello"}});
        assert_eq!(warning(&twice).unwrap(), "Codex: could not start the tool notes: closed: hello");
        let moved = events(&json!({"method": "model/rerouted", "params": {"threadId": "s", "turnId": "r", "fromModel": "a", "toModel": "b"}}));
        assert!(matches!(&moved[..], [Ev::Error(text)] if text.starts_with("Codex used b instead of a")));
        let row = |item: Value| web_row(&item);
        assert_eq!(row(json!({"query": "", "action": {"type": "search", "queries": ["iana"]}})), "Search iana");
        assert_eq!(row(json!({"query": "x", "action": {"type": "openPage", "url": "https://iana.org"}})), "WebFetch https://iana.org");
    }

    #[test]
    fn compaction_ends_with_its_turn_not_its_item() {
        assert_eq!(compaction_done(&json!({"method": "item/completed", "params": {"item": {"type": "contextCompaction"}}})), None);
        assert_eq!(compaction_done(&json!({"method": "turn/completed", "params": {"turn": {"status": "completed"}}})), Some(Ok(())));
        assert!(matches!(compaction_done(&json!({"method": "turn/completed", "params": {"turn": {"status": "failed"}}})), Some(Err(_))));
    }

    #[test]
    fn scout_approvals_are_declined_and_its_sandbox_is_read_only() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, reader) = fake_server();
        bound_turn(&core, &srv, &id);
        core.edit(&id, |t| t.scout = true);
        let command = json!({"id": 8, "method": "item/commandExecution/requestApproval", "params": {"threadId": "s", "turnId": "r", "command": "ls"}});
        let written = replies(&core, srv, reader, &[edit_started(&["/tmp/a"]), edit_ask("f1", Value::Null), command]);
        assert_eq!(written.lines().count(), 2);
        assert!(written.lines().all(|l| l.contains(r#""decision":"decline""#)), "{written}");
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.status == Status::Running && t.items.iter().any(|i| i.text.contains("read-only")));
        assert_eq!(thread_params(t, "/tmp", None, &[], &[], &Default::default())["config"]["permissions"]["leo"]["extends"], ":read-only");
        let mut plain = t.clone();
        plain.scout = false;
        let p = thread_params(&plain, "/tmp", None, &[], &[], &Default::default());
        assert_eq!(p["config"]["default_permissions"], "leo");
        assert_eq!(p["config"]["permissions"]["leo"]["extends"], ":workspace");
        assert_eq!(p["config"]["permissions"]["leo"]["filesystem"][":project_roots"][".claude"], "read");
        assert_eq!(p["config"]["permissions"]["leo"]["filesystem"][":project_roots"][".git"], "read");
        let walled = thread_params(&plain, "/tmp", None, &[], &["/other".into()], &Default::default());
        assert_eq!(walled["config"]["permissions"]["leo"]["filesystem"]["/other"], "none");
        let user = ["github".to_string()];
        assert!(!keeps_out_servers(&plain, false) && keeps_out_servers(&plain, true));
        plain.walled = true;
        assert!(keeps_out_servers(&plain, false));
        assert_eq!(thread_config(&plain, None, &user)["mcp_servers"]["github"]["enabled"], false);
        (plain.walled, plain.harness.pull.fixing) = (false, Some(Default::default()));
        let params = thread_params(&plain, "/tmp/web", None, &user, &[], &Default::default());
        let denies = params["config"]["permissions"]["leo"]["filesystem"].as_object().unwrap().values().any(|v| v == "none");
        assert!(denies, "without a denied path Codex runs what its allow rules name outside the sandbox");
        assert_eq!((&params["config"]["web_search"], &params["config"]["projects"]["/tmp"]["trust_level"]), (&json!("disabled"), &json!("untrusted")));
        plain.scout = true;
        assert!(turn_params(&plain, "s", json!([]), false, &Picks::new()).get("sandboxPolicy").is_none(), "it would replace the profile and its denied paths");
        let fix = thread_config(&plain, None, &user);
        assert_eq!((&fix["mcp_servers"]["github"]["enabled"], &fix["features"]["apps"], &fix["features"]["multi_agent"]), (&json!(false), &json!(false), &json!(false)));
        assert_eq!((&fix["features"]["memories"], &fix["memories"]["generate_memories"]), (&json!(false), &json!(false)));
        for name in ["AGENTS.md", "CLAUDE.md", ".mcp.json"] {
            let files = params["config"]["permissions"]["leo"]["filesystem"].as_object().unwrap();
            assert!(files.iter().any(|(path, mode)| path.ends_with(&format!("/web/{name}")) && mode == "read"), "{name}: {files:?}");
        }
    }

    #[test]
    fn each_model_lists_its_own_levels_speeds_and_access() {
        let listed = json!({"data": [
            {"id": "astra", "supportedReasoningEfforts": [{"reasoningEffort": "low", "description": ""}, {"reasoningEffort": "persistent", "description": "Keep working"}], "defaultReasoningEffort": "low",
             "serviceTiers": [{"id": "priority", "name": "Fast", "description": "2x speed"}], "availableAccessPrograms": {"cyber": ["standard", "daybreak_blue"]}},
            {"id": "plain", "supportedReasoningEfforts": [{"reasoningEffort": "high"}]},
            {"id": "older", "supportedReasoningEfforts": [], "additionalSpeedTiers": ["fast"], "defaultServiceTier": "fast"},
        ]});
        let mut st = State { offers: model_offers(&listed).into_iter().collect(), ..Default::default() };
        let astra = st.offer(Provider::Codex, "astra");
        let labels = |choices: &[Choice]| choices.iter().map(|c| c.label.clone()).collect::<Vec<_>>();
        assert_eq!((labels(&astra.efforts), astra.efforts[1].note.as_str()), (vec!["Low".to_string(), "Persistent".into()], "Keep working"));
        assert_eq!((labels(&astra.extras[0].choices), labels(&astra.extras[1].choices)), (vec!["Standard".to_string(), "Fast".into()], vec!["Standard".to_string(), "Daybreak Blue".into()]));
        assert!(st.offer(Provider::Codex, "plain").extras.is_empty());
        let older = st.offer(Provider::Codex, "older");
        assert_eq!((older.efforts.len(), labels(&older.extras[0].choices), older.extras[0].default.as_str()), (0, vec!["Standard".to_string(), "Fast".into()], "fast"));
        let mut t: Thread = serde_json::from_value(json!({"id": "t", "project": "p", "title": "t", "provider": "codex", "model": "astra", "status": "Idle"})).unwrap();
        let turn = |st: &State, t: &Thread| turn_params(t, "s", json!([]), false, &st.picks_for(t));
        assert_eq!((&turn(&st, &t)["serviceTier"], turn(&st, &t).get("cyberAccessProgram")), (&json!("default"), None));
        t.options = [("speed", "priority"), ("cyber", "daybreak_blue")].map(|(id, value)| (id.to_string(), value.to_string())).into();
        assert_eq!((&turn(&st, &t)["serviceTier"], &turn(&st, &t)["cyberAccessProgram"]), (&json!("priority"), &json!("daybreak_blue")));
        assert!(turn_params(&t, "s", json!([]), true, &st.picks_for(&t)).get("cyberAccessProgram").is_none(), "strangers' files never get it");
        let mut fix = t.clone();
        fix.harness.pull.fixing = Some(Default::default());
        assert_eq!((&turn(&st, &fix)["serviceTier"], turn(&st, &fix).get("cyberAccessProgram")), (&json!("priority"), None));
        st.offers.clear();
        assert!(turn(&st, &t).get("serviceTier").is_none(), "nothing is asked of a model that does not list it");
    }

    #[test]
    fn scouts_ask_for_a_read_only_sandbox_per_turn_and_a_hung_server_is_retried() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let mut t = core.lock().thread(&id).unwrap().summary();
        t.effort = Some("high".into());
        assert_eq!(turn_params(&t, "s", json!([]), false, &Picks::new()), json!({"threadId": "s", "input": [], "effort": "high", "approvalsReviewer": "user"}));
        t.scout = true;
        assert_eq!(turn_params(&t, "s", json!([]), false, &Picks::new())["sandboxPolicy"], json!({"type": "readOnly"}));
        assert!(turn_params(&t, "s", json!([]), true, &Picks::new()).get("sandboxPolicy").is_none(), "a fork's files keep the profile");
        let hung = format!("{TIMED_OUT}thread/start");
        assert!(crate::core::transient(&hung, None) && !thread_missing(&hung));
    }

    #[test]
    fn a_sibling_repo_opens_for_writing_but_not_its_git_or_agent_settings() {
        let dir = crate::core::tests::TestDir::new();
        let (core, _, [api, _]) = crate::core::tests::shop(&dir);
        let id = core.new_thread(&api, Provider::Codex, "default", None);
        let web = dir.0.join("shop/web").canonicalize().unwrap();
        let files = |core: &Core| {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            thread_params(t, &thread_dir(&st, t), None, &[], &[], &st.reach(t))["config"]["permissions"]["leo"]["filesystem"].clone()
        };
        let access = |files: &Value, path: &str| files[web.join(path).to_string_lossy().trim_end_matches('/')].clone();
        let open = files(&core);
        assert_eq!((access(&open, ""), access(&open, ".git"), access(&open, ".claude")), (json!("write"), json!("read"), json!("read")));
        core.edit(&id, |t| t.walled = true);
        assert_eq!(access(&files(&core), ""), Value::Null);
    }

    #[test]
    fn short_replies_reach_developer_instructions_only_when_on() {
        let mut p = json!({});
        set_reply_style(&mut p, false, true);
        assert!(p.get("developerInstructions").is_none());
        set_reply_style(&mut p, true, true);
        assert_eq!(p["developerInstructions"], TERSE_REPLIES);
        set_reply_style(&mut p, false, false);
        assert_eq!(p["developerInstructions"], format!("{SHOW_FILES}\n{OWN_TOOLS}"), "a lead is told what the app can do");
    }

    #[test]
    fn provider_controls_auto_compaction() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let t = core.lock().thread(&id).unwrap().clone();
        assert!(thread_params(&t, "/tmp", None, &[], &[], &Default::default())["config"].get("model_auto_compact_token_limit").is_none());
    }

    #[test]
    fn a_rename_is_judged_by_its_destination_too() {
        let home = std::env::var("HOME").unwrap();
        let verdict = |dest: &str| {
            let item = json!({"changes": [{"path": "/tmp/src/a.rs", "kind": {"type": "update", "move_path": dest}}]});
            let paths = changed_path_list(&item);
            assert_eq!(paths, ["/tmp/src/a.rs".to_string(), dest.to_string()]);
            file_verdict(Some(&paths), false, "/tmp".into())
        };
        assert!(matches!(verdict(&format!("{home}/.zshrc")), crate::gate::Verdict::Block(_)));
        assert!(matches!(verdict("/tmp/.git/hooks/x"), crate::gate::Verdict::Ask(_)));
        assert_eq!(verdict("/tmp/src/b.rs"), crate::gate::Verdict::Allow);
        let plain = json!({"changes": [{"path": "/tmp/a", "kind": {"type": "update", "move_path": null}}]});
        assert_eq!(changed_path_list(&plain), ["/tmp/a".to_string()]);
    }

    #[test]
    fn only_confined_leads_and_captains_lose_the_builtin_spawn_tools() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let lead = core.lock().thread(&id).unwrap().clone();
        let mut worker = lead.clone();
        worker.parent = Some("x".into());
        assert!(thread_config(&lead, None, &[]).get("features").is_none());
        let captain = Thread { captain: Some(Default::default()), ..lead.clone() };
        assert_eq!(thread_config(&captain, None, &[])["features"], json!({"multi_agent": false, "multi_agent_v2": false}));
        assert!(keeps_out_servers(&worker, false) && !keeps_out_servers(&Thread { connectors: true, ..worker.clone() }, false));
        assert!(thread_config(&worker, None, &[]).get("features").is_none());
    }

    #[test]
    fn file_changes_become_touched_paths() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        core.edit(&id, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        let change = |method| {
            json!({"method": method, "params": {"item": {"type": "fileChange", "id": "f1", "changes": [
                {"path": "/tmp/src/a.rs", "kind": {"type": "update"}}, {"path": "src/b.rs", "kind": {"type": "add"}}]}}})
        };
        let started = events(&change("item/started"));
        assert_eq!(started.last(), Some(&Ev::Edited(vec!["/tmp/src/a.rs".into(), "src/b.rs".into()])));
        assert!(matches!(events(&change("item/completed")).last(), Some(Ev::Edited(p)) if p.len() == 2));
        for ev in started.into_iter().chain(events(&change("item/completed"))) {
            apply(&core, &srv, &id, 1, ev);
        }
        assert_eq!(core.lock().thread(&id).unwrap().touched_paths, ["src/a.rs", "src/b.rs"]);
    }

    #[test]
    fn file_change_patches_become_a_diff() {
        let change = |method| {
            json!({"method": method, "params": {"item": {"type": "fileChange", "id": "f1", "changes": [
                {"path": "a.rs", "kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-old\n+new\n"},
                {"path": "b.rs", "kind": {"type": "add"}, "diff": "hello\nworld"},
                {"path": "c.rs", "kind": {"type": "delete"}, "diff": ""}]}}})
        };
        let diff = "@@ a.rs\n@@ -1 +1 @@\n-old\n+new\n@@ b.rs\n+ hello\n+ world";
        for method in ["item/started", "item/completed"] {
            let evs = events(&change(method));
            assert!(evs.contains(&Ev::Diff { id: "f1".into(), diff: diff.into() }), "{method}: {evs:?}");
            assert!(matches!(evs.last(), Some(Ev::Edited(p)) if p.len() == 3));
        }
        let single = json!({"type": "fileChange", "id": "f2", "changes": [{"path": "a.rs", "kind": {"type": "update"}, "diff": "-x\n+y"}]});
        assert!(matches!(change_diff("f2", &single), Some(Ev::Diff { diff, .. }) if diff == "-x\n+y"));
        for item in [json!({"type": "fileChange", "id": "f", "status": "declined"}), json!({"type": "mcpToolCall", "id": "f", "status": "failed", "error": {"message": "no"}}), json!({"type": "commandExecution", "id": "f", "status": "declined"})] {
            let evs = events(&json!({"method": "item/completed", "params": {"item": item}}));
            let Some(Ev::Completed { detail: Some(detail), .. }) = evs.first() else { panic!("{evs:?}") };
            let shown = Item { detail: detail.clone(), done: true, ..Item::new(Kind::Tool, "Edit a.rs") };
            assert!(shown.failed(Provider::Codex), "{detail}");
        }
        assert_eq!(change_diff("f3", &json!({"type": "fileChange", "changes": [{"path": "a.rs", "kind": {"type": "update"}}]})), None);
    }

    #[test]
    fn a_picture_codex_looked_at_or_made_gets_a_row_that_names_it() {
        let item = |method: &str, item: Value| events(&json!({"method": method, "params": {"item": item}}));
        let seen = json!({"type": "imageView", "id": "v", "path": "/w/a.png"});
        assert_eq!(item("item/started", seen.clone()), vec![Ev::Started { id: "v".into(), kind: Kind::Tool, text: "View /w/a.png".into() }]);
        assert_eq!(item("item/completed", seen), vec![Ev::Completed { id: "v".into(), text: None, detail: None }]);
        let made = json!({"type": "imageGeneration", "id": "g", "status": "completed", "result": "aGVsbG8=", "savedPath": "/w/b.png"});
        assert_eq!(item("item/started", made.clone()), vec![Ev::Started { id: "g".into(), kind: Kind::Tool, text: "Create picture".into() }]);
        assert_eq!(item("item/completed", made), vec![Ev::Completed { id: "g".into(), text: Some("Create /w/b.png".into()), detail: None }], "no picture bytes are kept");
    }

    #[test]
    fn streamed_output_and_reasoning_are_replaced_when_the_item_completes() {
        let delta = |method: &str, item: &str, text: &str| json!({"method": method, "params": {"itemId": item, "delta": text}});
        assert_eq!(
            events(&delta("item/commandExecution/outputDelta", "c1", "out")),
            vec![Ev::Output { id: "c1".into(), text: "out".into() }]
        );
        assert_eq!(
            events(&delta("item/reasoning/summaryTextDelta", "r1", "Plan")),
            vec![Ev::Reasoning { id: "r1".into(), text: "Plan".into() }]
        );
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, _reader) = fake_server();
        core.edit(&id, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        let run = |v: Value| {
            for ev in events(&v) {
                apply(&core, &srv, &id, 1, ev);
            }
        };
        run(json!({"method": "item/started", "params": {"item": {"type": "commandExecution", "id": "c1", "command": "ls"}}}));
        run(delta("item/commandExecution/outputDelta", "c1", &"é".repeat(5000)));
        run(delta("item/commandExecution/outputDelta", "c1", "tail"));
        run(delta("item/reasoning/summaryTextDelta", "r1", "Pla"));
        run(delta("item/reasoning/summaryTextDelta", "r1", "n"));
        {
            let st = core.lock();
            let items = &st.thread(&id).unwrap().items;
            assert!(items[0].detail.len() <= 8192 && items[0].detail.ends_with("éétail"));
            assert!(items[0].running.is_some_and(|running| running.output));
            assert_eq!((items[1].kind.clone(), items[1].text.as_str(), items[1].done), (Kind::Thinking, "Plan", false));
        }
        run(json!({"method": "item/completed", "params": {"item": {"type": "commandExecution", "id": "c1", "aggregatedOutput": "final", "exitCode": 0}}}));
        run(json!({"method": "item/completed", "params": {"item": {"type": "reasoning", "id": "r1", "summary": ["Plan it."]}}}));
        let st = core.lock();
        let items = &st.thread(&id).unwrap().items;
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].detail.as_str(), items[0].done), ("final\nexit 0", true));
        assert_eq!((items[1].text.as_str(), items[1].done), ("Plan it.", true));
    }

    #[test]
    fn steer_params_match_the_app_server_schema() {
        // TurnSteerParams: threadId, expectedTurnId and input are all required.
        assert_eq!(
            steer_params("thr", "turn-1", "use the cache"),
            json!({"threadId": "thr", "expectedTurnId": "turn-1", "input": [{"type": "text", "text": "use the cache"}]})
        );
    }

    #[test]
    fn steer_refuses_interrupting_or_unconfirmed_turns_and_sends_active_ones() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, reader) = fake_server();
        *core.codex.lock().unwrap() = Some(srv.clone());
        srv.turns.lock().unwrap().insert(
            "session".into(),
            ActiveTurn { leo_id: id.clone(), number: 1, request: 1, remote_id: Some("r".into()), interrupt_requested: true, ..ActiveTurn::default() },
        );
        assert_eq!(steer(&core, &id, 1, "hi"), Err("Codex is stopping this turn".into()));

        srv.turns.lock().unwrap().get_mut("session").unwrap().interrupt_requested = false;
        srv.turns.lock().unwrap().get_mut("session").unwrap().start_unconfirmed = true;
        assert_eq!(steer(&core, &id, 1, "hi"), Err("Codex has not confirmed this turn yet".into()));

        srv.turns.lock().unwrap().get_mut("session").unwrap().start_unconfirmed = false;
        let (weak, replies) = (Arc::downgrade(&srv), core.clone());
        let server = std::thread::spawn(move || {
            let line = BufReader::new(reader).lines().next().unwrap().unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["method"], "turn/steer");
            assert_eq!(request["params"]["expectedTurnId"], "r");
            dispatch(&replies, &weak.upgrade().unwrap(), &json!({"id": request["id"], "result": {"turnId": "r"}}));
        });
        assert_eq!(steer(&core, &id, 1, "hi"), Ok(()));
        core.codex.lock().unwrap().take();
        drop(srv);
        server.join().unwrap();
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Replay {
        BeforeOpenReturns,
        AfterOpenReturns,
    }

    fn open_borrowed(loaded: bool, answer: &'static str, replay: Option<Replay>) -> (Result<String, String>, Vec<String>, u64) {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let (srv, reader) = fake_server();
        srv.models.get_or_init(HashMap::new);
        if loaded {
            srv.loaded.lock().unwrap().insert("original".into(), Default::default());
        }
        *core.codex.lock().unwrap() = Some(srv.clone());
        core.edit(&id, |t| {
            (t.session, t.imported) = (Some("original".into()), Some("original".into()));
            (t.turn, t.status) = (1, Status::Running);
        });
        let (weak, replies) = (Arc::downgrade(&srv), core.clone());
        let (open_done, after_open) = mpsc::channel();
        let (replay_done, after_replay) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let mut asked = vec![];
            for line in BufReader::new(reader).lines() {
                let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
                asked.push(request["method"].as_str().unwrap().to_owned());
                let srv = weak.upgrade().unwrap();
                let replay_usage = || dispatch(&replies, &srv, &usage_notification(answer, "old", 100, 100));
                if replay == Some(Replay::BeforeOpenReturns) {
                    replay_usage();
                }
                dispatch(&replies, &srv, &json!({"id": request["id"], "result": {"thread": {"id": answer}}}));
                if replay == Some(Replay::AfterOpenReturns) {
                    after_open.recv().unwrap();
                    replay_usage();
                    replay_done.send(()).unwrap();
                }
            }
            asked
        });
        let opened = open(&core, &id, 1).map(|opened| opened.unwrap().2);
        if replay == Some(Replay::AfterOpenReturns) {
            open_done.send(()).unwrap();
            after_replay.recv().unwrap();
        }
        if replay.is_some() {
            srv.turns.lock().unwrap().insert(answer.into(), ActiveTurn {
                leo_id: id.clone(), number: 1, remote_id: Some("new".into()), ..Default::default()
            });
            dispatch(&core, &srv, &usage_notification(answer, "new", 120, 20));
        }
        core.codex.lock().unwrap().take();
        drop(srv);
        (opened, server.join().unwrap(), core.lock().thread(&id).unwrap().usage.input)
    }

    fn usage_notification(thread: &str, turn: &str, total: u64, last: u64) -> Value {
        json!({
            "method": "thread/tokenUsage/updated",
            "params": {"threadId": thread, "turnId": turn, "tokenUsage": {
                "total": {"inputTokens": total, "cachedInputTokens": 0, "outputTokens": 0},
                "last": {"inputTokens": last, "cachedInputTokens": 0, "outputTokens": 0}
            }}
        })
    }

    #[test]
    fn a_codex_fork_baselines_restored_usage_before_counting_live_usage() {
        for replay in [Replay::BeforeOpenReturns, Replay::AfterOpenReturns] {
            let (opened, _, input) = open_borrowed(true, "copy", Some(replay));
            assert_eq!(opened, Ok("copy".into()));
            assert_eq!(input, 20);
        }
    }

    #[test]
    fn a_terminal_chat_is_forked_even_when_codex_already_holds_it() {
        assert_eq!(open_borrowed(true, "copy", None), (Ok("copy".into()), vec!["thread/fork".to_string()], 0));
    }

    #[test]
    fn a_fork_that_names_the_terminal_chat_itself_is_refused() {
        let (opened, _, _) = open_borrowed(false, "original", None);
        assert!(opened.is_err(), "{opened:?}");
    }
}

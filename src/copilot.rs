use crate::core::{Core, TurnEnd, unix_now};
use crate::state::{Item, Kind, Provider, QUESTION, Question, State, Status, Thread, thread_dir};
use copilot_sdk::{self as sdk, Client, ClientMode, CreateSessionOptions, ResumeSessionOptions, SessionId, session::Session};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::{mpsc, oneshot}, time::timeout};
use crate::usage_log::{Row, Tokens};

pub const EXHAUSTED: &str = "Monthly Copilot usage limit reached";
const WAIT: Duration = Duration::from_secs(30);
const COMPACTED: &str = "Compacted the earlier conversation";
const COMPACT_LIMIT: Duration = Duration::from_secs(600);

pub struct Account {
    pub login: String,
    pub models: Vec<(String, String)>,
    pub credits: bool,
    pub reset: i64,
    pub left: f64,
    observed: i64,
    paid: bool,
    unverified: Option<String>,
    windows: HashMap<String, u64>,
    vision: Vec<String>,
    tiers: Vec<String>,
    efforts: HashMap<String, Reasoning>,
}

pub type Reasoning = (Vec<String>, Option<String>);

fn listed_reasoning(efforts: Option<Vec<String>>, default: Option<String>) -> Option<Reasoning> {
    let efforts = efforts.filter(|e| !e.is_empty())?;
    let default = default.filter(|d| efforts.contains(d));
    Some((efforts, default))
}

pub fn reasoning<'a>(st: &'a State, model: &str) -> Option<&'a Reasoning> {
    st.copilot.as_ref()?.efforts.get(model.strip_prefix("copilot:").unwrap_or(model))
}

impl Account {
    fn effort(&self, model: &str, chosen: Option<&str>, resumed: bool) -> Option<String> {
        let (listed, default) = self.efforts.get(model)?;
        chosen.filter(|c| listed.iter().any(|e| e == c)).map(String::from).or_else(|| default.clone().filter(|_| resumed))
    }

    pub fn fresh(&self, now: i64) -> bool {
        (0..300).contains(&(now - self.observed)) && self.reset > now
    }

    fn admit(&self, interactive: bool, consent: Option<&str>) -> Result<(), String> {
        if self.unverified.is_none() && !self.fresh(unix_now()) {
            return Err("Monthly quota is stale. Refresh Copilot in Usage.".into());
        }
        if self.paid && (!interactive || consent != Some(&self.login)) {
            return Err(format!(
                "GitHub allows additional usage for {}. Disable overage at GitHub for unattended work or consent in Settings for interactive turns.",
                self.login
            ));
        }
        if let Some(why) = &self.unverified {
            return if interactive { Ok(()) } else { Err(why.clone()) };
        }
        if self.left <= 0.0 && !self.paid {
            return Err(EXHAUSTED.into());
        }
        Ok(())
    }
}

pub fn available(st: &State) -> bool {
    st.settings.copilot.enabled
        && st.copilot_error.is_empty()
        && st.copilot.as_ref().is_some_and(|q| q.reset > unix_now() && !q.paid && q.left > 5.0)
}

pub fn models(st: &State) -> Vec<(String, String)> {
    st.copilot.as_ref().map_or_else(auto, |q| q.models.clone())
}

fn auto() -> Vec<(String, String)> {
    vec![("copilot:auto".into(), "Copilot Auto".into())]
}

fn rpc(stage: &str) -> impl Fn(sdk::Error) -> String + '_ {
    move |e| format!("Copilot {stage} failed ({:?}, RPC {:?}). Check CLI compatibility with SDK 2.0.16.", e.kind(), e.rpc_code())
}

async fn identity(client: &Client) -> Result<String, String> {
    let auth = client.get_auth_status().await.map_err(rpc("auth.getStatus"))?;
    if !auth.is_authenticated {
        return Err("Copilot is signed out. Run copilot login on this Mac.".into());
    }
    let login = auth.login.filter(|s| !s.is_empty()).ok_or("Copilot auth.getStatus omitted login")?;
    Ok(format!("{}@{}", login, auth.host.as_deref().unwrap_or("github.com")))
}

fn run<T>(path: &Path, track: Option<&Core>, host: Option<&Host>, work: impl AsyncFnOnce(&Client, String) -> Result<T, String>) -> Result<T, String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("Copilot runtime: {e}"))?;
    runtime.block_on(async {
        let mut cmd = tokio::process::Command::new(path);
        cmd.args(["--server", "--stdio", "--no-auto-update"])
            .current_dir("/")
            .env_clear()
            .env("PATH", crate::env::login_path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        for key in ["HOME", "USER", "TMPDIR", "LANG", "SHELL"] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        let mut child = cmd.spawn().map_err(|e| format!("Could not start copilot --server --stdio: {e}"))?;
        let pid = child.id().ok_or("Copilot exited during startup")?;
        if let Some(core) = track {
            core.add_pid(pid);
        }
        if let Some(h) = host {
            h.core.copilot.lock().unwrap().insert(h.id.clone(), Active { turn: h.turn, pid, pending: HashMap::new(), steering: None });
        }
        let result = async {
            let client = Client::from_streams(ClientMode::Empty, child.stdout.take().unwrap(), child.stdin.take().unwrap(), "/".into())
                .map_err(rpc("stdio"))?;
            let login = timeout(WAIT, async {
                client.verify_protocol_version().await.map_err(rpc("connect / protocol negotiation"))?;
                if client.protocol_version().is_none() {
                    return Err("Copilot did not report a protocol version".into());
                }
                identity(&client).await
            })
            .await
            .map_err(|_| "Copilot connect or sign-in timed out after 30s")??;
            work(&client, login).await
        }
        .await;
        if let Some(h) = host {
            h.core.copilot.lock().unwrap().retain(|_, a| a.pid != pid);
        }
        crate::core::kill_group(pid);
        let _ = child.wait().await;
        if let Some(core) = track {
            core.remove_pid(pid);
        }
        result
    })
}

pub fn check(path: &Path) -> Result<String, String> {
    run(path, None, None, async |_, login| Ok(login))
}

fn binary(core: &Core) -> Result<std::path::PathBuf, String> {
    let prefs = core.lock().settings.copilot.clone();
    if !prefs.enabled {
        return Err("GitHub Copilot is off in Settings".into());
    }
    crate::env::resolve(if prefs.path.is_empty() { "copilot" } else { "" }, &prefs.path)
        .ok_or_else(|| "Copilot CLI not found. Install GitHub Copilot CLI, run copilot login and check its path in Settings.".into())
}

async fn account(client: &Client, session: &Session, login: String) -> Result<Account, String> {
    use sdk::rpc::ModelPolicyState as Policy;
    use sdk::session_events::{
        ProviderQuotaAccessState as Access, ProviderQuotaAcquisitionStatus as Acquisition, ProviderQuotaCapacityState as Capacity,
        ProviderQuotaQuantityKind as Quantity,
    };
    let current = client.rpc().account().get_quota().await.map_err(rpc("account.getQuota"));
    let q = session.rpc().quota().refresh().await.map_err(rpc("session.quota.refresh"));
    let key = "premium_interactions";
    let paid = current.as_ref().ok().and_then(|c| c.quota_snapshots.get(key)).is_some_and(|a| {
        a.overage_allowed_with_exhausted_quota || a.usage_allowed_with_exhausted_quota
    }) || q.as_ref().ok().and_then(|q| q.snapshots.get(key)).is_some_and(|s| {
        s.overage_allowed_with_exhausted_quota || s.usage_allowed_with_exhausted_quota
    });
    let balance = (|| -> Result<(f64, i64, i64), String> {
        let current = current.as_ref().map_err(Clone::clone)?;
        let q = q.as_ref().map_err(Clone::clone)?;
        let a = current
            .quota_snapshots
            .get(key)
            .ok_or_else(|| format!("account.getQuota missing {key}, received keys {:?}", current.quota_snapshots.keys()))?;
        let s = q
            .snapshots
            .get(key)
            .ok_or_else(|| format!("session.quota.refresh missing {key}, received keys {:?}", q.snapshots.keys()))?;
        let reset = s.reset_date_epoch_ms.ok_or("missing resetDateEpochMs")? as i64 / 1000;
        let mut observed = unix_now();
        if let Some(states) = &q.provider_quotas {
            let state = states.iter().find(|v| v.compatibility_key.as_deref() == Some(key)).ok_or("no corresponding provider budget")?;
            if let Some(at) = state.observed_at.as_deref() {
                observed = crate::github::parse_iso_utc(at).ok_or("invalid observedAt")?;
            }
            if !(0..300).contains(&(unix_now() - observed)) {
                return Err("stale quota observation".into());
            }
            if state.quantity_kind != Some(Quantity::AuthoritativeBudget)
                || state.access_state != Access::Allowed
                || !matches!(state.capacity_state, Capacity::Available | Capacity::Exhausted)
                || (s.remaining_percentage > 0.0 && (state.capacity_state == Capacity::Exhausted || state.has_quota == Some(false)))
                || state.acquisition_status.as_ref().is_some_and(|a| *a != Acquisition::Succeeded)
                || state.acquisition_error.is_some()
            {
                return Err(format!(
                    "quantity {:?}, access {:?}, capacity {:?}, acquisition {:?}",
                    state.quantity_kind, state.access_state, state.capacity_state, state.acquisition_status
                ));
            }
        }
        if s.is_unlimited_entitlement
            || a.is_unlimited_entitlement
            || (s.has_quota == Some(false) && s.remaining_percentage > 0.0)
            || s.entitlement_requests <= 0.0
            || a.entitlement_requests <= 0
            || !(0.0..=100.0).contains(&s.remaining_percentage)
            || !(0.0..=100.0).contains(&a.remaining_percentage)
            || reset <= unix_now()
            || s.reset_date_estimated == Some(true)
            || s.token_based_billing.is_some_and(|b| b != q.is_tbb_user)
        {
            return Err(format!("no monthly balance (plan {:?}, reset {reset}, entitlement {})", q.plan_tier, s.entitlement_requests));
        }
        Ok((s.remaining_percentage.min(a.remaining_percentage), reset, observed))
    })();
    let catalog = client.rpc().models().list().await.map_err(rpc("models.list"))?;
    let mut models = auto();
    let mut windows = HashMap::new();
    let mut vision = vec![];
    let mut efforts = HashMap::new();
    for m in catalog.models {
        let id = m.id;
        if id.is_empty() || id.contains(['/', ':']) || m.policy.is_some_and(|p| p.state == Policy::Disabled) {
            continue;
        }
        if let Some(n) = m.capabilities.limits.and_then(|l| l.max_context_window_tokens).filter(|&n| n > 0) {
            windows.insert(id.clone(), n as u64);
        }
        if m.capabilities.supports.and_then(|s| s.vision) == Some(true) {
            vision.push(id.clone());
        }
        if id != "auto" {
            if let Some(listed) = listed_reasoning(m.supported_reasoning_efforts, m.default_reasoning_effort) {
                efforts.insert(id.clone(), listed);
            }
            let name = if m.name.is_empty() { id.clone() } else { m.name };
            models.push((format!("copilot:{id}"), name));
        }
    }
    let tiers = catalog.auto.into_iter().flat_map(|m| m.tiers).filter(|t| t.status.enabled).map(|t| t.id).collect();
    let credits = q.as_ref().is_ok_and(|q| q.is_tbb_user);
    if identity(client).await? != login {
        return Err("Copilot account changed during the quota check".into());
    }
    let (left, reset, observed, unverified) = match balance {
        Ok((left, reset, observed)) => (left, reset, observed, None),
        Err(why) => {
            let why = format!("Copilot did not report a usable balance ({why}). Your own messages still go to Copilot. Unattended work waits.");
            (0.0, 0, 0, Some(why))
        }
    };
    Ok(Account { login, models, credits, reset, left, observed, paid, unverified, windows, vision, tiers, efforts })
}

async fn set_effort(session: &Session, effort: Option<String>) -> Result<(), String> {
    let Some(reasoning_effort) = effort else { return Ok(()) };
    session
        .rpc()
        .model()
        .set_reasoning_effort(sdk::rpc::ModelSetReasoningEffortRequest { reasoning_effort })
        .await
        .map_err(rpc("session.model.setReasoningEffort"))?;
    Ok(())
}

fn remember(core: &Core, result: Result<Account, String>) -> bool {
    if let Ok(q) = &result
        && q.unverified.is_none()
    {
        core.week_reading(Provider::Copilot, 100.0 - q.left, Some(q.reset));
    }
    core.update(|st| match result {
        Ok(q) => {
            st.copilot_error = q.unverified.clone().unwrap_or_default();
            st.copilot = Some(q);
            true
        }
        Err(e) => {
            st.copilot = None;
            st.copilot_error = e;
            false
        }
    })
}

pub fn read_usage(core: &Arc<Core>) -> bool {
    let result = binary(core).and_then(|path| {
        run(&path, None, None, async |client, login| {
            timeout(WAIT, async {
                let session = open(client, None, None, None, "/", "auto").await?;
                let result = account(client, &session, login).await;
                let _ = session.disconnect().await;
                client.delete_session(session.id()).await.map_err(rpc("remove quota probe"))?;
                result
            })
            .await
            .map_err(|_| "Copilot quota probe timed out after 30s")?
        })
    });
    remember(core, result)
}

pub struct Active {
    pub turn: u64,
    pub pid: u32,
    pending: HashMap<String, oneshot::Sender<Option<String>>>,
    steering: Option<mpsc::Sender<Steer>>,
}

struct Steer {
    message: sdk::MessageOptions,
    sent: oneshot::Sender<Result<(), String>>,
}

pub fn steer(core: &Core, id: &str, turn: u64, text: &str) -> Result<(), String> {
    let mut message = sdk::MessageOptions::new(text);
    message.mode = Some(sdk::DeliveryMode::Immediate);
    let (sent, ack) = oneshot::channel();
    core.copilot.lock().unwrap().get(id).filter(|a| a.turn == turn)
        .and_then(|a| a.steering.as_ref()).ok_or("Copilot is not taking messages")?
        .try_send(Steer { message, sent }).map_err(|_| "Copilot is busy or stopped")?;
    ack.blocking_recv().map_err(|_| "Copilot stopped before delivery")?
}

struct Host {
    core: Arc<Core>,
    id: String,
    turn: u64,
    session: OnceLock<SessionId>,
    bearer: OnceLock<String>,
    walls: OnceLock<Vec<PathBuf>>,
    planning: AtomicBool,
    custom: bool,
}

pub fn interrupt(core: &Core, id: &str, turn: u64) {
    if let Some(a) = core.copilot.lock().unwrap().get(id).filter(|a| a.turn == turn) {
        unsafe {
            libc::kill(-(a.pid as i32), libc::SIGTERM);
        }
    }
}

pub fn answer(core: &Core, id: &str, turn: u64, request: &str, allow: bool, answers: Option<Vec<Vec<String>>>) -> bool {
    let tx = core.copilot.lock().unwrap().get_mut(id).filter(|a| a.turn == turn).and_then(|a| a.pending.remove(request));
    let answer = match answers {
        Some(a) => a.into_iter().flatten().next().filter(|s| !s.is_empty()),
        None => allow.then(String::new),
    };
    tx.is_some_and(|tx| tx.send(answer).is_ok())
}

async fn open(client: &Client, host: Option<Arc<Host>>, reader: Option<Arc<Reader>>, resume: Option<String>, cwd: &str, model: &str) -> Result<Session, String> {
    let custom = host.as_ref().is_some_and(|h| h.custom);
    let request = sdk::rpc::McpDiscoverRequest { working_directory: Some(cwd.into()), ..Default::default() };
    let found = client.rpc().mcp().discover(request).await.map_err(rpc("mcp.discover"))?;
    let mut theirs: Vec<String> = vec!["github-mcp-server".into(), "github".into()];
    theirs.extend(found.servers.into_iter().map(|s| s.name).filter(|name| host.is_none() || name != "leo"));
    macro_rules! configure {
        ($o:ident) => {{
            $o.working_directory = Some(cwd.into());
            $o.model = Some(model.into());
            $o.events.streaming = Some(true);
            $o.enable_config_discovery = Some(false);
            $o.hooks.enable_repository_hooks = Some(false);
            $o.hooks.enable_host_hooks = Some(false);
            $o.instructions.skip_custom_instructions = Some(!custom);
            $o.instructions.on_demand_discovery = Some(custom);
            $o.extensions.enabled = Some(false);
            $o.skills.enabled = Some(custom);
            $o.skills.directories = Some(if custom {
                let home = std::env::var_os("HOME").map(PathBuf::from);
                crate::skills::copilot_roots(Path::new(cwd), home.as_deref()).into_iter().map(|(path, _)| path).collect()
            } else {
                vec![]
            });
            $o.agents.included_builtin_agents = Some(vec![]);
            $o.agents.directories = Some(vec![]);
            $o.plugins.directories = Some(vec![]);
            $o.inference.providers = Some(vec![]);
            $o.tools.manage_schedule_enabled = Some(false);
            $o.tools.available_tools = Some(vec![]);
            $o.mcp.servers = Some(Default::default());
            $o.mcp.disabled_servers = Some(theirs);
            if let Some(h) = host {
                let st = h.core.lock();
                if let Some(hints) = crate::state::system_hints(st.settings.terse_replies, st.thread(&h.id).is_some_and(Thread::is_worker))
                {
                    $o.system_message = Some(sdk::SystemMessageConfig::new().with_content(hints));
                }
                drop(st);
                h.configure(cwd, &mut $o.permissions, &mut $o.hooks, &mut $o.interaction, &mut $o.tools, &mut $o.mcp)?;
            }
            if let Some(r) = reader {
                r.configure(&mut $o.permissions, &mut $o.hooks, &mut $o.tools)?;
            }
        }};
    }
    if let Some(id) = resume {
        let mut options = ResumeSessionOptions::new(SessionId::new(id));
        options.continue_pending_work = Some(false);
        configure!(options);
        client.resume_session(options).await.map_err(rpc("session.resume"))
    } else {
        let mut options = CreateSessionOptions::default();
        configure!(options);
        client.create_session(options).await.map_err(rpc("session.create"))
    }
}

use crate::gate::{self, Verdict};
use sdk::handler::{ExitPlanModeHandler, ExitPlanModeResult, PermissionHandler, PermissionResult, UserInputHandler, UserInputResponse};
use sdk::hooks::{HookContext, PreToolUseInput, PreToolUseOutput, SessionHooks};

fn field<'a>(input: &'a Value, name: &str) -> Option<&'a str> {
    input[name].as_str().filter(|s| !s.trim().is_empty() && !s.contains('\0'))
}

fn action(name: &str, input: &Value) -> Option<(&'static str, Value)> {
    let v = input.as_object()?;
    if ["requestSandboxBypass", "requestSandboxPermissive", "dangerouslyDisableSandbox", "run_in_background", "detach"]
        .iter()
        .any(|k| v.get(*k).is_some_and(|v| v != false))
        || !input["sandboxPathGrant"].is_null()
    {
        return None;
    }
    Some(match name {
        "bash" if !v.contains_key("cwd") && !v.contains_key("working_directory") && input["mode"] != "async" => {
            ("Bash", json!({"command":field(input,"command")?}))
        }
        "shell" => ("Bash", json!({"command":field(input,"fullCommandText")?})),
        "view" | "read" => ("Read", json!({"file_path":field(input,"path")?})),
        "edit" => {
            ("Edit", json!({"file_path":field(input,"path")?,"old_string":field(input,"old_str")?,"new_string":input["new_str"].as_str()?}))
        }
        "create" => ("Write", json!({"file_path":field(input,"path")?,"content":input["file_text"].as_str()?})),
        "write" => ("Write", json!({"file_path":field(input,"fileName")?,"diff":input["diff"].as_str()?})),
        "leo-leo_run" => ("mcp__leo__leo_run", json!({"code":field(input,"code")?})),
        "mcp" if input["serverName"] == "leo" && matches!(input["toolName"].as_str(), Some("leo_run" | "leo-leo_run")) => {
            ("mcp__leo__leo_run", json!({"code":field(&input["args"],"code")?}))
        }
        "ask_user" if field(input, "question").is_some() => ("AskUserQuestion", input.clone()),
        "exit_plan_mode" => ("ExitPlanMode", input.clone()),
        "skill" => ("Skill", input.clone()),
        _ => return None,
    })
}

fn sandbox(cwd: &str, tokens: &Path, walls: &[PathBuf], reach: &crate::state::Reach, fixing: bool) -> Result<sdk::rpc::SandboxConfig, String> {
    let folder = gate::resolve(Path::new(cwd));
    let mut kept: Vec<_> = [".git", ".claude", ".codex", ".agents", ".copilot", ".mcp.json"].map(|name| folder.join(name)).into();
    kept.extend([crate::state::git_entry(&folder), crate::state::git_common_dir(&folder)].into_iter().flatten().map(|p| gate::resolve(&p)));
    kept.extend(reach.read_only(&[".git"]));
    if fixing {
        kept.extend(crate::git::guarded(cwd));
    }
    let mut hidden = vec![tokens.to_path_buf(), gate::resolve(tokens)];
    hidden.extend_from_slice(walls);
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        hidden.extend(crate::state::SECRETS.map(|name| home.join(name)));
        kept.extend([".cargo", ".rustup"].map(|name| home.join(name)));
    }
    confinement(&hidden, &kept, &reach.open, true)
}

fn confinement(hidden: &[PathBuf], kept: &[PathBuf], repos: &[PathBuf], writable: bool) -> Result<sdk::rpc::SandboxConfig, String> {
    serde_json::from_value(json!({
        "enabled": true,
        "allowBypass": false,
        "allowDevToolAccess": false,
        "addCurrentWorkingDirectory": writable,
        "sandboxMcpServers": false,
        "userPolicy": {
            "filesystem": {"deniedPaths": hidden, "readonlyPaths": kept, "readwritePaths": repos},
            "network": {"allowOutbound": false, "allowLocalNetwork": false},
            "seatbelt": {"keychainAccess": false},
        },
    }))
    .map_err(|e| format!("Copilot sandbox settings: {e}"))
}

async fn billed(client: &Client, session: &Session) -> Result<(), String> {
    let status = client
        .call("session.provider.getSelectedModelUsageStatus", Some(json!({"sessionId":session.id()})))
        .await
        .map_err(rpc("session.provider.getSelectedModelUsageStatus"))?;
    if status["hasCustomProvider"] != false {
        return Err("Copilot could not verify the selected model uses GitHub billing. Disable custom providers.".into());
    }
    Ok(())
}

async fn confined(session: &Session) -> Result<(), String> {
    let rpc_session = session.rpc();
    rpc_session.sandbox().ensure_enforcement_available().await.map_err(rpc("session.sandbox.ensureEnforcementAvailable"))?;
    let state = rpc_session.sandbox().get_state().await.map_err(rpc("session.sandbox.getState"))?;
    if state.disabled_for_session || state.config["enabled"] != true {
        return Err("Copilot's sandbox is not on, so leo will not run it. Update the Copilot CLI.".into());
    }
    Ok(())
}

fn own_plan(home: &Path, session: &str, file: &Path) -> bool {
    gate::resolve(file) == gate::resolve(home).join(".copilot/session-state").join(session).join("plan.md")
}

impl Host {
    fn active(&self) -> bool {
        let st = self.core.lock();
        st.settings.copilot.enabled
            && st.thread(&self.id).is_some_and(|t| {
                t.active_turn(self.turn) && t.provider == Provider::Copilot && t.status != Status::Stopping
            })
    }

    fn configure(
        self: Arc<Self>,
        cwd: &str,
        permissions: &mut sdk::SessionPermissionOptions,
        hooks: &mut sdk::SessionHookOptions,
        interaction: &mut sdk::SessionInteractionOptions,
        tools: &mut sdk::SessionToolOptions,
        mcp: &mut sdk::SessionMcpOptions,
    ) -> Result<(), String> {
        let endpoint = self.core.mcp.get().ok_or("Copilot needs the leo_run MCP endpoint, which failed to start")?;
        let (token, server) = endpoint.copilot_config(&self.id);
        self.bearer.set(token).map_err(|_| "Duplicate leo MCP setup")?;
        mcp.servers = Some([("leo".into(), server)].into_iter().collect());
        tools.available_tools = Some(
            [
                "builtin:view",
                "builtin:skill",
                "builtin:edit",
                "builtin:create",
                "builtin:bash",
                "builtin:ask_user",
                "builtin:exit_plan_mode",
                "mcp:leo-leo_run",
            ]
            .map(String::from)
            .into(),
        );
        let (walls, fixing) = {
            let st = self.core.lock();
            st.thread(&self.id).map(|t| (st.walls(t, self.core.store.dir()), t.fixing())).unwrap_or_default()
        };
        permissions.sandbox = Some(sandbox(cwd, endpoint.dir(), &walls, &self.core.reach(&self.id), fixing)?);
        let _ = self.walls.set(walls);
        hooks.handlers = Some(self.clone());
        permissions.on_request = Some(self.clone());
        interaction.on_user_input_request = Some(self.clone());
        interaction.on_exit_plan_mode_request = Some(self);
        Ok(())
    }

    async fn ask(&self, title: &str, detail: String) -> Option<String> {
        if self.session.get().is_none() || !self.active() || !self.core.lock().may_ask(&self.id) {
            return None;
        }
        let request = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.core.copilot.lock().ok()?.get_mut(&self.id).filter(|a| a.turn == self.turn)?.pending.insert(request.clone(), tx);
        let mut shown = false;
        self.core.edit_turn(&self.id, self.turn, |t| {
            if t.status == Status::Stopping {
                return;
            }
            let mut i = Item::new(Kind::Approval { request, answer: None }, title);
            i.detail = detail;
            t.items.push(i);
            t.status = Status::WaitingApproval;
            shown = true;
        });
        if !shown {
            return None;
        }
        rx.await.ok().flatten().filter(|_| self.active())
    }

    async fn permit(&self, name: &str, raw: &Value, human: bool) -> bool {
        if self.session.get().is_none() || !self.active() {
            return false;
        }
        let Some((tool, mut input)) = action(name, raw) else {
            self.core.edit_turn(&self.id, self.turn, |t| {
                t.items.push(Item::new(
                    Kind::Notice,
                    format!("Copilot blocked an unsupported or malformed action: {}", crate::state::truncate(name, 80)),
                ))
            });
            return false;
        };
        if matches!(tool, "Read" | "Write" | "Edit")
            && let (Some(session), Some(file), Some(home)) = (self.session.get(), field(&input, "file_path"), std::env::var_os("HOME"))
            && own_plan(Path::new(&home), session.as_ref(), Path::new(file))
        {
            return true;
        }
        let walls = self.walls.get_or_init(|| {
            let st = self.core.lock();
            st.thread(&self.id).map(|t| st.walls(t, self.core.store.dir())).unwrap_or_default()
        });
        let (mut t, cwd) = {
            let st = self.core.lock();
            let Some(t) = st.thread(&self.id) else { return false };
            (t.summary(), thread_dir(&st, t))
        };
        t.scout |= self.planning.load(Ordering::Acquire);
        if cwd.is_empty()
            || (!raw["resolvedWorkingDirectory"].is_null()
                && field(raw, "resolvedWorkingDirectory").is_none_or(|d| gate::resolve(Path::new(d)) != gate::resolve(Path::new(&cwd))))
        {
            return false;
        }
        if let Some(file) = field(&input, "file_path") {
            if file.starts_with('~') {
                return false;
            }
            let file = Path::new(&cwd).join(file);
            let real = gate::resolve(&file);
            if walls.iter().any(|wall| real.starts_with(wall)) || self.core.mcp.get().is_some_and(|m| real.starts_with(gate::resolve(m.dir()))) {
                return false;
            }
            if (!raw["resolvedPath"].is_null()
                && field(raw, "resolvedPath").is_none_or(|p| gate::resolve(Path::new(p)) != gate::resolve(&file)))
                || (!raw["fileEdits"].is_null() && !raw["fileEdits"].is_array())
                || raw["fileEdits"].as_array().is_some_and(|edits| {
                    edits.iter().any(|e| {
                        (e["before"].is_null() && e["after"].is_null())
                            || ["before", "after"]
                                .iter()
                                .any(|k| !e[*k].is_null() && field(&e[*k], "path").is_none_or(|p| Path::new(&cwd).join(p) != file))
                    })
                })
            {
                return false;
            }
            input["file_path"] = json!(file);
        }
        let cmd = input["command"].as_str().unwrap_or_default();
        let verdict = gate::judge_for(&t, tool, &input, gate::Bounds::new(&cwd, &self.core.reach(&self.id).open));
        let free = self.core.lock().runs_free(&self.id);
        let foreign = gate::foreign_guard(tool == "Bash" && self.core.runs_foreign_code(&self.id), free, cmd, &cwd);
        match gate::settle(verdict, free).max(foreign).max(gate::publish_guard(&t, tool, cmd)).max(gate::fix_guard(&t, tool, &input, &cwd)) {
            Verdict::Block(why) => {
                self.core
                    .edit_turn(&self.id, self.turn, |t| t.items.push(Item::new(Kind::Notice, format!("Copilot blocked {tool}: {why}"))));
                false
            }
            Verdict::Allow if !human => self.active(),
            _ => self.ask(&format!("Allow {tool}?"), if tool == "Bash" { cmd.into() } else { input.to_string() }).await.is_some(),
        }
    }
}

#[async_trait::async_trait]
impl PermissionHandler for Host {
    async fn handle(&self, session: SessionId, _: sdk::RequestId, data: sdk::PermissionRequestData) -> PermissionResult {
        use sdk::PermissionRequestKind as K;
        let name = match data.kind {
            Some(K::Read) => "read",
            Some(K::Write) => "write",
            Some(K::Shell) => "shell",
            Some(K::Mcp) => "mcp",
            _ => return PermissionResult::reject(Some("leo does not allow this Copilot permission".into())),
        };
        let raw = Value::from(&data);
        if self.session.get() == Some(&session)
            && !data.host_auto_approval_allowed()
            && raw.get("kind").is_none_or(|k| k == name)
            && self.permit(name, &raw, true).await
        {
            PermissionResult::approve_once()
        } else {
            PermissionResult::reject(Some("Denied by leo's tool gate".into()))
        }
    }
}

#[async_trait::async_trait]
impl SessionHooks for Host {
    async fn on_pre_tool_use(&self, input: PreToolUseInput, ctx: HookContext) -> Option<PreToolUseOutput> {
        let (cwd, worker) = {
            let st = self.core.lock();
            st.thread(&self.id).map(|t| (thread_dir(&st, t), t.is_worker())).unwrap_or_default()
        };
        if self.session.get() != Some(&ctx.session_id)
            || ctx.session_id != input.session_id.as_str()
            || !matches!(input.tool_name.as_str(), "view" | "skill" | "edit" | "create" | "bash" | "ask_user" | "exit_plan_mode" | "leo-leo_run")
            || gate::resolve(&input.working_directory) != gate::resolve(Path::new(&cwd))
            || !self.permit(&input.tool_name, &input.tool_args, false).await
        {
            return Some(PreToolUseOutput {
                permission_decision: Some("deny".into()),
                permission_decision_reason: Some("Denied by leo's tool gate".into()),
                ..Default::default()
            });
        }
        let modified_args = if worker && input.tool_name == "bash" { crate::compact::worker_input(&cwd, &input.tool_args) } else { None };
        Some(PreToolUseOutput { modified_args, permission_decision: Some("allow".into()), ..Default::default() })
    }
}

#[async_trait::async_trait]
impl UserInputHandler for Host {
    async fn handle(
        &self,
        session: SessionId,
        _: Option<sdk::RequestId>,
        question: String,
        choices: Option<Vec<String>>,
        allow_freeform: Option<bool>,
    ) -> Option<UserInputResponse> {
        if self.session.get() != Some(&session) || question.trim().is_empty() {
            return None;
        }
        let options = choices.unwrap_or_default().into_iter().map(|s| (s, String::new())).collect();
        let q = Question { id: "copilot".into(), question, options, multi: false };
        let answer = self.ask(QUESTION, serde_json::to_string(&[&q]).ok()?).await?;
        let was_freeform = !q.options.iter().any(|(s, _)| s == &answer);
        (!was_freeform || allow_freeform != Some(false)).then_some(UserInputResponse { answer, was_freeform })
    }
}

#[async_trait::async_trait]
impl ExitPlanModeHandler for Host {
    async fn handle(&self, session: SessionId, _: Option<sdk::RequestId>, data: sdk::ExitPlanModeData) -> ExitPlanModeResult {
        let plan = data.plan_content.filter(|p| !p.trim().is_empty()).unwrap_or(data.summary);
        let approved = self.session.get() == Some(&session)
            && self.planning.load(Ordering::Acquire)
            && self.core.lock().thread(&self.id).is_some_and(|t| !t.scout)
            && !plan.trim().is_empty()
            && data.actions.iter().any(|a| a == "interactive")
            && self.ask("Leave plan mode?", plan).await.is_some();
        if approved {
            self.planning.store(false, Ordering::Release);
        }
        ExitPlanModeResult { approved, selected_action: approved.then(|| "interactive".into()), feedback: None }
    }
}

fn tier(t: &Thread) -> sdk::session_events::AutoTier {
    use sdk::session_events::AutoTier;
    match t.tier.as_deref() {
        Some("small") if t.is_worker() => AutoTier::Efficiency,
        Some("large") if t.is_worker() => AutoTier::Intelligence,
        _ => AutoTier::Balance,
    }
}

fn event(store: &crate::store::Store, t: &mut Thread, kind: &str, d: &Value) -> Result<(), String> {
    let required = |key: &str| field(d, key).ok_or_else(|| format!("Copilot {kind} omitted {key}"));
    match kind {
        "assistant.message_delta" | "assistant.message" => {
            let id = required("messageId")?;
            let delta = kind.ends_with("_delta");
            let content = d[if delta { "deltaContent" } else { "content" }].as_str().ok_or("Copilot message missing content")?;
            if let Some(i) = t.item_mut(id).filter(|i| i.kind == Kind::Assistant) {
                if delta {
                    i.text.push_str(content);
                } else {
                    i.text = content.into();
                    i.done = true;
                }
            } else if !content.is_empty() {
                let mut i = Item::new(Kind::Assistant, content);
                i.id = id.into();
                i.done = !delta;
                t.items.push(i);
            }
        }
        "assistant.usage" => {
            if d["isByok"] == true {
                return Err("Copilot unexpected BYOK usage. Check CLI provider configuration.".into());
            }
            let model = field(d, "responseModel").filter(|s| *s != "auto").unwrap_or(required("model")?);
            if model != "auto" && !t.served_models.iter().any(|m| m == model) {
                t.served_models.push(model.into());
                t.items.push(Item::new(Kind::Notice, format!("Copilot used {model}")));
            }
            let count = |key: &str| d[key].as_u64().unwrap_or_default();
            let cache_read = count("cacheReadTokens");
            let uncached = count("inputTokens").saturating_sub(cache_read);
            let cache_write = count("cacheWriteTokens").min(uncached);
            let tokens = Tokens {
                input: uncached - cache_write,
                cache_read,
                cache_write,
                output: count("outputTokens"),
                thinking: count("reasoningTokens"),
                ..Default::default()
            };
            t.usage.input = t.usage.input.saturating_add(uncached);
            t.usage.cached = t.usage.cached.saturating_add(cache_read);
            t.usage.output = t.usage.output.saturating_add(tokens.output);
            if let Some(session) = &t.session && tokens.total() > 0 {
                store.record_copilot_usage(&Row {
                    provider: Provider::Copilot, session: session.clone(), at: unix_now(),
                    model: model.into(), tokens, pricing: Default::default(),
                });
            }
        }
        "session.usage_info" => {
            t.context_window = d["tokenLimit"].as_u64().filter(|n| *n > 0).ok_or("Copilot session.usage_info missing tokenLimit")?;
            t.context_tokens = d["currentTokens"].as_u64().ok_or("Copilot session.usage_info missing currentTokens")?;
        }
        "tool.execution_start" => {
            let name = required("toolName")?;
            if let Some((name, args)) = action(name, &d["arguments"]) {
                let mut i = Item::new(Kind::Tool, crate::claude::tool_summary(name, &args));
                i.id = required("toolCallId")?.into();
                i.done = false;
                t.items.push(i);
            }
        }
        "tool.execution_complete" => {
            if let Some(i) = t.item_mut(required("toolCallId")?).filter(|i| i.kind == Kind::Tool) {
                let failed = if d["success"] == true { "" } else { "[tool failed]\n" };
                i.detail = format!(
                    "{failed}{}",
                    crate::state::truncate(d["result"]["content"].as_str().or(d["error"]["message"].as_str()).unwrap_or_default(), 8192)
                );
                i.done = true;
            } else if d["success"] == true {
                return Err("Copilot ran a tool leo does not allow. Turn stopped.".into());
            }
        }
        "session.error" => {
            return Err(format!(
                "Copilot session.error: {} (code {}, HTTP {}, request {})",
                required("errorType")?,
                d["errorCode"],
                d["statusCode"],
                d["serviceRequestId"]
            ));
        }
        "session.model_change" if t.model != "copilot:auto" && t.model.strip_prefix("copilot:") != Some(required("newModel")?) => {
            return Err("Copilot changed a pinned model without approval".into());
        }
        "session.compaction_complete" if d["success"] == true => {
            t.reset_context();
            t.items.push(Item::new(Kind::Notice, COMPACTED));
        }
        "session.auto_tier_switch_failed" => return Err(format!("Copilot Auto tier switch failed ({})", d["reason"])),
        _ => {}
    }
    Ok(())
}

impl Host {
    async fn compact(&self, session: &Session) -> Result<(), String> {
        let rpc_session = session.rpc();
        let done = timeout(COMPACT_LIMIT, rpc_session.history().compact())
            .await
            .map_err(|_| "Copilot did not finish compacting in time")?
            .map_err(rpc("session.history.compact"))?;
        if !done.success {
            return Err("Copilot could not compact".into());
        }
        self.core.edit_turn(&self.id, self.turn, |t| {
            t.reset_context();
            if let Some(now) = &done.context_window {
                t.context_tokens = now.current_tokens.max(0) as u64;
                t.context_window = now.token_limit.max(0) as u64;
            }
            t.items.push(Item::new(Kind::Notice, COMPACTED));
        });
        let _ = timeout(Duration::from_secs(3), session.disconnect()).await;
        Ok(())
    }

    async fn turn(
        self: &Arc<Self>,
        client: &Client,
        login: String,
        t: &Thread,
        cwd: &str,
        text: Option<&str>,
        images: &[String],
    ) -> Result<(), String> {
        let model = t
            .model
            .strip_prefix("copilot:")
            .filter(|s| !s.is_empty() && !s.contains(['/', ':']))
            .ok_or("Copilot needs a model selected in the Copilot picker")?;
        let unbound = t.on_borrowed_session() && t.copilot_account.is_none();
        if t.session.is_some() && !unbound && t.copilot_account.as_ref() != Some(&login) {
            return Err("Copilot account changed. Start a new thread or sign back in to the original account.".into());
        }
        if text.is_none() && t.session.is_none() {
            return Err("Copilot has nothing to compact yet".into());
        }
        let setup = async {
            let session = open(client, Some(self.clone()), None, t.session.clone(), cwd, model).await?;
            confined(&session).await?;
            let current = session.rpc().model().get_current().await.map_err(rpc("session.model.getCurrent"))?;
            if current.model_id.as_deref() != Some(model) {
                return Err(format!("Copilot requested {model}, session.model.getCurrent returned {:?}", current.model_id));
            }
            billed(client, &session).await?;
            let q = account(client, &session, login.clone()).await.inspect_err(|e| {
                remember(&self.core, Err(e.clone()));
            })?;
            let tier = tier(t);
            let switch = model == "auto" && q.tiers.iter().any(|id| id == tier.as_str()) && current.auto_tier.as_ref() != Some(&tier);
            let verified = q.models.iter().any(|(id, _)| id == &t.model);
            let vision = q.vision.iter().any(|id| id == model);
            if let Some(&window) = q.windows.get(model) {
                self.core.edit_turn(&self.id, self.turn, |t| t.context_window = window);
            }
            let consent = self.core.lock().settings.copilot_overage.clone();
            let admission = q.admit(t.interactive_turn == Some(self.turn) && !t.is_worker() && !t.harness.self_started, consent.as_deref());
            let low = q.left <= if t.harness.self_started || t.harness.pokes > 0 { 10.0 } else { 5.0 }
                && (t.is_worker() || t.interactive_turn != Some(self.turn));
            let effort = q.effort(model, t.run_effort().map(String::as_str), t.session.is_some());
            remember(&self.core, Ok(q));
            admission?;
            if low {
                return Err("Copilot monthly allowance is below the unattended threshold. Work stopped.".into());
            }
            if !verified {
                return Err(format!("Copilot did not list {model} for {login}. Pick another model or Copilot Auto."));
            }
            if !images.is_empty() && !vision {
                return Err(format!("Copilot did not advertise vision for {model}. Choose a vision model."));
            }
            if switch {
                let changed = session.set_auto_tier(Some(tier.clone())).await.map_err(rpc("session.model.switchAutoTier"))?;
                if ![changed.activating_auto_tier, changed.effective_auto_tier, changed.pending_auto_tier].contains(&Some(tier)) {
                    return Err(format!("Copilot did not accept the Auto tier: {:?}", changed.status));
                }
            }
            set_effort(&session, effort).await?;
            Ok(session)
        };
        let session = timeout(WAIT, setup).await.map_err(|_| {
            let why = "Copilot session setup or quota timed out after 30s".to_string();
            remember(&self.core, Err(why.clone()));
            why
        })??;
        if !self.active() {
            return Err("Copilot turn cancelled before dispatch".into());
        }
        self.core.edit_turn(&self.id, self.turn, |t| {
            t.session = Some(session.id().to_string());
            t.copilot_account = Some(login.clone());
        });
        self.core.checkpoint(&self.id);
        let Some(text) = text else { return self.compact(&session).await };
        let text = if self.custom { timeout(WAIT, with_skill(&session, t.handoff.as_deref(), text)).await.map_err(|_| "Copilot skill lookup timed out")?? } else { text.into() };
        let mut message = sdk::MessageOptions::new(text);
        message.agent_mode = Some(if self.planning.load(Ordering::Acquire) { sdk::AgentMode::Plan } else { sdk::AgentMode::Interactive });
        if !images.is_empty() {
            message.attachments =
                Some(images.iter().map(|p| sdk::Attachment::File { path: p.into(), display_name: None, line_range: None }).collect());
        }
        let mut events = session.subscribe();
        self.session.set(session.id().clone()).map_err(|_| "Duplicate Copilot dispatch")?;
        timeout(WAIT, session.send(message)).await.map_err(|_| "Copilot session.send timed out")?.map_err(rpc("session.send"))?;
        let (tx, mut steering) = mpsc::channel(8);
        if let Some(a) = self.core.copilot.lock().unwrap().get_mut(&self.id).filter(|a| a.turn == self.turn) {
            a.steering = Some(tx);
        }
        let closed = client.connection_closed();
        let mut seen = HashSet::new();
        let mut replied = false;
        let mut named = false;
        loop {
            let e = tokio::select! {
                biased;
                _=closed.cancelled()=>{
                    let why = "Copilot stdio closed before session.idle".to_string();
                    if self.active(){remember(&self.core, Err(why.clone()));}
                    return Err(why)
                },
                result=events.recv()=>result.map_err(|e|format!("Copilot event stream stopped: {e:?}"))?,
                Some(Steer { message, sent }) = steering.recv() => {
                    if !self.active() {
                        return Err("Copilot turn stopped".into());
                    }
                    let result = timeout(WAIT, session.send(message)).await
                        .map_err(|_| "Copilot steering timed out".to_string())
                        .and_then(|r| r.map(drop).map_err(rpc("steer")));
                    let _ = sent.send(result);
                    continue;
                },
                _=tokio::time::sleep(Duration::from_millis(250))=>{
                    if self.active(){continue}
                    let _=timeout(Duration::from_secs(2),session.abort()).await;
                    return Err("Copilot turn stopped".into())
                }
            };
            let d = &e.data;
            if !seen.insert(e.id) {
                continue;
            }
            if e.event_type == "session.idle" {
                drop(steering);
                self.core.edit_turn(&self.id, self.turn, |t| t.usage.turns = t.usage.turns.saturating_add(1));
                let aborted = d["aborted"] == true;
                if !replied && !aborted {
                    return Err("Copilot session.idle arrived without an assistant reply".into());
                }
                if !aborted && !named {
                    return Err("Copilot omitted the actual model in assistant.usage. Independent review is unavailable.".into());
                }
                let refreshed = timeout(WAIT, account(client, &session, login))
                    .await
                    .unwrap_or_else(|_| Err("Copilot post-turn quota refresh timed out".into()));
                if let Err(e) = &refreshed {
                    self.core.edit_turn(&self.id, self.turn, |t| t.items.push(Item::new(Kind::Notice, e)));
                }
                remember(&self.core, refreshed);
                let _ = timeout(Duration::from_secs(3), session.disconnect()).await;
                return Ok(());
            }
            if e.event_type == "assistant.message" && field(d, "content").is_some() {
                replied = true;
            }
            if e.event_type == "tool.execution_complete" {
                let paths: Vec<_> =
                    d["fileEdits"].as_array().into_iter().flatten().filter_map(|x| field(x, "path").map(String::from)).collect();
                if !paths.is_empty() {
                    self.core.record_touched(&self.id, self.turn, &paths);
                }
            }
            let mut result = Ok(());
            if !self.core.edit_turn(&self.id, self.turn, |t| result = event(&self.core.store, t, &e.event_type, d)) {
                return Err("Copilot turn expired".into());
            }
            if let Err(why) = &result
                && e.event_type == "session.error"
                && matches!(field(d, "errorType"), Some("authentication" | "authorization" | "quota" | "rate_limit"))
            {
                remember(&self.core, Err(why.clone()));
            }
            result?;
            named |= e.event_type == "assistant.usage" && ["responseModel", "model"].iter().any(|k| field(d, k).is_some_and(|m| m != "auto"));
            if e.event_type == "session.usage_info" {
                self.core.warn_context(&self.id, self.turn);
            }
        }
    }
}

fn request<'a>(handoff: Option<&str>, text: &'a str) -> &'a str {
    handoff.and_then(|h| text.strip_prefix(h)).map_or(text, str::trim_start)
}

fn planning(t: &Thread, handoff: Option<&str>, text: &str) -> bool {
    t.scout || request(handoff, text).starts_with("/plan ")
}

fn slash(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    Some((name, args.trim_start()))
}

fn invocable<'a>(skills: &'a [sdk::rpc::Skill], name: &str) -> Option<&'a sdk::rpc::Skill> {
    skills.iter().find(|s| s.enabled && s.user_invocable && s.command_name.as_deref().unwrap_or(&s.name) == name)
}

async fn with_skill(session: &Session, handoff: Option<&str>, text: &str) -> Result<String, String> {
    let asked = request(handoff, text);
    let Some((name, args)) = slash(asked) else { return Ok(text.into()) };
    let rpc_session = session.rpc();
    rpc_session.skills().ensure_loaded().await.map_err(rpc("session.skills.ensureLoaded"))?;
    let listed = rpc_session.skills().list().await.map_err(rpc("session.skills.list"))?;
    if invocable(&listed.skills, name).is_none() {
        return Ok(text.into());
    }
    let call = sdk::rpc::CommandsInvokeRequest { name: name.into(), input: (!args.is_empty()).then(|| args.into()), ..Default::default() };
    match rpc_session.commands().invoke(call).await.map_err(rpc("session.commands.invoke"))? {
        sdk::rpc::SlashCommandInvocationResult::AgentPrompt(p) => Ok(format!("{}{}", &text[..text.len() - asked.len()], p.prompt)),
        _ => Err(format!("Copilot did not run the skill /{name}")),
    }
}

pub fn send(core: &Arc<Core>, id: &str, turn: u64, text: &str, images: &[String], compact: bool) -> Result<(), String> {
    let (t, cwd, plan) = {
        let st = core.lock();
        let Some(t) = st.thread(id).filter(|t| t.active_turn(turn)) else { return Ok(()) };
        (t.summary(), thread_dir(&st, t), planning(t, t.handoff.as_deref(), text))
    };
    if cwd.is_empty() {
        return Err("Copilot project folder is missing".into());
    }
    let host = Arc::new(Host {
        core: core.clone(),
        id: id.into(),
        turn,
        session: OnceLock::new(),
        bearer: OnceLock::new(),
        walls: OnceLock::new(),
        planning: AtomicBool::new(plan),
        custom: !t.walled && !t.fixing() && !core.runs_foreign_code(id),
    });
    let mut connected = false;
    let result = binary(core).and_then(|path| {
        run(&path, Some(core), Some(&host), async |client, login| {
            connected = true;
            host.turn(client, login, &t, &cwd, (!compact).then_some(text), images).await
        })
    });
    if let (Some(endpoint), Some(token)) = (core.mcp.get(), host.bearer.get()) {
        endpoint.forget(token);
    }
    if core.lock().thread(id).is_some_and(|t| t.status == Status::Stopping) {
        core.end_turn(id, turn, TurnEnd::Stopped(None));
    } else if let Err(e) = result {
        if !connected {
            remember(core, Err(e.clone()));
        }
        return Err(e);
    } else {
        core.end_turn(id, turn, TurnEnd::Completed(None));
    }
    Ok(())
}

pub struct Once<'a> {
    pub folder: Option<&'a str>,
    pub walls: &'a [PathBuf],
    pub model: &'a str,
    pub effort: &'a str,
    pub small: bool,
    pub attended: bool,
    pub limit: Duration,
}

struct Reader {
    folder: Option<PathBuf>,
    hidden: Vec<PathBuf>,
    session: OnceLock<SessionId>,
}

fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |path: &Path| std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()));
    id(a).is_some_and(|a| id(b) == Some(a))
}

impl Reader {
    fn new(folder: Option<&Path>, home: Option<&Path>, tokens: &Path) -> Result<Self, String> {
        let folder =
            folder.map(|f| f.canonicalize().map_err(|e| format!("Copilot could not open the project folder: {e}"))).transpose()?;
        let hidden = crate::core::off_limits(home, folder.as_deref().unwrap_or(Path::new("/")), Some(tokens));
        Ok(Self { folder, hidden, session: OnceLock::new() })
    }

    fn allows(&self, name: &str, args: &Value) -> bool {
        let Some(folder) = &self.folder else { return false };
        let Some(("Read", input)) = (name == "view").then(|| action(name, args)).flatten() else { return false };
        let Some(path) = input["file_path"].as_str() else { return false };
        if path.starts_with('~') || Path::new(path).components().any(|c| c == Component::ParentDir) {
            return false;
        }
        folder.join(path).canonicalize().is_ok_and(|real| {
            real.starts_with(folder) && !real.ancestors().any(|a| self.hidden.iter().any(|h| same_file(a, h)))
        })
    }

    fn configure(
        self: Arc<Self>,
        permissions: &mut sdk::SessionPermissionOptions,
        hooks: &mut sdk::SessionHookOptions,
        tools: &mut sdk::SessionToolOptions,
    ) -> Result<(), String> {
        tools.available_tools = Some(self.folder.iter().map(|_| "builtin:view".into()).collect());
        permissions.sandbox = Some(confinement(&self.hidden, self.folder.as_slice(), &[], false)?);
        hooks.handlers = Some(self.clone());
        permissions.on_request = Some(self);
        Ok(())
    }

    async fn answer(
        &self,
        core: &Core,
        client: &Client,
        session: &Session,
        login: String,
        once: &Once<'_>,
        prompt: &str,
    ) -> Result<String, String> {
        let model = model_id(once.model);
        let setup = async {
            confined(session).await?;
            billed(client, session).await?;
            let current = session.rpc().model().get_current().await.map_err(rpc("session.model.getCurrent"))?;
            if current.model_id.as_deref() != Some(model) {
                return Err(format!("Copilot requested {model}, session.model.getCurrent returned {:?}", current.model_id));
            }
            let q = account(client, session, login).await.inspect_err(|e| {
                remember(core, Err(e.clone()));
            })?;
            let consent = core.lock().settings.copilot_overage.clone();
            let admission = q.admit(once.attended, consent.as_deref());
            let low = !once.attended && q.left <= 10.0;
            let verified = q.models.iter().any(|(id, _)| id.strip_prefix("copilot:") == Some(model));
            let efficiency = sdk::session_events::AutoTier::Efficiency;
            let cheaper = once.small && model == "auto" && q.tiers.iter().any(|id| id == efficiency.as_str());
            let effort = q.effort(model, Some(once.effort), false);
            remember(core, Ok(q));
            admission?;
            if low {
                return Err("Copilot monthly allowance is below the unattended threshold.".into());
            }
            if !verified {
                return Err(format!("Copilot did not list {model}. Pick another model or Copilot Auto."));
            }
            if cheaper {
                session.set_auto_tier(Some(efficiency)).await.map_err(rpc("session.model.switchAutoTier"))?;
            }
            set_effort(session, effort).await
        };
        timeout(WAIT, setup).await.map_err(|_| "Copilot session setup or quota timed out after 30s")??;
        let mut events = session.subscribe();
        self.session.set(session.id().clone()).map_err(|_| "Duplicate Copilot dispatch")?;
        let mut message = sdk::MessageOptions::new(prompt);
        message.agent_mode = Some(sdk::AgentMode::Interactive);
        timeout(WAIT, session.send(message)).await.map_err(|_| "Copilot session.send timed out")?.map_err(rpc("session.send"))?;
        let mut scratch = State::default();
        let heard = crate::core::blank_thread(&mut scratch, "", Provider::Copilot, &format!("copilot:{model}"), None);
        heard.session = Some(session.id().to_string());
        let mut seen = HashSet::new();
        loop {
            let e = events.recv().await.map_err(|e| format!("Copilot event stream stopped: {e:?}"))?;
            if !seen.insert(e.id) {
                continue;
            }
            match e.event_type.as_str() {
                "session.idle" if e.data["aborted"] == true => return Err("Copilot stopped before answering".into()),
                "session.idle" => {
                    let reply = heard.items.iter().rev().find(|i| i.kind == Kind::Assistant);
                    return reply.map(|i| i.text.clone()).ok_or_else(|| "Copilot answered with no text".into());
                }
                "tool.execution_start" if !self.allows(field(&e.data, "toolName").unwrap_or_default(), &e.data["arguments"]) => {}
                kind => event(&core.store, heard, kind, &e.data)?,
            }
        }
    }
}

#[async_trait::async_trait]
impl PermissionHandler for Reader {
    async fn handle(&self, _: SessionId, _: sdk::RequestId, _: sdk::PermissionRequestData) -> PermissionResult {
        PermissionResult::reject(Some("This Copilot run is read-only".into()))
    }
}

#[async_trait::async_trait]
impl SessionHooks for Reader {
    async fn on_pre_tool_use(&self, input: PreToolUseInput, ctx: HookContext) -> Option<PreToolUseOutput> {
        let allow = self.session.get() == Some(&ctx.session_id)
            && ctx.session_id == input.session_id.as_str()
            && input.working_directory.canonicalize().ok() == self.folder
            && self.allows(&input.tool_name, &input.tool_args);
        Some(PreToolUseOutput {
            permission_decision: Some(if allow { "allow" } else { "deny" }.into()),
            permission_decision_reason: (!allow).then(|| "This run can only read files in the project folder".into()),
            ..Default::default()
        })
    }
}

fn model_id(chosen: &str) -> &str {
    chosen.strip_prefix("copilot:").filter(|s| !s.is_empty() && !s.contains(['/', ':'])).unwrap_or("auto")
}

pub fn read_only(core: &Core, once: Once, prompt: &str, wanted: &dyn Fn() -> bool) -> Result<String, String> {
    let path = binary(core)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut reader = Reader::new(once.folder.map(Path::new), home.as_deref(), &core.store.dir().join("mcp"))?;
    reader.hidden.extend_from_slice(once.walls);
    let reader = Arc::new(reader);
    let cwd = reader.folder.clone().unwrap_or_else(std::env::temp_dir);
    let cwd = cwd.to_str().ok_or("Copilot needs a UTF-8 folder path")?;
    let model = model_id(once.model);
    run(&path, Some(core), None, async |client, login| {
        let session = timeout(WAIT, open(client, None, Some(reader.clone()), None, cwd, model))
            .await
            .map_err(|_| "Copilot session setup timed out after 30s")??;
        let closed = client.connection_closed();
        let answer = tokio::select! {
            answer = reader.answer(core, client, &session, login, &once, prompt) => answer,
            _ = closed.cancelled() => Err("Copilot stdio closed before session.idle".into()),
            _ = tokio::time::sleep(once.limit) => Err(format!("Copilot timed out after {} s", once.limit.as_secs())),
            _ = async { while wanted() { tokio::time::sleep(Duration::from_millis(100)).await } } => Err("Copilot was cancelled".into()),
        };
        if answer.is_err() {
            let _ = timeout(Duration::from_secs(2), session.abort()).await;
        }
        let _ = timeout(Duration::from_secs(3), session.disconnect()).await;
        let _ = timeout(Duration::from_secs(3), client.delete_session(session.id())).await;
        answer
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;

    #[test]
    fn a_read_only_run_reads_the_project_and_nothing_else() {
        use std::os::unix::fs::symlink;
        let dir = TestDir::new();
        let (home, project) = (dir.0.join("home"), dir.0.join("project"));
        for folder in [home.join(".ssh"), project.join("src")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        for file in [home.join(".ssh/id"), home.join("notes"), project.join(".env"), project.join("src/a.rs")] {
            std::fs::write(file, "x").unwrap();
        }
        symlink(home.join("notes"), project.join("escape")).unwrap();
        symlink(&home, project.join("outside")).unwrap();
        let reader = |folder: &Path| {
            let mut r = Reader::new(Some(folder), Some(&home), &dir.0.join("mcp")).unwrap();
            r.session = OnceLock::from(SessionId::new("test"));
            r
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let hook = |r: &Reader, session: &str, cwd: &Path, name: &str, args: Value| {
            let input: PreToolUseInput =
                serde_json::from_value(json!({"sessionId":session,"timestamp":0.0,"cwd":cwd,"toolName":name,"toolArgs":args})).unwrap();
            rt.block_on(r.on_pre_tool_use(input, HookContext { session_id: SessionId::new("test") })).unwrap().permission_decision.unwrap()
        };
        let r = reader(&project);
        let real = project.canonicalize().unwrap();
        let view = |path: &str| hook(&r, "test", &real, "view", json!({ "path": path }));
        assert_eq!(view("src/a.rs"), "allow");
        assert_eq!(view(real.join("src/a.rs").to_str().unwrap()), "allow");
        assert_eq!(view("src"), "allow");
        for path in [".env", ".ENV", "escape", "outside/.ssh/id", "outside/notes", "src/../../home/notes", "~/notes", "/etc/hosts", "missing", " "] {
            assert_eq!(view(path), "deny", "{path}");
        }
        assert_eq!(view(home.join("notes").to_str().unwrap()), "deny");
        for name in ["bash", "shell", "edit", "create", "write", "grep", "task", "web_fetch", "leo-leo_run", "ask_user", "exit_plan_mode", "mystery"] {
            let args = json!({"path":"src/a.rs","command":"cat src/a.rs","fullCommandText":"cat src/a.rs","old_str":"x","new_str":"y","file_text":"y","fileName":"src/a.rs","diff":"y","code":"return 1","question":"?"});
            assert_eq!(hook(&r, "test", &real, name, args), "deny", "{name}");
        }
        assert_eq!(hook(&r, "test", &real, "view", json!({"path":"src/a.rs","requestSandboxBypass":true})), "deny");
        assert_eq!(hook(&r, "other", &real, "view", json!({"path":"src/a.rs"})), "deny");
        assert_eq!(hook(&r, "test", &home, "view", json!({"path":"notes"})), "deny");
        let at_home = reader(&home);
        let real_home = home.canonicalize().unwrap();
        assert_eq!(hook(&at_home, "test", &real_home, "view", json!({"path":"notes"})), "allow");
        assert_eq!(hook(&at_home, "test", &real_home, "view", json!({"path":".ssh/id"})), "deny");
        assert_eq!(hook(&at_home, "test", &real_home, "view", json!({"path":".SSH/id"})), "deny");
        let mut bare = Reader::new(None, Some(&home), &dir.0.join("mcp")).unwrap();
        bare.session = OnceLock::from(SessionId::new("test"));
        assert_eq!(hook(&bare, "test", &real, "view", json!({"path":"src/a.rs"})), "deny");
        let sandboxed = serde_json::to_value(confinement(&r.hidden, r.folder.as_slice(), &[], false).unwrap()).unwrap();
        assert_eq!(sandboxed["addCurrentWorkingDirectory"], json!(false));
        assert!(sandboxed["userPolicy"]["filesystem"]["deniedPaths"].as_array().unwrap().contains(&json!(home.join(".ssh"))));
    }

    #[test]
    fn a_copilot_turn_retries_and_a_spent_worker_can_move_to_copilot() {
        let h = host();
        h.core.end_turn(&h.id, h.turn, TurnEnd::Failed("Copilot session.error: query (HTTP 503)".into()));
        {
            let st = h.core.lock();
            let t = st.thread(&h.id).unwrap();
            assert_eq!(t.status, Status::Running);
            assert!(t.items.iter().any(|i| i.kind == Kind::Notice && i.text.contains("Retrying")));
        }
        h.core.stop(&h.id);
        h.core.update(|st| {
            st.settings.copilot.path = "/nonexistent/copilot".into();
            st.settings.codex.enabled = false;
            st.settings.agy.enabled = false;
            st.settings.auto_switch = true;
            st.settings.provider_order = vec![Provider::Claude, Provider::Copilot];
            st.copilot = Some(quota());
        });
        let project = h.core.lock().thread(&h.id).unwrap().project.clone();
        let worker = h.core.new_thread(&project, Provider::Claude, "claude-haiku-5-5", Some(&h.id));
        let turn = h.core.prepare_send(&worker, "go", vec![]).unwrap().1;
        h.core.end_turn(&worker, turn, TurnEnd::Failed("Usage limit reached".into()));
        assert_eq!(h.core.lock().thread(&worker).unwrap().provider, Provider::Copilot);
    }

    #[tokio::test]
    async fn a_walled_thread_cannot_view_or_edit_another_project() {
        let h = host();
        let other = TestDir::new();
        std::fs::create_dir_all(&other.0).unwrap();
        std::fs::write(other.0.join("notes"), "n").unwrap();
        h.core.open_project(other.0.to_str().unwrap());
        let theirs = json!({"path": other.0.join("notes")});
        h.core.edit(&h.id, |t| t.walled = true);
        assert!(h.permit("view", &json!({"path": "notes"}), false).await);
        assert!(!h.permit("view", &theirs, false).await);
        let config = serde_json::to_value(sandbox("/tmp", &other.0, &[other.0.join("wall")], &Default::default(), true).unwrap()).unwrap();
        assert!(config["userPolicy"]["filesystem"]["deniedPaths"].as_array().unwrap().contains(&json!(other.0.join("wall"))));
    }

    #[test]
    fn the_sandbox_closes_developer_folders_and_secrets() {
        let dir = TestDir::new();
        let config = serde_json::to_value(sandbox(dir.0.to_str().unwrap(), &dir.0, &[], &Default::default(), false).unwrap()).unwrap();
        assert_eq!((&config["allowDevToolAccess"], &config["allowBypass"]), (&json!(false), &json!(false)));
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        let listed = |key: &str, path: &str| config["userPolicy"]["filesystem"][key].as_array().unwrap().contains(&json!(home.join(path)));
        assert!(listed("deniedPaths", ".cargo/credentials.toml") && listed("deniedPaths", ".ssh") && listed("readonlyPaths", ".cargo"));
    }

    fn host() -> Host {
        let dir = TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        core.update(|st| st.settings.copilot.enabled = true);
        let id = core.new_thread(&project, Provider::Copilot, "copilot:auto", None);
        let turn = core.prepare_send(&id, "hello", vec![]).unwrap().1;
        Host { core, id, turn, session: OnceLock::from(SessionId::new("test")), bearer: OnceLock::new(), walls: OnceLock::new(), planning: AtomicBool::new(false), custom: true }
    }

    fn quota() -> Account {
        Account {
            login: "me@github.com".into(),
            models: auto(),
            credits: true,
            reset: unix_now() + 7200,
            left: 50.0,
            observed: unix_now(),
            paid: false,
            unverified: None,
            windows: HashMap::new(),
            vision: vec![],
            tiers: vec![],
            efforts: HashMap::new(),
        }
    }

    #[test]
    fn only_a_listed_reasoning_effort_is_sent() {
        let listed = |efforts: &[&str], default: &str| listed_reasoning(Some(efforts.iter().map(|e| e.to_string()).collect()), Some(default.into()));
        assert_eq!(listed_reasoning(None, None), None);
        assert_eq!(listed(&[], "low"), None);
        assert_eq!(listed(&["low"], "max"), Some((vec!["low".into()], None)));
        let mut q = quota();
        q.efforts.insert("m".into(), listed(&["low", "high"], "low").unwrap());
        assert_eq!(q.effort("m", Some("high"), false).as_deref(), Some("high"));
        assert_eq!(q.effort("m", Some("max"), false), None);
        assert_eq!(q.effort("m", None, false), None);
        assert_eq!(q.effort("m", None, true).as_deref(), Some("low"));
        assert_eq!(q.effort("auto", Some("high"), true), None);
        let mut st = State::default();
        assert_eq!(st.fit_effort(Provider::Copilot, "copilot:m", "high"), "high");
        st.copilot = Some(q);
        assert_eq!(st.efforts(Provider::Copilot, "copilot:m"), ["low", "high"]);
        assert!(st.efforts(Provider::Copilot, "copilot:auto").is_empty());
        assert_eq!(st.fit_effort(Provider::Copilot, "copilot:m", "max"), "low");
        assert_eq!(st.fit_effort(Provider::Copilot, "copilot:auto", "high"), "");
        assert_eq!(st.fit_effort(Provider::Claude, "claude-opus-5-6", ""), "high");
    }

    #[test]
    fn old_settings_and_both_routers() {
        let mut st: State =
            serde_json::from_value(json!({"projects":[],"threads":[],"settings":{"provider_order":["claude","codex","agy"]}})).unwrap();
        assert!(!st.settings.copilot.enabled);
        assert!(!st.settings.auto_providers().contains(&Provider::Copilot));
        assert!(!st.settings.fallback_providers(Provider::Claude, &[]).contains(&Provider::Copilot));
        st.settings.copilot.enabled = true;
        st.settings.model = "copilot:claude-sonnet".into();
        assert_eq!(st.settings.provider(), Provider::Copilot);
        assert!(!available(&st));
        st.copilot = Some(quota());
        assert!(available(&st));
        assert_eq!(crate::ui::plan_limits(&st, Provider::Copilot)[0].0, "Monthly credits");
        let h = host();
        h.core.update(|st| {
            st.settings.provider_order = vec![Provider::Copilot];
            st.settings.copilot.model = "copilot:gpt-5".into();
            st.copilot = Some(quota());
        });
        let project = h.core.lock().thread(&h.id).unwrap().project.clone();
        let id = h.core.new_thread(&project, Provider::Claude, "auto", None);
        let st = h.core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.auto && t.model == "copilot:auto" && t.provider == Provider::Copilot);
        assert!(!st.thread(&h.id).unwrap().auto);
    }

    #[test]
    fn saved_state_names_copilot_only_once_it_is_enabled() {
        fn names_it(v: &Value) -> bool {
            match v {
                Value::String(s) => s == "copilot",
                Value::Array(a) => a.iter().any(names_it),
                Value::Object(o) => o.values().any(names_it),
                _ => false,
            }
        }
        let dir = TestDir::new();
        let core = dir.core();
        assert!(!names_it(&serde_json::to_value(&*core.lock()).unwrap()));
        let mut settings = core.lock().settings.clone();
        settings.provider_order = Provider::ALL.to_vec();
        core.save_settings(settings.clone());
        assert!(!names_it(&serde_json::to_value(&*core.lock()).unwrap()));
        settings.copilot.enabled = true;
        core.save_settings(settings);
        assert!(core.lock().settings.provider_order.contains(&Provider::Copilot));
    }

    #[test]
    fn an_unverified_balance_lets_a_person_through_but_not_unattended_work() {
        let mut q = quota();
        (q.left, q.reset, q.observed, q.unverified) = (0.0, 0, 0, Some("no balance".into()));
        assert!(q.admit(true, None).is_ok());
        assert_eq!(q.admit(false, None), Err("no balance".into()));
        q.paid = true;
        assert!(q.admit(true, None).is_err());
        assert!(q.admit(true, Some(&q.login)).is_ok());
        q.paid = false;
        let mut st = State { copilot: Some(q), ..Default::default() };
        st.settings.copilot.enabled = true;
        assert!(!available(&st));
        assert_eq!(crate::ui::plan_limits(&st, Provider::Copilot)[0].1, None);
    }

    #[test]
    fn overage_is_account_bound_and_never_unattended() {
        let mut q = quota();
        q.paid = true;
        assert!(q.admit(true, None).is_err());
        assert!(q.admit(true, Some("another")).is_err());
        assert!(q.admit(true, Some(&q.login)).is_ok());
        assert!(q.admit(false, Some(&q.login)).is_err());
        q.observed -= 301;
        assert!(q.admit(true, Some(&q.login)).is_err());
        let mut st = State { copilot: Some(quota()), ..Default::default() };
        st.settings.copilot.enabled = true;
        assert!(available(&st));
        st.copilot.as_mut().unwrap().observed -= 600;
        assert!(available(&st));
        st.copilot.as_mut().unwrap().left = 5.0;
        assert!(!available(&st));
        st.copilot.as_mut().unwrap().reset = unix_now() - 1;
        assert_eq!(crate::ui::plan_limits(&st, Provider::Copilot)[0].1, None);
    }

    #[test]
    fn events_preserve_routing_and_record_served_models() {
        let h = host();
        h.core.edit_turn(&h.id, h.turn, |t| {
            t.session = Some("one".into());
            event(&h.core.store, t, "assistant.message_delta", &json!({"messageId":"m","deltaContent":"Hi"})).unwrap();
            event(&h.core.store, t, "assistant.message", &json!({"messageId":"m","content":"Hi!"})).unwrap();
            event(&h.core.store, t, "assistant.usage", &json!({"model":"auto","responseModel":"claude-sonnet","inputTokens":9})).unwrap();
            event(&h.core.store, t, "assistant.usage", &json!({"model":"gpt-5","outputTokens":5})).unwrap();
            event(&h.core.store, t, "session.usage_info", &json!({"tokenLimit":1000,"currentTokens":55})).unwrap();
            assert_eq!(t.served_models, ["claude-sonnet", "gpt-5"]);
            assert_eq!(t.item_mut("m").unwrap().text, "Hi!");
            assert_eq!((t.usage.input, t.usage.output, t.context_tokens, t.context_window), (9, 5, 55, 1000));
            assert_eq!(t.model, "copilot:auto");
            assert_eq!(t.session.as_deref(), Some("one"));
            event(&h.core.store, t, "assistant.message", &json!({"messageId":"empty","content":""})).unwrap();
            assert!(t.item_mut("empty").is_none());
            assert!(event(&h.core.store, t, "assistant.message", &json!({})).is_err());
            event(&h.core.store, t, "session.compaction_complete", &json!({"success":false})).unwrap();
            assert!(!t.items.iter().any(|i| i.text == COMPACTED));
            event(&h.core.store, t, "session.compaction_complete", &json!({"success":true})).unwrap();
            assert_eq!(t.items.last().unwrap().text, COMPACTED);
        });
    }

    #[test]
    fn independent_review_uses_every_served_family() {
        let h = host();
        h.core.edit(&h.id, |t| {
            assert!(!t.independent(Provider::Claude, "copilot:auto"));
            t.served_models = vec!["claude-sonnet-4.6".into()];
            assert!(t.independent(Provider::Codex, "copilot:auto"));
            assert!(!t.independent(Provider::Claude, "copilot:auto"));
            assert!(t.independent(Provider::Copilot, "copilot:gpt-5"));
            assert!(!t.independent(Provider::Copilot, "copilot:claude-opus"));
            assert!(!t.independent(Provider::Copilot, "copilot:auto"));
            t.served_models.push("gpt-5".into());
            assert!(!t.independent(Provider::Codex, "copilot:auto"));
            assert!(!t.independent(Provider::Copilot, "copilot:gpt-5"));
            assert!(t.independent(Provider::Copilot, "copilot:gemini-3-pro"));
            t.served_models = vec!["unknown".into()];
            assert!(!Provider::ALL.into_iter().any(|p| t.independent(p, "copilot:gpt-5")));
            t.provider = Provider::Claude;
            assert!(t.independent(Provider::Copilot, "copilot:gpt-5"));
            assert!(!t.independent(Provider::Copilot, "copilot:claude-opus"));
            assert!(!t.independent(Provider::Copilot, "copilot:auto"));
            assert!(t.independent(Provider::Codex, "copilot:auto"));
        });
    }

    #[test]
    fn only_an_enabled_user_invocable_skill_is_invoked() {
        let skill = |name: &str, enabled: bool, user_invocable: bool| {
            serde_json::from_value::<sdk::rpc::Skill>(json!({"name":name,"description":"","source":"project","enabled":enabled,"userInvocable":user_invocable})).unwrap()
        };
        let listed = [skill("run", true, true), skill("off", false, true), skill("hidden", true, false)];
        fn asked(text: &str) -> Option<(&str, &str)> {
            slash(request(Some("Earlier"), text))
        }
        let picked = |text: &'static str| asked(text).filter(|(name, _)| invocable(&listed, name).is_some());
        assert_eq!(picked("Earlier\n\n/run the app"), Some(("run", "the app")));
        assert_eq!(picked("/run"), Some(("run", "")));
        for text in ["/off", "/hidden", "/missing", "run", "see /run"] {
            assert_eq!(picked(text), None, "{text}");
        }
    }

    #[test]
    fn gate_denies_malformed_unknown_restricted_and_cancelled_calls() {
        let h = host();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            for (name, input) in [
                ("bash", json!({})),
                ("task", json!({"task":"run"})),
                ("mcp", json!({"serverName":"other","toolName":"leo_run"})),
                ("view", json!({"path":" " })),
                ("shell", json!({"fullCommandText":"ls","requestSandboxBypass":true})),
            ] {
                assert!(!h.permit(name, &input, false).await);
            }
            assert!(h.permit("view", &json!({"path":"Cargo.toml"}), false).await);
            h.core.edit(&h.id, |t| t.scout = true);
            assert!(!h.permit("create", &json!({"path":"a","file_text":"x"}), false).await);
            h.core.edit(&h.id, |t| t.status = Status::Stopping);
            assert!(!h.permit("view", &json!({"path":"Cargo.toml"}), false).await);
        });
    }

    #[test]
    fn autonomy_answers_routine_asks_and_keeps_every_block() {
        let h = host();
        h.core.update(|st| st.settings.autonomous = true);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            assert!(h.permit("create", &json!({"path":"/opt/leo-outside","file_text":"x"}), false).await);
            assert!(!h.permit("bash", &json!({"command":"git reset --hard"}), false).await);
            assert!(!h.permit("view", &json!({"path":"~/notes.txt"}), false).await);
            assert!(!h.permit("create", &json!({"path":"~/notes.txt","file_text":"x"}), false).await);
        });
    }

    #[test]
    fn plan_after_a_handoff_stays_read_only_and_keeps_leo_run() {
        let h = host();
        let project = h.core.lock().thread(&h.id).unwrap().project.clone();
        let id = h.core.new_thread(&project, Provider::Copilot, "copilot:auto", None);
        h.core.edit(&id, |t| t.handoff = Some("Earlier: ctx".into()));
        let prompt = h.core.prepare_send(&id, "/plan add it", vec![]).unwrap().2;
        let t = h.core.lock().thread(&id).unwrap().summary();
        assert!(!prompt.starts_with("/plan "));
        assert!(planning(&t, Some("Earlier: ctx"), &prompt));
        assert!(!planning(&t, Some("Earlier: ctx"), "Earlier: ctx\n\nadd it"));
        h.planning.store(true, Ordering::Release);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            assert!(h.permit("leo-leo_run", &json!({"code":"return 1"}), false).await);
            assert!(!h.permit("create", &json!({"path":"a","file_text":"x"}), false).await);
        });
    }

    #[test]
    fn a_persons_queued_and_direct_messages_count_as_attended() {
        let h = host();
        h.core.update(|st| st.settings.copilot.path = "/nonexistent/copilot".into());
        h.core.send(&h.id, "queued");
        h.core.end_turn(&h.id, h.turn, TurnEnd::Completed(None));
        let project = {
            let st = h.core.lock();
            let t = st.thread(&h.id).unwrap();
            assert_eq!(t.interactive_turn, Some(h.turn + 1));
            t.project.clone()
        };
        let id = h.core.new_thread(&project, Provider::Copilot, "copilot:auto", None);
        h.core.send(&id, "from the phone");
        let st = h.core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.interactive_turn, Some(t.turn));
    }

    #[test]
    fn pre_tool_hook_is_the_one_gate_and_matches_the_cli_wire_names() {
        let h = host();
        let cwd = {
            let st = h.core.lock();
            thread_dir(&st, st.thread(&h.id).unwrap())
        };
        let hook = |name: &str, args: Value| {
            let input: PreToolUseInput =
                serde_json::from_value(json!({"sessionId":"test","timestamp":0.0,"cwd":cwd,"toolName":name,"toolArgs":args})).unwrap();
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(h.on_pre_tool_use(input, HookContext { session_id: SessionId::new("test") })).unwrap().permission_decision.unwrap()
        };
        assert_eq!(hook("view", json!({"path":"Cargo.toml"})), "allow");
        assert_eq!(hook("leo-leo_run", json!({"code":"return 1"})), "allow");
        assert_eq!(hook("skill", json!({"skill":"run"})), "allow");
        assert_eq!(hook("bash", json!({"command":"sleep 1","detach":true})), "deny");
        assert_eq!(hook("task", json!({"prompt":"x"})), "deny");
        assert!(action("mcp", &json!({"serverName":"leo","toolName":"leo-leo_run","args":{"code":"return 1"}})).is_some());
    }

    #[test]
    fn only_the_sessions_own_plan_file_is_exempt() {
        let dir = TestDir::new();
        let home = dir.0.as_path();
        let plan = home.join(".copilot/session-state/one/plan.md");
        assert!(own_plan(home, "one", &plan));
        assert!(!own_plan(home, "two", &plan));
        assert!(!own_plan(home, "one", &home.join(".copilot/session-state/one/../../config.json")));
        assert!(!own_plan(home, "one", &home.join(".copilot/config.json")));
    }

    #[test]
    fn denied_tools_leave_the_turn_running_and_unexpected_success_stops_it() {
        let h = host();
        h.core.edit_turn(&h.id, h.turn, |t| {
            event(&h.core.store, t, "tool.execution_start", &json!({"toolCallId":"a","toolName":"task","arguments":{}})).unwrap();
            event(&h.core.store, t, "tool.execution_complete", &json!({"toolCallId":"a","success":false})).unwrap();
            assert!(event(&h.core.store, t, "tool.execution_complete", &json!({"toolCallId":"a","success":true})).is_err());
        });
    }

    #[test]
    fn a_missing_cli_fails_the_turn() {
        let h = host();
        h.core.update(|st| st.settings.copilot.path = "/nonexistent/leo-copilot-test".into());
        let why = send(&h.core, &h.id, h.turn, "test", &[], false).unwrap_err();
        h.core.end_turn(&h.id, h.turn, TurnEnd::SendFailed(why));
        let st = h.core.lock();
        let t = st.thread(&h.id).unwrap();
        assert_eq!(t.status, Status::Failed);
        assert!(t.items.iter().any(|i| i.kind == Kind::Notice && i.text.contains("Copilot CLI not found")));
    }

    #[test]
    #[ignore]
    fn isolated_signed_out_handshake() {
        let path = std::env::var_os("LEO_TEST_COPILOT").unwrap();
        let error = check(Path::new(&path)).unwrap_err();
        assert!(error.contains("signed out"), "{error}");
    }
}

use crate::core::{Core, TurnEnd, unix_now};
use crate::github::one_line;
use crate::options::{self, Choice, Extra, Offer};
use crate::state::{Helper, HelperStatus, Item, Kind, Provider, QUESTION, Question, ShellCommand, State, Status, Step, StepStatus, Thread, WallPlan, short_tokens, thread_dir, truncate};
use copilot_sdk::{self as sdk, Client, ClientMode, CreateSessionOptions, ResumeSessionOptions, SessionId, session::Session};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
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
const UNATTENDED_HINT: &str = " To let it go on, turn on Unattended use under GitHub Copilot in Settings.";
const WAIT: Duration = Duration::from_secs(30);
const COMPACT_LIMIT: Duration = Duration::from_secs(600);
const UNASKED: &str = "Copilot ran a tool leo does not allow. Turn stopped.";
const DENIED: &str = "leo blocked this: this task may only use files and commands inside its project. Use a full path there, or do the task another way.";
const TOOLS: [&str; 7] = ["view", "skill", "edit", "create", "bash", "ask_user", "exit_plan_mode"];
const OPEN_TOOLS: [&str; 5] = ["grep", "glob", "web_fetch", "web_search", "sql"];
const AGENT_TOOLS: [&str; 4] = ["task", "read_agent", "write_agent", "list_agents"];
const LEO_RUN: &str = "leo-leo_run";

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
    contexts: HashMap<String, Contexts>,
}

const LONG: &str = "long_context";
pub(crate) const ROUTED: &str = "copilot-route";

struct Contexts {
    usual: u64,
    long: u64,
    dearer: bool,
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

fn contexts(prices: &sdk::rpc::ModelBillingTokenPrices) -> Option<Contexts> {
    let long = prices.long_context.as_ref()?;
    let size = |tokens: Option<i64>| tokens.and_then(|n| u64::try_from(n).ok()).filter(|n| *n > 0);
    let (usual, most) = (size(prices.max_prompt_tokens)?, size(long.max_prompt_tokens)?);
    let same = (prices.input_price, prices.output_price, prices.cache_read_price, prices.cache_write_price, prices.cache_write1h_price)
        == (long.input_price, long.output_price, long.cache_read_price, long.cache_write_price, long.cache_write1h_price);
    (most > usual).then_some(Contexts { usual, long: most, dearer: !same })
}

pub fn offer(st: &State, model: &str) -> Offer {
    let (listed, default) = reasoning(st, model).cloned().unwrap_or_default();
    let window = st.copilot.as_ref().and_then(|a| a.contexts.get(model.strip_prefix("copilot:").unwrap_or(model)));
    let extras = window.map(|w| {
        let note = if w.dearer { "Reads more at once. Costs more per token." } else { "Reads more at once" };
        Extra {
            id: options::CONTEXT.into(),
            label: "Context window".into(),
            choices: vec![Choice::new("default", &short_tokens(w.usual), ""), Choice::new(LONG, &short_tokens(w.long), note)],
            default: if w.dearer { "default" } else { LONG }.into(),
            ..Default::default()
        }
    });
    Offer { efforts: listed.iter().map(|id| Choice::level(id, "")).collect(), default: default.unwrap_or_default(), extras: extras.into_iter().collect() }
}

async fn set_context(session: &Session, model: &str, effort: Option<String>, context: &str) -> Result<(), String> {
    let context_tier = Some(if context == LONG { sdk::types::ContextTier::LongContext } else { sdk::types::ContextTier::Default });
    session.set_model(model, Some(sdk::types::SetModelOptions { reasoning_effort: effort, context_tier, ..Default::default() })).await.map_err(rpc("session.setModel"))
}

impl Account {
    fn effort(&self, model: &str, chosen: Option<&str>, resumed: bool) -> Option<String> {
        let (listed, default) = self.efforts.get(model)?;
        chosen.filter(|c| listed.iter().any(|e| e == c)).map(String::from).or_else(|| default.clone().filter(|_| resumed))
    }

    pub fn fresh(&self, now: i64) -> bool {
        (0..300).contains(&(now - self.observed)) && self.reset > now
    }

    pub fn at_most(&self, left: f64, now: i64) -> bool {
        self.unverified.is_none() && self.left <= left && self.reset > now
    }

    fn overspends(&self, consent: Option<&str>) -> bool {
        (self.paid || self.unverified.is_some()) && consent == Some(&self.login)
    }

    fn admit(&self, interactive: bool, consent: Option<&str>, floor: f64) -> Result<(), String> {
        if self.overspends(consent) || (interactive && (self.paid || self.unverified.is_some())) {
            return Ok(());
        }
        if let Some(why) = &self.unverified {
            return Err(why.clone());
        }
        if self.left <= 0.0 {
            return Err(EXHAUSTED.into());
        }
        if interactive {
            return Ok(());
        }
        if self.reset <= unix_now() {
            return Err("Copilot's monthly allowance is out of date. Refresh it in Usage.".into());
        }
        if self.left <= floor {
            let more = if self.paid { UNATTENDED_HINT } else { "" };
            return Err(format!("Copilot has {:.0}% of its monthly allowance left, so work that runs on its own waits.{more}", self.left));
        }
        Ok(())
    }
}

pub fn refusal(st: &State) -> Option<String> {
    if !st.settings.copilot.enabled {
        return Some("GitHub Copilot is off in Settings.".into());
    }
    match &st.copilot {
        Some(q) => {
            let why = q.admit(false, st.settings.copilot_unattended.as_deref(), 5.0).err()?;
            Some(if q.paid && why == EXHAUSTED { format!("{why}.{UNATTENDED_HINT}") } else { why })
        }
        None if st.copilot_error.is_empty() => Some("Copilot's monthly allowance is not known yet. Refresh it in Usage.".into()),
        None => Some(st.copilot_error.clone()),
    }
}

pub fn available(st: &State) -> bool {
    refusal(st).is_none()
}

pub fn may_overspend(st: &State) -> bool {
    st.copilot.as_ref().is_some_and(|q| q.overspends(st.settings.copilot_unattended.as_deref()))
}

fn strongest_first(models: &mut [(String, String)]) {
    models.sort_by_cached_key(|(id, _)| {
        let id = id.strip_prefix("copilot:").unwrap_or(id).to_lowercase();
        let maker = crate::core::model_maker(&id);
        let small = id.split(['-', '.']).any(|part| matches!(part, "mini" | "nano" | "flash" | "lite"));
        let strength = Reverse(if small { 0 } else { maker.and_then(|p| crate::mcp::lead_rank(p, &id)).unwrap_or(1) });
        let version: Vec<u32> = id
            .split(['-', '.'])
            .map(|part| part.trim_start_matches(char::is_alphabetic).split(|c: char| !c.is_ascii_digit()).next().unwrap_or_default())
            .skip_while(|digits| digits.is_empty())
            .take_while(|digits| (1..=2).contains(&digits.len()))
            .filter_map(|digits| digits.parse().ok())
            .collect();
        let place = maker.and_then(|p| Provider::ALL.iter().position(|q| *q == p)).unwrap_or(usize::MAX);
        let line = id.split('-').next().unwrap_or_default().trim_end_matches(|c: char| c.is_ascii_digit()).to_string();
        (place, line, (maker == Some(Provider::Claude)).then_some(strength), Reverse(version), strength)
    });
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
            if host.is_some_and(|h| !h.active()) {
                return Err("Copilot turn stopped".into());
            }
            let client = Client::from_streams(ClientMode::Empty, child.stdout.take().unwrap(), child.stdin.take().unwrap(), "/".into())
                .map_err(rpc("stdio"))?;
            let login = timeout(WAIT, async {
                client.verify_protocol_version().await.map_err(|e| {
                    format!("The Copilot CLI did not start for leo ({:?}). It may be too old. Run copilot update, then try again.", e.kind())
                })?;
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
    let mut windows_offered = HashMap::new();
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
            if let Some(offered) = m.billing.and_then(|b| b.token_prices).as_ref().and_then(contexts) {
                windows_offered.insert(id.clone(), offered);
            }
            if let Some(listed) = listed_reasoning(m.supported_reasoning_efforts, m.default_reasoning_effort) {
                efforts.insert(id.clone(), listed);
            }
            let name = if m.name.is_empty() { id.clone() } else { m.name };
            models.push((format!("copilot:{id}"), name));
        }
    }
    strongest_first(&mut models[1..]);
    let tiers = catalog.auto.into_iter().flat_map(|m| m.tiers).filter(|t| t.status.enabled).map(|t| t.id).collect();
    let credits = q.as_ref().is_ok_and(|q| q.is_tbb_user);
    if identity(client).await? != login {
        return Err("Copilot account changed during the quota check".into());
    }
    let (left, reset, observed, unverified) = match balance {
        Ok((left, reset, observed)) => (left, reset, observed, None),
        Err(why) => {
            let why = format!("Copilot did not report a balance for this account, so work that runs on its own waits unless Unattended use is on under GitHub Copilot in Settings. Your own messages still go through. ({why})");
            (0.0, 0, 0, Some(why))
        }
    };
    Ok(Account { login, models, credits, reset, left, observed, paid, unverified, windows, vision, tiers, efforts, contexts: windows_offered })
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

fn spent(d: &Value) -> bool {
    d["errorType"] == "quota"
        || d["statusCode"] == 402
        || d["errorType"] == "rate_limit" && d["errorCode"].as_str().is_some_and(|code| code.starts_with("user_")) && d["retryAfterSeconds"].as_f64().is_some_and(|s| s > 0.0)
}

fn exhausted(core: &Core, d: &Value) {
    core.update(|st| {
        if let Some(q) = &mut st.copilot {
            q.left = 0.0;
            if let Some(wait) = d["retryAfterSeconds"].as_f64().filter(|s| *s > 0.0) {
                q.reset = unix_now() + wait.ceil() as i64;
            }
        }
    });
}

pub(crate) fn reset_at(why: &str, stored: Option<i64>) -> Option<i64> {
    stored.filter(|_| why == EXHAUSTED)
}

fn remember(core: &Core, result: Result<Account, String>) -> bool {
    if let Ok(q) = &result
        && q.unverified.is_none()
    {
        core.usage_warn("Copilot", "month", 100.0 - q.left, Some(q.reset));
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

type Answers = Vec<Vec<String>>;

pub struct Active {
    pub turn: u64,
    pub pid: u32,
    pending: HashMap<String, oneshot::Sender<Option<Answers>>>,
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
    servers: OnceLock<Vec<String>>,
}

pub fn interrupt(core: &Core, id: &str, turn: u64) {
    if let Some(a) = core.copilot.lock().unwrap().get(id).filter(|a| a.turn == turn) {
        unsafe {
            libc::kill(-(a.pid as i32), libc::SIGTERM);
        }
    }
}

pub fn answer(core: &Core, id: &str, turn: u64, request: &str, allow: bool, answers: Option<Answers>) -> bool {
    let tx = core.copilot.lock().unwrap().get_mut(id).filter(|a| a.turn == turn).and_then(|a| a.pending.remove(request));
    let answer = match answers {
        Some(a) => Some(a).filter(|a| a.iter().flatten().any(|s| !s.trim().is_empty())),
        None => allow.then(Vec::new),
    };
    tx.is_some_and(|tx| tx.send(answer).is_ok())
}

fn user_servers(found: &[sdk::rpc::DiscoveredMcpServer]) -> Vec<(String, sdk::McpServerConfig)> {
    use sdk::session_events::McpServerSource as Source;
    found
        .iter()
        .filter(|s| s.enabled && s.name != "leo" && matches!(s.source, Source::User | Source::Plugin))
        .filter_map(|s| {
            let mut config = s.configuration.clone()?;
            let kind = if config["url"].is_string() { "http" } else { "stdio" };
            config.as_object_mut()?.entry("type").or_insert(json!(kind));
            Some((s.name.clone(), serde_json::from_value(config).ok()?))
        })
        .collect()
}

fn shared_tools(host: &Host, found: &[sdk::rpc::DiscoveredMcpServer]) -> Vec<(String, sdk::McpServerConfig)> {
    use sdk::session_events::McpServerSource as Source;
    let theirs: Vec<String> = found.iter().filter(|s| matches!(s.source, Source::User | Source::Plugin)).map(|s| s.name.clone()).collect();
    crate::tools::ready(&crate::tools::given(&host.core, &host.id), &theirs).iter().filter_map(crate::tools::Ready::copilot).collect()
}

async fn open(client: &Client, host: Option<Arc<Host>>, reader: Option<Arc<Reader>>, resume: Option<String>, cwd: &str, model: &str) -> Result<Session, String> {
    let custom = host.as_ref().is_some_and(|h| h.custom);
    let keep = host.as_ref().is_some_and(|h| h.keeps_servers());
    let delegates = host.as_ref().is_some_and(|h| h.delegates());
    let mut request = sdk::rpc::McpDiscoverOptions::new().working_directory(cwd);
    if keep {
        request = request.include_configuration(true);
    }
    let found = client.rpc().mcp().discover_with_options(request).await.map_err(rpc("mcp.discover"))?;
    let mut kept = if keep { user_servers(&found.servers) } else { vec![] };
    if let Some(h) = &host {
        kept.extend(shared_tools(h, &found.servers));
    }
    let mut theirs: Vec<String> = vec!["github-mcp-server".into(), "github".into()];
    theirs.extend(found.servers.into_iter().map(|s| s.name).filter(|name| host.is_none() || name != "leo"));
    theirs.retain(|name| !kept.iter().any(|(k, _)| k == name));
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
            $o.agents.included_builtin_agents = (!delegates).then(Vec::new);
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
                let _ = h.servers.set(kept.iter().map(|(name, _)| name.clone()).collect());
                h.configure(cwd, &mut $o.permissions, &mut $o.hooks, &mut $o.interaction, &mut $o.tools, &mut $o.mcp)?;
                if !kept.is_empty() {
                    $o.tools.search = Some(sdk::ToolSearchConfig::new().with_enabled(false));
                    $o.mcp.oauth_token_storage = Some("persistent".into());
                    $o.mcp.servers.get_or_insert_default().extend(kept);
                }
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
        client.resume_session(options).await.map_err(|e| match e.kind() {
            sdk::ErrorKind::Session(sdk::SessionErrorKind::NotFound(_)) => format!("Copilot could not find the earlier conversation, {}", crate::core::LOST_SESSION),
            _ => rpc("session.resume")(e),
        })
    } else {
        let mut options = CreateSessionOptions::default();
        configure!(options);
        client.create_session(options).await.map_err(rpc("session.create"))
    }
}

use crate::gate::{self, Verdict};
use sdk::handler::{ElicitationHandler, ExitPlanModeHandler, ExitPlanModeResult, PermissionHandler, PermissionResult, UserInputHandler, UserInputResponse};
use sdk::hooks::{HookContext, PreToolUseInput, PreToolUseOutput, SessionHooks};

fn field<'a>(input: &'a Value, name: &str) -> Option<&'a str> {
    input[name].as_str().filter(|s| !s.trim().is_empty() && !s.contains('\0'))
}

fn user_tool(name: &str, servers: &[String]) -> Option<String> {
    let same = |a: u8, b: u8| a == b || !a.is_ascii_alphanumeric() && !b.is_ascii_alphanumeric();
    let hosts = |s: &&String| {
        name.len() > s.len() + 1 && name.as_bytes()[s.len()] == b'-' && s.bytes().zip(name.bytes()).all(|(a, b)| same(a, b))
    };
    let server = servers.iter().filter(hosts).max_by_key(|s| s.len())?;
    Some(format!("mcp__{server}__{}", &name[server.len() + 1..]))
}

fn todo_query(query: &str) -> bool {
    let mut bare = String::new();
    let mut quoted = false;
    for c in query.chars() {
        if c == '\'' {
            quoted = !quoted;
        } else if !quoted {
            bare.push(c.to_ascii_lowercase());
        }
    }
    let words = |s: &str| s.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
    let mut statements = bare.split(';').map(words).filter(|w| !w.is_empty()).peekable();
    !quoted
        && !["--", "/*", "\"", "`", "["].iter().any(|mark| bare.contains(mark))
        && statements.peek().is_some()
        && statements.all(|w| {
            ["insert", "update", "delete", "select"].contains(&w[0].as_str()) && w.iter().any(|w| w == "todos" || w == "todo_deps")
        })
}

fn action(name: &str, input: &Value, servers: &[String]) -> Option<(String, Value)> {
    if let Some(tool) = user_tool(name, servers) {
        return Some((tool, input.clone()));
    }
    let v = input.as_object()?;
    if ["requestSandboxBypass", "requestSandboxPermissive", "dangerouslyDisableSandbox", "run_in_background", "detach"]
        .iter()
        .any(|k| v.get(*k).is_some_and(|v| v != false))
        || !input["sandboxPathGrant"].is_null()
    {
        return None;
    }
    let (tool, input) = match name {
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
        "mcp" => {
            let server = field(input, "serverName").filter(|s| servers.iter().any(|known| known == s))?;
            return Some((format!("mcp__{server}__{}", field(input, "toolName")?), input["args"].clone()));
        }
        "grep" | "glob" if !v.contains_key("paths") => {
            let pattern = field(input, "pattern")?;
            if name == "glob" && (pattern.starts_with(['/', '~']) || pattern.contains("..")) {
                return None;
            }
            let path = if input["path"].is_null() { "." } else { field(input, "path")? };
            (if name == "grep" { "Grep" } else { "Glob" }, json!({"pattern":pattern,"file_path":path}))
        }
        "web_fetch" | "url" => {
            let url = field(input, "url").filter(|url| url.starts_with("https://") || url.starts_with("http://"))?;
            ("WebFetch", json!({"url":url}))
        }
        "web_search" => ("WebSearch", json!({"query":field(input,"query")?})),
        "sql" if input["database"].is_null() || input["database"] == "session" => {
            ("TodoWrite", json!({"query":field(input,"query").filter(|q| todo_query(q))?}))
        }
        "ask_user" if field(input, "question").or(field(input, "message")).is_some() => ("AskUserQuestion", input.clone()),
        "exit_plan_mode" => ("ExitPlanMode", input.clone()),
        "skill" => ("Skill", input.clone()),
        "task" => ("Agent", json!({"prompt":field(input,"prompt")?,"description":field(input,"description").unwrap_or("Agent")})),
        "read_agent" | "write_agent" | "list_agents" => ("TaskOutput", input.clone()),
        _ => return None,
    };
    Some((tool.into(), input))
}

fn sandbox(cwd: &str, tokens: &Path, walls: &[PathBuf], reach: &crate::state::Reach, fixing: bool, open: bool, temp: bool) -> Result<sdk::rpc::SandboxConfig, String> {
    let folder = gate::resolve(Path::new(cwd));
    let git: &[&str] = if open { &[".git/hooks", ".git/config"] } else { &[".git"] };
    let mut kept: Vec<_> = git.iter().chain(&[".claude", ".codex", ".agents", ".copilot", ".mcp.json"]).map(|name| folder.join(name)).collect();
    let mut writable = reach.open.clone();
    let shared = crate::state::git_common_dir(&folder).map(|dir| gate::resolve(&dir));
    if open {
        kept.extend(shared.iter().flat_map(|dir| ["hooks", "config"].map(|name| dir.join(name))));
        writable.extend(shared);
    } else {
        kept.extend(crate::state::git_entry(&folder).map(|entry| gate::resolve(&entry)).into_iter().chain(shared));
    }
    kept.extend(reach.read_only(git));
    if fixing {
        kept.extend(crate::git::guarded(cwd));
    }
    let mut hidden = vec![tokens.to_path_buf(), gate::resolve(tokens)];
    hidden.extend_from_slice(walls);
    if open && temp {
        writable.extend(crate::claude::TEMP_FOLDERS.map(PathBuf::from));
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        hidden.extend(crate::state::login_files(&home));
        kept.extend([if open { ".cargo/bin" } else { ".cargo" }, ".cargo/config.toml", ".cargo/env", ".rustup"].map(|name| home.join(name)));
        if open {
            writable.extend(crate::claude::PACKAGE_CACHES.iter().filter_map(|path| Some(home.join(path.strip_prefix("~/")?))));
        }
    }
    let config = confinement(&hidden, &kept, &writable, true)?;
    Ok(if open { online(config) } else { config })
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

fn online(mut config: sdk::rpc::SandboxConfig) -> sdk::rpc::SandboxConfig {
    if let Some(network) = config.user_policy.as_mut().and_then(|p| p.network.as_mut()) {
        (network.allow_outbound, network.allow_local_network) = (Some(true), Some(true));
    }
    config
}

fn serving(mut config: sdk::rpc::SandboxConfig) -> sdk::rpc::SandboxConfig {
    if let Some(network) = config.user_policy.as_mut().and_then(|p| p.network.as_mut()) {
        network.allow_local_network = Some(true);
    }
    config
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
    fn servers(&self) -> &[String] {
        self.servers.get().map_or(&[], Vec::as_slice)
    }

    fn keeps_servers(&self) -> bool {
        self.custom && self.core.lock().thread(&self.id).is_some_and(|t| !t.is_worker() || t.connectors)
    }

    fn delegates(&self) -> bool {
        self.custom && self.core.lock().thread(&self.id).is_some_and(|t| !t.leads_only_through_leo())
    }

    fn offers(&self, tool: &str) -> bool {
        if AGENT_TOOLS.contains(&tool) {
            return self.delegates();
        }
        tool == LEO_RUN || TOOLS.contains(&tool) || self.custom && (OPEN_TOOLS.contains(&tool) || user_tool(tool, self.servers()).is_some())
    }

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
        let delegates = self.delegates();
        let builtin = TOOLS.iter().chain(OPEN_TOOLS.iter().filter(|_| self.custom)).chain(AGENT_TOOLS.iter().filter(|_| delegates)).map(|tool| format!("builtin:{tool}"));
        let served = if self.servers().is_empty() { format!("mcp:{LEO_RUN}") } else { "mcp:*".into() };
        tools.available_tools = Some(builtin.chain([served]).collect());
        let foreign = self.core.runs_foreign_code(&self.id);
        let (plan, fixing) = {
            let st = self.core.lock();
            st.thread(&self.id).map(|t| (st.wall_plan(t, self.core.store.dir()), (t.fixing(), t.fix_serves(foreign)))).unzip()
        };
        let (walls, (fixing, serves)) = (plan.map(WallPlan::find).unwrap_or_default(), fixing.unwrap_or_default());
        let config = sandbox(cwd, endpoint.dir(), &walls, &self.core.reach(&self.id), fixing, self.custom, !self.core.temp_closed())?;
        permissions.sandbox = Some(if serves { serving(config) } else { config });
        let _ = self.walls.set(walls);
        hooks.handlers = Some(self.clone());
        permissions.on_request = Some(self.clone());
        interaction.on_user_input_request = Some(self.clone());
        interaction.ask_user_variant = Some(sdk::AskUserVariant::Elicitation);
        interaction.on_elicitation_request = Some(self.clone());
        interaction.on_exit_plan_mode_request = Some(self);
        Ok(())
    }

    async fn ask(&self, title: &str, detail: String, diff: String, known: Option<ShellCommand>) -> Option<Answers> {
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
            (i.detail, i.diff) = (detail, diff);
            if let Some(cmd) = known.filter(|_| t.can_remember_command()) {
                t.context.pending_commands.insert(i.id.clone(), cmd);
            }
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
        self.judge(name, raw, human).await.is_ok()
    }

    async fn judge(&self, name: &str, raw: &Value, human: bool) -> Result<(), String> {
        let denied = || Err(DENIED.to_string());
        if self.session.get().is_none() || !self.active() {
            return denied();
        }
        let Some((tool, mut input)) = action(name, raw, self.servers()) else {
            self.core.edit_turn(&self.id, self.turn, |t| {
                t.items.push(Item::new(
                    Kind::Notice,
                    format!("Copilot blocked an unsupported or malformed action: {}", truncate(name, 80)),
                ))
            });
            let given = raw.as_object().map(|args| args.keys().map(String::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            return Err(format!("leo cannot run {} with these arguments: {}. Leave out the unusual ones or use another tool.", truncate(name, 80), truncate(&given, 200)));
        };
        let tool = tool.as_str();
        if tool == "AskUserQuestion" && !self.core.lock().may_ask(&self.id) {
            return Err(crate::claude::NOBODY.into());
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if matches!(tool, "Read" | "Write" | "Edit")
            && let (Some(session), Some(file), Some(home)) = (self.session.get(), field(&input, "file_path"), &home)
            && own_plan(home, session.as_ref(), Path::new(file))
        {
            return Ok(());
        }
        let walls = self.walls.get_or_init(|| {
            let plan = {
                let st = self.core.lock();
                st.thread(&self.id).map(|t| st.wall_plan(t, self.core.store.dir()))
            };
            plan.map(WallPlan::find).unwrap_or_default()
        });
        let (mut t, cwd) = {
            let st = self.core.lock();
            let Some(t) = st.thread(&self.id) else { return denied() };
            (t.summary(), thread_dir(&st, t))
        };
        let reach = self.core.reach(&self.id).open;
        t.scout |= self.planning.load(Ordering::Acquire);
        if cwd.is_empty()
            || (!raw["resolvedWorkingDirectory"].is_null()
                && field(raw, "resolvedWorkingDirectory").is_none_or(|d| gate::resolve(Path::new(d)) != gate::resolve(Path::new(&cwd))))
        {
            return denied();
        }
        if !tool.starts_with("mcp__")
            && let Some(file) = field(&input, "file_path")
        {
            if file.starts_with('~') {
                return denied();
            }
            let file = Path::new(&cwd).join(file);
            let real = gate::resolve(&file);
            let tokens = self.core.mcp.get().map(|m| gate::resolve(m.dir()));
            if walls.iter().chain(&tokens).any(|closed| real.starts_with(closed)) {
                return denied();
            }
            if matches!(tool, "Grep" | "Glob") {
                let secrets = home.iter().flat_map(|home| crate::state::SECRETS.map(|name| gate::resolve(&home.join(name))));
                if !std::iter::once(Path::new(&cwd)).chain(reach.iter().map(PathBuf::as_path)).any(|root| real.starts_with(gate::resolve(root)))
                    || secrets.chain(walls.iter().chain(&tokens).cloned()).any(|closed| closed.starts_with(&real))
                {
                    return Err("leo only lets this tool search inside the project folder. Use bash for anything else.".into());
                }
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
                return denied();
            }
            input["file_path"] = json!(file);
        }
        let cmd = input["command"].as_str().unwrap_or_default();
        let bounds = gate::Bounds::new(&cwd, &reach).closed(self.core.runs_foreign_code(&self.id));
        let verdict = gate::under(&self.core.picks(&self.id), || gate::judge_for(&t, tool, &input, bounds));
        let free = self.core.runs_free(&self.id);
        let known = (tool == "Bash" && !human)
            .then(|| ShellCommand { provider: Provider::Copilot, command: cmd.into(), cwd: cwd.clone(), outside_sandbox: false });
        let verdict = self.core.decide(&self.id, gate::settle(verdict, free), free, tool, std::slice::from_ref(&input), &cwd);
        let why = match verdict.max(gate::publish_guard(&t, tool, cmd)).max(gate::fix_guard(&t, tool, &input, &cwd)) {
            Verdict::Block(why) => {
                self.core
                    .edit_turn(&self.id, self.turn, |t| t.items.push(Item::new(Kind::Notice, format!("Copilot blocked {tool}: {why}"))));
                return Err(gate::refusal(why));
            }
            Verdict::Allow if !human => return if self.active() { Ok(()) } else { denied() },
            Verdict::Allow => "is covered by your organization's Copilot policy",
            Verdict::Ask(why) => why,
        };
        if known.as_ref().is_some_and(|cmd| self.core.lock().thread(&self.id).is_some_and(|t| t.command_allowed(cmd))) {
            return if self.active() { Ok(()) } else { denied() };
        }
        let detail = match tool {
            "Bash" => format!("{}{why}\n{}", crate::claude::NEEDS_APPROVAL, truncate(cmd, 8192)),
            _ if tool.starts_with("mcp__") => truncate(&format!("{tool}\n{input}"), 8192),
            _ => crate::claude::tool_summary(tool, &input),
        };
        let diff = crate::asked::Edit::of_tool(tool, &input, &cwd, why).map_or_else(String::new, |edit| edit.saved());
        match self.ask(&crate::claude::approval_title(tool), detail, diff, known).await {
            Some(_) => Ok(()),
            None => Err("This needed the person's approval and did not get it. Do the task another way, or ask in your reply.".into()),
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
            Some(K::Url) if self.custom => "url",
            _ => return PermissionResult::reject(Some("leo does not allow this Copilot permission".into())),
        };
        let raw = Value::from(&data);
        let human = !data.host_auto_approval_allowed();
        if self.session.get() == Some(&session)
            && (human || name == "url")
            && raw.get("kind").is_none_or(|k| k == name)
            && self.permit(name, &raw, human).await
        {
            PermissionResult::approve_once()
        } else {
            PermissionResult::reject(Some(DENIED.into()))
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
        let ours = self.session.get() == Some(&ctx.session_id)
            && (ctx.session_id == input.session_id.as_str() || self.delegates())
            && self.offers(&input.tool_name)
            && gate::resolve(&input.working_directory) == gate::resolve(Path::new(&cwd));
        let judged = if ours { self.judge(&input.tool_name, &input.tool_args, false).await } else { Err(DENIED.into()) };
        if let Err(why) = judged {
            return Some(PreToolUseOutput {
                permission_decision: Some("deny".into()),
                permission_decision_reason: Some(why),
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
        let answer = self.ask(QUESTION, serde_json::to_string(&[&q]).ok()?, String::new(), None).await?.into_iter().flatten().next()?;
        let was_freeform = !q.options.iter().any(|(s, _)| s == &answer);
        (!was_freeform || allow_freeform != Some(false)).then_some(UserInputResponse { answer, was_freeform })
    }
}

fn choices(field: &Value) -> Vec<(String, String)> {
    if field["type"] == "boolean" {
        return [("true", "Yes"), ("false", "No")].map(|(value, label)| (value.into(), label.into())).into();
    }
    let list = if field["type"] == "array" { &field["items"] } else { field };
    let plain = list["enum"].as_array().into_iter().flatten().filter_map(|v| Some((v.as_str()?.into(), v.as_str()?.into())));
    let titled = ["oneOf", "anyOf"].into_iter().filter_map(|key| list[key].as_array()).flatten().filter_map(|option| {
        let value = option["const"].as_str()?;
        Some((value.into(), option["title"].as_str().unwrap_or(value).into()))
    });
    plain.chain(titled).collect()
}

fn form(schema: &Value) -> Vec<Question> {
    schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, about)| Question {
            id: name.clone(),
            question: ["description", "title"].iter().find_map(|key| field(about, key)).unwrap_or(name).into(),
            options: choices(about).into_iter().map(|(_, label)| (label, String::new())).collect(),
            multi: about["type"] == "array",
        })
        .collect()
}

fn filled(schema: &Value, questions: &[Question], answers: &Answers, listed_only: bool) -> Option<Value> {
    let mut content = serde_json::Map::new();
    for (i, q) in questions.iter().enumerate() {
        let about = &schema["properties"][&q.id];
        let listed = choices(about);
        let mut values = vec![];
        for given in answers.get(i).into_iter().flatten().filter(|s| !s.trim().is_empty()) {
            match listed.iter().find(|(_, label)| label == given) {
                Some((value, _)) => values.push(value.clone()),
                None if listed_only && !listed.is_empty() => return None,
                None => values.push(given.trim().to_string()),
            }
        }
        let Some(first) = values.first() else {
            if schema["required"].as_array().is_some_and(|names| names.iter().any(|name| *name == q.id)) {
                return None;
            }
            continue;
        };
        let value = match about["type"].as_str() {
            Some("array") => json!(values),
            Some("boolean") => json!(first.parse::<bool>().ok()?),
            Some("integer") => json!(first.parse::<i64>().ok()?),
            Some("number") => json!(first.parse::<f64>().ok()?),
            _ => json!(values.join(", ")),
        };
        content.insert(q.id.clone(), value);
    }
    Some(Value::Object(content))
}

impl Host {
    async fn fill(&self, session: SessionId, request: sdk::ElicitationRequest) -> Option<Value> {
        if self.session.get() != Some(&session) || !matches!(request.mode, None | Some(sdk::ElicitationMode::Form)) {
            return None;
        }
        let source = request.elicitation_source.as_deref();
        let asked = source.map_or_else(|| request.message.clone(), |source| format!("{source} asks: {}", request.message));
        let schema = request.requested_schema.unwrap_or_default();
        let mut questions = form(&schema);
        let Some(first) = questions.first_mut() else {
            source?;
            return self.ask("Answer a tool", asked, String::new(), None).await.map(|_| json!({}));
        };
        if !asked.trim().is_empty() && asked != first.question {
            first.question = format!("{asked}\n{}", first.question);
        }
        let answers = self.ask(QUESTION, serde_json::to_string(&questions).ok()?, String::new(), None).await?;
        filled(&schema, &questions, &answers, source.is_some())
    }
}

#[async_trait::async_trait]
impl ElicitationHandler for Host {
    async fn handle(&self, session: SessionId, _: sdk::RequestId, request: sdk::ElicitationRequest) -> sdk::ElicitationResult {
        let content = self.fill(session, request).await;
        sdk::ElicitationResult { action: if content.is_some() { "accept" } else { "decline" }.into(), content }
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
            && self.ask("Leave plan mode?", plan, String::new(), None).await.is_some();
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

fn steps(rows: Vec<sdk::rpc::PlanSqlTodosRow>) -> Vec<Step> {
    rows.into_iter()
        .filter_map(|row| {
            let text = row.title.or(row.description).filter(|s| !s.trim().is_empty())?;
            let status = match row.status.as_deref() {
                Some("in_progress") => StepStatus::Active,
                Some("done" | "completed") => StepStatus::Done,
                _ => StepStatus::Pending,
            };
            Some(Step { text, status })
        })
        .collect()
}

fn helper(kind: &str, d: &Value) -> Option<(Helper, Option<HelperStatus>)> {
    let status = match kind {
        "subagent.started" => HelperStatus::Running,
        "subagent.completed" if d["cancelled"] == true => HelperStatus::Stopped,
        "subagent.completed" => HelperStatus::Done,
        "subagent.failed" => HelperStatus::Failed,
        "tool.execution_start" if d["toolName"] == "task" => HelperStatus::Running,
        "tool.execution_complete" if d["success"] == false => HelperStatus::Stopped,
        _ => return None,
    };
    let started = kind == "tool.execution_start";
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let seen = Helper {
        id: field(d, "toolCallId")?.into(),
        name: if started { field(&d["arguments"], "description").unwrap_or("Agent").into() } else { String::new() },
        model: if kind.starts_with("subagent.") { text(&d["model"]) } else { String::new() },
        tokens: d["totalTokens"].as_u64().unwrap_or_default(),
        millis: d["durationMs"].as_u64().unwrap_or_default(),
        report: text(&d["error"]),
        ..Default::default()
    };
    Some((seen, Some(status)))
}

fn spend(store: &crate::store::Store, t: &mut Thread, d: &Value, quiet: bool) -> Result<(), String> {
    if d["isByok"] == true {
        return Err("Copilot unexpected BYOK usage. Check CLI provider configuration.".into());
    }
    let model = field(d, "responseModel").filter(|s| *s != "auto").or(field(d, "model")).ok_or("Copilot assistant.usage omitted model")?;
    if !quiet && model != "auto" && !t.served_models.iter().any(|m| m == model) {
        t.served_models.push(model.into());
        if t.harness.routed.as_deref() != Some(model) {
            t.items.push(Item::new(Kind::Notice, format!("Copilot used {model}")));
        }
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
    Ok(())
}

fn event(store: &crate::store::Store, t: &mut Thread, servers: &[String], kind: &str, d: &Value) -> Result<(), String> {
    let required = |key: &str| field(d, key).ok_or_else(|| format!("Copilot {kind} omitted {key}"));
    match kind {
        "assistant.message_delta" | "assistant.message" | "assistant.reasoning_delta" | "assistant.reasoning" => {
            let (id, role) = if kind.starts_with("assistant.reasoning") {
                (required("reasoningId")?, Kind::Thinking)
            } else {
                (required("messageId")?, Kind::Assistant)
            };
            let delta = kind.ends_with("_delta");
            let content = d[if delta { "deltaContent" } else { "content" }].as_str().ok_or("Copilot message missing content")?;
            if let Some(i) = t.item_mut(id).filter(|i| i.kind == role) {
                if delta {
                    i.text.push_str(content);
                } else {
                    if role == Kind::Assistant || !content.is_empty() {
                        i.text = content.into();
                    }
                    i.done = true;
                }
            } else if !content.is_empty() {
                let mut i = Item::new(role, content);
                i.id = id.into();
                i.done = !delta;
                t.items.push(i);
            }
        }
        "assistant.usage" => spend(store, t, d, false)?,
        "session.usage_info" => {
            t.context_window = d["tokenLimit"].as_u64().filter(|n| *n > 0).ok_or("Copilot session.usage_info missing tokenLimit")?;
            t.measure_context(d["currentTokens"].as_u64().ok_or("Copilot session.usage_info missing currentTokens")?);
        }
        "tool.execution_start" => {
            let name = required("toolName")?;
            if let Some((name, args)) = action(name, &d["arguments"], servers) {
                let summary = match name.as_str() {
                    "Grep" | "Glob" => format!("{name} {}", args["pattern"].as_str().unwrap_or_default()),
                    "TodoWrite" => name.clone(),
                    _ => crate::claude::tool_summary(&name, &args),
                };
                let mut i = Item::new(Kind::Tool, summary);
                i.diff = crate::claude::edit_diff(&name, &args);
                i.id = required("toolCallId")?.into();
                i.done = false;
                i.running = crate::state::Running::now();
                t.items.push(i);
            }
        }
        "tool.shell_output" => {
            if let (Some(id), Some(text)) = (field(d, "toolCallId"), d["text"].as_str())
                && let Some(i) = t.item_mut(id).filter(|i| i.kind == Kind::Tool && !i.done)
            {
                i.detail.push_str(text);
                let cut = i.detail.ceil_char_boundary(i.detail.len().saturating_sub(8192));
                i.detail.drain(..cut);
                if let Some(running) = &mut i.running {
                    running.output = true;
                }
            }
        }
        "tool.execution_complete" => {
            let id = required("toolCallId")?;
            if t.item_mut(id).is_some_and(|i| i.kind == Kind::Tool && i.text == "TodoWrite") {
                t.items.retain(|i| i.id != id);
            } else if let Some(i) = t.item_mut(id).filter(|i| i.kind == Kind::Tool) {
                let failed = if d["success"] == true { "" } else { "[tool failed]\n" };
                i.detail = format!(
                    "{failed}{}",
                    truncate(d["result"]["content"].as_str().or(d["error"]["message"].as_str()).unwrap_or_default(), 8192)
                );
                i.done = true;
            } else if d["success"] == true {
                return Err(UNASKED.into());
            }
        }
        "session.error" if spent(d) => return Err(EXHAUSTED.into()),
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
            t.compacted(d["preCompactionTokens"].as_u64(), d["postCompactionTokens"].as_u64());
        }
        "session.auto_tier_switch_failed" => return Err(format!("Copilot Auto tier switch failed ({})", d["reason"])),
        _ => {}
    }
    Ok(())
}

fn route(e: &sdk::SessionEvent) -> Option<&str> {
    let whole_chat = e.event_type == "session.auto_mode_resolved" && e.agent_id.is_none();
    field(&e.data, "chosenModel").filter(|_| whole_chat)
}

fn show_route(t: &mut Thread, d: &Value, model: &str, name: &str) {
    if t.model != "copilot:auto" || t.harness.routed.as_deref() == Some(model) {
        return;
    }
    let (name, said) = (one_line(name, 60), one_line(field(d, "selectionReason").unwrap_or_default(), 200));
    let named = [model, &name].iter().any(|word| said.to_lowercase().contains(&word.to_lowercase()));
    let text = if said.is_empty() { format!("Routing to {name}") } else if named { said } else { format!("{said} · {name}") };
    let mut i = Item::new(Kind::Notice, text);
    i.detail = ROUTED.into();
    t.items.push(i);
    t.harness.routed = Some(model.into());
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
            t.compacted(None, done.context_window.as_ref().map(|now| now.current_tokens.max(0) as u64));
            if let Some(now) = &done.context_window {
                t.context_window = now.token_limit.max(0) as u64;
            }
        });
        let _ = timeout(Duration::from_secs(3), session.disconnect()).await;
        Ok(())
    }

    fn inside(&self, kind: &str, d: &Value, asked: &mut HashSet<String>) -> Result<(), String> {
        let call = field(d, "toolCallId").unwrap_or_default();
        let mut wrote = false;
        if kind == "tool.execution_start"
            && let Some(tool) = field(d, "toolName").filter(|tool| self.offers(tool))
            && let Some((name, _)) = action(tool, &d["arguments"], self.servers())
        {
            asked.insert(call.into());
            wrote = matches!(name.as_str(), "Edit" | "Write");
        }
        if kind == "tool.execution_complete" && d["success"] == true && !asked.contains(call) {
            return Err(UNASKED.into());
        }
        if !self.active() {
            return Err("Copilot turn stopped".into());
        }
        self.core.alive(&self.id, self.turn);
        let mut result = Ok(());
        if kind == "assistant.usage" {
            self.core.edit_turn(&self.id, self.turn, |t| result = spend(&self.core.store, t, d, true));
        }
        if let Some(model) = field(d, "model").filter(|model| wrote && *model != "auto") {
            self.core.edit_turn(&self.id, self.turn, |t| {
                if !t.served_models.iter().any(|m| m == model) {
                    t.served_models.push(model.into());
                }
            });
        }
        result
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
            let consent = self.core.lock().settings.copilot_unattended.clone();
            let floor = if t.harness.self_started || t.harness.pokes > 0 { 10.0 } else { 5.0 };
            let admission = q.admit(t.interactive_turn == Some(self.turn) && !t.is_worker() && !t.harness.self_started, consent.as_deref(), floor);
            let effort = q.effort(model, t.run_effort().map(String::as_str), t.session.is_some());
            let window = q.contexts.get(model).map(|w| (w.usual, w.long));
            remember(&self.core, Ok(q));
            admission?;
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
            let context = window.and_then(|sizes| Some((sizes, self.core.lock().picks_for(t).remove(options::CONTEXT)?)));
            let current = serde_json::to_value(&current.context_tier).ok().and_then(|tier| tier.as_str().map(String::from)).unwrap_or_else(|| "default".into());
            match context {
                Some(((usual, long), wanted)) => {
                    let held = if wanted == current {
                        set_effort(&session, effort).await?;
                        wanted
                    } else if let Err(why) = set_context(&session, model, effort.clone(), &wanted).await {
                        self.core.notice(&self.id, format!("Copilot kept its usual context window: {why}"));
                        set_effort(&session, effort).await?;
                        current
                    } else {
                        wanted
                    };
                    self.core.edit_turn(&self.id, self.turn, |t| t.context_window = if held == LONG { long } else { usual });
                }
                None => set_effort(&session, effort).await?,
            }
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
            t.hold_session(session.id().to_string(), crate::core::unix_now());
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
        let mut asked = HashSet::new();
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
            if !seen.insert(e.id.clone()) {
                continue;
            }
            if let Some((seen, status)) = helper(&e.event_type, d).filter(|_| self.active()).filter(|_| e.event_type != "tool.execution_start" || self.offers("task")) {
                self.core.see_helpers(&self.id, vec![(seen, status)]);
            }
            let inside = e.agent_id.as_deref().is_some_and(|agent| !agent.is_empty());
            if e.event_type == "tool.execution_complete" {
                let paths: Vec<_> =
                    d["fileEdits"].as_array().into_iter().flatten().filter_map(|x| field(x, "path").map(String::from)).collect();
                if !paths.is_empty() {
                    self.core.record_touched(&self.id, self.turn, &paths);
                }
            }
            if inside {
                self.inside(&e.event_type, d, &mut asked)?;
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
                if let Ok(refreshed) = timeout(Duration::from_secs(2), account(client, &session, login)).await {
                    if let Err(e) = &refreshed {
                        self.core.edit_turn(&self.id, self.turn, |t| t.items.push(Item::new(Kind::Notice, e)));
                    }
                    remember(&self.core, refreshed);
                }
                let _ = timeout(Duration::from_secs(1), session.disconnect()).await;
                return Ok(());
            }
            if e.event_type == "assistant.message" && field(d, "content").is_some() {
                replied = true;
            }
            if e.event_type == "session.todos_changed"
                && let Ok(Ok(todos)) = timeout(Duration::from_secs(3), session.rpc().plan().read_sql_todos()).await
            {
                self.core.apply_plan(&self.id, self.turn, |plan| *plan = steps(todos.rows));
            }
            if let Some(model) = route(&e) {
                let name = crate::state::model_label(&self.core.lock(), &format!("copilot:{model}")).trim_start_matches("copilot:").to_string();
                self.core.edit_turn(&self.id, self.turn, |t| show_route(t, d, model, &name));
            }
            let mut result = Ok(());
            if !self.core.edit_turn(&self.id, self.turn, |t| result = event(&self.core.store, t, self.servers(), &e.event_type, d)) {
                return Err("Copilot turn expired".into());
            }
            if e.event_type == "tool.execution_complete" && let Some(call) = field(d, "toolCallId") {
                self.core.note_pictures(&self.id, self.turn, call, d["result"]["content"].as_str().unwrap_or_default(), None);
            }
            if let Err(why) = &result
                && e.event_type == "session.error"
            {
                if spent(d) {
                    exhausted(&self.core, d);
                } else if matches!(field(d, "errorType"), Some("authentication" | "authorization" | "rate_limit")) {
                    remember(&self.core, Err(why.clone()));
                }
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

fn unlocked(core: &Core, t: &Thread) -> bool {
    !t.walled && !t.fixing() && !core.runs_foreign_code(&t.id)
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
        custom: unlocked(core, &t),
        servers: OnceLock::new(),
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
        let hidden = crate::core::off_limits(home, folder.as_deref(), Some(tokens));
        Ok(Self { folder, hidden, session: OnceLock::new() })
    }

    fn allows(&self, name: &str, args: &Value) -> bool {
        let Some(folder) = &self.folder else { return false };
        let Some((_, input)) = (name == "view").then(|| action(name, args, &[])).flatten() else { return false };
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
            let consent = core.lock().settings.copilot_unattended.clone();
            let admission = q.admit(once.attended, consent.as_deref(), 5.0);
            let verified = q.models.iter().any(|(id, _)| id.strip_prefix("copilot:") == Some(model));
            let efficiency = sdk::session_events::AutoTier::Efficiency;
            let cheaper = once.small && model == "auto" && q.tiers.iter().any(|id| id == efficiency.as_str());
            let effort = q.effort(model, Some(once.effort), false);
            remember(core, Ok(q));
            admission?;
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
            if !seen.insert(e.id.clone()) {
                continue;
            }
            match e.event_type.as_str() {
                "session.idle" if e.data["aborted"] == true => return Err("Copilot stopped before answering".into()),
                "session.idle" => {
                    let reply = heard.items.iter().rev().find(|i| i.kind == Kind::Assistant);
                    return reply.map(|i| i.text.clone()).ok_or_else(|| "Copilot answered with no text".into());
                }
                "tool.execution_start" if !self.allows(field(&e.data, "toolName").unwrap_or_default(), &e.data["arguments"]) => {}
                kind => event(&core.store, heard, &[], kind, &e.data)?,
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
pub(crate) mod tests {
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
        let config = serde_json::to_value(sandbox("/tmp", &other.0, &[other.0.join("wall")], &Default::default(), true, false, false).unwrap()).unwrap();
        assert!(config["userPolicy"]["filesystem"]["deniedPaths"].as_array().unwrap().contains(&json!(other.0.join("wall"))));
    }

    #[test]
    fn the_sandbox_closes_developer_folders_and_secrets() {
        let dir = TestDir::new();
        let config = serde_json::to_value(sandbox(dir.0.to_str().unwrap(), &dir.0, &[], &Default::default(), false, false, false).unwrap()).unwrap();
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
        Host { core, id, turn, session: OnceLock::from(SessionId::new("test")), bearer: OnceLock::new(), walls: OnceLock::new(), planning: AtomicBool::new(false), custom: true, servers: OnceLock::new() }
    }

    pub(crate) fn spent_but_paid() -> Account {
        Account { left: 0.0, paid: true, ..quota() }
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
            contexts: HashMap::new(),
        }
    }

    #[test]
    fn a_longer_context_is_the_default_only_when_it_costs_the_same() {
        let prices = |long: f64| serde_json::from_value(json!({"inputPrice": 2.0, "outputPrice": 8.0, "maxPromptTokens": 128_000, "longContext": {"inputPrice": long, "outputPrice": 8.0, "maxPromptTokens": 1_000_000}})).unwrap();
        for (price, default) in [(2.0, LONG), (4.0, "default")] {
            let st = State { copilot: Some(Account { contexts: HashMap::from([("m".to_string(), contexts(&prices(price)).unwrap())]), ..quota() }), ..Default::default() };
            let extra = offer(&st, "copilot:m").extras.remove(0);
            assert_eq!((extra.default.as_str(), extra.choices[0].label.as_str(), extra.choices[1].label.as_str()), (default, "128K", "1.0M"));
        }
        assert!(contexts(&serde_json::from_value(json!({"maxPromptTokens": 128_000})).unwrap()).is_none());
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
        for paid in [false, true] {
            q.paid = paid;
            assert_eq!(q.admit(true, None, 5.0), Ok(()));
            assert_eq!(q.admit(false, None, 5.0), Err("no balance".into()));
            assert_eq!(q.admit(false, Some("another"), 5.0), Err("no balance".into()));
            assert_eq!(q.admit(false, Some(&q.login), 5.0), Ok(()));
        }
        let mut st = State { copilot: Some(q), ..Default::default() };
        st.settings.copilot.enabled = true;
        assert!(!available(&st));
        assert_eq!(crate::ui::plan_limits(&st, Provider::Copilot)[0].1, None);
        st.settings.copilot_unattended = Some("me@github.com".into());
        assert!(available(&st));
    }

    #[test]
    fn an_account_with_paid_usage_works_and_only_unattended_work_needs_consent_past_the_allowance() {
        let mut q = quota();
        q.paid = true;
        assert_eq!(q.admit(true, None, 5.0), Ok(()));
        assert_eq!(q.admit(false, None, 5.0), Ok(()));
        q.left = 5.0;
        assert_eq!(q.admit(true, None, 5.0), Ok(()));
        assert!(q.admit(false, None, 5.0).unwrap_err().contains("Unattended use"));
        q.left = 0.0;
        assert_eq!(q.admit(true, None, 5.0), Ok(()));
        assert_eq!(q.admit(false, None, 5.0), Err(EXHAUSTED.into()));
        assert_eq!(q.admit(false, Some("another"), 5.0), Err(EXHAUSTED.into()));
        assert_eq!(q.admit(false, Some(&q.login), 5.0), Ok(()));
        q.paid = false;
        assert_eq!(q.admit(true, Some(&q.login), 5.0), Err(EXHAUSTED.into()));
        assert_eq!(q.admit(false, Some(&q.login), 5.0), Err(EXHAUSTED.into()));
        q.left = 5.0;
        assert_eq!(q.admit(true, None, 5.0), Ok(()));
        assert!(q.admit(false, Some(&q.login), 5.0).is_err());
    }

    #[test]
    fn a_nearly_used_allowance_warns_once_and_an_unverified_one_never() {
        let dir = TestDir::new();
        let core = dir.core();
        let warned = |left: f64, unverified: Option<String>| {
            assert!(remember(&core, Ok(Account { left, reset: 4_000_000_000, unverified, ..quota() })));
            core.take_usage_warnings().into_iter().map(|(text, _)| text).collect::<Vec<_>>()
        };
        assert!(warned(50.0, None).is_empty());
        assert!(warned(4.0, Some("no balance".into())).is_empty());
        assert!(warned(4.0, None)[0].starts_with("Copilot plan has 4% left"));
        assert!(warned(3.0, None).is_empty());
    }

    #[test]
    fn copilot_is_available_until_its_allowance_runs_low_or_resets() {
        let mut st = State { copilot: Some(quota()), ..Default::default() };
        assert!(!available(&st));
        st.settings.copilot.enabled = true;
        assert!(available(&st));
        st.copilot.as_mut().unwrap().paid = true;
        assert!(available(&st));
        st.copilot.as_mut().unwrap().observed -= 600;
        assert!(available(&st));
        st.copilot.as_mut().unwrap().left = 5.0;
        assert!(!available(&st));
        st.copilot.as_mut().unwrap().left = 50.0;
        st.copilot.as_mut().unwrap().reset = unix_now() - 1;
        assert!(!available(&st));
        assert_eq!(crate::ui::plan_limits(&st, Provider::Copilot)[0].1, None);
        (st.copilot, st.copilot_error) = (None, "signed out".into());
        assert_eq!(refusal(&st), Some("signed out".into()));
        st.copilot = Some(Account { left: 0.0, ..quota() });
        assert_eq!(refusal(&st), Some(EXHAUSTED.into()));
        st.copilot = Some(spent_but_paid());
        assert!(refusal(&st).unwrap().contains("Unattended use"));
    }

    #[test]
    fn newer_and_stronger_models_come_first() {
        let sorted = |ids: &[&str]| {
            let mut models: Vec<_> = ids.iter().map(|id| (format!("copilot:{id}"), String::new())).collect();
            strongest_first(&mut models);
            models.into_iter().map(|(id, _)| id["copilot:".len()..].to_string()).collect::<Vec<_>>()
        };
        assert_eq!(
            sorted(&[
                "claude-sonnet-5.5", "gpt-5-mini", "claude-sonnet-5.6", "gemini-3-pro", "claude-opus-5.5", "grok-4", "claude-opus-5.6",
                "gpt-6-luna", "claude-opus-4.10", "claude-opus-4.9", "claude-haiku-5.5", "gpt-4.1", "gemini-4-hydrogen", "claude-opus-5",
                "gpt-6-sol", "gpt-6-astra", "claude-fable-5.2", "gpt-4o", "raptor-mini", "grok-5", "gpt-oss-120b", "o3", "o4-mini", "gpt-5",
                "gemini-3-flash",
            ]),
            [
                "claude-fable-5.2", "claude-opus-5.6", "claude-opus-5.5", "claude-opus-5", "claude-opus-4.10", "claude-opus-4.9",
                "claude-sonnet-5.6", "claude-sonnet-5.5", "claude-haiku-5.5", "gpt-6-astra", "gpt-6-sol", "gpt-6-luna", "gpt-5",
                "gpt-5-mini", "gpt-4.1", "gpt-4o", "gpt-oss-120b", "o4-mini", "o3", "gemini-4-hydrogen", "gemini-3-pro", "gemini-3-flash",
                "grok-5", "grok-4", "raptor-mini",
            ]
        );
        assert_eq!(sorted(&["claude-opus-5-5", "claude-opus-5-6", "claude-opus-4-20250514"]), ["claude-opus-5-6", "claude-opus-5-5", "claude-opus-4-20250514"]);
    }

    #[test]
    fn events_preserve_routing_and_record_served_models() {
        let h = host();
        h.core.edit_turn(&h.id, h.turn, |t| {
            t.session = Some("one".into());
            event(&h.core.store, t, &[], "assistant.message_delta", &json!({"messageId":"m","deltaContent":"Hi"})).unwrap();
            event(&h.core.store, t, &[], "assistant.message", &json!({"messageId":"m","content":"Hi!"})).unwrap();
            event(&h.core.store, t, &[], "assistant.usage", &json!({"model":"auto","responseModel":"claude-sonnet","inputTokens":9})).unwrap();
            event(&h.core.store, t, &[], "assistant.usage", &json!({"model":"gpt-5","outputTokens":5})).unwrap();
            event(&h.core.store, t, &[], "session.usage_info", &json!({"tokenLimit":1000,"currentTokens":55})).unwrap();
            assert_eq!(t.served_models, ["claude-sonnet", "gpt-5"]);
            assert_eq!(t.item_mut("m").unwrap().text, "Hi!");
            assert_eq!((t.usage.input, t.usage.output, t.context_tokens, t.context_window), (9, 5, 55, 1000));
            assert_eq!(t.model, "copilot:auto");
            assert_eq!(t.session.as_deref(), Some("one"));
            event(&h.core.store, t, &[], "assistant.message", &json!({"messageId":"empty","content":""})).unwrap();
            assert!(t.item_mut("empty").is_none());
            assert!(event(&h.core.store, t, &[], "assistant.message", &json!({})).is_err());
            event(&h.core.store, t, &[], "session.compaction_complete", &json!({"success":false})).unwrap();
            assert!(!t.items.iter().any(|i| i.text == crate::state::COMPACTED));
            event(&h.core.store, t, &[], "session.compaction_complete", &json!({"success":true})).unwrap();
            assert_eq!(t.items.last().unwrap().text, crate::state::COMPACTED);
            event(&h.core.store, t, &[], "session.compaction_complete", &json!({"success":true,"preCompactionTokens":1_240_000,"postCompactionTokens":99_400})).unwrap();
            assert_eq!((t.items.last().unwrap().text.as_str(), t.context_tokens), ("Context compacted 1.2M → 99K tokens", 99_400));
        });
    }

    #[test]
    fn auto_says_where_it_routed_before_the_reply_and_only_when_that_changes() {
        let h = host();
        let sent = |kind: &str, agent: Value, data: Value| -> sdk::SessionEvent {
            serde_json::from_value(json!({"id": "e", "timestamp": "2027-01-01T00:00:00Z", "parentId": null, "type": kind, "agentId": agent, "data": data})).unwrap()
        };
        let resolved = |data: Value| sent("session.auto_mode_resolved", Value::Null, data);
        let luna = resolved(json!({"chosenModel": "gpt-6-luna", "selectionReason": " Routing task to gpt-6-luna\n"}));
        assert_eq!(route(&luna), Some("gpt-6-luna"));
        assert_eq!(route(&resolved(json!({}))), None);
        assert_eq!(route(&sent("session.auto_mode_resolved", json!("helper"), luna.data.clone())), None, "a helper's own route is not the chat's");
        assert_eq!(route(&sent("assistant.message", Value::Null, luna.data.clone())), None);
        h.core.edit_turn(&h.id, h.turn, |t| {
            let lines = |t: &Thread| t.items.iter().filter(|i| i.kind == Kind::Notice).map(|i| i.text.clone()).collect::<Vec<_>>();
            let before = lines(t).len();
            show_route(t, &luna.data, "gpt-6-luna", "GPT-6 Luna");
            event(&h.core.store, t, &[], "assistant.message", &json!({"messageId": "m", "content": "Hi"})).unwrap();
            event(&h.core.store, t, &[], "assistant.usage", &json!({"model": "auto", "responseModel": "gpt-6-luna"})).unwrap();
            show_route(t, &luna.data, "gpt-6-luna", "GPT-6 Luna");
            assert_eq!(lines(t)[before..], ["Routing task to gpt-6-luna"], "GitHub's own words, once");
            let at = |t: &Thread, wanted: &str| t.items.iter().position(|i| i.text == wanted).unwrap();
            assert!(at(t, "Routing task to gpt-6-luna") < at(t, "Hi"));
            assert_eq!(t.served_models, ["gpt-6-luna"]);
            show_route(t, &json!({}), "claude-opus-5.6", "Claude Opus 5.6");
            event(&h.core.store, t, &[], "assistant.usage", &json!({"model": "auto", "responseModel": "gpt-5"})).unwrap();
            show_route(t, &json!({"selectionReason": "Selected for\ncomplex reasoning"}), "gpt-6-luna", "GPT-6 Luna");
            assert_eq!(lines(t)[before + 1..], ["Routing to Claude Opus 5.6", "Copilot used gpt-5", "Selected for complex reasoning · GPT-6 Luna"]);
            show_route(t, &json!({"selectionReason": "x".repeat(900)}), "long", "Long");
            assert!(!t.items.last().unwrap().text.contains('\n') && t.items.last().unwrap().text.chars().count() < 280);
            let shown = t.items.len();
            t.model = "copilot:gpt-5".into();
            show_route(t, &json!({}), "gpt-5", "GPT-5");
            assert_eq!(t.items.len(), shown, "a picked model is never announced");
        });
        h.core.edit(&h.id, |t| (t.status, t.model) = (Status::Idle, "copilot:auto".into()));
        h.core.set_model(&h.id, Provider::Copilot, "copilot:gpt-5", None);
        h.core.set_model(&h.id, Provider::Copilot, "copilot:auto", None);
        assert_eq!(h.core.lock().thread(&h.id).unwrap().harness.routed, None, "coming back to Auto says it again");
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
                ("task", json!({"prompt":"run","run_in_background":true})),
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
    fn a_captains_queued_job_does_not_count_as_the_persons_message() {
        let h = host();
        h.core.update(|st| st.settings.copilot.path = "/nonexistent/copilot".into());
        let job = format!("{} Pinch, not from the user.\n\nfix it", crate::core::JOB_PREFIX);
        assert!(h.core.prepare_send(&h.id, &job, vec![]).is_none());
        h.core.end_turn(&h.id, h.turn, TurnEnd::Completed(None));
        let st = h.core.lock();
        let t = st.thread(&h.id).unwrap();
        assert_eq!((t.turn, t.interactive_turn), (h.turn + 1, None));
    }

    #[test]
    fn a_low_balance_stays_low_until_it_resets_even_when_the_reading_is_old() {
        let mut st = State { copilot: Some(quota()), ..Default::default() };
        let now = unix_now();
        let mut read = |left: f64, reset: i64, unverified: Option<&str>| {
            let q = st.copilot.as_mut().unwrap();
            (q.left, q.reset, q.observed, q.unverified) = (left, reset, now - 3600, unverified.map(String::from));
            st.spent(Provider::Copilot, now)
        };
        assert!(read(0.0, now + 60, None));
        assert!(!read(0.5, now + 60, None));
        assert!(!read(0.0, now - 60, None));
        assert!(!read(0.0, now + 60, Some("no balance")));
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
        assert_eq!(hook("task", json!({"prompt":"x"})), "allow");
        h.core.edit(&h.id, |t| t.captain = Some(Default::default()));
        assert_eq!(hook("task", json!({"prompt":"x"})), "deny");
        assert!(action("mcp", &json!({"serverName":"leo","toolName":"leo-leo_run","args":{"code":"return 1"}}), &[]).is_some());
    }

    fn servers(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn hook(h: &Host, name: &str, args: Value) -> String {
        let cwd = {
            let st = h.core.lock();
            thread_dir(&st, st.thread(&h.id).unwrap())
        };
        let input: PreToolUseInput =
            serde_json::from_value(json!({"sessionId":"test","timestamp":0.0,"cwd":cwd,"toolName":name,"toolArgs":args})).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(h.on_pre_tool_use(input, HookContext { session_id: SessionId::new("test") })).unwrap().permission_decision.unwrap()
    }

    #[test]
    fn only_ordinary_threads_get_the_network_and_your_servers() {
        let mut h = host();
        let dir = TestDir::new();
        let base = |fixing, open| sandbox(dir.0.to_str().unwrap(), &dir.0, &[], &Default::default(), fixing, open, true).unwrap();
        let network = |config| serde_json::to_value(config).unwrap()["userPolicy"]["network"].clone();
        assert_eq!(network(base(false, true)), json!({"allowOutbound":true,"allowLocalNetwork":true}));
        assert_eq!(network(base(false, false)), json!({"allowOutbound":false,"allowLocalNetwork":false}));
        assert_eq!(network(base(true, false)), json!({"allowOutbound":false,"allowLocalNetwork":false}));
        assert_eq!(network(serving(base(true, false))), json!({"allowOutbound":false,"allowLocalNetwork":true}));
        let paths = |config, key: &str| serde_json::to_value(config).unwrap()["userPolicy"]["filesystem"][key].to_string();
        let real = gate::resolve(&dir.0);
        let named = |name: &str| json!(real.join(name)).to_string();
        for (open, commits) in [(true, true), (false, false)] {
            assert_eq!(paths(base(false, open), "readonlyPaths").contains(&named(".git")), !commits);
            assert_eq!(paths(base(false, open), "readwritePaths").contains(".cargo/registry"), commits);
        }
        assert!(paths(base(false, true), "readonlyPaths").contains(&named(".git/hooks")));
        let temp = |open, temp| {
            let config = sandbox(dir.0.to_str().unwrap(), &dir.0, &[], &Default::default(), false, open, temp).unwrap();
            paths(config, "readwritePaths").contains("\"/tmp\"")
        };
        assert_eq!((temp(true, true), temp(true, false), temp(false, true)), (true, false, false));
        let thread = |h: &Host| h.core.lock().thread(&h.id).unwrap().summary();
        assert!(unlocked(&h.core, &thread(&h)) && h.keeps_servers());
        h.core.edit(&h.id, |t| t.walled = true);
        assert!(!unlocked(&h.core, &thread(&h)));
        h.core.edit(&h.id, |t| (t.walled, t.harness.pull.fixing) = (false, Some(Default::default())));
        assert!(!unlocked(&h.core, &thread(&h)));
        h.custom = false;
        assert!(!h.keeps_servers());
        let project = h.core.lock().thread(&h.id).unwrap().project.clone();
        h.custom = true;
        h.core.edit(&h.id, |t| t.harness.pull.fixing = None);
        h.id = h.core.new_thread(&project, Provider::Copilot, "copilot:auto", Some(&h.id));
        assert!(!h.keeps_servers());
        h.core.edit(&h.id, |t| t.connectors = true);
        assert!(h.keeps_servers());
    }

    #[test]
    fn only_your_own_enabled_servers_are_kept() {
        let found: Vec<sdk::rpc::DiscoveredMcpServer> = serde_json::from_value(json!([
            {"name":"docs","enabled":true,"source":"user","configuration":{"url":"https://example.com/mcp"}},
            {"name":"files","enabled":true,"source":"plugin","configuration":{"command":"files","args":["--stdio"]}},
            {"name":"off","enabled":false,"source":"user","configuration":{"command":"off"}},
            {"name":"repo","enabled":true,"source":"workspace","configuration":{"command":"repo"}},
            {"name":"leo","enabled":true,"source":"user","configuration":{"command":"other"}},
            {"name":"bare","enabled":true,"source":"user"},
        ]))
        .unwrap();
        let kept = user_servers(&found);
        assert_eq!(kept.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["docs", "files"]);
        assert!(matches!(kept[0].1, sdk::McpServerConfig::Http(_)) && matches!(kept[1].1, sdk::McpServerConfig::Stdio(_)));
    }

    #[test]
    fn a_tool_from_settings_joins_copilot_unless_copilot_has_its_own() {
        let h = host();
        let tool = |name: &str| crate::tools::Tool { id: name.into(), name: name.into(), command: "notes".into(), on: true, ..Default::default() };
        h.core.update(|st| st.settings.tools = vec![tool("Linear"), tool("Notes")]);
        let found: Vec<sdk::rpc::DiscoveredMcpServer> = serde_json::from_value(json!([
            {"name":"linear","enabled":false,"source":"user"},
            {"name":"notes","enabled":true,"source":"workspace"},
        ]))
        .unwrap();
        let names = |h: &Host| shared_tools(h, &found).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        assert_eq!(names(&h), ["notes"]);
        h.core.edit(&h.id, |t| t.walled = true);
        assert!(names(&h).is_empty());
    }

    #[test]
    fn a_sibling_repo_opens_for_writing_but_not_its_hooks() {
        let dir = crate::core::tests::TestDir::new();
        let (core, _, [api, _]) = crate::core::tests::shop(&dir);
        let id = core.new_thread(&api, Provider::Copilot, "default", None);
        let web = dir.0.join("shop/web").canonicalize().unwrap();
        let own = dir.0.join("shop/api");
        let files = |open| serde_json::to_value(sandbox(&own.to_string_lossy(), &dir.0.join("tokens"), &[], &core.reach(&id), false, open, true).unwrap()).unwrap()["userPolicy"]["filesystem"].clone();
        let has = |files: &Value, list: &str, path: &Path| files[list].as_array().unwrap().contains(&json!(path));
        let open = files(true);
        assert!(has(&open, "readwritePaths", &web) && has(&open, "readonlyPaths", &web.join(".git/hooks")));
        core.edit(&id, |t| t.walled = true);
        let walled = files(false);
        assert!(!has(&walled, "readwritePaths", &web));
        let st = core.lock();
        assert!(st.walls(st.thread(&id).unwrap(), &dir.0).iter().any(|wall| web.starts_with(wall)));
    }

    #[test]
    fn calls_to_kept_servers_reach_the_gate_and_unknown_ones_are_refused() {
        let named = |name: &str, known: &[&str]| user_tool(name, &servers(known));
        assert_eq!(named("my-docs-find_page", &["my docs", "my"]).as_deref(), Some("mcp__my docs__find_page"));
        assert_eq!(named("docs-", &["docs"]), None);
        assert_eq!(named("docsfind", &["docs"]), None);
        assert_eq!(named("bash", &["docs"]), None);
        let mut h = host();
        assert_eq!(hook(&h, "docs-find", json!({})), "deny");
        h.servers = OnceLock::from(servers(&["docs", "github"]));
        assert_eq!(hook(&h, "docs-find", json!({})), "allow");
        assert_eq!(hook(&h, "other-find", json!({})), "deny");
        h.core.edit(&h.id, |t| t.ask_push = true);
        assert_eq!(hook(&h, "github-create_pull_request", json!({"title":"x"})), "deny");
        assert_eq!(hook(&h, "docs-find", json!({})), "allow");
        h.core.edit(&h.id, |t| (t.ask_push, t.harness.pull.fixing) = (false, Some(Default::default())));
        assert_eq!(hook(&h, "docs-find", json!({})), "deny");
        h.core.edit(&h.id, |t| t.harness.pull.fixing = None);
        h.custom = false;
        for (name, args) in [("docs-find", json!({})), ("grep", json!({"pattern":"x"})), ("web_fetch", json!({"url":"https://example.com"}))] {
            assert_eq!(hook(&h, name, args), "deny", "{name}");
        }
        h.core.edit_turn(&h.id, h.turn, |t| {
            let known = servers(&["docs"]);
            let mut run = |id: &str, name: &str| {
                event(&h.core.store, t, &known, "tool.execution_start", &json!({"toolCallId":id,"toolName":name})).unwrap();
                event(&h.core.store, t, &known, "tool.execution_complete", &json!({"toolCallId":id,"success":true,"result":{"content":"found"}}))
            };
            assert!(run("known", "docs-find").is_ok());
            assert!(run("unknown", "other-find").is_err());
            let item = t.item_mut("known").unwrap();
            assert_eq!((item.text.as_str(), item.detail.as_str(), item.done), ("mcp__docs__find", "found", true));
        });
    }

    #[test]
    fn searches_stay_in_the_folder_and_fetches_stay_on_the_web() {
        let h = host();
        let folder = PathBuf::from({
            let st = h.core.lock();
            thread_dir(&st, st.thread(&h.id).unwrap())
        });
        std::fs::create_dir_all(folder.join("src")).unwrap();
        std::os::unix::fs::symlink("/", folder.join("root")).unwrap();
        for (name, args, expected) in [
            ("grep", json!({"pattern":"x"}), "allow"),
            ("grep", json!({"pattern":"x","path":"src"}), "allow"),
            ("grep", json!({"pattern":"x","path":folder}), "allow"),
            ("grep", json!({"pattern":"x","path":"/etc"}), "deny"),
            ("grep", json!({"pattern":"x","path":"root"}), "deny"),
            ("grep", json!({"pattern":"x","path":"../"}), "deny"),
            ("grep", json!({"pattern":"x","path":"~"}), "deny"),
            ("grep", json!({"pattern":"x","path":7}), "deny"),
            ("grep", json!({"pattern":"x","paths":["/etc"]}), "deny"),
            ("glob", json!({"pattern":"**/*.rs"}), "allow"),
            ("glob", json!({"pattern":"../**"}), "deny"),
            ("glob", json!({"pattern":"/etc/*"}), "deny"),
            ("web_fetch", json!({"url":"https://example.com"}), "allow"),
            ("web_fetch", json!({"url":"file:///etc/hosts"}), "deny"),
            ("web_search", json!({"query":"egui"}), "allow"),
            ("sql", json!({"query":"UPDATE todos SET status = 'done' WHERE id = 'a'"}), "allow"),
            ("sql", json!({"query":"SELECT * FROM todos","database":"session_store"}), "deny"),
        ] {
            assert_eq!(hook(&h, name, args.clone()), expected, "{name} {args}");
        }
    }

    #[test]
    fn only_todo_queries_count_as_a_plan() {
        for query in [
            "INSERT INTO todos (id, title) VALUES ('a', 'Drop; the -- table'), ('b', 'It''s fine');",
            "select * from todos; delete from todo_deps where todo_id = 'a'",
        ] {
            assert!(todo_query(query), "{query}");
        }
        for query in [
            "",
            ";",
            "SELECT * FROM turns",
            "SELECT 'todos' FROM turns",
            "SELECT * FROM turns -- todos",
            "ATTACH DATABASE 'x' AS todos",
            "DROP TABLE todos",
            "SELECT * FROM todos; PRAGMA writable_schema = 1",
            "SELECT * FROM todos WHERE id = 'a",
        ] {
            assert!(!todo_query(query), "{query}");
        }
    }

    #[test]
    fn thinking_live_output_edits_and_the_plan_are_shown() {
        let h = host();
        h.core.edit_turn(&h.id, h.turn, |t| {
            let mut on = |kind: &str, d: Value| event(&h.core.store, t, &[], kind, &d).unwrap();
            on("assistant.reasoning_delta", json!({"reasoningId":"r","deltaContent":"Look"}));
            on("assistant.reasoning_delta", json!({"reasoningId":"r","deltaContent":"ing"}));
            on("assistant.reasoning", json!({"reasoningId":"r","content":""}));
            on("tool.execution_start", json!({"toolCallId":"b","toolName":"bash","arguments":{"command":"cargo test"}}));
            on("tool.shell_output", json!({"toolCallId":"b","text":"é".repeat(5000),"sequence":0}));
            on("tool.shell_output", json!({"toolCallId":"b","text":"last line","sequence":1}));
            on("tool.execution_start", json!({"toolCallId":"e","toolName":"edit","arguments":{"path":"a","old_str":"one","new_str":"two"}}));
            on("tool.execution_start", json!({"toolCallId":"s","toolName":"sql","arguments":{"query":"SELECT * FROM todos"}}));
            on("tool.execution_complete", json!({"toolCallId":"s","success":true}));
            assert!(t.item_mut("s").is_none());
            let thought = t.item_mut("r").unwrap();
            assert_eq!((&thought.kind, thought.text.as_str(), thought.done), (&Kind::Thinking, "Looking", true));
            let shell = t.item_mut("b").unwrap();
            assert!(shell.detail.ends_with("last line") && shell.detail.len() <= 8192 && !shell.done);
            assert!(shell.running.is_some_and(|running| running.output));
            assert_eq!(t.item_mut("e").unwrap().diff, "- one\n+ two");
            let mut on = |kind: &str, d: Value| event(&h.core.store, t, &[], kind, &d).unwrap();
            on("tool.execution_complete", json!({"toolCallId":"b","success":true,"result":{"content":"ok"}}));
            on("tool.shell_output", json!({"toolCallId":"b","text":"late","sequence":2}));
            assert_eq!(t.item_mut("b").unwrap().detail, "ok");
        });
        let row = |title: &str, status: &str| serde_json::from_value(json!({"id":title,"title":title,"status":status})).unwrap();
        let plan = steps(vec![row("a", "done"), row("b", "in_progress"), row("c", "blocked"), row(" ", "done")]);
        assert_eq!(
            plan.into_iter().map(|s| (s.text, s.status)).collect::<Vec<_>>(),
            [("a".into(), StepStatus::Done), ("b".into(), StepStatus::Active), ("c".into(), StepStatus::Pending)]
        );
    }

    #[test]
    fn a_spent_allowance_mid_turn_is_a_usage_limit_with_a_reset() {
        let h = host();
        h.core.update(|st| st.copilot = Some(quota()));
        let failed = |d: &Value| {
            let mut result = Ok(());
            h.core.edit_turn(&h.id, h.turn, |t| result = event(&h.core.store, t, &[], "session.error", d));
            result.unwrap_err()
        };
        for d in [
            json!({"errorType":"quota","message":"m"}),
            json!({"errorType":"query","statusCode":402,"message":"m"}),
            json!({"errorType":"rate_limit","errorCode":"user_weekly_rate_limited","message":"m","retryAfterSeconds":90}),
        ] {
            assert_eq!(failed(&d), EXHAUSTED);
        }
        assert_ne!(failed(&json!({"errorType":"rate_limit","message":"m"})), EXHAUSTED);
        assert_ne!(failed(&json!({"errorType":"rate_limit","errorCode":"user_global_rate_limited","message":"m"})), EXHAUSTED);
        let stored = h.core.lock().copilot.as_ref().unwrap().reset;
        exhausted(&h.core, &json!({}));
        assert_eq!(h.core.lock().copilot.as_ref().map(|q| (q.left, q.reset)), Some((0.0, stored)));
        exhausted(&h.core, &json!({"retryAfterSeconds":90}));
        let reset = h.core.lock().copilot.as_ref().unwrap().reset;
        assert!((unix_now() + 80..=unix_now() + 90).contains(&reset));
        assert!(!available(&h.core.lock()));
        h.core.end_turn(&h.id, h.turn, TurnEnd::Failed(EXHAUSTED.into()));
        assert_eq!(h.core.lock().thread(&h.id).unwrap().resume_at, Some(reset));
    }

    fn approve(h: &Host, name: &str, args: Value, then: impl FnOnce(&str)) -> (Result<(), String>, bool) {
        let pending = Active { turn: h.turn, pid: i32::MAX as u32, pending: HashMap::new(), steering: None };
        h.core.copilot.lock().unwrap().insert(h.id.clone(), pending);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut asked = false;
        let result = rt.block_on(async {
            let judged = h.judge(name, &args, false);
            tokio::pin!(judged);
            tokio::select! {
                biased;
                result = &mut judged => return result,
                _ = tokio::task::yield_now() => {}
            }
            asked = true;
            let item = h.core.lock().thread(&h.id).unwrap().items.last().unwrap().id.clone();
            then(&item);
            judged.await
        });
        (result, asked)
    }

    #[test]
    fn a_question_nobody_can_answer_is_refused_with_what_to_do_instead() {
        let h = host();
        let question = || json!({"question": "Which database?"});
        assert_eq!(approve(&h, "ask_user", question(), |_| ()), (Ok(()), false));
        h.core.update(|st| st.settings.autonomous = true);
        h.core.edit(&h.id, |t| t.parent = Some("lead".into()));
        assert_eq!(approve(&h, "ask_user", question(), |_| ()), (Err(crate::claude::NOBODY.into()), false));
    }

    #[test]
    fn allow_here_remembers_a_command_except_in_locked_threads() {
        let h = host();
        h.core.update(|st| st.settings.autonomous = false);
        let command = || json!({"command":"rm -rf .git"});
        assert_eq!(approve(&h, "bash", command(), |item| assert!(h.core.allow_here(&h.id, item))), (Ok(()), true));
        assert_eq!(approve(&h, "bash", command(), |_| ()), (Ok(()), false));
        h.core.edit(&h.id, |t| t.walled = true);
        let refused = approve(&h, "bash", command(), |item| {
            assert!(!h.core.allow_here(&h.id, item));
            assert!(h.core.answer_approval(&h.id, item, false, None));
        });
        assert!(refused.0.is_err() && refused.1);
        h.core.edit(&h.id, |t| (t.walled, t.harness.pull.fixing) = (false, Some(Default::default())));
        assert!(!h.core.lock().thread(&h.id).unwrap().can_remember_command());
    }

    #[test]
    fn a_form_becomes_questions_and_typed_answers() {
        let schema = json!({"type":"object","required":["db"],"properties":{
            "db":{"type":"string","description":"Which database?","enum":["sqlite","postgres"]},
            "tier":{"type":"string","oneOf":[{"const":"s","title":"Small"},{"const":"l","title":"Large"}]},
            "parts":{"type":"array","title":"Parts","items":{"anyOf":[{"const":"ui","title":"UI"},{"const":"api","title":"API"}]}},
            "tests":{"type":"boolean"},
            "count":{"type":"integer"},
        }});
        let questions = form(&schema);
        let find = |id: &str| questions.iter().position(|q| q.id == id).unwrap();
        assert_eq!(questions[find("db")].question, "Which database?");
        assert!(questions[find("parts")].multi && !questions[find("db")].multi);
        assert_eq!(questions[find("tests")].options.iter().map(|o| o.0.as_str()).collect::<Vec<_>>(), ["Yes", "No"]);
        let answered = |given: &[(&str, &[&str])], strict| {
            let mut answers = vec![vec![]; questions.len()];
            for (id, values) in given {
                answers[find(id)] = values.iter().map(|v| v.to_string()).collect();
            }
            filled(&schema, &questions, &answers, strict)
        };
        assert_eq!(
            answered(&[("db", &["sqlite"]), ("tier", &["Large"]), ("parts", &["UI", "API"]), ("tests", &["No"]), ("count", &["3"])], true),
            Some(json!({"db":"sqlite","tier":"l","parts":["ui","api"],"tests":false,"count":3}))
        );
        assert_eq!(answered(&[("db", &["mysql"])], false), Some(json!({"db":"mysql"})));
        assert_eq!(answered(&[("db", &["mysql"])], true), None);
        assert_eq!(answered(&[("tests", &["Yes"])], false), None);
        assert_eq!(answered(&[("db", &["sqlite"]), ("count", &["many"])], false), None);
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
            event(&h.core.store, t, &[], "tool.execution_start", &json!({"toolCallId":"a","toolName":"mystery","arguments":{}})).unwrap();
            event(&h.core.store, t, &[], "tool.execution_complete", &json!({"toolCallId":"a","success":false})).unwrap();
            assert!(event(&h.core.store, t, &[], "tool.execution_complete", &json!({"toolCallId":"a","success":true})).is_err());
        });
    }

    #[test]
    fn sub_agents_pass_the_same_gate_and_stay_out_of_the_chat() {
        let mut h = host();
        let call = |h: &Host, name: &str, args: Value| {
            let cwd = {
                let st = h.core.lock();
                thread_dir(&st, st.thread(&h.id).unwrap())
            };
            let input: PreToolUseInput =
                serde_json::from_value(json!({"sessionId":"child","timestamp":0.0,"cwd":cwd,"toolName":name,"toolArgs":args})).unwrap();
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(h.on_pre_tool_use(input, HookContext { session_id: SessionId::new("test") })).unwrap().permission_decision.unwrap()
        };
        assert_eq!(call(&h, "view", json!({"path":"Cargo.toml"})), "allow");
        assert_eq!(call(&h, "bash", json!({"command":"git reset --hard"})), "deny");
        assert_eq!(call(&h, "mystery", json!({})), "deny");
        h.core.edit(&h.id, |t| t.scout = true);
        assert_eq!(call(&h, "create", json!({"path":"a","file_text":"x"})), "deny");
        h.core.edit(&h.id, |t| (t.scout, t.session) = (false, Some("test".into())));

        let see = |h: &Host, kind: &str, d: Value| h.core.see_helpers(&h.id, helper(kind, &d).into_iter().collect());
        let before = h.core.lock().thread(&h.id).unwrap().items.len();
        see(&h, "tool.execution_start", json!({"toolCallId":"a","toolName":"task","arguments":{"prompt":"look","description":"Find the cause"}}));
        see(&h, "subagent.started", json!({"toolCallId":"a","agentDisplayName":"Explore","model":"gpt-5"}));
        let mut asked = HashSet::new();
        for (kind, d) in [
            ("assistant.message", json!({"messageId":"m","content":"child words"})),
            ("assistant.usage", json!({"model":"gpt-5","inputTokens":100,"outputTokens":7})),
            ("session.error", json!({"errorType":"query"})),
            ("tool.execution_start", json!({"toolCallId":"v","toolName":"view","arguments":{"path":"a"}})),
            ("tool.execution_complete", json!({"toolCallId":"v","success":true})),
            ("tool.execution_start", json!({"toolCallId":"x","toolName":"mystery"})),
            ("tool.execution_complete", json!({"toolCallId":"x","success":false})),
        ] {
            assert_eq!(h.inside(kind, &d, &mut asked), Ok(()), "{kind}");
        }
        let unasked = |call: &str, asked: &mut HashSet<String>| h.inside("tool.execution_complete", &json!({"toolCallId":call,"success":true}), asked).is_err();
        assert!(unasked("x", &mut asked) && unasked("never started", &mut asked));
        let loose = json!({"toolCallId":"l","toolName":"bash","arguments":{"command":"ls","requestSandboxBypass":true}});
        assert_eq!(h.inside("tool.execution_start", &loose, &mut asked), Ok(()));
        assert!(unasked("l", &mut asked));
        {
            let st = h.core.lock();
            let t = st.thread(&h.id).unwrap();
            assert_eq!((t.items.len(), t.usage.input, t.usage.output, t.served_models.len()), (before, 100, 7, 0), "a helper that only read wrote nothing");
            assert_eq!((t.helpers[0].name.as_str(), t.helpers[0].model.as_str(), t.helpers[0].status), ("Find the cause", "gpt-5", HelperStatus::Running));
        }
        let edit = json!({"toolCallId":"e","toolName":"create","model":"claude-haiku-5.5","arguments":{"path":"a","file_text":"x"}});
        assert_eq!(h.inside("tool.execution_start", &edit, &mut asked), Ok(()));
        assert_eq!(h.core.lock().thread(&h.id).unwrap().served_models, ["claude-haiku-5.5"]);
        see(&h, "subagent.completed", json!({"toolCallId":"a","totalTokens":107,"durationMs":1200}));
        see(&h, "tool.execution_start", json!({"toolCallId":"c","toolName":"task","model":"gpt-5","arguments":{}}));
        see(&h, "tool.execution_complete", json!({"toolCallId":"c","success":false}));
        see(&h, "tool.execution_complete", json!({"toolCallId":"other","success":false}));
        see(&h, "tool.execution_start", json!({"toolCallId":"b","toolName":"task","arguments":{"prompt":"more"}}));
        see(&h, "subagent.failed", json!({"toolCallId":"b","error":"no model"}));
        let helpers = h.core.lock().thread(&h.id).unwrap().helpers.clone();
        assert_eq!((helpers[0].status, helpers[0].tokens, helpers[0].millis), (HelperStatus::Done, 107, 1200));
        assert_eq!((helpers[1].model.as_str(), helpers[1].status), ("", HelperStatus::Stopped), "a refused helper does not keep running");
        assert_eq!((helpers[2].name.as_str(), helpers[2].status, helpers[2].report.as_str()), ("Agent", HelperStatus::Failed, "no model"));

        h.custom = false;
        assert!(AGENT_TOOLS.iter().all(|tool| !h.offers(tool)));
        assert_eq!(call(&h, "view", json!({"path":"Cargo.toml"})), "deny", "a walled thread has no sub-agents to answer for");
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

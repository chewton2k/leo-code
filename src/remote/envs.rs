use super::push::{self, AlertEvent, AlertKind};
use super::{LEVEL_REFUSED, Level, PORT, Remote, Reply, answer, device_name, read_before, tailnet};
use crate::core::{Core, unix_now};
use crate::state::{QUESTION, Status};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

const MACS_FILE: &str = "env-macs";
const MAX_REPLY_BYTES: usize = 64 * 1024;
const MAX_FORWARD_REPLY_BYTES: usize = 512 * 1024;
const MAX_CACHE_LISTING_BYTES: usize = MAX_FORWARD_REPLY_BYTES;
const MAX_CACHE_TRANSCRIPTS: usize = 8;
const MAX_CACHE_TRANSCRIPTS_BYTES: usize = 512 * 1024;
const MAX_LINE_BYTES: usize = 256;
const MAX_PEERS: usize = 256;
const MAX_IN_FLIGHT_PER_MAC: usize = 4;
const MAX_IN_FLIGHT_TOTAL: usize = 8;
const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const FORWARD_TIMEOUT: Duration = Duration::from_secs(5);
const NAME_CAP: usize = 64;
const RECHECK_AFTER: Duration = Duration::from_secs(20);
const WATCH_EVERY: Duration = Duration::from_secs(30);
const WATCH_TICK: Duration = Duration::from_secs(5);
const DESKTOP_ALERTS_CAP: usize = 64;
const TRACKED_CAP: usize = 4096;
const HOST_CAP: usize = 253;
const SEG_CAP: usize = 128;
const TARGET_LEVEL_REFUSED: &str = "That Mac does not allow this Mac to do that. Change it on that Mac in Settings → Environments.";
const NO_FORWARD_MSG: &str = "This action cannot be passed on to another Mac.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerInfo {
    pub name: String,
    pub online: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacState {
    Checking,
    Online,
    Offline(String),
}

fn default_true() -> bool {
    true
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedMac {
    pub id: String,
    pub name: String,
    pub host: String,
    pub level: Level,
    pub version: String,
    pub seen: i64,
    #[serde(default = "default_true")]
    pub notify: bool,
    key: String,
}

impl std::fmt::Debug for LinkedMac {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkedMac")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("host", &self.host)
            .field("level", &self.level)
            .field("version", &self.version)
            .field("seen", &self.seen)
            .field("notify", &self.notify)
            .field("key", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteDesktopAlert {
    pub mac_id: String,
    pub mac_name: String,
    pub thread_id: String,
    pub name: String,
    pub title: String,
    pub kind: AlertKind,
}

#[derive(Default)]
struct MacTracker {
    seeded: bool,
    last: HashMap<String, (Status, u64)>,
}

struct RemoteCandidate {
    thread_id: String,
    name: String,
    title: String,
    walled: bool,
    question: bool,
    kind: AlertKind,
}

fn parse_remote_status(raw: &Value) -> Option<Status> {
    serde_json::from_value::<Status>(raw.clone()).ok()
}

fn safe_remote_text(raw: Option<&str>, key: &str, fallback: &str) -> String {
    let printable: String = raw.unwrap_or("").chars().filter(|c| !c.is_control() || c.is_whitespace()).collect();
    let clipped = push::clip(&printable);
    if clipped.is_empty() || echoes(&clipped, key) {
        fallback.into()
    } else {
        clipped
    }
}

impl MacTracker {
    fn observe(&mut self, mac: &LinkedMac, listing: &Value) -> Vec<RemoteCandidate> {
        let Some(threads) = listing["threads"].as_array() else { return Vec::new() };
        let mut seen = HashSet::new();
        let mut alerts = Vec::new();
        for t in threads {
            let Some(tid) = t["id"].as_str().filter(|id| valid_seg(id) && !echoes(id, &mac.key)) else { continue };
            let Some(status) = parse_remote_status(&t["status"]) else { continue };
            let status = if t["held"].as_bool() == Some(true) { Status::Running } else { status };
            let turn = t["turn"].as_u64().unwrap_or(0);
            seen.insert(tid.to_string());
            if self.last.get(tid) == Some(&(status, turn)) {
                continue;
            }
            let was = self.last.insert(tid.to_string(), (status, turn));
            if !self.seeded {
                continue;
            }
            if ["archived", "closed", "muted"].iter().any(|flag| t[*flag].as_bool() == Some(true)) {
                continue;
            }
            let is_worker = t["parent"].as_str().is_some_and(|p| !p.is_empty());
            // A turn can start and end between two looks, so a new turn number counts as having run.
            let ran = was.is_some_and(|(before, at)| matches!(before, Status::Running | Status::WaitingApproval) || turn > at) && !is_worker;
            let stopped = t["stopped"].as_bool() == Some(true);
            let kind = match status {
                Status::WaitingApproval => AlertKind::Approval,
                Status::Failed if ran => AlertKind::Failed,
                Status::Idle if ran && !stopped => AlertKind::Finished,
                _ => continue,
            };
            let raw_who = t["captain"]["name"].as_str().or_else(|| t["who"].as_str());
            let name = safe_remote_text(raw_who, &mac.key, "An agent");
            let title = safe_remote_text(t["title"].as_str(), &mac.key, &name);
            let walled = t["walled"].as_bool() == Some(true);
            let question = !walled && kind == AlertKind::Approval && t["activity"].as_str() == Some(QUESTION);
            alerts.push(RemoteCandidate {
                thread_id: tid.to_string(),
                name,
                title,
                walled,
                question,
                kind,
            });
        }
        if self.last.len() > TRACKED_CAP {
            self.last.retain(|tid, _| seen.contains(tid));
        }
        self.seeded = true;
        alerts
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairError {
    BadCode { message: String, tries_left: Option<usize> },
    Refused(String),
    Unreachable(String),
    Save(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopAction {
    SendMessage { thread_id: String, text: String, id: String, steer: bool },
    Stop { thread_id: String },
    AnswerApproval { thread_id: String, item_id: String, allow: Option<bool>, answers: Option<Vec<Vec<String>>> },
    NewThread { project_id: String, provider: String, model: String, effort: Option<String>, text: String, id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopActionKind {
    SendMessage,
    Stop,
    AnswerApproval { item_id: String },
    NewThread { project_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopActionError {
    pub status: u16,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopActionResult {
    pub mac_id: String,
    pub thread_id: Option<String>,
    pub msg_id: Option<String>,
    pub kind: DesktopActionKind,
    pub outcome: Result<Option<String>, DesktopActionError>,
}

fn desktop_action_meta(action: &DesktopAction) -> (Option<String>, Option<String>, DesktopActionKind, ForwardSpec, Vec<u8>) {
    let err_spec = |target_path: &str, needs: Level| ForwardSpec {
        kind: ForwardKind::Env,
        needs,
        target_path: target_path.into(),
        log_path: "",
    };
    match action {
        DesktopAction::SendMessage { thread_id, text, id, steer } => {
            let mode = if *steer { "steer" } else { "queue" };
            let body = json!({"text": text, "id": id, "mode": mode}).to_string().into_bytes();
            let spec = forward_spec("POST", &["threads", thread_id, "messages"]).unwrap_or_else(|| err_spec("", Level::Send));
            (Some(thread_id.clone()), Some(id.clone()), DesktopActionKind::SendMessage, spec, body)
        }
        DesktopAction::Stop { thread_id } => {
            let spec = forward_spec("POST", &["threads", thread_id, "stop"]).unwrap_or_else(|| err_spec("", Level::Send));
            (Some(thread_id.clone()), None, DesktopActionKind::Stop, spec, b"{}".to_vec())
        }
        DesktopAction::AnswerApproval { thread_id, item_id, allow, answers } => {
            let mut obj = serde_json::Map::new();
            if let Some(a) = allow {
                obj.insert("allow".into(), json!(a));
            }
            if let Some(ans) = answers {
                obj.insert("answers".into(), json!(ans));
            }
            let body = Value::Object(obj).to_string().into_bytes();
            let spec = forward_spec("POST", &["threads", thread_id, "approvals", item_id]).unwrap_or_else(|| err_spec("", Level::Approve));
            (Some(thread_id.clone()), None, DesktopActionKind::AnswerApproval { item_id: item_id.clone() }, spec, body)
        }
        DesktopAction::NewThread { project_id, provider, model, effort, text, id } => {
            let mut obj = serde_json::Map::new();
            obj.insert("provider".into(), json!(provider));
            obj.insert("model".into(), json!(model));
            if let Some(e) = effort.as_deref().filter(|e| !e.is_empty()) {
                obj.insert("effort".into(), json!(e));
            }
            obj.insert("text".into(), json!(text));
            obj.insert("id".into(), json!(id));
            let body = Value::Object(obj).to_string().into_bytes();
            let spec = forward_spec("POST", &["projects", project_id, "threads"]).unwrap_or_else(|| err_spec("", Level::Send));
            (None, Some(id.clone()), DesktopActionKind::NewThread { project_id: project_id.clone() }, spec, body)
        }
    }
}

fn interpret_desktop_reply(
    mac_name: &str,
    mac_key: &str,
    kind: &DesktopActionKind,
    status: u16,
    text: &str,
) -> Result<Option<String>, DesktopActionError> {
    if text.contains(mac_key) {
        return Err(DesktopActionError { status: 502, message: "Refused unsafe response from the other Mac.".into() });
    }
    if status == 200 || status == 202 {
        if matches!(kind, DesktopActionKind::NewThread { .. }) {
            let parsed: Value = serde_json::from_str(text).unwrap_or(Value::Null);
            let tid = parsed["thread"]
                .as_str()
                .map(str::trim)
                .filter(|s| valid_seg(s) && !echoes(s, mac_key))
                .map(str::to_string);
            return Ok(tid);
        }
        return Ok(None);
    }
    let parsed_err = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v["error"].as_str().map(|s| clean_text(s, 200, "")))
        .filter(|s| !s.is_empty() && !echoes(s, mac_key));
    let message = match status {
        401 => format!("Removed on {mac_name}. Remove it in Settings → Environments and pair again."),
        403 => format!("{mac_name} does not allow this from here. Change it on {mac_name} in Settings → Environments."),
        404 => match kind {
            DesktopActionKind::AnswerApproval { .. } => format!("That request is no longer on {mac_name}."),
            DesktopActionKind::NewThread { .. } => format!("That project is no longer open on {mac_name}."),
            _ => format!("That thread is no longer open on {mac_name}."),
        },
        409 => match kind {
            DesktopActionKind::AnswerApproval { .. } => format!("That request changed or was already answered on {mac_name}."),
            DesktopActionKind::SendMessage => parsed_err.unwrap_or_else(|| format!("That message could not be sent to {mac_name} right now.")),
            DesktopActionKind::NewThread { .. } => parsed_err.unwrap_or_else(|| format!("That provider is turned off on {mac_name}.")),
            DesktopActionKind::Stop => parsed_err.unwrap_or_else(|| format!("Could not stop that thread on {mac_name}.")),
        },
        400 => parsed_err.unwrap_or_else(|| "That request was rejected by the other Mac.".into()),
        _ => parsed_err.unwrap_or_else(|| format!("Could not reach {mac_name} (HTTP {status}).")),
    };
    Err(DesktopActionError { status, message })
}

fn desktop_action_over_stream(
    stream: TcpStream,
    mac: &LinkedMac,
    spec: &ForwardSpec,
    body: Option<&str>,
    kind: &DesktopActionKind,
    deadline: Instant,
) -> Result<(u16, Result<Option<String>, DesktopActionError>), String> {
    let (status, text) = exchange_http_bounded(
        stream,
        "POST",
        &spec.target_path,
        &mac.host,
        Some(&mac.key),
        body,
        HttpOpts { relayed: None, max_bytes: MAX_FORWARD_REPLY_BYTES, deadline },
    )?;
    let outcome = interpret_desktop_reply(&mac.name, &mac.key, kind, status, &text);
    Ok((status, outcome))
}

struct OwnedInFlightGuard {
    core: Arc<Core>,
    mac_id: String,
}

impl Drop for OwnedInFlightGuard {
    fn drop(&mut self) {
        if let Some(remote) = self.core.remote.get() {
            let mut envs = remote.envs.lock().unwrap();
            envs.in_flight_total = envs.in_flight_total.saturating_sub(1);
            if let Some(count) = envs.in_flight.get_mut(&self.mac_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    envs.in_flight.remove(&self.mac_id);
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacSnapshot {
    pub mac: LinkedMac,
    pub state: MacState,
    pub listing_ver: u64,
    pub listing_loading: bool,
    pub transcript_loading: Option<String>,
}

#[derive(Default)]
struct MacCache {
    listing: Option<(i64, Value)>,
    listing_ver: u64,
    transcripts: HashMap<String, (i64, usize, Value)>,
    transcript_revs: HashMap<String, String>,
    transcript_vers: HashMap<String, u64>,
    transcripts_bytes: usize,
    latency_ms: Option<u64>,
    busy: Option<usize>,
    projects: Vec<String>,
}

impl MacCache {
    fn store_listing(&mut self, now: i64, val: &Value) {
        let size = serde_json::to_vec(val).map(|b| b.len()).unwrap_or(usize::MAX);
        if size <= MAX_CACHE_LISTING_BYTES {
            let mut listing = val.clone();
            if let Some(fields) = listing.as_object_mut() {
                fields.remove("level");
            }
            if let Some(threads) = listing.get_mut("threads").and_then(Value::as_array_mut) {
                for thread in threads.iter_mut().filter_map(Value::as_object_mut) {
                    thread.remove("approval");
                }
            }
            self.listing = Some((now, listing));
            self.listing_ver = self.listing_ver.wrapping_add(1);
        }
        if let Some(threads) = val["threads"].as_array() {
            self.busy = Some(
                threads
                    .iter()
                    .filter(|t| matches!(t["status"].as_str(), Some("Running" | "WaitingApproval")))
                    .count(),
            );
        }
        if let Some(projects) = val["projects"].as_array() {
            self.projects = projects
                .iter()
                .filter_map(|p| p["name"].as_str())
                .map(str::to_string)
                .take(100)
                .collect();
        }
    }

    fn store_transcript(&mut self, id: &str, now: i64, val: &Value) {
        if !val["items"].is_array() {
            return;
        }
        let Ok(bytes) = serde_json::to_vec(val) else { return };
        let size = bytes.len();
        if size > MAX_CACHE_TRANSCRIPTS_BYTES {
            return;
        }
        if let Some((_, old_size, _)) = self.transcripts.remove(id) {
            self.transcripts_bytes = self.transcripts_bytes.saturating_sub(old_size);
        }
        while self.transcripts.len() >= MAX_CACHE_TRANSCRIPTS || self.transcripts_bytes + size > MAX_CACHE_TRANSCRIPTS_BYTES {
            let Some(oldest) = self.transcripts.iter().min_by_key(|(_, (ts, _, _))| *ts).map(|(k, _)| k.clone()) else { break };
            self.drop_transcript(&oldest);
        }
        self.transcripts_bytes += size;
        if let Some(rev) = val["rev"].as_str().filter(|r| !r.is_empty() && r.len() <= SEG_CAP) {
            self.transcript_revs.insert(id.to_string(), rev.to_string());
        }
        // Never reused, so a transcript dropped and stored again is not taken for the one already on screen.
        static NEXT_VER: AtomicU64 = AtomicU64::new(1);
        let next_ver = NEXT_VER.fetch_add(1, Ordering::Relaxed);
        self.transcript_vers.insert(id.to_string(), next_ver);
        self.transcripts.insert(id.to_string(), (now, size, val.clone()));
    }

    fn drop_transcript(&mut self, id: &str) {
        if let Some((_, size, _)) = self.transcripts.remove(id) {
            self.transcripts_bytes = self.transcripts_bytes.saturating_sub(size);
        }
        self.transcript_revs.remove(id);
        self.transcript_vers.remove(id);
    }

    fn touch_transcript(&mut self, id: &str, now: i64) {
        if let Some((ts, _, _)) = self.transcripts.get_mut(id) {
            *ts = now;
        }
    }
}

#[derive(Default)]
pub(super) struct Envs {
    list: Vec<LinkedMac>,
    statuses: HashMap<String, MacState>,
    caches: HashMap<String, MacCache>,
    in_flight: HashMap<String, usize>,
    in_flight_total: usize,
    listing_in_flight: HashSet<String>,
    last_listing_poll: HashMap<String, Instant>,
    transcript_in_flight: HashSet<(String, String)>,
    desktop_trackers: HashMap<String, MacTracker>,
    phone_trackers: HashMap<(String, String), MacTracker>,
    pending_desktop_alerts: VecDeque<RemoteDesktopAlert>,
    /// Macs that answered 401: nothing more is asked of them, and replies already on the way are dropped.
    revoked: HashSet<String>,
    dial: Option<(SocketAddr, String)>,
    peers: Vec<PeerInfo>,
    peers_loading: bool,
    peers_error: Option<String>,
    refreshing: bool,
    checked: Option<Instant>,
}

impl Envs {
    fn revoke(&mut self, id: &str) {
        self.statuses.insert(id.to_string(), MacState::Offline("Removed on the other Mac".into()));
        self.caches.remove(id);
        self.desktop_trackers.remove(id);
        self.phone_trackers.retain(|(m, _), _| m != id);
        self.pending_desktop_alerts.retain(|a| a.mac_id != id);
        self.revoked.insert(id.to_string());
    }

    fn observe_listing_alerts(
        &mut self,
        mac: &LinkedMac,
        listing: &Value,
        global_notify: bool,
        remote_enabled: bool,
        active_phones: &[String],
    ) -> Vec<(String, AlertEvent)> {
        let mac_name = safe_remote_text(Some(&mac.name), &mac.key, &display_mac_name(&mac.host));
        if global_notify && mac.notify {
            let alerts = self.desktop_trackers.entry(mac.id.clone()).or_default().observe(mac, listing);
            for a in alerts {
                if self.pending_desktop_alerts.len() >= DESKTOP_ALERTS_CAP {
                    self.pending_desktop_alerts.pop_front();
                }
                self.pending_desktop_alerts.push_back(RemoteDesktopAlert {
                    mac_id: mac.id.clone(),
                    mac_name: mac_name.clone(),
                    thread_id: a.thread_id,
                    name: a.name,
                    title: a.title,
                    kind: a.kind,
                });
            }
        } else {
            self.desktop_trackers.remove(&mac.id);
        }
        let mut out = Vec::new();
        if remote_enabled {
            let active_set: HashSet<&str> = active_phones.iter().map(String::as_str).collect();
            self.phone_trackers.retain(|(m, owner), _| m != &mac.id || active_set.contains(owner.as_str()));
            for owner in active_phones {
                let key = (mac.id.clone(), owner.clone());
                let alerts = self.phone_trackers.entry(key).or_default().observe(mac, listing);
                for a in alerts {
                    out.push((
                        owner.clone(),
                        AlertEvent {
                            kind: a.kind,
                            thread_id: a.thread_id,
                            mac_id: Some(mac.id.clone()),
                            mac_name: Some(mac_name.clone()),
                            title: a.title,
                            detail: String::new(),
                            walled: a.walled,
                            question: a.question,
                            command: false,
                        },
                    ));
                }
            }
        } else {
            self.phone_trackers.retain(|(m, _), _| m != &mac.id);
        }
        out
    }

    fn still_paired(&self, mac: &LinkedMac) -> bool {
        !self.revoked.contains(&mac.id) && self.list.iter().any(|m| m.id == mac.id && m.key == mac.key)
    }

    fn set_offline(&mut self, mac: &LinkedMac, why: &str) {
        if self.still_paired(mac) {
            self.statuses.insert(mac.id.clone(), MacState::Offline(why.to_string()));
        }
    }

    pub(super) fn load(store: &Store) -> Envs {
        let mut envs = Envs::default();
        match store.try_read_secret(MACS_FILE) {
            Ok(Some(raw)) => {
                envs.list = serde_json::from_str::<Vec<LinkedMac>>(&raw).unwrap_or_default();
                envs.list.retain(|m| !m.id.is_empty() && !m.host.is_empty() && !m.key.is_empty());
                for mac in &envs.list {
                    envs.statuses.insert(mac.id.clone(), MacState::Offline("Not checked yet".into()));
                }
            }
            Ok(None) => {}
            Err(why) => {
                eprintln!("leo: could not read linked Macs: {why}");
            }
        }
        envs
    }
}

fn save_macs(store: &Store, list: &[LinkedMac]) -> Result<(), String> {
    let encoded = serde_json::to_string(list).map_err(|e| e.to_string())?;
    store.save_secret(MACS_FILE, &encoded)
}

pub(super) fn valid_dial_addr(line: &str) -> Option<SocketAddr> {
    let said: Value = serde_json::from_str(line).ok()?;
    let addr: SocketAddr = said["dial"].as_str()?.parse().ok()?;
    (addr.ip() == std::net::IpAddr::V4(Ipv4Addr::LOCALHOST) && addr.port() > 0).then_some(addr)
}

pub fn valid_target_host(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.bytes().any(|b| b <= b' ' || b >= 0x7f) {
        return None;
    }
    let host = match raw.split_once(':') {
        Some((h, port)) if port == PORT.to_string() => h,
        Some(_) => return None,
        None => raw,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.len() > HOST_CAP || host == "localhost" {
        return None;
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return tailnet(ip).then(|| ip.to_string());
    }
    let valid_label = |label: &str| {
        !label.is_empty() && label.len() <= 63 && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    host.split('.').all(valid_label).then_some(host)
}

pub fn display_mac_name(raw: &str) -> String {
    let host = raw.split('.').next().unwrap_or(raw);
    let trimmed = host.strip_prefix("leo-").unwrap_or(host);
    let words: Vec<String> = trimmed
        .split('-')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() { raw.to_string() } else { words.join(" ") }
}

fn valid_seg(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= SEG_CAP
        && raw != "."
        && raw != ".."
        && raw.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ForwardKind {
    Env,
    Threads,
    Thread(String),
    Usage,
    Settings,
    History,
    Message(String),
    Stop(String),
    Model(String),
    Archive(String),
    Unarchive(String),
    Settle(String),
    Unsettle(String),
    Snooze(String),
    Folder(String),
    Approval(String, String),
    NewThread(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ForwardSpec {
    pub(super) kind: ForwardKind,
    pub(super) needs: Level,
    pub(super) target_path: String,
    pub(super) log_path: &'static str,
}

pub(super) fn forward_spec(method: &str, rest: &[&str]) -> Option<ForwardSpec> {
    use ForwardKind::*;
    use Level::{Approve, Look, Send};
    let spec = |kind, needs, target_path, log_path| Some(ForwardSpec { kind, needs, target_path, log_path });
    match (method, rest) {
        ("GET", ["env"]) => spec(Env, Look, "/api/env".into(), "/api/env"),
        ("GET", ["threads"]) => spec(Threads, Look, "/api/threads".into(), "/api/threads"),
        ("GET", ["threads", id]) if valid_seg(id) => spec(Thread((*id).into()), Look, format!("/api/threads/{id}"), "/api/threads/:id"),
        ("GET", ["usage"]) => spec(Usage, Look, "/api/usage".into(), "/api/usage"),
        ("GET", ["settings"]) => spec(Settings, Look, "/api/settings".into(), "/api/settings"),
        ("POST", ["history"]) => spec(History, Look, "/api/history".into(), "/api/history"),
        ("POST", ["threads", id, "messages"]) if valid_seg(id) => spec(Message((*id).into()), Send, format!("/api/threads/{id}/messages"), "/api/threads/:id/messages"),
        ("POST", ["threads", id, "stop"]) if valid_seg(id) => spec(Stop((*id).into()), Send, format!("/api/threads/{id}/stop"), "/api/threads/:id/stop"),
        ("POST", ["threads", id, "model"]) if valid_seg(id) => spec(Model((*id).into()), Send, format!("/api/threads/{id}/model"), "/api/threads/:id/model"),
        ("POST", ["threads", id, "settle"]) if valid_seg(id) => spec(Settle((*id).into()), Send, format!("/api/threads/{id}/settle"), "/api/threads/:id/settle"),
        ("POST", ["threads", id, "unsettle"]) if valid_seg(id) => spec(Unsettle((*id).into()), Send, format!("/api/threads/{id}/unsettle"), "/api/threads/:id/unsettle"),
        ("POST", ["threads", id, "snooze"]) if valid_seg(id) => spec(Snooze((*id).into()), Send, format!("/api/threads/{id}/snooze"), "/api/threads/:id/snooze"),
        ("POST", ["threads", id, "folder"]) if valid_seg(id) => spec(Folder((*id).into()), Send, format!("/api/threads/{id}/folder"), "/api/threads/:id/folder"),
        ("POST", ["threads", id, "archive"]) if valid_seg(id) => spec(Archive((*id).into()), Send, format!("/api/threads/{id}/archive"), "/api/threads/:id/archive"),
        ("POST", ["threads", id, "unarchive"]) if valid_seg(id) => spec(Unarchive((*id).into()), Send, format!("/api/threads/{id}/unarchive"), "/api/threads/:id/unarchive"),
        ("POST", ["threads", id, "approvals", item]) if valid_seg(id) && valid_seg(item) => {
            spec(Approval((*id).into(), (*item).into()), Approve, format!("/api/threads/{id}/approvals/{item}"), "/api/threads/:id/approvals/:item")
        }
        ("POST", ["projects", id, "threads"]) if valid_seg(id) => spec(NewThread((*id).into()), Send, format!("/api/projects/{id}/threads"), "/api/projects/:id/threads"),
        _ => None,
    }
}

pub(super) fn forward_needs(method: &str, rest: &[&str]) -> Option<Level> {
    forward_spec(method, rest).map(|s| s.needs)
}

fn filter_forward_query(spec: &ForwardSpec, query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    match spec.kind {
        ForwardKind::Thread(_) => {
            if let Some(rev) = query.split('&').find_map(|p| p.strip_prefix("rev="))
                && !rev.is_empty()
                && rev.len() <= SEG_CAP
                && rev.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return format!("?rev={rev}");
            }
            String::new()
        }
        ForwardKind::Usage => {
            if query.split('&').any(|p| p == "refresh=1") {
                "?refresh=1".into()
            } else {
                String::new()
            }
        }
        _ => String::new(),
    }
}

fn sanitize_forward_body(spec: &ForwardSpec, raw: &[u8]) -> Result<Option<String>, Reply> {
    use ForwardKind::*;
    let parse_obj = || -> Result<Value, Reply> {
        if raw.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice::<Value>(raw).map_err(|_| answer(400, json!({"error": "Invalid JSON request body."})))
    };
    let reject_attachments = |v: &Value| -> Result<(), Reply> {
        if v.get("attachments").is_some_and(|a| !a.is_null() && a.as_array().is_none_or(|arr| !arr.is_empty())) {
            return Err(answer(403, json!({"error": "Attachments cannot be sent to another Mac yet."})));
        }
        Ok(())
    };
    let copy_fields = |src: &Value, keys: &[&str]| {
        let mut out = serde_json::Map::new();
        for &k in keys {
            if let Some(v) = src.get(k) {
                out.insert(k.to_string(), v.clone());
            }
        }
        Value::Object(out).to_string()
    };
    match &spec.kind {
        Env | Threads | Thread(_) | Usage | Settings => Ok(None),
        Stop(_) | Archive(_) | Unarchive(_) | Settle(_) | Unsettle(_) => Ok(Some("{}".into())),
        History => {
            let v = parse_obj()?;
            Ok(Some(copy_fields(&v, &["query", "shelf"])))
        }
        Message(_) => {
            let v = parse_obj()?;
            reject_attachments(&v)?;
            Ok(Some(copy_fields(&v, &["text", "id", "mode", "retryTurn"])))
        }
        Snooze(_) => {
            let v = parse_obj()?;
            Ok(Some(copy_fields(&v, &["when"])))
        }
        Folder(_) => {
            let v = parse_obj()?;
            Ok(Some(copy_fields(&v, &["folder"])))
        }
        Model(_) => {
            let v = parse_obj()?;
            Ok(Some(copy_fields(&v, &["provider", "model", "effort"])))
        }
        Approval(_, _) => {
            let v = parse_obj()?;
            Ok(Some(copy_fields(&v, &["allow", "answers"])))
        }
        NewThread(_) => {
            let v = parse_obj()?;
            reject_attachments(&v)?;
            Ok(Some(copy_fields(&v, &["provider", "model", "effort", "text", "id", "worktree"])))
        }
    }
}

fn clean_text(raw: &str, cap: usize, fallback: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        fallback.into()
    } else {
        trimmed.chars().take(cap).collect()
    }
}

/// Another Mac's word for itself as it will be shown, unless it repeats the key to it.
fn their_text(raw: Option<&str>, key: &str, cap: usize, fallback: &str) -> String {
    let text = clean_text(raw.unwrap_or(""), cap, fallback);
    if echoes(&text, key) { fallback.into() } else { text }
}

fn read_line_before(stream: &mut TcpStream, limit: usize, deadline: Instant) -> Result<String, String> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < limit {
        let n = read_before(stream, &mut byte, deadline).map_err(|_| "Timed out waiting for helper".to_string())?;
        if n == 0 {
            return Err("Connection closed".into());
        }
        if byte[0] == b'\n' {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return String::from_utf8(line).map_err(|_| "Invalid response".into());
        }
        line.push(byte[0]);
    }
    Err("Response line too long".into())
}

fn connect_helper_deadline(endpoint: &(SocketAddr, String), cmd: &str, deadline: Instant) -> Result<TcpStream, String> {
    let (addr, secret) = endpoint;
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("Timed out".into());
    }
    let mut stream = TcpStream::connect_timeout(addr, left).map_err(|_| "Tailscale helper is not ready".to_string())?;
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("Timed out".into());
    }
    stream.set_write_timeout(Some(left)).map_err(|_| "Could not reach helper".to_string())?;
    let line = format!("{secret} {cmd}\n");
    stream.write_all(line.as_bytes()).map_err(|_| "Could not reach helper".to_string())?;
    let status = read_line_before(&mut stream, MAX_LINE_BYTES, deadline)?;
    if status == "OK" {
        return Ok(stream);
    }
    let reason = status.strip_prefix("ERR ").unwrap_or("offline");
    let msg = match reason {
        "forbidden" => "Address is not a Leo Mac on your tailnet",
        "bad_request" => "Invalid request",
        _ => "Not answering",
    };
    Err(msg.into())
}

fn connect_helper(endpoint: &(SocketAddr, String), cmd: &str) -> Result<TcpStream, String> {
    connect_helper_deadline(endpoint, cmd, Instant::now() + DIAL_TIMEOUT)
}

fn fetch_peers(endpoint: &(SocketAddr, String)) -> Result<Vec<PeerInfo>, String> {
    let mut stream = connect_helper(endpoint, "PEERS")?;
    let deadline = Instant::now() + IO_TIMEOUT;
    let line = read_line_before(&mut stream, MAX_REPLY_BYTES, deadline)?;
    let mut peers: Vec<PeerInfo> = serde_json::from_str(&line).map_err(|_| "Invalid peer list".to_string())?;
    peers.retain(|p| valid_target_host(&p.name).is_some());
    peers.truncate(MAX_PEERS);
    Ok(peers)
}

fn open_peer_deadline(endpoint: &(SocketAddr, String), host: &str, deadline: Instant) -> Result<TcpStream, String> {
    let valid = valid_target_host(host).ok_or_else(|| "Enter a valid Tailscale name or address".to_string())?;
    connect_helper_deadline(endpoint, &format!("DIAL {valid}:{PORT}"), deadline)
}

fn open_peer(endpoint: &(SocketAddr, String), host: &str) -> Result<TcpStream, String> {
    open_peer_deadline(endpoint, host, Instant::now() + DIAL_TIMEOUT)
}

struct HttpOpts {
    relayed: Option<Level>,
    max_bytes: usize,
    deadline: Instant,
}

fn exchange_http_bounded(
    mut stream: TcpStream,
    method: &str,
    path: &str,
    host: &str,
    token: Option<&str>,
    body: Option<&str>,
    opts: HttpOpts,
) -> Result<(u16, String), String> {
    let HttpOpts { relayed, max_bytes, deadline } = opts;
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("Timed out".into());
    }
    let payload = body.unwrap_or("");
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    let relayed_hdr = relayed
        .and_then(|level| serde_json::to_value(level).ok()?.as_str().map(|level| format!("X-Leo-Relayed: {level}\r\n")))
        .unwrap_or_default();
    let content_type = if body.is_some() { "Content-Type: application/json\r\n" } else { "" };
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{auth}{relayed_hdr}{content_type}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.set_write_timeout(Some(left)).map_err(|_| "Not answering".to_string())?;
    stream.write_all(req.as_bytes()).map_err(|_| "Not answering".to_string())?;
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if data.len() > max_bytes {
            return Err("Response too large".into());
        }
        let n = read_before(&mut stream, &mut chunk, deadline).map_err(|_| "Timed out".to_string())?;
        if n == 0 {
            return Err("Not answering".into());
        }
        data.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&data[..head_end]).map_err(|_| "Invalid response".to_string())?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let code: u16 = status_line.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or_else(|| "Invalid response".to_string())?;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            let parsed = value.trim().parse::<usize>().map_err(|_| "Invalid response".to_string())?;
            if parsed > max_bytes {
                return Err("Response too large".into());
            }
            content_length = Some(parsed);
        }
    }
    let mut body_bytes = data.split_off(head_end + 4);
    if (300..400).contains(&code) {
        return Err("Unexpected redirect".into());
    }
    match content_length {
        Some(len) => {
            while body_bytes.len() < len {
                let n = read_before(&mut stream, &mut chunk, deadline).map_err(|_| "Timed out".to_string())?;
                if n == 0 {
                    return Err("Incomplete response".into());
                }
                body_bytes.extend_from_slice(&chunk[..n]);
                if body_bytes.len() > max_bytes {
                    return Err("Response too large".into());
                }
            }
            body_bytes.truncate(len);
        }
        None => {
            while body_bytes.len() <= max_bytes {
                match read_before(&mut stream, &mut chunk, deadline) {
                    Ok(0) => break,
                    Ok(n) => body_bytes.extend_from_slice(&chunk[..n]),
                    Err(_) => return Err("Timed out".into()),
                }
            }
            if body_bytes.len() > max_bytes {
                return Err("Response too large".into());
            }
        }
    }
    let text = String::from_utf8(body_bytes).map_err(|_| "Invalid response".to_string())?;
    Ok((code, text))
}

fn exchange_http(
    stream: TcpStream,
    method: &str,
    path: &str,
    host: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    exchange_http_bounded(
        stream,
        method,
        path,
        host,
        token,
        body,
        HttpOpts { relayed: None, max_bytes: MAX_REPLY_BYTES, deadline: Instant::now() + IO_TIMEOUT },
    )
}

/// Whether text from another Mac repeats a recognisable piece of the key to it.
fn echoes(text: &str, key: &str) -> bool {
    key.as_bytes().windows(16).any(|piece| text.as_bytes().windows(16).any(|window| window == piece))
}

fn pair_over_stream(stream: TcpStream, host: &str, display_name: &str, code: &str, my_name: &str) -> Result<LinkedMac, PairError> {
    let body = json!({"code": code, "name": my_name}).to_string();
    let (status, text) = exchange_http(stream, "POST", "/api/pair/mac", host, None, Some(&body)).map_err(PairError::Unreachable)?;
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    match status {
        200 => {
            let usable = |key: &&str| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit());
            let key = parsed["key"].as_str().filter(usable).ok_or_else(|| PairError::Refused("Invalid pairing reply.".into()))?;
            let level: Level = serde_json::from_value(parsed["level"].clone()).map_err(|_| PairError::Refused("Invalid pairing reply.".into()))?;
            let name = their_text(parsed["name"].as_str(), key, NAME_CAP, display_name);
            let version = their_text(parsed["version"].as_str(), key, 32, "");
            Ok(LinkedMac {
                id: uuid::Uuid::new_v4().simple().to_string(),
                name,
                host: host.to_string(),
                level,
                version,
                seen: unix_now(),
                notify: true,
                key: key.to_string(),
            })
        }
        401 => {
            let message = parsed["error"].as_str().unwrap_or("That code did not match.").to_string();
            let tries_left = parsed["triesLeft"].as_u64().map(|n| n as usize);
            Err(PairError::BadCode { message, tries_left })
        }
        403 => {
            let message = parsed["error"].as_str().unwrap_or("This Mac could not verify its Tailscale identity.").to_string();
            Err(PairError::Refused(message))
        }
        404 => Err(PairError::Refused("Update Leo Code on the other Mac to pair.".into())),
        _ => Err(PairError::Refused(format!("Pairing was refused (HTTP {status})."))),
    }
}

fn check_over_stream(stream: TcpStream, mac: &LinkedMac) -> Result<(String, Level, String), (MacState, bool)> {
    let (status, text) = exchange_http_bounded(
        stream,
        "GET",
        "/api/env",
        &mac.host,
        Some(&mac.key),
        None,
        HttpOpts { relayed: None, max_bytes: MAX_REPLY_BYTES, deadline: Instant::now() + FORWARD_TIMEOUT },
    )
    .map_err(|e| (MacState::Offline(e), false))?;
    match status {
        200 => {
            let parsed: Value = serde_json::from_str(&text).map_err(|_| (MacState::Offline("Invalid response".into()), false))?;
            let level: Level = serde_json::from_value(parsed["level"].clone()).map_err(|_| (MacState::Offline("Invalid response".into()), false))?;
            let name = their_text(parsed["name"].as_str(), &mac.key, NAME_CAP, &mac.name);
            let version = their_text(parsed["version"].as_str(), &mac.key, 32, &mac.version);
            Ok((name, level, version))
        }
        401 => Err((MacState::Offline("Removed on the other Mac".into()), true)),
        _ => Err((MacState::Offline(format!("Refused (HTTP {status})")), false)),
    }
}

fn unlink_over_stream(stream: TcpStream, host: &str, key: &str, deadline: Instant) -> Result<(), String> {
    let (status, _) = exchange_http_bounded(
        stream,
        "POST",
        "/api/env/unlink",
        host,
        Some(key),
        Some("{}"),
        HttpOpts { relayed: None, max_bytes: MAX_REPLY_BYTES, deadline },
    )?;
    match status {
        200 | 401 => Ok(()),
        _ => Err(format!("HTTP {status}")),
    }
}

struct InFlightGuard<'a> {
    remote: &'a Remote,
    mac_id: String,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        let mut envs = self.remote.envs.lock().unwrap();
        envs.in_flight_total = envs.in_flight_total.saturating_sub(1);
        if let Some(count) = envs.in_flight.get_mut(&self.mac_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                envs.in_flight.remove(&self.mac_id);
            }
        }
    }
}

fn mac_summary_json(mac: &LinkedMac, status: &MacState, cache: Option<&MacCache>, phone_level: Level, notify: bool) -> Value {
    let (online, checking, error) = match status {
        MacState::Online => (true, false, None),
        MacState::Checking => (false, true, None),
        MacState::Offline(why) => (false, false, Some(why.as_str())),
    };
    json!({
        "id": mac.id,
        "here": false,
        "name": mac.name,
        "host": mac.host,
        "version": mac.version,
        "level": mac.level,
        "effectiveLevel": phone_level.min(mac.level),
        "notify": notify,
        "online": online,
        "checking": checking,
        "error": error,
        "seen": mac.seen,
        "latencyMs": cache.and_then(|c| c.latency_ms),
        "busy": cache.and_then(|c| c.busy),
        "projects": cache.map(|c| c.projects.clone()).unwrap_or_default(),
    })
}

pub(super) fn envs_json(core: &Core, remote: &Remote, phone_level: Level, muted_macs: &HashSet<String>) -> Value {
    let home = {
        let state = core.lock();
        let busy = state.threads.iter().filter(|t| !t.archived && !state.in_side_chat(t) && matches!(t.status, crate::state::Status::Running | crate::state::Status::WaitingApproval)).count();
        let projects: Vec<String> = state.projects.iter().filter(|p| !p.archived).map(|p| p.name.clone()).collect();
        let machine = crate::machine::name();
        json!({
            "id": "home",
            "here": true,
            "name": machine,
            "host": device_name(&machine),
            "version": env!("CARGO_PKG_VERSION"),
            "level": phone_level,
            "effectiveLevel": phone_level,
            "online": true,
            "checking": false,
            "error": null,
            "seen": unix_now(),
            "latencyMs": null,
            "busy": busy,
            "projects": projects,
        })
    };
    let envs = remote.envs.lock().unwrap();
    let default_status = MacState::Offline("Not checked yet".into());
    let macs: Vec<Value> = envs
        .list
        .iter()
        .map(|m| {
            let status = envs.statuses.get(&m.id).unwrap_or(&default_status);
            mac_summary_json(m, status, envs.caches.get(&m.id), phone_level, !muted_macs.contains(&m.id))
        })
        .collect();
    let (peers, peers_loading, peers_error) = (envs.peers.clone(), envs.peers_loading, envs.peers_error.clone());
    json!({
        "api": 1,
        "level": phone_level,
        "home": home,
        "macs": macs,
        "peers": peers,
        "peersLoading": peers_loading,
        "peersError": peers_error,
    })
}

fn offline_reply(remote: &Remote, mac_id: &str, kind: &ForwardKind, code: u16, why: &str) -> Reply {
    let (seen, cached) = {
        let envs = remote.envs.lock().unwrap();
        let seen = envs.list.iter().find(|m| m.id == mac_id).map(|m| m.seen).unwrap_or(0);
        let cached = envs.caches.get(mac_id).and_then(|c| match kind {
            ForwardKind::Threads => c.listing.as_ref().map(|(at, v)| (Some(*at), Some(v.clone()))),
            ForwardKind::Thread(tid) => c.transcripts.get(tid).map(|(at, _, v)| (Some(*at), Some(v.clone()))),
            _ => None,
        });
        (seen, cached)
    };
    let (cached_at, cached_val) = cached.unwrap_or((None, None));
    answer(code, json!({
        "error": why,
        "offline": true,
        "seen": seen,
        "cachedAt": cached_at,
        "cached": cached_val,
    }))
}

fn removed_reply() -> Reply {
    answer(502, json!({"error": "Removed on the other Mac. Remove it in Environments and pair again.", "removed": true}))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn forward(
    core: &Core,
    remote: &Remote,
    mac_id: &str,
    method: &str,
    rest: &[&str],
    query: &str,
    raw_body: &[u8],
    phone_level: Level,
    peer_ip: IpAddr,
) -> Reply {
    let Some(spec) = forward_spec(method, rest) else {
        return answer(403, json!({"error": NO_FORWARD_MSG}));
    };
    if !valid_seg(mac_id) {
        return answer(400, json!({"error": "Invalid Mac id."}));
    }
    if phone_level < spec.needs {
        return answer(403, json!({"needs": spec.needs, "error": LEVEL_REFUSED}));
    }
    let body = match sanitize_forward_body(&spec, raw_body) {
        Ok(b) => b,
        Err(refusal) => return refusal,
    };
    let (mac, endpoint) = {
        let mut envs = remote.envs.lock().unwrap();
        let Some(mac) = envs.list.iter().find(|m| m.id == mac_id).cloned() else {
            return answer(404, json!({"error": "That Mac is not linked."}));
        };
        if mac.level < spec.needs {
            return answer(403, json!({"needs": spec.needs, "error": TARGET_LEVEL_REFUSED}));
        }
        if envs.revoked.contains(mac_id) {
            return removed_reply();
        }
        let mac_count = envs.in_flight.get(mac_id).copied().unwrap_or(0);
        if mac_count >= MAX_IN_FLIGHT_PER_MAC || envs.in_flight_total >= MAX_IN_FLIGHT_TOTAL {
            drop(envs);
            return offline_reply(remote, mac_id, &spec.kind, 503, "This Mac is busy or slow to respond.");
        }
        let Some(endpoint) = envs.dial.clone() else {
            drop(envs);
            return offline_reply(remote, mac_id, &spec.kind, 502, "Tailscale is not ready.");
        };
        envs.in_flight_total += 1;
        *envs.in_flight.entry(mac_id.to_string()).or_insert(0) += 1;
        (mac, endpoint)
    };
    let _guard = InFlightGuard { remote, mac_id: mac.id.clone() };
    let filtered_query = filter_forward_query(&spec, query);
    let target_path = format!("{}{filtered_query}", spec.target_path);
    let started = Instant::now();
    let deadline = started + FORWARD_TIMEOUT;
    let stream = match open_peer_deadline(&endpoint, &mac.host, deadline) {
        Ok(s) => s,
        Err(why) => {
            let code = if why.contains("Timed out") { 504 } else { 502 };
            remote.envs.lock().unwrap().set_offline(&mac, &why);
            core.log_event("remote", "", json!({"action": "forward", "mac": mac.id, "method": method, "path": spec.log_path, "status": code, "peer": peer_ip.to_string()}));
            return offline_reply(remote, &mac.id, &spec.kind, code, &why);
        }
    };
    let (status, text) = match exchange_http_bounded(
        stream,
        method,
        &target_path,
        &mac.host,
        Some(&mac.key),
        body.as_deref(),
        HttpOpts { relayed: Some(phone_level), max_bytes: MAX_FORWARD_REPLY_BYTES, deadline },
    ) {
        Ok(res) => res,
        Err(why) => {
            let code = if why.contains("Timed out") { 504 } else { 502 };
            remote.envs.lock().unwrap().set_offline(&mac, &why);
            core.log_event("remote", "", json!({"action": "forward", "mac": mac.id, "method": method, "path": spec.log_path, "status": code, "peer": peer_ip.to_string()}));
            return offline_reply(remote, &mac.id, &spec.kind, code, &why);
        }
    };
    if text.contains(&mac.key) {
        core.log_event("remote", "", json!({"action": "forward", "mac": mac.id, "method": method, "path": spec.log_path, "status": 502, "peer": peer_ip.to_string()}));
        return answer(502, json!({"error": "Refused unsafe response from target Mac."}));
    }
    let latency = started.elapsed().as_millis() as u64;
    let now = unix_now();
    if status == 401 {
        let mut envs = remote.envs.lock().unwrap();
        if envs.still_paired(&mac) {
            envs.revoke(&mac.id);
        }
        drop(envs);
        remote.push.drop_remote_mac(&mac.id);
        core.log_event("remote", "", json!({"action": "forward", "mac": mac.id, "method": method, "path": spec.log_path, "status": 502, "peer": peer_ip.to_string()}));
        return removed_reply();
    }
    let mut parsed: Value = if text.is_empty() {
        Value::Object(Default::default())
    } else {
        match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => {
                core.log_event("remote", "", json!({"action": "forward", "mac": mac.id, "method": method, "path": spec.log_path, "status": 502, "peer": peer_ip.to_string()}));
                return answer(502, json!({"error": "Invalid response from target Mac."}));
            }
        }
    };
    if parsed.to_string().contains(&mac.key) {
        return answer(502, json!({"error": "Refused unsafe response from target Mac."}));
    }
    {
        let mut envs = remote.envs.lock().unwrap();
        // The pairing ended while the request was out: nothing from that Mac is kept or passed on.
        if !envs.still_paired(&mac) {
            return removed_reply();
        }
        envs.statuses.insert(mac.id.clone(), MacState::Online);
        let cache = envs.caches.entry(mac.id.clone()).or_default();
        cache.latency_ms = Some(latency);
        if status == 404
            && let ForwardKind::Thread(ref tid) = spec.kind
        {
            cache.drop_transcript(tid);
        }
        if (status == 200 || status == 202) && matches!(spec.kind, ForwardKind::Env | ForwardKind::Threads) {
            // The reply speaks for this phone only; the link's own level is read by the status check.
            if let Ok(target_level) = serde_json::from_value::<Level>(parsed["level"].clone()) {
                parsed["level"] = json!(phone_level.min(target_level));
            }
            if matches!(spec.kind, ForwardKind::Threads) {
                cache.store_listing(now, &parsed);
            }
        }
        if status == 200
            && let ForwardKind::Thread(ref tid) = spec.kind
        {
            cache.store_transcript(tid, now, &parsed);
        }
        if let Some(m) = envs.list.iter_mut().find(|m| m.id == mac.id) {
            m.seen = now;
        }
    }
    core.log_event("remote", "", json!({"action": "forward", "mac": mac.id, "method": method, "path": spec.log_path, "status": status, "peer": peer_ip.to_string()}));
    answer(status, parsed)
}

impl Remote {
    pub(super) fn set_dial_endpoint(&self, endpoint: Option<(SocketAddr, String)>) {
        self.envs.lock().unwrap().dial = endpoint;
    }

    pub fn linked_macs(&self) -> Vec<(LinkedMac, MacState)> {
        let envs = self.envs.lock().unwrap();
        envs.list
            .iter()
            .map(|m| {
                let st = envs.statuses.get(&m.id).cloned().unwrap_or_else(|| MacState::Offline("Not checked yet".into()));
                (m.clone(), st)
            })
            .collect()
    }

    pub fn desktop_ready(&self) -> bool {
        self.envs.lock().unwrap().dial.is_some()
    }

    pub fn desktop_snapshots(&self) -> Vec<MacSnapshot> {
        let envs = self.envs.lock().unwrap();
        envs.list
            .iter()
            .map(|m| {
                let state = envs.statuses.get(&m.id).cloned().unwrap_or_else(|| MacState::Offline("Not checked yet".into()));
                let listing_ver = envs.caches.get(&m.id).map_or(0, |c| c.listing_ver);
                let listing_loading = envs.listing_in_flight.contains(&m.id);
                let transcript_loading = envs.transcript_in_flight.iter().find(|(mid, _)| mid == &m.id).map(|(_, tid)| tid.clone());
                MacSnapshot { mac: m.clone(), state, listing_ver, listing_loading, transcript_loading }
            })
            .collect()
    }

    pub fn cached_listing(&self, mac_id: &str) -> Option<(u64, i64, Value)> {
        let envs = self.envs.lock().unwrap();
        let cache = envs.caches.get(mac_id)?;
        let (at, val) = cache.listing.as_ref()?;
        Some((cache.listing_ver, *at, val.clone()))
    }

    pub fn transcript_ver(&self, mac_id: &str, thread_id: &str) -> Option<u64> {
        let envs = self.envs.lock().unwrap();
        let cache = envs.caches.get(mac_id)?;
        cache.transcripts.contains_key(thread_id).then(|| cache.transcript_vers.get(thread_id).copied().unwrap_or(0))
    }

    pub fn cached_transcript(&self, mac_id: &str, thread_id: &str) -> Option<(u64, i64, Value)> {
        let envs = self.envs.lock().unwrap();
        let cache = envs.caches.get(mac_id)?;
        let (at, _, val) = cache.transcripts.get(thread_id)?;
        let ver = cache.transcript_vers.get(thread_id).copied().unwrap_or(0);
        Some((ver, *at, val.clone()))
    }

    pub fn listing_poll_due(&self, mac_id: &str, every: Duration) -> bool {
        let envs = self.envs.lock().unwrap();
        envs.last_listing_poll.get(mac_id).is_none_or(|at| at.elapsed() >= every)
    }

    pub(super) fn still_news(&self, core: &Core, alert: &AlertEvent) -> bool {
        let asks = alert.kind == AlertKind::Approval;
        let Some(mac) = &alert.mac_id else { return crate::core::still_news(&core.lock(), &alert.thread_id, asks) };
        let envs = self.envs.lock().unwrap();
        if envs.statuses.get(mac) != Some(&MacState::Online) {
            return true;
        }
        let Some((_, listing)) = envs.caches.get(mac).and_then(|c| c.listing.as_ref()) else { return true };
        let row = listing["threads"].as_array().into_iter().flatten().find(|t| t["id"] == alert.thread_id.as_str());
        row.is_some_and(|t| {
            let on = |flag: &str| t[flag].as_bool() == Some(true);
            let status = parse_remote_status(&t["status"]);
            let busy = matches!(status, Some(Status::Running | Status::Stopping | Status::WaitingApproval));
            let waits = if asks { status == Some(Status::WaitingApproval) } else { !busy && !on("read") && !on("settled") };
            waits && !["archived", "closed", "muted"].into_iter().any(on)
        })
    }

    pub fn take_desktop_alerts(&self) -> Vec<RemoteDesktopAlert> {
        self.envs.lock().unwrap().pending_desktop_alerts.drain(..).collect()
    }

    pub fn set_mac_notify(&self, core: &Core, id: &str, notify: bool) -> Result<(), String> {
        let mut envs = self.envs.lock().unwrap();
        let Some(at) = envs.list.iter().position(|m| m.id == id) else { return Ok(()) };
        if envs.list[at].notify == notify {
            return Ok(());
        }
        let mut next = envs.list.clone();
        next[at].notify = notify;
        save_macs(&core.store, &next)?;
        envs.list = next;
        envs.desktop_trackers.remove(id);
        if !notify {
            envs.pending_desktop_alerts.retain(|a| a.mac_id != id);
        }
        Ok(())
    }

    pub fn has_linked_mac(&self, id: &str) -> bool {
        self.envs.lock().unwrap().list.iter().any(|m| m.id == id)
    }

    pub(super) fn clear_phone_mac_tracker(&self, mac_id: &str, owner_hash: &str) {
        self.envs.lock().unwrap().phone_trackers.remove(&(mac_id.to_string(), owner_hash.to_string()));
    }

    pub(super) fn start_watcher(core: &Arc<Core>) {
        let weak = Arc::downgrade(core);
        std::thread::spawn(move || watch_loop(&weak));
    }

    pub(super) fn poll_watched_macs(&self, core: &Arc<Core>) {
        let (global_notify, remote_enabled) = {
            let st = core.lock();
            (st.settings.notify, st.settings.remote)
        };
        if !self.desktop_ready() {
            if !remote_enabled {
                let mut envs = self.envs.lock().unwrap();
                envs.desktop_trackers.clear();
                envs.phone_trackers.clear();
            }
            return;
        }
        let sub_owners = if remote_enabled { self.push.active_sub_owners() } else { HashSet::new() };
        let active_phones = if remote_enabled && !sub_owners.is_empty() {
            self.phone_notify_targets()
                .into_iter()
                .filter(|(owner, _)| sub_owners.contains(owner))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let due: Vec<String> = {
            let mut envs = self.envs.lock().unwrap();
            let mut due = Vec::new();
            let ids: Vec<(String, bool)> = envs.list.iter().map(|m| (m.id.clone(), m.notify)).collect();
            let live_ids: HashSet<&str> = ids.iter().map(|(id, _)| id.as_str()).collect();
            envs.desktop_trackers.retain(|id, _| live_ids.contains(id.as_str()));
            envs.phone_trackers.retain(|(id, _), _| live_ids.contains(id.as_str()));
            for (mac_id, mac_notify) in ids {
                if envs.revoked.contains(&mac_id) {
                    continue;
                }
                let desktop_wants = global_notify && mac_notify;
                if !desktop_wants {
                    envs.desktop_trackers.remove(&mac_id);
                }
                let wanted_phones: HashSet<&str> = active_phones
                    .iter()
                    .filter(|(_, muted)| !muted.contains(&mac_id))
                    .map(|(owner, _)| owner.as_str())
                    .collect();
                envs.phone_trackers.retain(|(m, owner), _| m != &mac_id || wanted_phones.contains(owner.as_str()));
                if (desktop_wants || !wanted_phones.is_empty())
                    && !envs.listing_in_flight.contains(&mac_id)
                    && envs.last_listing_poll.get(&mac_id).is_none_or(|at| at.elapsed() >= WATCH_EVERY)
                {
                    due.push(mac_id);
                }
            }
            due
        };
        for mac_id in due {
            self.desktop_poll_listing(core, &mac_id);
        }
    }

    pub fn desktop_poll_listing(&self, core: &Arc<Core>, mac_id: &str) {
        let (mac, endpoint) = {
            let mut envs = self.envs.lock().unwrap();
            if envs.listing_in_flight.contains(mac_id) || envs.revoked.contains(mac_id) {
                return;
            }
            let Some(mac) = envs.list.iter().find(|m| m.id == mac_id).cloned() else { return };
            let Some(endpoint) = envs.dial.clone() else {
                envs.statuses.insert(mac.id, MacState::Offline("Tailscale is off".into()));
                return;
            };
            let mac_count = envs.in_flight.get(mac_id).copied().unwrap_or(0);
            if mac_count >= MAX_IN_FLIGHT_PER_MAC || envs.in_flight_total >= MAX_IN_FLIGHT_TOTAL {
                return;
            }
            envs.in_flight_total += 1;
            *envs.in_flight.entry(mac.id.clone()).or_insert(0) += 1;
            envs.listing_in_flight.insert(mac.id.clone());
            envs.last_listing_poll.insert(mac.id.clone(), Instant::now());
            // A first look is not yet a failure.
            if matches!(envs.statuses.get(mac_id), Some(MacState::Offline(why)) if why == "Not checked yet") {
                envs.statuses.insert(mac.id.clone(), MacState::Checking);
            }
            (mac, endpoint)
        };
        let core = core.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let deadline = started + FORWARD_TIMEOUT;
            let outcome = open_peer_deadline(&endpoint, &mac.host, deadline).and_then(|stream| {
                exchange_http_bounded(
                    stream,
                    "GET",
                    "/api/threads",
                    &mac.host,
                    Some(&mac.key),
                    None,
                    HttpOpts { relayed: None, max_bytes: MAX_FORWARD_REPLY_BYTES, deadline },
                )
            });
            let latency = started.elapsed().as_millis() as u64;
            let now = unix_now();
            let (global_notify, remote_enabled) = {
                let st = core.lock();
                (st.settings.notify, st.settings.remote)
            };
            if let Some(remote) = core.remote.get() {
                let active_phones: Vec<String> = if remote_enabled {
                    let sub_owners = remote.push.active_sub_owners();
                    remote
                        .phone_notify_targets()
                        .into_iter()
                        .filter(|(owner, muted)| sub_owners.contains(owner) && !muted.contains(&mac.id))
                        .map(|(owner, _)| owner)
                        .collect()
                } else {
                    Vec::new()
                };
                let mut revoked_now = false;
                let mut phone_alerts = Vec::new();
                {
                    let mut envs = remote.envs.lock().unwrap();
                    envs.listing_in_flight.remove(&mac.id);
                    envs.in_flight_total = envs.in_flight_total.saturating_sub(1);
                    if let Some(count) = envs.in_flight.get_mut(&mac.id) {
                        *count = count.saturating_sub(1);
                        if *count == 0 {
                            envs.in_flight.remove(&mac.id);
                        }
                    }
                    if !envs.still_paired(&mac) {
                        return;
                    }
                    match outcome {
                        Ok((200, text)) if !text.contains(&mac.key) => {
                            if let Ok(parsed) = serde_json::from_str::<Value>(&text)
                                && !parsed.to_string().contains(&mac.key)
                            {
                                envs.statuses.insert(mac.id.clone(), MacState::Online);
                                let cache = envs.caches.entry(mac.id.clone()).or_default();
                                cache.latency_ms = Some(latency);
                                cache.store_listing(now, &parsed);
                                let notify_mac = if let Some(m) = envs.list.iter_mut().find(|m| m.id == mac.id) {
                                    m.seen = now;
                                    m.clone()
                                } else {
                                    mac.clone()
                                };
                                phone_alerts = envs.observe_listing_alerts(&notify_mac, &parsed, global_notify, remote_enabled, &active_phones);
                            } else {
                                envs.statuses.insert(mac.id.clone(), MacState::Offline("Invalid response".into()));
                            }
                        }
                        Ok((401, _)) => {
                            envs.revoke(&mac.id);
                            revoked_now = true;
                        }
                        Ok((code, _)) => {
                            envs.statuses.insert(mac.id.clone(), MacState::Offline(format!("Refused (HTTP {code})")));
                        }
                        Err(why) => {
                            envs.statuses.insert(mac.id.clone(), MacState::Offline(why));
                        }
                    }
                }
                if revoked_now {
                    remote.push.drop_remote_mac(&mac.id);
                } else if !phone_alerts.is_empty() {
                    remote.push.enqueue_remote_alerts(phone_alerts);
                }
            }
            core.update(|_| {});
        });
    }

    pub fn desktop_poll_transcript(&self, core: &Arc<Core>, mac_id: &str, thread_id: &str, force: bool) {
        if !valid_seg(mac_id) || !valid_seg(thread_id) {
            return;
        }
        let key = (mac_id.to_string(), thread_id.to_string());
        let (mac, endpoint, rev) = {
            let mut envs = self.envs.lock().unwrap();
            if envs.transcript_in_flight.contains(&key) || envs.revoked.contains(mac_id) {
                return;
            }
            let Some(mac) = envs.list.iter().find(|m| m.id == mac_id).cloned() else { return };
            let Some(endpoint) = envs.dial.clone() else {
                envs.statuses.insert(mac.id, MacState::Offline("Tailscale is off".into()));
                return;
            };
            let mac_count = envs.in_flight.get(mac_id).copied().unwrap_or(0);
            if mac_count >= MAX_IN_FLIGHT_PER_MAC || envs.in_flight_total >= MAX_IN_FLIGHT_TOTAL {
                return;
            }
            let rev = (!force)
                .then(|| envs.caches.get(mac_id).and_then(|c| c.transcript_revs.get(thread_id).cloned()))
                .flatten();
            envs.in_flight_total += 1;
            *envs.in_flight.entry(mac.id.clone()).or_insert(0) += 1;
            envs.transcript_in_flight.insert(key.clone());
            (mac, endpoint, rev)
        };
        let tid = thread_id.to_string();
        let path = match rev.filter(|r| !r.is_empty() && r.len() <= SEG_CAP && r.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))) {
            Some(rev) => format!("/api/threads/{tid}?rev={rev}"),
            None => format!("/api/threads/{tid}"),
        };
        let core = core.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let deadline = started + FORWARD_TIMEOUT;
            let outcome = open_peer_deadline(&endpoint, &mac.host, deadline).and_then(|stream| {
                exchange_http_bounded(
                    stream,
                    "GET",
                    &path,
                    &mac.host,
                    Some(&mac.key),
                    None,
                    HttpOpts { relayed: None, max_bytes: MAX_FORWARD_REPLY_BYTES, deadline },
                )
            });
            let latency = started.elapsed().as_millis() as u64;
            let now = unix_now();
            if let Some(remote) = core.remote.get() {
                let mut envs = remote.envs.lock().unwrap();
                envs.transcript_in_flight.remove(&key);
                envs.in_flight_total = envs.in_flight_total.saturating_sub(1);
                if let Some(count) = envs.in_flight.get_mut(&mac.id) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        envs.in_flight.remove(&mac.id);
                    }
                }
                if !envs.still_paired(&mac) {
                    return;
                }
                match outcome {
                    Ok((200, text)) if !text.contains(&mac.key) => {
                        if let Ok(parsed) = serde_json::from_str::<Value>(&text)
                            && !parsed.to_string().contains(&mac.key)
                        {
                            envs.statuses.insert(mac.id.clone(), MacState::Online);
                            let cache = envs.caches.entry(mac.id.clone()).or_default();
                            cache.latency_ms = Some(latency);
                            if parsed["items"].is_array() {
                                cache.store_transcript(&tid, now, &parsed);
                            } else {
                                cache.touch_transcript(&tid, now);
                            }
                            if let Some(m) = envs.list.iter_mut().find(|m| m.id == mac.id) {
                                m.seen = now;
                            }
                        }
                    }
                    Ok((401, _)) => envs.revoke(&mac.id),
                    Ok((404, _)) => {
                        envs.statuses.insert(mac.id.clone(), MacState::Online);
                        if let Some(cache) = envs.caches.get_mut(&mac.id) {
                            cache.drop_transcript(&tid);
                        }
                    }
                    Ok((code, _)) => {
                        envs.statuses.insert(mac.id.clone(), MacState::Offline(format!("Refused (HTTP {code})")));
                    }
                    Err(why) => {
                        envs.statuses.insert(mac.id.clone(), MacState::Offline(why));
                    }
                }
            }
            core.update(|_| {});
        });
    }

    pub fn desktop_send_action(&self, core: &Arc<Core>, mac_id: &str, action: DesktopAction) -> mpsc::Receiver<DesktopActionResult> {
        let (tx, rx) = mpsc::channel();
        let (thread_id, msg_id, kind, spec, raw_body) = desktop_action_meta(&action);
        let fail = |status: u16, message: String| {
            let _ = tx.send(DesktopActionResult {
                mac_id: mac_id.to_string(),
                thread_id: thread_id.clone(),
                msg_id: msg_id.clone(),
                kind: kind.clone(),
                outcome: Err(DesktopActionError { status, message }),
            });
        };
        if !valid_seg(mac_id) || spec.log_path.is_empty() {
            fail(400, "Invalid request.".into());
            return rx;
        }
        let body = match sanitize_forward_body(&spec, &raw_body) {
            Ok(b) => b,
            Err(_) => {
                fail(400, "That request is not allowed.".into());
                return rx;
            }
        };
        let (mac, endpoint) = {
            let mut envs = self.envs.lock().unwrap();
            let Some(mac) = envs.list.iter().find(|m| m.id == mac_id).cloned() else {
                fail(404, "That Mac is no longer linked.".into());
                return rx;
            };
            if envs.revoked.contains(mac_id) {
                fail(401, format!("Removed on {}. Remove it in Settings → Environments and pair again.", mac.name));
                return rx;
            }
            if mac.level < spec.needs {
                fail(
                    403,
                    format!(
                        "{} allows {}. Change it on {} in Settings → Environments.",
                        mac.name,
                        mac.level.label(),
                        mac.name
                    ),
                );
                return rx;
            }
            let mac_count = envs.in_flight.get(mac_id).copied().unwrap_or(0);
            if mac_count >= MAX_IN_FLIGHT_PER_MAC || envs.in_flight_total >= MAX_IN_FLIGHT_TOTAL {
                fail(503, format!("{} is busy or slow to respond. Try again.", mac.name));
                return rx;
            }
            let Some(endpoint) = envs.dial.clone() else {
                fail(502, "Tailscale is off.".into());
                return rx;
            };
            envs.in_flight_total += 1;
            *envs.in_flight.entry(mac.id.clone()).or_insert(0) += 1;
            (mac, endpoint)
        };
        let core = core.clone();
        std::thread::spawn(move || {
            let _guard = OwnedInFlightGuard { core: core.clone(), mac_id: mac.id.clone() };
            let started = Instant::now();
            let deadline = started + FORWARD_TIMEOUT;
            let raw = open_peer_deadline(&endpoint, &mac.host, deadline).and_then(|stream| {
                desktop_action_over_stream(stream, &mac, &spec, body.as_deref(), &kind, deadline)
            });
            let latency = started.elapsed().as_millis() as u64;
            let now = unix_now();
            let mut recheck = false;
            let mut revoked_now = false;
            let outcome = if let Some(remote) = core.remote.get() {
                let outcome = {
                    let mut envs = remote.envs.lock().unwrap();
                    // The person is told what happened to their request, but a pairing that ended keeps nothing.
                    let paired = envs.still_paired(&mac);
                    match raw {
                        Ok((status, outcome)) => {
                            if !paired {
                            } else if status == 401 {
                                envs.revoke(&mac.id);
                                revoked_now = true;
                            } else if (status == 200 || status == 202) && outcome.is_ok() {
                                envs.statuses.insert(mac.id.clone(), MacState::Online);
                                envs.caches.entry(mac.id.clone()).or_default().latency_ms = Some(latency);
                                if let Some(m) = envs.list.iter_mut().find(|m| m.id == mac.id) {
                                    m.seen = now;
                                }
                            } else if status == 403 {
                                envs.checked = None;
                                recheck = true;
                            }
                            outcome
                        }
                        Err(why) => {
                            envs.set_offline(&mac, &why);
                            Err(DesktopActionError { status: if why.contains("Timed out") { 504 } else { 502 }, message: why })
                        }
                    }
                };
                if revoked_now {
                    remote.push.drop_remote_mac(&mac.id);
                }
                outcome
            } else {
                Err(DesktopActionError { status: 502, message: "Remote access is unavailable.".into() })
            };
            if recheck && let Some(remote) = core.remote.get() {
                remote.recheck_mac_statuses(&core);
            }
            let _ = tx.send(DesktopActionResult { mac_id: mac.id, thread_id, msg_id, kind, outcome });
            core.update(|_| {});
        });
        rx
    }

    pub fn peers_snapshot(&self) -> (Vec<PeerInfo>, bool, Option<String>) {
        let envs = self.envs.lock().unwrap();
        (envs.peers.clone(), envs.peers_loading, envs.peers_error.clone())
    }

    pub fn refresh_peers(&self, core: &Arc<Core>) {
        let endpoint = {
            let mut envs = self.envs.lock().unwrap();
            if envs.peers_loading {
                return;
            }
            let Some(endpoint) = envs.dial.clone() else {
                envs.peers_error = Some("Tailscale is not ready yet.".into());
                return;
            };
            envs.peers_loading = true;
            envs.peers_error = None;
            endpoint
        };
        let core = core.clone();
        std::thread::spawn(move || {
            let result = fetch_peers(&endpoint);
            if let Some(remote) = core.remote.get() {
                let mut envs = remote.envs.lock().unwrap();
                envs.peers_loading = false;
                match result {
                    Ok(peers) => {
                        envs.peers = peers;
                        envs.peers_error = None;
                    }
                    Err(why) => {
                        envs.peers_error = Some(why);
                    }
                }
            }
            core.update(|_| {});
        });
    }

    pub fn pair_with_mac(&self, core: &Arc<Core>, raw_host: &str, display_name: &str, code: &str) -> Result<LinkedMac, PairError> {
        let host = valid_target_host(raw_host).ok_or_else(|| PairError::Unreachable("Enter a valid Tailscale name or address.".into()))?;
        let endpoint = self.envs.lock().unwrap().dial.clone().ok_or_else(|| PairError::Unreachable("Turn on Let other devices connect first.".into()))?;
        let stream = open_peer(&endpoint, &host).map_err(PairError::Unreachable)?;
        let mac = pair_over_stream(stream, &host, display_name, code, &crate::machine::name())?;
        self.save_linked_mac(core, mac)
    }

    fn save_linked_mac(&self, core: &Core, mac: LinkedMac) -> Result<LinkedMac, PairError> {
        let mut replaced = Vec::new();
        {
            let mut envs = self.envs.lock().unwrap();
            let (old_macs, mut next): (Vec<_>, Vec<_>) = envs.list.clone().into_iter().partition(|m| m.host == mac.host);
            next.push(mac.clone());
            save_macs(&core.store, &next).map_err(PairError::Save)?;
            for old in &old_macs {
                envs.statuses.remove(&old.id);
                envs.caches.remove(&old.id);
                envs.revoked.remove(&old.id);
                envs.last_listing_poll.remove(&old.id);
                envs.desktop_trackers.remove(&old.id);
                envs.phone_trackers.retain(|(m, _), _| m != &old.id);
                envs.pending_desktop_alerts.retain(|a| a.mac_id != old.id);
            }
            replaced.extend(old_macs.into_iter().map(|old| old.id).filter(|id| *id != mac.id));
            envs.revoked.remove(&mac.id);
            envs.statuses.insert(mac.id.clone(), MacState::Online);
            envs.list = next;
        }
        for id in replaced {
            self.push.drop_remote_mac(&id);
            self.prune_muted_mac(&core.store, &id);
        }
        core.update(|_| {});
        Ok(mac)
    }

    pub fn refresh_mac_statuses(&self, core: &Arc<Core>) {
        self.check_macs(core, true);
    }

    /// Asks again while a phone or desktop is looking, so a level changed on the other Mac arrives without a manual refresh.
    pub fn recheck_mac_statuses(&self, core: &Arc<Core>) {
        if self.envs.lock().unwrap().checked.is_none_or(|at| at.elapsed() >= RECHECK_AFTER) {
            self.check_macs(core, false);
        }
    }

    fn check_macs(&self, core: &Arc<Core>, announce: bool) {
        let (endpoint, macs, revoked_then) = {
            let mut envs = self.envs.lock().unwrap();
            if envs.refreshing || envs.list.is_empty() {
                return;
            }
            let Some(endpoint) = envs.dial.clone() else {
                let ids: Vec<String> = envs.list.iter().map(|m| m.id.clone()).collect();
                for id in ids {
                    envs.statuses.insert(id, MacState::Offline("Tailscale is off".into()));
                }
                return;
            };
            envs.refreshing = true;
            envs.checked = Some(Instant::now());
            if announce {
                let ids: Vec<String> = envs.list.iter().map(|m| m.id.clone()).collect();
                for id in ids {
                    envs.statuses.insert(id, MacState::Checking);
                }
            }
            // Only a refresh the person asked for tries a Mac again after it refused this one.
            let macs: Vec<LinkedMac> = envs.list.iter().filter(|m| announce || !envs.revoked.contains(&m.id)).cloned().collect();
            (endpoint, macs, envs.revoked.clone())
        };
        let core = core.clone();
        std::thread::spawn(move || {
            let handles: Vec<_> = macs
                .into_iter()
                .map(|mac| {
                    let endpoint = endpoint.clone();
                    std::thread::spawn(move || {
                        let started = Instant::now();
                        let res = open_peer_deadline(&endpoint, &mac.host, started + FORWARD_TIMEOUT)
                            .map_err(|e| (MacState::Offline(e), false))
                            .and_then(|stream| check_over_stream(stream, &mac));
                        (mac, started.elapsed().as_millis() as u64, res)
                    })
                })
                .collect();
            let results: Vec<_> = handles.into_iter().filter_map(|h| h.join().ok()).collect();
            if let Some(remote) = core.remote.get() {
                let now = unix_now();
                let mut revoked_ids = Vec::new();
                {
                    let mut envs = remote.envs.lock().unwrap();
                    envs.refreshing = false;
                    let mut dirty = false;
                    let mut next = envs.list.clone();
                    for (mac, latency_ms, res) in results {
                        let id = mac.id;
                        let Some(m) = next.iter_mut().find(|m| m.id == id && m.key == mac.key) else { continue };
                        if envs.revoked.contains(&id) && !revoked_then.contains(&id) {
                            continue;
                        }
                        match res {
                            Ok((name, level, version)) => {
                                envs.revoked.remove(&id);
                                envs.statuses.insert(id.clone(), MacState::Online);
                                envs.caches.entry(id).or_default().latency_ms = Some(latency_ms);
                                dirty |= m.name != name || m.level != level || m.version != version;
                                m.name = name;
                                m.level = level;
                                m.version = version;
                                m.seen = now;
                            }
                            Err((_, true)) => {
                                envs.revoke(&id);
                                revoked_ids.push(id);
                            }
                            Err((state, false)) => {
                                envs.statuses.insert(id, state);
                            }
                        }
                    }
                    if dirty {
                        let _ = save_macs(&core.store, &next);
                    }
                    envs.list = next;
                }
                for id in revoked_ids {
                    remote.push.drop_remote_mac(&id);
                }
            }
            core.update(|_| {});
        });
    }

    pub fn remove_linked_mac(&self, core: &Core, id: &str) -> Result<Option<(String, String, String)>, String> {
        let removed = {
            let mut envs = self.envs.lock().unwrap();
            let Some(at) = envs.list.iter().position(|m| m.id == id) else { return Ok(None) };
            let mut next = envs.list.clone();
            let removed = next.remove(at);
            save_macs(&core.store, &next)?;
            envs.statuses.remove(id);
            envs.caches.remove(id);
            envs.revoked.remove(id);
            envs.last_listing_poll.remove(id);
            envs.desktop_trackers.remove(id);
            envs.phone_trackers.retain(|(m, _), _| m != id);
            envs.pending_desktop_alerts.retain(|a| a.mac_id != id);
            envs.list = next;
            removed
        };
        self.prune_muted_mac(&core.store, id);
        self.push.drop_remote_mac(id);
        Ok(Some((removed.name, removed.host, removed.key)))
    }

    pub fn unlink_remote_mac(&self, host: &str, key: &str) -> Result<(), String> {
        let endpoint = self.envs.lock().unwrap().dial.clone().ok_or_else(|| "Tailscale is off".to_string())?;
        let deadline = Instant::now() + FORWARD_TIMEOUT;
        let stream = open_peer_deadline(&endpoint, host, deadline)?;
        unlink_over_stream(stream, host, key, deadline)
    }
}

fn watch_loop(core: &Weak<Core>) {
    while let Some(core) = core.upgrade() {
        if let Some(remote) = core.remote.get() {
            remote.poll_watched_macs(&core);
        }
        drop(core);
        std::thread::sleep(WATCH_TICK);
    }
}

pub(super) fn pair_mac_reply(core: &Arc<Core>, remote: &Remote, body: &Value, phone_level: Level) -> Reply {
    let host = body["host"].as_str().unwrap_or("").trim();
    let code = body["code"].as_str().unwrap_or("").trim();
    let name = body["name"].as_str().unwrap_or("");
    let display = if name.trim().is_empty() { display_mac_name(host) } else { name.trim().to_string() };
    match remote.pair_with_mac(core, host, &display, code) {
        Ok(mac) => answer(200, json!({
            "mac": mac_summary_json(&mac, &MacState::Online, None, phone_level, true),
        })),
        Err(PairError::BadCode { message, tries_left }) => answer(401, json!({"error": message, "triesLeft": tries_left})),
        Err(PairError::Refused(message)) => answer(403, json!({"error": message})),
        Err(PairError::Unreachable(message)) => answer(502, json!({"error": message})),
        Err(PairError::Save(message)) => answer(500, json!({"error": message})),
    }
}

#[cfg(test)]
pub(super) mod tests {
    #[test]
    fn a_paired_mac_cannot_name_itself_after_its_key() {
        use std::io::{Read, Write};
        let pair = |key: &str, name: &str| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let body = serde_json::json!({"key": key, "level": "send", "name": name}).to_string();
            let served = std::thread::spawn(move || {
                let mut stream = listener.accept().unwrap().0;
                let _ = stream.read(&mut [0; 2048]);
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
                stream
            });
            let linked = super::pair_over_stream(std::net::TcpStream::connect(addr).unwrap(), "other", "Other", "123456", "Home");
            drop(served.join().unwrap());
            linked.map(|mac| mac.name).ok()
        };
        let key = "0123456789abcdef".repeat(4);
        assert_eq!(pair(&key, "Studio"), Some("Studio".into()));
        assert_eq!(pair(&key, &key), Some("Other".into()));
        assert_eq!(pair(&key, &format!("{}\u{7}{}", &key[..12], &key[12..24])), Some("Other".into()), "checked as it will be shown");
        assert_eq!(pair("shortkey", "Studio"), None, "only a key shaped like the ones leo issues");
    }

    use super::*;
    use crate::core::tests::TestDir;
    use std::io::{BufRead, Read};
    use std::net::TcpListener;

    #[test]
    fn validates_dial_address_and_target_hosts() {
        assert_eq!(valid_dial_addr(r#"{"dial":"127.0.0.1:51234"}"#), Some("127.0.0.1:51234".parse().unwrap()));
        for bad in [
            r#"{"dial":"0.0.0.0:51234"}"#,
            r#"{"dial":"100.64.0.2:47433"}"#,
            r#"{"dial":"127.0.0.1:0"}"#,
            "bad json",
        ] {
            assert_eq!(valid_dial_addr(bad), None, "{bad}");
        }
        assert_eq!(valid_target_host("leo-mac-studio"), Some("leo-mac-studio".into()));
        assert_eq!(valid_target_host("LEO-MAC-STUDIO.tail.ts.net.:47433"), Some("leo-mac-studio.tail.ts.net".into()));
        assert_eq!(valid_target_host("100.64.0.2:47433"), Some("100.64.0.2".into()));
        for bad in [
            "",
            "localhost",
            "127.0.0.1",
            "192.168.1.2",
            "leo-mac-studio:22",
            "leo-mac-studio:443",
            "http://leo-mac-studio",
            "leo-mac-studio/path",
            "leo-mac-studio\n",
        ] {
            assert_eq!(valid_target_host(bad), None, "{bad}");
        }
        assert_eq!(display_mac_name("leo-macbook-air.tail.ts.net"), "Macbook Air");
    }

    #[test]
    fn http_client_refuses_redirects_and_oversized_replies() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let redirect = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 256];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://evil.example/\r\nContent-Length: 0\r\n\r\n");
        });
        let stream = TcpStream::connect(addr).unwrap();
        assert_eq!(exchange_http(stream, "GET", "/api/env", "leo-b", Some("k"), None), Err("Unexpected redirect".into()));
        redirect.join().unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let huge = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 256];
            let _ = s.read(&mut buf);
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", MAX_REPLY_BYTES + 1);
            let _ = s.write_all(resp.as_bytes());
        });
        let stream = TcpStream::connect(addr).unwrap();
        assert_eq!(exchange_http(stream, "GET", "/api/env", "leo-b", Some("k"), None), Err("Response too large".into()));
        huge.join().unwrap();
    }

    #[test]
    fn linked_macs_file_is_private_and_redacts_key_in_debug() {
        let dir = TestDir::new();
        let store = Store::open(dir.0.clone());
        let mac = LinkedMac {
            id: "m1".into(),
            name: "Mac Studio".into(),
            host: "leo-mac-studio".into(),
            level: Level::Send,
            version: "0.1.82".into(),
            seen: 100,
            notify: true,
            key: "super-secret-link-key".into(),
        };
        assert!(!format!("{mac:?}").contains("super-secret-link-key"));
        save_macs(&store, std::slice::from_ref(&mac)).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let path = dir.0.join("mcp").join(MACS_FILE);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(dir.0.join("mcp")).unwrap().permissions().mode() & 0o777, 0o700);
        let loaded = Envs::load(&store);
        assert_eq!(loaded.list, vec![mac]);
    }

    #[test]
    fn helper_dial_client_rejects_bad_secret_and_reads_peers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut reader = std::io::BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "good PEERS\n" {
                    let _ = s.write_all(b"OK\n[{\"name\":\"leo-studio\",\"online\":true},{\"name\":\"bad host\",\"online\":true}]\n");
                }
            }
        });
        assert!(fetch_peers(&(addr, "wrong".into())).is_err());
        let peers = fetch_peers(&(addr, "good".into())).unwrap();
        assert_eq!(peers, vec![PeerInfo { name: "leo-studio".into(), online: true }]);
        server.join().unwrap();
    }

    #[test]
    fn forward_allowlist_and_body_sanitization_are_strict() {
        assert!(forward_spec("GET", &["env"]).is_some());
        assert!(forward_spec("GET", &["threads"]).is_some());
        assert!(forward_spec("GET", &["threads", "t1"]).is_some());
        assert!(forward_spec("GET", &["usage"]).is_some());
        assert!(forward_spec("GET", &["settings"]).is_some());
        assert!(forward_spec("POST", &["history"]).is_some());
        for action in ["messages", "settle", "unsettle", "snooze", "folder"] {
            assert_eq!(forward_needs("POST", &["threads", "t1", action]), Some(Level::Send));
        }
        assert_eq!(forward_needs("POST", &["threads", "t1", "approvals", "i1"]), Some(Level::Approve));
        assert_eq!(forward_needs("POST", &["projects", "p1", "threads"]), Some(Level::Send));

        for (method, path) in [
            ("POST", &["pair"][..]),
            ("POST", &["pair", "mac"][..]),
            ("GET", &["envs"][..]),
            ("POST", &["envs", "pair"][..]),
            ("POST", &["envs", "m1", "remove"][..]),
            ("GET", &["envs", "m1", "threads"][..]),
            ("POST", &["env", "unlink"][..]),
            ("PATCH", &["settings"][..]),
            ("POST", &["favorites"][..]),
            ("POST", &["keep-working"][..]),
            ("POST", &["folders"][..]),
            ("POST", &["projects"][..]),
            ("POST", &["attachments"][..]),
            ("GET", &["push"][..]),
            ("POST", &["push", "subscribe"][..]),
            ("GET", &["threads", "t1", "files"][..]),
            ("GET", &["threads", "t1", "file"][..]),
            ("GET", &["threads", "t1", "changes"][..]),
            ("GET", &["threads", "t1", "run"][..]),
            ("POST", &["threads", "t1", "run"][..]),
            ("POST", &["threads", "t1", "run", "stop"][..]),
            ("POST", &["threads", "t1", "commit"][..]),
            ("POST", &["threads", "t1", "push"][..]),
            ("POST", &["threads", "t1", "discard"][..]),
            ("POST", &["threads", "t1", "undo"][..]),
            ("POST", &["threads", "t1", "pr", "create"][..]),
            ("POST", &["threads", "t1", "pr", "fix"][..]),
            ("POST", &["threads", "t1", "pr", "merge"][..]),
            ("GET", &["threads", "t1", "pr", "check-log"][..]),
            ("GET", &["threads", "t1", "pr", "check-steps"][..]),
            ("GET", &["threads", "t1", "media", "i1", "0"][..]),
            ("GET", &["threads", ".."][..]),
            ("GET", &["threads", "a%2fb"][..]),
        ] {
            assert_eq!(forward_spec(method, path), None, "{method} {path:?}");
        }

        let spec = forward_spec("POST", &["threads", "t1", "messages"]).unwrap();
        let cleaned = sanitize_forward_body(
            &spec,
            br#"{"text":"hi","id":"msg-1","mode":"queue","walled":false,"walls":["/"],"auto":true}"#,
        )
        .unwrap()
        .unwrap();
        let val: Value = serde_json::from_str(&cleaned).unwrap();
        assert_eq!(val, json!({"text": "hi", "id": "msg-1", "mode": "queue"}));
        assert!(sanitize_forward_body(&spec, br#"{"text":"hi","attachments":["a1"]}"#).is_err());

        let new = forward_spec("POST", &["projects", "p1", "threads"]).unwrap();
        let body = br#"{"text":"hi","provider":"agy","worktree":true,"cwd":"/tmp"}"#;
        let forwarded = sanitize_forward_body(&new, body).unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&forwarded).unwrap(), json!({"text": "hi", "provider": "agy", "worktree": true}));

        let tspec = forward_spec("GET", &["threads", "t1"]).unwrap();
        assert_eq!(filter_forward_query(&tspec, "rev=abc-123&extra=evil"), "?rev=abc-123");
        assert_eq!(filter_forward_query(&tspec, "rev=../evil"), "");
    }

    pub(in crate::remote) fn pair_with_stream_for_test(
        remote: &Remote,
        core: &Core,
        stream: TcpStream,
        host: &str,
        code: &str,
    ) -> Result<LinkedMac, PairError> {
        let mac = pair_over_stream(stream, host, &display_mac_name(host), code, "MacBook Pro")?;
        remote.save_linked_mac(core, mac)
    }

    pub(in crate::remote) fn check_with_stream_for_test(stream: TcpStream, mac: &LinkedMac) -> Result<(String, Level, String), MacState> {
        check_over_stream(stream, mac).map_err(|(state, _)| state)
    }

    pub(in crate::remote) fn unlink_with_stream_for_test(stream: TcpStream, host: &str, key: &str) -> Result<(), String> {
        unlink_over_stream(stream, host, key, Instant::now() + IO_TIMEOUT)
    }

    pub(in crate::remote) fn key_of_for_test(mac: &LinkedMac) -> &str {
        &mac.key
    }

    pub(crate) fn add_mac_for_test(remote: &Remote, core: &Core, host: &str, name: &str, level: Level, key: &str) -> String {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let mac = LinkedMac {
            id: id.clone(),
            name: name.into(),
            host: host.into(),
            level,
            version: env!("CARGO_PKG_VERSION").into(),
            seen: unix_now(),
            notify: true,
            key: key.into(),
        };
        remote.save_linked_mac(core, mac).unwrap();
        id
    }

    pub(in crate::remote) fn cache_counts_for_test(remote: &Remote, mac_id: &str) -> (bool, usize) {
        let envs = remote.envs.lock().unwrap();
        match envs.caches.get(mac_id) {
            Some(c) => (c.listing.is_some(), c.transcripts.len()),
            None => (false, 0),
        }
    }

    pub(crate) fn seed_listing_for_test(remote: &Remote, mac_id: &str, now: i64, val: Value) {
        let mut envs = remote.envs.lock().unwrap();
        envs.caches.entry(mac_id.to_string()).or_default().store_listing(now, &val);
    }

    pub(crate) fn seed_transcript_for_test(remote: &Remote, mac_id: &str, thread_id: &str, now: i64, val: Value) {
        let mut envs = remote.envs.lock().unwrap();
        envs.caches.entry(mac_id.to_string()).or_default().store_transcript(thread_id, now, &val);
    }

    pub(crate) fn set_status_for_test(remote: &Remote, mac_id: &str, state: MacState) {
        remote.envs.lock().unwrap().statuses.insert(mac_id.to_string(), state);
    }

    #[test]
    fn a_deleted_thread_and_a_removed_pairing_leave_nothing_behind() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (reply, replies) = std::sync::mpsc::channel::<&str>();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut byte = [0u8];
                while stream.read_exact(&mut byte).is_ok() && byte[0] != b'\n' {}
                stream.write_all(b"OK\n").unwrap();
                let _ = stream.read(&mut [0u8; 1024]);
                let Ok(status) = replies.recv() else { break };
                let body = r#"{"thread":{"id":"t1"},"rev":"r2","items":[]}"#;
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            }
        });
        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        assert!(core.remote.set(Remote::load(&core)).is_ok());
        let remote = core.remote.get().unwrap();
        remote.set_dial_endpoint(Some((addr, "s".into())));
        let settle = || {
            let until = Instant::now() + IO_TIMEOUT;
            while remote.envs.lock().unwrap().in_flight_total > 0 {
                assert!(Instant::now() < until);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };

        let mac = add_mac_for_test(remote, &core, "leo-studio", "Mac Studio", Level::Look, "k1");
        seed_transcript_for_test(remote, &mac, "t1", 1, json!({"rev": "r1", "items": []}));
        reply.send("404 Not Found").unwrap();
        remote.desktop_poll_transcript(&core, &mac, "t1", false);
        settle();
        assert_eq!(remote.transcript_ver(&mac, "t1"), None, "a deleted thread is dropped");

        reply.send("401 Unauthorized").unwrap();
        remote.desktop_poll_listing(&core, &mac);
        settle();
        remote.desktop_poll_listing(&core, &mac);
        remote.desktop_poll_transcript(&core, &mac, "t1", false);
        assert_eq!(remote.envs.lock().unwrap().in_flight_total, 0, "a Mac that removed us is not asked again");

        let late = add_mac_for_test(remote, &core, "leo-mini", "Mac mini", Level::Look, "k2");
        remote.desktop_poll_transcript(&core, &late, "t1", false);
        remote.envs.lock().unwrap().revoke(&late);
        reply.send("200 OK").unwrap();
        settle();
        assert_eq!(remote.transcript_ver(&late, "t1"), None, "a reply already on the way is ignored");
        assert!(remote.desktop_snapshots().iter().all(|snap| snap.state != MacState::Online));

        let relayed = add_mac_for_test(remote, &core, "leo-air", "MacBook Air", Level::Look, "k3");
        let phone = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let ask = || forward(&core, remote, &relayed, "GET", &["threads", "t1"], "", b"", Level::Look, phone);
        std::thread::scope(|scope| {
            let call = scope.spawn(ask);
            let until = Instant::now() + IO_TIMEOUT;
            while remote.envs.lock().unwrap().in_flight_total == 0 {
                assert!(Instant::now() < until);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            remote.envs.lock().unwrap().revoke(&relayed);
            reply.send("200 OK").unwrap();
            call.join().unwrap();
        });
        assert_eq!(cache_counts_for_test(remote, &relayed), (false, 0), "a relayed reply caches nothing either");
        ask();
        assert_eq!(remote.envs.lock().unwrap().in_flight_total, 0);
        assert!(remote.desktop_snapshots().iter().all(|snap| snap.state != MacState::Online));
    }

    #[test]
    fn cache_enforces_listing_and_transcript_caps_and_clears_on_remove() {
        let mut cache = MacCache::default();
        let big_listing = json!({
            "projects": [],
            "threads": [{"id": "t1", "title": "x".repeat(MAX_CACHE_LISTING_BYTES)}]
        });
        cache.store_listing(10, &big_listing);
        assert!(cache.listing.is_none(), "oversized listing is rejected");

        let ok_listing = json!({"projects": [{"id": "p1", "name": "app"}], "threads": [{"id": "t1", "title": "ok", "approval": {"detail": "a command"}}]});
        cache.store_listing(20, &ok_listing);
        assert!(cache.listing.as_ref().unwrap().1["threads"][0].get("approval").is_none());
        assert_eq!(cache.listing_ver, 1);

        let huge_tr = json!({"rev": "r", "items": [{"id": "i", "kind": "assistant", "text": "x".repeat(MAX_CACHE_TRANSCRIPTS_BYTES)}]});
        cache.store_transcript("huge", 30, &huge_tr);
        assert!(cache.transcripts.is_empty(), "oversized transcript is rejected");

        for i in 0..(MAX_CACHE_TRANSCRIPTS + 3) {
            let tr = json!({"rev": format!("r{i}"), "items": [{"id": "i1", "kind": "assistant", "text": "hi"}]});
            cache.store_transcript(&format!("t{i}"), 100 + i as i64, &tr);
        }
        assert_eq!(cache.transcripts.len(), MAX_CACHE_TRANSCRIPTS);
        assert!(!cache.transcripts.contains_key("t0"), "oldest transcript evicted");
        assert!(cache.transcripts.contains_key(&format!("t{}", MAX_CACHE_TRANSCRIPTS + 2)));

        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let remote = Remote::load(&core);
        let mac_id = add_mac_for_test(&remote, &core, "leo-studio", "Mac Studio", Level::Look, "k1");
        seed_listing_for_test(&remote, &mac_id, 1, ok_listing);
        seed_transcript_for_test(&remote, &mac_id, "t1", 2, json!({"rev": "r1", "items": []}));
        set_status_for_test(&remote, &mac_id, MacState::Offline("asleep".into()));
        assert!(remote.cached_listing(&mac_id).is_some(), "offline Mac keeps last listing");
        assert!(remote.cached_transcript(&mac_id, "t1").is_some(), "offline Mac keeps last transcript");
        remote.remove_linked_mac(&core, &mac_id).unwrap();
        assert!(remote.cached_listing(&mac_id).is_none(), "removed Mac drops listing");
        assert!(remote.cached_transcript(&mac_id, "t1").is_none(), "removed Mac drops transcript");
    }

    #[test]
    fn offline_mac_keeps_last_listing() {
        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let remote = Remote::load(&core);
        let key = "a1b2c3d4e5f60718".repeat(4);
        let mac_id = add_mac_for_test(&remote, &core, "leo-mini", "Mac mini", Level::Look, &key);
        let listing = json!({"projects": [{"id": "p1", "name": "srv"}], "threads": [{"id": "t1", "title": "Rotate logs"}]});
        seed_listing_for_test(&remote, &mac_id, 100, listing);
        set_status_for_test(&remote, &mac_id, MacState::Offline("Not answering".into()));
        let (_, at, cached) = remote.cached_listing(&mac_id).unwrap();
        assert_eq!(at, 100);
        assert_eq!(cached["threads"][0]["title"], "Rotate logs");
    }

    #[test]
    fn a_held_alert_from_a_linked_mac_is_dropped_once_handled_there() {
        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let remote = Remote::load(&core);
        let mac_id = add_mac_for_test(&remote, &core, "leo-mini", "Mac mini", Level::Look, "k1");
        let alert = |kind, thread: &str| AlertEvent {
            kind,
            thread_id: thread.into(),
            mac_id: Some(mac_id.clone()),
            mac_name: None,
            title: String::new(),
            detail: String::new(),
            walled: false,
            question: false,
            command: false,
        };
        let listing = json!({"projects": [], "threads": [
            {"id": "new", "status": "Idle", "read": false},
            {"id": "read", "status": "Idle", "read": true},
            {"id": "asks", "status": "WaitingApproval"},
        ]});
        seed_listing_for_test(&remote, &mac_id, 1, listing);
        let news = || {
            [(AlertKind::Finished, "new"), (AlertKind::Finished, "read"), (AlertKind::Approval, "asks"), (AlertKind::Approval, "new")]
                .map(|(kind, thread)| remote.still_news(&core, &alert(kind, thread)))
        };
        set_status_for_test(&remote, &mac_id, MacState::Online);
        assert_eq!(news(), [true, false, true, false]);
        set_status_for_test(&remote, &mac_id, MacState::Offline("Not answering".into()));
        assert_eq!(news(), [true; 4]);
    }

    #[test]
    fn desktop_actions_enforce_levels_before_connecting() {
        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let remote = Remote::load(&core);
        let look_id = add_mac_for_test(&remote, &core, "leo-look", "Look Mac", Level::Look, "k1");
        let send_id = add_mac_for_test(&remote, &core, "leo-send", "Send Mac", Level::Send, "k2");
        let approve_id = add_mac_for_test(&remote, &core, "leo-appr", "Approve Mac", Level::Approve, "k3");

        let send_msg = DesktopAction::SendMessage { thread_id: "t1".into(), text: "hi".into(), id: "m1".into(), steer: false };
        let stop = DesktopAction::Stop { thread_id: "t1".into() };
        let approve = DesktopAction::AnswerApproval { thread_id: "t1".into(), item_id: "a1".into(), allow: Some(true), answers: None };
        let new_thread = DesktopAction::NewThread {
            project_id: "p1".into(),
            provider: "claude".into(),
            model: "default".into(),
            effort: None,
            text: "hi".into(),
            id: "n1".into(),
        };

        for act in [&send_msg, &stop, &approve, &new_thread] {
            let res = remote.desktop_send_action(&core, &look_id, act.clone()).recv().unwrap();
            let err = res.outcome.unwrap_err();
            assert_eq!(err.status, 403);
            assert!(err.message.contains("Look only") && err.message.contains("Settings → Environments"), "{}", err.message);
        }

        let err = remote.desktop_send_action(&core, &send_id, approve.clone()).recv().unwrap().outcome.unwrap_err();
        assert_eq!(err.status, 403);
        assert!(err.message.contains("Send work") && err.message.contains("Settings → Environments"), "{}", err.message);

        for act in [send_msg, stop, approve, new_thread] {
            let err = remote.desktop_send_action(&core, &approve_id, act).recv().unwrap().outcome.unwrap_err();
            assert_eq!(err.status, 502, "Approve level passes gate and reaches dial check");
        }
    }

    #[test]
    fn desktop_action_http_uses_existing_routes_without_relayed_header() {
        let roundtrip = |action: DesktopAction, resp_status: &str, resp_body: &str| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let status_line = resp_status.to_string();
            let body = resp_body.to_string();
            let server = std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let resp = format!("HTTP/1.1 {status_line}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                let _ = s.write_all(resp.as_bytes());
                req
            });
            let (_, _, kind, spec, raw_body) = desktop_action_meta(&action);
            let sanitized = sanitize_forward_body(&spec, &raw_body).unwrap();
            let mac = LinkedMac {
                id: "m1".into(),
                name: "Mac Studio".into(),
                host: "leo-studio".into(),
                level: Level::Approve,
                version: env!("CARGO_PKG_VERSION").into(),
                seen: 0,
                notify: true,
                key: "secret-key-0123456789abcdef".into(),
            };
            let stream = TcpStream::connect(addr).unwrap();
            let (code, outcome) = desktop_action_over_stream(
                stream,
                &mac,
                &spec,
                sanitized.as_deref(),
                &kind,
                Instant::now() + IO_TIMEOUT,
            )
            .unwrap();
            let req = server.join().unwrap();
            assert!(!req.to_ascii_lowercase().contains("x-leo-relayed"), "desktop calls are not relayed");
            (req, code, outcome)
        };

        let (req, code, out) = roundtrip(
            DesktopAction::SendMessage { thread_id: "t1".into(), text: "hello".into(), id: "msg-99".into(), steer: true },
            "202 Accepted",
            "{}",
        );
        assert_eq!(code, 202);
        assert_eq!(out, Ok(None));
        assert!(req.starts_with("POST /api/threads/t1/messages HTTP/1.1\r\n"));
        let body: Value = serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, json!({"text": "hello", "id": "msg-99", "mode": "steer"}));

        let (req, code, out) = roundtrip(
            DesktopAction::AnswerApproval { thread_id: "t1".into(), item_id: "req-42".into(), allow: Some(true), answers: None },
            "409 Conflict",
            "{}",
        );
        assert_eq!(code, 409);
        assert!(req.starts_with("POST /api/threads/t1/approvals/req-42 HTTP/1.1\r\n"));
        assert!(out.unwrap_err().message.contains("changed or was already answered"));

        let (req, code, out) = roundtrip(
            DesktopAction::NewThread {
                project_id: "p1".into(),
                provider: "codex".into(),
                model: "gpt-5".into(),
                effort: Some("high".into()),
                text: "start".into(),
                id: "new-1".into(),
            },
            "200 OK",
            r#"{"thread":"t-new"}"#,
        );
        assert_eq!(code, 200);
        assert_eq!(out, Ok(Some("t-new".into())));
        assert!(req.starts_with("POST /api/projects/p1/threads HTTP/1.1\r\n"));

        let (_, code, out) = roundtrip(
            DesktopAction::NewThread {
                project_id: "p1".into(),
                provider: "codex".into(),
                model: "gpt-5".into(),
                effort: None,
                text: "start".into(),
                id: "new-1".into(),
            },
            "200 OK",
            "{}",
        );
        assert_eq!(code, 200);
        assert_eq!(out, Ok(None));

        let (_, code, out) = roundtrip(
            DesktopAction::Stop { thread_id: "t1".into() },
            "200 OK",
            r#"{"error":"secret-key-0123456789abcdef"}"#,
        );
        assert_eq!(code, 200);
        assert_eq!(out.unwrap_err().status, 502);

        let err = interpret_desktop_reply("Mac Studio", "secret-key-0123456789abcdef", &DesktopActionKind::Stop, 500, "leaked secret-key-0123456789abcdef").unwrap_err();
        assert_eq!(err.status, 502);

        let new_thread = DesktopActionKind::NewThread { project_id: "p1".into() };
        let part = interpret_desktop_reply("Mac Studio", "secret-key-0123456789abcdef", &new_thread, 200, r#"{"thread":"0123456789abcdef"}"#);
        assert_eq!(part.unwrap(), None);
    }

    #[test]
    fn remote_alerts_transition_once_respect_switches_offline_revoked_and_clip_secrets() {
        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        core.update(|st| {
            st.settings.notify = true;
            st.settings.remote = true;
        });
        let remote = Remote::load(&core);
        let key = "0123456789abcdef".repeat(4);
        let mac_id = add_mac_for_test(&remote, &core, "leo-studio", "Mac Studio", Level::Look, &key);
        let mac = remote.linked_macs().into_iter().find(|(m, _)| m.id == mac_id).unwrap().0;
        let phone = "phone-a".to_string();

        let listing = |threads: Value| json!({"projects": [], "threads": threads});
        let observe = |threads: Value, global_notify: bool, remote_on: bool, phones: &[String]| {
            let mut envs = remote.envs.lock().unwrap();
            let current = envs.list.iter().find(|m| m.id == mac_id).cloned().unwrap_or_else(|| mac.clone());
            let pushed = envs.observe_listing_alerts(&current, &listing(threads), global_notify, remote_on, phones);
            let desktop: Vec<_> = envs.pending_desktop_alerts.drain(..).collect();
            (desktop, pushed)
        };

        let (d, p) = observe(json!([
            {"id": "t1", "title": "Build", "who": "Otter", "status": "WaitingApproval"},
            {"id": "t2", "title": "Tests", "who": "Fox", "status": "Running"},
            {"id": "t3", "title": "Old fail", "who": "Owl", "status": "Failed"},
        ]), true, true, std::slice::from_ref(&phone));
        assert!(d.is_empty() && p.is_empty());

        let (d, p) = observe(json!([
            {"id": "t1", "title": "Build", "who": "Otter", "status": "WaitingApproval"},
            {"id": "t2", "title": "Tests", "who": "Fox", "status": "WaitingApproval"},
            {"id": "t3", "title": "Old fail", "who": "Owl", "status": "Failed"},
        ]), true, true, std::slice::from_ref(&phone));
        assert_eq!(d.len(), 1);
        assert_eq!((d[0].thread_id.as_str(), d[0].kind, d[0].name.as_str(), d[0].mac_name.as_str()), ("t2", AlertKind::Approval, "Fox", "Mac Studio"));
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].0, phone);

        let (d, p) = observe(json!([
            {"id": "t1", "title": "Build", "who": "Otter", "status": "WaitingApproval"},
            {"id": "t2", "title": "Tests", "who": "Fox", "status": "WaitingApproval"},
        ]), true, true, std::slice::from_ref(&phone));
        assert!(d.is_empty() && p.is_empty());

        let (d, p) = observe(json!([
            {"id": "t2", "title": "Tests", "who": "Fox", "status": "Idle"},
            {"id": "t4", "title": "Worker", "who": "Wren", "parent": "t2", "status": "Running"},
        ]), true, true, std::slice::from_ref(&phone));
        assert_eq!((d.len(), d[0].kind, p.len()), (1, AlertKind::Finished, 1));

        let (d, _) = observe(json!([
            {"id": "t4", "title": "Worker", "who": "Wren", "parent": "t2", "status": "Idle"},
            {"id": "t5", "title": "Stopping", "who": "Bear", "status": "Running"},
        ]), true, true, std::slice::from_ref(&phone));
        assert!(d.is_empty());

        observe(json!([{"id": "t5", "title": "Stopping", "who": "Bear", "status": "Stopping"}]), true, true, std::slice::from_ref(&phone));
        let (d, _) = observe(json!([{"id": "t5", "title": "Stopping", "who": "Bear", "status": "Idle"}]), true, true, std::slice::from_ref(&phone));
        assert!(d.is_empty());

        observe(json!([{"id": "t6", "title": "Deploy", "who": "Wolf", "status": "Running"}]), true, true, std::slice::from_ref(&phone));
        let turn = |turn: u64, extra: Value| {
            let mut row = json!({"id": "t8", "title": "Quick", "who": "Hare", "status": "Idle", "turn": turn});
            row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            observe(json!([row, {"id": "t6", "title": "Deploy", "who": "Wolf", "status": "Running"}]), true, true, std::slice::from_ref(&phone)).0
        };
        assert!(turn(1, json!({})).is_empty());
        assert_eq!(turn(2, json!({})).len(), 1, "a run between two looks");
        assert!(turn(3, json!({"stopped": true})).is_empty());
        assert!(turn(4, json!({"muted": true})).is_empty());
        assert!(turn(5, json!({"held": true})).is_empty(), "workers still running");
        assert_eq!(turn(5, json!({})).len(), 1);

        let (d, _) = observe(json!([
            {"id": "t6", "title": "Authorization: Bearer abc", "who": "sk-ant-1234567890", "status": "Failed"},
            {"id": "t7", "title": &key, "who": &key, "status": "WaitingApproval"},
        ]), true, true, std::slice::from_ref(&phone));
        assert_eq!(d.len(), 2);
        let t6 = d.iter().find(|a| a.thread_id == "t6").unwrap();
        assert_eq!((t6.name.as_str(), t6.title.as_str(), t6.kind), ("An agent", "An agent", AlertKind::Failed));
        let t7 = d.iter().find(|a| a.thread_id == "t7").unwrap();
        assert!(!t7.title.contains(&key[..16]) && !t7.name.contains(&key[..16]));

        remote.set_mac_notify(&core, &mac_id, false).unwrap();
        assert!(!remote.linked_macs()[0].0.notify);
        let (d, p) = observe(json!([
            {"id": "t8", "title": "Hidden", "who": "Hawk", "status": "WaitingApproval"},
        ]), true, true, std::slice::from_ref(&phone));
        assert!(d.is_empty());
        assert_eq!(p.len(), 1);

        remote.set_mac_notify(&core, &mac_id, true).unwrap();
        let (d, _) = observe(json!([
            {"id": "t8", "title": "Hidden", "who": "Hawk", "status": "WaitingApproval"},
            {"id": "t9", "title": "Already there", "who": "Seal", "status": "WaitingApproval"},
        ]), true, true, std::slice::from_ref(&phone));
        assert!(d.is_empty());

        let (d, _) = observe(json!([
            {"id": "t9", "title": "Already there", "who": "Seal", "status": "Idle"},
        ]), true, true, std::slice::from_ref(&phone));
        assert_eq!((d.len(), d[0].kind), (1, AlertKind::Finished));

        let look = |threads: Value| observe(threads, true, true, std::slice::from_ref(&phone)).0;
        let asking = json!({"id": "t10", "title": "De\u{1b}ploy\u{7}", "who": "Lynx", "status": "WaitingApproval"});
        let d = look(json!([asking.clone(), {"id": &key[..32], "title": "x", "who": "y", "status": "WaitingApproval"}]));
        assert_eq!((d.len(), d[0].title.as_str()), (1, "Deploy"), "no control characters, no key as an id");
        assert!(look(json!([])).is_empty());
        assert!(look(json!([asking])).is_empty(), "left the list and came back");

        remote.envs.lock().unwrap().pending_desktop_alerts.push_back(RemoteDesktopAlert {
            mac_id: mac_id.clone(),
            mac_name: "Mac Studio".into(),
            thread_id: "t9".into(),
            name: "Seal".into(),
            title: "Already there".into(),
            kind: AlertKind::Finished,
        });
        remote.envs.lock().unwrap().revoke(&mac_id);
        assert!(remote.take_desktop_alerts().is_empty());

        let removed_id = add_mac_for_test(&remote, &core, "leo-mini", "Mac mini", Level::Look, "k-mini");
        remote.envs.lock().unwrap().pending_desktop_alerts.push_back(RemoteDesktopAlert {
            mac_id: removed_id.clone(),
            mac_name: "Mac mini".into(),
            thread_id: "t1".into(),
            name: "Seal".into(),
            title: "Gone".into(),
            kind: AlertKind::Approval,
        });
        remote.remove_linked_mac(&core, &removed_id).unwrap();
        assert!(remote.take_desktop_alerts().is_empty());

        let raw_old = r#"[{"id":"old","name":"Old","host":"leo-old","level":"look","version":"0.1.0","seen":1,"key":"k"}]"#;
        core.store.save_secret(MACS_FILE, raw_old).unwrap();
        let loaded = Envs::load(&core.store);
        assert!(loaded.list[0].notify);
    }

    #[test]
    fn watcher_skips_unwanted_macs_and_polls_wanted_ones() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_bg = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut byte = [0u8];
                while stream.read_exact(&mut byte).is_ok() && byte[0] != b'\n' {}
                stream.write_all(b"OK\n").unwrap();
                let _ = stream.read(&mut [0u8; 1024]);
                hits_bg.fetch_add(1, Ordering::SeqCst);
                let body = r#"{"threads":[],"projects":[]}"#;
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            }
        });
        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        assert!(core.remote.set(Remote::load(&core)).is_ok());
        let remote = core.remote.get().unwrap();
        remote.set_dial_endpoint(Some((addr, "s".into())));
        let mac_id = add_mac_for_test(remote, &core, "leo-studio", "Mac Studio", Level::Look, "k1");

        core.update(|st| {
            st.settings.notify = false;
            st.settings.remote = false;
        });
        remote.poll_watched_macs(&core);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        core.update(|st| st.settings.notify = true);
        remote.set_mac_notify(&core, &mac_id, false).unwrap();
        remote.poll_watched_macs(&core);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        let wait_idle = || {
            let until = Instant::now() + IO_TIMEOUT;
            while remote.envs.lock().unwrap().in_flight_total > 0 {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        remote.set_mac_notify(&core, &mac_id, true).unwrap();
        remote.poll_watched_macs(&core);
        wait_idle();
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        remote.poll_watched_macs(&core);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        core.update(|st| {
            st.settings.notify = false;
            st.settings.remote = true;
        });
        remote.set_mac_notify(&core, &mac_id, false).unwrap();
        remote.envs.lock().unwrap().last_listing_poll.clear();
        let (phone_key, _) = remote.add_device(&core, Level::Look);
        let phone_hash = super::super::fingerprint(&phone_key);
        remote
            .push
            .subscribe(
                &core.store,
                &json!({"endpoint": "https://web.push.apple.com/watch", "keys": {"p256dh": "abc", "auth": "def"}}),
                &phone_hash,
            )
            .unwrap();
        remote.poll_watched_macs(&core);
        wait_idle();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }
}

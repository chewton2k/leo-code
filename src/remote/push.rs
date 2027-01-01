use super::{fingerprint, same};
use crate::core::{end_worth_telling, still_working, unix_now, worth_telling};
use crate::memory::looks_secret;
use crate::state::*;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const VAPID_FILE: &str = "push-vapid";
const SUBS_FILE: &str = "push-subs";
const PUSH_SUB_CAP: usize = 16;
const ENDPOINT_CAP: usize = 2048;
const P256DH_CAP: usize = 256;
const AUTH_CAP: usize = 64;
const DETAIL_CHARS: usize = 120;
const OUTBOX_CAP: usize = 64;
const IN_FLIGHT_CAP: usize = 128;
const RECENT_CAP: usize = 16;
const BANNER_AGE: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct VapidKeys {
    pub public: String,
    pub private: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct PushPrefs {
    pub approval: bool,
    pub finished: bool,
    pub failed: bool,
}

impl Default for PushPrefs {
    fn default() -> Self {
        PushPrefs { approval: true, finished: true, failed: true }
    }
}

impl PushPrefs {
    pub(super) fn any(self) -> bool {
        self.approval || self.finished || self.failed
    }

    fn allows(self, kind: AlertKind) -> bool {
        match kind {
            AlertKind::Approval => self.approval,
            AlertKind::Finished => self.finished,
            AlertKind::Failed => self.failed,
        }
    }

    fn merge(self, value: &Value) -> Result<PushPrefs, u16> {
        let obj = value.as_object().ok_or(400u16)?;
        let mut next = self;
        if let Some(v) = obj.get("approval") {
            next.approval = v.as_bool().ok_or(400u16)?;
        }
        if let Some(v) = obj.get("finished") {
            next.finished = v.as_bool().ok_or(400u16)?;
        }
        if let Some(v) = obj.get("failed") {
            next.failed = v.as_bool().ok_or(400u16)?;
        }
        Ok(next)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct PushSub {
    pub id: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    #[serde(default)]
    pub prefs: PushPrefs,
    #[serde(default)]
    pub token: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlertKind {
    Approval,
    Finished,
    Failed,
}

impl AlertKind {
    fn as_str(self) -> &'static str {
        match self {
            AlertKind::Approval => "approval",
            AlertKind::Finished => "finished",
            AlertKind::Failed => "failed",
        }
    }

    fn heading(self) -> &'static str {
        match self {
            AlertKind::Approval => "Needs your approval",
            AlertKind::Finished => "Finished",
            AlertKind::Failed => "Failed",
        }
    }

    fn urgency(self) -> &'static str {
        match self {
            AlertKind::Approval | AlertKind::Failed => "high",
            AlertKind::Finished => "normal",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct AlertEvent {
    pub(super) kind: AlertKind,
    pub(super) thread_id: String,
    pub(super) mac_id: Option<String>,
    pub(super) mac_name: Option<String>,
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) walled: bool,
    pub(super) question: bool,
    pub(super) command: bool,
}

impl AlertEvent {
    fn payload(&self) -> Value {
        let title = &self.title;
        let body = if let Some(mac) = &self.mac_name {
            match self.kind {
                _ if self.walled => format!("{title} on {mac}"),
                AlertKind::Approval if self.question => format!("{title} has a question on {mac}"),
                AlertKind::Approval => format!("{title} needs your approval on {mac}"),
                AlertKind::Finished => format!("{title} is ready to read on {mac}"),
                AlertKind::Failed => format!("{title} stopped with an error on {mac}"),
            }
        } else {
            match self.kind {
                _ if self.walled => title.clone(),
                AlertKind::Approval if self.question => format!("{title} has a question"),
                AlertKind::Approval if self.command && !self.detail.is_empty() => format!("{title} wants to run {}", self.detail),
                AlertKind::Approval => format!("{title} needs your approval"),
                AlertKind::Finished => format!("{title} is ready to read"),
                AlertKind::Failed => format!("{title} stopped with an error"),
            }
        };
        let mut out = json!({"kind": self.kind.as_str(), "title": self.kind.heading(), "body": body, "thread": self.thread_id});
        if let Some(mac_id) = &self.mac_id {
            out["mac"] = json!(mac_id);
        }
        out
    }

    fn banner(&self, seq: u64) -> Value {
        json!({"seq": seq, "kind": self.kind.as_str(), "thread": self.thread_id, "title": self.title, "detail": self.detail, "command": self.command})
    }
}

#[derive(Default)]
struct AlertTracker {
    seeded: bool,
    last: HashMap<String, Status>,
}

pub(super) fn carries_credential(text: &str) -> bool {
    const MARKS: &[&str] = &[
        "authorization:", "authorization bearer", "bearer ", "cookie:", "api-key:", "password=", "passwd=", "pwd=", "secret=", "token=", "key=", "--password", "--token", "--secret", "--api-key",
    ];
    let lower = text.to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    MARKS.iter().any(|mark| lower.contains(mark))
        || words.windows(2).any(|pair| matches!(pair[0], "-u" | "--user") && pair[1].contains(':'))
        || words.iter().any(|word| match word.split_once("://") {
            Some((_, rest)) => rest.split(['/', '?', '#']).next().is_some_and(|authority| authority.contains('@')),
            None => word.split_once('@').is_some_and(|(user, _)| user.contains(':')),
        })
}

pub(super) fn clip(raw: &str) -> String {
    let clean = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if looks_secret(raw) || looks_secret(&clean) || carries_credential(&clean) {
        return String::new();
    }
    clean.chars().take(DETAIL_CHARS).collect()
}

fn first_line(text: &str) -> &str {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default()
}

fn bare_command(command: &str) -> &str {
    let Some((shell, script)) = command.split_once(" -lc ") else { return command };
    if !shell.ends_with("sh") || shell.contains(' ') {
        return command;
    }
    ['\'', '"'].iter().find_map(|&quote| script.strip_prefix(quote)?.strip_suffix(quote)).unwrap_or(script)
}

fn make_alert(t: &Thread, kind: AlertKind) -> AlertEvent {
    let name = t.captain.as_ref().map_or_else(|| clip(&t.title), |c| if c.home.is_none() { clip(&c.name) } else { String::new() });
    let title = if name.is_empty() { call_sign(&t.name) } else { name };
    let asked = (kind == AlertKind::Approval)
        .then(|| t.items.iter().rev().find(|i| matches!(i.kind, Kind::Approval { answer: None, .. })))
        .flatten();
    let question = asked.is_some_and(|i| i.text == QUESTION);
    let command = asked.is_some_and(|i| i.text == "Run a command");
    let detail = match asked {
        _ if t.walled => String::new(),
        Some(item) if question => item.questions().and_then(|q| q.first().map(|q| clip(first_line(&q.question)))).unwrap_or_default(),
        Some(item) if command => {
            let text = match item.detail.split_once('\n') {
                Some((reason, rest)) if reason.starts_with(crate::claude::NEEDS_APPROVAL) => rest,
                _ => &item.detail,
            };
            let text = text.split("\nWorking directory: ").next().unwrap_or_default();
            clip(first_line(bare_command(text)))
        }
        Some(item) => clip(first_line(&item.detail)),
        None if kind == AlertKind::Finished => clip(first_line(t.final_text.as_deref().unwrap_or_default())),
        None if kind == AlertKind::Failed => clip(first_line(t.items.iter().rev().find(|i| i.kind == Kind::Notice).map_or("", |i| &i.text))),
        None => String::new(),
    };
    AlertEvent { kind, thread_id: t.id.clone(), mac_id: None, mac_name: None, title, detail, walled: t.walled, question, command }
}

impl AlertTracker {
    fn observe(&mut self, state: &State) -> Vec<AlertEvent> {
        if !state.settings.remote {
            *self = AlertTracker::default();
            return Vec::new();
        }
        let mut alerts = Vec::new();
        let held = still_working(state);
        for t in &state.threads {
            let status = if held.contains(t.id.as_str()) { Status::Running } else { t.status };
            if self.last.get(&t.id) == Some(&status) {
                continue;
            }
            let was = self.last.insert(t.id.clone(), status);
            if !self.seeded || !worth_telling(state, t) {
                continue;
            }
            let ran = matches!(was, Some(Status::Running | Status::WaitingApproval)) && end_worth_telling(state, t);
            let kind = match status {
                Status::WaitingApproval => AlertKind::Approval,
                Status::Failed if ran => AlertKind::Failed,
                Status::Idle if ran => AlertKind::Finished,
                _ => continue,
            };
            alerts.push(make_alert(t, kind));
        }
        self.seeded = true;
        alerts
    }
}

#[derive(Default)]
struct Subs {
    owners: HashSet<String>,
    list: Vec<PushSub>,
}

pub(super) struct PushHub {
    vapid: Mutex<Option<VapidKeys>>,
    subs: Mutex<Subs>,
    tracker: Mutex<AlertTracker>,
    pending: Mutex<Vec<AlertEvent>>,
    pending_remote: Mutex<Vec<(String, AlertEvent)>>,
    held: AtomicBool,
    recent: Mutex<VecDeque<(Instant, u64, AlertEvent)>>,
    outbox: Mutex<VecDeque<String>>,
    in_flight: Mutex<HashMap<String, String>>,
    vapid_requested: AtomicBool,
}

impl PushHub {
    pub(super) fn load<'a>(store: &Store, owners: impl IntoIterator<Item = &'a str>) -> PushHub {
        let owners: HashSet<String> = owners.into_iter().map(str::to_owned).collect();
        let vapid = store.read_secret(VAPID_FILE).and_then(|raw| serde_json::from_str::<VapidKeys>(&raw).ok()).filter(|k| !k.public.is_empty() && !k.private.is_empty());
        let list = store
            .read_secret(SUBS_FILE)
            .and_then(|raw| serde_json::from_str::<Vec<PushSub>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| owners.contains(&s.token))
            .filter(|s| valid_push_endpoint(&s.endpoint) && valid_key(&s.p256dh, P256DH_CAP) && valid_key(&s.auth, AUTH_CAP))
            .take(PUSH_SUB_CAP)
            .collect();
        PushHub {
            vapid: Mutex::new(vapid),
            subs: Mutex::new(Subs { owners, list }),
            tracker: Mutex::default(),
            pending: Mutex::default(),
            pending_remote: Mutex::default(),
            held: AtomicBool::new(false),
            recent: Mutex::default(),
            outbox: Mutex::default(),
            in_flight: Mutex::default(),
            vapid_requested: AtomicBool::new(false),
        }
    }

    pub(super) fn public_key(&self) -> Option<String> {
        self.vapid.lock().unwrap().as_ref().map(|k| k.public.clone())
    }

    pub(super) fn ensure_vapid(&self) {
        if self.vapid.lock().unwrap().is_none() && !self.vapid_requested.swap(true, Ordering::Relaxed) {
            self.enqueue(json!({"vapid_gen": true}));
        }
    }

    pub(super) fn helper_gone(&self) {
        self.vapid_requested.store(false, Ordering::Relaxed);
        self.pending.lock().unwrap().clear();
        self.pending_remote.lock().unwrap().clear();
        self.outbox.lock().unwrap().clear();
        self.in_flight.lock().unwrap().clear();
    }

    pub(super) fn recent(&self) -> Value {
        let recent = self.recent.lock().unwrap();
        recent.iter().filter(|(at, ..)| at.elapsed() < BANNER_AGE).map(|(_, seq, alert)| alert.banner(*seq)).collect()
    }

    fn remember(&self, alert: &AlertEvent) {
        let mut recent = self.recent.lock().unwrap();
        let seq = recent.back().map_or_else(|| unix_now() as u64 * 1000, |(_, seq, _)| seq + 1);
        if recent.len() >= RECENT_CAP {
            recent.pop_front();
        }
        recent.push_back((Instant::now(), seq, alert.clone()));
    }

    fn enqueue(&self, value: Value) {
        let mut outbox = self.outbox.lock().unwrap();
        if outbox.len() >= OUTBOX_CAP {
            outbox.pop_front();
        }
        outbox.push_back(value.to_string());
    }

    pub(super) fn drain_commands(&self) -> Vec<String> {
        self.outbox.lock().unwrap().drain(..).collect()
    }

    /// Runs under the core lock, so it only records: nothing here may wait on a lock held across a disk write.
    pub(super) fn observe_state(&self, state: &State) {
        let alerts = self.tracker.lock().unwrap().observe(state);
        for alert in &alerts {
            self.remember(alert);
        }
        self.pending.lock().unwrap().extend(alerts);
    }

    pub(super) fn active_sub_owners(&self) -> HashSet<String> {
        let subs = self.subs.lock().unwrap();
        subs.list
            .iter()
            .filter(|s| subs.owners.contains(&s.token) && s.prefs.any())
            .map(|s| s.token.clone())
            .collect()
    }

    pub(super) fn enqueue_remote_alerts(&self, alerts: Vec<(String, AlertEvent)>) {
        if alerts.is_empty() {
            return;
        }
        let mut pending = self.pending_remote.lock().unwrap();
        let room = OUTBOX_CAP.saturating_sub(pending.len());
        pending.extend(alerts.into_iter().take(room));
    }

    /// A phone may have switched a Mac off after its alert was raised.
    pub(super) fn drop_muted_remote(&self, muted: &[(String, HashSet<String>)]) {
        self.pending_remote.lock().unwrap().retain(|(owner, alert)| {
            let Some(mac) = &alert.mac_id else { return true };
            !muted.iter().any(|(who, macs)| who == owner && macs.contains(mac))
        });
    }

    pub(super) fn drop_remote_mac(&self, mac_id: &str) {
        self.pending_remote.lock().unwrap().retain(|(_, alert)| alert.mac_id.as_deref() != Some(mac_id));
        self.outbox.lock().unwrap().retain(|line| {
            let mac = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|v| v["push"]["payload"].as_str().and_then(|p| serde_json::from_str::<Value>(p).ok()))
                .and_then(|p| p["mac"].as_str().map(str::to_owned));
            mac.as_deref() != Some(mac_id)
        });
    }

    pub(super) fn dispatch(&self, quiet: bool, still_news: impl Fn(&AlertEvent) -> bool) {
        if quiet {
            keep_newest(&mut self.pending.lock().unwrap(), |a| (a.thread_id.clone(), a.kind));
            keep_newest(&mut self.pending_remote.lock().unwrap(), |(owner, a)| (owner.clone(), a.mac_id.clone(), a.thread_id.clone(), a.kind));
            self.held.store(true, Ordering::Relaxed);
            return;
        }
        let mut alerts = std::mem::take(&mut *self.pending.lock().unwrap());
        let mut remote_alerts = std::mem::take(&mut *self.pending_remote.lock().unwrap());
        if self.held.swap(false, Ordering::Relaxed) {
            alerts.retain(&still_news);
            remote_alerts.retain(|(_, alert)| still_news(alert));
        }
        if alerts.is_empty() && remote_alerts.is_empty() {
            return;
        }
        let Some(vapid) = self.vapid.lock().unwrap().clone() else { return };
        let subs = self.subs.lock().unwrap();
        for alert in alerts {
            let payload = alert.payload().to_string();
            for sub in subs.list.iter().filter(|sub| subs.owners.contains(&sub.token) && sub.prefs.allows(alert.kind)) {
                self.queue_push(&vapid, sub, alert.kind, &payload);
            }
        }
        for (owner, alert) in remote_alerts {
            let payload = alert.payload().to_string();
            for sub in subs.list.iter().filter(|sub| sub.token == owner && subs.owners.contains(&sub.token) && sub.prefs.allows(alert.kind)) {
                self.queue_push(&vapid, sub, alert.kind, &payload);
            }
        }
    }

    fn queue_push(&self, vapid: &VapidKeys, sub: &PushSub, kind: AlertKind, payload: &str) {
        let job_id = uuid::Uuid::new_v4().simple().to_string();
        {
            let mut flight = self.in_flight.lock().unwrap();
            if flight.len() >= IN_FLIGHT_CAP {
                flight.clear();
            }
            flight.insert(job_id.clone(), sub.id.clone());
        }
        self.enqueue(json!({
            "push": {
                "id": job_id,
                "endpoint": sub.endpoint,
                "p256dh": sub.p256dh,
                "auth": sub.auth,
                "payload": payload,
                "vapidPublic": vapid.public,
                "vapidPrivate": vapid.private,
                "urgency": kind.urgency(),
                "ttl": 86400,
            }
        }));
    }

    /// Returns what to log when the helper reports a push that did not arrive.
    pub(super) fn handle_helper_line(&self, line: &str, store: &Store) -> Option<String> {
        let value = serde_json::from_str::<Value>(line).ok()?;
        if let Some(vapid_obj) = value.get("vapid").and_then(Value::as_object)
            && let (Some(public), Some(private)) = (vapid_obj.get("public").and_then(Value::as_str), vapid_obj.get("private").and_then(Value::as_str))
            && valid_key(public, P256DH_CAP)
            && valid_key(private, P256DH_CAP)
        {
            let keys = VapidKeys { public: public.to_string(), private: private.to_string() };
            let mut slot = self.vapid.lock().unwrap();
            if slot.is_none()
                && let Ok(encoded) = serde_json::to_string(&keys)
                && store.save_secret(VAPID_FILE, &encoded).is_ok()
            {
                *slot = Some(keys);
            }
        }
        if let Some(res) = value.get("push_result")
            && let (Some(job_id), Some(status)) = (res.get("id").and_then(Value::as_str), res.get("status").and_then(Value::as_u64))
        {
            let sub_id = self.in_flight.lock().unwrap().remove(job_id);
            if matches!(status, 404 | 410)
                && let Some(sub_id) = &sub_id
            {
                self.drop_sub_by_id(sub_id, store);
            }
            if !(200..300).contains(&status) {
                let who = sub_id.unwrap_or_else(|| "unknown".into());
                let why = if status == 0 { "could not be sent".into() } else { format!("was refused with status {status}") };
                return Some(format!("notification to subscription {who} {why}"));
            }
        }
        None
    }

    fn save_subs(&self, store: &Store, subs: &[PushSub]) -> Result<(), String> {
        let encoded = serde_json::to_string(subs).map_err(|e| e.to_string())?;
        store.save_secret(SUBS_FILE, &encoded)
    }

    pub(super) fn add_owner(&self, owner: &str) {
        self.subs.lock().unwrap().owners.insert(owner.to_string());
    }

    pub(super) fn revoke(&self, store: &Store, owner: &str) {
        self.pending_remote.lock().unwrap().retain(|(who, _)| who != owner);
        let mut subs = self.subs.lock().unwrap();
        subs.owners.remove(owner);
        let (gone, kept): (Vec<PushSub>, Vec<PushSub>) = std::mem::take(&mut subs.list).into_iter().partition(|s| s.token == owner);
        subs.list = kept;
        if gone.is_empty() {
            return;
        }
        self.in_flight.lock().unwrap().retain(|_, id| !gone.iter().any(|s| &s.id == id));
        self.outbox.lock().unwrap().retain(|line| {
            let endpoint = serde_json::from_str::<Value>(line).ok().and_then(|v| v["push"]["endpoint"].as_str().map(str::to_owned));
            !endpoint.is_some_and(|endpoint| gone.iter().any(|s| s.endpoint == endpoint))
        });
        let _ = self.save_subs(store, &subs.list);
    }

    fn drop_sub_by_id(&self, sub_id: &str, store: &Store) {
        let mut subs = self.subs.lock().unwrap();
        let before = subs.list.len();
        subs.list.retain(|s| s.id != sub_id);
        if subs.list.len() != before {
            let _ = self.save_subs(store, &subs.list);
        }
    }

    pub(super) fn status(&self, body: &Value, token: &str) -> Result<Value, u16> {
        let endpoint = body.get("endpoint").and_then(Value::as_str).unwrap_or("");
        if endpoint.is_empty() {
            return Ok(json!({"subscribed": false, "prefs": PushPrefs::default()}));
        }
        let id = sub_id_for(endpoint);
        let subs = self.subs.lock().unwrap();
        match subs.list.iter().find(|s| s.id == id && s.token == token) {
            Some(sub) => Ok(json!({"subscribed": true, "prefs": sub.prefs})),
            None => Ok(json!({"subscribed": false, "prefs": PushPrefs::default()})),
        }
    }

    pub(super) fn subscribe(&self, store: &Store, body: &Value, token: &str) -> Result<Value, u16> {
        let endpoint = body.get("endpoint").and_then(Value::as_str).ok_or(400u16)?;
        if !valid_push_endpoint(endpoint) {
            return Err(400);
        }
        let keys = body.get("keys").and_then(Value::as_object).ok_or(400u16)?;
        let p256dh = keys.get("p256dh").and_then(Value::as_str).ok_or(400u16)?;
        let auth = keys.get("auth").and_then(Value::as_str).ok_or(400u16)?;
        if !valid_key(p256dh, P256DH_CAP) || !valid_key(auth, AUTH_CAP) {
            return Err(400);
        }
        let prefs = match body.get("prefs") {
            Some(v) if !v.is_null() => PushPrefs::default().merge(v)?,
            _ => PushPrefs::default(),
        };
        let id = sub_id_for(endpoint);
        let mut subs = self.subs.lock().unwrap();
        if !subs.owners.contains(token) {
            return Err(401);
        }
        let updated = if let Some(existing) = subs.list.iter_mut().find(|s| s.id == id) {
            if existing.token != token && (!same(existing.p256dh.as_bytes(), p256dh.as_bytes()) || !same(existing.auth.as_bytes(), auth.as_bytes())) {
                return Err(409);
            }
            existing.endpoint = endpoint.to_string();
            existing.p256dh = p256dh.to_string();
            existing.auth = auth.to_string();
            existing.token = token.to_string();
            if body.get("prefs").is_some_and(|v| !v.is_null()) {
                existing.prefs = prefs;
            }
            existing.prefs
        } else {
            if subs.list.len() >= PUSH_SUB_CAP {
                return Err(409);
            }
            subs.list.push(PushSub { id, endpoint: endpoint.to_string(), p256dh: p256dh.to_string(), auth: auth.to_string(), prefs, token: token.to_string() });
            prefs
        };
        self.save_subs(store, &subs.list).map_err(|_| 500u16)?;
        Ok(json!({"subscribed": true, "prefs": updated}))
    }

    pub(super) fn update_prefs(&self, store: &Store, body: &Value, token: &str) -> Result<Value, u16> {
        let endpoint = body.get("endpoint").and_then(Value::as_str).ok_or(400u16)?;
        let patch = body.get("prefs").ok_or(400u16)?;
        let id = sub_id_for(endpoint);
        let mut subs = self.subs.lock().unwrap();
        let Some(existing) = subs.list.iter_mut().find(|s| s.id == id && s.token == token) else { return Err(404) };
        let next = existing.prefs.merge(patch)?;
        existing.prefs = next;
        self.save_subs(store, &subs.list).map_err(|_| 500u16)?;
        Ok(json!({"prefs": next}))
    }

    pub(super) fn unsubscribe(&self, store: &Store, body: &Value, token: &str) -> Result<Value, u16> {
        let endpoint = body.get("endpoint").and_then(Value::as_str).ok_or(400u16)?;
        let id = sub_id_for(endpoint);
        let mut subs = self.subs.lock().unwrap();
        let before = subs.list.len();
        subs.list.retain(|s| s.id != id || s.token != token);
        if subs.list.len() != before {
            self.save_subs(store, &subs.list).map_err(|_| 500u16)?;
        }
        Ok(json!({"subscribed": false}))
    }
}

fn keep_newest<T, K: Eq + std::hash::Hash>(list: &mut Vec<T>, key: impl Fn(&T) -> K) {
    let mut seen = HashSet::new();
    list.reverse();
    list.retain(|alert| seen.insert(key(alert)));
    list.truncate(OUTBOX_CAP);
    list.reverse();
}

fn sub_id_for(endpoint: &str) -> String {
    fingerprint(endpoint).chars().take(16).collect()
}

fn valid_key(raw: &str, max_len: usize) -> bool {
    !raw.is_empty() && raw.len() <= max_len && raw.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'='))
}

fn valid_push_endpoint(raw: &str) -> bool {
    if raw.len() > ENDPOINT_CAP || raw.bytes().any(|b| b <= b' ' || b >= 0x7f) {
        return false;
    }
    let Some(rest) = raw.strip_prefix("https://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    if !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return false;
    }
    let host = host.to_ascii_lowercase();
    ["web.push.apple.com", "fcm.googleapis.com", "updates.push.services.mozilla.com"].contains(&host.as_str())
        || [".push.apple.com", ".push.services.mozilla.com", ".notify.windows.com"]
            .iter()
            .any(|suffix| host.strip_suffix(suffix).is_some_and(|sub| !sub.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::{TestDir, thread};

    #[test]
    fn endpoint_allowlist_accepts_known_push_hosts_and_rejects_others() {
        for ok in [
            "https://web.push.apple.com/QAbc123",
            "https://sg-in-f188.push.apple.com/test",
            "https://fcm.googleapis.com/fcm/send/abc",
            "https://updates.push.services.mozilla.com/wpush/v2/abc",
            "https://wns2-bl2p.notify.windows.com/w/?token=abc",
            "https://fcm.googleapis.com:443/fcm/send/abc",
        ] {
            assert!(valid_push_endpoint(ok), "expected allowed: {ok}");
        }
        for bad in [
            "",
            "http://fcm.googleapis.com/fcm/send/abc",
            "https://user:pass@fcm.googleapis.com/fcm/send/abc",
            "https://fcm.googleapis.com:8443/fcm/send/abc",
            "https://fcm.googleapis.com.evil.com/x",
            "https://evil-fcm.googleapis.com/x",
            "https://127.0.0.1/x",
            "https://[::1]/x",
            "https://localhost/x",
            "https://push.apple.com/x",
            "https://.notify.windows.com/x",
            "https://fcm.googleapis.com./x",
            "https://fcm.googleapis.com/has space",
        ] {
            assert!(!valid_push_endpoint(bad), "expected rejected: {bad}");
        }
        let long = format!("https://fcm.googleapis.com/{}", "a".repeat(ENDPOINT_CAP));
        assert!(!valid_push_endpoint(&long));
    }

    #[test]
    fn subscriptions_enforce_cap_field_sizes_410_drop_and_reset_clear() {
        let dir = TestDir::new();
        let store = Store::open(dir.0.clone());
        let hub = PushHub::load(&store, ["T"]);
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": "https://evil.example/x", "keys": {"p256dh": "abc", "auth": "def"}}), "T"), Err(400));
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": "https://fcm.googleapis.com/1", "keys": {"p256dh": "a".repeat(P256DH_CAP + 1), "auth": "def"}}), "T"), Err(400));
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": "https://fcm.googleapis.com/1", "keys": {"p256dh": "abc", "auth": "bad space"}}), "T"), Err(400));

        for i in 0..PUSH_SUB_CAP {
            let ep = format!("https://fcm.googleapis.com/fcm/send/{i}");
            assert_eq!(hub.subscribe(&store, &json!({"endpoint": ep, "keys": {"p256dh": "abc_123", "auth": "xyz-789"}}), "T").unwrap()["subscribed"], true);
        }
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": "https://fcm.googleapis.com/fcm/send/extra", "keys": {"p256dh": "abc", "auth": "def"}}), "T"), Err(409));

        let first = "https://fcm.googleapis.com/fcm/send/0";
        let updated = hub.update_prefs(&store, &json!({"endpoint": first, "prefs": {"finished": false}}), "T").unwrap();
        assert_eq!(updated["prefs"], json!({"approval": true, "finished": false, "failed": true}));
        let st = hub.status(&json!({"endpoint": first}), "T").unwrap();
        assert_eq!((st["subscribed"].as_bool(), st["prefs"]["finished"].as_bool()), (Some(true), Some(false)));

        let reloaded = PushHub::load(&store, ["T"]);
        assert_eq!(reloaded.status(&json!({"endpoint": first}), "T").unwrap()["prefs"]["finished"], false);

        let sub_id = sub_id_for(first);
        reloaded.in_flight.lock().unwrap().insert("job-gone".into(), sub_id);
        reloaded.handle_helper_line(r#"{"push_result":{"id":"job-gone","status":410}}"#, &store);
        assert_eq!(reloaded.status(&json!({"endpoint": first}), "T").unwrap()["subscribed"], false);

        reloaded.revoke(&store, "T");
        assert_eq!(reloaded.subs.lock().unwrap().list.len(), 0);
        assert_eq!(PushHub::load(&store, ["T"]).subs.lock().unwrap().list.len(), 0);
    }

    #[test]
    fn a_revoked_token_keeps_no_subscription_and_cannot_add_one() {
        let dir = TestDir::new();
        let store = Store::open(dir.0.clone());
        let hub = PushHub::load(&store, ["old"]);
        let sub = json!({"endpoint": "https://web.push.apple.com/a", "keys": {"p256dh": "abc", "auth": "def"}});
        hub.subscribe(&store, &sub, "old").unwrap();
        let unrevoked = store.read_secret(SUBS_FILE).unwrap();
        assert!(PushHub::load(&store, ["new"]).subs.lock().unwrap().list.is_empty());

        hub.revoke(&store, "old");
        assert_eq!(hub.subscribe(&store, &sub, "old"), Err(401));
        assert!(hub.subs.lock().unwrap().list.is_empty());
        store.save_secret(SUBS_FILE, &unrevoked).unwrap();
        assert!(PushHub::load(&store, ["new"]).subs.lock().unwrap().list.is_empty());
        assert_eq!(PushHub::load(&store, ["old"]).subs.lock().unwrap().list.len(), 1);
    }

    #[test]
    fn refused_and_unsent_pushes_are_reported() {
        let dir = TestDir::new();
        let store = Store::open(dir.0.clone());
        let hub = PushHub::load(&store, ["T"]);
        let report = |status: u16| hub.handle_helper_line(&format!(r#"{{"push_result":{{"id":"j","status":{status}}}}}"#), &store);
        assert_eq!(report(201), None);
        assert_eq!(report(403).as_deref(), Some("notification to subscription unknown was refused with status 403"));
        assert_eq!(report(0).as_deref(), Some("notification to subscription unknown could not be sent"));
    }

    #[test]
    fn credentials_are_recognised_without_hiding_ordinary_text() {
        for secret in [
            "PGPASSWORD=hunter2 psql -h db",
            "curl -H 'Authorization: Basic aGk6dGhlcmU=' https://x.test",
            "curl -H \"X: Bearer abc.def\" https://x.test",
            "curl -u admin:hunter2 https://x.test",
            "git clone https://me:hunter2@github.com/a/b",
            "git clone https://token123@github.com/a/b",
            "rsync me:hunter2@host:/srv .",
            "AWS_SECRET_ACCESS_KEY=abc aws s3 ls",
            "tool --api-key abc123",
        ] {
            assert_eq!(clip(secret), "", "{secret}");
        }
        for plain in ["cargo test --locked", "ssh git@github.com", "open https://example.com/a@b", "Fix the password reset page", "git push -u origin main"] {
            assert_eq!(clip(plain), plain);
        }
    }

    #[test]
    fn goals_and_leads_finish_only_when_the_whole_task_does() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.remote = true);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&id));
        let mut tracker = AlertTracker::default();
        let mut observe = || tracker.observe(&core.lock()).into_iter().map(|a| (a.kind, a.thread_id)).collect::<Vec<_>>();
        let finished = vec![(AlertKind::Finished, id.clone())];
        observe();

        core.edit(&id, |t| t.status = Status::Running);
        observe();
        core.edit(&id, |t| (t.status, t.harness.measuring) = (Status::Idle, true));
        assert!(observe().is_empty());
        core.edit(&id, |t| t.harness.measuring = false);
        assert_eq!(observe(), finished);

        core.edit(&id, |t| {
            (t.status, t.harness.measuring) = (Status::Idle, true);
            t.items.push(Item::new(Kind::Notice, crate::core::MEASURING));
        });
        observe();
        core.stop(&id);
        core.update(|_| {});
        assert!(observe().is_empty());

        core.edit(&id, |t| {
            t.status = Status::Running;
            t.items.push(Item::new(Kind::Assistant, "started a worker"));
        });
        core.edit(&worker, |t| t.status = Status::Running);
        observe();
        core.edit(&id, |t| (t.status, t.harness.awaiting) = (Status::Idle, vec![worker.clone()]));
        assert!(observe().is_empty());
        core.update(|st| st.settling.insert(worker.clone()));
        core.edit(&worker, |t| t.status = Status::Idle);
        assert!(observe().is_empty());
        core.update(|st| st.settling.remove(&worker));
        assert_eq!(observe(), finished);

        core.edit(&id, |t| t.status = Status::Running);
        observe();
        core.edit(&id, |t| (t.status, t.harness.awaiting, t.harness.jobs) = (Status::Idle, vec![], vec![worker.clone()]));
        assert!(observe().is_empty());
        core.edit(&id, |t| t.harness.jobs.clear());
        assert_eq!(observe(), finished);
    }

    fn ask(core: &crate::core::Core, id: &str, text: &str, detail: String) {
        core.edit(id, |t| {
            t.status = Status::WaitingApproval;
            let mut item = Item::new(Kind::Approval { request: "r".into(), answer: None }, text);
            item.detail = detail;
            t.items = vec![item];
        });
    }

    #[test]
    fn events_become_alerts_without_secrets_walled_detail_side_chats_or_finished_workers() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.remote = true);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let side = core.open_side_chat(&id).unwrap();
        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&id));
        core.edit(&id, |t| t.title = "Add CSV export".into());

        let mut tracker = AlertTracker::default();
        let mut observe = || tracker.observe(&core.lock());
        assert!(observe().is_empty());

        ask(&core, &id, "Run a command", format!("{}publishes\ncargo publish --dry-run", crate::claude::NEEDS_APPROVAL));
        let alerts = observe();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].payload(), json!({"kind": "approval", "title": "Needs your approval", "body": "Add CSV export wants to run cargo publish --dry-run", "thread": id}));
        assert!(observe().is_empty());

        core.edit(&id, |t| t.status = Status::Running);
        observe();
        ask(&core, &id, "Run a command", "/bin/zsh -lc 'cargo test'\nWorking directory: /tmp".into());
        assert_eq!(observe()[0].detail, "cargo test");

        core.edit(&id, |t| t.status = Status::Running);
        observe();
        ask(&core, &id, QUESTION, r#"[{"id":"0","question":"Which format?","options":[],"multi":false}]"#.into());
        let question = observe().remove(0);
        assert_eq!((question.detail.as_str(), question.payload()["body"].as_str()), ("Which format?", Some("Add CSV export has a question")));

        ask(&core, &side, "Run a command", "ls".into());
        assert!(observe().is_empty());
        ask(&core, &worker, "Run a command", "ls".into());
        assert_eq!(observe().len(), 1);
        core.edit(&worker, |t| t.status = Status::Idle);
        assert!(observe().is_empty());

        core.edit(&id, |t| (t.status, t.final_text) = (Status::Idle, Some("\nExport is in.\nMore".into())));
        let done = observe().remove(0);
        assert_eq!((done.kind, done.detail.as_str(), done.payload()["body"].as_str()), (AlertKind::Finished, "Export is in.", Some("Add CSV export is ready to read")));

        core.edit(&id, |t| t.status = Status::Running);
        observe();
        core.edit(&id, |t| (t.status, t.last_turn_stopped) = (Status::Idle, true));
        assert!(observe().is_empty());

        core.edit(&id, |t| t.status = Status::Running);
        observe();
        core.edit(&id, |t| {
            t.status = Status::Failed;
            t.items = vec![Item::new(Kind::Notice, "key sk-ant-abc123 was rejected")];
        });
        let failed = observe().remove(0);
        assert_eq!((failed.kind, failed.detail.as_str()), (AlertKind::Failed, ""));

        core.edit(&id, |t| (t.status, t.walled) = (Status::Running, true));
        observe();
        ask(&core, &id, "Run a command", "cat private".into());
        let walled = observe().remove(0);
        assert_eq!((walled.detail.as_str(), walled.payload()["body"].as_str()), ("", Some("Add CSV export")));

        core.edit(&id, |t| (t.status, t.captain) = (Status::Running, Some(crate::state::Captain { name: "Pinch".into(), home: Some("global".into()), ..Default::default() })));
        observe();
        ask(&core, &id, "Run a command", "cat private".into());
        let job = observe().remove(0);
        assert_eq!(job.title, crate::state::call_sign(&core.lock().thread(&id).unwrap().name));

        assert_eq!(clip(&format!("{} ghp_1234567890abcdef", "x".repeat(120))), "");
        assert_eq!(clip(&"a".repeat(200)).chars().count(), DETAIL_CHARS);
    }

    #[test]
    fn a_subscription_gets_only_the_kinds_it_asked_for() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.remote = true);
        let hub = PushHub::load(&core.store, ["T"]);
        hub.handle_helper_line(r#"{"vapid":{"public":"PUB","private":"PRIV"}}"#, &core.store);
        hub.subscribe(&core.store, &json!({"endpoint": "https://web.push.apple.com/a", "keys": {"p256dh": "abc", "auth": "def"}, "prefs": {"finished": false}}), "T").unwrap();
        hub.observe_state(&core.lock());
        core.edit(&id, |t| t.status = Status::Running);
        hub.observe_state(&core.lock());
        core.edit(&id, |t| t.status = Status::Idle);
        hub.observe_state(&core.lock());
        hub.dispatch(false, |_| true);
        assert!(hub.drain_commands().is_empty());
        core.edit(&id, |t| t.status = Status::Failed);
        core.edit(&id, |t| t.status = Status::Running);
        hub.observe_state(&core.lock());
        core.edit(&id, |t| t.status = Status::Failed);
        hub.observe_state(&core.lock());
        assert!(hub.drain_commands().is_empty());
        hub.dispatch(false, |_| true);
        let sent = hub.drain_commands();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].starts_with("{\"push\"") && sent[0].contains("stopped with an error"), "{}", sent[0]);
        assert_eq!(hub.recent().as_array().unwrap().len(), 2);
    }

    #[test]
    fn the_phone_waits_while_leo_is_in_use_and_gets_only_what_is_still_news() {
        let dir = TestDir::new();
        let (core, read) = thread(&dir);
        core.update(|st| st.settings.remote = true);
        let project = core.lock().thread(&read).unwrap().project.clone();
        let [unread, asking, answered] = [(); 3].map(|_| core.new_thread(&project, Provider::Claude, "default", None));
        let hub = PushHub::load(&core.store, ["T"]);
        hub.handle_helper_line(r#"{"vapid":{"public":"PUB","private":"PRIV"}}"#, &core.store);
        hub.subscribe(&core.store, &json!({"endpoint": "https://web.push.apple.com/a", "keys": {"p256dh": "abc", "auth": "def"}}), "T").unwrap();
        let set = |id: &str, status: Status| {
            core.edit(id, |t| {
                t.turn += u64::from(status == Status::Running);
                t.status = status;
            });
            hub.observe_state(&core.lock());
        };
        let tick = || {
            hub.dispatch(core.in_use(), |a| crate::core::still_news(&core.lock(), &a.thread_id, a.kind == AlertKind::Approval));
            hub.drain_commands()
        };
        hub.observe_state(&core.lock());
        core.note_use(true, false);
        for id in [&read, &unread, &asking, &answered] {
            set(id, Status::Running);
        }
        for id in [&asking, &answered] {
            set(id, Status::WaitingApproval);
        }
        for _ in 0..2 {
            for id in [&read, &unread] {
                set(id, Status::Running);
                set(id, Status::Idle);
            }
        }
        assert!(tick().is_empty());
        assert_eq!(hub.pending.lock().unwrap().len(), 4, "one per thread and kind");
        core.mark_seen(&read);
        set(&answered, Status::Running);
        assert!(tick().is_empty());

        core.note_use(false, false);
        let sent = tick();
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!([&unread, &asking].into_iter().all(|id| sent.iter().any(|line| line.contains(id.as_str()))));
        assert!(tick().is_empty());

        set(&answered, Status::Idle);
        assert_eq!(tick().len(), 1, "in another app it is sent at once");
    }

    #[test]
    fn vapid_keys_persist_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let store = Store::open(dir.0.clone());
        let hub = PushHub::load(&store, ["T"]);
        hub.handle_helper_line(r#"{"vapid":{"public":"PUB_KEY_123","private":"PRIV_KEY_456"}}"#, &store);
        assert_eq!(hub.public_key().as_deref(), Some("PUB_KEY_123"));
        let mode = std::fs::metadata(store.dir().join("mcp").join(VAPID_FILE)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(PushHub::load(&store, ["T"]).public_key().as_deref(), Some("PUB_KEY_123"));
    }

    #[test]
    fn subscribe_refuses_takeover_with_different_keys_but_allows_same_keys() {
        let dir = TestDir::new();
        let store = Store::open(dir.0.clone());
        let hub = PushHub::load(&store, ["A", "B"]);
        let ep = "https://web.push.apple.com/shared";
        hub.subscribe(&store, &json!({"endpoint": ep, "keys": {"p256dh": "p1", "auth": "a1"}}), "A").unwrap();
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": ep, "keys": {"p256dh": "p2", "auth": "a1"}}), "B"), Err(409));
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": ep, "keys": {"p256dh": "p1", "auth": "a2"}}), "B"), Err(409));
        assert_eq!(hub.status(&json!({"endpoint": ep}), "A").unwrap()["subscribed"], true);
        assert_eq!(hub.status(&json!({"endpoint": ep}), "B").unwrap()["subscribed"], false);

        assert_eq!(hub.subscribe(&store, &json!({"endpoint": ep, "keys": {"p256dh": "p1", "auth": "a1"}}), "B").unwrap()["subscribed"], true);
        assert_eq!(hub.status(&json!({"endpoint": ep}), "A").unwrap()["subscribed"], false);
        assert_eq!(hub.status(&json!({"endpoint": ep}), "B").unwrap()["subscribed"], true);
    }
}

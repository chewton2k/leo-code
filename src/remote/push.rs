use super::fingerprint;
use crate::memory::looks_secret;
use crate::state::*;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;

const VAPID_FILE: &str = "push-vapid";
const SUBS_FILE: &str = "push-subs";
pub(super) const PUSH_SUB_CAP: usize = 16;
const ENDPOINT_CAP: usize = 2048;
const P256DH_CAP: usize = 256;
const AUTH_CAP: usize = 64;
const DETAIL_CHARS: usize = 120;
const OUTBOX_CAP: usize = 64;
const IN_FLIGHT_CAP: usize = 128;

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
    fn allows(self, kind: AlertKind) -> bool {
        match kind {
            AlertKind::Approval => self.approval,
            AlertKind::Finished => self.finished,
            AlertKind::Failed => self.failed,
        }
    }

    fn from_value(value: &Value) -> Result<PushPrefs, u16> {
        let obj = value.as_object().ok_or(400u16)?;
        let approval = obj.get("approval").and_then(Value::as_bool).unwrap_or(true);
        let finished = obj.get("finished").and_then(Value::as_bool).unwrap_or(true);
        let failed = obj.get("failed").and_then(Value::as_bool).unwrap_or(true);
        Ok(PushPrefs { approval, finished, failed })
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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum AlertKind {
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
    pub kind: AlertKind,
    pub thread_id: String,
    pub title: String,
    pub detail: String,
    pub walled: bool,
    pub question: bool,
}

impl AlertEvent {
    pub(super) fn payload(&self) -> Value {
        let body = if self.walled {
            self.title.clone()
        } else {
            match self.kind {
                AlertKind::Approval if self.question => format!("{} has a question", self.title),
                AlertKind::Approval if !self.detail.is_empty() => format!("{} wants to run {}", self.title, self.detail),
                AlertKind::Approval => format!("{} needs your approval", self.title),
                AlertKind::Finished => format!("{} is ready to read", self.title),
                AlertKind::Failed => format!("{} stopped with an error", self.title),
            }
        };
        json!({
            "kind": self.kind.as_str(),
            "title": self.kind.heading(),
            "body": body,
            "thread": self.thread_id,
        })
    }
}

#[derive(Default)]
struct AlertTracker {
    seeded: bool,
    busy: HashSet<String>,
    waiting: HashSet<String>,
    stopping: HashSet<String>,
}

fn eligible(state: &State, t: &Thread) -> bool {
    !state.in_side_chat(t) && !t.is_worker() && !state.muted(t) && !t.archived && state.place(t).is_some_and(|(_, closed)| !closed)
}

fn sanitize_title(t: &Thread) -> String {
    let raw = if t.title.is_empty() { call_sign(&t.name) } else { t.title.clone() };
    let clean: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() || looks_secret(&raw) || looks_secret(&clean) {
        call_sign(&t.name)
    } else {
        clean.chars().take(DETAIL_CHARS).collect()
    }
}

fn sanitize_detail(raw: &str) -> String {
    if looks_secret(raw) {
        return String::new();
    }
    let clean: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() || looks_secret(&clean) {
        return String::new();
    }
    clean.chars().take(DETAIL_CHARS).collect()
}

fn approval_detail(t: &Thread) -> (bool, String) {
    let Some(item) = t.items.iter().rev().find(|i| matches!(i.kind, Kind::Approval { answer: None, .. })) else {
        return (false, String::new());
    };
    if item.text == QUESTION {
        return (true, String::new());
    }
    if t.walled {
        return (false, String::new());
    }
    let raw = if let Some(rest) = item.detail.strip_prefix(crate::claude::NEEDS_APPROVAL) {
        rest.split_once('\n').map_or("", |(_, cmd)| cmd).lines().next().unwrap_or("")
    } else if !item.detail.is_empty() {
        item.detail.lines().next().unwrap_or("")
    } else {
        &item.text
    };
    (false, sanitize_detail(raw))
}

fn make_alert(t: &Thread, kind: AlertKind) -> AlertEvent {
    let title = sanitize_title(t);
    let (question, detail) = match kind {
        AlertKind::Approval => approval_detail(t),
        AlertKind::Finished | AlertKind::Failed => (false, String::new()),
    };
    AlertEvent { kind, thread_id: t.id.clone(), title, detail: if t.walled { String::new() } else { detail }, walled: t.walled, question }
}

impl AlertTracker {
    fn observe(&mut self, state: &State) -> Vec<AlertEvent> {
        let mut next_busy = HashSet::new();
        let mut next_waiting = HashSet::new();
        let mut next_stopping = HashSet::new();
        for t in &state.threads {
            if t.busy() {
                next_busy.insert(t.id.clone());
            }
            if t.status == Status::WaitingApproval {
                next_waiting.insert(t.id.clone());
            }
            if t.status == Status::Stopping {
                next_stopping.insert(t.id.clone());
            }
        }
        if !self.seeded {
            self.seeded = true;
            self.busy = next_busy;
            self.waiting = next_waiting;
            self.stopping = next_stopping;
            return Vec::new();
        }
        let mut alerts = Vec::new();
        for id in self.busy.difference(&next_busy) {
            let Some(t) = state.thread(id).filter(|t| eligible(state, t)) else { continue };
            let stopped = self.stopping.contains(id)
                || t.last_turn_stopped
                || t.items.last().is_some_and(|i| i.kind == Kind::Notice && i.text == "Stopped");
            if t.status == Status::Failed {
                alerts.push(make_alert(t, AlertKind::Failed));
            } else if t.status == Status::Idle && !stopped {
                alerts.push(make_alert(t, AlertKind::Finished));
            }
        }
        for id in next_waiting.difference(&self.waiting) {
            let Some(t) = state.thread(id).filter(|t| eligible(state, t)) else { continue };
            alerts.push(make_alert(t, AlertKind::Approval));
        }
        self.busy = next_busy;
        self.waiting = next_waiting;
        self.stopping = next_stopping;
        alerts
    }
}

pub(super) struct PushHub {
    vapid: Mutex<Option<VapidKeys>>,
    subs: Mutex<Vec<PushSub>>,
    tracker: Mutex<AlertTracker>,
    outbox: Mutex<VecDeque<String>>,
    in_flight: Mutex<HashMap<String, String>>,
    vapid_requested: Mutex<bool>,
}

impl PushHub {
    pub(super) fn load(store: &Store) -> PushHub {
        let vapid = store.read_secret(VAPID_FILE).and_then(|raw| serde_json::from_str::<VapidKeys>(&raw).ok()).filter(|k| !k.public.is_empty() && !k.private.is_empty());
        let subs = store
            .read_secret(SUBS_FILE)
            .and_then(|raw| serde_json::from_str::<Vec<PushSub>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| valid_push_endpoint(&s.endpoint) && valid_key(&s.p256dh, P256DH_CAP) && valid_key(&s.auth, AUTH_CAP))
            .take(PUSH_SUB_CAP)
            .collect();
        PushHub {
            vapid: Mutex::new(vapid),
            subs: Mutex::new(subs),
            tracker: Mutex::new(AlertTracker::default()),
            outbox: Mutex::new(VecDeque::new()),
            in_flight: Mutex::new(HashMap::new()),
            vapid_requested: Mutex::new(false),
        }
    }

    pub(super) fn public_key(&self) -> Option<String> {
        self.vapid.lock().unwrap().as_ref().map(|k| k.public.clone())
    }

    pub(super) fn ensure_vapid(&self) {
        if self.vapid.lock().unwrap().is_some() {
            return;
        }
        let mut asked = self.vapid_requested.lock().unwrap();
        if !*asked {
            *asked = true;
            self.enqueue(json!({"vapid_gen": true}));
        }
    }

    pub(super) fn reset_vapid_request(&self) {
        *self.vapid_requested.lock().unwrap() = false;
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

    pub(super) fn observe_state(&self, state: &State, https_host: Option<&str>) {
        let alerts = self.tracker.lock().unwrap().observe(state);
        if !state.settings.remote || alerts.is_empty() {
            return;
        }
        let Some(vapid) = self.vapid.lock().unwrap().clone() else { return };
        let subs = self.subs.lock().unwrap().clone();
        if subs.is_empty() {
            return;
        }
        let subscriber = https_host.map(|h| format!("https://{h}")).unwrap_or_else(|| "notifications@leocode.app".to_string());
        for alert in alerts {
            let payload = alert.payload().to_string();
            for sub in &subs {
                if !sub.prefs.allows(alert.kind) || !valid_push_endpoint(&sub.endpoint) {
                    continue;
                }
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
                        "subscriber": subscriber,
                        "urgency": alert.kind.urgency(),
                        "ttl": 86400,
                    }
                }));
            }
        }
    }

    pub(super) fn handle_helper_line(&self, line: &str, store: &Store) {
        let Ok(value) = serde_json::from_str::<Value>(line) else { return };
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
                && let Some(sub_id) = sub_id
            {
                self.drop_sub_by_id(&sub_id, store);
            }
        }
    }

    fn save_subs(&self, store: &Store, subs: &[PushSub]) -> Result<(), String> {
        let encoded = serde_json::to_string(subs).map_err(|e| e.to_string())?;
        store.save_secret(SUBS_FILE, &encoded)
    }

    pub(super) fn clear_subs(&self, store: &Store) {
        let mut subs = self.subs.lock().unwrap();
        subs.clear();
        self.in_flight.lock().unwrap().clear();
        let _ = self.save_subs(store, &subs);
    }

    fn drop_sub_by_id(&self, sub_id: &str, store: &Store) {
        let mut subs = self.subs.lock().unwrap();
        let before = subs.len();
        subs.retain(|s| s.id != sub_id);
        if subs.len() != before {
            let _ = self.save_subs(store, &subs);
        }
    }

    pub(super) fn status(&self, body: &Value) -> Result<Value, u16> {
        let endpoint = body.get("endpoint").and_then(Value::as_str).unwrap_or("");
        if endpoint.is_empty() {
            return Ok(json!({"subscribed": false, "prefs": PushPrefs::default()}));
        }
        let id = sub_id_for(endpoint);
        let subs = self.subs.lock().unwrap();
        match subs.iter().find(|s| s.id == id) {
            Some(sub) => Ok(json!({"subscribed": true, "prefs": sub.prefs})),
            None => Ok(json!({"subscribed": false, "prefs": PushPrefs::default()})),
        }
    }

    pub(super) fn subscribe(&self, store: &Store, body: &Value) -> Result<Value, u16> {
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
            Some(v) if !v.is_null() => PushPrefs::from_value(v)?,
            _ => PushPrefs::default(),
        };
        let id = sub_id_for(endpoint);
        let mut subs = self.subs.lock().unwrap();
        let updated = if let Some(existing) = subs.iter_mut().find(|s| s.id == id) {
            existing.endpoint = endpoint.to_string();
            existing.p256dh = p256dh.to_string();
            existing.auth = auth.to_string();
            if body.get("prefs").is_some_and(|v| !v.is_null()) {
                existing.prefs = prefs;
            }
            existing.prefs
        } else {
            if subs.len() >= PUSH_SUB_CAP {
                return Err(409);
            }
            subs.push(PushSub { id, endpoint: endpoint.to_string(), p256dh: p256dh.to_string(), auth: auth.to_string(), prefs });
            prefs
        };
        self.save_subs(store, &subs).map_err(|_| 500u16)?;
        Ok(json!({"subscribed": true, "prefs": updated}))
    }

    pub(super) fn update_prefs(&self, store: &Store, body: &Value) -> Result<Value, u16> {
        let endpoint = body.get("endpoint").and_then(Value::as_str).ok_or(400u16)?;
        let patch = body.get("prefs").ok_or(400u16)?;
        let id = sub_id_for(endpoint);
        let mut subs = self.subs.lock().unwrap();
        let Some(existing) = subs.iter_mut().find(|s| s.id == id) else { return Err(404) };
        let next = existing.prefs.merge(patch)?;
        existing.prefs = next;
        self.save_subs(store, &subs).map_err(|_| 500u16)?;
        Ok(json!({"prefs": next}))
    }

    pub(super) fn unsubscribe(&self, store: &Store, body: &Value) -> Result<Value, u16> {
        let endpoint = body.get("endpoint").and_then(Value::as_str).ok_or(400u16)?;
        let id = sub_id_for(endpoint);
        let mut subs = self.subs.lock().unwrap();
        let before = subs.len();
        subs.retain(|s| s.id != id);
        if subs.len() != before {
            self.save_subs(store, &subs).map_err(|_| 500u16)?;
        }
        Ok(json!({"subscribed": false}))
    }
}

fn sub_id_for(endpoint: &str) -> String {
    fingerprint(endpoint).chars().take(16).collect()
}

pub(super) fn valid_key(raw: &str, max_len: usize) -> bool {
    !raw.is_empty() && raw.len() <= max_len && raw.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'='))
}

pub(super) fn valid_push_endpoint(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > ENDPOINT_CAP {
        return false;
    }
    if raw.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return false;
    }
    let Some(rest) = raw.strip_prefix("https://").or_else(|| {
        (raw.len() >= 8 && raw[..8].eq_ignore_ascii_case("https://")).then(|| &raw[8..])
    }) else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.starts_with('[') {
        return false;
    }
    let host = match authority.split_once(':') {
        Some((h, "443")) => h,
        Some(_) => return false,
        None => authority,
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty() || host.ends_with('.') || host.parse::<IpAddr>().is_ok() {
        return false;
    }
    host == "web.push.apple.com"
        || host.strip_suffix(".push.apple.com").is_some_and(|p| !p.is_empty())
        || host == "fcm.googleapis.com"
        || host == "updates.push.services.mozilla.com"
        || host.strip_suffix(".push.services.mozilla.com").is_some_and(|p| !p.is_empty())
        || host.strip_suffix(".notify.windows.com").is_some_and(|p| !p.is_empty())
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
        let hub = PushHub::load(&store);
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": "https://evil.example/x", "keys": {"p256dh": "abc", "auth": "def"}})), Err(400));
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": "https://fcm.googleapis.com/1", "keys": {"p256dh": "a".repeat(P256DH_CAP + 1), "auth": "def"}})), Err(400));
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": "https://fcm.googleapis.com/1", "keys": {"p256dh": "abc", "auth": "bad space"}})), Err(400));

        for i in 0..PUSH_SUB_CAP {
            let ep = format!("https://fcm.googleapis.com/fcm/send/{i}");
            assert_eq!(hub.subscribe(&store, &json!({"endpoint": ep, "keys": {"p256dh": "abc_123", "auth": "xyz-789"}})).unwrap()["subscribed"], true);
        }
        assert_eq!(hub.subscribe(&store, &json!({"endpoint": "https://fcm.googleapis.com/fcm/send/extra", "keys": {"p256dh": "abc", "auth": "def"}})), Err(409));

        let first = "https://fcm.googleapis.com/fcm/send/0";
        let updated = hub.update_prefs(&store, &json!({"endpoint": first, "prefs": {"finished": false}})).unwrap();
        assert_eq!(updated["prefs"], json!({"approval": true, "finished": false, "failed": true}));
        let st = hub.status(&json!({"endpoint": first})).unwrap();
        assert_eq!((st["subscribed"].as_bool(), st["prefs"]["finished"].as_bool()), (Some(true), Some(false)));

        let reloaded = PushHub::load(&store);
        assert_eq!(reloaded.status(&json!({"endpoint": first})).unwrap()["prefs"]["finished"], false);

        let sub_id = sub_id_for(first);
        reloaded.in_flight.lock().unwrap().insert("job-gone".into(), sub_id);
        reloaded.handle_helper_line(r#"{"push_result":{"id":"job-gone","status":410}}"#, &store);
        assert_eq!(reloaded.status(&json!({"endpoint": first})).unwrap()["subscribed"], false);

        reloaded.clear_subs(&store);
        assert_eq!(reloaded.subs.lock().unwrap().len(), 0);
        assert_eq!(PushHub::load(&store).subs.lock().unwrap().len(), 0);
    }

    #[test]
    fn event_mapping_filters_secrets_walls_side_chats_and_workers() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let side = core.open_side_chat(&id).unwrap();
        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&side));
        let top_worker = core.new_thread(&project, Provider::Claude, "default", Some(&id));

        let mut tracker = AlertTracker::default();
        assert!(tracker.observe(&core.lock()).is_empty());

        core.edit(&id, |t| {
            t.title = "Add CSV export".into();
            t.status = Status::WaitingApproval;
            let mut item = Item::new(Kind::Approval { request: "r1".into(), answer: None }, "Run command");
            item.detail = format!("{}it runs\ncargo publish --dry-run", crate::claude::NEEDS_APPROVAL);
            t.items.push(item);
        });
        let alerts = tracker.observe(&core.lock());
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::Approval);
        assert_eq!(alerts[0].detail, "cargo publish --dry-run");
        assert_eq!(alerts[0].payload()["title"], "Needs your approval");
        assert_eq!(alerts[0].payload()["body"], "Add CSV export wants to run cargo publish --dry-run");

        core.edit(&side, |t| t.status = Status::WaitingApproval);
        core.edit(&worker, |t| t.status = Status::WaitingApproval);
        core.edit(&top_worker, |t| t.status = Status::WaitingApproval);
        assert!(tracker.observe(&core.lock()).is_empty());

        core.edit(&id, |t| {
            t.walled = true;
            t.items.clear();
            let mut item = Item::new(Kind::Approval { request: "r2".into(), answer: None }, "Run command");
            item.detail = "secret-command --token ghp_abc1234567890".into();
            t.items.push(item);
        });
        let walled = make_alert(core.lock().thread(&id).unwrap(), AlertKind::Approval);
        assert_eq!(walled.detail, "");
        assert_eq!(walled.payload()["body"], "Add CSV export");

        let secret_detail = sanitize_detail(&format!("{} ghp_1234567890abcdef", "x".repeat(120)));
        assert_eq!(secret_detail, "");
        let long_ok = sanitize_detail(&"a".repeat(200));
        assert_eq!(long_ok.chars().count(), DETAIL_CHARS);

        core.edit(&id, |t| t.status = Status::Running);
        assert!(tracker.observe(&core.lock()).is_empty());
        core.edit(&id, |t| {
            t.status = Status::Idle;
            t.last_turn_stopped = false;
        });
        let done = tracker.observe(&core.lock());
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].kind, AlertKind::Finished);

        core.edit(&id, |t| t.status = Status::Running);
        tracker.observe(&core.lock());
        core.edit(&id, |t| {
            t.status = Status::Idle;
            t.last_turn_stopped = true;
        });
        assert!(tracker.observe(&core.lock()).is_empty());

        core.edit(&id, |t| t.status = Status::Running);
        tracker.observe(&core.lock());
        core.edit(&id, |t| t.status = Status::Failed);
        let failed = tracker.observe(&core.lock());
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].kind, AlertKind::Failed);
    }

    #[test]
    fn vapid_keys_persist_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let store = Store::open(dir.0.clone());
        let hub = PushHub::load(&store);
        hub.handle_helper_line(r#"{"vapid":{"public":"PUB_KEY_123","private":"PRIV_KEY_456"}}"#, &store);
        assert_eq!(hub.public_key().as_deref(), Some("PUB_KEY_123"));
        let mode = std::fs::metadata(store.dir().join("mcp").join(VAPID_FILE)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(PushHub::load(&store).public_key().as_deref(), Some("PUB_KEY_123"));
    }
}

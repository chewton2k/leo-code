use super::{Reach, Remote, fingerprint, same};
use crate::core::{Core, unix_now};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{Duration, Instant};

const DEVICES_FILE: &str = "phone-devices";
const OLD_TOKEN_FILE: &str = "phone-token-hash";
const PAIRING_TTL: Duration = Duration::from_secs(600);
const SEEN_SAVE_SECS: i64 = 300;
const QUIET_SECS: i64 = 30;
const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const CODE_LEN: usize = 8;
pub(super) const MAX_CODE_TRIES: usize = 5;
const DEVICE_NAME_CAP: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Look,
    Send,
    Approve,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Look, Level::Send, Level::Approve];

    pub fn label(self) -> &'static str {
        match self {
            Level::Look => "Look only",
            Level::Send => "Send work",
            Level::Approve => "Send and approve",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Level::Look => "Read threads, status and usage. It cannot send, stop or approve anything.",
            Level::Send => "Also send messages, start threads and stop agents. Approvals wait for you here.",
            Level::Approve => "Also answer approvals and questions, as if you were at this Mac.",
        }
    }
}

pub(super) fn needs(method: &str, parts: &[&str]) -> Level {
    use Level::{Approve, Look, Send};
    match (method, parts) {
        ("GET", ["api", "threads" | "usage" | "push" | "settings" | "env" | "envs"]) => Look,
        ("GET", ["api", "envs", "peers"]) => Approve,
        ("GET", ["api", "threads", _] | ["api", "threads", _, "changes" | "files" | "file" | "pulls"] | ["api", "threads", _, "pr", "check-log" | "check-steps" | "detail"] | ["api", "threads", _, "review", _] | ["api", "threads", _, "media", _, _] | ["api", "threads", _, "picture", _, _, _]) => Look,
        ("GET", ["api", "projects", _, "icon"] | ["api", "sky", _]) => Look,
        ("POST", ["api", "history" | "search" | "drawing"] | ["api", "push", "status" | "subscribe" | "unsubscribe"] | ["api", "preview", "stop"]) => Look,
        ("POST", ["api", "env", "unlink"] | ["api", "envs", "refresh"]) => Look,
        ("POST", ["api", "envs", "pair"] | ["api", "envs", _, "remove"]) => Approve,
        ("PATCH", ["api", "envs", _, "notify"]) => Look,
        (m, ["api", "envs", _, rest @ ..]) => super::envs::forward_needs(m, rest).unwrap_or(Approve),
        ("PATCH", ["api", "push", "prefs"]) => Look,
        ("POST", ["api", "attachments" | "keep-working" | "secrets"] | ["api", "projects", _, "threads"]) => Send,
        ("POST", ["api", "threads", _, "messages" | "stop" | "model" | "archive" | "unarchive" | "settle" | "unsettle" | "snooze" | "folder" | "plan" | "viewed"]) => Send,
        ("POST", ["api", "threads", _, "jobs", _, "stop"] | ["api", "threads", _, "later", _]) => Send,
        ("POST", ["api", "threads", _, "rules"] | ["api", "threads", _, "rules", "undo"]) => Send,
        ("POST", ["api", "threads", _, "pr", "fix" | "ask" | "dismiss"]) => Send,
        ("POST", ["api", "threads", _, "check", _] | ["api", "threads", _, "review", _]) => Send,
        ("POST", ["api", "threads", _, "approvals"] | ["api", "threads", _, "approvals", _]) => Approve,
        ("POST", ["api", "threads", _, "pr", "create" | "merge" | "watch" | "preview" | "post" | "fix-finding"]) => Approve,
        ("POST", ["api", "favorites" | "folders" | "projects"]) => Approve,
        ("PATCH", ["api", "settings"]) => Approve,
        _ => Approve,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub level: Level,
    pub seen: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub muted_macs: Vec<String>,
    #[serde(default)]
    pub terminal: bool,
    hash: String,
}

impl Device {
    pub fn is_mac(&self) -> bool {
        self.machine_id.is_some()
    }
}

struct CodeOffer {
    id: String,
    level: Level,
    hash: String,
    tries: usize,
    created: Instant,
}

pub(super) enum ClaimCode {
    Paired { key: String, level: Level, id: String },
    BadCode { tries_left: usize },
    Expired,
}

#[derive(Default)]
pub(super) struct Devices {
    list: Vec<Device>,
    pairing: Option<(Device, Instant)>,
    code_pairing: Option<CodeOffer>,
    code_exhausted: Option<String>,
    saved: i64,
}

impl Devices {
    pub(super) fn load(store: &Store) -> Devices {
        let valid = |hash: &str| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        let mut devices = Devices::default();
        match store.try_read_secret(DEVICES_FILE) {
            Ok(Some(raw)) => {
                devices.list = serde_json::from_str::<Vec<Device>>(&raw).unwrap_or_default();
                devices.list.retain(|d| valid(&d.hash));
                store.remove_secret(OLD_TOKEN_FILE);
            }
            Ok(None) => {
                if let Some(hash) = store.read_secret(OLD_TOKEN_FILE).filter(|hash| valid(hash)) {
                    devices.list = vec![Device { id: new_id(), name: "Phone".into(), level: Level::Approve, seen: 0, machine_id: None, muted_macs: Vec::new(), terminal: false, hash }];
                    let _ = devices.save(store);
                }
            }
            Err(why) => {
                eprintln!("leo: could not read paired devices: {why}");
            }
        }
        devices
    }

    fn save(&mut self, store: &Store) -> Result<(), String> {
        write_devices(store, &self.list)?;
        self.saved = unix_now();
        Ok(())
    }

    pub(super) fn hashes(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|d| d.hash.as_str())
    }

    fn offered(&self) -> Option<(&Device, Duration)> {
        let (device, at) = self.pairing.as_ref()?;
        let left = PAIRING_TTL.checked_sub(at.elapsed()).filter(|left| !left.is_zero())?;
        Some((device, left))
    }

    fn code_offered(&self) -> Option<(&CodeOffer, Duration)> {
        let offer = self.code_pairing.as_ref()?;
        if offer.tries >= MAX_CODE_TRIES {
            return None;
        }
        let left = PAIRING_TTL.checked_sub(offer.created.elapsed()).filter(|left| !left.is_zero())?;
        Some((offer, left))
    }

    fn free_name(&self, base: &str) -> String {
        let taken = |name: &str| self.list.iter().any(|d| d.name == name);
        if !taken(base) {
            return base.into();
        }
        (2..).map(|n| format!("{base} {n}")).find(|name| !taken(name)).expect("fewer names than numbers")
    }
}

fn write_devices(store: &Store, list: &[Device]) -> Result<(), String> {
    let encoded = serde_json::to_string(list).map_err(|e| e.to_string())?;
    store.save_secret(DEVICES_FILE, &encoded)?;
    store.remove_secret(OLD_TOKEN_FILE);
    Ok(())
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn kind(agent: &str) -> &'static str {
    [("iPad", "iPad"), ("iPhone", "iPhone"), ("Android", "Android"), ("Macintosh", "Mac or iPad")].iter().find(|(mark, _)| agent.contains(mark)).map_or("Device", |(_, kind)| kind)
}

fn generate_code() -> String {
    let bytes = uuid::Uuid::new_v4();
    let mut out = String::with_capacity(CODE_LEN + 1);
    for (i, &b) in bytes.as_bytes().iter().skip(8).enumerate() {
        if i == 4 {
            out.push('-');
        }
        out.push(CODE_ALPHABET[(b & 31) as usize] as char);
    }
    out
}

pub(super) fn normalize_code(raw: &str) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !matches!(c, '-' | ' ' | '\t')).map(|c| c.to_ascii_uppercase()).collect();
    if cleaned.len() != CODE_LEN || !cleaned.bytes().all(|b| CODE_ALPHABET.contains(&b)) {
        return None;
    }
    Some(cleaned)
}

fn clean_device_name(raw: &str, fallback: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        fallback.into()
    } else {
        trimmed.chars().take(DEVICE_NAME_CAP).collect()
    }
}

fn matches(device: &Device, hash: &str) -> bool {
    same(device.hash.as_bytes(), hash.as_bytes())
}

fn matches_machine(device: &Device, machine_id: Option<&str>) -> bool {
    match &device.machine_id {
        Some(expected) => machine_id.is_some_and(|got| !got.is_empty() && same(expected.as_bytes(), got.as_bytes())),
        None => true,
    }
}

impl Remote {
    pub fn devices(&self) -> Vec<Device> {
        self.devices.lock().unwrap().list.clone()
    }

    pub(super) fn level_of(&self, token: &str, machine_id: Option<&str>) -> Option<Level> {
        let hash = fingerprint(token);
        let devices = self.devices.lock().unwrap();
        devices.list.iter().find(|d| matches(d, &hash) && matches_machine(d, machine_id)).map(|d| d.level)
    }

    pub(super) fn is_mac_caller(&self, token: &str, machine_id: Option<&str>) -> bool {
        let hash = fingerprint(token);
        let devices = self.devices.lock().unwrap();
        devices.list.iter().any(|d| matches(d, &hash) && matches_machine(d, machine_id) && d.is_mac())
    }

    pub(super) fn can_pair(&self, token: &str, machine_id: Option<&str>) -> bool {
        let hash = fingerprint(token);
        let devices = self.devices.lock().unwrap();
        devices.list.iter().any(|d| matches(d, &hash) && matches_machine(d, machine_id))
            || devices.offered().is_some_and(|(d, _)| matches(d, &hash))
    }

    pub(super) fn has_code_offer(&self) -> bool {
        self.devices.lock().unwrap().code_offered().is_some()
    }

    pub(super) fn claim(&self, core: &Core, token: &str, agent: &str, machine_id: Option<&str>) -> Result<Option<(String, Level)>, String> {
        let hash = fingerprint(token);
        let now = unix_now();
        let claimed = {
            let mut devices = self.devices.lock().unwrap();
            if let Some(existing) = devices.list.iter().find(|d| matches(d, &hash) && matches_machine(d, machine_id)) {
                return Ok(Some((token.to_string(), existing.level)));
            }
            let Some((offered, _)) = devices.offered().filter(|(d, _)| matches(d, &hash)) else {
                return Ok(None);
            };
            let mut device = offered.clone();
            let key = format!("{}{}", new_id(), new_id());
            let level = device.level;
            let key_hash = fingerprint(&key);
            device.hash = key_hash.clone();
            device.name = devices.free_name(kind(agent));
            device.seen = now;
            let mut next = devices.list.clone();
            next.push(device);
            write_devices(&core.store, &next)?;
            devices.pairing = None;
            devices.list = next;
            devices.saved = now;
            self.push.add_owner(&key_hash);
            (key, level)
        };
        core.update(|_| {});
        Ok(Some(claimed))
    }

    pub(super) fn claim_code(&self, core: &Core, raw_code: &str, name: &str, machine_id: &str) -> Result<ClaimCode, String> {
        let now = unix_now();
        let normalized = normalize_code(raw_code);
        let given_hash = normalized.as_deref().map(fingerprint);
        let outcome = {
            let mut devices = self.devices.lock().unwrap();
            if devices.code_offered().is_none() {
                devices.code_pairing = None;
                return Ok(ClaimCode::Expired);
            }
            let matched = {
                let offer = devices.code_pairing.as_mut().expect("checked above");
                offer.tries += 1;
                given_hash.as_deref().is_some_and(|h| same(offer.hash.as_bytes(), h.as_bytes()))
            };
            if !matched {
                let (id, tries_left) = {
                    let offer = devices.code_pairing.as_ref().expect("checked above");
                    (offer.id.clone(), MAX_CODE_TRIES.saturating_sub(offer.tries))
                };
                if tries_left == 0 {
                    devices.code_exhausted = Some(id);
                    devices.code_pairing = None;
                }
                return Ok(ClaimCode::BadCode { tries_left });
            }
            let offer = devices.code_pairing.as_ref().expect("checked above");
            let id = offer.id.clone();
            let level = offer.level;
            let key = format!("{}{}", new_id(), new_id());
            let key_hash = fingerprint(&key);
            let device = Device {
                id: id.clone(),
                name: devices.free_name(&clean_device_name(name, "Mac")),
                level,
                seen: now,
                machine_id: Some(machine_id.to_string()),
                muted_macs: Vec::new(),
                terminal: false,
                hash: key_hash.clone(),
            };
            let mut next = devices.list.clone();
            next.push(device);
            write_devices(&core.store, &next)?;
            devices.code_pairing = None;
            devices.code_exhausted = None;
            devices.list = next;
            devices.saved = now;
            self.push.add_owner(&key_hash);
            ClaimCode::Paired { key, level, id }
        };
        core.update(|_| {});
        Ok(outcome)
    }

    pub(super) fn admit(&self, core: &Core, token: &str, machine_id: Option<&str>) -> Option<Level> {
        let hash = fingerprint(token);
        let now = unix_now();
        let (level, woke) = {
            let mut devices = self.devices.lock().unwrap();
            let device = devices.list.iter_mut().find(|d| matches(d, &hash) && matches_machine(d, machine_id))?;
            let woke = now - device.seen >= QUIET_SECS;
            device.seen = now;
            let level = device.level;
            if now - devices.saved >= SEEN_SAVE_SECS
                && let Err(why) = devices.save(&core.store)
            {
                eprintln!("leo: could not save paired devices: {why}");
            }
            (level, woke)
        };
        if woke {
            core.update(|_| {});
        }
        Some(level)
    }

    fn offer(&self, core: &Core, level: Level) -> Result<(String, String), String> {
        let token = format!("{}{}", new_id(), new_id());
        let device = Device { id: new_id(), name: String::new(), level, seen: 0, machine_id: None, muted_macs: Vec::new(), terminal: false, hash: fingerprint(&token) };
        let id = device.id.clone();
        let mut devices = self.devices.lock().unwrap();
        devices.save(&core.store)?;
        devices.pairing = Some((device, Instant::now()));
        Ok((token, id))
    }

    pub fn pair(&self, core: &Core, level: Level, plain: bool) -> Result<(String, String), String> {
        let Reach::Listening(address) = self.reach() else { return Err("phone access is not listening".into()) };
        let origin = self.https_host().filter(|_| !plain).map_or_else(|| format!("http://{address}"), |host| format!("https://{host}"));
        let (token, id) = self.offer(core, level)?;
        Ok((format!("{origin}/#token={token}"), id))
    }

    pub fn pair_mac(&self, core: &Core, level: Level) -> Result<(String, String), String> {
        if !matches!(self.reach(), Reach::Listening(_)) {
            return Err("access is not listening".into());
        }
        self.offer_code(core, level)
    }

    pub(super) fn offer_code(&self, core: &Core, level: Level) -> Result<(String, String), String> {
        let display = generate_code();
        let normalized = normalize_code(&display).expect("generated code is valid");
        let id = new_id();
        let mut devices = self.devices.lock().unwrap();
        devices.save(&core.store)?;
        devices.code_exhausted = None;
        devices.code_pairing = Some(CodeOffer {
            id: id.clone(),
            level,
            hash: fingerprint(&normalized),
            tries: 0,
            created: Instant::now(),
        });
        Ok((display, id))
    }

    pub fn pairing_left(&self, id: &str) -> Option<Duration> {
        self.devices.lock().unwrap().offered().filter(|(d, _)| d.id == id).map(|(_, left)| left)
    }

    pub fn code_pairing_status(&self, id: &str) -> Option<(Duration, usize)> {
        let devices = self.devices.lock().unwrap();
        let (offer, left) = devices.code_offered().filter(|(o, _)| o.id == id)?;
        Some((left, MAX_CODE_TRIES.saturating_sub(offer.tries)))
    }

    pub fn code_pairing_exhausted(&self, id: &str) -> bool {
        self.devices.lock().unwrap().code_exhausted.as_deref() == Some(id)
    }

    pub fn cancel_pairing(&self) {
        let mut devices = self.devices.lock().unwrap();
        devices.pairing = None;
        devices.code_pairing = None;
        devices.code_exhausted = None;
    }

    pub fn set_level(&self, core: &Core, id: &str, level: Level) -> Result<(), String> {
        let mut devices = self.devices.lock().unwrap();
        if let Some((waiting, _)) = &mut devices.pairing
            && waiting.id == id
        {
            waiting.level = level;
            return Ok(());
        }
        if let Some(waiting) = &mut devices.code_pairing
            && waiting.id == id
        {
            waiting.level = level;
            return Ok(());
        }
        let Some(at) = devices.list.iter().position(|d| d.id == id) else { return Ok(()) };
        if devices.list[at].level == level {
            return Ok(());
        }
        let mut next = devices.list.clone();
        next[at].level = level;
        next[at].terminal &= level == Level::Approve;
        write_devices(&core.store, &next)?;
        let phone = next[at].hash.clone();
        devices.list = next;
        devices.saved = unix_now();
        self.preview.leave(&phone);
        Ok(())
    }

    pub fn set_terminal(&self, core: &Core, id: &str, on: bool) -> Result<(), String> {
        let mut devices = self.devices.lock().unwrap();
        let Some(at) = devices.list.iter().position(|d| d.id == id && !d.is_mac()) else { return Ok(()) };
        let mut next = devices.list.clone();
        next[at].terminal = on && next[at].level == Level::Approve;
        write_devices(&core.store, &next)?;
        devices.list = next;
        devices.saved = unix_now();
        Ok(())
    }

    pub(super) fn may_terminal(&self, token: &str, machine_id: Option<&str>) -> bool {
        let hash = fingerprint(token);
        self.devices.lock().unwrap().list.iter().any(|d| {
            matches(d, &hash) && matches_machine(d, machine_id) && !d.is_mac() && d.level == Level::Approve && d.terminal
        })
    }

    pub(super) fn device_muted_macs(&self, token_hash: &str) -> HashSet<String> {
        let devices = self.devices.lock().unwrap();
        devices
            .list
            .iter()
            .find(|d| matches(d, token_hash))
            .map(|d| d.muted_macs.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub(super) fn phone_notify_targets(&self) -> Vec<(String, HashSet<String>)> {
        let devices = self.devices.lock().unwrap();
        devices
            .list
            .iter()
            .filter(|d| !d.is_mac())
            .map(|d| (d.hash.clone(), d.muted_macs.iter().cloned().collect()))
            .collect()
    }

    pub(super) fn set_device_mac_notify(&self, core: &Core, token_hash: &str, mac_id: &str, notify: bool) -> Result<bool, u16> {
        let changed = {
            let mut devices = self.devices.lock().unwrap();
            let Some(at) = devices.list.iter().position(|d| matches(d, token_hash) && !d.is_mac()) else {
                return Err(401);
            };
            let currently_muted = devices.list[at].muted_macs.iter().any(|m| m == mac_id);
            let want_muted = !notify;
            if currently_muted == want_muted {
                return Ok(false);
            }
            let mut next = devices.list.clone();
            if want_muted {
                next[at].muted_macs.push(mac_id.to_string());
            } else {
                next[at].muted_macs.retain(|m| m != mac_id);
            }
            write_devices(&core.store, &next).map_err(|_| 500u16)?;
            devices.list = next;
            devices.saved = unix_now();
            true
        };
        if changed {
            self.clear_phone_mac_tracker(mac_id, token_hash);
        }
        Ok(changed)
    }

    pub(super) fn prune_muted_mac(&self, store: &Store, mac_id: &str) {
        let mut devices = self.devices.lock().unwrap();
        if !devices.list.iter().any(|d| d.muted_macs.iter().any(|m| m == mac_id)) {
            return;
        }
        let mut next = devices.list.clone();
        for d in &mut next {
            d.muted_macs.retain(|m| m != mac_id);
        }
        if write_devices(store, &next).is_ok() {
            devices.list = next;
            devices.saved = unix_now();
        }
    }

    pub fn remove_device(&self, core: &Core, id: &str) -> Result<(), String> {
        let mut devices = self.devices.lock().unwrap();
        let Some(at) = devices.list.iter().position(|d| d.id == id) else { return Ok(()) };
        let mut next = devices.list.clone();
        let device = next.remove(at);
        write_devices(&core.store, &next)?;
        devices.list = next;
        devices.saved = unix_now();
        self.push.revoke(&core.store, &device.hash);
        self.preview.leave(&device.hash);
        Ok(())
    }

    pub(super) fn remove_by_token(&self, core: &Core, token: &str, machine_id: Option<&str>) -> Result<bool, String> {
        let hash = fingerprint(token);
        let removed = {
            let mut devices = self.devices.lock().unwrap();
            let Some(at) = devices.list.iter().position(|d| matches(d, &hash) && matches_machine(d, machine_id)) else {
                return Ok(false);
            };
            let mut next = devices.list.clone();
            let device = next.remove(at);
            write_devices(&core.store, &next)?;
            devices.list = next;
            devices.saved = unix_now();
            self.push.revoke(&core.store, &device.hash);
            self.preview.leave(&device.hash);
            true
        };
        if removed {
            core.update(|_| {});
        }
        Ok(removed)
    }

    #[cfg(test)]
    pub(super) fn add_device(&self, core: &Core, level: Level) -> (String, String) {
        let (token, id) = self.offer(core, level).unwrap();
        let (key, _) = self.claim(core, &token, "", None).unwrap().unwrap();
        (key, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_old_single_token_becomes_the_first_device_and_keeps_its_rights() {
        let dir = TestDir::new();
        let core = dir.core();
        let token = "a1".repeat(32);
        core.store.save_secret(OLD_TOKEN_FILE, &fingerprint(&token)).unwrap();
        let subs = format!(r#"[{{"id":"s","endpoint":"https://web.push.apple.com/a","p256dh":"a","auth":"b","token":"{}"}}]"#, fingerprint(&token));
        core.store.save_secret("push-subs", &subs).unwrap();

        let remote = Remote::load(&core);
        let phone = remote.devices();
        assert_eq!((phone.len(), phone[0].name.as_str(), phone[0].level), (1, "Phone", Level::Approve));
        assert_eq!(remote.level_of(&token, None), Some(Level::Approve));
        assert_eq!(remote.level_of("wrong", None), None);
        let kept = remote.push.status(&serde_json::json!({"endpoint": "https://web.push.apple.com/a"}), &fingerprint(&token));
        assert!(kept.is_ok());
        assert!(core.store.read_secret(OLD_TOKEN_FILE).is_none());
        let folder = dir.0.join("mcp");
        assert_eq!(std::fs::metadata(folder.join(DEVICES_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        let saved = core.store.read_secret(DEVICES_FILE).unwrap();
        assert!(saved.contains(&fingerprint(&token)) && !saved.contains(&token));
        assert_eq!(Remote::load(&core).devices(), phone);

        core.store.save_secret(DEVICES_FILE, "damaged").unwrap();
        core.store.save_secret(OLD_TOKEN_FILE, &fingerprint(&token)).unwrap();
        assert_eq!(Remote::load(&core).level_of(&token, None), None, "a damaged list never falls back to the old key");
    }

    #[test]
    fn a_link_pairs_one_device_and_only_while_it_is_fresh() {
        let dir = TestDir::new();
        let core = dir.core();
        let remote = Remote::load(&core);
        assert!(remote.devices().is_empty() && remote.level_of("", None).is_none());
        assert!(remote.pair(&core, Level::Send, false).is_err(), "nothing is listening");

        let (stale, id) = remote.offer(&core, Level::Send).unwrap();
        assert!(remote.pairing_left(&id).is_some() && remote.devices().is_empty());
        assert_eq!((remote.level_of(&stale, None), remote.admit(&core, &stale, None)), (None, None));
        assert!(remote.devices.lock().unwrap().hashes().next().is_none());
        remote.devices.lock().unwrap().pairing.as_mut().unwrap().1 = Instant::now().checked_sub(PAIRING_TTL).unwrap();
        assert_eq!((remote.level_of(&stale, None), remote.claim(&core, &stale, "", None).unwrap(), remote.pairing_left(&id)), (None, None, None));

        let (cancelled, _) = remote.offer(&core, Level::Send).unwrap();
        remote.cancel_pairing();
        assert_eq!(remote.claim(&core, &cancelled, "", None).unwrap(), None);

        let (replaced, _) = remote.offer(&core, Level::Send).unwrap();
        let (first_offer, id) = remote.offer(&core, Level::Send).unwrap();
        assert_eq!(remote.claim(&core, &replaced, "", None).unwrap(), None);
        remote.set_level(&core, &id, Level::Look).unwrap();
        let agent = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)";
        let (first, first_level) = remote.claim(&core, &first_offer, agent, None).unwrap().unwrap();
        assert_eq!(first_level, Level::Look);
        assert_ne!(first, first_offer);
        assert_eq!(remote.claim(&core, &first_offer, agent, None).unwrap(), None);
        assert_eq!(remote.admit(&core, &first_offer, None), None);
        assert_eq!(remote.pairing_left(&id), None);
        let (second_offer, _) = remote.offer(&core, Level::Approve).unwrap();
        let (second, second_level) = remote.claim(&core, &second_offer, agent, None).unwrap().unwrap();
        assert_eq!(second_level, Level::Approve);
        assert_eq!(remote.admit(&core, &first, None), Some(Level::Look), "a new device signs nobody out");
        assert_eq!(remote.claim(&core, &first, agent, None).unwrap(), Some((first.clone(), Level::Look)));
        let names: Vec<_> = remote.devices().into_iter().map(|d| d.name).collect();
        assert_eq!(names, ["iPhone", "iPhone 2"]);

        let reloaded = Remote::load(&core);
        assert_eq!((reloaded.level_of(&first, None), reloaded.level_of(&second, None)), (Some(Level::Look), Some(Level::Approve)));
        let saved = core.store.read_secret(DEVICES_FILE).unwrap();
        assert!(!saved.contains(&first) && !saved.contains(&second) && !saved.contains(&first_offer) && !saved.contains(&second_offer));
    }

    #[test]
    fn failed_save_keeps_device_state_and_push_subscription() {
        let dir = TestDir::new();
        let core = dir.core();
        let remote = Remote::load(&core);
        let (key, id) = remote.add_device(&core, Level::Send);
        let ep = "https://web.push.apple.com/keep";
        remote
            .push
            .subscribe(&core.store, &serde_json::json!({"endpoint": ep, "keys": {"p256dh": "abc", "auth": "def"}}), &fingerprint(&key))
            .unwrap();
        let path = dir.0.join("mcp").join(DEVICES_FILE);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(path.join("block")).unwrap();

        assert!(remote.set_level(&core, &id, Level::Look).is_err());
        assert_eq!(remote.devices()[0].level, Level::Send);
        assert_eq!(remote.level_of(&key, None), Some(Level::Send));

        assert!(remote.remove_device(&core, &id).is_err());
        assert_eq!(remote.devices().len(), 1);
        assert_eq!(remote.level_of(&key, None), Some(Level::Send));
        assert_eq!(remote.push.status(&serde_json::json!({"endpoint": ep}), &fingerprint(&key)).unwrap()["subscribed"], true);

        std::fs::remove_dir_all(&path).unwrap();
        remote.set_level(&core, &id, Level::Look).unwrap();
        assert_eq!(Remote::load(&core).devices()[0].level, Level::Look);
    }

    #[test]
    fn unreadable_devices_file_does_not_migrate_and_save_removes_old_token() {
        let dir = TestDir::new();
        let core = dir.core();
        let token = "b2".repeat(32);
        let folder = dir.0.join("mcp");
        std::fs::create_dir_all(folder.join(DEVICES_FILE)).unwrap();
        core.store.save_secret(OLD_TOKEN_FILE, &fingerprint(&token)).unwrap();

        let loaded = Remote::load(&core);
        assert!(loaded.devices().is_empty());
        assert_eq!(loaded.level_of(&token, None), None);
        assert!(core.store.read_secret(OLD_TOKEN_FILE).is_some());

        std::fs::remove_dir_all(folder.join(DEVICES_FILE)).unwrap();
        let remote = Remote::load(&core);
        assert_eq!(remote.devices().len(), 1);
        assert!(core.store.read_secret(OLD_TOKEN_FILE).is_none());

        core.store.save_secret(OLD_TOKEN_FILE, &fingerprint(&token)).unwrap();
        let mut devices = remote.devices.lock().unwrap();
        devices.save(&core.store).unwrap();
        assert!(core.store.read_secret(OLD_TOKEN_FILE).is_none());
    }

    #[test]
    fn mac_code_uses_unambiguous_alphabet_and_enforces_tries_expiry_and_machine_id() {
        let dir = TestDir::new();
        let core = dir.core();
        let remote = Remote::load(&core);
        for _ in 0..32 {
            let code = generate_code();
            assert_eq!(code.len(), 9);
            assert_eq!(code.as_bytes()[4], b'-');
            assert!(!code.contains(['0', '1', 'I', 'O']));
            assert!(normalize_code(&code.to_ascii_lowercase()).is_some());
        }
        assert!(normalize_code("0000-0000").is_none());
        assert!(normalize_code("OOOO-IIII").is_none());

        let (code, id) = remote.offer_code(&core, Level::Send).unwrap();
        assert!(remote.has_code_offer());
        assert_eq!(remote.code_pairing_status(&id).map(|(_, t)| t), Some(MAX_CODE_TRIES));
        for expected_left in (1..MAX_CODE_TRIES).rev() {
            match remote.claim_code(&core, "2222-2222", "Mac A", "node-a").unwrap() {
                ClaimCode::BadCode { tries_left } => assert_eq!(tries_left, expected_left),
                _ => panic!("expected bad code"),
            }
        }
        match remote.claim_code(&core, "2222-2222", "Mac A", "node-a").unwrap() {
            ClaimCode::BadCode { tries_left } => assert_eq!(tries_left, 0),
            _ => panic!("expected exhausted"),
        }
        assert!(!remote.has_code_offer());
        assert!(remote.code_pairing_exhausted(&id));
        assert!(matches!(remote.claim_code(&core, &code, "Mac A", "node-a").unwrap(), ClaimCode::Expired));

        let (expired_code, _) = remote.offer_code(&core, Level::Send).unwrap();
        remote.devices.lock().unwrap().code_pairing.as_mut().unwrap().created = Instant::now().checked_sub(PAIRING_TTL).unwrap();
        assert!(!remote.has_code_offer());
        assert!(matches!(remote.claim_code(&core, &expired_code, "Mac A", "node-a").unwrap(), ClaimCode::Expired));

        let (valid_code, _) = remote.offer_code(&core, Level::Look).unwrap();
        let (key, dev_id) = match remote.claim_code(&core, &valid_code, "MacBook Pro", "node-mac-a").unwrap() {
            ClaimCode::Paired { key, level, id } => {
                assert_eq!(level, Level::Look);
                (key, id)
            }
            _ => panic!("expected paired"),
        };
        assert!(!remote.has_code_offer());
        assert!(matches!(remote.claim_code(&core, &valid_code, "MacBook Pro", "node-mac-a").unwrap(), ClaimCode::Expired));
        assert_eq!(remote.level_of(&key, Some("node-mac-a")), Some(Level::Look));
        assert_eq!(remote.level_of(&key, Some("node-other")), None);
        assert_eq!(remote.level_of(&key, None), None);
        assert_eq!(remote.admit(&core, &key, Some("node-other")), None);
        assert_eq!(remote.admit(&core, &key, None), None);
        assert_eq!(remote.admit(&core, &key, Some("node-mac-a")), Some(Level::Look));
        let stored = core.store.read_secret(DEVICES_FILE).unwrap();
        assert!(stored.contains("node-mac-a") && !stored.contains(&key) && !stored.contains(&valid_code));
        assert!(!remote.remove_by_token(&core, &key, Some("node-other")).unwrap());
        assert!(remote.devices().iter().any(|d| d.id == dev_id));
        assert!(remote.remove_by_token(&core, &key, Some("node-mac-a")).unwrap());
        assert!(remote.devices().is_empty());
    }
}

use super::{Reach, Remote, fingerprint, same};
use crate::core::{Core, unix_now};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const DEVICES_FILE: &str = "phone-devices";
const OLD_TOKEN_FILE: &str = "phone-token-hash";
const PAIRING_TTL: Duration = Duration::from_secs(600);
const SEEN_SAVE_SECS: i64 = 300;
const QUIET_SECS: i64 = 30;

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
        ("GET", ["api", "threads" | "usage" | "push" | "settings"]) => Look,
        ("GET", ["api", "threads", _] | ["api", "threads", _, "changes"]) => Look,
        ("GET", ["api", "projects", _, "icon"] | ["api", "sky", _]) => Look,
        ("POST", ["api", "history"] | ["api", "push", "status" | "subscribe" | "unsubscribe"]) => Look,
        ("PATCH", ["api", "push", "prefs"]) => Look,
        ("POST", ["api", "attachments" | "keep-working"] | ["api", "projects", _, "threads"]) => Send,
        ("POST", ["api", "threads", _, "messages" | "stop" | "model" | "archive" | "unarchive"]) => Send,
        ("POST", ["api", "threads", _, "pr", "fix"]) => Send,
        ("POST", ["api", "threads", _, "approvals", _]) => Approve,
        ("POST", ["api", "threads", _, "pr", "create" | "merge"]) => Approve,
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
    hash: String,
}

#[derive(Default)]
pub(super) struct Devices {
    list: Vec<Device>,
    pairing: Option<(Device, Instant)>,
    saved: i64,
}

impl Devices {
    pub(super) fn load(store: &Store) -> Devices {
        let valid = |hash: &str| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        let mut devices = Devices::default();
        if let Some(raw) = store.read_secret(DEVICES_FILE) {
            devices.list = serde_json::from_str::<Vec<Device>>(&raw).unwrap_or_default();
            devices.list.retain(|d| valid(&d.hash));
            store.remove_secret(OLD_TOKEN_FILE);
        } else if let Some(hash) = store.read_secret(OLD_TOKEN_FILE).filter(|hash| valid(hash)) {
            devices.list = vec![Device { id: new_id(), name: "Phone".into(), level: Level::Approve, seen: 0, hash }];
            if devices.save(store).is_ok() {
                store.remove_secret(OLD_TOKEN_FILE);
            }
        }
        devices
    }

    fn save(&mut self, store: &Store) -> Result<(), String> {
        let encoded = serde_json::to_string(&self.list).map_err(|e| e.to_string())?;
        store.save_secret(DEVICES_FILE, &encoded)?;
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

    fn free_name(&self, base: &str) -> String {
        let taken = |name: &str| self.list.iter().any(|d| d.name == name);
        if !taken(base) {
            return base.into();
        }
        (2..).map(|n| format!("{base} {n}")).find(|name| !taken(name)).expect("fewer names than numbers")
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn kind(agent: &str) -> &'static str {
    [("iPad", "iPad"), ("iPhone", "iPhone"), ("Android", "Android"), ("Macintosh", "Mac or iPad")].iter().find(|(mark, _)| agent.contains(mark)).map_or("Device", |(_, kind)| kind)
}

fn matches(device: &Device, hash: &str) -> bool {
    same(device.hash.as_bytes(), hash.as_bytes())
}

impl Remote {
    pub fn devices(&self) -> Vec<Device> {
        self.devices.lock().unwrap().list.clone()
    }

    pub(super) fn level_of(&self, token: &str) -> Option<Level> {
        let hash = fingerprint(token);
        let devices = self.devices.lock().unwrap();
        devices.list.iter().chain(devices.offered().map(|(d, _)| d)).find(|d| matches(d, &hash)).map(|d| d.level)
    }

    pub(super) fn admit(&self, core: &Core, token: &str, agent: &str) -> Option<Level> {
        let hash = fingerprint(token);
        let now = unix_now();
        let (level, woke) = {
            let mut devices = self.devices.lock().unwrap();
            let claimed = devices.offered().is_some_and(|(d, _)| matches(d, &hash));
            if claimed && let Some((mut device, _)) = devices.pairing.take() {
                device.name = devices.free_name(kind(agent));
                self.push.add_owner(&device.hash);
                devices.list.push(device);
            }
            let device = devices.list.iter_mut().find(|d| matches(d, &hash))?;
            let woke = claimed || now - device.seen >= QUIET_SECS;
            device.seen = now;
            let level = device.level;
            if (claimed || now - devices.saved >= SEEN_SAVE_SECS)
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
        let device = Device { id: new_id(), name: String::new(), level, seen: 0, hash: fingerprint(&token) };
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

    pub fn pairing_left(&self, id: &str) -> Option<Duration> {
        self.devices.lock().unwrap().offered().filter(|(d, _)| d.id == id).map(|(_, left)| left)
    }

    pub fn cancel_pairing(&self) {
        self.devices.lock().unwrap().pairing = None;
    }

    pub fn set_level(&self, core: &Core, id: &str, level: Level) -> Result<(), String> {
        let mut devices = self.devices.lock().unwrap();
        if let Some((waiting, _)) = &mut devices.pairing
            && waiting.id == id
        {
            waiting.level = level;
            return Ok(());
        }
        let Some(device) = devices.list.iter_mut().find(|d| d.id == id) else { return Ok(()) };
        device.level = level;
        devices.save(&core.store)
    }

    pub fn remove_device(&self, core: &Core, id: &str) -> Result<(), String> {
        let mut devices = self.devices.lock().unwrap();
        let Some(at) = devices.list.iter().position(|d| d.id == id) else { return Ok(()) };
        let device = devices.list.remove(at);
        self.push.revoke(&core.store, &device.hash);
        devices.save(&core.store)
    }

    #[cfg(test)]
    pub(super) fn add_device(&self, core: &Core, level: Level) -> (String, String) {
        let (token, id) = self.offer(core, level).unwrap();
        self.admit(core, &token, "").unwrap();
        (token, id)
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
        assert_eq!(remote.level_of(&token), Some(Level::Approve));
        assert_eq!(remote.level_of("wrong"), None);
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
        assert_eq!(Remote::load(&core).level_of(&token), None, "a damaged list never falls back to the old key");
    }

    #[test]
    fn a_link_pairs_one_device_and_only_while_it_is_fresh() {
        let dir = TestDir::new();
        let core = dir.core();
        let remote = Remote::load(&core);
        assert!(remote.devices().is_empty() && remote.level_of("").is_none());
        assert!(remote.pair(&core, Level::Send, false).is_err(), "nothing is listening");

        let (stale, id) = remote.offer(&core, Level::Send).unwrap();
        assert!(remote.pairing_left(&id).is_some() && remote.devices().is_empty());
        remote.devices.lock().unwrap().pairing.as_mut().unwrap().1 = Instant::now().checked_sub(PAIRING_TTL).unwrap();
        assert_eq!((remote.level_of(&stale), remote.admit(&core, &stale, ""), remote.pairing_left(&id)), (None, None, None));

        let (cancelled, _) = remote.offer(&core, Level::Send).unwrap();
        remote.cancel_pairing();
        assert_eq!(remote.admit(&core, &cancelled, ""), None);

        let (replaced, _) = remote.offer(&core, Level::Send).unwrap();
        let (first, id) = remote.offer(&core, Level::Send).unwrap();
        assert_eq!(remote.admit(&core, &replaced, ""), None);
        remote.set_level(&core, &id, Level::Look).unwrap();
        let agent = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)";
        assert_eq!(remote.admit(&core, &first, agent), Some(Level::Look));
        assert_eq!(remote.pairing_left(&id), None);
        let (second, _) = remote.offer(&core, Level::Approve).unwrap();
        assert_eq!(remote.admit(&core, &second, agent), Some(Level::Approve));
        assert_eq!(remote.admit(&core, &first, agent), Some(Level::Look), "a new device signs nobody out");
        let names: Vec<_> = remote.devices().into_iter().map(|d| d.name).collect();
        assert_eq!(names, ["iPhone", "iPhone 2"]);

        let reloaded = Remote::load(&core);
        assert_eq!((reloaded.level_of(&first), reloaded.level_of(&second)), (Some(Level::Look), Some(Level::Approve)));
        let saved = core.store.read_secret(DEVICES_FILE).unwrap();
        assert!(!saved.contains(&first) && !saved.contains(&second));
    }
}

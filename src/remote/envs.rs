use super::{Level, PORT, Remote, read_before, tailnet};
use crate::core::{Core, unix_now};
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MACS_FILE: &str = "env-macs";
const MAX_REPLY_BYTES: usize = 64 * 1024;
const MAX_LINE_BYTES: usize = 256;
const MAX_PEERS: usize = 256;
const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const NAME_CAP: usize = 64;
const HOST_CAP: usize = 253;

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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedMac {
    pub id: String,
    pub name: String,
    pub host: String,
    pub level: Level,
    pub version: String,
    pub seen: i64,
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
            .field("key", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairError {
    BadCode { message: String, tries_left: Option<usize> },
    Refused(String),
    Unreachable(String),
    Save(String),
}

#[derive(Default)]
pub(super) struct Envs {
    list: Vec<LinkedMac>,
    statuses: HashMap<String, MacState>,
    dial: Option<(SocketAddr, String)>,
    peers: Vec<PeerInfo>,
    peers_loading: bool,
    peers_error: Option<String>,
    refreshing: bool,
}

impl Envs {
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

fn clean_text(raw: &str, cap: usize, fallback: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        fallback.into()
    } else {
        trimmed.chars().take(cap).collect()
    }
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

fn connect_helper(endpoint: &(SocketAddr, String), cmd: &str) -> Result<TcpStream, String> {
    let (addr, secret) = endpoint;
    let mut stream = TcpStream::connect_timeout(addr, DIAL_TIMEOUT).map_err(|_| "Tailscale helper is not ready".to_string())?;
    let deadline = Instant::now() + DIAL_TIMEOUT;
    stream.set_write_timeout(Some(DIAL_TIMEOUT)).map_err(|_| "Could not reach helper".to_string())?;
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

fn fetch_peers(endpoint: &(SocketAddr, String)) -> Result<Vec<PeerInfo>, String> {
    let mut stream = connect_helper(endpoint, "PEERS")?;
    let deadline = Instant::now() + IO_TIMEOUT;
    let line = read_line_before(&mut stream, MAX_REPLY_BYTES, deadline)?;
    let mut peers: Vec<PeerInfo> = serde_json::from_str(&line).map_err(|_| "Invalid peer list".to_string())?;
    peers.retain(|p| valid_target_host(&p.name).is_some());
    peers.truncate(MAX_PEERS);
    Ok(peers)
}

fn open_peer(endpoint: &(SocketAddr, String), host: &str) -> Result<TcpStream, String> {
    let valid = valid_target_host(host).ok_or_else(|| "Enter a valid Tailscale name or address".to_string())?;
    connect_helper(endpoint, &format!("DIAL {valid}:{PORT}"))
}

fn exchange_http(
    mut stream: TcpStream,
    method: &str,
    path: &str,
    host: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let deadline = Instant::now() + IO_TIMEOUT;
    let payload = body.unwrap_or("");
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    let content_type = if body.is_some() { "Content-Type: application/json\r\n" } else { "" };
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{auth}{content_type}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.set_write_timeout(Some(IO_TIMEOUT)).map_err(|_| "Not answering".to_string())?;
    stream.write_all(req.as_bytes()).map_err(|_| "Not answering".to_string())?;
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if data.len() > MAX_REPLY_BYTES {
            return Err("Response too large".into());
        }
        let n = read_before(&mut stream, &mut chunk, deadline).map_err(|_| "Not answering".to_string())?;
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
            if parsed > MAX_REPLY_BYTES {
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
                let n = read_before(&mut stream, &mut chunk, deadline).map_err(|_| "Not answering".to_string())?;
                if n == 0 {
                    return Err("Incomplete response".into());
                }
                body_bytes.extend_from_slice(&chunk[..n]);
                if body_bytes.len() > MAX_REPLY_BYTES {
                    return Err("Response too large".into());
                }
            }
            body_bytes.truncate(len);
        }
        None => {
            while body_bytes.len() <= MAX_REPLY_BYTES {
                match read_before(&mut stream, &mut chunk, deadline) {
                    Ok(0) => break,
                    Ok(n) => body_bytes.extend_from_slice(&chunk[..n]),
                    Err(_) => return Err("Not answering".into()),
                }
            }
            if body_bytes.len() > MAX_REPLY_BYTES {
                return Err("Response too large".into());
            }
        }
    }
    let text = String::from_utf8(body_bytes).map_err(|_| "Invalid response".to_string())?;
    Ok((code, text))
}

fn pair_over_stream(stream: TcpStream, host: &str, display_name: &str, code: &str, my_name: &str) -> Result<LinkedMac, PairError> {
    let body = json!({"code": code, "name": my_name}).to_string();
    let (status, text) = exchange_http(stream, "POST", "/api/pair/mac", host, None, Some(&body)).map_err(PairError::Unreachable)?;
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    match status {
        200 => {
            let key = parsed["key"].as_str().filter(|k| !k.is_empty()).ok_or_else(|| PairError::Refused("Invalid pairing reply.".into()))?;
            let level: Level = serde_json::from_value(parsed["level"].clone()).map_err(|_| PairError::Refused("Invalid pairing reply.".into()))?;
            let name = clean_text(parsed["name"].as_str().unwrap_or(display_name), NAME_CAP, display_name);
            let version = clean_text(parsed["version"].as_str().unwrap_or(""), 32, "");
            Ok(LinkedMac {
                id: uuid::Uuid::new_v4().simple().to_string(),
                name,
                host: host.to_string(),
                level,
                version,
                seen: unix_now(),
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

fn check_over_stream(stream: TcpStream, mac: &LinkedMac) -> Result<(String, Level, String), MacState> {
    let (status, text) = exchange_http(stream, "GET", "/api/env", &mac.host, Some(&mac.key), None).map_err(MacState::Offline)?;
    match status {
        200 => {
            let parsed: Value = serde_json::from_str(&text).map_err(|_| MacState::Offline("Invalid response".into()))?;
            let level: Level = serde_json::from_value(parsed["level"].clone()).map_err(|_| MacState::Offline("Invalid response".into()))?;
            let name = clean_text(parsed["name"].as_str().unwrap_or(&mac.name), NAME_CAP, &mac.name);
            let version = clean_text(parsed["version"].as_str().unwrap_or(&mac.version), 32, &mac.version);
            Ok((name, level, version))
        }
        401 => Err(MacState::Offline("Removed on the other Mac".into())),
        _ => Err(MacState::Offline(format!("Refused (HTTP {status})"))),
    }
}

fn unlink_over_stream(stream: TcpStream, host: &str, key: &str) -> Result<(), String> {
    let (status, _) = exchange_http(stream, "POST", "/api/env/unlink", host, Some(key), Some("{}"))?;
    match status {
        200 | 401 => Ok(()),
        _ => Err(format!("HTTP {status}")),
    }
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
        {
            let mut envs = self.envs.lock().unwrap();
            let mut next = envs.list.clone();
            next.retain(|m| m.host != mac.host);
            next.push(mac.clone());
            save_macs(&core.store, &next).map_err(PairError::Save)?;
            envs.statuses.insert(mac.id.clone(), MacState::Online);
            envs.list = next;
        }
        core.update(|_| {});
        Ok(mac)
    }

    pub fn refresh_mac_statuses(&self, core: &Arc<Core>) {
        let (endpoint, macs) = {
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
            let ids: Vec<String> = envs.list.iter().map(|m| m.id.clone()).collect();
            for id in ids {
                envs.statuses.insert(id, MacState::Checking);
            }
            (endpoint, envs.list.clone())
        };
        let core = core.clone();
        std::thread::spawn(move || {
            let mut results = Vec::with_capacity(macs.len());
            for mac in macs {
                let res = open_peer(&endpoint, &mac.host)
                    .map_err(MacState::Offline)
                    .and_then(|stream| check_over_stream(stream, &mac));
                results.push((mac.id, res));
            }
            if let Some(remote) = core.remote.get() {
                let now = unix_now();
                let mut envs = remote.envs.lock().unwrap();
                envs.refreshing = false;
                let mut dirty = false;
                let mut next = envs.list.clone();
                for (id, res) in results {
                    match res {
                        Ok((name, level, version)) => {
                            envs.statuses.insert(id.clone(), MacState::Online);
                            if let Some(m) = next.iter_mut().find(|m| m.id == id) {
                                dirty |= m.name != name || m.level != level || m.version != version;
                                m.name = name;
                                m.level = level;
                                m.version = version;
                                m.seen = now;
                            }
                        }
                        Err(state) => {
                            envs.statuses.insert(id, state);
                        }
                    }
                }
                if dirty {
                    let _ = save_macs(&core.store, &next);
                }
                envs.list = next;
            }
            core.update(|_| {});
        });
    }

    pub fn remove_linked_mac(&self, core: &Core, id: &str) -> Result<Option<(String, String, String)>, String> {
        let mut envs = self.envs.lock().unwrap();
        let Some(at) = envs.list.iter().position(|m| m.id == id) else { return Ok(None) };
        let mut next = envs.list.clone();
        let removed = next.remove(at);
        save_macs(&core.store, &next)?;
        envs.statuses.remove(id);
        envs.list = next;
        Ok(Some((removed.name, removed.host, removed.key)))
    }

    pub fn unlink_remote_mac(&self, host: &str, key: &str) -> Result<(), String> {
        let endpoint = self.envs.lock().unwrap().dial.clone().ok_or_else(|| "Tailscale is off".to_string())?;
        let stream = open_peer(&endpoint, host)?;
        unlink_over_stream(stream, host, key)
    }
}

#[cfg(test)]
pub(super) mod tests {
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
        check_over_stream(stream, mac)
    }

    pub(in crate::remote) fn unlink_with_stream_for_test(stream: TcpStream, host: &str, key: &str) -> Result<(), String> {
        unlink_over_stream(stream, host, key)
    }

    pub(in crate::remote) fn key_of_for_test(mac: &LinkedMac) -> &str {
        &mac.key
    }
}

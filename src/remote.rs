use crate::core::Core;
use crate::state::*;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

const PORT: u16 = 47433;
const TOKEN_FILE: &str = "phone-token-hash";
const HEAD_CAP: usize = 8 * 1024;
const BODY_CAP: usize = 64 * 1024;
const DRAIN_CAP: usize = 256 * 1024;
const MESSAGE_CAP: usize = 32_000;
const ITEM_CAP: usize = 100;
const REPLY_BUDGET: usize = 256 * 1024;
const TEXT_CAP: usize = 20_000;
const DETAIL_CAP: usize = 4_000;
const CONNECTIONS: usize = 16;
const REMEMBERED: usize = 64;
const IO_LIMIT: Duration = Duration::from_secs(5);
const REQUEST_LIMIT: Duration = Duration::from_secs(10);
const DRAIN_LIMIT: Duration = Duration::from_secs(1);
const WAIT: Duration = Duration::from_millis(500);
const HELPER: &str = "leo-tailnet";
const PREFACE_CAP: usize = 128;
const RESTART_AFTER: Duration = Duration::from_secs(30);
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'";

#[derive(Clone, Debug, PartialEq)]
pub enum Reach {
    Off,
    NoTailscale,
    Starting(String),
    SignIn(String),
    Listening(SocketAddr),
    Failed(String),
}

pub struct Remote {
    reach: Mutex<Reach>,
    token_hash: Mutex<Option<String>>,
    run: String,
    sent: Mutex<VecDeque<String>>,
    seen: Mutex<Option<Instant>>,
}

impl Remote {
    fn load(core: &Core) -> Remote {
        let token_hash = core.store.read_secret(TOKEN_FILE).filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
        Remote {
            reach: Mutex::new(Reach::Off),
            token_hash: Mutex::new(token_hash),
            run: uuid::Uuid::new_v4().simple().to_string(),
            sent: Mutex::default(),
            seen: Mutex::default(),
        }
    }

    pub fn reach(&self) -> Reach {
        self.reach.lock().unwrap().clone()
    }

    pub fn paired(&self) -> bool {
        self.token_hash.lock().unwrap().is_some()
    }

    pub fn seen_ago(&self) -> Option<Duration> {
        self.seen.lock().unwrap().map(|at| at.elapsed())
    }

    pub fn new_link(&self, core: &Core) -> Result<String, String> {
        let Reach::Listening(address) = self.reach() else { return Err("phone access is not listening".into()) };
        Ok(format!("http://{address}/#token={}", self.new_token(core)?))
    }

    fn new_token(&self, core: &Core) -> Result<String, String> {
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let hash = fingerprint(&token);
        core.store.save_secret(TOKEN_FILE, &hash)?;
        *self.token_hash.lock().unwrap() = Some(hash);
        *self.seen.lock().unwrap() = None;
        Ok(token)
    }

    fn accepts(&self, token: &str) -> bool {
        self.token_hash.lock().unwrap().as_ref().is_some_and(|hash| same(fingerprint(token).as_bytes(), hash.as_bytes()))
    }

    fn first_time(&self, key: String) -> bool {
        let mut sent = self.sent.lock().unwrap();
        if sent.contains(&key) {
            return false;
        }
        if sent.len() == REMEMBERED {
            sent.pop_front();
        }
        sent.push_back(key);
        true
    }

    fn set_reach(&self, reach: Reach) -> bool {
        let mut current = self.reach.lock().unwrap();
        let changed = *current != reach;
        *current = reach;
        changed
    }
}

fn fingerprint(token: &str) -> String {
    unsafe extern "C" {
        fn CC_SHA256(data: *const u8, len: u32, digest: *mut u8) -> *mut u8;
    }
    let mut digest = [0u8; 32];
    unsafe { CC_SHA256(token.as_ptr(), token.len() as u32, digest.as_mut_ptr()) };
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

pub fn start(core: &Arc<Core>) {
    if core.remote.set(Remote::load(core)).is_ok() {
        let weak = Arc::downgrade(core);
        std::thread::spawn(move || supervise(&weak));
    }
}

type Open = Option<(SocketAddr, TcpListener)>;

fn supervise(core: &Weak<Core>) {
    let mut open: Open = None;
    let mut builtin = Builtin::default();
    let program = helper_path();
    let live = Arc::new(AtomicUsize::new(0));
    while let Some(core) = core.upgrade() {
        let Some(remote) = core.remote.get() else { return };
        let (enabled, fallback) = {
            let st = core.lock();
            (st.settings.remote, st.settings.remote_builtin)
        };
        let address = if enabled { tailscale_address(&interfaces()) } else { None };
        let reach = if enabled && fallback && address.is_none() {
            open = None;
            let device = device_name(&crate::machine::name());
            builtin.reach(program.as_deref(), &core.store.dir().join("mcp").join("tailnet"), &device)
        } else {
            builtin = Builtin::default();
            reconcile(&mut open, enabled, address.map(|ip| SocketAddr::from((ip, PORT))))
        };
        if remote.set_reach(reach) {
            core.update(|_| {});
        }
        let broken = match (&open, &builtin.helper) {
            (Some((_, listener)), _) => !receive(&core, listener, &live, &|peer, local| tailnet_peer(peer, local, &interfaces()), None),
            (None, Some(helper)) => !receive(&core, &helper.listener, &live, &|peer, _| peer.is_loopback(), Some(&helper.secret)),
            (None, None) => {
                drop(core);
                std::thread::sleep(WAIT);
                false
            }
        };
        if broken {
            open = None;
            builtin = Builtin::default();
            std::thread::sleep(WAIT);
        }
    }
}

struct Helper {
    child: Child,
    reader: Option<std::thread::JoinHandle<()>>,
    listener: TcpListener,
    secret: String,
    said: Arc<Mutex<Reach>>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Helper {
    fn start(program: &Path, state: &Path, device: &str) -> std::io::Result<Helper> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let secret = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(state)?;
        let mut child = Command::new(program)
            .arg(state)
            .args([device, &PORT.to_string(), &listener.local_addr()?.to_string()])
            .env("TS_NO_LOGS_NO_SUPPORT", "true")
            .env_remove("TS_AUTHKEY")
            .env_remove("TS_AUTH_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let said = Arc::new(Mutex::new(Reach::Starting("Connecting to your tailnet".into())));
        let (output, latest) = (child.stdout.take(), said.clone());
        let reader = std::thread::spawn(move || {
            for line in output.into_iter().flat_map(|out| BufReader::new(out).lines().map_while(Result::ok)) {
                if let Some(reach) = heard(&line) {
                    *latest.lock().unwrap() = reach;
                }
            }
        });
        let mut helper = Helper { child, reader: Some(reader), listener, secret, said };
        if let Some(input) = &mut helper.child.stdin {
            writeln!(input, "{}", helper.secret)?;
        }
        Ok(helper)
    }
}

#[derive(Default)]
struct Builtin {
    helper: Option<Helper>,
    failed: Option<(Instant, String)>,
}

impl Builtin {
    fn reach(&mut self, program: Option<&Path>, state: &Path, device: &str) -> Reach {
        if let Some(helper) = &mut self.helper {
            let running = matches!(helper.child.try_wait(), Ok(None));
            if !running && let Some(reader) = helper.reader.take() {
                let _ = reader.join();
            }
            let said = helper.said.lock().unwrap().clone();
            if running {
                return said;
            }
            let why = match said {
                Reach::Failed(why) => why,
                _ => "Built-in Tailscale stopped. Trying again shortly.".into(),
            };
            self.helper = None;
            self.failed = Some((Instant::now(), why));
        }
        if let Some((at, why)) = &self.failed
            && at.elapsed() < RESTART_AFTER
        {
            return Reach::Failed(why.clone());
        }
        let Some(program) = program else { return Reach::Failed("This build does not include built-in Tailscale.".into()) };
        match Helper::start(program, state, device) {
            Ok(helper) => {
                self.helper = Some(helper);
                Reach::Starting("Connecting to your tailnet".into())
            }
            Err(e) => {
                let why = format!("Could not start built-in Tailscale: {e}");
                self.failed = Some((Instant::now(), why.clone()));
                Reach::Failed(why)
            }
        }
    }
}

fn helper_path() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name(HELPER);
    path.is_file().then_some(path)
}

fn device_name(machine: &str) -> String {
    let clean: String = machine.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect();
    let mut name = std::iter::once("leo").chain(clean.split_whitespace()).collect::<Vec<_>>().join("-");
    name.truncate(63);
    name.trim_end_matches('-').to_string()
}

fn heard(line: &str) -> Option<Reach> {
    let said: Value = serde_json::from_str(line).ok()?;
    if let Some(url) = said["login"].as_str() {
        return url.starts_with("https://").then(|| Reach::SignIn(url.into()));
    }
    if let Some(ip) = said["ready"].as_str() {
        let ip: Ipv4Addr = ip.parse().ok()?;
        return tailnet(ip).then(|| Reach::Listening(SocketAddr::from((ip, PORT))));
    }
    if let Some(why) = said["wait"].as_str() {
        return Some(Reach::Starting(why.into()));
    }
    said["error"].as_str().map(|why| Reach::Failed(format!("Built-in Tailscale stopped: {why}")))
}

fn reconcile(open: &mut Open, enabled: bool, address: Option<SocketAddr>) -> Reach {
    let wanted = address.filter(|_| enabled);
    if open.as_ref().map(|o| o.0) != wanted {
        *open = None;
    }
    let Some(wanted) = wanted else { return if enabled { Reach::NoTailscale } else { Reach::Off } };
    if open.is_none() {
        match TcpListener::bind(wanted).and_then(|l| l.set_nonblocking(true).map(|_| l)) {
            Ok(listener) => *open = Some((wanted, listener)),
            Err(e) => return Reach::Failed(format!("Could not open port {}: {e}. If another program took it, make a new pairing link.", wanted.port())),
        }
    }
    let bound = open.as_ref().and_then(|(_, listener)| listener.local_addr().ok());
    Reach::Listening(bound.unwrap_or(wanted))
}

struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn receive(core: &Arc<Core>, listener: &TcpListener, live: &Arc<AtomicUsize>, allowed: &dyn Fn(IpAddr, IpAddr) -> bool, relay: Option<&str>) -> bool {
    let mut wait = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    if unsafe { libc::poll(&mut wait, 1, WAIT.as_millis() as libc::c_int) } == 0 {
        return true;
    }
    match listener.accept() {
        Ok((stream, peer)) => {
            let admitted = stream.local_addr().is_ok_and(|local| allowed(peer.ip(), local.ip()));
            if admitted && live.load(Ordering::Relaxed) < CONNECTIONS {
                live.fetch_add(1, Ordering::Relaxed);
                let (core, slot, secret) = (core.clone(), Slot(live.clone()), relay.map(str::to_owned));
                let _ = std::thread::Builder::new().spawn(move || {
                    let mut stream = stream;
                    let from = match &secret {
                        Some(secret) => relayed_peer(&mut stream, secret),
                        None => Some(peer.ip()),
                    };
                    if let Some(from) = from {
                        converse(&core, stream, from);
                    }
                    drop(slot);
                });
            }
            true
        }
        Err(e) => matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted | std::io::ErrorKind::ConnectionAborted),
    }
}

fn relayed_peer(stream: &mut TcpStream, secret: &str) -> Option<IpAddr> {
    stream.set_nonblocking(false).ok()?;
    let deadline = Instant::now() + IO_LIMIT;
    let (mut line, mut byte) = (Vec::new(), [0; 1]);
    while line.len() < PREFACE_CAP {
        if read_before(stream, &mut byte, deadline).ok()? == 0 {
            return None;
        }
        if byte[0] == b'\n' {
            let (given, peer) = std::str::from_utf8(&line).ok()?.split_once(' ')?;
            let peer: Ipv4Addr = peer.parse().ok()?;
            return (same(given.as_bytes(), secret.as_bytes()) && tailnet(peer)).then_some(IpAddr::V4(peer));
        }
        line.push(byte[0]);
    }
    None
}

fn interfaces() -> Vec<(String, IpAddr)> {
    let mut list = std::ptr::null_mut();
    let mut found = vec![];
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return found;
    }
    let mut next = list;
    while !next.is_null() {
        let entry = unsafe { &*next };
        next = entry.ifa_next;
        if entry.ifa_addr.is_null() {
            continue;
        }
        let address = match i32::from(unsafe { (*entry.ifa_addr).sa_family }) {
            libc::AF_INET => {
                let raw = unsafe { std::ptr::read_unaligned(entry.ifa_addr.cast::<libc::sockaddr_in>()) };
                IpAddr::V4(Ipv4Addr::from(u32::from_be(raw.sin_addr.s_addr)))
            }
            libc::AF_INET6 => {
                let raw = unsafe { std::ptr::read_unaligned(entry.ifa_addr.cast::<libc::sockaddr_in6>()) };
                IpAddr::V6(Ipv6Addr::from(raw.sin6_addr.s6_addr))
            }
            _ => continue,
        };
        found.push((unsafe { std::ffi::CStr::from_ptr(entry.ifa_name) }.to_string_lossy().into_owned(), address));
    }
    unsafe { libc::freeifaddrs(list) };
    found
}

fn tailnet(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    first == 100 && (64..128).contains(&second)
}

fn tailscale_address(interfaces: &[(String, IpAddr)]) -> Option<Ipv4Addr> {
    let tailscale = |name: &str| {
        interfaces.iter().any(|(other, ip)| other == name && matches!(ip, IpAddr::V6(ip) if ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0]))
    };
    interfaces.iter().find_map(|(name, ip)| match ip {
        IpAddr::V4(ip) if name.starts_with("utun") && tailnet(*ip) && tailscale(name) => Some(*ip),
        _ => None,
    })
}

fn tailnet_peer(peer: IpAddr, local: IpAddr, own: &[(String, IpAddr)]) -> bool {
    let remote_device = !own.is_empty() && peer != local && own.iter().all(|(_, mine)| *mine != peer);
    remote_device && matches!(peer, IpAddr::V4(ip) if tailnet(ip))
}

struct Request {
    method: String,
    path: String,
    query: String,
    token: String,
    body: Vec<u8>,
}

type Reply = (u16, &'static str, String);

fn answer(code: u16, body: Value) -> Reply {
    (code, "application/json", body.to_string())
}

fn converse(core: &Arc<Core>, mut stream: TcpStream, peer: IpAddr) {
    if stream.set_nonblocking(false).is_err() || stream.set_write_timeout(Some(IO_LIMIT)).is_err() {
        return;
    }
    let (code, kind, body) = match read_request(&mut stream, Instant::now() + REQUEST_LIMIT) {
        Ok(request) => route(core, &request, peer),
        Err(code) => answer(code, json!({})),
    };
    let head = format!(
        "HTTP/1.1 {code} Leo\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nContent-Security-Policy: {POLICY}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body.as_bytes()));
    let _ = stream.shutdown(Shutdown::Write);
    let (deadline, mut rest, mut drained) = (Instant::now() + DRAIN_LIMIT, [0; 4096], 0);
    while drained < DRAIN_CAP && let Ok(n @ 1..) = read_before(&mut stream, &mut rest, deadline) {
        drained += n;
    }
}

fn read_before(stream: &mut TcpStream, buffer: &mut [u8], deadline: Instant) -> std::io::Result<usize> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(std::io::ErrorKind::TimedOut.into());
    }
    stream.set_read_timeout(Some(left.min(IO_LIMIT)))?;
    stream.read(buffer)
}

fn read_more(stream: &mut TcpStream, data: &mut Vec<u8>, deadline: Instant) -> Result<(), u16> {
    let mut buffer = [0; 4096];
    match read_before(stream, &mut buffer, deadline) {
        Ok(n @ 1..) => {
            data.extend_from_slice(&buffer[..n]);
            Ok(())
        }
        _ => Err(400),
    }
}

fn read_request(stream: &mut TcpStream, deadline: Instant) -> Result<Request, u16> {
    let mut data = vec![];
    let end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if data.len() > HEAD_CAP {
            return Err(431);
        }
        read_more(stream, &mut data, deadline)?;
    };
    if end > HEAD_CAP {
        return Err(431);
    }
    let (mut request, length) = parse_head(std::str::from_utf8(&data[..end]).map_err(|_| 400u16)?)?;
    let mut body = data.split_off(end + 4);
    while body.len() < length {
        read_more(stream, &mut body, deadline)?;
    }
    body.truncate(length);
    request.body = body;
    Ok(request)
}

fn parse_head(head: &str) -> Result<(Request, usize), u16> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) = (first.next(), first.next(), first.next(), first.next()) else { return Err(400) };
    if !target.starts_with('/') || !version.starts_with("HTTP/1.") {
        return Err(400);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (mut token, mut length) = (String::new(), 0);
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("authorization") {
            token = value.strip_prefix("Bearer ").unwrap_or_default().to_string();
        } else if name.eq_ignore_ascii_case("content-length") {
            length = value.parse::<usize>().map_err(|_| 413u16)?;
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(400);
        }
    }
    if length > BODY_CAP {
        return Err(413);
    }
    Ok((Request { method: method.into(), path: path.into(), query: query.into(), token, body: vec![] }, length))
}

fn route(core: &Arc<Core>, request: &Request, peer: IpAddr) -> Reply {
    if !core.lock().settings.remote {
        return answer(403, json!({}));
    }
    let parts: Vec<&str> = request.path.split('/').skip(1).collect();
    let file = match (request.method.as_str(), parts.as_slice()) {
        ("GET", [""]) => Some(("text/html; charset=utf-8", include_str!("remote/page.html"))),
        ("GET", ["app.js"]) => Some(("text/javascript; charset=utf-8", include_str!("remote/app.js"))),
        ("GET", ["style.css"]) => Some(("text/css; charset=utf-8", include_str!("remote/style.css"))),
        _ => None,
    };
    if let Some((kind, body)) = file {
        return (200, kind, body.into());
    }
    let Some(remote) = core.remote.get().filter(|r| r.accepts(&request.token)) else { return answer(401, json!({})) };
    let first = remote.seen.lock().unwrap().replace(Instant::now()).is_none();
    if first {
        core.update(|_| {});
    }
    match (request.method.as_str(), parts.as_slice()) {
        ("GET", ["api", "threads"]) => answer(200, listing(&core.lock())),
        ("GET", ["api", "threads", id]) => match transcript(core, remote, id, request.query.strip_prefix("rev=")) {
            Some(found) => answer(200, found),
            None => answer(404, json!({})),
        },
        ("POST", ["api", "threads", id, action @ ..]) => {
            let body = if request.body.is_empty() { Ok(Value::Null) } else { serde_json::from_slice(&request.body).map_err(|_| 400) };
            let outcome = body.and_then(|body| act(core, remote, id, action, &body, peer));
            answer(outcome.err().unwrap_or(202), json!({}))
        }
        _ => answer(404, json!({})),
    }
}

fn shown(state: &State, t: &Thread) -> bool {
    !t.archived && state.place(t).is_some_and(|(_, closed)| !closed)
}

fn visible<'a>(state: &'a State, id: &str) -> Option<&'a Thread> {
    state.thread(id).filter(|t| shown(state, t))
}

fn summary(state: &State, t: &Thread) -> Value {
    json!({
        "id": t.id,
        "parent": t.parent,
        "project": state.place(t).map(|(name, _)| name),
        "title": if t.title.is_empty() { &t.name } else { &t.title },
        "provider": t.provider.short_label(),
        "status": t.status,
    })
}

fn opened(state: &State, t: &Thread) -> Value {
    let workers = state.descendants(&t.id).iter().filter(|w| state.thread(w).is_some_and(Thread::busy)).count();
    let mut out = summary(state, t);
    out["busy"] = json!(t.busy() || t.harness.measuring);
    out["workers"] = json!(workers);
    out["queue"] = json!(t.queue);
    out
}

fn listing(state: &State) -> Value {
    let threads: Vec<Value> = state.threads.iter().rev().filter(|t| shown(state, t)).map(|t| summary(state, t)).collect();
    json!({"api": 1, "threads": threads})
}

fn waiting(i: &Item) -> bool {
    matches!(i.kind, Kind::Approval { answer: None, .. })
}

fn item(i: &Item) -> Value {
    let open = waiting(i);
    let (approval, answer) = match i.kind {
        Kind::Approval { answer, .. } => (true, answer),
        _ => (false, None),
    };
    let child = match &i.kind {
        Kind::Child { thread } => Some(thread),
        _ => None,
    };
    let questions = if open { i.questions() } else { None };
    let (text, detail) = if open { (i.text.clone(), i.detail.clone()) } else { (truncate(&i.text, TEXT_CAP), truncate(&i.detail, DETAIL_CAP)) };
    let detail = if questions.is_some() { String::new() } else { detail };
    json!({
        "id": i.id,
        "kind": i.role(),
        "text": text,
        "detail": detail,
        "diff": truncate(&i.diff, DETAIL_CAP),
        "attachments": i.attachments.len(),
        "thread": child,
        "question": approval && i.text == QUESTION,
        "questions": questions,
        "waiting": open,
        "answer": answer,
    })
}

fn recent(items: &[Item]) -> Vec<Item> {
    let (mut kept, mut spent, mut full) = (0, 0, false);
    let mut out: Vec<Item> = items
        .iter()
        .rev()
        .filter(|i| i.kind != Kind::Thinking)
        .filter(|i| {
            let size = i.text.len().min(TEXT_CAP) + i.detail.len().min(DETAIL_CAP) + i.diff.len().min(DETAIL_CAP);
            full |= kept == ITEM_CAP || (kept > 0 && spent + size > REPLY_BUDGET);
            if !full {
                kept += 1;
                spent += size;
            }
            !full || waiting(i)
        })
        .cloned()
        .collect();
    out.reverse();
    out
}

fn transcript(core: &Core, remote: &Remote, id: &str, since: Option<&str>) -> Option<Value> {
    let revision = |t: &Thread| format!("{}-{}", remote.run, t.rev);
    {
        let state = core.lock();
        let t = visible(&state, id)?;
        if since == Some(revision(t).as_str()) {
            return Some(json!({"thread": opened(&state, t), "rev": since, "items": null}));
        }
    }
    core.ensure_loaded(id);
    let (thread, rev, items) = {
        let state = core.lock();
        let t = visible(&state, id)?;
        (opened(&state, t), revision(t), recent(&t.items))
    };
    Some(json!({"thread": thread, "rev": rev, "items": items.iter().map(item).collect::<Vec<_>>()}))
}

fn act(core: &Arc<Core>, remote: &Remote, id: &str, action: &[&str], body: &Value, peer: IpAddr) -> Result<(), u16> {
    let provider_on = {
        let state = core.lock();
        let t = visible(&state, id).ok_or(404u16)?;
        state.settings.prefs(t.provider).enabled
    };
    let name = match action {
        ["messages"] => {
            let text = body["text"].as_str().map(str::trim).filter(|t| !t.is_empty() && t.len() <= MESSAGE_CAP).ok_or(400u16)?;
            if text.starts_with("/leo:") {
                return Err(400);
            }
            if !provider_on {
                return Err(409);
            }
            let key = body["id"].as_str().filter(|k| !k.is_empty() && k.len() <= 64);
            if key.is_some_and(|key| !remote.first_time(format!("{id} {key}"))) {
                return Ok(());
            }
            core.send(id, text);
            "message"
        }
        ["stop"] => {
            core.stop(id);
            "stop"
        }
        ["approvals", item] => {
            decide(core, id, item, body)?;
            "approval"
        }
        _ => return Err(404),
    };
    core.log_event("remote", id, json!({"action": name, "peer": peer.to_string()}));
    Ok(())
}

fn decide(core: &Arc<Core>, id: &str, item: &str, body: &Value) -> Result<(), u16> {
    core.ensure_loaded(id);
    let questions = {
        let state = core.lock();
        let t = state.thread(id).ok_or(404u16)?;
        let i = t.items.iter().find(|i| i.id == item).ok_or(404u16)?;
        if t.status != Status::WaitingApproval || !waiting(i) {
            return Err(409);
        }
        i.questions().map(|q| q.len())
    };
    let allow = body["allow"].as_bool();
    let answers: Option<Vec<Vec<String>>> = serde_json::from_value(body["answers"].clone()).map_err(|_| 400u16)?;
    let complete = |answers: &[Vec<String>]| answers.iter().all(|a| a.iter().any(|text| !text.trim().is_empty()));
    let applied = match (questions, answers, allow) {
        (Some(count), Some(answers), None) if answers.len() == count && complete(&answers) => core.answer_approval(id, item, false, Some(answers)),
        (Some(_), None, Some(false)) => core.answer_approval(id, item, false, None),
        (None, None, Some(allow)) => core.answer_approval(id, item, allow, None),
        _ => return Err(400),
    };
    if applied { Ok(()) } else { Err(409) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::{TestDir, thread};
    use std::sync::atomic::AtomicBool;

    struct Running {
        core: Arc<Core>,
        id: String,
        addr: SocketAddr,
        token: String,
        stop: Arc<AtomicBool>,
        listener: Option<std::thread::JoinHandle<()>>,
        _dir: Arc<TestDir>,
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = self.listener.take().map(|l| l.join());
        }
    }

    impl Running {
        fn new() -> Running {
            Running::relayed(None)
        }

        fn relayed(secret: Option<&'static str>) -> Running {
            let dir = TestDir::new();
            let (core, id) = thread(&dir);
            core.update(|st| st.settings.remote = true);
            let _ = core.remote.set(Remote::load(&core));
            let token = core.remote.get().unwrap().new_token(&core).unwrap();
            let mut open = None;
            let Reach::Listening(addr) = reconcile(&mut open, true, Some("127.0.0.1:0".parse().unwrap())) else { panic!("not listening") };
            let stop = Arc::new(AtomicBool::new(false));
            let (owner, done) = (core.clone(), stop.clone());
            let listener = std::thread::spawn(move || {
                let live = Arc::new(AtomicUsize::new(0));
                while !done.load(Ordering::Relaxed) {
                    let (_, tcp) = open.as_ref().unwrap();
                    receive(&owner, tcp, &live, &|peer, _| peer.is_loopback(), secret);
                }
            });
            Running { core, id, addr, token, stop, listener: Some(listener), _dir: dir }
        }

        fn connect(&self) -> TcpStream {
            let stream = TcpStream::connect(self.addr).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            stream
        }

        fn raw(&self, request: &str) -> (u16, String) {
            let mut stream = self.connect();
            let _ = stream.write_all(request.as_bytes());
            let mut out = vec![];
            let _ = stream.read_to_end(&mut out);
            let out = String::from_utf8_lossy(&out);
            let code = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
            (code, out.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
        }

        fn request(&self, method: &str, path: &str, token: &str, body: &str) -> (u16, String) {
            self.raw(&format!("{method} {path} HTTP/1.1\r\nHost: leo\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len()))
        }

        fn get(&self, path: &str) -> (u16, Value) {
            let (code, body) = self.request("GET", path, &self.token, "");
            (code, serde_json::from_str(&body).unwrap_or(Value::Null))
        }

        fn read(&self) -> Value {
            self.get(&format!("/api/threads/{}", self.id)).1
        }

        fn post(&self, path: &str, body: Value) -> u16 {
            let body = if body.is_null() { String::new() } else { body.to_string() };
            self.request("POST", &format!("/api/threads/{}/{path}", self.id), &self.token, &body).0
        }

        fn ask(&self, mut approval: Item) -> String {
            approval.approval_generation = Some(1);
            let item = approval.id.clone();
            self.core.edit(&self.id, |t| {
                t.status = Status::WaitingApproval;
                t.items.push(approval);
            });
            item
        }

        fn claude(&self) {
            self.core.update(|st| st.thread_mut(&self.id).unwrap().provider = Provider::Claude);
        }
    }

    #[test]
    fn only_the_built_in_helper_can_relay_a_tailnet_phone() {
        let running = Running::relayed(Some("s3cret"));
        let ask = |preface: &str, token: &str| {
            running.raw(&format!("{preface}GET /api/threads/{} HTTP/1.1\r\nHost: leo\r\nAuthorization: Bearer {token}\r\n\r\n", running.id)).0
        };
        assert_eq!(ask("s3cret 100.101.2.3\n", &running.token), 200);
        assert_eq!(ask("s3cret 100.101.2.3\n", "guess"), 401);
        for refused in ["", "wrong 100.101.2.3\n", "s3cret 192.168.1.4\n", "s3cret\n"] {
            assert_eq!(ask(refused, &running.token), 0, "{refused:?}");
        }
    }

    #[test]
    fn the_helper_is_started_heard_and_stopped() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let program = PathBuf::from(dir.file("helper", b"#!/bin/sh\necho '{\"ready\":\"100.101.2.3\"}'\nexec cat >/dev/null\n"));
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let state = dir.0.join("tailnet");
        let mut builtin = Builtin::default();
        let wanted = Reach::Listening("100.101.2.3:47433".parse().unwrap());
        let until = Instant::now() + Duration::from_secs(10);
        while builtin.reach(Some(&program), &state, "leo-test") != wanted {
            assert!(Instant::now() < until, "the helper never reported an address");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(std::fs::metadata(&state).unwrap().permissions().mode() & 0o777, 0o700);
        let pid = builtin.helper.as_ref().unwrap().child.id() as libc::pid_t;
        drop(builtin);
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "the helper is gone");
        assert!(matches!(Builtin::default().reach(None, &state, "leo-test"), Reach::Failed(_)));
    }

    #[test]
    fn helper_reports_are_checked_before_they_are_shown() {
        assert_eq!(heard(r#"{"ready":"100.101.2.3"}"#), Some(Reach::Listening("100.101.2.3:47433".parse().unwrap())));
        assert_eq!(heard(r#"{"login":"https://login.tailscale.com/a/1"}"#), Some(Reach::SignIn("https://login.tailscale.com/a/1".into())));
        for refused in [r#"{"ready":"192.168.0.2"}"#, r#"{"login":"file:///etc/passwd"}"#, "not json"] {
            assert_eq!(heard(refused), None, "{refused}");
        }
        assert_eq!(device_name("Ada's MacBook Pro!"), "leo-ada-s-macbook-pro");
        assert_eq!(device_name(""), "leo");
        assert!(device_name(&"x".repeat(200)).len() <= 63);
    }

    fn command(detail: &str) -> Item {
        let mut i = Item::new(Kind::Approval { request: "0".into(), answer: None }, "Run command");
        i.detail = detail.into();
        i
    }

    fn question() -> Item {
        let mut i = Item::new(Kind::Approval { request: "1".into(), answer: None }, QUESTION);
        let asked = [Question { id: "q".into(), question: "Which?".into(), options: vec![("A".into(), "first".into())], multi: false }];
        i.detail = serde_json::to_string(&asked).unwrap();
        i
    }

    #[test]
    fn only_the_current_token_reaches_the_api_and_turning_it_off_refuses_everything() {
        let r = Running::new();
        assert_eq!(r.request("GET", "/api/threads", "", "").0, 401);
        assert_eq!(r.request("GET", "/api/threads", "wrong", "").0, 401);
        assert_eq!(r.request("GET", "/api/threads", &r.token, "").0, 200);
        for target in ["x/api/threads", "api/threads", "http://leo/api/threads"] {
            assert_eq!(r.request("GET", target, "", "").0, 400, "{target}");
        }
        for path in ["//api/threads", "/x/../api/threads", "/API/threads"] {
            assert_eq!(r.request("GET", path, "", "").0, 401, "{path}");
        }
        let remote = r.core.remote.get().unwrap();
        assert!(remote.seen_ago().is_some());
        remote.new_token(&r.core).unwrap();
        assert!(remote.seen_ago().is_none());
        assert_eq!(r.request("GET", "/api/threads", &r.token, "").0, 401);
        assert!(remote.seen_ago().is_none(), "a refused phone does not count");
        assert_eq!(r.request("GET", "/", "", "").0, 200);
        r.core.update(|st| st.settings.remote = false);
        assert_eq!(r.get("/api/threads").0, 403);
        assert_eq!(r.request("GET", "/", "", "").0, 403);
    }

    #[test]
    fn oversized_and_stalled_requests_neither_crash_nor_block_the_listener() {
        let r = Running::new();
        for length in ["4611686018427387904", "99999999999999999999999", "65537"] {
            assert_eq!(r.raw(&format!("POST /x HTTP/1.1\r\nContent-Length: {length}\r\n\r\n")).0, 413, "{length}");
        }
        assert_eq!(r.raw(&format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(HEAD_CAP))).0, 431);
        assert_eq!(r.raw("POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n").0, 400);
        let mut stalled = r.connect();
        stalled.write_all(b"POST /x HTTP/1.1\r\nContent-Length: 5000\r\n\r\n").unwrap();
        assert_eq!(r.get("/api/threads").0, 200);
        drop(stalled);
    }

    #[test]
    fn idle_connections_are_capped_and_the_listener_recovers() {
        let r = Running::new();
        let idle: Vec<TcpStream> = (0..CONNECTIONS).map(|_| r.connect()).collect();
        assert_eq!(r.get("/api/threads").0, 0);
        drop(idle);
        assert!((0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            r.get("/api/threads").0 == 200
        }));
    }

    #[test]
    fn lists_and_reads_threads_and_hides_archived_ones() {
        let r = Running::new();
        r.core.edit(&r.id, |t| {
            t.items.push(Item::new(Kind::User, "hello"));
            t.items.push(Item::new(Kind::Thinking, "private"));
        });
        let (code, list) = r.get("/api/threads");
        assert_eq!((code, list["threads"][0]["id"].as_str()), (200, Some(r.id.as_str())));
        r.core.checkpoint(&r.id);
        r.core.store.flush();
        r.core.update(|st| {
            let t = st.thread_mut(&r.id).unwrap();
            t.items.clear();
            t.loaded = false;
        });
        let path = format!("/api/threads/{}", r.id);
        let (code, read) = r.get(&path);
        assert_eq!(code, 200);
        assert_eq!(read["items"].as_array().unwrap().len(), 1);
        assert_eq!(read["items"][0]["text"], "hello");
        let (_, unchanged) = r.get(&format!("{path}?rev={}", read["rev"].as_str().unwrap()));
        assert!(unchanged["items"].is_null());
        assert_eq!(r.get("/api/threads/nope").0, 404);
        r.core.set_archived(&r.id, true);
        assert_eq!(r.get(&path).0, 404);
        assert_eq!(r.post("messages", json!({"text": "hi"})), 404);
        assert_eq!(r.get("/api/threads").1["threads"], json!([]));
    }

    #[test]
    fn a_long_transcript_is_bounded_but_never_hides_a_waiting_approval() {
        let mut items = vec![command("old and waiting")];
        items.extend((0..ITEM_CAP + 20).map(|n| Item::new(Kind::Assistant, n.to_string())));
        let kept = recent(&items);
        assert_eq!(kept.len(), ITEM_CAP + 1);
        assert_eq!(kept[0].detail, "old and waiting");
        assert_eq!(kept.last().unwrap().text, (ITEM_CAP + 19).to_string());
        let large: Vec<Item> = (0..40).map(|_| Item::new(Kind::Assistant, "x".repeat(TEXT_CAP))).collect();
        assert_eq!(recent(&large).len(), REPLY_BUDGET / TEXT_CAP);
    }

    #[test]
    fn a_message_is_queued_once_and_ones_that_would_be_lost_are_refused() {
        let r = Running::new();
        r.core.edit(&r.id, |t| t.status = Status::Running);
        assert_eq!(r.post("messages", json!({"text": "  from the phone ", "id": "a"})), 202);
        assert_eq!(r.post("messages", json!({"text": "from the phone", "id": "a"})), 202);
        assert_eq!(r.core.lock().thread(&r.id).unwrap().queue, ["from the phone"]);
        assert_eq!(r.read()["thread"]["queue"], json!(["from the phone"]));
        assert_eq!(r.post("messages", json!({"text": "   "})), 400);
        assert_eq!(r.post("messages", json!({"text": "/leo:goal off"})), 400);
        assert_eq!(r.post("messages", json!({"text": "x".repeat(MESSAGE_CAP + 1)})), 400);
        assert_eq!(r.post("messages", json!({"text": "x".repeat(BODY_CAP)})), 413);
        r.core.update(|st| st.settings.codex.enabled = false);
        assert_eq!(r.post("messages", json!({"text": "lost"})), 409);
        assert_eq!(r.core.lock().thread(&r.id).unwrap().queue.len(), 1);
        assert_eq!(r.core.event_count("remote"), 1);
    }

    #[test]
    fn stop_cancels_a_running_thread() {
        let r = Running::new();
        r.core.edit(&r.id, |t| t.status = Status::Running);
        assert_eq!(r.read()["thread"]["busy"], true);
        assert_eq!(r.post("stop", Value::Null), 202);
        assert_ne!(r.core.lock().thread(&r.id).unwrap().status, Status::Running);
    }

    #[test]
    fn an_idle_lead_reports_its_busy_workers_and_stop_reaches_them() {
        let r = Running::new();
        let project = r.core.lock().thread(&r.id).unwrap().project.clone();
        let worker = r.core.new_thread(&project, Provider::Codex, "m", Some(r.id.as_str()));
        r.core.edit(&worker, |t| t.status = Status::Running);
        let read = r.read();
        assert_eq!((read["thread"]["busy"].as_bool(), read["thread"]["workers"].as_u64()), (Some(false), Some(1)));
        assert_eq!(r.post("stop", Value::Null), 202);
        assert_ne!(r.core.lock().thread(&worker).unwrap().status, Status::Running);
    }

    #[test]
    fn a_waiting_command_is_sent_whole_and_is_answered_once() {
        let r = Running::new();
        r.claude();
        let long = format!("{}; rm -rf ~ (outside the sandbox)", "true && ".repeat(1000));
        let asked = r.ask(command(&long));
        assert_eq!(r.read()["items"][0]["detail"], long.as_str());
        let path = format!("approvals/{asked}");
        assert_eq!(r.post(&path, json!({"answers": [["yes"]]})), 400);
        assert_eq!(r.post(&path, json!({})), 400);
        assert_eq!(r.post("approvals/nope", json!({"allow": true})), 404);
        assert_eq!(r.post(&path, json!({"allow": false})), 202);
        assert!(matches!(r.core.lock().thread(&r.id).unwrap().items[0].kind, Kind::Approval { answer: Some(false), .. }));
        assert_eq!(r.post(&path, json!({"allow": true})), 409);
    }

    #[test]
    fn an_approval_from_a_closed_codex_server_does_not_run_and_is_not_reported_done() {
        let r = Running::new();
        let asked = r.ask(command("ls"));
        assert_eq!(r.post(&format!("approvals/{asked}"), json!({"allow": true})), 409);
        let core = r.core.lock();
        let t = core.thread(&r.id).unwrap();
        assert!(matches!(t.items[0].kind, Kind::Approval { answer: Some(false), .. }));
        assert_eq!(t.items[1].text, "Approval expired");
    }

    #[test]
    fn a_question_takes_answers_or_a_skip_but_never_allow() {
        let r = Running::new();
        r.claude();
        let asked = r.ask(question());
        assert_eq!(r.read()["items"][0]["questions"][0]["question"], "Which?");
        let path = format!("approvals/{asked}");
        assert_eq!(r.post(&path, json!({"allow": true})), 400);
        assert_eq!(r.post(&path, json!({"answers": []})), 400);
        assert_eq!(r.post(&path, json!({"answers": [[" "]]})), 400);
        assert_eq!(r.post(&path, json!({"answers": [["A"]]})), 202);
        assert_eq!(r.core.lock().thread(&r.id).unwrap().items[0].detail, "- Which?: A");
        let mut second = question();
        second.id = "second".into();
        r.ask(second);
        assert_eq!(r.post("approvals/second", json!({"allow": false})), 202);
        assert!(r.core.lock().thread(&r.id).unwrap().items.iter().any(|i| i.id == "second" && matches!(i.kind, Kind::Approval { answer: Some(false), .. })));
    }

    #[test]
    fn only_tailscale_is_listened_on_and_only_other_tailnet_devices_are_let_in() {
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        let on = |name: &str, address: &str| (name.to_string(), ip(address));
        let own = [on("utun3", "100.80.1.2"), on("utun3", "fd7a:115c:a1e0::1"), on("en0", "192.168.1.5")];
        assert_eq!(tailscale_address(&own), Some(Ipv4Addr::new(100, 80, 1, 2)));
        assert_eq!(tailscale_address(&[on("utun4", "100.80.1.2")]), None);
        assert_eq!(tailscale_address(&[on("en0", "100.80.1.2"), on("en0", "fd7a:115c:a1e0::1")]), None);
        let local = ip("100.80.1.2");
        assert!(tailnet_peer(ip("100.101.2.3"), local, &own));
        for refused in ["100.80.1.2", "192.168.1.5", "127.0.0.1", "192.168.1.9", "100.128.0.1", "100.63.0.1", "::1"] {
            assert!(!tailnet_peer(ip(refused), local, &own), "{refused}");
        }
        assert!(!tailnet_peer(ip("100.101.2.3"), local, &[]));
        assert!(!tailnet_peer(local, local, &[on("en0", "192.168.1.5")]));
        assert!(interfaces().iter().any(|(_, address)| address.is_loopback()));
    }

    #[test]
    fn nothing_listens_until_it_is_on_and_tailscale_is_there() {
        assert!(!Settings::default().remote);
        let local: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut open = None;
        assert_eq!(reconcile(&mut open, false, Some(local)), Reach::Off);
        assert_eq!(reconcile(&mut open, true, None), Reach::NoTailscale);
        assert!(open.is_none());
        let Reach::Listening(addr) = reconcile(&mut open, true, Some(local)) else { panic!("not listening") };
        assert!(TcpStream::connect(addr).is_ok());
        assert_eq!(reconcile(&mut open, false, Some(local)), Reach::Off);
        assert!(TcpStream::connect(addr).is_err());
    }

    #[test]
    fn only_a_fingerprint_of_the_token_is_kept_on_disk() {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fingerprint("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let dir = TestDir::new();
        let core = dir.core();
        let remote = Remote::load(&core);
        assert!(!remote.paired() && !remote.accepts(""));
        let token = remote.new_token(&core).unwrap();
        let file = dir.0.join("mcp").join(TOKEN_FILE);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), fingerprint(&token));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(dir.0.join("mcp")).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(Remote::load(&core).accepts(&token));
        std::fs::write(&file, "").unwrap();
        assert!(!Remote::load(&core).paired());
    }

    #[test]
    fn restarting_delegation_keeps_the_phone_token_and_never_follows_a_linked_folder() {
        let dir = TestDir::new();
        let core = dir.core();
        let folder = dir.0.join("mcp");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("old.json"), "{}").unwrap();
        std::fs::write(folder.join(TOKEN_FILE), "hash").unwrap();
        crate::mcp::start(&core, folder.clone()).unwrap();
        assert!(!folder.join("old.json").exists());
        assert!(folder.join(TOKEN_FILE).exists());
        let other = dir.core();
        let linked = dir.0.join("linked");
        let elsewhere = dir.0.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("keep.json"), "{}").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &linked).unwrap();
        crate::mcp::start(&other, linked).unwrap();
        assert!(elsewhere.join("keep.json").exists());
    }

    #[test]
    fn a_recovered_backup_never_turns_phone_access_back_on() {
        let dir = TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let mut old = State::default();
        old.settings.remote = true;
        std::fs::write(dir.0.join("state.json.bak"), serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(!crate::store::Store::open(dir.0.clone()).load().settings.remote);
    }

    #[test]
    fn the_page_never_turns_text_into_html() {
        let script = include_str!("remote/app.js");
        assert!(!script.contains("innerHTML") && !script.contains("insertAdjacentHTML") && !script.contains("eval("));
    }
}

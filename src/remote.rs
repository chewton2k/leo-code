use crate::core::Core;
use crate::state::*;
use serde_json::{Value, json};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server};

const PORT: u16 = 47433;
const TOKEN_FILE: &str = "remote-token";
const BODY_CAP: u64 = 64 * 1024;
const MESSAGE_CAP: usize = 32_000;
const ITEM_CAP: usize = 200;
const TEXT_CAP: usize = 20_000;
const DETAIL_CAP: usize = 4_000;
const WAIT: Duration = Duration::from_millis(500);
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'";

#[derive(Clone, Debug, PartialEq)]
pub enum Reach {
    Off,
    NoTailscale,
    Listening(SocketAddr),
    Failed(String),
}

pub struct Remote {
    reach: Mutex<Reach>,
    token: Mutex<String>,
    run: String,
}

impl Remote {
    fn load(core: &Core) -> Result<Remote, String> {
        let saved = core.store.read_secret(TOKEN_FILE).filter(|t| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()));
        let token = match saved {
            Some(token) => token,
            None => {
                let token = fresh_token();
                core.store.save_secret(TOKEN_FILE, &token)?;
                token
            }
        };
        Ok(Remote { reach: Mutex::new(Reach::Off), token: Mutex::new(token), run: uuid::Uuid::new_v4().simple().to_string() })
    }

    pub fn reach(&self) -> Reach {
        self.reach.lock().unwrap().clone()
    }

    pub fn link(&self) -> Option<String> {
        match self.reach() {
            Reach::Listening(addr) => Some(format!("http://{addr}/#token={}", self.token.lock().unwrap())),
            _ => None,
        }
    }

    pub fn new_token(&self, core: &Core) -> Result<(), String> {
        let token = fresh_token();
        core.store.save_secret(TOKEN_FILE, &token)?;
        *self.token.lock().unwrap() = token;
        Ok(())
    }

    fn accepts(&self, request: &Request) -> bool {
        let expected = format!("Bearer {}", self.token.lock().unwrap());
        request.headers().iter().find(|h| h.field.equiv("Authorization")).is_some_and(|h| same(h.value.as_str().as_bytes(), expected.as_bytes()))
    }

    fn set_reach(&self, reach: Reach) -> bool {
        let mut current = self.reach.lock().unwrap();
        let changed = *current != reach;
        *current = reach;
        changed
    }
}

fn fresh_token() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

pub fn start(core: &Arc<Core>) -> Result<(), String> {
    let remote = Remote::load(core).map_err(|e| format!("Phone access is off: {e}"))?;
    if core.remote.set(remote).is_ok() {
        let weak = Arc::downgrade(core);
        std::thread::spawn(move || supervise(&weak));
    }
    Ok(())
}

type Open = Option<(SocketAddr, Server)>;

fn supervise(core: &Weak<Core>) {
    let mut open: Open = None;
    while let Some(core) = core.upgrade() {
        let Some(remote) = core.remote.get() else { return };
        let enabled = core.lock().settings.remote;
        let address = if enabled { tailscale_address(&interfaces()) } else { None };
        let reach = reconcile(&mut open, enabled, address.map(|ip| SocketAddr::from((ip, PORT))));
        if remote.set_reach(reach) {
            core.update(|_| {});
        }
        match &open {
            Some((_, server)) => receive(&core, server, &|peer| tailnet_peer(peer, &interfaces())),
            None => {
                drop(core);
                std::thread::sleep(WAIT);
            }
        }
    }
}

fn reconcile(open: &mut Open, enabled: bool, address: Option<SocketAddr>) -> Reach {
    let wanted = address.filter(|_| enabled);
    if open.as_ref().map(|o| o.0) != wanted {
        *open = None;
    }
    let Some(wanted) = wanted else { return if enabled { Reach::NoTailscale } else { Reach::Off } };
    if open.is_none() {
        match Server::http(wanted) {
            Ok(server) => *open = Some((wanted, server)),
            Err(e) => return Reach::Failed(format!("Could not open port {}: {e}", wanted.port())),
        }
    }
    let bound = open.as_ref().and_then(|(_, server)| server.server_addr().to_ip());
    Reach::Listening(bound.unwrap_or(wanted))
}

fn receive(core: &Arc<Core>, server: &Server, allowed: &dyn Fn(IpAddr) -> bool) {
    let Ok(Some(request)) = server.recv_timeout(WAIT) else { return };
    let admitted = core.lock().settings.remote && request.remote_addr().is_some_and(|a| allowed(a.ip()));
    if !admitted {
        reply(request, 403, json!({}));
    } else if request.url().starts_with("/api/") && !core.remote.get().is_some_and(|r| r.accepts(&request)) {
        reply(request, 401, json!({}));
    } else {
        let core = core.clone();
        std::thread::spawn(move || serve(&core, request));
    }
}

fn interfaces() -> Vec<(String, Ipv4Addr)> {
    let mut list = std::ptr::null_mut();
    let mut found = vec![];
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return found;
    }
    let mut next = list;
    while !next.is_null() {
        let entry = unsafe { &*next };
        if !entry.ifa_addr.is_null() && i32::from(unsafe { (*entry.ifa_addr).sa_family }) == libc::AF_INET {
            let address = unsafe { std::ptr::read_unaligned(entry.ifa_addr.cast::<libc::sockaddr_in>()) };
            let name = unsafe { std::ffi::CStr::from_ptr(entry.ifa_name) }.to_string_lossy().into_owned();
            found.push((name, Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr))));
        }
        next = entry.ifa_next;
    }
    unsafe { libc::freeifaddrs(list) };
    found
}

fn tailnet(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    first == 100 && (64..128).contains(&second)
}

fn tailscale_address(interfaces: &[(String, Ipv4Addr)]) -> Option<Ipv4Addr> {
    interfaces.iter().find(|(name, ip)| name.starts_with("utun") && tailnet(*ip)).map(|(_, ip)| *ip)
}

fn tailnet_peer(peer: IpAddr, own: &[(String, Ipv4Addr)]) -> bool {
    matches!(peer, IpAddr::V4(ip) if tailnet(ip) && own.iter().all(|(_, mine)| *mine != ip))
}

fn serve(core: &Arc<Core>, mut request: Request) {
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let parts: Vec<&str> = path.split('/').skip(1).collect();
    let method = request.method().clone();
    let peer = request.remote_addr().map(|a| a.ip().to_string()).unwrap_or_default();
    match (method, parts.as_slice()) {
        (Method::Get, [""]) => send(request, 200, "text/html; charset=utf-8", include_str!("remote/page.html").into()),
        (Method::Get, ["app.js"]) => send(request, 200, "text/javascript; charset=utf-8", include_str!("remote/app.js").into()),
        (Method::Get, ["style.css"]) => send(request, 200, "text/css; charset=utf-8", include_str!("remote/style.css").into()),
        (Method::Get, ["api", "threads"]) => {
            let list = listing(&core.lock());
            reply(request, 200, list);
        }
        (Method::Get, ["api", "threads", id]) => match transcript(core, id, query.strip_prefix("rev=")) {
            Some(found) => reply(request, 200, found),
            None => reply(request, 404, json!({})),
        },
        (Method::Post, ["api", "threads", id, action @ ..]) => {
            let outcome = body(&mut request).and_then(|body| act(core, id, action, &body, &peer));
            reply(request, outcome.err().unwrap_or(202), json!({}));
        }
        _ => reply(request, 404, json!({})),
    }
}

fn body(request: &mut Request) -> Result<Value, u16> {
    let mut bytes = vec![];
    request.as_reader().take(BODY_CAP + 1).read_to_end(&mut bytes).map_err(|_| 400u16)?;
    if bytes.len() as u64 > BODY_CAP {
        return Err(413);
    }
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|_| 400)
}

fn reply(request: Request, code: u16, body: Value) {
    send(request, code, "application/json", body.to_string());
}

fn send(request: Request, code: u16, kind: &str, body: String) {
    let mut response = Response::from_string(body).with_status_code(code);
    let headers = [
        ("Content-Type", kind),
        ("Content-Security-Policy", POLICY),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
    ];
    for (name, value) in headers {
        if let Ok(header) = Header::from_bytes(name, value) {
            response.add_header(header);
        }
    }
    let _ = request.respond(response);
}

fn shown(state: &State, t: &Thread) -> bool {
    !t.archived && state.project(&t.project).is_some_and(|p| !p.archived)
}

fn visible<'a>(state: &'a State, id: &str) -> Option<&'a Thread> {
    state.thread(id).filter(|t| shown(state, t))
}

fn summary(state: &State, t: &Thread) -> Value {
    json!({
        "id": t.id,
        "parent": t.parent,
        "project": state.project(&t.project).map(|p| &p.name),
        "title": if t.title.is_empty() { &t.name } else { &t.title },
        "provider": t.provider.short_label(),
        "status": t.status,
    })
}

fn listing(state: &State) -> Value {
    let threads: Vec<Value> = state.threads.iter().rev().filter(|t| shown(state, t)).map(|t| summary(state, t)).collect();
    json!({"threads": threads})
}

fn waiting(i: &Item) -> bool {
    matches!(i.kind, Kind::Approval { answer: None, .. })
}

fn item(i: &Item) -> Value {
    let open = waiting(i);
    let answer = match i.kind {
        Kind::Approval { answer, .. } => answer,
        _ => None,
    };
    let questions = if open { i.questions() } else { None };
    let (text, detail) = if open { (i.text.clone(), i.detail.clone()) } else { (truncate(&i.text, TEXT_CAP), truncate(&i.detail, DETAIL_CAP)) };
    let detail = if questions.is_some() { String::new() } else { detail };
    json!({"id": i.id, "kind": i.role(), "text": text, "detail": detail, "waiting": open, "answer": answer, "questions": questions})
}

fn transcript(core: &Core, id: &str, since: Option<&str>) -> Option<Value> {
    let remote = core.remote.get()?;
    let revision = |t: &Thread| format!("{}-{}", remote.run, t.rev);
    {
        let state = core.lock();
        let t = visible(&state, id)?;
        if since == Some(revision(t).as_str()) {
            return Some(json!({"thread": summary(&state, t), "rev": since, "items": null}));
        }
    }
    core.ensure_loaded(id);
    let (thread, rev, items) = {
        let state = core.lock();
        let t = visible(&state, id)?;
        let from = t.items.len().saturating_sub(ITEM_CAP);
        let items: Vec<Item> = t.items.iter().enumerate().filter(|(n, i)| (*n >= from || waiting(i)) && i.kind != Kind::Thinking).map(|(_, i)| i.clone()).collect();
        (summary(&state, t), revision(t), items)
    };
    Some(json!({"thread": thread, "rev": rev, "items": items.iter().map(item).collect::<Vec<_>>()}))
}

fn act(core: &Arc<Core>, id: &str, action: &[&str], body: &Value, peer: &str) -> Result<(), u16> {
    if visible(&core.lock(), id).is_none() {
        return Err(404);
    }
    let name = match action {
        ["messages"] => {
            let text = body["text"].as_str().map(str::trim).filter(|t| !t.is_empty() && t.len() <= MESSAGE_CAP).ok_or(400u16)?;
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
    core.log_event("remote", id, json!({"action": name, "peer": peer}));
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
    match (questions, answers, allow) {
        (Some(count), Some(answers), None) if answers.len() == count => core.answer_question(id, item, answers),
        (Some(_), None, Some(false)) => core.answer(id, item, false),
        (None, None, Some(allow)) => core.answer(id, item, allow),
        _ => return Err(400),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::{TestDir, thread};
    use std::io::Write;
    use std::net::TcpStream;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Running {
        core: Arc<Core>,
        id: String,
        addr: SocketAddr,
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
            let dir = TestDir::new();
            let (core, id) = thread(&dir);
            core.update(|st| st.settings.remote = true);
            let _ = core.remote.set(Remote::load(&core).unwrap());
            let server = Server::http("127.0.0.1:0").unwrap();
            let addr = server.server_addr().to_ip().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let (owner, done) = (core.clone(), stop.clone());
            let listener = std::thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    receive(&owner, &server, &|ip| ip.is_loopback());
                }
            });
            Running { core, id, addr, stop, listener: Some(listener), _dir: dir }
        }

        fn token(&self) -> String {
            self.core.remote.get().unwrap().token.lock().unwrap().clone()
        }

        fn request(&self, method: &str, path: &str, token: &str, body: &str) -> (u16, String) {
            let mut stream = TcpStream::connect(self.addr).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let head = format!("{method} {path} HTTP/1.1\r\nHost: leo\r\nConnection: close\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n", body.len());
            stream.write_all(head.as_bytes()).unwrap();
            let _ = stream.write_all(body.as_bytes());
            let mut out = vec![];
            let _ = stream.read_to_end(&mut out);
            let out = String::from_utf8_lossy(&out);
            let code = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
            (code, out.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
        }

        fn get(&self, path: &str) -> (u16, Value) {
            let (code, body) = self.request("GET", path, &self.token(), "");
            (code, serde_json::from_str(&body).unwrap_or(Value::Null))
        }

        fn post(&self, path: &str, body: Value) -> u16 {
            let body = if body.is_null() { String::new() } else { body.to_string() };
            self.request("POST", &format!("/api/threads/{}/{path}", self.id), &self.token(), &body).0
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

        fn wait_for(&self, what: impl Fn(&Thread) -> bool) {
            for _ in 0..200 {
                if what(self.core.lock().thread(&self.id).unwrap()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the thread never changed");
        }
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
        let old = r.token();
        assert_eq!(r.request("GET", "/api/threads", &old, "").0, 200);
        r.core.remote.get().unwrap().new_token(&r.core).unwrap();
        assert_eq!(r.request("GET", "/api/threads", &old, "").0, 401);
        assert_eq!(r.request("GET", "/", "", "").0, 200);
        r.core.update(|st| st.settings.remote = false);
        assert_eq!(r.get("/api/threads").0, 403);
        assert_eq!(r.request("GET", "/", "", "").0, 403);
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
    fn a_message_to_a_busy_thread_is_queued_and_bad_ones_are_refused() {
        let r = Running::new();
        r.core.edit(&r.id, |t| t.status = Status::Running);
        assert_eq!(r.post("messages", json!({"text": "  from the phone "})), 202);
        r.wait_for(|t| t.queue == ["from the phone"]);
        assert_eq!(r.post("messages", json!({"text": "   "})), 400);
        assert_eq!(r.post("messages", json!({"text": "x".repeat(MESSAGE_CAP + 1)})), 400);
        assert_eq!(r.post("messages", json!({"text": "x".repeat(BODY_CAP as usize)})), 413);
        assert_eq!(r.core.lock().thread(&r.id).unwrap().queue.len(), 1);
        assert_eq!(r.core.event_count("remote"), 1);
    }

    #[test]
    fn stop_cancels_a_running_thread() {
        let r = Running::new();
        r.core.edit(&r.id, |t| t.status = Status::Running);
        assert_eq!(r.post("stop", Value::Null), 202);
        r.wait_for(|t| t.status != Status::Running);
    }

    #[test]
    fn a_waiting_command_is_sent_whole_and_takes_only_allow() {
        let r = Running::new();
        let long = format!("{}; rm -rf ~ (outside the sandbox)", "true && ".repeat(1000));
        let asked = r.ask(command(&long));
        let (_, read) = r.get(&format!("/api/threads/{}", r.id));
        assert_eq!(read["items"][0]["detail"], long.as_str());
        let path = format!("approvals/{asked}");
        assert_eq!(r.post(&path, json!({"answers": [["yes"]]})), 400);
        assert_eq!(r.post(&path, json!({})), 400);
        assert_eq!(r.post("approvals/nope", json!({"allow": true})), 404);
        assert_eq!(r.post(&path, json!({"allow": false})), 202);
        r.wait_for(|t| matches!(t.items[0].kind, Kind::Approval { answer: Some(false), .. }));
        assert_eq!(r.post(&path, json!({"allow": true})), 409);
    }

    #[test]
    fn an_approval_from_a_closed_codex_server_does_not_run() {
        let r = Running::new();
        let asked = r.ask(command("ls"));
        assert_eq!(r.post(&format!("approvals/{asked}"), json!({"allow": true})), 202);
        r.wait_for(|t| t.items.iter().any(|i| i.text == "Approval expired"));
        assert!(matches!(r.core.lock().thread(&r.id).unwrap().items[0].kind, Kind::Approval { answer: Some(false), .. }));
    }

    #[test]
    fn a_question_takes_answers_or_a_skip_but_never_allow() {
        let r = Running::new();
        r.core.update(|st| st.thread_mut(&r.id).unwrap().provider = Provider::Claude);
        let asked = r.ask(question());
        let (_, read) = r.get(&format!("/api/threads/{}", r.id));
        assert_eq!(read["items"][0]["questions"][0]["question"], "Which?");
        let path = format!("approvals/{asked}");
        assert_eq!(r.post(&path, json!({"allow": true})), 400);
        assert_eq!(r.post(&path, json!({"answers": []})), 400);
        assert_eq!(r.post(&path, json!({"answers": [["A"]]})), 202);
        r.wait_for(|t| t.items[0].detail == "- Which?: A");
    }

    #[test]
    fn only_other_tailnet_devices_are_let_in() {
        let own = [("utun3".to_string(), Ipv4Addr::new(100, 80, 1, 2)), ("en0".to_string(), Ipv4Addr::new(192, 168, 1, 5))];
        assert_eq!(tailscale_address(&own), Some(Ipv4Addr::new(100, 80, 1, 2)));
        assert_eq!(tailscale_address(&own[1..]), None);
        assert_eq!(tailscale_address(&[("en0".to_string(), Ipv4Addr::new(100, 80, 1, 2))]), None);
        assert!(tailnet_peer("100.101.2.3".parse().unwrap(), &own));
        for refused in ["100.80.1.2", "192.168.1.5", "127.0.0.1", "192.168.1.9", "100.128.0.1", "100.63.0.1", "::1"] {
            assert!(!tailnet_peer(refused.parse().unwrap(), &own), "{refused}");
        }
        assert!(interfaces().iter().any(|(_, ip)| ip.is_loopback()));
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
        let closed = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            TcpStream::connect(addr).is_err()
        });
        assert!(closed);
    }

    #[test]
    fn the_token_is_private_survives_a_restart_and_replaces_a_bad_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let core = dir.core();
        let first = Remote::load(&core).unwrap().token.lock().unwrap().clone();
        let file = dir.0.join("mcp").join(TOKEN_FILE);
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(dir.0.join("mcp")).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(*Remote::load(&core).unwrap().token.lock().unwrap(), first);
        std::fs::write(&file, "").unwrap();
        let replaced = Remote::load(&core).unwrap().token.lock().unwrap().clone();
        assert_eq!(replaced.len(), 64);
        assert_ne!(replaced, first);
    }

    #[test]
    fn the_page_never_turns_text_into_html() {
        let script = include_str!("remote/app.js");
        assert!(!script.contains("innerHTML") && !script.contains("insertAdjacentHTML") && !script.contains("eval("));
    }
}

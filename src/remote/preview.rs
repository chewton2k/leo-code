use super::*;
use std::sync::atomic::AtomicU64;

pub(super) const PORT: u16 = 47434;
pub(super) const TLS_PORT: u16 = 8443;
/// Each app keeps a port of its own, so the browser keeps the apps apart. The helper listens on this many.
const SLOTS: u16 = 32;
const SLOTS_FILE: &str = "preview-apps.json";
pub(super) const CONNECTIONS: usize = 48;
const HEAD: usize = 32 * 1024;
const TICKET: Duration = Duration::from_secs(300);
const LIFETIME: Duration = Duration::from_secs(12 * 3600);
const RECHECK: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_secs(600);
const COOKIE: &str = "leo_preview";

#[derive(Default)]
pub(super) struct Preview {
    share: Mutex<Option<Share>>,
    closes: AtomicU64,
    live: Mutex<Vec<(u64, TcpStream)>>,
    connections: AtomicU64,
    checking: Mutex<()>,
    last: Mutex<Option<String>>,
    slots: Mutex<Option<Vec<Slot>>>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Slot {
    app: String,
    used: u64,
    /// Another app had this address before, and the phone has not cleared what it stored yet.
    stale: bool,
}

/// The slot this app already has, or a free one, or else the one opened longest ago.
fn assign(slots: &mut Vec<Slot>, app: &str) -> u16 {
    let used = slots.iter().map(|slot| slot.used).max().unwrap_or(0) + 1;
    let at = slots.iter().position(|slot| slot.app == app).unwrap_or_else(|| {
        let fresh = Slot { app: app.into(), used, stale: false };
        if slots.len() < usize::from(SLOTS) {
            slots.push(fresh);
            return slots.len() - 1;
        }
        let oldest = (0..slots.len()).min_by_key(|&at| slots[at].used).unwrap_or(0);
        slots[oldest] = Slot { stale: true, ..fresh };
        oldest
    });
    slots[at].used = used;
    at as u16
}

/// Whether `host`, as the browser sent it, is the address of this slot.
fn at_slot(host: &str, slot: u16) -> bool {
    host.rsplit_once(':').and_then(|(_, port)| port.parse::<u16>().ok()).is_some_and(|port| port == PORT + slot || port == TLS_PORT + slot)
}

fn own_page(head: &str) -> bool {
    matches!(header(head, "sec-fetch-site"), None | Some("same-origin" | "none"))
        || (head.starts_with("GET ") && header(head, "sec-fetch-mode") == Some("navigate") && header(head, "sec-fetch-dest") == Some("document"))
}

/// A page on any other address, such as another app's tab, must not reach this one.
fn own_origin(head: &str) -> bool {
    let host = header(head, "host").unwrap_or_default();
    headers(head).filter(|(name, _)| name.eq_ignore_ascii_case("origin")).all(|(_, origin)| {
        origin.split_once("://").is_some_and(|(scheme, rest)| matches!(scheme, "http" | "https") && rest.eq_ignore_ascii_case(host))
    })
}

#[derive(Clone)]
struct Share {
    thread: String,
    app: String,
    port: u16,
    slot: u16,
    upstream: SocketAddr,
    device: String,
    machine: String,
    ticket: Option<(String, Instant)>,
    session: String,
    since: Instant,
    checked: Instant,
}

struct Held<'a> {
    preview: &'a Preview,
    id: u64,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.preview.live.lock().unwrap().retain(|(id, _)| *id != self.id);
    }
}

fn secret() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

/// Where to reach the server on `port`, when every program listening there runs from inside one of
/// `roots`, holds none of `barred` and is outside `walled`. The outer `None` means something else holds the port, the inner
/// one that nothing is listening.
fn served_from(port: u16, roots: &[PathBuf], barred: &[PathBuf], walled: &[PathBuf]) -> Option<Option<SocketAddr>> {
    let lsof = |args: &[&str]| {
        let mut command = Command::new("/usr/sbin/lsof");
        command.args(["-nP", "-a"]).args(args);
        match crate::env::run_capped(&mut command, Duration::from_secs(3), 64 * 1024) {
            Ok((status, out, _)) if status.success() => String::from_utf8_lossy(&out).into_owned(),
            _ => String::new(),
        }
    };
    let listening = lsof(&[&format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fptn"]);
    let pids: Vec<&str> = listening.lines().filter_map(|line| line.strip_prefix('p')).collect();
    let ours = |pid: &&str| {
        pid.parse() != Ok(std::process::id())
            && lsof(&["-p", pid, "-d", "cwd", "-Fn"]).lines().filter_map(|line| line.strip_prefix('n')).any(|cwd| {
                let cwd = Path::new(cwd);
                roots.iter().any(|root| cwd.starts_with(root)) && !barred.iter().any(|dir| cwd.starts_with(dir) || dir.starts_with(cwd)) && !walled.iter().any(|dir| cwd.starts_with(dir))
            })
    };
    if pids.is_empty() {
        return Some(None);
    }
    if !pids.iter().all(ours) {
        return None;
    }
    let (mut kind, mut four, mut six) = ("", false, false);
    for line in listening.lines() {
        if let Some(family) = line.strip_prefix('t') {
            kind = family;
        } else if let Some(name) = line.strip_prefix('n') {
            four |= kind == "IPv4" && (name.starts_with("127.0.0.1:") || name.starts_with("*:"));
            six |= kind == "IPv6" && (name.starts_with("[::1]:") || name.starts_with("*:"));
        }
    }
    Some(if four {
        Some(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
    } else {
        six.then(|| SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port)))
    })
}

fn not_served(port: u16) -> (u16, String) {
    (409, format!("Nothing on port {port} is running from this project's folder."))
}

/// The server on `port` this thread may show the phone, and which app that is, or why not.
fn showable(core: &Core, thread: &str, port: u16) -> Result<(Option<SocketAddr>, String), (u16, String)> {
    let cwd = core.script_dir(thread).map_err(|why| (409, why.to_string()))?;
    let (project, path, fixing, walled) = {
        let state = core.lock();
        let t = visible(&state, thread).ok_or((404, "Thread not found.".to_string()))?;
        if t.walled {
            return Err((403, "Apps from a walled thread stay on your Mac.".into()));
        }
        let fixing: Vec<String> = state.threads.iter().filter(|o| o.fixing() || (o.walled && state.working(&o.id))).map(|o| crate::state::thread_dir(&state, o)).collect();
        let walled: Vec<String> = state.threads.iter().filter(|o| o.walled && !o.worktree_pending && !(o.archived && o.cwd.is_none())).map(|o| crate::state::thread_dir(&state, o)).collect();
        (t.project.clone(), state.project(&t.project).map(|p| p.path.clone()), fixing, walled)
    };
    let real = |path: &String| std::fs::canonicalize(path).ok().filter(|path| path.parent().is_some());
    let roots: Vec<PathBuf> = path.iter().chain([&cwd]).filter_map(real).collect();
    let barred: Vec<PathBuf> = fixing.iter().filter_map(real).collect();
    let walled: Vec<PathBuf> = walled.iter().filter_map(real).collect();
    if port < 1024 || port == super::PORT || port == PORT {
        return Err((400, "Use the port of your app's dev server, such as 3000.".into()));
    }
    let upstream = served_from(port, &roots, &barred, &walled).ok_or_else(|| not_served(port))?;
    Ok((upstream, format!("{project}:{cwd}:{port}")))
}

impl Preview {
    fn with_slots<T>(&self, core: &Core, change: impl FnOnce(&mut Vec<Slot>) -> T) -> Result<T, (u16, String)> {
        let unsaved = || (500, "Leo could not save which address this app uses.".to_string());
        let mut held = self.slots.lock().unwrap();
        let slots = match &mut *held {
            Some(slots) => slots,
            empty => {
                let saved = core.store.try_read_secret(SLOTS_FILE).map_err(|_| unsaved())?;
                let mut slots: Vec<Slot> = saved.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
                slots.truncate(usize::from(SLOTS));
                empty.insert(slots)
            }
        };
        let out = change(slots);
        let text = serde_json::to_string(slots).map_err(|_| unsaved())?;
        core.store.save_secret(SLOTS_FILE, &text).map_err(|_| unsaved())?;
        Ok(out)
    }

    /// The ticket that opens this app, and the slot it is served on.
    pub(super) fn open(&self, core: &Core, thread: &str, port: u16, device: &str, machine: Option<&str>) -> Result<(String, u16), (u16, String)> {
        let machine = machine.ok_or((403, "Tailscale identity could not be verified.".to_string()))?;
        let closes = self.closes.load(Ordering::Acquire);
        let (upstream, app) = showable(core, thread, port)?;
        let upstream = upstream.ok_or_else(|| not_served(port))?;
        let slot = self.with_slots(core, |slots| assign(slots, &app))?;
        let ticket = secret();
        let now = Instant::now();
        let mut share = self.share.lock().unwrap();
        if self.closes.load(Ordering::Acquire) != closes {
            return Err((409, "Sharing was stopped. Try again.".into()));
        }
        self.cut();
        *share = Some(Share {
            thread: thread.into(),
            app,
            port,
            slot,
            upstream,
            device: device.into(),
            machine: machine.into(),
            ticket: Some((ticket.clone(), now)),
            session: secret(),
            since: now,
            checked: now,
        });
        Ok((ticket, slot))
    }

    pub(super) fn close(&self) {
        let mut share = self.share.lock().unwrap();
        self.closes.fetch_add(1, Ordering::Release);
        *share = None;
        self.cut();
    }

    /// Closes this thread's share, and any share still being opened.
    pub(super) fn stop(&self, thread: &str) {
        let mut share = self.share.lock().unwrap();
        self.closes.fetch_add(1, Ordering::Release);
        if share.take_if(|share| share.thread == thread).is_some() {
            self.cut();
        }
    }

    pub(super) fn leave(&self, device: &str) {
        let mut share = self.share.lock().unwrap();
        self.closes.fetch_add(1, Ordering::Release);
        if share.take_if(|share| same(share.device.as_bytes(), device.as_bytes())).is_some() {
            self.cut();
        }
    }

    fn end(&self, session: &str) {
        let mut share = self.share.lock().unwrap();
        if share.take_if(|share| share.session == session).is_some() {
            self.cut();
        }
    }

    fn cut(&self) {
        for (_, socket) in self.live.lock().unwrap().iter() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    fn hold(&self, session: &str, sockets: [&TcpStream; 2]) -> Option<Held<'_>> {
        let share = self.share.lock().unwrap();
        share.as_ref().filter(|share| share.session == session)?;
        let held = Held { preview: self, id: self.connections.fetch_add(1, Ordering::Relaxed) };
        for socket in sockets {
            let socket = socket.try_clone().ok()?;
            self.live.lock().unwrap().push((held.id, socket));
        }
        Some(held)
    }

    pub(super) fn port_for(&self, thread: &str) -> Option<u16> {
        let share = self.share.lock().unwrap();
        share.as_ref().filter(|share| share.thread == thread && share.since.elapsed() <= LIFETIME).map(|share| share.port)
    }

    /// The session for a ticket, once; whether this phone last saw a different app; and whether
    /// this address still holds another app's storage.
    fn redeem(&self, core: &Core, ticket: &str, machine: Option<&str>, host: &str) -> Option<(String, bool, bool)> {
        let (session, app, slot) = {
            let mut share = self.share.lock().unwrap();
            let share = share.as_mut()?;
            let (wanted, made) = share.ticket.as_ref()?;
            if machine != Some(share.machine.as_str()) || !at_slot(host, share.slot) || made.elapsed() > TICKET || !same(wanted.as_bytes(), ticket.as_bytes()) {
                return None;
            }
            share.ticket = None;
            (share.session.clone(), share.app.clone(), share.slot)
        };
        let stale = self.with_slots(core, |slots| slots.get_mut(usize::from(slot)).is_some_and(|slot| std::mem::take(&mut slot.stale))).ok()?;
        let changed = self.last.lock().unwrap().replace(app.clone()) != Some(app);
        Some((session, changed, stale))
    }

    /// The open share of this session, while the phone, the thread and the server still allow it.
    fn current(&self, core: &Core, remote: &Remote, session: &str, machine: Option<&str>, host: &str, since: Option<Instant>) -> Option<(u16, SocketAddr)> {
        let fresh = |checked: Instant| since.map_or(checked.elapsed() <= RECHECK, |since| checked >= since);
        let ours = || self.share.lock().unwrap().clone().filter(|share| same(share.session.as_bytes(), session.as_bytes()) && at_slot(host, share.slot));
        let share = ours().filter(|share| machine == Some(share.machine.as_str()))?;
        let paired = remote.level_of(&share.device, machine).is_some_and(|level| level >= Level::Approve);
        if !paired || share.since.elapsed() > LIFETIME || !core.lock().settings.remote {
            self.end(&share.session);
            return None;
        }
        if fresh(share.checked) {
            return Some((share.port, share.upstream));
        }
        let _one = self.checking.lock().unwrap();
        let share = ours()?;
        if fresh(share.checked) {
            return Some((share.port, share.upstream));
        }
        let started = Instant::now();
        let Ok((upstream, _)) = showable(core, &share.thread, share.port) else {
            self.end(&share.session);
            return None;
        };
        let upstream = upstream?;
        let mut open = self.share.lock().unwrap();
        let open = open.as_mut().filter(|open| open.session == share.session)?;
        (open.checked, open.upstream) = (started, upstream);
        Some((open.port, upstream))
    }
}

fn waiting(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted)
}

/// The head of one message and whatever of its body came with it; `data` is what was already read.
fn read_until_blank(stream: &mut TcpStream, mut data: Vec<u8>, deadline: Instant, open: &dyn Fn() -> bool) -> Option<(String, Vec<u8>)> {
    let mut buffer = [0; 16 * 1024];
    loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n").filter(|at| *at <= HEAD) {
            let rest = data.split_off(at + 4);
            data.truncate(at);
            return String::from_utf8(data).ok().map(|head| (head, rest));
        }
        if data.len() > HEAD {
            return None;
        }
        let left = deadline.checked_duration_since(Instant::now()).filter(|left| !left.is_zero())?;
        stream.set_read_timeout(Some(left.min(TICK))).ok()?;
        match stream.read(&mut buffer) {
            Ok(n @ 1..) => data.extend_from_slice(&buffer[..n]),
            Err(e) if waiting(&e) && open() => {}
            _ => return None,
        }
    }
}

fn headers(head: &str) -> impl Iterator<Item = (&str, &str)> {
    head.split("\r\n").skip(1).filter_map(|line| line.split_once(':')).map(|(name, value)| (name, value.trim()))
}

fn header<'a>(head: &'a str, wanted: &str) -> Option<&'a str> {
    headers(head).find(|(name, _)| name.eq_ignore_ascii_case(wanted)).map(|(_, value)| value)
}

fn cookie_named<'a>(cookies: &'a str, wanted: &str) -> Option<&'a str> {
    cookies.split(';').filter_map(|part| part.trim().split_once('=')).find(|(name, _)| *name == wanted).map(|(_, value)| value)
}

/// Earlier versions left the phone's key in a cookie scripts can read, and cookies ignore ports.
const FORGET_LEGACY: &str = "\r\nSet-Cookie: leo_token=; Path=/; Max-Age=0";

/// Headers that would let a page on another address read this app.
const SHARING: [&str; 4] = ["access-control-allow-origin", "access-control-allow-credentials", "cross-origin-resource-policy", "timing-allow-origin"];

const HOP: [&str; 6] = ["connection", "keep-alive", "proxy-connection", "proxy-authorization", "expect", "upgrade"];

fn token(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// The headers that `Connection` names, apart from the ones that frame the message.
fn nominated(head: &str) -> Vec<String> {
    headers(head)
        .filter(|(name, _)| name.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, value)| value.split(','))
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| !["host", "content-length", "transfer-encoding", "upgrade"].contains(&name.as_str()))
        .collect()
}

/// The request as the dev server should see it: addressed to itself, with none of Leo's cookies.
fn forwarded(head: &str, port: u16, upgrade: Option<&str>) -> String {
    let local = format!("http://localhost:{port}");
    let host = header(head, "host").unwrap_or_default();
    let own = nominated(head);
    let mut out = head.split("\r\n").next().unwrap_or_default().to_string();
    for (name, value) in headers(head) {
        let lower = name.to_ascii_lowercase();
        let value = match lower.as_str() {
            "host" => format!("localhost:{port}"),
            "origin" | "referer" => match value.split_once("://").and_then(|(_, rest)| rest.strip_prefix(host)) {
                Some(path) if !host.is_empty() && (path.is_empty() || path.starts_with('/')) => format!("{local}{path}"),
                _ => value.to_string(),
            },
            "cookie" => {
                let kept: Vec<_> = value.split(';').map(str::trim).filter(|part| !part.starts_with("leo_")).collect();
                if kept.is_empty() {
                    continue;
                }
                kept.join("; ")
            }
            hop if HOP.contains(&hop) || own.iter().any(|name| name == hop) => continue,
            _ => value.to_string(),
        };
        out.push_str(&format!("\r\n{name}: {value}"));
    }
    match upgrade {
        Some(kind) => out.push_str(&format!("\r\nConnection: Upgrade\r\nUpgrade: {kind}")),
        None => out.push_str("\r\nConnection: close"),
    }
    out.push_str("\r\n\r\n");
    out
}

/// The response as the phone should see it: one per connection, no `leo_` cookie, redirects kept on the preview.
/// Never cached, and closed to pages on any other address.
fn answered(head: &str, port: u16, upgraded: bool) -> String {
    let own = nominated(head);
    let mut out = head.split("\r\n").next().unwrap_or_default().to_string();
    for (name, value) in headers(head) {
        let lower = name.to_ascii_lowercase();
        if own.contains(&lower) || SHARING.contains(&lower.as_str()) || (HOP.contains(&lower.as_str()) && !(upgraded && lower == "upgrade")) || (lower == "set-cookie" && value.trim_start().starts_with("leo_")) {
            continue;
        }
        if !upgraded && (lower == "cache-control" || lower == "expires") {
            continue;
        }
        let mut value = value;
        if lower == "location" {
            for local in [format!("http://localhost:{port}"), format!("http://127.0.0.1:{port}"), format!("http://[::1]:{port}")] {
                if let Some(path) = value.strip_prefix(local.as_str()).filter(|path| path.starts_with('/')) {
                    value = path;
                }
            }
        }
        out.push_str(&format!("\r\n{name}: {value}"));
    }
    out.push_str(FORGET_LEGACY);
    out.push_str("\r\nCross-Origin-Resource-Policy: same-origin\r\nContent-Security-Policy: frame-ancestors 'self'");
    out.push_str(if upgraded { "\r\nConnection: Upgrade\r\n\r\n" } else { "\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n" });
    out
}

/// Copy until either side ends, `left` bytes have passed, or `open` says the share is over.
fn pump(from: &mut TcpStream, to: &mut TcpStream, mut left: u64, patience: Duration, open: &dyn Fn() -> bool) {
    let mut buffer = [0; 16 * 1024];
    let (mut quiet, mut asked) = (Instant::now(), Instant::now());
    let _ = from.set_read_timeout(Some(TICK));
    while left > 0 {
        if asked.elapsed() >= TICK {
            if !open() {
                break;
            }
            asked = Instant::now();
        }
        let room = buffer.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        match from.read(&mut buffer[..room]) {
            Ok(0) => break,
            Ok(n) => {
                if to.write_all(&buffer[..n]).is_err() {
                    break;
                }
                left -= n as u64;
                quiet = Instant::now();
            }
            Err(e) if waiting(&e) => {
                if quiet.elapsed() > patience {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

fn say(client: &mut TcpStream, code: u16, extra: &str, message: &str) {
    let head = format!(
        "HTTP/1.1 {code} Leo\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\n{extra}Connection: close\r\n\r\n",
        message.len()
    );
    let _ = client.write_all(head.as_bytes()).and_then(|_| client.write_all(message.as_bytes()));
    let _ = client.shutdown(Shutdown::Write);
}

const CLOSED: &str = "This preview is closed. Open it again from Leo on your phone.";

/// Cookies are shared between ports, so a different app starts without the last one's. `stale` also
/// forgets what an earlier app stored at this address.
fn fresh_start(cookies: &str, stale: bool) -> String {
    let mut out = if stale { "Clear-Site-Data: \"cache\", \"storage\"\r\n".to_string() } else { String::new() };
    for (name, _) in cookies.split(';').filter_map(|part| part.trim().split_once('=')).filter(|(name, _)| !name.starts_with("leo_")) {
        out.push_str(&format!("Set-Cookie: {name}=; Path=/; Max-Age=0\r\n"));
    }
    out
}

/// One connection on the preview port: check who is asking, then pass it to the dev server.
pub(super) fn converse(core: &Arc<Core>, mut client: TcpStream, peer: &Peer) {
    let Some(remote) = core.remote.get() else { return };
    if client.set_nonblocking(false).is_err() || client.set_write_timeout(Some(Duration::from_secs(30))).is_err() {
        return;
    }
    let Some((head, mut body)) = read_until_blank(&mut client, Vec::new(), Instant::now() + REQUEST_LIMIT, &|| true) else { return };
    let mut first = head.split("\r\n").next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) = (first.next(), first.next(), first.next(), first.next()) else { return };
    if !target.starts_with('/') || !version.starts_with("HTTP/1.") {
        return;
    }
    let malformed = head.split("\r\n").any(|line| line.contains(['\r', '\n']))
        || head.split("\r\n").skip(1).any(|line| line.split_once(':').is_none_or(|(name, _)| !token(name)));
    if malformed {
        return say(&mut client, 400, "", "Bad request.");
    }
    let machine = peer.machine_id.as_deref();
    let cookies = header(&head, "cookie").unwrap_or_default();
    if let Some(query) = target.strip_prefix("/__leo/open?") {
        let part = |wanted: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(name, _)| *name == wanted).map(|(_, value)| value);
        let host = header(&head, "host").unwrap_or_default();
        return match remote.preview.redeem(core, part("ticket").unwrap_or_default(), machine, host) {
            Some((session, changed, stale)) => {
                let secure = if part("secure") == Some("1") { "; Secure" } else { "" };
                let forget = if changed || stale { fresh_start(cookies, stale) } else { String::new() };
                let extra = format!(
                    "{forget}Set-Cookie: {COOKIE}={session}; HttpOnly; SameSite=Strict; Path=/{secure}{FORGET_LEGACY}\r\nLocation: /\r\n"
                );
                say(&mut client, 303, &extra, "")
            }
            None => say(&mut client, 401, "", CLOSED),
        };
    }
    let session = cookie_named(cookies, COOKIE).unwrap_or_default().to_string();
    let host = header(&head, "host").unwrap_or_default().to_string();
    let Some((port, upstream)) = remote.preview.current(core, remote, &session, machine, &host, None) else { return say(&mut client, 401, "", CLOSED) };
    if !own_origin(&head) || !own_page(&head) {
        return say(&mut client, 403, "", "Another page tried to reach this app.");
    }
    // A service worker would outlive the share and answer for the next app at this address.
    if header(&head, "service-worker").is_some() {
        return say(&mut client, 403, "", "Previews cannot install service workers.");
    }
    if header(&head, "transfer-encoding").is_some() {
        return say(&mut client, 411, "", "Send a length with this request.");
    }
    let mut lengths = headers(&head).filter(|(name, _)| name.eq_ignore_ascii_case("content-length"));
    let length: u64 = match (lengths.next(), lengths.next()) {
        (None, _) => 0,
        (Some((_, value)), None) if value.parse::<u64>().is_ok() => value.parse().unwrap_or_default(),
        _ => return say(&mut client, 400, "", "Bad request."),
    };
    let upgrade = header(&head, "upgrade")
        .filter(|kind| kind.eq_ignore_ascii_case("websocket") && method == "GET" && length == 0)
        .map(str::to_owned);
    let Ok(mut server) = TcpStream::connect_timeout(&upstream, Duration::from_secs(5)) else {
        return say(&mut client, 502, "", &format!("Nothing answered on port {port}. Start your app again, then reload."));
    };
    if server.set_write_timeout(Some(Duration::from_secs(30))).is_err() {
        return;
    }
    let verified = remote.preview.current(core, remote, &session, machine, &host, Some(Instant::now())) == Some((port, upstream));
    let Some(_held) = remote.preview.hold(&session, [&client, &server]).filter(|_| verified) else { return say(&mut client, 401, "", CLOSED) };
    let open = || remote.preview.current(core, remote, &session, machine, &host, None).is_some();
    body.truncate(usize::try_from(length).unwrap_or(usize::MAX).min(body.len()));
    if server.write_all(forwarded(&head, port, upgrade.as_deref()).as_bytes()).and_then(|_| server.write_all(&body)).is_err() {
        return;
    }
    pump(&mut client, &mut server, length - body.len() as u64, QUIET, &open);
    let mut seen = Vec::new();
    let deadline = Instant::now() + QUIET;
    let (reply, rest, status) = loop {
        let Some((reply, rest)) = read_until_blank(&mut server, seen, deadline, &open).filter(|_| open()) else {
            return say(&mut client, 502, "", &format!("The app on port {port} did not answer."));
        };
        let status: u16 = reply.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        if !(100..200).contains(&status) || status == 101 {
            break (reply, rest, status);
        }
        seen = rest;
    };
    if !open() {
        return say(&mut client, 401, "", CLOSED);
    }
    let upgraded = status == 101;
    if upgraded && (upgrade.is_none() || !header(&reply, "upgrade").is_some_and(|kind| kind.eq_ignore_ascii_case("websocket"))) {
        return say(&mut client, 502, "", &format!("The app on port {port} tried to switch protocols."));
    }
    if client.write_all(answered(&reply, port, upgraded).as_bytes()).is_err() {
        return;
    }
    if upgraded {
        let (Ok(mut from_client), Ok(mut to_server)) = (client.try_clone(), server.try_clone()) else { return };
        if client.write_all(&rest).is_err() {
            return;
        }
        std::thread::scope(|scope| {
            scope.spawn(|| {
                pump(&mut from_client, &mut to_server, u64::MAX, LIFETIME, &open);
                let _ = to_server.shutdown(Shutdown::Both);
            });
            pump(&mut server, &mut client, u64::MAX, LIFETIME, &open);
            let _ = client.shutdown(Shutdown::Both);
        });
        return;
    }
    let sized = if method == "HEAD" || status == 204 || status == 304 {
        Some(0)
    } else if header(&reply, "transfer-encoding").is_some() {
        None
    } else {
        header(&reply, "content-length").and_then(|v| v.parse::<u64>().ok())
    };
    let rest = &rest[..rest.len().min(sized.map_or(rest.len(), |n| usize::try_from(n).unwrap_or(usize::MAX)))];
    if client.write_all(rest).is_ok() {
        pump(&mut server, &mut client, sized.map_or(u64::MAX, |n| n - rest.len() as u64), QUIET, &open);
    }
    let _ = client.shutdown(Shutdown::Write);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_page_may_visit_the_app_but_not_call_it() {
        let head = |method: &str, site: &str, mode: &str, dest: &str| format!("{method} / HTTP/1.1\r\nSec-Fetch-Site: {site}\r\nSec-Fetch-Mode: {mode}\r\nSec-Fetch-Dest: {dest}");
        assert!(own_page("GET / HTTP/1.1"), "http sends no such headers");
        assert!(own_page(&head("POST", "same-origin", "cors", "empty")));
        assert!(own_page(&head("GET", "same-site", "navigate", "document")), "the visit from Leo's page");
        for (method, mode, dest) in [("GET", "no-cors", "image"), ("GET", "no-cors", "script"), ("GET", "cors", "empty"), ("GET", "navigate", "iframe"), ("POST", "navigate", "document")] {
            assert!(!own_page(&head(method, "same-site", mode, dest)), "{method} {mode} {dest}");
        }
    }

    #[test]
    fn each_app_keeps_its_own_address_until_all_are_taken() {
        let mut slots = Vec::new();
        assert_eq!((assign(&mut slots, "a"), assign(&mut slots, "b"), assign(&mut slots, "a")), (0, 1, 0));
        for n in 2..SLOTS {
            assert_eq!(assign(&mut slots, &n.to_string()), n);
        }
        assert!(slots.iter().all(|slot| !slot.stale));
        assert_eq!(assign(&mut slots, "new"), 1, "b was opened longest ago");
        assert!(slots[1].stale && !slots[0].stale);
        assert!(at_slot("mac:47435", 1) && at_slot("mac.tail.ts.net:8444", 1));
        assert!(!at_slot("mac:47434", 1) && !at_slot("mac", 1));
        assert!(own_origin("GET / HTTP/1.1\r\nHost: mac:47434"));
        assert!(own_origin("GET / HTTP/1.1\r\nHost: mac:47434\r\nOrigin: http://mac:47434"));
        for origin in ["http://mac:47435", "null", "file://mac:47434", "http://mac:47434.evil"] {
            assert!(!own_origin(&format!("GET / HTTP/1.1\r\nHost: mac:47434\r\nOrigin: {origin}")), "{origin}");
        }
    }
}

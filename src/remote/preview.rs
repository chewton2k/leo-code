use super::*;

pub(super) const PORT: u16 = 47434;
pub(super) const TLS_PORT: u16 = 8443;
pub(super) const CONNECTIONS: usize = 48;
const HEAD: usize = 32 * 1024;
const TICKET: Duration = Duration::from_secs(300);
const LIFETIME: Duration = Duration::from_secs(12 * 3600);
const RECHECK: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_secs(600);
const COOKIE: &str = "leo_preview";

#[derive(Default)]
pub(super) struct Preview(Mutex<Option<Share>>);

#[derive(Clone)]
struct Share {
    thread: String,
    port: u16,
    upstream: SocketAddr,
    device: String,
    machine: Option<String>,
    ticket: Option<(String, Instant)>,
    session: String,
    since: Instant,
    checked: Instant,
}

fn secret() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

/// Where to reach the server on `port`, when every program listening there runs from inside one of `roots`.
fn served_from(port: u16, roots: &[PathBuf]) -> Option<SocketAddr> {
    let lsof = |args: &[&str]| {
        let mut command = Command::new("/usr/sbin/lsof");
        command.args(["-nP", "-a"]).args(args);
        let out = crate::env::run_capped(&mut command, Duration::from_secs(3), 64 * 1024);
        out.map(|(_, out, _)| String::from_utf8_lossy(&out).into_owned()).unwrap_or_default()
    };
    let listening = lsof(&[&format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpn"]);
    let pids: Vec<&str> = listening.lines().filter_map(|line| line.strip_prefix('p')).collect();
    let ours = |pid: &&str| {
        pid.parse() != Ok(std::process::id())
            && lsof(&["-p", pid, "-d", "cwd", "-Fn"])
                .lines()
                .filter_map(|line| line.strip_prefix('n'))
                .any(|cwd| roots.iter().any(|root| Path::new(cwd).starts_with(root)))
    };
    if pids.is_empty() || !pids.iter().all(ours) {
        return None;
    }
    let bound = |prefix: &str| listening.lines().any(|line| line.strip_prefix('n').is_some_and(|name| name.starts_with(prefix)));
    if bound("127.0.0.1:") || bound("*:") {
        Some(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
    } else {
        bound("[::1]:").then(|| SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port)))
    }
}

/// The server on `port` this thread may show the phone, or why not.
fn showable(core: &Core, thread: &str, port: u16) -> Result<SocketAddr, (u16, String)> {
    let cwd = core.script_dir(thread).map_err(|why| (409, why.to_string()))?;
    let project = {
        let state = core.lock();
        state.thread(thread).and_then(|t| state.project(&t.project)).map(|p| p.path.clone())
    };
    let roots: Vec<PathBuf> = project.iter().chain([&cwd]).filter_map(|path| std::fs::canonicalize(path).ok()).filter(|path| path.parent().is_some()).collect();
    if port < 1024 || port == super::PORT || port == PORT {
        return Err((400, "Use the port of your app's dev server, such as 3000.".into()));
    }
    served_from(port, &roots).ok_or_else(|| (409, format!("Nothing on port {port} is running from this project's folder.")))
}

impl Preview {
    pub(super) fn open(&self, core: &Core, thread: &str, port: u16, device: &str, machine: Option<&str>) -> Result<String, (u16, String)> {
        let upstream = showable(core, thread, port)?;
        let ticket = secret();
        let now = Instant::now();
        *self.0.lock().unwrap() = Some(Share {
            thread: thread.into(),
            port,
            upstream,
            device: device.into(),
            machine: machine.map(str::to_owned),
            ticket: Some((ticket.clone(), now)),
            session: secret(),
            since: now,
            checked: now,
        });
        Ok(ticket)
    }

    pub(super) fn close(&self) {
        *self.0.lock().unwrap() = None;
    }

    pub(super) fn port_for(&self, thread: &str) -> Option<u16> {
        self.0.lock().unwrap().as_ref().filter(|share| share.thread == thread).map(|share| share.port)
    }

    /// The session for a ticket, once.
    fn redeem(&self, ticket: &str, machine: Option<&str>) -> Option<String> {
        let mut share = self.0.lock().unwrap();
        let share = share.as_mut()?;
        let (wanted, made) = share.ticket.as_ref()?;
        if share.machine.as_deref() != machine || made.elapsed() > TICKET || !same(wanted.as_bytes(), ticket.as_bytes()) {
            return None;
        }
        share.ticket = None;
        Some(share.session.clone())
    }

    /// The open share of this session, while the phone, the thread and the server still allow it.
    fn current(&self, core: &Core, remote: &Remote, session: &str) -> Option<(u16, SocketAddr)> {
        let share = self.0.lock().unwrap().clone().filter(|share| same(share.session.as_bytes(), session.as_bytes()))?;
        let paired = remote.level_of(&share.device, share.machine.as_deref()).is_some_and(|level| level >= Level::Approve);
        if !paired || share.since.elapsed() > LIFETIME || !core.lock().settings.remote {
            return None;
        }
        if share.checked.elapsed() > RECHECK {
            let upstream = showable(core, &share.thread, share.port).ok()?;
            if let Some(open) = self.0.lock().unwrap().as_mut().filter(|open| open.session == share.session) {
                (open.checked, open.upstream) = (Instant::now(), upstream);
            }
            return Some((share.port, upstream));
        }
        Some((share.port, share.upstream))
    }
}

fn read_until_blank(stream: &mut TcpStream, limit: Duration) -> Option<(String, Vec<u8>)> {
    let deadline = Instant::now() + limit;
    let mut data = Vec::new();
    let mut buffer = [0; 16 * 1024];
    loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = data.split_off(at + 4);
            data.truncate(at);
            return String::from_utf8(data).ok().map(|head| (head, rest));
        }
        if data.len() > HEAD {
            return None;
        }
        let left = deadline.checked_duration_since(Instant::now()).filter(|left| !left.is_zero())?;
        stream.set_read_timeout(Some(left)).ok()?;
        match stream.read(&mut buffer) {
            Ok(n @ 1..) => data.extend_from_slice(&buffer[..n]),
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

const HOP: [&str; 6] = ["connection", "keep-alive", "proxy-connection", "proxy-authorization", "expect", "upgrade"];

/// The request as the dev server should see it: addressed to itself, with none of Leo's cookies.
fn forwarded(head: &str, port: u16, upgrade: Option<&str>) -> String {
    let local = format!("http://localhost:{port}");
    let host = header(head, "host").unwrap_or_default();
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
            hop if HOP.contains(&hop) => continue,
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
/// Never cached, since every port is shown on the same address.
fn answered(head: &str, port: u16, upgraded: bool) -> String {
    let mut out = head.split("\r\n").next().unwrap_or_default().to_string();
    for (name, value) in headers(head) {
        let lower = name.to_ascii_lowercase();
        if (HOP.contains(&lower.as_str()) && !(upgraded && lower == "upgrade")) || (lower == "set-cookie" && value.trim_start().starts_with("leo_")) {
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
    out.push_str(if upgraded { "\r\nConnection: Upgrade\r\n\r\n" } else { "\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n" });
    out
}

/// Copy until either side ends, `left` bytes have passed, or `open` says the share is over.
fn pump(from: &mut TcpStream, to: &mut TcpStream, mut left: u64, open: &dyn Fn() -> bool) -> u64 {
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
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {
                if quiet.elapsed() > QUIET {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    left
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

/// One connection on the preview port: check who is asking, then pass it to the dev server.
pub(super) fn converse(core: &Arc<Core>, mut client: TcpStream, peer: &Peer) {
    let Some(remote) = core.remote.get() else { return };
    if client.set_nonblocking(false).is_err() || client.set_write_timeout(Some(Duration::from_secs(30))).is_err() {
        return;
    }
    let Some((head, mut body)) = read_until_blank(&mut client, REQUEST_LIMIT) else { return };
    let mut first = head.split("\r\n").next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) = (first.next(), first.next(), first.next(), first.next()) else { return };
    if !target.starts_with('/') || !version.starts_with("HTTP/1.") {
        return;
    }
    let machine = peer.machine_id.as_deref();
    if let Some(query) = target.strip_prefix("/__leo/open?") {
        let part = |wanted: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(name, _)| *name == wanted).map(|(_, value)| value);
        return match remote.preview.redeem(part("ticket").unwrap_or_default(), machine) {
            Some(session) => {
                let secure = if part("secure") == Some("1") { "; Secure" } else { "" };
                let extra = format!("Set-Cookie: {COOKIE}={session}; HttpOnly; SameSite=Strict; Path=/{secure}\r\nLocation: /\r\n");
                say(&mut client, 303, &extra, "")
            }
            None => say(&mut client, 401, "", CLOSED),
        };
    }
    let session = header(&head, "cookie").and_then(|cookies| cookie_named(cookies, COOKIE)).unwrap_or_default().to_string();
    let Some((port, upstream)) = remote.preview.current(core, remote, &session) else { return say(&mut client, 401, "", CLOSED) };
    if header(&head, "transfer-encoding").is_some() {
        return say(&mut client, 411, "", "Send a length with this request.");
    }
    let length: u64 = header(&head, "content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let upgrade = header(&head, "upgrade").filter(|_| method == "GET" && length == 0).map(str::to_owned);
    let Ok(mut server) = TcpStream::connect_timeout(&upstream, Duration::from_secs(5)) else {
        return say(&mut client, 502, "", &format!("Nothing answered on port {port}. Start your app again, then reload."));
    };
    if server.set_write_timeout(Some(Duration::from_secs(30))).is_err() {
        return;
    }
    let open = || remote.preview.current(core, remote, &session).is_some();
    body.truncate(usize::try_from(length).unwrap_or(usize::MAX).min(body.len()));
    if server.write_all(forwarded(&head, port, upgrade.as_deref()).as_bytes()).and_then(|_| server.write_all(&body)).is_err() {
        return;
    }
    pump(&mut client, &mut server, length - body.len() as u64, &open);
    let (reply, rest, status) = loop {
        let Some((reply, rest)) = read_until_blank(&mut server, QUIET) else {
            return say(&mut client, 502, "", &format!("The app on port {port} did not answer."));
        };
        let status: u16 = reply.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        if !(100..200).contains(&status) || status == 101 {
            break (reply, rest, status);
        }
    };
    let upgraded = status == 101 && upgrade.is_some();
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
                pump(&mut from_client, &mut to_server, u64::MAX, &open);
                let _ = to_server.shutdown(Shutdown::Both);
            });
            pump(&mut server, &mut client, u64::MAX, &open);
            let _ = client.shutdown(Shutdown::Both);
        });
        return;
    }
    let sized = match header(&reply, "transfer-encoding") {
        None if method == "HEAD" || status == 204 || status == 304 => Some(0),
        None => header(&reply, "content-length").and_then(|v| v.parse::<u64>().ok()),
        Some(_) => None,
    };
    let rest = &rest[..rest.len().min(sized.map_or(rest.len(), |n| usize::try_from(n).unwrap_or(usize::MAX)))];
    if client.write_all(rest).is_ok() {
        pump(&mut server, &mut client, sized.map_or(u64::MAX, |n| n - rest.len() as u64), &open);
    }
    let _ = client.shutdown(Shutdown::Write);
}

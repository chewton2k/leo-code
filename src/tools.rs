use crate::core::Core;
use crate::keychain;
use crate::state::{Provider, Thread};
use crate::trackers::quoted;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufReader, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const PROTO: &str = if cfg!(test) { "=http" } else { "=https" };
const VERSION: &str = "2025-06-18";
const WEB_LIMIT: Duration = Duration::from_secs(12);
pub(crate) const COMMAND_LIMIT: Duration = Duration::from_secs(60);
const CALL_LIMIT: u64 = 600;
const CAP: usize = 8 << 20;
const SETTINGS_CAP: usize = 16 << 20;
const PAGES: u64 = 20;
const ACTION_NAME: usize = 128;
const SHELL: &str = "/bin/sh";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub url: String,
    pub command: String,
    pub secret_name: String,
    pub on: bool,
    pub found: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Own {
    pub name: String,
    pub at: String,
    pub runs: bool,
    pub secret_name: String,
    pub by: Vec<Provider>,
}

#[derive(Clone, Default)]
pub struct Draft {
    pub name: String,
    pub runs: bool,
    pub at: String,
    pub secret_name: String,
    pub secret: String,
}

#[derive(Debug, PartialEq)]
pub struct Fault {
    pub text: String,
    pub soft: bool,
}

pub struct Ready {
    pub name: String,
    url: String,
    command: String,
    secret: Option<(String, String)>,
}

fn hard(text: &str) -> Fault {
    Fault { text: text.into(), soft: false }
}

fn silent() -> Fault {
    Fault { text: "It did not answer.".into(), soft: true }
}

pub fn slug(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase()
}

pub fn given(core: &Core, thread: &str) -> Vec<Tool> {
    let tools: Vec<Tool> = {
        let st = core.lock();
        let asked = st.thread(thread).is_some_and(|t| !t.is_worker() || t.connectors);
        let closed = |t: &Thread| t.walled || t.fixing() || t.captain.is_some();
        if !asked || crate::core::from_fork(&st, thread) || crate::core::leads(&st, thread).any(closed) {
            return vec![];
        }
        st.settings.tools.iter().filter(|t| t.on).map(|t| Tool { found: None, actions: vec![], ..t.clone() }).collect()
    };
    if tools.is_empty() || core.runs_foreign_code(thread) { vec![] } else { tools }
}

pub fn ready(tools: &[Tool], theirs: &[String]) -> Vec<Ready> {
    let taken: Vec<String> = theirs.iter().map(|name| slug(name)).collect();
    let free = tools.iter().filter(|tool| !taken.contains(&slug(&tool.name)));
    free.filter_map(|tool| {
        if tool.secret_name.is_empty() {
            return Some(Ready::new(tool, None));
        }
        Some(Ready::new(tool, Some(keychain::read(&tool.id).ok()??)))
    })
    .collect()
}

impl Ready {
    fn new(tool: &Tool, secret: Option<String>) -> Self {
        let bare = |value: &str| !tool.url.is_empty() && tool.secret_name.eq_ignore_ascii_case("authorization") && !value.contains(' ');
        let secret = secret.map(|value| (tool.secret_name.clone(), if bare(&value) { format!("Bearer {value}") } else { value }));
        Self { name: slug(&tool.name), url: tool.url.clone(), command: tool.command.clone(), secret }
    }

    fn named(&self) -> Value {
        self.secret.iter().map(|(name, value)| (name.clone(), json!(value))).collect::<serde_json::Map<_, _>>().into()
    }

    fn listed(&self) -> Vec<Value> {
        self.secret.iter().map(|(name, value)| json!({"name": name, "value": value})).collect()
    }

    pub fn claude(&self) -> Value {
        if self.url.is_empty() {
            json!({"type": "stdio", "command": SHELL, "args": ["-c", self.command], "env": self.named(), "timeout": CALL_LIMIT * 1000})
        } else {
            json!({"type": "http", "url": self.url, "headers": self.named(), "timeout": CALL_LIMIT * 1000})
        }
    }

    pub fn codex(&self) -> Value {
        if self.url.is_empty() {
            json!({"command": SHELL, "args": ["-c", self.command], "env": self.named(), "default_tools_approval_mode": "prompt", "startup_timeout_sec": COMMAND_LIMIT.as_secs(), "tool_timeout_sec": CALL_LIMIT})
        } else {
            json!({"url": self.url, "http_headers": self.named(), "default_tools_approval_mode": "prompt", "startup_timeout_sec": COMMAND_LIMIT.as_secs(), "tool_timeout_sec": CALL_LIMIT})
        }
    }

    pub fn agy(&self) -> Value {
        if self.url.is_empty() {
            json!({"name": self.name, "command": SHELL, "args": ["-c", self.command], "env": self.listed()})
        } else {
            json!({"type": "http", "name": self.name, "url": self.url, "headers": self.listed()})
        }
    }

    pub fn copilot(&self) -> Option<(String, copilot_sdk::McpServerConfig)> {
        Some((self.name.clone(), serde_json::from_value(self.claude()).ok()?))
    }
}

impl Draft {
    pub fn of(tool: &Tool) -> Self {
        let runs = tool.url.is_empty();
        let at = if runs { &tool.command } else { &tool.url };
        Self { name: tool.name.clone(), runs, at: at.clone(), secret_name: tool.secret_name.clone(), secret: String::new() }
    }

    pub fn check(&self, tools: &[Tool], editing: Option<&str>) -> Result<(), &'static str> {
        let (name, at, secret_name, secret) = (slug(&self.name), self.at.trim(), self.secret_name.trim(), self.secret.trim());
        if self.name.trim().is_empty() || at.is_empty() {
            return Err(if self.runs { "Add a name and a command" } else { "Add a name and an address" });
        }
        if name.is_empty() {
            return Err("Use letters or numbers in the name");
        }
        if name == "leo" {
            return Err("Leo uses that name itself");
        }
        if name.len() > 30 {
            return Err("Use a shorter name");
        }
        if tools.iter().any(|t| Some(t.id.as_str()) != editing && slug(&t.name) == name) {
            return Err("That name is already used");
        }
        if !self.runs && !at.starts_with("https://") {
            return Err("Start the address with https://");
        }
        if at.contains(char::is_control) || !self.runs && at.contains(char::is_whitespace) {
            return Err(if self.runs { "Keep the command on one line" } else { "Take the spaces out of the address" });
        }
        let kept = tools.iter().any(|t| Some(t.id.as_str()) == editing && !t.secret_name.is_empty());
        match (secret_name.is_empty(), secret.is_empty()) {
            (true, true) => return Ok(()),
            (true, false) => return Err("Add a name for the secret"),
            (false, true) if !kept => return Err("Add the secret"),
            _ => {}
        }
        let mark = if self.runs { '_' } else { '-' };
        if !secret_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == mark) || self.runs && secret_name.starts_with(|c: char| c.is_ascii_digit()) {
            return Err("Check the secret name");
        }
        if !secret.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
            return Err("Check the secret");
        }
        Ok(())
    }
}

fn goes_to(url: &str, command: &str) -> String {
    let place = url.strip_prefix("https://").map(|rest| rest.split(['/', '?', '#']).next().unwrap_or_default());
    place.map_or_else(|| format!("{url} {command}"), str::to_ascii_lowercase)
}

pub fn save(core: &Core, draft: &Draft, old: Option<&Tool>, anyway: bool, stop: &AtomicBool) -> Result<Tool, Fault> {
    let (at, secret_name) = (draft.at.trim().to_string(), draft.secret_name.trim().to_string());
    let (url, command) = if draft.runs { (String::new(), at) } else { (at, String::new()) };
    let secret = match draft.secret.trim() {
        _ if secret_name.is_empty() => None,
        "" => {
            if old.is_some_and(|tool| goes_to(&tool.url, &tool.command) != goes_to(&url, &command)) {
                return Err(hard("Add the secret again for the new place"));
            }
            let kept = old.map_or(Ok(None), |tool| keychain::read(&tool.id)).map_err(|why| hard(&why))?;
            Some(kept.ok_or_else(|| hard("Add the secret"))?)
        }
        typed => Some(typed.to_string()),
    };
    let on = old.is_none_or(|tool| tool.on);
    let mut tool = Tool { id: uuid::Uuid::new_v4().to_string(), name: draft.name.trim().into(), url, command, secret_name, on, found: None, actions: vec![] };
    if !anyway {
        tool.learned(ask_actions(core, &Ready::new(&tool, secret.clone()), stop)?);
    }
    if stop.load(Ordering::SeqCst) {
        return Err(silent());
    }
    if let Some(secret) = &secret {
        keychain::keep(&tool.id, secret).map_err(|why| hard(&why))?;
        if stop.load(Ordering::SeqCst) {
            let _ = keychain::forget(&tool.id);
        }
    }
    Ok(tool)
}

pub fn put(core: &Arc<Core>, tool: Tool, old: Option<&str>) {
    let gone = core.update(|st| {
        let tools = &mut st.settings.tools;
        let gone = match tools.iter_mut().find(|t| Some(t.id.as_str()) == old) {
            Some(place) => Some(std::mem::replace(place, tool)),
            None => {
                tools.push(tool);
                None
            }
        };
        core.store.save_meta(st);
        gone
    });
    if let Some(gone) = gone.filter(|t| !t.secret_name.is_empty()) {
        let core = core.clone();
        std::thread::spawn(move || {
            if core.store.state_saved() {
                let _ = keychain::forget(&gone.id);
            }
        });
    }
}

pub fn change(core: &Core, change: impl FnOnce(&mut Vec<Tool>)) {
    core.update(|st| {
        change(&mut st.settings.tools);
        core.store.save_meta(st);
    });
}

fn ask_actions(core: &Core, tool: &Ready, stop: &AtomicBool) -> Result<Vec<String>, Fault> {
    if tool.url.is_empty() { command_actions(core, tool, stop) } else { web_actions(tool, stop) }
}

impl Tool {
    fn learned(&mut self, actions: Vec<String>) {
        self.found = Some(actions.len() as u32);
        self.actions = actions.into_iter().filter(|name| !name.is_empty() && name.len() <= ACTION_NAME && !name.contains(char::is_control)).collect();
    }
}

pub fn learn_actions(core: &Core) {
    let unknown: Vec<Tool> = core.lock().settings.tools.iter().filter(|t| t.on && t.actions.is_empty()).cloned().collect();
    for tool in unknown {
        let Some(ready) = ready(std::slice::from_ref(&tool), &[]).pop() else { continue };
        if let Ok(actions) = ask_actions(core, &ready, &AtomicBool::new(false)) {
            change(core, |tools| tools.iter_mut().filter(|t| t.id == tool.id).for_each(|t| t.learned(actions.clone())));
        }
    }
}

fn tally(mut ask: impl FnMut(Value) -> Result<Value, Fault>) -> Result<Vec<String>, Fault> {
    ask(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": VERSION, "capabilities": {}, "clientInfo": {"name": "leo", "version": env!("CARGO_PKG_VERSION")},
    }}))?;
    ask(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
    let (mut found, mut params) = (vec![], json!({}));
    for page in 1..=PAGES {
        let reply = ask(json!({"jsonrpc": "2.0", "id": page, "method": "tools/list", "params": params}))?;
        found.extend(reply["tools"].as_array().into_iter().flatten().map(|tool| tool["name"].as_str().unwrap_or_default().to_string()));
        match reply["nextCursor"].as_str() {
            Some(next) => params = json!({"cursor": next}),
            None => break,
        }
    }
    Ok(found)
}

fn answer(text: &str, id: &Value) -> Option<Value> {
    let text = text.replace("\r\n", "\n");
    let event = |event: &str| {
        let data: Vec<&str> = event.lines().filter_map(|line| line.strip_prefix("data:")).map(str::trim).collect();
        serde_json::from_str::<Value>(&data.join("\n")).ok()
    };
    let whole = serde_json::from_str::<Value>(&text).ok();
    whole.into_iter().chain(text.split("\n\n").filter_map(event)).find(|v| v["id"] == *id && v["method"].is_null())
}

fn result(reply: Value) -> Result<Value, Fault> {
    reply.get("result").cloned().ok_or_else(silent)
}

fn web_actions(tool: &Ready, stop: &AtomicBool) -> Result<Vec<String>, Fault> {
    let (mut session, mut version) = (String::new(), String::new());
    tally(|message| {
        if stop.load(Ordering::SeqCst) {
            return Err(silent());
        }
        let mut headers = vec!["Content-Type: application/json".to_string(), "Accept: application/json, text/event-stream".into()];
        headers.extend(tool.secret.iter().map(|(name, value)| format!("{name}: {value}")));
        if !session.is_empty() {
            headers.push(format!("Mcp-Session-Id: {session}"));
        }
        if !version.is_empty() {
            headers.push(format!("MCP-Protocol-Version: {version}"));
        }
        let mut config = format!("url = {}\ndata-raw = {}\n", quoted(&tool.url), quoted(&message.to_string()));
        headers.iter().for_each(|header| config.push_str(&format!("header = {}\n", quoted(header))));
        let mut curl = Command::new("/usr/bin/curl");
        curl.args(["-q", "-g", "-sS", "--proto", PROTO, "--max-time", "10", "-w", "\n%{http_code} %header{mcp-session-id}", "-K", "-"]);
        let (_, out, _) = crate::env::run_fed(&mut curl, config.as_bytes(), WEB_LIMIT, CAP).map_err(|_| silent())?;
        let out = String::from_utf8_lossy(&out);
        let (body, end) = out.rsplit_once('\n').ok_or_else(silent)?;
        let (code, given) = end.split_once(' ').unwrap_or((end, ""));
        if matches!(code, "401" | "403") {
            return Err(hard(if tool.secret.is_some() { "It did not accept that secret." } else { "This one needs its own sign-in. Add it in each agent." }));
        }
        if !code.starts_with('2') {
            return Err(silent());
        }
        let Some(id) = message.get("id") else { return Ok(Value::Null) };
        let reply = result(answer(body, id).ok_or_else(silent)?)?;
        if message["method"] == "initialize" {
            session = given.trim().to_string();
            version = reply["protocolVersion"].as_str().filter(|v| v.len() < 20 && !v.contains(char::is_control)).unwrap_or(VERSION).to_string();
        }
        Ok(reply)
    })
}

fn command_actions(core: &Core, tool: &Ready, stop: &AtomicBool) -> Result<Vec<String>, Fault> {
    let envs: Vec<(&str, String)> = tool.secret.iter().map(|(name, value)| (name.as_str(), value.clone())).collect();
    let args = ["-c".to_string(), tool.command.clone()];
    let (mut child, _) = crate::core::spawn(core, SHELL, &args, &home().to_string_lossy(), &envs).map_err(|why| hard(&why))?;
    let (input, output) = (child.stdin.take(), child.stdout.take());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in output.into_iter().flat_map(|out| crate::env::lines_lossy(BufReader::new(out.take(CAP as u64)))) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    let end = Instant::now() + COMMAND_LIMIT;
    let found = input.ok_or_else(silent).and_then(|mut input| {
        tally(|message| {
            writeln!(input, "{message}").and_then(|()| input.flush()).map_err(|_| silent())?;
            let Some(id) = message.get("id") else { return Ok(Value::Null) };
            loop {
                if stop.load(Ordering::SeqCst) || Instant::now() >= end {
                    return Err(silent());
                }
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(line) => {
                        if let Some(reply) = answer(&line, id) {
                            return result(reply);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return Err(silent()),
                }
            }
        })
    });
    let pid = child.id();
    crate::core::kill_group_and_wait(&mut child);
    core.remove_pid(pid);
    found
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

fn folder(variable: &str, usual: &str) -> PathBuf {
    std::env::var_os(variable).filter(|dir| !dir.is_empty()).map_or_else(|| home().join(usual), PathBuf::from)
}

fn parsed(path: &Path) -> Value {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path);
    let mut bytes = vec![];
    file.ok()
        .filter(|file| file.metadata().is_ok_and(|found| found.is_file()))
        .and_then(|file| file.take(SETTINGS_CAP as u64 + 1).read_to_end(&mut bytes).ok())
        .filter(|size| *size <= SETTINGS_CAP)
        .and_then(|_| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

type Found = (String, Value);

fn servers(config: &Value) -> Vec<Found> {
    config["mcpServers"].as_object().into_iter().flatten().map(|(name, at)| (name.clone(), at.clone())).collect()
}

fn names(found: Vec<Found>) -> Vec<String> {
    found.into_iter().map(|(name, _)| name).collect()
}

fn claude_servers(config: &Value, cwd: Option<&Path>) -> Vec<Found> {
    let here = |path: &str| cwd.is_none_or(|cwd| cwd.starts_with(path));
    let projects = config["projects"].as_object().into_iter().flatten().filter(|(path, _)| here(path));
    let mut found = servers(config);
    found.extend(projects.flat_map(|(_, project)| servers(project)));
    found.extend(cwd.into_iter().flat_map(Path::ancestors).flat_map(|dir| servers(&parsed(&dir.join(".mcp.json")))));
    found
}

fn claude_found(cwd: Option<&Path>) -> Vec<Found> {
    let cwd = cwd.map(|dir| dir.canonicalize().unwrap_or_else(|_| dir.into()));
    claude_servers(&parsed(&folder("CLAUDE_CONFIG_DIR", "").join(".claude.json")), cwd.as_deref())
}

pub fn claude_own(cwd: Option<&Path>) -> Vec<String> {
    names(claude_found(cwd))
}

fn agy_found() -> Vec<Found> {
    servers(&parsed(&home().join(".gemini/config/mcp_config.json")))
}

pub fn agy_own() -> Vec<String> {
    names(agy_found())
}

fn codex_servers(config: &str) -> Vec<Found> {
    let table = |line: &str| {
        let rest = line.trim().strip_prefix("[mcp_servers.")?;
        let (name, after) = match rest.chars().next()? {
            quote @ ('"' | '\'') => rest[1..].split_once(quote)?,
            _ => rest.split_at(rest.find(['.', ']'])?),
        };
        (!name.trim().is_empty()).then(|| (name.trim().to_string(), after.starts_with(']')))
    };
    let (mut found, mut inside): (Vec<Found>, bool) = (vec![], false);
    for line in config.lines() {
        if let Some((name, top)) = table(line) {
            inside = top;
            if !found.iter().any(|(known, _)| *known == name) {
                found.push((name, json!({})));
            }
        } else if line.trim_start().starts_with('[') {
            inside = false;
        } else if let Some((key, value)) = line.split_once('=').filter(|_| inside)
            && let (Some((_, at)), Ok(value)) = (found.last_mut(), serde_json::from_str::<Value>(value.trim()))
        {
            at[key.trim()] = value;
        }
    }
    found
}

fn joined<'a>(words: impl Iterator<Item = &'a str>) -> String {
    let plain = |word: &str| word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@=,+%".contains(c));
    words.map(|word| if plain(word) { word.to_string() } else { crate::compact::quote(word) }).collect::<Vec<_>>().join(" ")
}

fn names_a_secret(name: &str) -> bool {
    let name = name.to_lowercase();
    name.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| {
        matches!(word, "auth" | "cookie" | "authorization" | "bearer" | "pass" | "pat" | "sig" | "signature" | "jwt") || ["key", "token", "secret", "password", "passwd", "credential", "credentials"].iter().any(|end| word.ends_with(end))
    })
}

fn open_address(url: &str) -> String {
    let (url, mark) = url.split_once('#').map_or((url, None), |(url, mark)| (url, Some(mark)));
    let (place, query) = url.split_once('?').unwrap_or((url, ""));
    let host = place.find("://").map_or(0, |at| at + 3);
    let end = place[host..].find('/').map_or(place.len(), |at| host + at);
    let user = place[host..end].rfind('@').map_or(host, |at| host + at + 1);
    let held = |part: &str| names_a_secret(part.split('=').next().unwrap_or_default()) || crate::memory::looks_secret(part);
    let kept = query.split('&').filter(|part| !part.is_empty() && !held(part)).collect::<Vec<_>>().join("&");
    let mark = mark.filter(|mark| !held(mark));
    format!("{}{}{}{kept}{}{}", &place[..host], &place[user..], if kept.is_empty() { "" } else { "?" }, if mark.is_some() { "#" } else { "" }, mark.unwrap_or_default())
}

fn hides_a_secret(script: &str) -> bool {
    script.contains(char::is_whitespace) && shlex::split(script).is_none_or(|words| open_command(script) != joined(words.iter().map(String::as_str)))
}

fn open_command(command: &str) -> String {
    let mut out: Vec<String> = vec![];
    let mut words = shlex::split(command).unwrap_or_default().into_iter().peekable();
    while let Some(word) = words.next() {
        let (name, value) = word.split_once('=').map_or((word.as_str(), None), |(name, value)| (name, Some(value)));
        let flag = word.starts_with('-');
        let header = word.split_once(':').is_some_and(|(name, value)| names_a_secret(name) && !value.trim().is_empty());
        if header || hides_a_secret(&word) {
            out.pop_if(|before| before.starts_with('-'));
        } else if word.contains("://") {
            out.push(open_address(&word));
        } else if crate::memory::looks_secret(&word) && value.is_none() {
            out.pop_if(|before| before.starts_with('-'));
        } else if names_a_secret(name) && flag {
            if value.is_none() {
                words.next_if(|next| !next.starts_with('-'));
            }
        } else if value.is_some() && (names_a_secret(name) || crate::memory::looks_secret(&word)) {
            out.push(name.into());
        } else {
            out.push(word);
        }
    }
    joined(out.iter().map(String::as_str))
}

pub fn shown(at: &str, runs: bool) -> String {
    let open = if runs { open_command(at) } else { open_address(at).split(['?', '#']).next().unwrap_or_default().to_string() };
    crate::remote::masked(&[], &open)
}

fn goes(name: String, at: &Value) -> Own {
    let text = |key: &str| at[key].as_str().filter(|text| !text.contains(char::is_control)).unwrap_or_default();
    let url = ["url", "serverUrl", "httpUrl"].into_iter().map(text).find(|url| !url.is_empty()).unwrap_or_default();
    let args = at["args"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let command = joined(std::iter::once(text("command")).chain(args).filter(|word| !word.is_empty()));
    let mut secrets = at[if url.is_empty() { "env" } else { "headers" }].as_object().into_iter().flatten().map(|(name, _)| name.clone());
    let secret_name = secrets.next().filter(|_| secrets.next().is_none()).unwrap_or_default();
    Own { name, at: if url.is_empty() { command } else { url.into() }, runs: url.is_empty(), secret_name, by: vec![] }
}

fn grouped(found: [(Provider, Vec<Found>); 4]) -> Vec<Own> {
    let mut all: BTreeMap<String, Own> = BTreeMap::new();
    for (provider, servers) in found {
        for (name, at) in servers {
            let own = all.entry(name.to_lowercase()).or_insert_with(|| goes(name.clone(), &at));
            if own.at.is_empty() {
                *own = Own { by: std::mem::take(&mut own.by), ..goes(name, &at) };
            }
            if !own.by.contains(&provider) {
                own.by.push(provider);
            }
        }
    }
    all.into_values().collect()
}

impl Own {
    pub fn shown(&self) -> String {
        shown(&self.at, self.runs)
    }

    pub fn draft(&self) -> (Draft, bool) {
        let at = if self.runs { open_command(&self.at) } else { open_address(&self.at) };
        let left_out = at != self.at;
        (Draft { name: self.name.clone(), runs: self.runs, at, secret_name: self.secret_name.clone(), secret: String::new() }, left_out)
    }
}

pub fn own() -> Vec<Own> {
    let codex = std::fs::read_to_string(folder("CODEX_HOME", ".codex").join("config.toml")).unwrap_or_default();
    grouped([
        (Provider::Claude, claude_found(None)),
        (Provider::Codex, codex_servers(&codex)),
        (Provider::Agy, agy_found()),
        (Provider::Copilot, servers(&parsed(&home().join(".copilot/mcp-config.json")))),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::{TestDir, thread};
    use crate::trackers::tests::Stand;

    fn tool(name: &str) -> Tool {
        Tool { id: uuid::Uuid::new_v4().to_string(), name: name.into(), url: "https://example.com/mcp".into(), on: true, ..Default::default() }
    }

    #[test]
    fn only_open_threads_and_workers_that_asked_get_tools() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        change(&core, |tools| *tools = vec![tool("Linear"), Tool { on: false, ..tool("Notes") }]);
        let names = |id: &str| given(&core, id).into_iter().map(|t| t.name).collect::<Vec<_>>();
        let worker = |lead: &str, connectors: bool| {
            let id = core.new_thread(&project, Provider::Claude, "default", Some(lead));
            core.edit(&id, |t| t.connectors = connectors);
            id
        };
        assert_eq!(names(&lead), ["Linear"]);
        for id in core.new_pair(&project, [(Provider::Claude, "default", "high"), (Provider::Codex, "default", "high")]) {
            assert_eq!(names(&id), ["Linear"]);
        }
        let side = core.new_thread(&project, Provider::Claude, "default", None);
        core.edit(&side, |t| t.side_of = Some(lead.clone()));
        assert_eq!(names(&side), ["Linear"]);
        assert!(names(&worker(&lead, false)).is_empty());
        assert_eq!(names(&worker(&lead, true)), ["Linear"]);
        assert!(names("gone").is_empty());

        type Case = (&'static str, fn(&mut Thread));
        let closed: [Case; 4] = [
            ("walled", |t| t.walled = true),
            ("fix", |t| t.harness.pull.fixing = Some(Default::default())),
            ("captain", |t| t.captain = Some(Default::default())),
            ("fork", |t| t.cwd = Some("/tmp/.leo/worktrees/pr-5".into())),
        ];
        for (kind, close) in closed {
            let id = core.new_thread(&project, Provider::Claude, "default", None);
            core.edit(&id, close);
            let job = worker(&id, true);
            core.edit(&job, |t| t.walled = false);
            let aside = core.new_thread(&project, Provider::Claude, "default", None);
            core.edit(&aside, |t| t.side_of = Some(id.clone()));
            for id in [&id, &job, &aside] {
                assert!(names(id).is_empty(), "{kind}");
            }
        }
    }

    #[test]
    fn a_secret_reaches_each_agent_in_its_own_shape_and_never_the_saved_state() {
        let dir = TestDir::new();
        let core = dir.core();
        let stop = AtomicBool::new(false);
        let web = Draft { name: "My Docs".into(), at: "https://example.com/mcp".into(), secret_name: "Authorization".into(), secret: "hush-1".into(), ..Default::default() };
        let command = Draft { name: "Notes".into(), runs: true, at: "npx -y notes".into(), secret_name: "NOTES_KEY".into(), secret: "hush-2".into() };
        for draft in [&web, &command] {
            put(&core, save(&core, draft, None, true, &stop).unwrap(), None);
        }
        let tools = core.lock().settings.tools.clone();
        let sent = ready(&tools, &[]);
        assert_eq!(sent.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["mydocs", "notes"]);
        assert_eq!(sent[0].claude(), json!({"type": "http", "url": "https://example.com/mcp", "headers": {"Authorization": "Bearer hush-1"}, "timeout": 600_000}));
        assert_eq!(sent[1].claude(), json!({"type": "stdio", "command": "/bin/sh", "args": ["-c", "npx -y notes"], "env": {"NOTES_KEY": "hush-2"}, "timeout": 600_000}));
        assert!(sent.iter().all(|tool| tool.codex()["tool_timeout_sec"] == 600), "every agent waits as long for a slow call");
        assert!(sent.iter().all(|tool| tool.codex()["startup_timeout_sec"] == 60), "a tool that passed leo's check has as long to start");
        assert_eq!(sent[0].codex()["http_headers"]["Authorization"], "Bearer hush-1");
        assert_eq!((&sent[1].codex()["env"]["NOTES_KEY"], &sent[1].codex()["default_tools_approval_mode"]), (&json!("hush-2"), &json!("prompt")));
        assert_eq!(sent[0].agy()["headers"], json!([{"name": "Authorization", "value": "Bearer hush-1"}]));
        assert_eq!(sent[1].agy()["env"], json!([{"name": "NOTES_KEY", "value": "hush-2"}]));
        assert!(matches!(sent[0].copilot(), Some((_, copilot_sdk::McpServerConfig::Http(c))) if c.headers["Authorization"] == "Bearer hush-1" && c.timeout == Some(600_000)));
        assert!(matches!(sent[1].copilot(), Some((_, copilot_sdk::McpServerConfig::Stdio(c))) if c.env["NOTES_KEY"] == "hush-2" && c.timeout == Some(600_000)));
        assert_eq!(ready(&tools, &["my-docs".into()]).len(), 1, "an agent's own tool keeps its name");

        core.store.flush();
        let saved = std::fs::read_to_string(dir.0.join("state.json")).unwrap();
        assert!(saved.contains("My Docs") && !saved.contains("hush"), "{saved}");

        for at in ["https://example.org/mcp", "https://example.com:444/mcp", "https://example.com@evil.dev/mcp"] {
            let moved = Draft { secret: String::new(), at: at.into(), ..web.clone() };
            assert!(!save(&core, &moved, Some(&tools[0]), true, &stop).unwrap_err().soft, "{at}");
        }
        let kept = save(&core, &Draft { secret: String::new(), at: "https://EXAMPLE.com/mcp/v2".into(), ..web.clone() }, Some(&tools[0]), true, &stop).unwrap();
        assert_eq!(keychain::read(&kept.id).unwrap().as_deref(), Some("hush-1"));
        put(&core, kept.clone(), Some(&tools[0].id));
        assert_eq!(core.lock().settings.tools[0], kept);
        keychain::forget(&kept.id).unwrap();
        assert_eq!(ready(&core.lock().settings.tools, &[]).len(), 1, "a tool whose secret is gone is left out");
    }

    #[test]
    fn a_draft_is_checked_before_anything_runs() {
        let used = tool("Linear");
        let with_secret = Tool { secret_name: "Authorization".into(), ..tool("Docs") };
        let tools = [used.clone(), with_secret.clone()];
        let draft = |name: &str, runs: bool, at: &str| Draft { name: name.into(), runs, at: at.into(), ..Default::default() };
        let web = |name: &str| draft(name, false, "https://example.com/mcp");
        for (draft, why) in [
            (draft("", false, "https://a.dev"), "Add a name and an address"),
            (draft("Notes", true, " "), "Add a name and a command"),
            (web("L-e-o"), "Leo uses that name itself"),
            (web("!!"), "Use letters or numbers in the name"),
            (web("LINEAR"), "That name is already used"),
            (draft("Notes", false, "http://a.dev"), "Start the address with https://"),
            (draft("Notes", false, "https://a.dev/ x"), "Take the spaces out of the address"),
            (Draft { secret: "x".into(), ..web("Notes") }, "Add a name for the secret"),
            (Draft { secret_name: "Key".into(), ..web("Notes") }, "Add the secret"),
            (Draft { secret_name: "Key: x\r\nHost".into(), secret: "x".into(), ..web("Notes") }, "Check the secret name"),
            (Draft { secret_name: "Key".into(), secret: "x\ny".into(), ..web("Notes") }, "Check the secret"),
            (Draft { secret_name: "1KEY".into(), secret: "x".into(), ..draft("Notes", true, "notes") }, "Check the secret name"),
        ] {
            assert_eq!(draft.check(&tools, None), Err(why));
        }
        assert_eq!(web("Linear").check(&tools, Some(&used.id)), Ok(()));
        assert_eq!(Draft::of(&with_secret).check(&tools, Some(&with_secret.id)), Ok(()));
    }

    #[test]
    fn a_web_tool_is_counted_and_a_refusal_says_why() {
        let stand = Stand::new(|request| {
            if !request.contains("X-Key: good\r\n") {
                return (401, json!({}));
            }
            let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
            let reply = |result: Value| (200, json!({"jsonrpc": "2.0", "id": body["id"], "result": result}));
            match (body["method"].as_str().unwrap(), body["params"]["cursor"].as_str()) {
                ("initialize", _) => reply(json!({"protocolVersion": "2025-03-26"})),
                ("tools/list", None) => reply(json!({"tools": [{"name": "read"}, {"name": "send"}], "nextCursor": "b"})),
                ("tools/list", Some(_)) => reply(json!({"tools": [{"name": "drop"}]})),
                _ => (202, Value::Null),
            }
        });
        let stop = AtomicBool::new(false);
        let at = |secret: Option<&str>| Ready {
            name: "x".into(),
            url: format!("http://{}/mcp", stand.at),
            command: String::new(),
            secret: secret.map(|value| ("X-Key".into(), value.into())),
        };
        assert_eq!(web_actions(&at(Some("good")), &stop), Ok(["read", "send", "drop"].map(String::from).to_vec()));
        let seen = stand.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 4);
        assert!(!seen[0].contains("Mcp-Session-Id"));
        assert!(seen[1..].iter().all(|r| r.contains("Mcp-Session-Id: one\r\n") && r.contains("MCP-Protocol-Version: 2025-03-26\r\n")), "{seen:?}");
        assert_eq!(web_actions(&at(None), &stop), Err(hard("This one needs its own sign-in. Add it in each agent.")));
        assert_eq!(web_actions(&at(Some("bad")), &stop), Err(hard("It did not accept that secret.")));
        let nobody = Ready { url: "http://127.0.0.1:1/mcp".into(), ..at(None) };
        assert!(web_actions(&nobody, &stop).unwrap_err().soft);
    }

    #[test]
    fn answers_are_read_from_json_and_from_events() {
        let reply = json!({"jsonrpc": "2.0", "id": 1, "result": {"ok": true}});
        assert_eq!(answer(&reply.to_string(), &json!(1)), Some(reply.clone()));
        let events = format!("event: message\r\ndata: {{\"method\":\"ping\",\"id\":1}}\r\n\r\nevent: message\r\ndata: {reply}\r\n\r\n");
        assert_eq!(answer(&events, &json!(1)), Some(reply.clone()));
        assert_eq!(answer(&events, &json!(2)), None);
        assert_eq!(answer("<html>", &json!(1)), None);
    }

    #[test]
    fn a_command_tool_is_counted_with_its_secret_and_ended() {
        let dir = TestDir::new();
        let core = dir.core();
        let marker = dir.file("pid", b"");
        let body = format!(
            r#"echo $$ > '{marker}'; echo starting; while read -r line; do case "$line" in *'"id":0'*) echo '{{"jsonrpc":"2.0","id":0,"result":{{}}}}';; *'"id":1'*) [ "$KEY" = good ] && echo '{{"jsonrpc":"2.0","id":1,"result":{{"tools":[{{}},{{}}]}}}}' || exit 1;; esac; done; sleep 60"#
        );
        let run = |secret: &str| Ready { name: "x".into(), url: String::new(), command: body.clone(), secret: Some(("KEY".into(), secret.into())) };
        let stop = AtomicBool::new(false);
        assert_eq!(command_actions(&core, &run("good"), &stop).map(|found| found.len()), Ok(2));
        let pid: i32 = std::fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
        assert!(unsafe { libc::kill(pid, 0) } != 0 && core.lock().procs.is_empty(), "the trial must not leave the command running");
        assert!(command_actions(&core, &run("bad"), &stop).unwrap_err().soft);
        stop.store(true, Ordering::SeqCst);
        assert!(command_actions(&core, &run("good"), &stop).is_err());
    }

    #[test]
    fn tool_settings_are_read_through_links_but_not_from_pipes_or_huge_files() {
        let dir = TestDir::new();
        let config = br#"{"mcpServers":{"docs":{}}}"#;
        let path = dir.0.join(".mcp.json");
        std::os::unix::fs::symlink(dir.file("settings", config), &path).unwrap();
        assert_eq!(names(servers(&parsed(&path))), ["docs"]);
        let pipe = dir.0.join("pipe");
        assert!(Command::new("/usr/bin/mkfifo").arg(&pipe).status().unwrap().success());
        assert!(servers(&parsed(&pipe)).is_empty());
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&vec![b' '; SETTINGS_CAP]).unwrap();
        assert!(servers(&parsed(&path)).is_empty());
    }

    #[test]
    fn what_each_agent_already_has_is_read_from_its_own_settings() {
        let claude = json!({"mcpServers": {"figma": {}}, "projects": {"/work/app": {"mcpServers": {"browser": {"command": "npx", "args": ["-y", "the browser"], "env": {"KEY": "hush"}}}}, "/work/other": {"mcpServers": {"hidden": {}}}}});
        assert_eq!(names(claude_servers(&claude, Some(Path::new("/work/app/.leo/worktrees/a")))), ["figma", "browser"]);
        let codex = "model = \"x\"\n[mcp_servers.Figma]\nurl = \"https://a.b/mcp?key=hush\"\n[mcp_servers.Figma.env]\nurl = \"b\"\n[mcp_servers.\"my.notes\"]\ncommand = \"notes\"\nargs = [\"--all\"]\n[other.x]\ncommand = \"no\"\n";
        let codex = codex_servers(codex);
        assert_eq!(names(codex.clone()), ["Figma", "my.notes"]);
        let all = grouped([(Provider::Claude, claude_servers(&claude, None)), (Provider::Codex, codex), (Provider::Agy, vec![]), (Provider::Copilot, vec![("GitHub".into(), json!({}))])]);
        let all: Vec<_> = all.iter().map(|own| (own.name.as_str(), own.shown(), own.by.as_slice())).collect();
        assert_eq!(all, [
            ("browser", "npx -y 'the browser'".into(), &[Provider::Claude][..]),
            ("Figma", "https://a.b/mcp".into(), &[Provider::Claude, Provider::Codex][..]),
            ("GitHub", String::new(), &[Provider::Copilot][..]),
            ("hidden", String::new(), &[Provider::Claude][..]),
            ("my.notes", "notes --all".into(), &[Provider::Codex][..]),
        ]);
        assert_eq!(goes("browser".into(), &claude["projects"]["/work/app"]["mcpServers"]["browser"]).draft().0.secret_name, "KEY");
    }

    #[test]
    fn a_shared_tool_leaves_its_keys_behind() {
        let drafted = |at: &str, runs| {
            let (draft, left_out) = Own { name: "x".into(), at: at.into(), runs, secret_name: String::new(), by: vec![] }.draft();
            (draft.at, left_out)
        };
        for (at, left) in [
            ("https://a.b/mcp?apiKey=hush&team=2", "https://a.b/mcp?team=2"), ("https://a.b/mcp?access_token=hush", "https://a.b/mcp"), ("https://me:hush@a.b/mcp", "https://a.b/mcp"), ("https://a.b/mcp#token=hush", "https://a.b/mcp"),
        ] {
            assert_eq!(drafted(at, false), (left.into(), true), "{at}");
            assert!(!shown(at, false).contains("hush"));
        }
        for (at, left) in [
            ("npx tool --api-key hush --all", "npx tool --all"), ("npx tool --token=hush", "npx tool"), ("npx mcp-remote https://a.b/mcp?key=hush", "npx mcp-remote https://a.b/mcp"),
            ("npx mcp-remote https://a.b --header 'Authorization: Bearer hush'", "npx mcp-remote https://a.b"), ("npx mcp-remote https://a.b --header 'Cookie: session=hush'", "npx mcp-remote https://a.b"), ("sh -c 'tool --api-key hush'", "sh"), ("sh -c 'KEY=hush tool https://a.b'", "sh"), ("docker run -e API_TOKEN=hush image", "docker run -e API_TOKEN image"), ("db-mcp postgres://me:hush@db/app", "db-mcp postgres://db/app"), ("x --url=https://a.b/?sig=hush", "x --url=https://a.b/"),
        ] {
            assert_eq!(drafted(at, true), (left.into(), true), "{at}");
            assert!(!shown(at, true).contains("hush"));
        }
        for (at, runs) in [("https://a.b/mcp?team=2#top", false), ("npx -y 'the browser' --author me", true), ("sh -c 'cd /a && npx tool'", true), ("docker run -e API_TOKEN image", true)] {
            assert_eq!(drafted(at, runs), (at.into(), false), "{at}");
        }
    }
}

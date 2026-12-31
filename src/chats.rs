use crate::state::{Item, Kind, Provider};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const LINE: u64 = 4 << 20;
const HEAD: u64 = 1 << 20;
const BYTES: u64 = 48 << 20;
// shortcut: a compressed chat over this is reported unreadable, because its latest messages
// cannot be reached without unpacking all of it; raise it if real chats get that big.
const ZIPPED: u64 = 512 << 20;
const KEPT: usize = 200;
const TEXT: usize = 20_000;
const LISTED: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub provider: Provider,
    pub session: String,
    pub path: PathBuf,
    pub cwd: String,
    pub title: String,
    pub model: String,
    pub messages: usize,
    pub partial: bool,
    pub at: i64,
}

#[derive(Default)]
pub struct Found {
    pub chats: Vec<Chat>,
    pub unreadable: usize,
}

pub struct Homes {
    pub claude: PathBuf,
    pub codex: PathBuf,
    agy: PathBuf,
    copilot: PathBuf,
}

impl Homes {
    pub fn from_env() -> Self {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        Self::for_home(&home)
    }

    pub(crate) fn for_home(home: &Path) -> Self {
        Self::resolve(home, |name| std::env::var_os(name))
    }

    pub(crate) fn resolve(home: &Path, get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Self {
        let at = |name, folder| get(name).filter(|value| !value.is_empty()).map_or_else(|| home.join(folder), PathBuf::from);
        Self {
            claude: at("CLAUDE_CONFIG_DIR", ".claude"),
            codex: at("CODEX_HOME", ".codex"),
            agy: home.join(".gemini/antigravity-cli"),
            copilot: home.join(".copilot/session-state"),
        }
    }
}

#[derive(Default)]
struct Log {
    said: VecDeque<(Kind, String, String)>,
    count: usize,
    messages: usize,
    first: String,
}

impl Log {
    fn say(&mut self, kind: Kind, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if self.first.is_empty() && kind == Kind::User {
            self.first = one_line(text);
        }
        self.messages += 1;
        self.push(kind, text, "");
    }

    fn tool(&mut self, name: &Value, args: &Value) {
        let Some(name) = name.as_str().filter(|name| !name.is_empty()) else { return };
        let subject = ["command", "path", "CommandLine", "Path"].iter().find_map(|key| args[*key].as_str()).and_then(|text| text.lines().next());
        let detail = if args.is_null() { String::new() } else { args.to_string() };
        self.push(Kind::Tool, &one_line(&format!("{name} {}", subject.unwrap_or_default())), &detail);
    }

    fn push(&mut self, kind: Kind, text: &str, detail: &str) {
        self.count += 1;
        self.said.push_back((kind, text.chars().take(TEXT).collect(), detail.chars().take(TEXT).collect()));
        if self.said.len() > KEPT {
            self.said.pop_front();
        }
    }
}

#[derive(Default)]
struct Transcript {
    cwd: String,
    first_cwd: String,
    model: String,
    custom: String,
    generated: String,
    log: Log,
    older: Log,
    parsed: bool,
    partial: bool,
}

impl Transcript {
    fn claude(&mut self, line: &Value, folder: &str) {
        let flag = |name: &str| line[name].as_bool() == Some(true);
        match line["type"].as_str() {
            Some("custom-title") => self.custom = one_line(line["customTitle"].as_str().unwrap_or_default()),
            Some("ai-title") => self.generated = one_line(line["aiTitle"].as_str().unwrap_or_default()),
            Some("summary") => self.generated = one_line(line["summary"].as_str().unwrap_or_default()),
            Some(role @ ("user" | "assistant")) if !flag("isSidechain") && !flag("isMeta") && !flag("isCompactSummary") => {
                if self.cwd.is_empty()
                    && let Some(cwd) = line["cwd"].as_str()
                {
                    let slug: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
                    if slug == folder {
                        self.cwd = cwd.into();
                    } else if self.first_cwd.is_empty() {
                        self.first_cwd = cwd.into();
                    }
                }
                let message = &line["message"];
                let text = text_of(&message["content"], "text");
                if role == "user" {
                    const INJECTED: [&str; 6] = ["<command-", "<local-command", "<task-notification", "<bash-", "<system-reminder", "[Request interrupted"];
                    if !INJECTED.iter().any(|tag| text.starts_with(tag)) {
                        self.log.say(Kind::User, &text);
                    }
                } else if message["model"].as_str() != Some("<synthetic>") {
                    if let Some(model) = message["model"].as_str() {
                        self.model = model.into();
                    }
                    self.log.say(Kind::Assistant, &text);
                }
            }
            _ => {}
        }
    }

    fn codex(&mut self, line: &Value) {
        let payload = &line["payload"];
        match (line["type"].as_str(), payload["type"].as_str()) {
            (Some("turn_context"), _) => {
                if let Some(model) = payload["model"].as_str() {
                    self.model = model.into();
                }
            }
            (Some("event_msg"), Some("item_completed")) => {
                let item = &payload["item"];
                match item["type"].as_str() {
                    Some("UserMessage") => self.log.say(Kind::User, &text_of(&item["content"], "text")),
                    Some("AgentMessage") => self.log.say(Kind::Assistant, &text_of(&item["content"], "Text")),
                    _ => {}
                }
            }
            (Some("event_msg"), Some("user_message")) => self.older.say(Kind::User, payload["message"].as_str().unwrap_or_default()),
            (Some("event_msg"), Some("agent_message")) => self.older.say(Kind::Assistant, payload["message"].as_str().unwrap_or_default()),
            _ => {}
        }
    }

    fn agy(&mut self, line: &Value) {
        let content = line["content"].as_str().unwrap_or_default();
        match (line["source"].as_str(), line["type"].as_str(), line["status"].as_str()) {
            (Some("USER_EXPLICIT"), Some("USER_INPUT"), Some("DONE")) => {
                if let Some((request, _)) = content.strip_prefix("<USER_REQUEST>\n").and_then(|text| text.rsplit_once("\n</USER_REQUEST>")) {
                    self.log.say(Kind::User, request);
                }
            }
            (Some("MODEL"), Some("PLANNER_RESPONSE"), Some("DONE")) => {
                self.log.say(Kind::Assistant, content);
                for tool in line["tool_calls"].as_array().into_iter().flatten() {
                    self.log.tool(&tool["name"], &tool["args"]);
                }
            }
            _ => {}
        }
    }

    fn copilot(&mut self, line: &Value) {
        if !line["agentId"].is_null() {
            return;
        }
        let data = &line["data"];
        let content = data["content"].as_str().unwrap_or_default();
        let model = match line["type"].as_str() {
            Some("session.start") => data["selectedModel"].as_str(),
            Some("session.model_change") => data["newModel"].as_str(),
            Some("session.title_changed") => {
                self.custom = one_line(data["title"].as_str().unwrap_or_default());
                None
            }
            Some("user.message")
                if data["agentAuthored"] != true
                    && data["isAutopilotContinuation"] != true
                    && !data["source"].as_str().is_some_and(|from| from == "system" || from.starts_with("skill-") || from.starts_with("agent-")) =>
            {
                self.log.say(Kind::User, content);
                None
            }
            Some("assistant.message") => {
                self.log.say(Kind::Assistant, content);
                None
            }
            Some("tool.execution_start") => {
                self.log.tool(&data["toolName"], &data["arguments"]);
                None
            }
            _ => None,
        };
        if let Some(model) = model {
            self.model = model.into();
        }
    }

    fn said(&mut self) -> &mut Log {
        if self.log.count == 0 { &mut self.older } else { &mut self.log }
    }
}

fn text_of(content: &Value, kind: &str) -> String {
    match content {
        Value::String(text) => text.trim().to_owned(),
        Value::Array(parts) => {
            let text: Vec<&str> = parts.iter().filter(|part| part["type"] == kind).filter_map(|part| part["text"].as_str()).collect();
            text.join("\n\n").trim().to_owned()
        }
        _ => String::new(),
    }
}

fn one_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    line.chars().filter(|c| !c.is_control()).take(80).collect()
}

fn each_line(mut from: impl BufRead, mut budget: u64, mut each: impl FnMut(&[u8]) -> bool) -> std::io::Result<bool> {
    let mut line = Vec::new();
    while budget > 0 {
        line.clear();
        let read = (&mut from).take(LINE).read_until(b'\n', &mut line)? as u64;
        if read == 0 {
            return Ok(true);
        }
        budget = budget.saturating_sub(read);
        if read == LINE && line.last() != Some(&b'\n') {
            budget = budget.saturating_sub((&mut from).take(budget).skip_until(b'\n')? as u64);
        } else if !each(&line) {
            return Ok(true);
        }
    }
    Ok(from.fill_buf()?.is_empty())
}

struct Unzip(Child);

impl Drop for Unzip {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Refuses links, and never waits on a pipe put where a file was.
fn plain_file(path: &Path) -> Option<File> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

fn open(path: &Path) -> Option<(Box<dyn BufRead>, Option<Unzip>)> {
    let file = plain_file(path)?;
    if path.extension().is_none_or(|ext| ext != "zst") {
        return Some((Box::new(BufReader::new(file)), None));
    }
    let zstd = crate::env::resolve("zstd", "")?;
    let mut child = Command::new(zstd).arg("-dcq").stdin(file).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let out = child.stdout.take()?;
    Some((Box::new(BufReader::new(out)), Some(Unzip(child))))
}

fn read(path: &Path, provider: Provider) -> Option<Transcript> {
    let folder = path.parent().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let mut found = Transcript::default();
    let mut take = |line: &[u8]| {
        if let Ok(value) = serde_json::from_slice::<Value>(line)
            && value.is_object()
        {
            found.parsed = true;
            match provider {
                Provider::Claude => found.claude(&value, &folder),
                Provider::Codex => found.codex(&value),
                Provider::Agy => found.agy(&value),
                Provider::Copilot => found.copilot(&value),
            }
        }
        true
    };
    let (mut lines, unzip) = open(path)?;
    let size = path.metadata().ok()?.len();
    let whole = if unzip.is_some() {
        if !each_line(&mut lines, ZIPPED, &mut take).ok()? {
            return None;
        }
        true
    } else if size > BYTES {
        each_line(&mut lines, HEAD, &mut take).ok()?;
        let mut file = plain_file(path)?;
        file.seek(SeekFrom::Start(size - BYTES)).ok()?;
        let mut tail = BufReader::new(file);
        tail.skip_until(b'\n').ok()?;
        each_line(tail, BYTES, &mut take).ok()?;
        false
    } else {
        each_line(&mut lines, BYTES, &mut take).ok()?
    };
    found.partial = !whole;
    if found.cwd.is_empty() {
        found.cwd = std::mem::take(&mut found.first_cwd);
    }
    Some(found)
}

fn head(path: &Path, mut want: impl FnMut(&Value) -> bool) -> Option<bool> {
    let (lines, _unzip) = open(path)?;
    let mut parsed = false;
    let mut left = 200;
    each_line(lines, HEAD, |line| {
        left -= 1;
        let value = serde_json::from_slice::<Value>(line).ok().filter(Value::is_object);
        parsed |= value.is_some();
        !value.is_some_and(|value| want(&value)) && left > 0
    })
    .ok()?;
    Some(parsed)
}

fn modified(path: &Path) -> i64 {
    let time = path.metadata().and_then(|meta| meta.modified()).ok();
    time.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |age| age.as_secs() as i64)
}

fn entries(dir: &Path) -> impl Iterator<Item = (PathBuf, std::fs::FileType)> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|entry| Some((entry.path(), entry.file_type().ok()?)))
}

/// Threads hold session ids as the providers write them and compare them as text.
fn canonical_id(text: &str) -> bool {
    uuid::Uuid::parse_str(text).is_ok_and(|id| id.hyphenated().to_string() == text)
}

/// Whether `folder` is or leads into one of `private`, however either path is written.
pub fn within(folder: &Path, private: &[PathBuf]) -> bool {
    let same = |path: &Path| path.metadata().ok().map(|meta| (meta.dev(), meta.ino()));
    let held: Vec<_> = private.iter().filter_map(|path| same(path)).collect();
    let real = folder.canonicalize();
    private.iter().any(|path| folder.starts_with(path)) || real.is_ok_and(|real| real.ancestors().any(|part| same(part).is_some_and(|id| held.contains(&id))))
}

struct Candidate {
    provider: Provider,
    session: String,
    path: PathBuf,
    cwd: String,
    title: String,
    at: i64,
}

fn claude_candidates(home: &Path, unreadable: &mut usize) -> Vec<Candidate> {
    let mut found = vec![];
    for (folder, kind) in entries(&home.join("projects")) {
        if !kind.is_dir() {
            continue;
        }
        for (path, _) in entries(&folder) {
            let Some(session) = path.file_name().and_then(|name| name.to_str()).and_then(|name| name.strip_suffix(".jsonl")) else { continue };
            if !canonical_id(session) {
                continue;
            }
            let session = session.to_owned();
            let mut terminal = false;
            let parsed = head(&path, |line| match line["entrypoint"].as_str() {
                Some(entrypoint) => {
                    terminal = entrypoint == "cli";
                    true
                }
                None => false,
            });
            if terminal {
                found.push(Candidate { provider: Provider::Claude, session, at: modified(&path), path, cwd: String::new(), title: String::new() });
            } else if parsed != Some(true) && path.metadata().is_ok_and(|meta| meta.len() > 0) {
                *unreadable += 1;
            }
        }
    }
    found
}

fn rollouts(dir: &Path, depth: usize, into: &mut Vec<PathBuf>) {
    for (path, kind) in entries(dir) {
        if kind.is_dir() && depth < 4 {
            rollouts(&path, depth + 1, into);
        } else if path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("rollout-") && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))) {
            into.push(path);
        }
    }
}

fn codex_candidates(home: &Path, unreadable: &mut usize) -> Vec<Candidate> {
    let mut paths = vec![];
    rollouts(&home.join("sessions"), 0, &mut paths);
    let mut found: HashMap<String, Candidate> = HashMap::new();
    for path in paths {
        let mut meta = Value::Null;
        head(&path, |line| {
            let header = line["type"] == "session_meta";
            if header {
                meta = line["payload"].clone();
            }
            header
        });
        let session = meta["id"].as_str().filter(|id| canonical_id(id));
        let (Some(session), Some(cwd)) = (session, meta["cwd"].as_str()) else {
            *unreadable += 1;
            continue;
        };
        let terminal = matches!(meta["originator"].as_str(), Some("codex-tui" | "codex_cli_rs"))
            && matches!(meta["thread_source"].as_str(), None | Some("user"))
            && meta["source"].is_string()
            && meta["parent_thread_id"].is_null();
        let plain = path.extension().is_some_and(|ext| ext == "jsonl");
        if terminal && (plain || !found.contains_key(session)) {
            found.insert(session.to_owned(), Candidate { provider: Provider::Codex, session: session.to_owned(), at: modified(&path), cwd: cwd.to_owned(), title: String::new(), path });
        }
    }
    found.into_values().collect()
}

fn codex_titles(home: &Path) -> HashMap<String, String> {
    let mut titles = HashMap::new();
    if let Some((lines, _)) = open(&home.join("session_index.jsonl")) {
        let _ = each_line(lines, BYTES, |line| {
            if let Ok(value) = serde_json::from_slice::<Value>(line)
                && let (Some(id), Some(name)) = (value["id"].as_str(), value["thread_name"].as_str())
            {
                titles.insert(id.to_owned(), one_line(name));
            }
            true
        });
    }
    titles
}

fn copilot_candidates(home: &Path, unreadable: &mut usize) -> Vec<Candidate> {
    let mut found = vec![];
    for (dir, kind) in entries(home) {
        let Some(session) = dir.file_name().and_then(|name| name.to_str()).filter(|id| kind.is_dir() && canonical_id(id)) else { continue };
        let path = dir.join("events.jsonl");
        let mut cwd = None;
        let mut detached = false;
        head(&path, |line| {
            if line["type"] != "session.start" {
                return false;
            }
            let data = &line["data"];
            detached = !data["detachedFromSpawningParentSessionId"].is_null();
            if data["sessionId"] == session {
                cwd = data["context"]["cwd"].as_str().map(str::to_owned);
            }
            true
        });
        if detached {
            continue;
        }
        if let Some(cwd) = cwd {
            found.push(Candidate { provider: Provider::Copilot, session: session.into(), at: modified(&path), path, cwd, title: String::new() });
        } else if path.symlink_metadata().is_ok() {
            *unreadable += 1;
        }
    }
    found
}

fn workspace_path(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://")?.strip_prefix('/')?;
    let mut bytes = path.as_bytes().iter().copied();
    let mut decoded = vec![b'/'];
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
        } else {
            byte
        };
        if byte == 0 {
            return None;
        }
        decoded.push(byte);
    }
    String::from_utf8(decoded).ok()
}

const AGY_SUMMARIES: &str = "conversation_summaries.db";

fn agy_query(home: &Path) -> Option<Command> {
    plain_file(&home.join(AGY_SUMMARIES))?;
    let mut cmd = Command::new("/usr/bin/sqlite3");
    cmd.current_dir(home).args(["-safe", "-noinit", "-nofollow", "-readonly", "-json"]);
    let wal = home.join("conversation_summaries.db-wal");
    let shm = home.join("conversation_summaries.db-shm");
    if wal.symlink_metadata().is_ok() {
        plain_file(&wal)?;
        plain_file(&shm)?;
        cmd.arg(AGY_SUMMARIES);
    } else {
        cmd.arg("file:conversation_summaries.db?mode=ro&immutable=1");
    }
    cmd.arg("SELECT conversation_id, substr(title, 1, 80) AS title, workspace_uris FROM conversation_summaries \
             WHERE non_top_level = 0 AND parent_conversation_id = '' AND spawner_conversation_id = '' AND length(workspace_uris) <= 16384");
    Some(cmd)
}

fn agy_summaries(home: &Path) -> Option<Vec<Value>> {
    let mut cmd = agy_query(home)?;
    let (status, out, _) = crate::env::run_capped(&mut cmd, std::time::Duration::from_secs(5), BYTES as usize).ok()?;
    if !status.success() {
        return None;
    }
    if out.is_empty() { Some(vec![]) } else { serde_json::from_slice(&out).ok() }
}

fn agy_candidates(home: &Path, unreadable: &mut usize) -> Vec<Candidate> {
    let Some(rows) = agy_summaries(home) else {
        *unreadable += usize::from(home.join(AGY_SUMMARIES).symlink_metadata().is_ok());
        return vec![];
    };
    rows.iter().filter_map(|row| {
        let session = row["conversation_id"].as_str().filter(|id| canonical_id(id))?;
        let uris: Vec<String> = serde_json::from_str(row["workspace_uris"].as_str()?).ok()?;
        let cwd = workspace_path(uris.first()?)?;
        let mut logs = home.to_path_buf();
        for part in ["brain", session, ".system_generated", "logs"] {
            logs.push(part);
            if !logs.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
                return None;
            }
        }
        let path = ["transcript_full.jsonl", "transcript.jsonl"].into_iter().map(|name| logs.join(name)).find(|path| {
            path.symlink_metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0)
        })?;
        let title = one_line(row["title"].as_str().unwrap_or_default());
        Some(Candidate { provider: Provider::Agy, session: session.into(), at: modified(&path), path, cwd, title })
    }).collect()
}

pub fn find(homes: &Homes, skip: &[PathBuf]) -> Found {
    let mut unreadable = 0;
    let mut candidates = claude_candidates(&homes.claude, &mut unreadable);
    candidates.extend(codex_candidates(&homes.codex, &mut unreadable));
    candidates.extend(agy_candidates(&homes.agy, &mut unreadable));
    candidates.extend(copilot_candidates(&homes.copilot, &mut unreadable));
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.at));
    let titles = codex_titles(&homes.codex);
    let mut chats = vec![];
    for candidate in candidates {
        if chats.len() == LISTED {
            break;
        }
        let Some(mut transcript) = read(&candidate.path, candidate.provider).filter(|found| found.parsed) else {
            unreadable += 1;
            continue;
        };
        let cwd = if candidate.cwd.is_empty() { std::mem::take(&mut transcript.cwd) } else { candidate.cwd };
        let messages = transcript.said().messages;
        let folder = Path::new(&cwd);
        if messages == 0 || !folder.is_absolute() || within(folder, skip) {
            continue;
        }
        let first = std::mem::take(&mut transcript.said().first);
        let indexed = if candidate.provider == Provider::Codex { titles.get(&candidate.session).cloned().unwrap_or_default() } else { candidate.title };
        let title = [transcript.custom, transcript.generated, indexed, first]
            .into_iter()
            .find(|title| !title.is_empty())
            .unwrap_or_else(|| "Terminal chat".into());
        let model = transcript.model;
        let named = model.len() <= 80 && model.starts_with(|c: char| c.is_ascii_alphanumeric()) && model.chars().all(|c| c.is_ascii_alphanumeric() || "-._[]".contains(c));
        let model = match candidate.provider {
            Provider::Copilot if named => format!("copilot:{model}"),
            Provider::Copilot => "copilot:auto".into(),
            _ if named => model,
            _ => "default".into(),
        };
        chats.push(Chat {
            provider: candidate.provider,
            session: candidate.session,
            path: candidate.path,
            cwd,
            title,
            model,
            messages,
            partial: transcript.partial,
            at: candidate.at,
        });
    }
    Found { chats, unreadable }
}

pub fn history(chat: &Chat) -> Option<Vec<Item>> {
    let mut transcript = read(&chat.path, chat.provider).filter(|found| found.parsed)?;
    let partial = transcript.partial;
    let log = transcript.said();
    let mut items = vec![];
    if partial || log.count > log.said.len() {
        items.push(Item::new(Kind::Notice, "Earlier messages of this terminal chat are not shown here. The agent still has them."));
    }
    items.extend(std::mem::take(&mut log.said).into_iter().map(|(kind, text, detail)| Item { detail, ..Item::new(kind, text) }));
    Some(items)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use serde_json::json;

    pub(crate) const CLAUDE: &str = "11111111-1111-4111-8111-111111111111";
    pub(crate) const CODEX: &str = "22222222-2222-4222-8222-222222222222";

    pub(crate) fn write(path: &Path, lines: &[Value]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(path, text).unwrap();
    }

    fn slug(path: &str) -> String {
        path.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
    }

    pub(crate) fn homes(dir: &TestDir) -> Homes {
        Homes { claude: dir.0.join("claude"), codex: dir.0.join("codex"), ..Homes::resolve(&dir.0, |_| None) }
    }

    pub(crate) fn claude_chat(dir: &TestDir, id: &str, cwd: &str, entrypoint: &str) -> PathBuf {
        let user = |content: Value, extra: Value| {
            let mut line = json!({"type": "user", "entrypoint": entrypoint, "cwd": cwd, "message": {"role": "user", "content": content}});
            line.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            line
        };
        let path = dir.0.join("claude/projects").join(slug(cwd)).join(format!("{id}.jsonl"));
        write(&path, &[
            json!({"type": "custom-title", "customTitle": "Move the made-up billing"}),
            user(json!("<command-name>/clear</command-name>"), json!({})),
            user(json!("hidden"), json!({"isMeta": true})),
            user(json!("Please move billing"), json!({})),
            json!({"type": "assistant", "cwd": cwd, "message": {"model": "claude-opus-5-6", "content": [{"type": "thinking", "thinking": "private"}]}}),
            json!({"type": "assistant", "cwd": format!("{cwd}/sub"), "message": {"model": "claude-opus-5-6", "content": [{"type": "text", "text": "Moved."}]}}),
            user(json!([{"type": "tool_result", "content": "output"}]), json!({})),
            json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "helper"}]}}),
        ]);
        path
    }

    fn codex_chat(dir: &TestDir, id: &str, cwd: &str, originator: &str, source: Value) -> PathBuf {
        let path = dir.0.join("codex/sessions/2026/01/02").join(format!("rollout-2026-01-02T00-00-00-{id}.jsonl"));
        let said = |kind: &str, part: &str, text: &str| json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {"type": kind, "content": [{"type": part, "text": text}]}}});
        write(&path, &[
            json!({"type": "session_meta", "payload": {"id": id, "cwd": cwd, "originator": originator, "source": source}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>"}]}}),
            json!({"type": "turn_context", "payload": {"model": "gpt-made-up"}}),
            said("UserMessage", "text", "Clean up the flags\nall of them"),
            said("AgentMessage", "Text", "Done."),
        ]);
        path
    }

    #[test]
    fn terminal_chats_are_found_with_their_folder_title_and_messages() {
        let dir = TestDir::new();
        claude_chat(&dir, CLAUDE, "/work/orbit", "cli");
        claude_chat(&dir, "33333333-3333-4333-8333-333333333333", "/work/orbit", "sdk-cli");
        codex_chat(&dir, CODEX, "/work/orbit", "codex-tui", json!("cli"));
        codex_chat(&dir, "44444444-4444-4444-8444-444444444444", "/work/orbit", "codex_exec", json!("exec"));
        codex_chat(&dir, "55555555-5555-4555-8555-555555555555", "/work/orbit", "codex-tui", json!({"subagent": {}}));

        let found = find(&homes(&dir), &[]);
        assert_eq!(found.unreadable, 0);
        let mut chats = found.chats;
        chats.sort_by_key(|chat| chat.session.clone());
        let seen: Vec<_> = chats.iter().map(|c| (c.provider, c.session.as_str(), c.cwd.as_str(), c.title.as_str(), c.model.as_str(), c.messages)).collect();
        assert_eq!(seen, [
            (Provider::Claude, CLAUDE, "/work/orbit", "Move the made-up billing", "claude-opus-5-6", 2),
            (Provider::Codex, CODEX, "/work/orbit", "Clean up the flags", "gpt-made-up", 2),
        ]);
        let items = history(&chats[0]).unwrap();
        let said: Vec<_> = items.iter().map(|item| (item.kind.clone(), item.text.as_str())).collect();
        assert_eq!(said, [(Kind::User, "Please move billing"), (Kind::Assistant, "Moved.")]);
        assert!(find(&homes(&dir), &[PathBuf::from("/work")]).chats.is_empty());
    }

    fn said_and_done(chat: &Chat) -> Vec<(Kind, String)> {
        history(chat).unwrap().into_iter().map(|item| (item.kind, item.text)).collect()
    }

    fn agy_chat(dir: &TestDir, id: &str, uri: &str, extra: (u8, &str, &str)) {
        let home = dir.0.join(".gemini/antigravity-cli");
        let logs = home.join("brain").join(id).join(".system_generated/logs");
        let asked = |text: &str| json!({"source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE", "content": format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>")});
        let answered = |content: &str, args: Value| json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE", "model": "made-up-internal-name", "content": content, "tool_calls": [{"name": "run_command", "args": args}]});
        write(&logs.join("transcript.jsonl"), &[asked("Count the <truncated 9 bytes>")]);
        write(&logs.join("transcript_full.jsonl"), &[
            asked("Count the made-up files"),
            json!({"source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE", "content": "hidden"}),
            answered("Counting.", json!({"CommandLine": "ls | wc -l"})),
            json!({"source": "MODEL", "type": "GENERIC", "status": "DONE", "content": "tool output"}),
        ]);
        let (nested, parent, spawner) = extra;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS conversation_summaries (conversation_id text, title text, workspace_uris text, non_top_level numeric, parent_conversation_id text, spawner_conversation_id text); \
             INSERT INTO conversation_summaries VALUES ('{id}', 'Count files', '[\"{uri}\"]', {nested}, '{parent}', '{spawner}')"
        );
        assert!(Command::new("/usr/bin/sqlite3").arg(home.join(AGY_SUMMARIES)).arg(sql).status().unwrap().success());
    }

    #[test]
    fn antigravity_terminal_chats_are_read_from_the_full_transcript() {
        let dir = TestDir::new();
        agy_chat(&dir, CLAUDE, "file:///work/made%20up", (0, "", ""));
        agy_chat(&dir, CODEX, "file:///work/orbit", (1, "", ""));
        agy_chat(&dir, "33333333-3333-4333-8333-333333333333", "file:///work/orbit", (0, CLAUDE, ""));
        agy_chat(&dir, "44444444-4444-4444-8444-444444444444", "file:///work/orbit", (0, "", CLAUDE));
        agy_chat(&dir, "55555555-5555-4555-8555-555555555555", "vscode-remote://made-up/work", (0, "", ""));

        let found = find(&homes(&dir), &[]);
        let why = agy_query(&dir.0.join(".gemini/antigravity-cli")).unwrap().output().unwrap();
        assert_eq!(found.unreadable, 0, "{} {}", why.status, String::from_utf8_lossy(&why.stderr));
        let seen: Vec<_> = found.chats.iter().map(|c| (c.provider, c.session.as_str(), c.cwd.as_str(), c.title.as_str(), c.model.as_str(), c.messages)).collect();
        assert_eq!(seen, [(Provider::Agy, CLAUDE, "/work/made up", "Count files", "default", 2)]);
        assert_eq!(said_and_done(&found.chats[0]), [
            (Kind::User, "Count the made-up files".into()),
            (Kind::Assistant, "Counting.".into()),
            (Kind::Tool, "run_command ls | wc -l".into()),
        ]);

        std::fs::write(dir.0.join(".gemini/antigravity-cli").join(AGY_SUMMARIES), b"not a database").unwrap();
        let found = find(&homes(&dir), &[]);
        assert_eq!((found.chats.len(), found.unreadable), (0, 1));
    }

    #[test]
    fn copilot_terminal_chats_leave_out_what_the_person_did_not_see() {
        let dir = TestDir::new();
        let chat = |id: &str, start: Value| {
            let event = |kind: &str, data: Value| json!({"type": kind, "data": data});
            let mut data = json!({"sessionId": id, "context": {"cwd": "/work/orbit"}, "selectedModel": "made-up-model"});
            data.as_object_mut().unwrap().extend(start.as_object().unwrap().clone());
            write(&dir.0.join(".copilot/session-state").join(id).join("events.jsonl"), &[
                event("session.start", data),
                event("user.message", json!({"content": "List the made-up files"})),
                event("user.message", json!({"content": "skill text", "source": "skill-pdf"})),
                event("user.message", json!({"content": "kickoff", "agentAuthored": true})),
                json!({"type": "assistant.message", "agentId": "made-up-helper", "data": {"content": "helper"}}),
                event("tool.execution_start", json!({"toolName": "bash", "arguments": {"command": "ls\n-a"}})),
                event("assistant.message", json!({"content": "Two."})),
            ]);
        };
        chat(CLAUDE, json!({}));
        chat(CODEX, json!({"detachedFromSpawningParentSessionId": CLAUDE}));
        chat("33333333-3333-4333-8333-333333333333", json!({"sessionId": CLAUDE}));

        let found = find(&homes(&dir), &[]);
        assert_eq!(found.unreadable, 1);
        let seen: Vec<_> = found.chats.iter().map(|c| (c.provider, c.session.as_str(), c.cwd.as_str(), c.title.as_str(), c.model.as_str(), c.messages)).collect();
        assert_eq!(seen, [(Provider::Copilot, CLAUDE, "/work/orbit", "List the made-up files", "copilot:made-up-model", 2)]);
        assert_eq!(said_and_done(&found.chats[0]), [
            (Kind::User, "List the made-up files".into()),
            (Kind::Tool, "bash ls".into()),
            (Kind::Assistant, "Two.".into()),
        ]);
        assert!(history(&found.chats[0]).unwrap()[1].detail.contains(r"ls\n-a"));
    }

    #[test]
    fn broken_and_oversized_files_are_counted_or_skipped_and_never_changed() {
        let dir = TestDir::new();
        let path = claude_chat(&dir, CLAUDE, "/work/orbit", "cli");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(b"{not json\n\xff\xfe\n");
        bytes.extend_from_slice(b"{\"type\":\"user\",\"message\":{\"content\":\"");
        bytes.resize(bytes.len() + LINE as usize, b'a');
        bytes.extend_from_slice(b"\"}}\n{\"type\":\"user\",\"message\":{\"content\":\"after the huge line\"}}\n{\"type\":");
        std::fs::write(&path, &bytes).unwrap();
        std::fs::write(path.with_file_name("66666666-6666-4666-8666-666666666666.jsonl"), b"\0\0\0garbage").unwrap();
        std::fs::write(path.with_file_name("77777777-7777-4777-8777-777777777777.jsonl"), b"").unwrap();

        let found = find(&homes(&dir), &[]);
        assert_eq!((found.chats.len(), found.unreadable), (1, 1));
        assert_eq!(found.chats[0].messages, 3);
        assert_eq!(history(&found.chats[0]).unwrap().last().unwrap().text, "after the huge line");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn a_long_chat_keeps_the_latest_messages_and_says_so() {
        let dir = TestDir::new();
        let path = dir.0.join("claude/projects/-work").join(format!("{CLAUDE}.jsonl"));
        let lines: Vec<Value> = (0..KEPT + 5)
            .map(|n| json!({"type": "user", "entrypoint": "cli", "cwd": "/work", "message": {"content": format!("message {n}")}}))
            .collect();
        write(&path, &lines);
        let found = find(&homes(&dir), &[]);
        assert_eq!((found.chats[0].messages, found.chats[0].title.as_str()), (KEPT + 5, "message 0"));
        let items = history(&found.chats[0]).unwrap();
        assert_eq!((items.len(), items[0].kind.clone(), items[1].text.as_str()), (KEPT + 1, Kind::Notice, "message 5"));
    }

    #[test]
    fn an_endless_line_costs_no_more_than_the_budget() {
        let mut source = std::io::repeat(b'a').take(16 * LINE);
        each_line(BufReader::new(&mut source), HEAD, |_| true).unwrap();
        assert!(source.limit() >= 16 * LINE - LINE - HEAD - (64 << 10), "read {}", 16 * LINE - source.limit());
    }

    #[test]
    fn a_linked_transcript_is_not_followed() {
        let dir = TestDir::new();
        let path = claude_chat(&dir, CLAUDE, "/work/orbit", "cli");
        let elsewhere = dir.0.join("elsewhere.jsonl");
        std::fs::rename(&path, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        assert!(find(&homes(&dir), &[]).chats.is_empty());
    }

    #[test]
    fn a_line_before_the_session_header_does_not_hide_a_codex_chat() {
        let dir = TestDir::new();
        let path = codex_chat(&dir, CODEX, "/work/orbit", "codex-tui", json!("cli"));
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{{\"type\":\"note\"}}\n{text}")).unwrap();
        assert_eq!(find(&homes(&dir), &[]).chats.len(), 1);
    }

    #[test]
    fn a_folder_that_leads_into_a_private_one_is_left_out_however_it_is_written() {
        let dir = TestDir::new();
        let private = dir.0.join("Private");
        std::fs::create_dir_all(private.join("captain")).unwrap();
        std::fs::create_dir_all(dir.0.join("work")).unwrap();
        std::os::unix::fs::symlink(&private, dir.0.join("link")).unwrap();
        let written = [dir.0.join("link/captain"), dir.0.join("work/../Private/captain"), dir.0.join("private/captain"), private.canonicalize().unwrap()];
        for (n, folder) in written.iter().filter(|folder| folder.is_dir()).enumerate() {
            claude_chat(&dir, &format!("{n}0000000-0000-4000-8000-000000000000"), folder.to_str().unwrap(), "cli");
        }
        let found = find(&homes(&dir), std::slice::from_ref(&private));
        assert_eq!(found.chats.iter().map(|chat| chat.cwd.as_str()).collect::<Vec<_>>(), [""; 0]);
    }

    #[test]
    fn a_long_compressed_chat_still_ends_with_its_latest_message() {
        let dir = TestDir::new();
        let Some(zstd) = crate::env::resolve("zstd", "") else { return };
        let path = codex_chat(&dir, CODEX, "/work/orbit", "codex-tui", json!("cli"));
        let mut text = std::fs::read(&path).unwrap();
        let filler = vec![b'a'; LINE as usize + 1];
        for _ in 0..BYTES / LINE + 1 {
            text.extend_from_slice(&filler);
            text.push(b'\n');
        }
        let latest = json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "AgentMessage", "content": [{"type": "Text", "text": "latest"}]}}});
        text.extend_from_slice(format!("{latest}\n").as_bytes());
        std::fs::write(&path, text).unwrap();
        assert!(Command::new(zstd).args(["-q", "--rm"]).arg(&path).status().unwrap().success());
        let found = find(&homes(&dir), &[]);
        assert_eq!(history(&found.chats[0]).unwrap().last().unwrap().text, "latest");
    }

    #[test]
    fn a_model_that_reads_as_a_flag_is_not_passed_on() {
        let dir = TestDir::new();
        let path = claude_chat(&dir, CLAUDE, "/work/orbit", "cli");
        let text = std::fs::read_to_string(&path).unwrap().replace("claude-opus-5-6", "--debug");
        std::fs::write(&path, text).unwrap();
        assert_eq!(find(&homes(&dir), &[]).chats[0].model, "default");
    }

    #[test]
    fn a_session_id_is_only_taken_in_the_form_the_providers_write() {
        let dir = TestDir::new();
        let id = "abcdefab-cdef-4bcd-8fab-abcdefabcdef";
        codex_chat(&dir, &id.to_uppercase(), "/work/orbit", "codex-tui", json!("cli"));
        claude_chat(&dir, &format!("urn:uuid:{id}"), "/work/orbit", "cli");
        assert!(find(&homes(&dir), &[]).chats.is_empty());
    }
}

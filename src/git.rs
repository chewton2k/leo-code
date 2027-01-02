use crate::state::MergeMethod;
use std::collections::{BTreeMap, HashMap, HashSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const DIFF_CAP: usize = 1 << 20;
pub(crate) const READ_CAP: usize = 16 << 20;
const PREVIEW_CAP: u64 = 64 * 1024;
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(10);
const ACTION_TIMEOUT: Duration = Duration::from_secs(120);
pub(crate) const BINARY_NOTE: &str = "Binary file changed";
pub(crate) const CUT_NOTE: &str = "Diff too large to show in full. Whole-file actions include the changes not shown";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileChange {
    pub status: char,
    pub path: String,
    pub renamed_from: Option<String>,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<String>,
    /// Parallel to `lines`: (old, new) line numbers, 0 when the line has no such side.
    pub nums: Vec<(usize, usize)>,
    pub live: bool,
    pub untracked: bool,
    pub seen: String,
    pub hunks: Vec<Vec<u8>>,
    pub note: Option<&'static str>,
    pub header: Vec<String>,
    pub digest: u64,
    pub blob: String,
    pub viewed: String,
}

impl FileChange {
    pub fn by_blob(&mut self) {
        let mut mark = DefaultHasher::new();
        self.blob_key().hash(&mut mark);
        self.digest = if self.blob.is_empty() { 0 } else { mark.finish() };
    }

    pub fn blob_key(&self) -> String {
        let short = |id: &str| id.chars().take(7).collect::<String>();
        match self.blob.split_once("..") {
            Some((before, after)) => format!("{}..{}", short(before), short(after)),
            None => self.blob.clone(),
        }
    }
}

pub(crate) fn versions(blob: &str) -> Option<[Option<&str>; 2]> {
    let (before, after) = blob.split_once("..")?;
    let id = |id: &str| (4..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit());
    (id(before) && id(after)).then(|| [before, after].map(|id| Some(id).filter(|id| id.bytes().any(|b| b != b'0'))))
}

pub(crate) struct FileBytes {
    pub size: u64,
    pub bytes: Vec<u8>,
}

const PEEK: u64 = 256 * 1024;

fn blob_bytes(cwd: &str, id: &str, most: u64) -> Option<FileBytes> {
    let run = |args: &[&str], cap| {
        let mut command = Command::new("git");
        command.args(["--no-optional-locks", "-c", NO_HOOKS, "cat-file"]).args(args).env("GIT_TERMINAL_PROMPT", "0").env("GIT_NO_LAZY_FETCH", "1");
        timed(command, cwd, "git cat-file", READ_TIMEOUT, Some(cap)).ok()
    };
    versions(&format!("{id}..{id}"))?;
    let size: u64 = String::from_utf8(run(&["-s", id], 64)?).ok()?.trim().parse().ok()?;
    let bytes = run(&["blob", id], if size > most { PEEK } else { size + 1 } as usize)?;
    Some(FileBytes { size, bytes })
}

pub(crate) fn version_bytes(root: &str, path: &str, id: &str, disk: bool, most: u64) -> Option<FileBytes> {
    disk.then(|| disk_bytes(&Path::new(root).join(path), most)).flatten().or_else(|| blob_bytes(root, id, most))
}

pub(crate) fn disk_bytes(path: &Path, most: u64) -> Option<FileBytes> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    let meta = file.metadata().ok().filter(|meta| meta.is_file())?;
    let size = meta.len();
    let mut bytes = Vec::new();
    file.take(if size > most { PEEK } else { most }).read_to_end(&mut bytes).ok()?;
    Some(FileBytes { size, bytes })
}

fn line_mark(mark: &mut DefaultHasher, sign: u8, rest: &str) {
    mark.write_u8(sign);
    rest.hash(mark);
}

fn added_digest(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut mark = DefaultHasher::new();
    line_mark(&mut mark, b'@', "");
    for line in text.split_terminator('\n') {
        line_mark(&mut mark, b'+', line);
    }
    if !text.ends_with('\n') {
        line_mark(&mut mark, b'\\', "");
    }
    mark.finish()
}

static DISK_MARKS: Mutex<BTreeMap<String, (u64, String)>> = Mutex::new(BTreeMap::new());

fn disk_mark(root: &str, file: &FileChange) -> String {
    format!("{root}/{}/{}", file.path, file.seen)
}

fn remember_mark(root: &str, file: &FileChange) {
    const MOST: usize = 4096;
    let mut marks = DISK_MARKS.lock().unwrap_or_else(|e| e.into_inner());
    if marks.len() >= MOST {
        marks.clear();
    }
    marks.insert(disk_mark(root, file), (file.digest, file.blob.clone()));
}

fn mark_disk(root: &str, files: &mut [FileChange]) {
    const AT_ONCE: usize = 500;
    let mut ask = vec![];
    for (at, f) in files.iter_mut().enumerate().filter(|(_, f)| f.digest == 0 && f.blob.is_empty() && !f.seen.is_empty()) {
        if f.status == 'D' {
            f.blob = "deleted".into();
            continue;
        }
        if let Some((digest, blob)) = DISK_MARKS.lock().unwrap_or_else(|e| e.into_inner()).get(&disk_mark(root, f)).cloned() {
            (f.digest, f.blob) = (digest, blob);
            continue;
        }
        let path = Path::new(root).join(&f.path);
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.is_symlink() {
            f.digest = std::fs::read_link(&path).map_or(0, |to| added_digest(&to.to_string_lossy()));
        } else if !meta.is_file() {
            continue;
        } else if meta.len() > READ_CAP as u64 {
            f.blob = f.seen.clone();
        } else if f.untracked && f.note.is_none() && meta.len() > 0 {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            f.digest = added_digest(&String::from_utf8_lossy(&bytes));
        } else if ask.len() < AT_ONCE {
            ask.push(at);
            continue;
        } else {
            continue;
        }
        remember_mark(root, f);
    }
    if ask.is_empty() {
        return;
    }
    let mut args = vec!["hash-object", "--no-filters", "--"];
    args.extend(ask.iter().map(|&at| files[at].path.as_str()));
    let Ok(ids) = git_timed(root, &args, READ_TIMEOUT) else { return };
    let ids: Vec<&str> = ids.lines().collect();
    if ids.len() != ask.len() {
        return;
    }
    for (at, id) in ask.into_iter().zip(ids) {
        files[at].blob = blob_mark(&files[at], id);
        remember_mark(root, &files[at]);
    }
}

fn mark_index(root: &str, files: &mut [FileChange]) {
    const AT_ONCE: usize = 500;
    let missing = |f: &FileChange| f.digest == 0 && f.blob.is_empty();
    for f in files.iter_mut().filter(|f| f.status == 'D' && missing(f)) {
        f.blob = "deleted".into();
    }
    let paths: Vec<String> = files.iter().filter(|f| missing(f)).take(AT_ONCE).map(|f| f.path.clone()).collect();
    if paths.is_empty() {
        return;
    }
    let mut args = vec!["ls-files", "-s", "-z", "--"];
    args.extend(paths.iter().map(String::as_str));
    let Ok(found) = git_timed(root, &args, READ_TIMEOUT) else { return };
    let ids: HashMap<&str, &str> = found.split_terminator('\0').filter_map(|entry| {
        let (about, path) = entry.split_once('\t')?;
        Some((path, about.split(' ').nth(1)?))
    }).collect();
    for f in files.iter_mut().filter(|f| missing(f)) {
        if let Some(id) = ids.get(f.path.as_str()) {
            f.blob = blob_mark(f, id);
        }
    }
}

fn blob_mark(file: &FileChange, after: &str) -> String {
    format!("{}..{after}", if matches!(file.status, 'A' | '?') { "0000000" } else { "" })
}

#[derive(Default)]
pub struct ChangeView {
    pub files: Vec<FileChange>,
    pub committable: Vec<String>,
    pub staged: Vec<FileChange>,
    pub index: String,
    pub root: String,
    pub others: usize,
    pub all_files: usize,
}

impl ChangeView {
    pub fn totals(&self) -> (usize, usize, usize) {
        let all = || self.staged.iter().chain(&self.files);
        let paths: HashSet<_> = all().map(|f| &f.path).collect();
        (paths.len(), all().map(|f| f.added).sum(), all().map(|f| f.removed).sum())
    }
}

fn git(cwd: &str, args: &[&str]) -> Result<String, String> {
    git_timed(cwd, args, ACTION_TIMEOUT)
}

fn git_unhooked(cwd: &str, args: &[&str]) -> Result<String, String> {
    git_hooked(cwd, args, ACTION_TIMEOUT, None, None, false)
}

fn configured_hooks(cwd: &str) -> Result<Vec<String>, String> {
    let found = match git_timed(cwd, &["config", "--name-only", "-z", "--get-regexp", r"^hook\..+\.(command|event)$"], READ_TIMEOUT) {
        Err(e) if e.is_empty() => return Ok(vec![]),
        found => found?,
    };
    if found.contains(char::REPLACEMENT_CHARACTER) {
        return Err("This repository's git config names a hook that is not UTF-8".into());
    }
    let mut names: Vec<String> = found.split_terminator('\0').filter_map(|key| Some(key.rsplit_once('.')?.0.to_string())).collect();
    names.sort();
    names.dedup();
    Ok(names)
}

fn unhook(command: &mut Command, cwd: &str) -> Result<(), String> {
    command.args(["-c", NO_HOOKS]).env("LEO_HOOK", "false");
    command.args(configured_hooks(cwd)?.iter().map(|name| format!("--config-env={name}.enabled=LEO_HOOK")));
    Ok(())
}

pub fn same_checkout(one: &str, other: &str) -> bool {
    let top = |dir: &str| git_timed(dir, &["rev-parse", "--show-toplevel"], READ_TIMEOUT).ok();
    one == other || top(one).is_some_and(|found| top(other) == Some(found))
}

pub fn all_pushed(cwd: &str) -> bool {
    let empty = |args: &[&str]| git_timed(cwd, args, READ_TIMEOUT).is_ok_and(|out| out.trim().is_empty());
    empty(&["status", "--porcelain=v1", "--untracked-files=all"]) && empty(&["rev-list", "-n1", "HEAD", "--not", "--remotes"])
}

/// Current branch name, or `@<short-sha>` when HEAD is detached.
pub fn current_branch(cwd: &str) -> Option<String> {
    let branch = git_timed(cwd, &["branch", "--show-current"], READ_TIMEOUT).ok()?;
    let trimmed = branch.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_string());
    }
    let head = git_timed(cwd, &["rev-parse", "--short", "HEAD"], READ_TIMEOUT).ok()?;
    let short = head.trim();
    (!short.is_empty()).then(|| format!("@{short}"))
}

pub fn can_auto_stage_or_commit(cwd: &str) -> bool {
    let limit = Duration::from_secs(5);
    if ["core.hooksPath", "core.fsmonitor"].into_iter().any(|key| {
        !matches!(git_timed(cwd, &["config", "--get", key], limit), Err(e) if e.is_empty())
    }) {
        return false;
    }
    const EXEC_KEYS: &str = r"^(core\.(sshcommand|pager|editor|gitproxy|askpass)|credential\.(.+\.)?helper|diff\.external|diff\..+\.(textconv|command)|filter\..+\.(clean|smudge|process)|sequence\.editor|merge\..+\.driver|gpg\.(.+\.)?program|gpg\.ssh\.defaultkeycommand|hook\..+\.command|gc\.recentobjectshook|core\.alternaterefscommand|interactive\.difffilter|pager\..+|submodule\..+\.update|remote\..+\.(uploadpack|receivepack|vcs)|trailer\..+\.(command|cmd)|protocol\.(.+\.)?allow)$";
    match git_timed(cwd, &["config", "--show-scope", "-z", "--get-regexp", EXEC_KEYS], limit) {
        Err(e) if e.is_empty() => {}
        Ok(found) if !found.split('\0').step_by(2).any(|scope| matches!(scope, "local" | "worktree")) => {}
        _ => return false,
    }
    let Ok(hooks) = git_timed(cwd, &["rev-parse", "--path-format=absolute", "--git-path", "hooks"], limit) else { return false };
    let hooks = Path::new(hooks.trim_end_matches('\n'));
    if !hooks.is_absolute() {
        return false;
    }
    bare_hooks(hooks)
}

pub fn has_hooks(cwd: &str) -> bool {
    configured_hooks(cwd).is_ok_and(|names| !names.is_empty()) || git_timed(cwd, &["rev-parse", "--path-format=absolute", "--git-path", "hooks"], READ_TIMEOUT).is_ok_and(|dir| {
        let dir = Path::new(dir.trim_end_matches('\n'));
        dir.is_dir() && !bare_hooks(dir)
    })
}

fn bare_hooks(hooks: &Path) -> bool {
    match std::fs::read_dir(hooks) {
        Ok(mut entries) => entries.all(|entry| {
            entry.is_ok_and(|entry| {
                entry.file_name().as_encoded_bytes().ends_with(b".sample")
                    || std::fs::metadata(entry.path()).is_ok_and(|meta| !meta.is_file() || meta.permissions().mode() & 0o111 == 0)
            })
        }),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Comparing files with the index runs `filter.*` commands. An agent can write the repository's own config, so a
/// read uses only what the person's config says, which keeps a global Git LFS working.
pub(crate) fn personal_filters(command: &mut Command, cwd: &str, git_dir: Option<&Path>, limit: Duration) -> Result<(), String> {
    const KEYS: &str = r"^(filter\..+\.(clean|process|required)|lfs\.extension\..+\.clean)$";
    let found = match git_timed_at(cwd, &["config", "--show-scope", "-z", "--get-regexp", KEYS], limit, git_dir, None) {
        Err(e) if e.is_empty() => return Ok(()),
        found => found?,
    };
    if found.contains(char::REPLACEMENT_CHARACTER) {
        return Err("This repository's git config names a filter that is not UTF-8".into());
    }
    let mut filters: HashMap<&str, (bool, Option<&str>)> = HashMap::new();
    for [scope, entry] in found.split('\0').collect::<Vec<_>>().as_chunks::<2>().0 {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, "true"));
        let filter = filters.entry(key).or_default();
        if matches!(*scope, "local" | "worktree") {
            filter.0 = true;
        } else {
            filter.1 = Some(value);
        }
    }
    for (n, (key, (_, personal))) in filters.into_iter().filter(|(_, (own, _))| *own).enumerate() {
        // Git LFS fails on an extension without a command.
        let off = if key.starts_with("lfs.") { "cat" } else { "" };
        // Unlike `-c`, this takes a filter name that contains `=`.
        command.arg(format!("--config-env={key}=LEO_FILTER_{n}")).env(format!("LEO_FILTER_{n}"), personal.unwrap_or(off));
    }
    Ok(())
}

/// Run Git with a deadline.
pub(crate) fn git_timed(cwd: &str, args: &[&str], limit: Duration) -> Result<String, String> {
    git_timed_at(cwd, args, limit, None, None)
}

/// `index` replaces the repository's index file, so the person's staging area is never read or written.
fn git_timed_at(cwd: &str, args: &[&str], limit: Duration, git_dir: Option<&Path>, index: Option<&Path>) -> Result<String, String> {
    git_hooked(cwd, args, limit, git_dir, index, true)
}

fn git_hooked(cwd: &str, args: &[&str], limit: Duration, git_dir: Option<&Path>, index: Option<&Path>, hooks: bool) -> Result<String, String> {
    let (&subcommand, args) = args.split_first().ok_or("Missing Git subcommand")?;
    let mut command = Command::new("git");
    command.args(["--no-optional-locks", "-c", "core.quotePath=false"]).env("GIT_TERMINAL_PROMPT", "0");
    if subcommand != "check-ignore" {
        command.arg("--literal-pathspecs");
    }
    if subcommand != "config" {
        command.args(["-c", "core.fsmonitor=false"]);
    }
    if subcommand == "apply" {
        command.args(["-c", "apply.ignoreWhitespace=no"]);
    }
    // The project's own hooks run for actions the person or leo takes on purpose; background reads skip them.
    if !hooks {
        unhook(&mut command, cwd)?;
    } else if !matches!(subcommand, "config" | "commit" | "push" | "worktree") && !args.ends_with(&["--git-path", "hooks"]) {
        command.args(["-c", NO_HOOKS]);
    }
    if let Some(git_dir) = git_dir {
        command.arg("--git-dir").arg(git_dir).args(["--work-tree", cwd]);
    }
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    if matches!(subcommand, "status" | "diff") {
        personal_filters(&mut command, cwd, git_dir, limit)?;
    }
    command.arg(subcommand);
    if subcommand == "diff" {
        command.args(["--no-ext-diff", "--no-textconv"]);
    }
    command.args(args);
    let path_list = matches!(subcommand, "status" | "diff-tree" | "diff") && args.iter().take_while(|&&arg| arg != "--").any(|&arg| arg == "-z");
    let output = timed(command, cwd, &format!("git {subcommand}"), limit, (subcommand == "diff" && !path_list).then_some(DIFF_CAP))?;
    if path_list {
        // A lossy path could select a different file.
        return String::from_utf8(output).map_err(|_| format!("git {subcommand} contains a filename that is not UTF-8"));
    }
    Ok(String::from_utf8_lossy(&output).into_owned())
}

fn timed(command: Command, cwd: &str, label: &str, limit: Duration, cap: Option<usize>) -> Result<Vec<u8>, String> {
    timed_by(crate::env::run_capped, command, cwd, label, limit, cap)
}

type Run = fn(&mut Command, Duration, usize) -> std::io::Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>)>;

fn timed_by(run: Run, mut command: Command, cwd: &str, label: &str, limit: Duration, cap: Option<usize>) -> Result<Vec<u8>, String> {
    command.current_dir(cwd).env("PATH", crate::env::login_path());
    let (status, mut stdout, stderr) = run(&mut command, limit, cap.unwrap_or(READ_CAP)).map_err(|e| match e.kind() {
        std::io::ErrorKind::TimedOut => format!("{label} took longer than {} s", limit.as_secs()),
        _ => format!("{label}: {e}"),
    })?;
    if status.success() {
        if cap == Some(stdout.len()) && !stdout.ends_with(b"\n") {
            stdout.truncate(stdout.iter().rposition(|&b| b == b'\n').map_or(0, |n| n + 1));
        }
        return Ok(stdout);
    }
    let error = String::from_utf8_lossy(&stderr);
    let missing = matches!(label, "git config" | "git rev-parse") && status.code() == Some(1);
    if error.trim().is_empty() && !missing {
        return Err(format!("{label}: {status}"));
    }
    Err(error.trim().to_string())
}

/// Working-tree changes against HEAD, untracked files included as additions.
pub fn changes(cwd: &str) -> Result<Vec<FileChange>, String> {
    let status = git_timed(cwd, &["status", "--porcelain=v1", "-z", "--untracked-files=all"], READ_TIMEOUT)?;
    let mut files = parse_porcelain(&status);
    let diff = match git_timed(cwd, &["rev-parse", "--verify", "-q", "HEAD"], READ_TIMEOUT) {
        Ok(_) => git_timed(cwd, &["diff", "HEAD", "--no-color", "--src-prefix=a/", "--dst-prefix=b/"], READ_TIMEOUT)?,
        Err(e) if e.is_empty() => String::new(),
        Err(e) => return Err(e),
    };
    let mut parsed: HashMap<_, _> = parse_diff(&diff).into_iter().map(|d| (d.path.clone(), d)).collect();
    for f in &mut files {
        if let Some(d) = parsed.remove(&f.path) {
            f.added = d.added;
            f.removed = d.removed;
            f.lines = d.lines;
            f.nums = d.nums;
            f.header = d.header;
            (f.digest, f.blob) = (d.digest, d.blob);
        } else if f.status == 'A' || f.status == '?' {
            preview_new(cwd, f);
        }
    }
    Ok(files)
}

fn preview_new(cwd: &str, f: &mut FileChange) {
    f.status = 'A';
    let path = Path::new(cwd).join(&f.path);
    if let Some((bytes, whole)) = preview_prefix(&path) {
        let text = std::str::from_utf8(&bytes).unwrap_or_default();
        f.lines = text.lines().take(400).map(|l| format!("+{l}")).collect();
        f.nums = (1..=f.lines.len()).map(|n| (0, n)).collect();
        // shortcut: count lines in the preview prefix, count the whole file if exact totals are needed.
        f.added = text.lines().count();
        if whole {
            f.digest = added_digest(&String::from_utf8_lossy(&bytes));
        }
    } else if path.is_file() && !path.is_symlink() {
        f.note = Some(BINARY_NOTE);
    }
}

fn preview_prefix(path: &Path) -> Option<(Vec<u8>, bool)> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(PREVIEW_CAP).read_to_end(&mut bytes).ok()?;
    if meta.len() > PREVIEW_CAP && !bytes.ends_with(b"\n") {
        bytes.truncate(bytes.iter().rposition(|&b| b == b'\n').map_or(bytes.len(), |n| n + 1));
        if let Err(e) = std::str::from_utf8(&bytes)
            && e.error_len().is_none()
        {
            bytes.truncate(e.valid_up_to());
        }
    }
    (!bytes.contains(&0)).then_some((bytes, meta.len() <= PREVIEW_CAP))
}

pub fn parse_porcelain(s: &str) -> Vec<FileChange> {
    let mut records = s.split_terminator('\0');
    let mut files = Vec::new();
    while let Some(record) = records.next() {
        if let Some((code, path)) = record.split_at_checked(3) {
            let source = if code.contains(['R', 'C']) { records.next() } else { None };
            let status = match code.trim() {
                "??" => '?',
                c if c.contains('D') => 'D',
                c if c.contains('A') => 'A',
                c if c.contains('R') => 'R',
                _ => 'M',
            };
            let renamed_from = source.filter(|_| status == 'R').map(str::to_owned);
            files.push(FileChange { status, path: path.to_string(), renamed_from, ..Default::default() });
        }
    }
    files
}

fn patch_path(path: &str, prefix: &str) -> Option<String> {
    let path = path.strip_suffix('\t').unwrap_or(path);
    let Some(quoted) = path.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return path.strip_prefix(prefix).map(str::to_owned);
    };
    let mut bytes = quoted.strip_prefix(prefix)?.as_bytes().iter().copied();
    let mut decoded = Vec::new();
    while let Some(b) = bytes.next() {
        decoded.push(if b == b'\\' {
            match bytes.next()? {
                b'a' => 7,
                b'b' => 8,
                b't' => b'\t',
                b'n' => b'\n',
                b'v' => 11,
                b'f' => 12,
                b'r' => b'\r',
                c @ (b'"' | b'\\') => c,
                c @ b'0'..=b'3' => {
                    let octal = [c, bytes.next()?, bytes.next()?];
                    u8::from_str_radix(std::str::from_utf8(&octal).ok()?, 8).ok()?
                }
                _ => return None,
            }
        } else {
            b
        });
    }
    String::from_utf8(decoded).ok()
}

pub fn parse_diff(s: &str) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = vec![];
    let mut marks: Vec<DefaultHasher> = vec![];
    let (mut old, mut new, mut in_hunk) = (0, 0, false);
    for raw in s.split_inclusive('\n') {
        let whole = raw.strip_suffix('\n').unwrap_or(raw);
        let line = if whole.len() < raw.len() { whole.strip_suffix('\r').unwrap_or(whole) } else { raw };
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest.rsplit(" b/").next().unwrap_or(rest).to_string();
            out.push(FileChange { status: 'M', path, ..Default::default() });
            marks.push(DefaultHasher::new());
            in_hunk = false;
            continue;
        }
        let (Some(f), Some(mark)) = (out.last_mut(), marks.last_mut()) else { continue };
        // Inside a hunk "--- x" is a removed line, so only skip file headers before the first hunk.
        if !in_hunk
            && let Some((path, prefix)) =
                line.strip_prefix("+++ ").map(|s| (s, "b/")).or_else(|| line.strip_prefix("--- ").map(|s| (s, "a/")))
        {
            if let Some(path) = patch_path(path, prefix) {
                f.path = path;
            }
            continue;
        }
        if !in_hunk && ["new file mode ", "deleted file mode ", "old mode ", "new mode ", "rename from ", "copy from ", "Binary files ", "GIT binary patch"].iter().any(|s| line.starts_with(s)) {
            if ["old mode ", "new mode ", "rename from ", "copy from "].iter().any(|s| line.starts_with(s)) {
                line_mark(mark, b'!', line);
            }
            f.header.push(line.to_string());
            continue;
        }
        if !in_hunk && let Some((before, after)) = line.strip_prefix("index ").and_then(|ids| ids.split(' ').next()?.split_once("..")) {
            f.blob = format!("{before}..{after}");
            continue;
        }
        if in_hunk || line.starts_with("@@") {
            match whole.as_bytes().first() {
                Some(b'@') => line_mark(mark, b'@', ""),
                Some(b'\\') => line_mark(mark, b'\\', ""),
                Some(&sign @ (b'+' | b'-' | b' ')) => line_mark(mark, sign, &whole[1..]),
                _ => {}
            }
        }
        if line.starts_with("@@") {
            let n = |sign: char| -> Option<usize> {
                let at = line.find(sign)? + 1;
                line[at..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
            };
            (old, new, in_hunk) = (n('-').unwrap_or(0), n('+').unwrap_or(0), true);
            f.lines.push(line.to_string());
            f.nums.push((0, 0));
        } else if line.starts_with('+') {
            f.added += 1;
            f.lines.push(line.to_string());
            f.nums.push((0, new));
            new += 1;
        } else if line.starts_with('-') {
            f.removed += 1;
            f.lines.push(line.to_string());
            f.nums.push((old, 0));
            old += 1;
        } else if line.starts_with(' ') {
            f.lines.push(line.to_string());
            f.nums.push((old, new));
            old += 1;
            new += 1;
        }
    }
    let nothing = DefaultHasher::new().finish();
    for (f, mark) in out.iter_mut().zip(marks) {
        f.digest = Some(mark.finish()).filter(|&found| found != nothing).unwrap_or(0);
    }
    out
}

pub fn commit(cwd: &str, message: &str, paths: &[String], hooks: bool) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("Write a commit message first".into());
    }
    if paths.is_empty() {
        return Err("No changed files to commit".into());
    }
    let mut already_args = vec!["diff", "--cached", "--name-only", "-z", "--"];
    already_args.extend(paths.iter().map(String::as_str));
    let already: HashSet<String> = git(cwd, &already_args)
        .unwrap_or_default()
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    let mut add = vec!["add", "-A", "--"];
    add.extend(paths.iter().map(String::as_str));
    git(cwd, &add)?;
    let mut commit = vec!["commit", "--only", "-m", message, "--"];
    commit.extend(paths.iter().map(String::as_str));
    if let Err(err) = git_hooked(cwd, &commit, ACTION_TIMEOUT, None, None, hooks) {
        let unstage: Vec<&str> = paths.iter().map(String::as_str).filter(|p| !already.contains(*p)).collect();
        if !unstage.is_empty() {
            let mut reset = vec!["reset", "-q", "HEAD", "--"];
            reset.extend(unstage);
            let _ = git(cwd, &reset);
        }
        return Err(err);
    }
    git(cwd, &["log", "-1", "--format=%h %s"]).map(|s| s.trim().to_string())
}

pub(crate) fn diff_bytes(root: &str, from: &[&str], paths: &[&str], limit: Duration) -> Result<(Vec<u8>, bool), String> {
    let mut command = Command::new("git");
    personal_filters(&mut command, root, None, limit)?;
    command
        .args(["--no-optional-locks", "--literal-pathspecs", "-c", "core.quotePath=false", "-c", "core.fsmonitor=false"])
        .args(["-c", "core.hooksPath=/dev/null", "-c", "diff.suppressBlankEmpty=false", "diff", "--no-ext-diff", "--no-textconv"])
        .args(["--no-color", "--src-prefix=a/", "--dst-prefix=b/", "-U3", "--inter-hunk-context=0", "-M", "--submodule=short"])
        .args(from)
        .arg("--")
        .args(paths)
        .env("GIT_TERMINAL_PROMPT", "0");
    let mut out = timed(command, root, "git diff", limit, None)?;
    let cut = out.len() > DIFF_CAP;
    if cut {
        out.truncate(DIFF_CAP);
        out.truncate(out.iter().rposition(|&b| b == b'\n').map_or(0, |n| n + 1));
    }
    Ok((out, cut))
}

#[derive(Default)]
struct Section {
    path: String,
    header: Vec<u8>,
    hunks: Vec<Vec<u8>>,
}

fn sections(patch: &[u8]) -> Vec<Section> {
    let mut out: Vec<Section> = vec![];
    let mut in_hunk = false;
    for line in patch.split_inclusive(|&b| b == b'\n') {
        if line.starts_with(b"diff --") {
            out.push(Section { header: line.to_vec(), ..Default::default() });
            in_hunk = false;
            continue;
        }
        let Some(section) = out.last_mut() else { continue };
        if line.starts_with(b"@@") {
            section.hunks.push(line.to_vec());
            in_hunk = true;
        } else if in_hunk {
            match section.hunks.last_mut() {
                Some(hunk) if matches!(line.first(), Some(b' ' | b'+' | b'-' | b'\\')) => hunk.extend_from_slice(line),
                _ => in_hunk = false,
            }
        } else if !line.starts_with(b"* ") {
            section.header.extend_from_slice(line);
        }
    }
    for section in &mut out {
        section.path = section_path(&String::from_utf8_lossy(&section.header));
    }
    out
}

fn section_path(header: &str) -> String {
    let named = |start: &str, prefix: &str| header.lines().find_map(|l| l.strip_prefix(start)).and_then(|p| patch_path(p, prefix));
    let first = header.lines().next().unwrap_or_default();
    named("+++ ", "b/")
        .or_else(|| named("--- ", "a/"))
        .or_else(|| named("rename to ", ""))
        .or_else(|| {
            let rest = first.strip_prefix("diff --git ")?;
            if rest.ends_with('"') {
                return patch_path(&rest[rest.rfind(" \"b/")? + 1..], "b/");
            }
            let n = rest.len().checked_sub(5)? / 2;
            rest.get(2..2 + n).map(str::to_owned)
        })
        .unwrap_or_else(|| first.rsplit(' ').next().unwrap_or_default().to_owned())
}

fn whole_hunk(hunk: &[u8]) -> bool {
    let mut lines = hunk.split_inclusive(|&b| b == b'\n');
    let header = String::from_utf8_lossy(lines.next().unwrap_or_default()).into_owned();
    let mut ranges = header.split(' ').skip(1).map(|range| range.split_once(',').map_or(Some(1), |(_, n)| n.parse::<usize>().ok()));
    let (Some(Some(old)), Some(Some(new))) = (ranges.next(), ranges.next()) else { return false };
    let (mut seen_old, mut seen_new) = (0, 0);
    for line in lines {
        seen_old += usize::from(matches!(line.first(), Some(b' ' | b'-')));
        seen_new += usize::from(matches!(line.first(), Some(b' ' | b'+')));
    }
    hunk.ends_with(b"\n") && (seen_old, seen_new) == (old, new)
}

fn fill(files: &mut [FileChange], patch: &[u8], cut: bool) {
    let mut found = sections(patch);
    if cut && let Some(hunk) = found.last_mut().and_then(|last| last.hunks.last_mut()) {
        hunk.push(b'~');
    }
    let last = found.last().filter(|_| cut).map(|section| section.path.clone());
    let mut by_path: HashMap<String, Vec<Section>> = HashMap::new();
    for section in found {
        by_path.entry(section.path.clone()).or_default().push(section);
    }
    for f in files {
        let Some(parts) = by_path.remove(&f.path) else {
            if cut && f.status != '?' {
                f.note = Some(CUT_NOTE);
            }
            continue;
        };
        let header: Vec<_> = parts.iter().map(|s| String::from_utf8_lossy(&s.header).into_owned()).collect();
        let marked = |start: &str| header.iter().flat_map(|h| h.lines()).any(|l| l.starts_with(start));
        let gitlink = header.iter().any(|h| h.lines().any(|l| l.ends_with(" 160000")));
        let whole_file_only = parts.len() > 1 || f.renamed_from.is_some() || gitlink || marked("old mode ") || f.note.is_some();
        if marked("Binary files ") {
            f.note = Some(BINARY_NOTE);
        }
        if last.as_ref() == Some(&f.path) {
            f.note = Some(CUT_NOTE);
        }
        for section in &parts {
            let mut text = section.header.clone();
            section.hunks.iter().for_each(|hunk| text.extend_from_slice(hunk));
            let Some(parsed) = parse_diff(&String::from_utf8_lossy(&text)).pop() else { continue };
            f.added += parsed.added;
            f.removed += parsed.removed;
            f.digest = if f.digest == 0 { parsed.digest } else { f.digest.rotate_left(5) ^ parsed.digest };
            f.blob.push_str(&parsed.blob);
            f.lines.extend(parsed.lines);
            f.nums.extend(parsed.nums);
            f.hunks.extend(section.hunks.iter().map(|hunk| {
                if !whole_file_only && whole_hunk(hunk) { hunk.clone() } else { Vec::new() }
            }));
        }
        if last.as_ref() == Some(&f.path) {
            f.by_blob();
        }
    }
}

fn split_index(root: &str) -> Result<(Vec<FileChange>, Vec<FileChange>), String> {
    let status = git_timed(root, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--renames"], READ_TIMEOUT)?;
    let mut records = status.split_terminator('\0');
    let (mut staged, mut unstaged, mut conflicted) = (Vec::new(), Vec::new(), Vec::new());
    let letter = |c: u8| match c {
        b'D' => 'D',
        b'A' | b'C' => 'A',
        b'R' => 'R',
        _ => 'M',
    };
    while let Some(record) = records.next() {
        let Some((code, path)) = record.split_at_checked(3) else { continue };
        let code = &code.as_bytes()[..2];
        let source = if code.iter().any(|c| matches!(c, b'R' | b'C')) { records.next() } else { None };
        let entry = |c: u8| FileChange {
            status: letter(c),
            path: path.to_owned(),
            renamed_from: source.filter(|_| c == b'R').map(str::to_owned),
            live: !path.ends_with('/'),
            ..Default::default()
        };
        if matches!(code, b"DD" | b"AU" | b"UD" | b"UA" | b"DU" | b"AA" | b"UU") {
            conflicted.push(path);
            unstaged.push(FileChange { live: false, note: Some("Resolve the conflict before staging"), ..entry(b'M') });
        } else if code == b"??" {
            unstaged.push(FileChange { status: '?', untracked: true, ..entry(b'A') });
        } else {
            if code[0] != b' ' {
                staged.push(entry(code[0]));
            }
            if code[1] != b' ' {
                let mut file = entry(code[1]);
                if code[1] == b'A' {
                    file.note = Some("Stage the file to include it");
                }
                unstaged.push(file);
            }
        }
    }
    let mut folders = Vec::new();
    for f in unstaged.iter_mut().filter(|f| f.live) {
        f.seen = seen(root, &f.path, f.renamed_from.as_deref());
        if std::fs::symlink_metadata(Path::new(root).join(&f.path)).is_ok_and(|meta| meta.is_dir()) {
            folders.push(f.path.clone());
        }
    }
    if !unstaged.is_empty() {
        let (patch, cut) = diff_bytes(root, &[], &[], READ_TIMEOUT)?;
        let (mut plain, mut marked): (Vec<_>, Vec<_>) = unstaged.into_iter().partition(|f| !conflicted.contains(&f.path.as_str()));
        fill(&mut plain, &patch, cut);
        if !conflicted.is_empty() {
            let (patch, cut) = diff_bytes(root, &["HEAD"], &conflicted, READ_TIMEOUT)?;
            fill(&mut marked, &patch, cut);
        }
        unstaged = plain.into_iter().chain(marked).collect();
        unstaged.sort_by(|a, b| a.path.cmp(&b.path));
        for f in unstaged.iter_mut().filter(|f| f.status == '?') {
            preview_new(root, f);
        }
    }
    if !folders.is_empty() {
        let mut args = vec!["diff", "--name-only", "-z", "--ignore-submodules=dirty", "--"];
        args.extend(folders.iter().map(String::as_str));
        let moved = git_timed(root, &args, READ_TIMEOUT)?;
        let moved: HashSet<_> = moved.split_terminator('\0').collect();
        for f in unstaged.iter_mut().filter(|f| folders.contains(&f.path) && !moved.contains(f.path.as_str())) {
            f.live = false;
            f.note = Some("Commit the changes inside the submodule first");
        }
    }
    mark_disk(root, &mut unstaged);
    if !staged.is_empty() {
        let (patch, cut) = diff_bytes(root, &["--cached"], &[], READ_TIMEOUT)?;
        fill(&mut staged, &patch, cut);
        mark_index(root, &mut staged);
    }
    Ok((staged, unstaged))
}

pub fn seen(root: &str, path: &str, renamed_from: Option<&str>) -> String {
    let one = |path: &str| {
        let file = Path::new(root).join(path);
        match std::fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_dir() => {
                let head = file.to_str().and_then(|dir| git_timed(dir, &["rev-parse", "HEAD"], READ_TIMEOUT).ok());
                head.unwrap_or_default()
            }
            Ok(m) => format!("{} {} {} {} {} {} {}", m.ino(), m.mode(), m.size(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()),
            Err(_) => String::new(),
        }
    };
    format!("{}/{}", one(path), renamed_from.map(one).unwrap_or_default())
}

pub fn review_view(cwd: &str, thread: Option<ChangeView>) -> Result<ChangeView, String> {
    let root = git_timed(cwd, &["rev-parse", "--show-toplevel"], READ_TIMEOUT)?.trim_end_matches('\n').to_owned();
    let (mut staged, mut unstaged) = split_index(&root)?;
    let repo = repo_identity(&root);
    for files in [&mut staged, &mut unstaged] {
        crate::viewed::stamp(&repo, files);
    }
    let index = if staged.is_empty() { String::new() } else { staged_mark(&root)? };
    let all_files = staged.iter().chain(&unstaged).map(|f| &f.path).collect::<HashSet<_>>().len();
    let Some(thread) = thread else {
        let committable = unstaged.iter().flat_map(|f| std::iter::once(f.path.clone()).chain(f.renamed_from.clone())).collect();
        return Ok(ChangeView { files: unstaged, committable, staged, index, root, others: 0, all_files });
    };
    let in_index: HashSet<_> = staged.iter().flat_map(|f| std::iter::once(&f.path).chain(&f.renamed_from)).collect();
    let mut live: HashMap<_, _> = unstaged.into_iter().map(|f| (f.path.clone(), f)).collect();
    let files = thread.files.into_iter().filter_map(|mut saved| {
        crate::viewed::stamp(&repo, std::slice::from_mut(&mut saved));
        let current = thread.committable.contains(&saved.path);
        match live.remove(&saved.path) {
            Some(now) if current => Some(now),
            Some(_) => {
                saved.note = Some("Changed since this thread's last turn");
                Some(saved)
            }
            None if in_index.contains(&saved.path) => None,
            None => Some(saved),
        }
    }).collect();
    Ok(ChangeView { files, committable: thread.committable, staged, index, root, others: live.len(), all_files })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Stage,
    Unstage,
    Discard,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub root: String,
    pub path: String,
    pub renamed_from: Option<String>,
    pub staged: bool,
    pub hunk: Option<Vec<u8>>,
    pub seen: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    bytes: Vec<u8>,
    mode: u32,
    link: bool,
}

#[derive(Clone, Debug)]
pub enum Discarded {
    Hunk { patch: Vec<u8>, staged: bool, before: Option<Saved>, after: Option<Saved> },
    New(Saved),
}

fn apply_patch(root: &str, patch: &[u8], flags: &[&str]) -> Result<(), String> {
    let temp = TempIndex::new()?;
    let file = temp.0.join("patch");
    std::fs::write(&file, patch).map_err(|e| format!("temporary patch: {e}"))?;
    let file = file.to_str().ok_or("temporary patch: path is not UTF-8")?;
    if flags.contains(&"--index") {
        git(root, &["update-index", "-q", "--unmerged", "--refresh"])?;
    }
    let mut args = vec!["apply", "--whitespace=nowarn"];
    args.extend_from_slice(flags);
    args.push(file);
    git(root, &args).map(drop)
}

pub fn review(target: &Target, action: Move) -> Result<Option<Discarded>, String> {
    let Target { root, path, staged, .. } = target;
    let stale = || format!("{path} changed since this diff was read. Nothing was changed.");
    let paths: Vec<&str> = std::iter::once(path.as_str()).chain(target.renamed_from.as_deref()).collect();
    let Some(hunk) = &target.hunk else {
        if !*staged && seen(root, path, target.renamed_from.as_deref()) != target.seen {
            return Err(stale());
        }
        return match action {
            Move::Stage => git(root, &[&["add", "-A", "--"][..], &paths].concat()).map(|_| None),
            Move::Unstage => git(root, &[&["reset", "-q", "--"][..], &paths].concat()).map(|_| None),
            Move::Discard if !staged && target.renamed_from.is_none() => {
                let (patch, cut) = diff_bytes(root, &["--binary", "--no-renames"], &paths, READ_TIMEOUT)?;
                if patch.is_empty() && !cut {
                    return discard_new(root, path).map(Some);
                }
                let parts = sections(&patch);
                if cut || !matches!(parts.as_slice(), [part] if part.path == *path)
                    || seen(root, path, None) != target.seen
                {
                    return Err(stale());
                }
                reverse_change(root, path, patch, false, &["--reverse"]).map(Some)
            }
            Move::Discard => Err(stale()),
        };
    };
    let from: &[&str] = if *staged { &["--cached"] } else { &[] };
    let (patch, cut) = diff_bytes(root, from, &paths, READ_TIMEOUT)?;
    let mut found = sections(&patch);
    if cut && let Some(last) = found.last_mut() {
        last.hunks.pop();
    }
    let mut patch = found
        .into_iter()
        .find(|s| s.path == *path && s.hunks.iter().any(|h| h == hunk && whole_hunk(h)))
        .ok_or_else(stale)?
        .header;
    patch.extend_from_slice(hunk);
    let flags: &[&str] = match (action, staged) {
        (Move::Stage, false) => &["--cached"],
        (Move::Unstage, true) => &["--cached", "--reverse"],
        (Move::Discard, false) => &["--reverse"],
        (Move::Discard, true) => &["--index", "--reverse"],
        _ => return Err(stale()),
    };
    if action == Move::Discard {
        if *staged && !diff_bytes(root, &[], &paths, READ_TIMEOUT)?.0.is_empty() {
            return Err(format!("{path} also has changes that are not staged. Unstage this one first, then discard it."));
        }
        return reverse_change(root, path, patch, *staged, flags).map(Some);
    }
    apply_patch(root, &patch, flags).map_err(|e| format!("{path} could not be changed, so nothing was. {e}"))?;
    Ok(None)
}

fn reverse_change(root: &str, path: &str, patch: Vec<u8>, staged: bool, flags: &[&str]) -> Result<Discarded, String> {
    let before = read_saved(root, path)?;
    apply_patch(root, &patch, flags).map_err(|e| format!("{path} could not be changed, so nothing was. {e}"))?;
    let after = read_saved(root, path).unwrap_or_default();
    Ok(Discarded::Hunk { patch, staged, before, after })
}

pub fn discard_file(root: &str, file: &FileChange) -> Result<String, String> {
    let path = file.path.as_str();
    if seen(root, path, file.renamed_from.as_deref()) != file.seen {
        return Err(format!("{path} changed since this diff was read. Nothing was changed."));
    }
    let saved = snapshot(root, ACTION_TIMEOUT)?;
    if file.untracked {
        discard_new(root, path)?;
    } else {
        let paths: Vec<&str> = std::iter::once(path).chain(file.renamed_from.as_deref()).collect();
        let (patch, cut) = diff_bytes(root, &["--binary"], &paths, READ_TIMEOUT)?;
        if cut || patch.is_empty() {
            return Err(format!("{path} is too large to discard from here. Nothing was changed."));
        }
        apply_patch(root, &patch, &["--reverse"]).map_err(|e| format!("{path} could not be changed, so nothing was. {e}"))?;
    }
    Ok(split_snap(&saved).0.to_string())
}

pub fn unpushed(cwd: &str) -> Option<usize> {
    git_timed(cwd, &["remote", "get-url", "origin"], READ_TIMEOUT).ok()?;
    git_timed(cwd, &["rev-list", "--count", "HEAD", "--not", "--remotes=origin"], READ_TIMEOUT).ok()?.trim().parse().ok()
}

pub fn pull_rebase(cwd: &str) -> Result<(), String> {
    let branch = current_branch(cwd).filter(|branch| !branch.starts_with('@')).ok_or("This folder is not on a branch")?;
    git(cwd, &["pull", "--rebase", "origin", &branch]).map(drop).inspect_err(|_| {
        let _ = git(cwd, &["rebase", "--abort"]);
    })
}

pub fn push_head(cwd: &str, hooks: bool) -> Result<(), String> {
    if current_branch(cwd).is_some_and(|branch| branch.starts_with(FORK_BRANCH)) {
        return Err(FROM_FORK.into());
    }
    git_hooked(cwd, &["push", "-u", "origin", "HEAD"], ACTION_TIMEOUT, None, None, hooks).map(drop)
}

fn read_saved(root: &str, path: &str) -> Result<Option<Saved>, String> {
    let file = Path::new(root).join(path);
    let read = |e: std::io::Error| format!("{path}: {e}");
    let meta = match std::fs::symlink_metadata(&file) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(read(e)),
    };
    let link = meta.file_type().is_symlink();
    let bytes = if link {
        std::fs::read_link(&file).map_err(read)?.into_os_string().into_encoded_bytes()
    } else if meta.is_file() && meta.len() <= READ_CAP as u64 {
        std::fs::read(&file).map_err(read)?
    } else {
        return Err(format!("{path} is too large to keep for Undo, so it was left alone."));
    };
    Ok(Some(Saved { bytes, mode: meta.permissions().mode(), link }))
}

fn write_saved(file: &Path, saved: &Saved, replace: bool) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let new = if replace { file.with_file_name(format!(".leo-undo-{}", uuid::Uuid::new_v4())) } else { file.to_path_buf() };
    let write = || {
        if saved.link {
            std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(&saved.bytes), &new)?;
        } else {
            let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&new)?;
            out.write_all(&saved.bytes)?;
            out.set_permissions(std::fs::Permissions::from_mode(saved.mode))?;
        }
        if replace { std::fs::rename(&new, file) } else { Ok(()) }
    };
    write().inspect_err(|_| {
        if replace {
            let _ = std::fs::remove_file(&new);
        }
    })
}

fn discard_new(root: &str, path: &str) -> Result<Discarded, String> {
    let status = git_timed(root, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--", path], READ_TIMEOUT)?;
    if status != format!("?? {path}\0") {
        return Err(format!("{path} is no longer a new file. Nothing was changed."));
    }
    let saved = read_saved(root, path)?.ok_or_else(|| format!("{path} is already gone. Nothing was changed."))?;
    std::fs::remove_file(Path::new(root).join(path)).map_err(|e| format!("{path}: {e}"))?;
    Ok(Discarded::New(saved))
}

fn put_back(root: &str, path: &str, discarded: &Discarded) -> Result<(), String> {
    let file = Path::new(root).join(path);
    match discarded {
        Discarded::New(saved) => write_saved(&file, saved, false).map_err(|e| e.to_string()),
        Discarded::Hunk { patch, staged, before, after } => {
            if read_saved(root, path)? != *after {
                return Err("The file is no longer as the discard left it.".into());
            }
            if *staged {
                apply_patch(root, patch, &["--cached"])?;
            }
            match before {
                Some(saved) => write_saved(&file, saved, after.is_some()),
                None => std::fs::remove_file(&file),
            }
            .map_err(|e| e.to_string())
        }
    }
}

pub fn undo_discard(root: &str, path: &str, discarded: &Discarded) -> Result<(), String> {
    let Err(error) = put_back(root, path, discarded) else { return Ok(()) };
    let bytes = match discarded {
        Discarded::Hunk { patch, .. } => patch,
        Discarded::New(saved) => &saved.bytes,
    };
    let name = format!("leo-discarded-{}", uuid::Uuid::new_v4());
    let saved = Path::new(root).join(git(root, &["rev-parse", "--git-path", &name])?.trim_end_matches('\n'));
    std::fs::write(&saved, bytes).map_err(|e| format!("{error}; {e}"))?;
    Err(format!("{path} changed since the discard, so Undo left it alone. What was discarded is saved in {}. {error}", saved.display()))
}

pub fn reviewed_tree(root: &str, after: &str, path: &str) -> Result<String, String> {
    let deadline = Instant::now() + READ_TIMEOUT;
    let live = snapshot(root, left(deadline))?;
    with_paths(root, after, &live, &[path.to_owned()], deadline)
}

pub fn tree_without(root: &str, after: &str, path: &str, discarded: &Discarded) -> Result<String, String> {
    let deadline = Instant::now() + READ_TIMEOUT;
    let temp = TempIndex::new()?;
    let index = temp.file();
    let run = |args: &[&str]| git_timed_at(root, args, left(deadline), None, Some(&index));
    run(&["read-tree", after])?;
    match discarded {
        Discarded::Hunk { patch, .. } => {
            let file = temp.0.join("patch");
            std::fs::write(&file, patch).map_err(|e| format!("temporary patch: {e}"))?;
            let file = file.to_str().ok_or("temporary patch: path is not UTF-8")?;
            run(&["apply", "--cached", "--reverse", "--whitespace=nowarn", file])?;
        }
        Discarded::New(_) => {
            run(&["update-index", "--force-remove", "--", path])?;
        }
    }
    run(&["write-tree"]).map(|s| s.trim().to_string())
}

fn staged_mark(root: &str) -> Result<String, String> {
    git_timed(root, &["diff", "--cached", "--raw", "--no-abbrev", "--no-renames", "-z"], READ_TIMEOUT)
}

pub fn commit_staged(root: &str, message: &str, shown: &str, hooks: bool) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("Write a commit message first".into());
    }
    if staged_mark(root)? != shown {
        return Err("The staged changes moved since they were shown. Nothing was committed; check them and try again.".into());
    }
    git_hooked(root, &["commit", "-m", message], ACTION_TIMEOUT, None, None, hooks)?;
    git(root, &["log", "-1", "--format=%h %s"]).map(|s| s.trim().to_string())
}

fn exclude_worktrees(path: &Path) -> std::io::Result<()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut options = std::fs::OpenOptions::new();
    options.read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let mut old = Vec::new();
    match options.open(path) {
        Ok(mut file) => {
            if !file.metadata()?.is_file() {
                return Err(std::io::Error::other("expected a regular file"));
            }
            file.read_to_end(&mut old)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
        }
        Err(e) => return Err(e),
    }
    if old.split(|&b| b == b'\n').any(|line| line == b".leo/" || line == b".leo/\r") {
        return Ok(());
    }
    let mut file = options.append(true).create(true).open(path)?;
    file.write_all(if old.is_empty() || old.ends_with(b"\n") { b".leo/\n" } else { b"\n.leo/\n" })
}

pub fn branches(cwd: &str) -> Option<Vec<String>> {
    let listing = git_timed(cwd, &["for-each-ref", "--sort=-committerdate", "--format=%(refname)", "refs/heads", "refs/remotes"], READ_TIMEOUT).unwrap_or_default();
    if listing.is_empty()
        && let Err(why) = git_timed(cwd, &["rev-parse", "--verify", "-q", "HEAD"], READ_TIMEOUT)
        && (why.is_empty() || why.contains("not a git repository"))
    {
        return None;
    }
    let (local, remote): (Vec<&str>, Vec<&str>) = listing.lines().partition(|name| name.starts_with("refs/heads/"));
    let local = local.into_iter().filter_map(|name| name.strip_prefix("refs/heads/")).filter(|name| !name.starts_with(crate::state::BRANCH_PREFIX));
    let remote = remote.into_iter().filter_map(|name| name.strip_prefix("refs/remotes/")).filter(|name| !name.ends_with("/HEAD"));
    Some(local.chain(remote).map(str::to_string).collect())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BranchRow {
    pub name: String,
    pub current: bool,
    pub default: bool,
    pub elsewhere: bool,
    pub remote: bool,
}

pub fn branch_rows(cwd: &str) -> Vec<BranchRow> {
    let format = "--format=%(refname)%09%(HEAD)%09%(worktreepath)";
    let listing = git_timed(cwd, &["for-each-ref", "--sort=-committerdate", format, "refs/heads", "refs/remotes"], READ_TIMEOUT).unwrap_or_default();
    let default = default_branch(cwd);
    let mut rows: Vec<BranchRow> = vec![];
    let mut remote = vec![];
    for line in listing.lines() {
        let mut fields = line.split('\t');
        let (name, head, worktree) = (fields.next().unwrap_or_default(), fields.next(), fields.next().unwrap_or_default());
        if let Some(name) = name.strip_prefix("refs/heads/") {
            let current = head == Some("*");
            if !name.starts_with(FORK_BRANCH) {
                rows.push(BranchRow { name: name.into(), current, default: false, elsewhere: !current && !worktree.is_empty(), remote: false });
            }
        } else if let Some((_, name)) = name.strip_prefix("refs/remotes/").and_then(|n| n.split_once('/'))
            && name != "HEAD"
            && !name.starts_with(FORK_BRANCH)
        {
            remote.push(name.to_string());
        }
    }
    for name in remote {
        if !rows.iter().any(|r| r.name == name) {
            rows.push(BranchRow { name, remote: true, ..Default::default() });
        }
    }
    for row in &mut rows {
        row.default = default.as_deref() == Some(row.name.as_str());
    }
    rows.sort_by_key(|r| (!r.current, !r.default));
    rows
}

pub fn switch_branch(cwd: &str, name: &str, create: bool) -> Result<(), String> {
    if name.starts_with('-') {
        return Err("A branch name cannot start with -".into());
    }
    let args: &[&str] = if create { &["switch", "-c", name] } else { &["switch", name] };
    git(cwd, args).map(drop)
}

pub fn pr_brief(cwd: &str, url: &str) -> Result<Pr, String> {
    parse_pr(&crate::github::read(cwd, &["pr", "view", url, "--json", "number,title,url,state,isDraft,statusCheckRollup"])?)
}

/// A new worktree on branch `<prefix><name>` under `<repo>/.leo/worktrees/`; returns (path, branch).
#[cfg(test)]
pub fn add_worktree(repo: &str, name: &str, prefix: &str) -> Result<(String, String), String> {
    add_worktree_from(repo, name, prefix, None, true)
}

pub fn add_worktree_from(repo: &str, name: &str, prefix: &str, base: Option<&str>, hooks: bool) -> Result<(String, String), String> {
    if base.is_some_and(|base| base.starts_with(FORK_BRANCH)) {
        return Err("A fork's branch cannot be the starting point, because nothing would guard it. Open the pull request instead.".into());
    }
    // Keep `.leo/` out of status without touching the tracked .gitignore.
    let exclude = git(repo, &["rev-parse", "--git-path", "info/exclude"]).map(|p| std::path::Path::new(repo).join(p.trim()))?;
    exclude_worktrees(&exclude).map_err(|e| format!("could not update .git/info/exclude: {e}"))?;
    let path = format!("{}/.leo/worktrees/{name}", repo.trim_end_matches('/'));
    let branch = format!("{prefix}{name}");
    let mut args = vec!["worktree", "add", "-b", &branch];
    args.extend(base.map(|_| "--no-track"));
    args.extend(["--", &path]);
    args.extend(base);
    git_hooked(repo, &args, ACTION_TIMEOUT, None, None, hooks)?;
    if prefix != crate::state::BRANCH_PREFIX
        && let Err(error) = record_branch(repo, &path, &branch)
    {
        let _ = remove_worktree(repo, &path);
        let _ = git(repo, &["branch", "-d", "--", &branch]);
        return Err(error);
    }
    Ok((path, branch))
}

const FETCH_LIMIT: Duration = Duration::from_secs(10);
const FETCH_SHARED: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq)]
pub(crate) enum Start {
    Main(String),
    Folder,
    Ahead(usize, String),
    Offline,
}

#[derive(Clone, Copy, PartialEq)]
enum Fetched {
    Done,
    Gone,
    Failed,
}

pub(crate) fn fresh_start(repo: &str) -> Start {
    let read = |args: &[&str]| git_timed(repo, args, READ_TIMEOUT);
    if head_commit(repo).is_none() || read(&["remote", "get-url", "origin"]).is_err() {
        return Start::Folder;
    }
    let Some(main) = base_branch(repo).or_else(|| default_branch(repo)).filter(|name| plain_name(name)) else { return Start::Folder };
    match fetch_main(repo, &main) {
        Fetched::Done => {}
        Fetched::Gone => return Start::Folder,
        Fetched::Failed => return Start::Offline,
    }
    let Ok(tip) = read(&["rev-parse", "--verify", "-q", &format!("refs/remotes/origin/{main}^{{commit}}")]) else { return Start::Folder };
    let tip = tip.trim().to_string();
    match read(&["rev-list", "--count", "HEAD", "--not", &tip]).ok().and_then(|own| own.trim().parse().ok()) {
        Some(0) => Start::Main(tip),
        Some(own) => Start::Ahead(own, main),
        None => Start::Folder,
    }
}

fn fetch_main(repo: &str, main: &str) -> Fetched {
    type Slot = Arc<Mutex<Option<(Instant, Fetched)>>>;
    static SLOTS: LazyLock<Mutex<HashMap<(String, String), Slot>>> = LazyLock::new(Default::default);
    let slot = SLOTS.lock().unwrap().entry((repo.to_string(), main.to_string())).or_default().clone();
    let mut last = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, fetched)) = *last
        && at.elapsed() < FETCH_SHARED
    {
        return fetched;
    }
    let mut command = Command::new("git");
    command
        .args(["-c", NO_HOOKS, "-c", "core.fsmonitor=false", "fetch", "--quiet", "--no-tags", "--recurse-submodules=no", "origin"])
        .arg(format!("+refs/heads/{main}:refs/remotes/origin/{main}"))
        .envs([("GIT_TERMINAL_PROMPT", "0"), ("GIT_ASKPASS", "/usr/bin/false"), ("SSH_ASKPASS_REQUIRE", "never"), ("LC_ALL", "C")]);
    let fetched = match timed(command, repo, "git fetch", FETCH_LIMIT, None) {
        Ok(_) => Fetched::Done,
        Err(why) if why.contains("couldn't find remote ref") => Fetched::Gone,
        Err(_) => Fetched::Failed,
    };
    *last = Some((Instant::now(), fetched));
    fetched
}

fn origin_main(repo: &str) -> Option<String> {
    let known = |name: &str| git_timed(repo, &["rev-parse", "--verify", "-q", &format!("refs/remotes/origin/{name}^{{commit}}")], READ_TIMEOUT).ok();
    let tip = match base_branch(repo) {
        Some(name) => known(&name),
        None => known("main").or_else(|| known("master")),
    };
    tip.map(|tip| tip.trim().to_string())
}

fn left_at(repo: &str, head: &str, deadline: Instant) -> Result<(String, String), String> {
    let base = |from: &str| git_timed(repo, &["merge-base", from, head], left(deadline)).map(|s| s.trim().to_string());
    let folder = base("HEAD")?;
    let main = origin_main(repo)
        .and_then(|tip| base(&tip).ok())
        .filter(|main| git_timed(repo, &["merge-base", "--is-ancestor", &folder, main], left(deadline)).is_ok());
    Ok((folder.clone(), main.unwrap_or(folder)))
}

/// Where leo keeps a pull request that comes from a fork, by number.
pub const FORK_BRANCH: &str = "leo/pr-";
pub const FROM_FORK: &str = "This pull request comes from a fork, so leo can't push to it";

fn has_branch(repo: &str, branch: &str) -> bool {
    git_timed(repo, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")], READ_TIMEOUT).is_ok()
}

/// `name`, or `name-spare` when a worktree or branch already took it.
pub fn free_name(repo: &str, name: &str, prefix: &str, spare: &str) -> String {
    let taken = Path::new(repo).join(".leo/worktrees").join(name).exists() || has_branch(repo, &format!("{prefix}{name}"));
    if taken { format!("{name}-{spare}") } else { name.to_string() }
}

/// The remote that reads from (`(fetch)`) or pushes to (`(push)`) the repository behind a pull request link.
pub(crate) fn remote_of(repo: &str, pull: &str, way: &str) -> Result<String, String> {
    let wanted = crate::github::repo_of(pull).ok_or("unreadable pull request link")?;
    let remotes = git_timed(repo, &["remote", "-v"], READ_TIMEOUT)?;
    let listed: Vec<_> = remotes.lines().filter_map(|l| {
        let (name, rest) = l.split_once('\t')?;
        let (url, seen) = rest.split_once(' ')?;
        (seen.split(' ').next() == Some(way)).then_some((name, url))
    }).collect();
    let found = listed.iter().find(|(_, url)| points_at(url, wanted)).or_else(|| listed.iter().find(|(_, url)| {
        let Some(own) = canonical_repo_url(url) else { return false };
        let Some((_, owner, name)) = crate::github::repo_of(&own) else { return false };
        points_at(url, (wanted.0, owner, name)) && now_named(&format!("https://{}/{owner}/{name}", wanted.0)).is_some_and(|now| crate::github::same_repo(&now, pull))
    }));
    found.map(|(name, _)| name.to_string()).ok_or_else(|| format!("No remote of this project is {}/{} on {}", wanted.1, wanted.2, wanted.0))
}

fn now_named(url: &str) -> Option<String> {
    #[cfg(test)]
    return Some(crate::github::known(url.into()));
    #[cfg(not(test))]
    crate::github::renamed(url)
}

fn points_at(url: &str, (host, owner, name): (&str, &str, &str)) -> bool {
    let (web, at) = match url.split_once("://") {
        Some(("https", rest)) => (true, rest.split_once('/')),
        Some(("ssh", rest)) => (false, rest.split_once('/')),
        Some(_) => return false,
        None => (false, url.split_once(':')),
    };
    let Some((server, path)) = at else { return false };
    let server = server.rsplit('@').next().unwrap_or_default().split(':').next().unwrap_or_default();
    // Over SSH a name without a dot is an alias from the person's own SSH config.
    let host = server.eq_ignore_ascii_case(host) || !web && (!server.contains('.') || server.eq_ignore_ascii_case(&format!("ssh.{host}")));
    let path = path.trim_matches('/');
    host && path.strip_suffix(".git").unwrap_or(path).eq_ignore_ascii_case(&format!("{owner}/{name}"))
}

fn canonical_repo_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let at = match raw.split_once("://") {
        Some(("https" | "http" | "ssh", rest)) => rest.split_once('/'),
        Some(_) => return None,
        None => raw.split_once(':'),
    }?;
    let host = at.0.rsplit('@').next()?.split(':').next()?;
    let path = at.1.trim_matches('/').strip_suffix(".git").unwrap_or(at.1.trim_matches('/'));
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some() || !github_part(host) || !github_part(owner) || !github_part(name) {
        return None;
    }
    Some(format!("https://{host}/{owner}/{name}"))
}

pub fn repo_url(cwd: &str) -> Option<String> {
    if let Ok(origin) = git_timed(cwd, &["remote", "get-url", "origin"], READ_TIMEOUT)
        && let Some(url) = canonical_repo_url(&origin)
    {
        return Some(url);
    }
    let remotes = git_timed(cwd, &["remote", "-v"], READ_TIMEOUT).ok()?;
    remotes.lines().find_map(|l| {
        let (_, rest) = l.split_once('\t')?;
        let url = rest.split(' ').next()?;
        canonical_repo_url(url)
    })
}

pub fn repo_identity(cwd: &str) -> String {
    let local = || git_timed(cwd, &["rev-parse", "--path-format=absolute", "--git-common-dir"], READ_TIMEOUT).ok();
    repo_url(cwd).map(|url| url.to_lowercase()).or_else(local).unwrap_or_else(|| cwd.to_owned())
}

pub fn repos_in(folder: &str) -> Vec<String> {
    const MOST: usize = 64;
    fn folders(dir: &Path) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.') && e.file_name() != "node_modules")
            .map(|e| e.path()).collect();
        found.sort();
        found
    }
    let is_repo = |dir: &PathBuf| dir.join(".git").is_dir();
    if Path::new(folder).join(".git").exists() {
        return vec![];
    }
    folders(Path::new(folder)).into_iter()
        .flat_map(|dir| if is_repo(&dir) { vec![dir] } else { folders(&dir).into_iter().filter(is_repo).collect() })
        .take(MOST)
        .map(|dir| dir.to_string_lossy().into_owned())
        .collect()
}

pub fn gh_repo_url(cwd: &str) -> Option<String> {
    let remotes = git_timed(cwd, &["remote", "-v"], READ_TIMEOUT).ok()?;
    let chosen = git_timed(cwd, &["config", "--get-regexp", r"^remote\..*\.gh-resolved$"], READ_TIMEOUT).unwrap_or_default();
    base_repo(&remotes, &chosen)
}

fn base_repo(remotes: &str, chosen: &str) -> Option<String> {
    let chosen = chosen.lines().find_map(|l| l.strip_prefix("remote.")?.strip_suffix(".gh-resolved base"));
    let mut named: Vec<_> = remotes.lines().filter_map(|l| {
        let (name, rest) = l.split_once('\t')?;
        Some((name, canonical_repo_url(rest.split(' ').next()?)?))
    }).collect();
    named.sort_by_key(|(name, _)| if chosen == Some(*name) { 0 } else { ["upstream", "github", "origin"].iter().position(|n| n == name).map_or(4, |at| at + 1) });
    let (_, url) = named.into_iter().next()?;
    let (host, ..) = crate::github::repo_of(&url)?;
    (host.contains("github") || host.ends_with(".ghe.com")).then_some(url)
}

/// Submodule paths in `git ls-files -s -z` output.
fn submodules(staged: &str) -> impl Iterator<Item = &str> {
    staged.split_terminator('\0').filter(|e| e.starts_with("160000 ")).filter_map(|e| Some(e.split_once('\t')?.1))
}

/// What Claude, Codex or Antigravity (or a captain) loads into a new session by itself, by name at any depth.
pub const LOADED: [&str; 16] = ["CLAUDE.md", "CLAUDE.local.md", "AGENTS.md", "AGENTS.override.md", "GEMINI.md", "CAPTAIN.md", ".claude", ".codex", ".agents", ".agent", ".gemini", ".mcp.json", ".copilot", "copilot-instructions.md", ".github/instructions", ".github/skills"];

pub fn loads_by_name(path: &Path) -> bool {
    let parts: Vec<_> = path.components().collect();
    LOADED.iter().any(|name| {
        let name: Vec<_> = Path::new(name).components().collect();
        parts.windows(name.len()).any(|at| at.iter().zip(&name).all(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str())))
    })
}

/// What a new session in the repository at `top` loads by itself: the names above, what their links lead to and what
/// instruction files import with `@path`. `tracked` lists the repository's files.
fn loaded_files<'a>(top: &Path, tracked: impl Iterator<Item = &'a str>) -> Vec<PathBuf> {
    let top = top.canonicalize().unwrap_or_else(|_| top.into());
    let mut found: Vec<PathBuf> = LOADED.iter().map(|name| top.join(name)).collect();
    let mut queue: Vec<(PathBuf, u8)> = found.iter().map(|path| (path.clone(), 0)).collect();
    for path in tracked.map(Path::new).filter(|path| loads_by_name(path)) {
        let named: PathBuf = path.components().take_while(|part| !loads_by_name(Path::new(part))).chain(path.components().find(|part| loads_by_name(Path::new(part)))).collect();
        found.push(top.join(named));
        queue.push((top.join(path), 0));
    }
    let mut seen = std::collections::HashSet::new();
    while let Some((path, hops)) = queue.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        if let Ok(real) = path.canonicalize()
            && real != path
            && real.starts_with(&top)
        {
            found.push(real.clone());
            queue.push((real.clone(), hops));
        }
        if path.is_dir() {
            if !path.ends_with("worktrees") && path.canonicalize().is_ok_and(|real| real.starts_with(&top)) {
                queue.extend(std::fs::read_dir(&path).into_iter().flatten().flatten().map(|entry| (entry.path(), hops)));
            }
            continue;
        }
        let instructions = ["CLAUDE.md", "CLAUDE.local.md", "AGENTS.md", "AGENTS.override.md", "GEMINI.md"];
        let reads_imports = hops > 0
            || path.file_name().is_some_and(|name| instructions.iter().any(|i| name.eq_ignore_ascii_case(i)))
            || path.components().any(|part| part.as_os_str() == "rules");
        if !reads_imports || hops > 4 || !path.metadata().is_ok_and(|m| m.is_file() && m.len() <= 1 << 20) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for imported in imports(&text) {
            let mut target = path.parent().unwrap_or(&top).to_path_buf();
            for part in Path::new(&imported).components() {
                match part {
                    std::path::Component::CurDir => {}
                    std::path::Component::ParentDir => drop(target.pop()),
                    part => target.push(part),
                }
            }
            if target.starts_with(&top) && !target.is_dir() {
                found.push(target.clone());
                queue.push((target, hops + 1));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// The paths after an `@` in an instruction file, without the punctuation that may end a sentence.
fn imports(text: &str) -> Vec<String> {
    let joined = text.replace("\\ ", "\0");
    let words = joined.split_whitespace().filter_map(|word| word.strip_prefix('@'));
    words
        .map(|word| {
            let word = word.split('#').next().unwrap_or_default().replace('\0', " ");
            word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\'', '*', '_', '`']).to_string()
        })
        .filter(|path| !path.is_empty() && !path.starts_with('~'))
        .collect()
}

/// `loaded_files` for the repository `cwd` is in.
pub fn loaded_in(cwd: &str) -> Vec<PathBuf> {
    let Ok(top) = git_timed(cwd, &["rev-parse", "--show-toplevel"], READ_TIMEOUT) else { return vec![] };
    let top = top.trim_end_matches('\n');
    let tracked = git_timed(top, &["ls-files", "-z"], READ_TIMEOUT).unwrap_or_default();
    loaded_files(Path::new(top), tracked.split_terminator('\0'))
}

/// What a fix may read but not change: the Git folders and links, through a rewritten one of which leo's own reads
/// would run what it names, and whatever the next session would load as its instructions.
pub fn guarded(cwd: &str) -> Vec<PathBuf> {
    let folder = Path::new(cwd).canonicalize().unwrap_or_else(|_| cwd.into());
    let mut paths: Vec<PathBuf> = [crate::state::git_entry(&folder), crate::state::git_common_dir(&folder), Some(folder.join(".git"))].into_iter().flatten().collect();
    if let Ok(top) = git_timed(cwd, &["rev-parse", "--show-toplevel"], READ_TIMEOUT)
        && let top = top.trim_end_matches('\n')
    {
        if let Ok(staged) = git_timed(top, &["ls-files", "-s", "-z"], READ_TIMEOUT) {
            paths.extend(submodules(&staged).map(|path| Path::new(top).join(path).join(".git")));
        }
        if let Ok(worktrees) = std::fs::read_dir(Path::new(top).join(".leo/worktrees")) {
            paths.extend(worktrees.flatten().map(|e| e.path().join(".git")));
        }
    }
    paths = paths.into_iter().map(|p| p.canonicalize().unwrap_or(p)).collect();
    // Not resolved: a link has to stay as it is, as well as what it leads to.
    paths.extend(loaded_in(cwd));
    paths.extend(LOADED.iter().map(|name| folder.join(name)));
    paths.sort();
    paths.dedup();
    paths
}

/// The local files leo copied into a worktree, and where it copied them from: a fix has no business reading either.
pub fn copied_files(repo: &str, worktree: &str) -> Vec<PathBuf> {
    let Ok(record) = worktree_git_dir(repo, worktree).map(|dir| std::fs::read_to_string(dir.join(COPIED)).unwrap_or_default()) else { return vec![] };
    let Ok(top) = git_timed(repo, &["rev-parse", "--show-toplevel"], READ_TIMEOUT) else { return vec![] };
    let (top, worktree) = (PathBuf::from(top.trim_end_matches('\n')), Path::new(worktree));
    let worktree = worktree.canonicalize().unwrap_or_else(|_| worktree.to_path_buf());
    record.split_terminator('\0').filter_map(|line| line.splitn(3, ' ').nth(2)).flat_map(|path| [worktree.join(path), top.join(path)]).collect()
}

/// A fix's folder, read from the project's own Git folder: what the folder's `.git` says does not count.
struct FixFolder {
    top: String,
    common: PathBuf,
    git_dir: PathBuf,
    head: String,
}

fn fix_folder(repo: &str, dir: &str, pr: &Pr) -> Result<FixFolder, String> {
    if pr.fork {
        return Err(format!("#{} comes from a fork", pr.number));
    }
    if pr.state != "OPEN" || pr.branch == pr.base {
        return Err(format!("#{} changed on GitHub meanwhile", pr.number));
    }
    let real = |path: &str| Path::new(path).canonicalize().map_err(|e| format!("{path}: {e}"));
    let own = git_timed(repo, &["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-common-dir", "--absolute-git-dir"], READ_TIMEOUT)?;
    let [top, common, git_dir] = own.lines().collect::<Vec<_>>()[..] else { return Err("this project is not a Git repository".into()) };
    let (top, git_dir) = if real(dir)? == real(repo)? { (top.to_string(), git_dir.into()) } else { (dir.to_string(), worktree_git_dir(repo, dir)?) };
    let read = |args: &[&str]| git_timed_at(&top, args, READ_TIMEOUT, Some(&git_dir), None);
    if read(&["symbolic-ref", "--short", "HEAD"]).is_ok_and(|branch| branch.trim_end() != pr.branch) {
        return Err(format!("this folder is no longer on {}", pr.branch));
    }
    let head = read(&["rev-parse", "--verify", "HEAD^{commit}"])?.trim().to_string();
    if read(&["ls-files", "-v"])?.lines().any(|line| !line.starts_with("H ")) {
        return Err("this folder has files hidden from git status".into());
    }
    // Such a filter can name a program in the folder, which the agent may have changed.
    let mut filters = Command::new("git");
    personal_filters(&mut filters, repo, Some(&git_dir), READ_TIMEOUT)?;
    if filters.get_args().next().is_some() {
        return Err("this repository's own Git settings run a filter on its files".into());
    }
    Ok(FixFolder { common: common.into(), git_dir, head, top })
}

/// Leo commits everything in the folder when a fix ends, so it has to begin at the pull request's commit with nothing else in it.
pub fn check_fix(repo: &str, dir: &str, pr: &Pr) -> Result<(), String> {
    let folder = fix_folder(repo, dir, pr)?;
    if folder.head != pr.head {
        return Err(format!("this folder is not at the newest commit of #{}. Pull or push first", pr.number));
    }
    let args = ["status", "--porcelain", "--untracked-files=all", "--ignore-submodules=all"];
    if !git_timed_at(&folder.top, &args, READ_TIMEOUT, Some(&folder.git_dir), None)?.is_empty() {
        return Err("this folder has changes that are not committed. Commit or discard them first".into());
    }
    Ok(())
}

/// Commit what a fix left in `dir` on top of `from`, the pull request's commit when the fix began, and give the commit
/// and the files it changes; `None` when nothing changed.
/// Runs nothing the agent could have written: no hooks, file monitors, submodules or filters of the repository.
/// Never a change to `.github`, which would run with the repository's own secrets, to agent settings and instructions,
/// which run programs or steer agents on the machines that open them, or to `.gitignore`, which keeps local secrets out
/// of this commit.
pub fn commit_fix(repo: &str, dir: &str, pr: &Pr, from: &str) -> Result<Option<(String, Vec<String>)>, String> {
    if from.is_empty() || pr.head != from {
        return Err(format!("#{} changed on GitHub meanwhile", pr.number));
    }
    let FixFolder { top, common, git_dir, head } = fix_folder(repo, dir, pr)?;
    if head != from {
        return Err("something else was committed here while it ran".into());
    }
    let temp = TempIndex::new()?;
    let index = temp.file();
    let run = |args: &[&str]| {
        let args = [&["--no-replace-objects"], args].concat();
        git_timed_at(&top, &args, ACTION_TIMEOUT, Some(&common), Some(&index))
    };
    run(&["read-tree", from])?;
    let staged = run(&["ls-files", "-s", "-z"])?;
    let inner: Vec<&str> = submodules(&staged).collect();
    if !inner.is_empty() {
        // Otherwise git looks inside each one and runs what its settings name.
        run(&[&["update-index", "--skip-worktree", "--"], &inner[..]].concat())?;
    }
    if run(&["ls-files", "--others", "--exclude-standard", "-z"])?.split_terminator('\0').any(|path| path.ends_with('/')) {
        return Err("it holds another repository".into());
    }
    run(&["add", "-A"])?;
    let tree = run(&["write-tree"])?;
    let changed = run(&["diff-tree", "-r", "-z", "--name-only", "--no-renames", from, tree.trim()])?;
    if changed.is_empty() {
        return Ok(None);
    }
    let loaded = loaded_files(Path::new(&top), staged.split_terminator('\0').filter_map(|entry| Some(entry.split_once('\t')?.1)));
    let real = Path::new(&top).canonicalize().unwrap_or_else(|_| top.clone().into());
    let leaves = |path: &str| {
        let part = |own: &str| path.split('/').any(|part| part.eq_ignore_ascii_case(own));
        part(".github") || part(".gitignore") || loads_by_name(Path::new(path)) || loaded.iter().any(|l| real.join(path).starts_with(l))
    };
    if changed.split_terminator('\0').any(leaves) {
        return Err("it changes .github, agent settings or instructions, or .gitignore, which leo leaves to you".into());
    }
    let patch = run(&["diff-tree", "-r", "-p", "-U0", "--text", "--no-renames", from, tree.trim()])?;
    if patch.lines().filter_map(|line| line.strip_prefix('+')).any(crate::memory::looks_secret) {
        return Err("it adds what looks like a secret or private key".into());
    }
    let made = run(&["commit-tree", tree.trim(), "-p", from, "-m", "Address failed checks and review comments"])?.trim().to_string();
    run(&["update-ref", &format!("refs/heads/{}", pr.branch), &made, from])?;
    git_timed_at(&top, &["read-tree", &made], ACTION_TIMEOUT, Some(&git_dir), None)?;
    Ok(Some((made, changed.split_terminator('\0').map(str::to_string).collect())))
}

pub fn push_fix(repo: &str, pr: &Pr, made: &str) -> Result<(), String> {
    if pr.fork || pr.state != "OPEN" || pr.branch.is_empty() || pr.branch == pr.base {
        return Err(format!("#{} changed on GitHub meanwhile", pr.number));
    }
    if made.len() < 40 || !made.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("leo lost track of the fix's commit".into());
    }
    git_timed(repo, &["merge-base", "--is-ancestor", &pr.head, made], READ_TIMEOUT).map_err(|_| "the fix is no longer on top of this pull request".to_string())?;
    let remote = remote_of(repo, &pr.url, "(push)")?;
    let mut command = Command::new("git");
    unhook(&mut command, repo)?;
    command.env("GIT_TERMINAL_PROMPT", "0").args(["-c", "core.fsmonitor=false", "push", "--recurse-submodules=no", &remote, &format!("{made}:refs/heads/{}", pr.branch)]);
    timed(command, repo, "git push", ACTION_TIMEOUT, None).map(drop)
}

pub fn holds(repo: &str, refs: &str, commit: &str) -> Result<bool, String> {
    git_timed(repo, &["for-each-ref", "--count=1", "--contains", commit, refs], READ_TIMEOUT).map(|found| !found.trim().is_empty())
}

pub fn fix_patch(repo: &str, from: &str, made: &str) -> Result<String, String> {
    if [from, made].iter().any(|id| id.len() < 7 || !id.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err("leo lost track of the fix's commit".into());
    }
    git_timed(repo, &["diff-tree", "-r", "-p", "--no-color", "--no-renames", from, made], READ_TIMEOUT)
}

pub fn catch_up(repo: &str, dir: &str, pr: &Pr) -> Result<(), String> {
    let folder = fix_folder(repo, dir, pr)?;
    if folder.head == pr.head {
        return Ok(());
    }
    let read = |args: &[&str]| git_timed_at(&folder.top, args, ACTION_TIMEOUT, Some(&folder.git_dir), None);
    if !read(&["status", "--porcelain", "--untracked-files=all", "--ignore-submodules=all"])?.is_empty() {
        return Err("this folder has changes that are not committed".into());
    }
    let remote = remote_of(repo, &pr.url, "(fetch)")?;
    git_timed(repo, &["fetch", "--recurse-submodules=no", &remote, &format!("refs/heads/{}", pr.branch)], ACTION_TIMEOUT)?;
    read(&["merge", "--ff-only", "--no-overwrite-ignore", &pr.head]).map(drop)
}

/// A project can keep its hooks in a tracked folder, and then a pull request brings its own.
const NO_HOOKS: &str = "core.hooksPath=/dev/null";

/// A worktree on pull request `from`'s own branch; a branch that is already here keeps its commits.
pub fn add_pull_worktree(repo: &str, name: &str, from: &crate::state::BranchFrom) -> Result<(String, String), String> {
    let (branch, number) = (from.name.as_str(), from.pull.ok_or("not a pull request")?);
    git_timed(repo, &["check-ref-format", "--branch", branch], READ_TIMEOUT).map_err(|_| format!("{branch:?} is not a usable branch name"))?;
    if from.fork && branch != format!("{FORK_BRANCH}{number}") {
        return Err(format!("A pull request from a fork opens only as {FORK_BRANCH}{number}"));
    }
    let remote = &remote_of(repo, &from.url, "(fetch)")?;
    let here = has_branch(repo, branch);
    let head = format!("refs/pull/{number}/head");
    if from.fork {
        let fetched = git(repo, &["fetch", "--recurse-submodules=no", remote, &format!("{head}:refs/heads/{branch}")]);
        if !here {
            fetched?;
        }
        // The same settings `gh pr checkout` writes, so gh finds the pull request from this branch.
        git(repo, &["config", &format!("branch.{branch}.remote"), remote])?;
        git(repo, &["config", &format!("branch.{branch}.merge"), &head])?;
    } else {
        fetch_branch(repo, remote, branch)?;
    }
    let exclude = git(repo, &["rev-parse", "--git-path", "info/exclude"]).map(|p| Path::new(repo).join(p.trim()))?;
    exclude_worktrees(&exclude).map_err(|e| format!("could not update .git/info/exclude: {e}"))?;
    let path = format!("{}/.leo/worktrees/{name}", repo.trim_end_matches('/'));
    let upstream = format!("{remote}/{branch}");
    if here || from.fork {
        git_unhooked(repo, &["worktree", "add", "--", &path, branch])?;
        if !from.fork {
            // Commits made here and not pushed yet stay; the agent sees both sides.
            let _ = git(&path, &["merge", "--ff-only", &upstream]);
        }
    } else {
        git_unhooked(repo, &["worktree", "add", "--track", "-b", branch, "--", &path, &upstream])?;
    }
    if let Err(error) = record_branch(repo, &path, branch) {
        let _ = remove_worktree(repo, &path);
        return Err(error);
    }
    Ok((path, branch.to_string()))
}

fn fetch_branch(repo: &str, remote: &str, branch: &str) -> Result<String, String> {
    let kept = format!("refs/remotes/{remote}/{branch}");
    git(repo, &["fetch", "--recurse-submodules=no", remote, &format!("+refs/heads/{branch}:{kept}")])?;
    Ok(kept)
}

pub fn plain_name(branch: &str) -> bool {
    !branch.is_empty() && !branch.starts_with('-') && branch.chars().all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c))
}

pub fn fetch_base(repo: &str, pr: &Pr) -> Result<String, String> {
    let base = &pr.base;
    let usable = plain_name(base) && git_timed(repo, &["check-ref-format", "--branch", base], READ_TIMEOUT).is_ok();
    if !usable {
        return Err(format!("{base:?} is not a usable branch name"));
    }
    fetch_branch(repo, &remote_of(repo, &pr.url, "(fetch)")?, base)
}

const BRANCH: &str = "leo-branch";

fn record_branch(repo: &str, path: &str, branch: &str) -> Result<(), String> {
    std::fs::write(worktree_git_dir(repo, path)?.join(BRANCH), branch).map_err(|e| format!("could not record the branch: {e}"))
}

/// Holds, inside a worktree's Git folder, the setup command it was last set up with.
pub(crate) const SET_UP: &str = "leo-setup";
const MAY_CLEAN_UP: &str = "leo-clean-up";
const GUARDED: &str = "leo-guarded";
/// Lists, inside a worktree's Git folder, the local files leo copied into it.
const COPIED: &str = "leo-copied";

/// Where the project folder sits inside one of its worktrees: a project can be a subfolder of its repository.
pub(crate) fn in_worktree(repo: &str, worktree: &Path) -> Result<PathBuf, String> {
    let prefix = git(repo, &["rev-parse", "--show-prefix"])?;
    let root = worktree.canonicalize().map_err(|e| format!("worktree path: {e}"))?;
    let folder = root.join(prefix.trim_end_matches(['\n', '/'])).canonicalize().map_err(|e| format!("project folder: {e}"))?;
    if !folder.starts_with(&root) || !folder.is_dir() || folder.to_str().is_none() {
        return Err("The project folder must be inside the worktree".into());
    }
    Ok(folder)
}

/// Size and modification time, so a copy leo made can be told from one edited since.
fn stamp(file: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(file).ok()?;
    let at = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{} {}", meta.len(), at.as_nanos()))
}

/// Whether every ignored file in the worktree is an untouched copy leo made, so nothing is lost by removing it.
fn only_copies(git_dir: &Path, worktree: &Path, ignored: &str) -> bool {
    let copies = std::fs::read_to_string(git_dir.join(COPIED)).unwrap_or_default();
    ignored.split_terminator('\0').all(|path| {
        stamp(&worktree.join(path)).is_some_and(|now| {
            copies.split_terminator('\0').any(|line| line.strip_suffix(path).and_then(|l| l.strip_suffix(' ')) == Some(now.as_str()))
        })
    })
}

/// Copy the local files a fresh worktree lacks: ignored `.env` files, or the ignored files `.worktreeinclude` lists.
pub(crate) fn copy_ignored(repo: &str, worktree: &str) -> Result<(), String> {
    let list = |cwd: &Path, args: &[&str]| -> Result<Vec<String>, String> {
        let cwd = cwd.to_str().ok_or("folder name is not UTF-8")?;
        let out = git_timed(cwd, &[&["ls-files", "--others", "-z"][..], args].concat(), READ_TIMEOUT)?;
        Ok(out.split_terminator('\0').map(str::to_string).collect())
    };
    let source = Path::new(repo);
    let ignored = list(source, &["--ignored", "--exclude-standard", "--directory"])?;
    let wanted: Vec<String> = if source.join(".worktreeinclude").is_file() {
        list(source, &["--ignored", "--exclude-per-directory=.worktreeinclude"])?
            .into_iter()
            .filter(|path| ignored.iter().any(|i| path == i || (i.ends_with('/') && path.starts_with(i.as_str()))))
            .collect()
    } else {
        ignored.into_iter().filter(|path| path.rsplit('/').next().is_some_and(|name| name == ".env" || name.starts_with(".env."))).collect()
    };
    let root = Path::new(worktree).canonicalize().map_err(|e| format!("worktree path: {e}"))?;
    let target = in_worktree(repo, &root)?;
    let (mut copied, mut failed) = (Vec::new(), None);
    for path in wanted.iter().filter(|path| !path.starts_with(".leo/")) {
        let (from, to) = (source.join(path), target.join(path));
        // A symlinked folder in the worktree must not lead the copy outside it.
        let inside = to.ancestors().skip(1).find(|a| a.symlink_metadata().is_ok())
            .is_some_and(|a| a.canonicalize().is_ok_and(|a| a.starts_with(&root)));
        if !inside || !from.is_file() || to.symlink_metadata().is_ok() {
            continue;
        }
        match to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::copy(&from, &to)) {
            Ok(_) => copied.push(path.clone()),
            Err(e) => failed = Some(format!("{path}: {e}")),
        }
    }
    if !copied.is_empty() {
        // The worktree's own commit may not ignore a file the project folder does; Git must never pick one up.
        let seen = list(&target, &["--exclude-standard"]).unwrap_or_else(|_| copied.clone());
        let (exposed, kept): (Vec<_>, Vec<_>) = copied.into_iter().partition(|path| seen.contains(path));
        for path in &exposed {
            let _ = std::fs::remove_file(target.join(path));
        }
        if !exposed.is_empty() {
            failed = Some(format!("{}: the last commit does not ignore it. Commit your .gitignore", exposed.join(", ")));
        }
        let record = worktree_git_dir(repo, worktree)?.join(COPIED);
        let mut copies = std::fs::read_to_string(&record).unwrap_or_default();
        for path in &kept {
            let file = target.join(path);
            if let (Some(now), Some(relative)) = (stamp(&file), file.strip_prefix(&root).ok().and_then(Path::to_str)) {
                copies.push_str(&format!("{now} {relative}\0"));
            }
        }
        std::fs::write(record, copies).map_err(|e| format!("could not record the copies: {e}"))?;
    }
    failed.map_or(Ok(()), Err)
}

pub fn remove_worktree(repo: &str, path: &str) -> Result<(), String> {
    git(repo, &["worktree", "remove", "--force", "--", path]).map(drop)
}

pub(crate) fn managed_worktree(repo: &str, path: &str) -> Option<String> {
    let branch = managed_branch(repo, path)?;
    if !std::fs::symlink_metadata(path).ok()?.is_dir() {
        return None;
    }
    let recorded = worktree_git_dir(repo, path).ok().and_then(|dir| std::fs::read_to_string(dir.join(BRANCH)).ok());
    Some(recorded.filter(|name| !name.trim().is_empty()).unwrap_or(branch))
}

fn managed_branch(repo: &str, path: &str) -> Option<String> {
    let path = Path::new(path);
    let root = Path::new(repo).join(".leo/worktrees");
    let name = path.file_name()?.to_str()?;
    (path.parent() == Some(root.as_path())
        && [root.parent()?, root.as_path()].into_iter().all(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())))
        .then(|| format!("leo/{name}"))
}

fn guard_mark(repo: &str, path: &str) -> Result<PathBuf, String> {
    let common = git_timed(repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"], READ_TIMEOUT)?;
    let name = Path::new(path).file_name().ok_or("worktree path")?;
    Ok(Path::new(common.trim_end_matches('\n')).join(GUARDED).join(name))
}

pub(crate) fn never_clean_up(repo: &str, path: &str) {
    if let Ok(mark) = guard_mark(repo, path) {
        let _ = mark.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(mark, "");
    }
    if let Ok(dir) = worktree_git_dir(repo, path) {
        let _ = std::fs::remove_file(dir.join(MAY_CLEAN_UP));
    }
}

pub(crate) fn allow_clean_up(repo: &str, path: &str) {
    if let (Ok(mark), Ok(dir)) = (guard_mark(repo, path), worktree_git_dir(repo, path))
        && !mark.exists()
    {
        let _ = std::fs::write(dir.join(MAY_CLEAN_UP), "");
    }
}

pub(crate) fn may_clean_up(repo: &str, path: &str) -> bool {
    managed_worktree(repo, path).is_some_and(|branch| !branch.starts_with(FORK_BRANCH))
        && guard_mark(repo, path).is_ok_and(|mark| !mark.exists())
        && worktree_git_dir(repo, path).is_ok_and(|dir| dir.join(MAY_CLEAN_UP).exists())
}

pub(crate) fn untouched_since(repo: &str, path: &str, head: &str) -> bool {
    let Ok(dir) = worktree_git_dir(repo, path) else { return false };
    let read = |args: &[&str]| git_timed_at(path, args, READ_TIMEOUT, Some(&dir), None);
    read(&["rev-parse", "HEAD"]).is_ok_and(|now| now.trim_end() == head) && read(&["status", "--porcelain", "--untracked-files=all"]).is_ok_and(|out| out.is_empty())
}

pub(crate) fn clean_worktree_head(repo: &str, path: &str) -> Option<String> {
    finished_head(repo, path, None, false)
}

const UNDER_WAY: [&str; 7] = ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_LOG", "rebase-merge", "rebase-apply", "sequencer"];

pub(crate) fn finished_head(repo: &str, path: &str, merged: Option<&str>, builds_go: bool) -> Option<String> {
    let branch = managed_worktree(repo, path)?;
    let dir = worktree_git_dir(repo, path).ok()?;
    let read = |args: &[&str]| git_timed_at(path, args, READ_TIMEOUT, Some(&dir), None).ok();
    let head = read(&["rev-parse", "HEAD"])?.trim_end().to_owned();
    let (dirty, ahead) = worktree_counts(repo, path).ok()?;
    let ignored: String = read(&["ls-files", "--others", "--ignored", "--exclude-standard", "-z"])?
        .split_inclusive('\0')
        .filter(|path| !builds_go || !["target/", "node_modules/"].iter().any(|folder| path.starts_with(folder)))
        .collect();
    if read(&["symbolic-ref", "--short", "HEAD"])?.trim_end() != branch
        || UNDER_WAY.iter().any(|name| dir.join(name).exists())
        || dirty > 0
        || ahead > 0 && merged != Some(head.as_str())
        || !only_copies(&dir, Path::new(path), &ignored)
        || read(&["ls-files", "-v"])?.lines().any(|line| !line.starts_with("H "))
    {
        return None;
    }
    Some(head)
}

pub(crate) fn remove_clean_worktree(repo: &str, path: &str, head: &str) -> Result<(), String> {
    remove_finished_worktree(repo, path, head, None)
}

pub(crate) fn remove_finished_worktree(repo: &str, path: &str, head: &str, merged: Option<&str>) -> Result<(), String> {
    let branch = managed_worktree(repo, path).ok_or("Not a leo worktree")?;
    if finished_head(repo, path, merged, false).as_deref() != Some(head) {
        return Err("Worktree changed during cleanup".into());
    }
    git(repo, &["worktree", "remove", "--", path])?;
    let kept_by = |base: &str| git_timed(repo, &["merge-base", "--is-ancestor", head, base], READ_TIMEOUT).is_ok();
    if kept_by("HEAD") || origin_main(repo).is_some_and(|main| kept_by(&main)) {
        delete_finished_branch(repo, &branch, head);
    }
    Ok(())
}

fn delete_finished_branch(repo: &str, branch: &str, head: &str) {
    let Ok(common) = git(repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"]) else { return };
    let common = Path::new(common.trim_end_matches('\n'));
    let busy = |dir: &Path| ["rebase-merge", "rebase-apply", "BISECT_LOG"].iter().any(|name| !matches!(dir.join(name).try_exists(), Ok(false)));
    if busy(common) {
        return;
    }
    match std::fs::read_dir(common.join("worktrees")) {
        Ok(mut dirs) => {
            if !dirs.all(|dir| dir.is_ok_and(|dir| !busy(&dir.path()))) {
                return;
            }
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return,
        _ => {}
    }
    let reference = format!("refs/heads/{branch}");
    let usage = git(repo, &["for-each-ref", "--format=%(worktreepath)%(symref)", &reference]);
    if usage.as_deref() == Ok("\n") && git(repo, &["update-ref", "--no-deref", "-d", &reference, head]).is_ok() {
        let _ = git(repo, &["config", "--local", "--remove-section", &format!("branch.{branch}")]);
    }
}

pub(crate) fn restore_worktree(repo: &str, path: &str, head: &str, branch: &str) -> Result<(), String> {
    let default = managed_branch(repo, path).ok_or("Invalid worktree path")?;
    if head.len() < 40 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid worktree commit".into());
    }
    let reference = format!("refs/heads/{branch}");
    if let Ok(oid) = git(repo, &["rev-parse", "--verify", &reference]) {
        if oid.trim_end() != head {
            return Err(format!("{branch} changed since its worktree was cleaned up"));
        }
        let add = ["worktree", "add", "--", path, branch];
        git_hooked(repo, &add, ACTION_TIMEOUT, None, None, !branch.starts_with(FORK_BRANCH))?;
    } else if branch.starts_with(FORK_BRANCH) {
        git_unhooked(repo, &["worktree", "add", "-b", branch, "--", path, head])?;
    } else {
        git(repo, &["worktree", "add", "-b", branch, "--", path, head])?;
    }
    if branch == default { Ok(()) } else { record_branch(repo, path, branch) }
}

pub(crate) fn remove_undo_refs(repo: &str, thread: &str) -> Result<(), String> {
    let prefixes = [format!("refs/leo/undo/{thread}"), format!("refs/leo/undo/bring-{thread}"), format!("refs/leo/undo/resolve-{thread}"), brought_ref(thread)];
    let mut args = vec!["for-each-ref", "--format=%(refname)"];
    args.extend(prefixes.iter().map(String::as_str));
    let refs = git(repo, &args)?;
    for reference in refs.lines() {
        git(repo, &["update-ref", "-d", reference])?;
    }
    Ok(())
}

pub(crate) fn clear_build_files(repo: &str, path: &str) {
    if managed_worktree(repo, path).is_none() {
        return;
    }
    let Ok(dir) = worktree_git_dir(repo, path) else { return };
    if dir.join("locked").exists() {
        return;
    }
    for name in ["target", "node_modules"] {
        let folder = Path::new(path).join(name);
        let read = |args: &[&str]| git_timed_at(path, args, READ_TIMEOUT, Some(&dir), None);
        if std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir())
            && read(&["check-ignore", "--", &format!("{name}/")]).is_ok()
            && contains_git_dir(&folder).is_ok_and(|found| !found)
            && read(&["ls-files", "--cached", "--others", "--exclude-standard", "--", name]).is_ok_and(|out| out.is_empty())
            && std::fs::remove_dir_all(folder).is_ok()
        {
            // Setup may have installed what was just removed, so the next turn runs it again.
            let _ = std::fs::remove_file(dir.join(SET_UP));
        }
    }
}

fn contains_git_dir(folder: &Path) -> std::io::Result<bool> {
    let mut dirs = vec![folder.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_name() == ".git" {
                return Ok(true);
            }
            if entry.file_type()?.is_dir() {
                dirs.push(entry.path());
            }
        }
    }
    Ok(false)
}

pub(crate) fn worktree_git_dir(repo: &str, path: &str) -> Result<PathBuf, String> {
    let common = git_timed(repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"], READ_TIMEOUT)?;
    let records = Path::new(common.trim_end_matches('\n')).join("worktrees");
    let path = Path::new(path).canonicalize().map_err(|e| format!("worktree path: {e}"))?;
    let entries = std::fs::read_dir(records).map_err(|e| format!("worktree records: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("worktree record: {e}"))?;
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let git_dir = entry.path();
        if let Ok(marker) = std::fs::read_to_string(git_dir.join("gitdir")) {
            let marker = Path::new(marker.trim_end_matches('\n'));
            let parent = if marker.is_absolute() { marker.to_path_buf() } else { git_dir.join(marker) };
            if marker.file_name().is_some_and(|name| name == ".git")
                && parent.parent().is_some_and(|parent| parent.canonicalize().is_ok_and(|registered| registered == path))
            {
                return Ok(git_dir);
            }
        }
    }
    Err(format!("no Git worktree registered at {}", path.display()))
}

pub(crate) fn has_commits(path: &str) -> bool {
    Path::new(path).ancestors().map(|dir| dir.join(".git")).find(|git| git.exists())
        .is_some_and(|git| git.is_file() || ["logs/HEAD", "packed-refs", "reftable"].iter().any(|made| git.join(made).exists()))
}

/// (uncommitted paths incl. untracked, commits not reachable from the repo's HEAD or origin's main branch) in a worktree.
pub fn worktree_counts(repo: &str, path: &str) -> Result<(usize, usize), String> {
    let git_dir = worktree_git_dir(repo, path)?;
    let dirty = git_timed_at(path, &["status", "--porcelain", "--untracked-files=all"], READ_TIMEOUT, Some(&git_dir), None)?.lines().count();
    let base = git_timed(repo, &["rev-parse", "HEAD"], READ_TIMEOUT)?;
    let landed: Vec<String> = std::iter::once(base.trim().to_string()).chain(origin_main(repo)).collect();
    let mut args = vec!["rev-list", "--count", "HEAD", "--not"];
    args.extend(landed.iter().map(String::as_str));
    let ahead = git_timed_at(path, &args, READ_TIMEOUT, Some(&git_dir), None)?;
    let ahead = ahead.trim().parse().map_err(|_| format!("unreadable commit count {ahead:?}"))?;
    Ok((dirty, if ahead > 0 && landed.iter().any(|base| landed_as_copy(path, &git_dir, base)) { 0 } else { ahead }))
}

fn landed_as_copy(path: &str, git_dir: &Path, base: &str) -> bool {
    let read = |args: &[&str]| git_timed_at(path, args, READ_TIMEOUT, Some(git_dir), None).ok();
    let changed = |from: &str| {
        let list = read(&["diff-tree", "-r", "-z", "--name-only", "--no-renames", from, "HEAD"])?;
        Some(list.split_terminator('\0').map(str::to_string).collect::<std::collections::HashSet<_>>())
    };
    let own = read(&["merge-base", base, "HEAD"]).and_then(|fork| changed(fork.trim()));
    own.zip(changed(base)).is_some_and(|(own, differs)| !own.is_empty() && own.is_disjoint(&differs))
}

/// (dirty, ahead) of a worktree; callers treat an error as dirty so nothing unlanded is deleted.
pub fn worktree_state(repo: &str, path: &str) -> Result<(bool, usize), String> {
    worktree_counts(repo, path).map(|(dirty, ahead)| (dirty > 0, ahead))
}

/// The branch pull requests go into, when the clone knows it.
pub fn base_branch(cwd: &str) -> Option<String> {
    let base = git_timed(cwd, &["rev-parse", "--abbrev-ref", "origin/HEAD"], READ_TIMEOUT).ok()?;
    base.trim().strip_prefix("origin/").filter(|b| !b.is_empty() && *b != "HEAD").map(str::to_string)
}

/// Commit messages and diff of this branch since it left the default branch.
pub fn branch_work(cwd: &str) -> Result<(String, String), String> {
    let range = format!("{}..HEAD", merge_base(cwd)?);
    let log = git_timed(cwd, &["log", "-n", "50", "--no-color", "--format=- %s%n%b", &range], READ_TIMEOUT)?;
    if log.trim().is_empty() {
        return Err("This branch has no commits of its own yet".into());
    }
    let diff = git_timed(cwd, &["diff", "--no-color", "--no-renames", &range, "--", "."], READ_TIMEOUT)?;
    Ok((log.chars().take(8000).collect(), crate::draft::diff_text(parse_diff(&diff).iter())))
}

pub fn create_pr(cwd: &str, title: &str, body: &str, base: Option<&str>, hooks: bool) -> Result<String, String> {
    if base.is_some() && current_branch(cwd).as_deref() == base {
        return Err(format!("This folder is on {}. A pull request needs its own branch.", base.unwrap_or_default()));
    }
    push_head(cwd, hooks)?;
    open_pr(cwd, title, body, base, false)
}

pub fn open_pr(cwd: &str, title: &str, body: &str, base: Option<&str>, draft: bool) -> Result<String, String> {
    let mut args = vec!["pr".to_string(), "create".into(), format!("--title={title}"), format!("--body={body}")];
    args.extend(base.map(|b| format!("--base={b}")));
    args.extend(draft.then(|| "--draft".to_string()));
    gh(cwd, &args.iter().map(String::as_str).collect::<Vec<_>>(), ACTION_TIMEOUT)
}

pub fn pull_url(said: &str) -> Option<&str> {
    said.lines().map(str::trim).rfind(|line| line.starts_with("https://") && line.contains("/pull/"))
}

pub fn dirty(cwd: &str) -> bool {
    git_timed(cwd, &["status", "--porcelain"], READ_TIMEOUT).is_ok_and(|out| !out.trim().is_empty())
}

pub fn default_branch(cwd: &str) -> Option<String> {
    if let Ok(sym) = git_timed(cwd, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"], READ_TIMEOUT) {
        let name = sym.trim();
        let branch = name.strip_prefix("origin/").unwrap_or(name);
        if !branch.is_empty() {
            return Some(branch.to_string());
        }
    }
    let known = |place: &str| ["main", "master"].into_iter().find(|b| git_timed(cwd, &["rev-parse", "--verify", "-q", &format!("{place}/{b}")], READ_TIMEOUT).is_ok());
    known("refs/remotes/origin").or_else(|| known("refs/heads")).map(str::to_string)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub branch: String,
    pub base: Option<String>,
    pub remote: bool,
    pub github: bool,
    pub borrowed: bool,
    pub unpushed: usize,
    pub tip: String,
    pub own: usize,
    pub dirty: bool,
}

pub fn place(cwd: &str) -> Place {
    let count = |range: &[&str]| {
        let args: Vec<&str> = ["rev-list", "--count", "HEAD"].into_iter().chain(range.iter().copied()).collect();
        git_timed(cwd, &args, READ_TIMEOUT).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0)
    };
    let branch = current_branch(cwd).unwrap_or_default();
    let set = |key: &str| git_timed(cwd, &["config", "--get", &format!("branch.{branch}.{key}")], READ_TIMEOUT).unwrap_or_default().trim().to_string();
    let (from, merge) = (set("remote"), set("merge"));
    Place {
        borrowed: merge.starts_with("refs/pull/") || from.contains([':', '/']) || !matches!(from.as_str(), "" | "origin" | ".") && merge == format!("refs/heads/{branch}"),
        branch,
        base: default_branch(cwd),
        remote: git_timed(cwd, &["remote", "get-url", "origin"], READ_TIMEOUT).is_ok(),
        github: false,
        unpushed: count(&["--not", "--remotes=origin"]),
        tip: head_commit(cwd).unwrap_or_default(),
        own: merge_base(cwd).map_or(0, |base| count(&["--not", &base])),
        dirty: is_dirty(cwd),
    }
}

pub fn last_subject(cwd: &str) -> Option<String> {
    let subject = git_timed(cwd, &["log", "-1", "--format=%s"], READ_TIMEOUT).ok()?;
    Some(subject.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn head_commit(cwd: &str) -> Option<String> {
    git_timed(cwd, &["rev-parse", "--verify", "-q", "HEAD"], READ_TIMEOUT)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn is_dirty(cwd: &str) -> bool {
    git_timed(cwd, &["status", "--porcelain=v1", "--untracked-files=all"], READ_TIMEOUT)
        .is_ok_and(|out| !out.trim().is_empty())
}

pub fn create_pr_with(cwd: &str, title: &str, body: &str, hooks: bool) -> Result<String, String> {
    if let (Some(branch), Some(default)) = (current_branch(cwd), default_branch(cwd))
        && branch == default
    {
        return Err(format!("Cannot create a pull request from the default branch ({branch})."));
    }
    push_head(cwd, hooks)?;
    let mut command = Command::new("gh");
    command.args(["pr", "create"]);
    if title.is_empty() {
        command.arg("--fill");
    } else {
        command.arg(format!("--title={title}")).arg(format!("--body={body}"));
    }
    command.env("GH_PROMPT_DISABLED", "1").env("GIT_TERMINAL_PROMPT", "0");
    let out = timed(command, cwd, "gh pr create", ACTION_TIMEOUT, None)?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Passed,
    Failed,
    Pending,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    pub link: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub head: String,
    pub base: String,
    pub branch: String,
    /// Its branch lives in someone else's copy of the repository.
    pub fork: bool,
    pub state: String,
    pub ended: i64,
    pub draft: bool,
    pub conflicting: bool,
    /// GitHub has worked out that it merges cleanly and nothing it requires is missing.
    pub clear: bool,
    pub unstable: bool,
    pub changes_requested: bool,
    pub checks: Vec<Check>,
    pub comments: Vec<crate::github::Comment>,
}

impl Pr {
    pub fn count(&self, state: CheckState) -> usize {
        self.checks.iter().filter(|c| c.state == state).count()
    }

    pub fn failed(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|c| c.state == CheckState::Failed)
    }

    /// Review comments nobody answered yet; with `trusted_only`, those by people who can write to the repository.
    pub fn open_comments(&self, trusted_only: bool) -> Vec<&crate::github::Comment> {
        self.comments.iter().filter(|c| !c.answered && (!trusted_only || c.said.iter().any(|s| s.1))).collect()
    }

    pub fn can_merge(&self) -> bool {
        self.clear && self.mergeable() && self.unfinished().is_none()
    }

    pub fn mergeable(&self) -> bool {
        self.state == "OPEN" && !self.draft && !self.conflicting && (self.clear || self.unstable && self.unfinished().is_some()) && !self.changes_requested && !self.head.is_empty()
    }

    pub fn unfinished(&self) -> Option<String> {
        let (failed, pending) = (self.count(CheckState::Failed), self.count(CheckState::Pending));
        let checks = |n: usize| format!("{n} check{}", if n == 1 { "" } else { "s" });
        let are = if pending == 1 { "is" } else { "are" };
        match (failed, pending) {
            (0, 0) => None,
            (0, _) => Some(format!("{} {are} still running", checks(pending))),
            (_, 0) => Some(format!("{} failed", checks(failed))),
            _ => Some(format!("{} failed and {pending} {are} still running", checks(failed))),
        }
    }
}

pub fn parse_pr(json: &str) -> Result<Pr, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("gh pr view: {e}"))?;
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let checks = v["statusCheckRollup"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let first = |keys: [&str; 2]| keys.into_iter().find_map(|k| c[k].as_str().filter(|s| !s.is_empty()));
            let state = match first(["conclusion", "state"]) {
                Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => CheckState::Passed,
                None | Some("PENDING" | "EXPECTED") => CheckState::Pending,
                Some(_) => CheckState::Failed,
            };
            Check { name: crate::github::one_line(first(["name", "context"]).unwrap_or("check"), 80), state, link: first(["detailsUrl", "targetUrl"]).unwrap_or_default().to_string() }
        })
        .collect();
    let review = v["reviewDecision"].as_str().unwrap_or_default();
    Ok(Pr {
        number: v["number"].as_u64().ok_or("gh pr view: no pull request number")?,
        title: text(&v["title"]),
        url: text(&v["url"]),
        state: text(&v["state"]),
        ended: ["mergedAt", "closedAt"].iter().find_map(|key| v[*key].as_str().and_then(crate::github::parse_iso_utc)).unwrap_or(0),
        head: text(&v["headRefOid"]),
        base: text(&v["baseRefName"]),
        branch: text(&v["headRefName"]),
        fork: v["isCrossRepository"].as_bool().unwrap_or(true),
        draft: v["isDraft"].as_bool().unwrap_or(false),
        conflicting: v["mergeable"].as_str() == Some("CONFLICTING"),
        clear: v["mergeable"].as_str() == Some("MERGEABLE") && matches!(v["mergeStateStatus"].as_str(), Some("CLEAN" | "HAS_HOOKS")),
        unstable: v["mergeable"].as_str() == Some("MERGEABLE") && v["mergeStateStatus"].as_str() == Some("UNSTABLE"),
        changes_requested: review == "CHANGES_REQUESTED",
        checks,
        comments: vec![],
    })
}

pub fn gh(cwd: &str, args: &[&str], limit: Duration) -> Result<String, String> {
    gh_by(crate::env::run_capped, cwd, args, limit, None)
}

pub(crate) fn gh_diff(cwd: &str, args: &[&str], limit: Duration) -> Result<String, String> {
    let out = timed(gh_command(args), cwd, "gh", limit, Some(usize::MAX))?;
    Ok(String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

/// The last `cap` bytes `gh` prints.
pub fn gh_tail(cwd: &str, args: &[&str], limit: Duration, cap: usize) -> Result<String, String> {
    gh_by(crate::env::run_tail, cwd, args, limit, Some(cap))
}

fn gh_command(args: &[&str]) -> Command {
    let mut command = Command::new("gh");
    command.args(args).env("GH_PROMPT_DISABLED", "1").env("GIT_TERMINAL_PROMPT", "0").env("NO_COLOR", "1");
    command
}

fn gh_by(run: Run, cwd: &str, args: &[&str], limit: Duration, cap: Option<usize>) -> Result<String, String> {
    let out = timed_by(run, gh_command(args), cwd, "gh", limit, cap)?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// A pull request as `gh pr list` reports it. `head` is its last commit and `merge` the commit that landed it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pull {
    pub number: u64,
    pub url: String,
    pub state: String,
    pub branch: String,
    pub base: String,
    pub head: String,
    pub merge: Option<String>,
    pub draft: bool,
}

pub fn parse_pulls(json: &str) -> Result<Vec<Pull>, String> {
    let list: Vec<serde_json::Value> = serde_json::from_str(json).map_err(|e| format!("gh pr list: {e}"))?;
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let pull = |v: &serde_json::Value| {
        Some(Pull {
            number: v["number"].as_u64()?,
            url: text(&v["url"]),
            state: text(&v["state"]),
            branch: text(&v["headRefName"]),
            base: text(&v["baseRefName"]),
            head: text(&v["headRefOid"]),
            merge: v["mergeCommit"]["oid"].as_str().map(str::to_owned),
            draft: v["isDraft"].as_bool().unwrap_or(false),
        })
    };
    Ok(list.iter().filter_map(pull).collect())
}

/// The newest 300 pull requests in any state.
pub fn pulls(cwd: &str) -> Result<Vec<Pull>, String> {
    let fields = "number,url,state,headRefName,baseRefName,headRefOid,mergeCommit,isDraft";
    parse_pulls(&gh(cwd, &["pr", "list", "--state", "all", "--limit", "300", "--json", fields], Duration::from_secs(20))?)
}

/// Recent commit authors' GitHub pictures, by the name git records.
pub fn faces(cwd: &str) -> Result<Vec<(String, String)>, String> {
    let jq = ".[] | select(.author) | [.commit.author.name, .author.avatar_url] | @tsv";
    Ok(parse_faces(&gh(cwd, &["api", "repos/{owner}/{repo}/commits?per_page=100", "--jq", jq], Duration::from_secs(20))?))
}

fn parse_faces(rows: &str) -> Vec<(String, String)> {
    rows.lines()
        .filter_map(|row| row.split_once('\t'))
        .filter(|(_, url)| url.starts_with("https://avatars.githubusercontent.com/"))
        .map(|(name, url)| (name.into(), url.into()))
        .collect()
}

/// Pull request `number`, or the current branch's one.
pub fn pr_status(cwd: &str, number: Option<u64>) -> Result<Option<Pr>, String> {
    const FIELDS: &str = "number,title,url,state,isDraft,mergeable,mergeStateStatus,statusCheckRollup,headRefOid,headRefName,baseRefName,isCrossRepository,reviewDecision,mergedAt,closedAt";
    let number = number.map(|n| n.to_string());
    let args: Vec<&str> = ["pr", "view"].into_iter().chain(number.as_deref()).chain(["--json", FIELDS]).collect();
    let mut pr = match crate::github::read(cwd, &args) {
        Ok(json) => parse_pr(&json)?,
        Err(e) if e.contains("no pull requests found") => return Ok(None),
        Err(e) => return Err(e),
    };
    if pr.state == "OPEN" {
        pr.comments = crate::github::comments(cwd, &pr).unwrap_or_default();
    }
    Ok(Some(pr))
}

pub fn merge_pr(cwd: &str, url: &str, head: &str, method: MergeMethod) -> Result<(), String> {
    if url.is_empty() || head.is_empty() {
        return Err("GitHub did not say which commit passed".into());
    }
    gh(cwd, &merge_args(url, head, method), ACTION_TIMEOUT).map(drop).map_err(|why| merge_refused(why, method))
}

fn merge_args<'a>(url: &'a str, head: &'a str, method: MergeMethod) -> [&'a str; 6] {
    let flag = match method {
        MergeMethod::Merge => "--merge",
        MergeMethod::Squash => "--squash",
        MergeMethod::Rebase => "--rebase",
    };
    ["pr", "merge", url, flag, "--match-head-commit", head]
}

fn merge_refused(why: String, method: MergeMethod) -> String {
    if why.contains("not allowed on this repository") || why.contains("not allowed to be merged with") {
        return format!("This repository does not allow \u{201c}{}\u{201d}. Choose another way in Settings, under Merge with.", method.action());
    }
    why
}

pub(crate) fn published_file(cwd: &str, names: &[&str], most: u64) -> Option<(String, Vec<u8>)> {
    let list = git_timed(cwd, &[&["ls-tree", "origin/HEAD", "--"], names].concat(), READ_TIMEOUT).ok()?;
    let found: Vec<(&str, &str)> = list.lines().filter_map(|entry| entry.split_once('\t')).filter(|(kind, _)| kind.starts_with("100")).collect();
    let (id, name) = names.iter().find_map(|name| found.iter().find(|(_, path)| path == name).map(|(kind, _)| (kind.rsplit(' ').next().unwrap_or_default(), *name)))?;
    let file = blob_bytes(cwd, id, most)?;
    (file.size <= most).then(|| (name.to_string(), file.bytes))
}

pub(crate) fn pr_template(cwd: &str) -> Option<String> {
    const CAP: usize = 8 << 10;
    let list = |folder: &[&str]| git_timed(cwd, &[&["ls-tree", "--full-tree", "HEAD"], folder].concat(), READ_TIMEOUT).unwrap_or_default();
    let named = |files: String| files.lines().filter(|entry| entry.starts_with("100")).filter_map(|entry| entry.split_once('\t')).map(|(_, path)| path).find(|path| {
        let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
        name == "pull_request_template.md" || name == "pull_request_template.txt"
    }).map(str::to_string);
    let path = [&[".github/"][..], &[], &["docs/"]].into_iter().find_map(|folder| named(list(folder)))?;
    let text = git_timed(cwd, &["cat-file", "blob", &format!("HEAD:{path}")], READ_TIMEOUT).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text[..text.floor_char_boundary(CAP)].to_string())
}

pub fn branch_totals(cwd: &str) -> Result<(usize, usize), String> {
    let state = lines_since(cwd, &merge_base(cwd)?)?;
    Ok((state.added, state.removed))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoState {
    pub branch: Option<String>,
    pub url: Option<String>,
    pub files: Vec<(String, char)>,
    pub added: usize,
    pub removed: usize,
    pub changed_at: Option<std::time::SystemTime>,
}

pub fn repo_state(cwd: &str) -> RepoState {
    RepoState { branch: current_branch(cwd), url: gh_repo_url(cwd).or_else(|| repo_url(cwd)), ..lines_since(cwd, "HEAD").unwrap_or_default() }
}

fn lines_since(cwd: &str, base: &str) -> Result<RepoState, String> {
    let mut state = RepoState::default();
    let tracked = git_timed(cwd, &["diff", "--raw", "--numstat", "--no-renames", "-z", base], READ_TIMEOUT)?;
    let changed_at = |path: &str| std::fs::metadata(Path::new(cwd).join(path)).and_then(|m| m.modified()).ok();
    let mut entries = tracked.split_terminator('\0');
    while let Some(entry) = entries.next() {
        if entry.starts_with(':') {
            let Some(path) = entries.next() else { break };
            state.changed_at = state.changed_at.max(changed_at(path));
            state.files.push((path.into(), entry.chars().last().unwrap_or('M')));
            continue;
        }
        let mut counts = entry.split('\t').map(|n| n.parse::<usize>().unwrap_or(0));
        state.added += counts.next().unwrap_or(0);
        state.removed += counts.next().unwrap_or(0);
    }
    let new = git_timed(cwd, &["ls-files", "--others", "--exclude-standard", "-z"], READ_TIMEOUT)?;
    for path in new.split('\0').filter(|p| !p.is_empty()) {
        let (bytes, _) = preview_prefix(&Path::new(cwd).join(path)).unwrap_or_default();
        state.added += String::from_utf8_lossy(&bytes).lines().count();
        state.changed_at = state.changed_at.max(changed_at(path));
        state.files.push((path.into(), 'A'));
    }
    Ok(state)
}

/// The merge base of HEAD with the default branch: origin/HEAD, else main, else master.
pub fn merge_base(cwd: &str) -> Result<String, String> {
    let base = ["origin/HEAD", "main", "master"]
        .into_iter()
        .find(|b| git_timed(cwd, &["rev-parse", "--verify", "-q", &format!("{b}^{{commit}}")], READ_TIMEOUT).is_ok())
        .ok_or("no origin/HEAD, main or master branch")?;
    git_timed(cwd, &["merge-base", "HEAD", base], READ_TIMEOUT).map(|s| s.trim().to_string())
}

/// A private index file in a temporary directory that is removed on drop.
struct TempIndex(PathBuf);

impl TempIndex {
    fn new() -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("leo-index-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).map_err(|e| format!("temporary index: {e}"))?;
        Ok(Self(dir))
    }

    fn file(&self) -> PathBuf {
        self.0.join("index")
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn left(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

/// `cwd` when it is the top folder of a Git work tree; Git names paths relative to it.
/// shortcut: a folder inside a larger repository gets no undo, since a restore would reach files outside it
/// and threads elsewhere in that repository; limit snapshots to a pathspec if such projects need undo.
fn toplevel(cwd: &str, deadline: Instant) -> Result<(String, PathBuf), String> {
    let paths = git_timed(cwd, &["rev-parse", "--show-prefix", "--git-path", "index"], left(deadline))?;
    let index = paths.strip_prefix('\n').and_then(|s| s.strip_suffix('\n'));
    let Some(index) = index.filter(|s| !s.is_empty() && !s.contains('\n')) else {
        return Err("undo needs the folder to be the top of its Git repository".into());
    };
    Ok((cwd.to_string(), Path::new(cwd).join(index)))
}

/// A tree of every tracked and every unignored file in `root`, built in `index`.
fn write_tree(root: &str, real: &Path, index: &Path, deadline: Instant) -> Result<String, String> {
    let run = |args: &[&str]| git_timed_at(root, args, left(deadline), None, Some(index));
    // A copy of the person's index keeps tracked files that .gitignore matches and its stat cache, so
    // unchanged files are not hashed again; HEAD is the fallback.
    if std::fs::copy(real, index).is_err() {
        match git_timed(root, &["rev-parse", "--verify", "-q", "HEAD"], left(deadline)) {
            Ok(_) => {
                run(&["read-tree", "HEAD"])?;
            }
            Err(e) if e.is_empty() => {}
            Err(e) => return Err(e),
        }
    }
    run(&["add", "-A"])?;
    run(&["write-tree"]).map(|s| s.trim().to_string())
}

/// The folder's files now as a Git tree id, for undo; the person's index is untouched.
pub fn snapshot(cwd: &str, limit: Duration) -> Result<String, String> {
    let deadline = Instant::now() + limit;
    let (root, real) = toplevel(cwd, deadline)?;
    write_tree(&root, &real, &TempIndex::new()?.file(), deadline)
}

/// (tree, unix seconds it was taken) of a stored snapshot; old ones are a bare tree id.
fn split_snap(snap: &str) -> (&str, Option<i64>) {
    snap.split_once('@').map_or((snap, None), |(tree, at)| (tree, at.parse().ok()))
}

pub fn changed_since(cwd: &str, snap: &str) -> Result<Vec<FileChange>, String> {
    let deadline = Instant::now() + ACTION_TIMEOUT;
    let (root, _index, now) = current(cwd, snap, deadline)?;
    changed_between(&root, split_snap(snap).0, &now, deadline)
}

pub fn first_changed<'a>(cwd: &str, snaps: impl Iterator<Item = &'a String>) -> Option<Vec<FileChange>> {
    let now = snapshot(cwd, ACTION_TIMEOUT).ok()?;
    let known = |snap: &&str| !snap.is_empty() && snap.bytes().all(|b| b.is_ascii_hexdigit());
    snaps.map(|snap| split_snap(snap).0).filter(known).filter_map(|snap| changed_between(cwd, snap, &now, Instant::now() + ACTION_TIMEOUT).ok()).find(|files| !files.is_empty())
}

fn changed_between(root: &str, snap: &str, now: &str, deadline: Instant) -> Result<Vec<FileChange>, String> {
    let (patch, cut) = diff_bytes(root, &[snap, now], &[], left(deadline))?;
    let mut files = parse_diff(&String::from_utf8_lossy(&patch));
    if cut {
        files.last_mut().into_iter().for_each(FileChange::by_blob);
        let shown: HashSet<String> = files.iter().flat_map(|f| [Some(f.path.clone()), f.renamed_from.clone()]).flatten().collect();
        let missing = tree_changes(root, snap, now, false, deadline)?.into_iter().filter(|path| !shown.contains(path));
        files.extend(missing.map(|path| FileChange { status: 'M', path, note: Some("not shown: the change is too big"), ..Default::default() }));
    }
    crate::viewed::stamp(&repo_identity(root), &mut files);
    Ok(files)
}

pub fn edited_paths(cwd: &str, before: &str, after: &str, limit: Duration) -> Result<Vec<String>, String> {
    tree_changes(cwd, before, after, false, Instant::now() + limit)
}

pub fn line_counts(cwd: &str, before: &str, after: &str, limit: Duration) -> Result<HashMap<String, (usize, usize)>, String> {
    let out = git_timed(cwd, &["diff-tree", "-r", "--no-renames", "--numstat", "-z", before, after], limit)?;
    Ok(out
        .split_terminator('\0')
        .filter_map(|row| {
            let mut parts = row.splitn(3, '\t');
            let (added, removed, path) = (parts.next()?, parts.next()?, parts.next()?);
            Some((path.to_owned(), (added.parse().unwrap_or(0), removed.parse().unwrap_or(0))))
        })
        .collect())
}

/// Saved changes and the subset with pending worktree edits that the Commit button can stage.
pub fn thread_changes(
    cwd: &str,
    recorded: &BTreeMap<String, (String, String)>,
    base: Option<&str>,
    touched: &[String],
) -> Result<ChangeView, String> {
    let status = git_timed(cwd, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames"], READ_TIMEOUT)?;
    let pending: HashSet<_> = parse_porcelain(&status).into_iter().map(|f| f.path).collect();
    let fallback: Vec<_> = touched.iter().filter(|path| {
        !recorded.contains_key(*path) && Path::new(path).components().all(|c| matches!(c, std::path::Component::Normal(_)))
    }).collect();
    let mut groups: HashMap<(&str, &str), Vec<&str>> = HashMap::new();
    for (path, (before, after)) in recorded {
        groups.entry((before, after)).or_default().push(path);
    }
    let deadline = Instant::now() + READ_TIMEOUT;
    let base = base.map(|base| split_snap(base).0).filter(|b| is_tree_id(b));
    let live = if !fallback.is_empty()
        && let Some(base) = base
        && git_timed(cwd, &["cat-file", "-e", &format!("{base}^{{tree}}")], left(deadline)).is_ok()
    {
        Some(snapshot(cwd, left(deadline))?)
    } else {
        None
    };
    if let (Some(base), Some(live)) = (base, live.as_deref()) {
        groups.entry((base, live)).or_default().extend(fallback.iter().map(|s| s.as_str()));
    }
    let mut files = Vec::new();
    let mut committable = Vec::new();
    for ((before, after), paths) in groups {
        if before == after || !is_tree_id(before) || !is_tree_id(after) {
            continue;
        }
        let mut args = vec!["diff-tree", "-r", "--no-renames", "--name-status", "-z", before, after, "--"];
        args.extend(paths.iter().copied());
        let names = git_timed(cwd, &args, left(deadline))?;
        let mut args = vec!["diff", "--no-renames", "--no-color", "--src-prefix=a/", "--dst-prefix=b/", before, after, "--"];
        args.extend(paths);
        let text = git_timed(cwd, &args, left(deadline))?;
        let mut parsed = parse_diff(&text);
        if text.len() > DIFF_CAP / 2 {
            parsed.last_mut().into_iter().for_each(FileChange::by_blob);
        }
        let mut diffs: HashMap<_, _> = parsed.into_iter().map(|f| (f.path.clone(), f)).collect();
        let mut entries = names.split_terminator('\0');
        let mut check = Vec::new();
        while let (Some(status), Some(path)) = (entries.next(), entries.next()) {
            let status = status.chars().next().unwrap_or('M');
            let mut file = diffs.remove(path).unwrap_or_else(|| FileChange { status, path: path.to_string(), ..Default::default() });
            file.status = status;
            if file.digest == 0 && file.blob.is_empty() {
                file.blob = after.to_owned();
            }
            files.push(file);
            if pending.contains(path) {
                if live.as_deref() == Some(after) || (status == 'D'
                    && std::fs::symlink_metadata(Path::new(cwd).join(path)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
                {
                    committable.push(path.to_owned());
                } else if status != 'D' {
                    check.push(path);
                }
            }
        }
        if !check.is_empty() {
            // Compare the displayed versions with the disk, even for paths absent from the real index.
            let temp = TempIndex::new()?;
            let index = temp.file();
            let run = |args: &[&str]| git_timed_at(cwd, args, left(deadline), None, Some(&index));
            let mut args = vec!["diff", "--name-only", "--no-renames", "-z", "--"];
            args.extend(check.iter().copied());
            if let Ok(changed) = run(&["read-tree", after]).and_then(|_| run(&args)) {
                let changed: HashSet<_> = changed.split_terminator('\0').collect();
                committable.extend(check.into_iter().filter(|p| !changed.contains(p)).map(str::to_owned));
            }
        }
    }
    if live.is_none() && !fallback.is_empty() {
        for f in changes(cwd)?.into_iter().filter(|f| fallback.iter().any(|path| **path == f.path)) {
            committable.push(f.path.clone());
            files.push(f);
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    committable.sort_unstable();
    Ok(ChangeView { files, committable, ..Default::default() })
}

fn is_tree_id(tree: &str) -> bool {
    matches!(tree.len(), 40 | 64) && tree.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The next `refs/leo/undo/<key>/<n>` number, and the commit of the old single `refs/leo/undo/<key>` ref
/// (it blocks a directory of that name), from `for-each-ref --format='%(refname) %(objectname)'` lines.
fn next_undo(listing: &str, key: &str) -> (u32, Option<String>) {
    let base = format!("refs/leo/undo/{key}");
    let n = listing.lines().filter_map(|l| l.strip_prefix(&base)?.strip_prefix('/')?.split(' ').next()?.parse::<u32>().ok()).max();
    let legacy = listing.lines().find_map(|l| l.strip_prefix(&base)?.strip_prefix(' ')).map(str::to_owned);
    (n.unwrap_or(0) + 1, legacy)
}

/// The tree of the newest `refs/leo/undo/<key>/<n>`, from the same listing.
fn latest_undo(listing: &str, key: &str) -> Option<String> {
    let base = format!("refs/leo/undo/{key}/");
    let numbered = listing.lines().filter_map(|l| {
        let (n, tree) = l.strip_prefix(&base)?.split_once(' ')?;
        Some((n.parse::<u32>().ok()?, tree))
    });
    numbered.max_by_key(|(n, _)| *n).map(|(_, tree)| tree.to_owned())
}

/// Paths that differ between two trees; `added` keeps only those missing from `old`.
fn tree_changes(root: &str, old: &str, new: &str, added: bool, deadline: Instant) -> Result<Vec<String>, String> {
    // diff-tree, not diff: no rename pairing (a renamed file must count as added) and no output cap.
    let mut args = vec!["diff-tree", "-r", "--no-renames", "--name-only", "-z"];
    if added {
        args.push("--diff-filter=A");
    }
    args.extend([old, new]);
    Ok(git_timed(root, &args, left(deadline))?.split_terminator('\0').map(str::to_owned).collect())
}

/// (root, index holding the current files, their tree), once `snap` is known to still exist.
fn current(cwd: &str, snap: &str, deadline: Instant) -> Result<(String, TempIndex, String), String> {
    let (root, real) = toplevel(cwd, deadline)?;
    let snap = split_snap(snap).0;
    let gone = || "the snapshot for this message is gone from Git".to_string();
    if snap.is_empty() || !snap.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(gone());
    }
    git_timed(&root, &["cat-file", "-e", &format!("{snap}^{{tree}}")], left(deadline)).map_err(|_| gone())?;
    let index = TempIndex::new()?;
    let now = write_tree(&root, &real, &index.file(), deadline)?;
    Ok((root, index, now))
}

/// How many files putting the folder back to `snap` would change.
pub fn undo_count(cwd: &str, snap: &str) -> Result<usize, String> {
    let deadline = Instant::now() + ACTION_TIMEOUT;
    let (root, _index, now) = current(cwd, snap, deadline)?;
    Ok(tree_changes(&root, split_snap(snap).0, &now, false, deadline)?.len())
}

/// Put the folder's files back to tree `snap`: files added since are deleted, changed or deleted ones
/// rewritten, ignored files left alone. The files before are kept at a new `refs/leo/undo/<key>/<n>`.
/// shortcut: an added file older than the snapshot is kept (it was ignored then), so a file the agent only renamed is kept too.
/// Returns (files changed, work tree root, ref of the files before).
pub fn restore(cwd: &str, snap: &str, key: &str) -> Result<(usize, String, String), String> {
    restore_checked(cwd, snap, key, None)
}

fn restore_checked(cwd: &str, snap: &str, key: &str, expected: Option<&str>) -> Result<(usize, String, String), String> {
    let deadline = Instant::now() + ACTION_TIMEOUT;
    let (root, index, now) = current(cwd, snap, deadline)?;
    if expected.is_some_and(|tree| tree != now) {
        return Err("the folder changed after the undo; use the saved Git ref to recover specific files".into());
    }
    let (snap, at) = split_snap(snap);
    let changed = tree_changes(&root, snap, &now, false, deadline)?;
    let added = tree_changes(&root, snap, &now, true, deadline)?;
    let listing = git_timed(&root, &["for-each-ref", "--format=%(refname) %(objectname)", &format!("refs/leo/undo/{key}")], left(deadline))?;
    let (mut n, legacy) = next_undo(&listing, key);
    if let Some(old) = legacy {
        git_timed(&root, &["update-ref", "-d", &format!("refs/leo/undo/{key}")], left(deadline))?;
        git_timed(&root, &["update-ref", &format!("refs/leo/undo/{key}/{n}"), &old], left(deadline))?;
        n += 1;
    }
    let saved = format!("refs/leo/undo/{key}/{n}");
    git_timed(&root, &["update-ref", &saved, &now], left(deadline))?;
    // One-way merge onto the index of the current files keeps their stat data, so unchanged files are not rewritten.
    git_timed_at(&root, &["read-tree", "-m", snap], left(deadline), None, Some(&index.file()))?;
    for path in &added {
        let path = Path::new(&root).join(path);
        let older = |at: i64| {
            let m = std::fs::symlink_metadata(&path).and_then(|m| m.modified()).ok();
            m.and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|d| (d.as_secs() as i64) < at)
        };
        if at.is_some_and(older) {
            continue;
        }
        // remove_file only: an added path can be a nested repository's directory.
        let _ = std::fs::remove_file(path);
    }
    git_timed_at(&root, &["checkout-index", "-a", "-f"], left(deadline), None, Some(&index.file()))?;
    Ok((changed.len(), root, saved))
}

/// Put the folder back to the files the newest undo replaced; the files before are kept at a new ref.
/// Same return as `restore`.
pub fn redo(cwd: &str, key: &str, expected: &str) -> Result<(usize, String, String), String> {
    let (root, _) = toplevel(cwd, Instant::now() + ACTION_TIMEOUT)?;
    let listing = git_timed(&root, &["for-each-ref", "--format=%(refname) %(objectname)", &format!("refs/leo/undo/{key}")], ACTION_TIMEOUT)?;
    restore_checked(cwd, &latest_undo(&listing, key).ok_or("nothing to redo")?, key, Some(expected))
}

pub fn uncommitted_count(cwd: &str) -> Result<usize, String> {
    if !git_timed(cwd, &["rev-parse", "--show-prefix"], READ_TIMEOUT)?.trim().is_empty() {
        return Err("the project folder is not the top of its Git repository".into());
    }
    git_timed(cwd, &["rev-parse", "-q", "--verify", "HEAD"], READ_TIMEOUT).map_err(|_| "the repository has no commits yet")?;
    git_timed(cwd, &["status", "--porcelain", "--untracked-files=all"], READ_TIMEOUT).map(|s| s.lines().count())
}

pub fn worktree_changes(repo: &str, path: &str) -> Result<Vec<FileChange>, String> {
    let deadline = Instant::now() + READ_TIMEOUT;
    let head = git_timed(path, &["rev-parse", "HEAD"], left(deadline))?;
    let (_, base) = left_at(repo, head.trim(), deadline)?;
    let tree = snapshot(path, left(deadline))?;
    let base = base.as_str();
    let counts = git_timed(path, &["diff", "--no-renames", "--numstat", "-z", base, &tree], left(deadline))?;
    let args = ["diff", "--no-renames", "--no-color", "--src-prefix=a/", "--dst-prefix=b/", base, &tree];
    let patch = git_timed(path, &args, left(deadline))?;
    let mut shown: HashMap<_, _> = parse_diff(&patch).into_iter().map(|f| (f.path.clone(), f)).collect();
    Ok(counts.split_terminator('\0').filter_map(|record| {
        let mut fields = record.splitn(3, '\t');
        let added = fields.next()?.parse::<usize>().unwrap_or(0);
        let removed = fields.next()?.parse::<usize>().unwrap_or(0);
        let file = fields.next()?;
        let whole = shown.remove(file).filter(|f| f.added == added && f.removed == removed);
        let (lines, nums) = whole.map_or_else(Default::default, |f| (f.lines, f.nums));
        Some(FileChange { status: 'M', path: file.to_string(), added, removed, lines, nums, ..Default::default() })
    }).collect())
}

pub(crate) fn commit_worktree(repo: &str, path: &str) -> Result<String, String> {
    let branch = managed_worktree(repo, path).ok_or("it is not a leo worktree")?;
    if git(path, &["symbolic-ref", "--short", "HEAD"])?.trim_end() != branch {
        return Err(format!("it is no longer on {branch}"));
    }
    if git(path, &["ls-files", "-v"])?.lines().any(|line| !line.starts_with("H ")) {
        return Err("it has files hidden from git status".into());
    }
    if git(path, &["ls-files", "-s"])?.lines().any(|line| line.starts_with("160000 "))
        || git(path, &["ls-files", "--others", "--exclude-standard"])?.lines().any(|line| line.ends_with('/'))
    {
        return Err("it holds a submodule or another repository".into());
    }
    git(path, &["add", "-A"])?;
    if !git(path, &["diff", "--cached", "--name-only"])?.is_empty() {
        let identity = ["-c", "user.name=leo", "-c", "user.email=leo@localhost", "-c", "commit.gpgSign=false"];
        let mut args = identity.to_vec();
        args.extend(["commit", "--no-verify", "-q", "-m", "leo: saved attempt"]);
        git(path, &args)?;
    }
    git(path, &["rev-parse", "HEAD"]).map(|head| head.trim().to_string())
}

pub(crate) fn remove_saved_worktree(repo: &str, path: &str) -> Result<(), String> {
    let Err(error) = git(repo, &["worktree", "remove", "--", path]) else { return Ok(()) };
    if worktree_git_dir(repo, path).is_ok() {
        return Err(error);
    }
    let aside = format!("{path}-leftover");
    std::fs::rename(path, &aside).map_err(|e| format!("{error}; {e}"))?;
    Err(format!("{error}. What was left is in {aside}"))
}

#[derive(Debug, PartialEq)]
pub enum Brought {
    Files(usize),
    Conflicts(Vec<String>),
}

fn brought_ref(thread: &str) -> String {
    format!("refs/leo/brought/{thread}")
}

pub(crate) fn forget_brought(cwd: &str, thread: &str) -> Result<(), String> {
    git(cwd, &["update-ref", "-d", &brought_ref(thread)]).map(drop)
}

/// Git commands that answer with exit code 1: (exit code was 0, stdout).
fn git_answer(root: &str, args: &[&str], limit: Duration) -> Result<(bool, String), String> {
    let mut command = Command::new("git");
    command
        .args(["--no-optional-locks", "--literal-pathspecs", "-c", "core.quotePath=false", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"])
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PATH", crate::env::login_path());
    let (status, stdout, stderr) = crate::env::run_capped(&mut command, limit, READ_CAP).map_err(|e| format!("git {}: {e}", args[0]))?;
    match status.code() {
        Some(code @ (0 | 1)) => Ok((code == 0, String::from_utf8_lossy(&stdout).into_owned())),
        _ => Err(String::from_utf8_lossy(&stderr).trim().to_string()),
    }
}

const GREP_FILE: usize = 20;
const GREP_ALL: usize = 500;

#[derive(Debug, PartialEq)]
pub(crate) struct Hit {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) text: String,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Found {
    pub(crate) hits: Vec<Hit>,
    pub(crate) more: bool,
}

impl Found {
    fn add(&mut self, hit: Hit) {
        let in_file = self.hits.iter().rev().take_while(|had| had.path == hit.path).count();
        if in_file == GREP_FILE || self.hits.len() == GREP_ALL {
            self.more = true;
        } else {
            self.hits.push(hit);
        }
    }

    fn full(&self) -> bool {
        self.more && self.hits.len() == GREP_ALL
    }
}

pub(crate) fn grep(root: &str, words: &str, limit: Duration, stop: &AtomicBool) -> Found {
    let mut command = Command::new("git");
    command
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", NO_HOOKS, "-c", "grep.fallbackToNoIndex=false", "grep", "-n", "-I", "-z"])
        .args(["--fixed-strings", "--ignore-case", "--untracked", "--no-recurse-submodules", "--no-textconv", "--no-color", "--no-column", "--no-full-name"])
        .args(["--no-heading", "--no-break", "-e", words])
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PATH", crate::env::login_path());
    match crate::env::run_until(&mut command, limit, READ_CAP, stop) {
        Ok((None, bytes)) => Found { more: true, ..grep_hits(&bytes) },
        Ok((Some(status), bytes)) if matches!(status.code(), Some(0 | 1)) => grep_hits(&bytes),
        _ => grep_files(root, words, limit, stop),
    }
}

fn grep_hits(mut rest: &[u8]) -> Found {
    let mut found = Found::default();
    while let Some((hit, after)) = grep_hit(rest)
        && !found.full()
    {
        found.add(hit);
        rest = after;
    }
    found
}

fn grep_hit(bytes: &[u8]) -> Option<(Hit, &[u8])> {
    let name = bytes.iter().position(|&b| b == 0)?;
    let numbered = &bytes[name + 1..];
    let digits = numbered.iter().take_while(|b| b.is_ascii_digit()).count();
    let line = std::str::from_utf8(&numbered[..digits]).ok()?.parse().ok()?;
    let text = numbered.get(digits + 1..)?;
    let end = text.iter().position(|&b| b == b'\n')?;
    let lossy = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Some((Hit { path: lossy(&bytes[..name]), line, text: lossy(&text[..end]) }, &text[end + 1..]))
}

fn grep_files(root: &str, words: &str, limit: Duration, stop: &AtomicBool) -> Found {
    let (mut found, words, end) = (Found::default(), words.to_lowercase(), Instant::now() + limit);
    let Ok(base) = Path::new(root).canonicalize() else { return found };
    for path in crate::graph::list(&base).0 {
        if stop.load(Ordering::Relaxed) || Instant::now() >= end {
            found.more = true;
            break;
        }
        let Some(text) = crate::graph::read_inside(&base, &path, READ_CAP as u64).filter(|text| !text.contains('\0')) else { continue };
        for (at, line) in text.lines().enumerate().filter(|(_, line)| line.to_lowercase().contains(&words)) {
            found.add(Hit { path: path.clone(), line: at + 1, text: line.to_owned() });
        }
        if found.full() {
            break;
        }
    }
    found
}

pub(crate) fn around(text: &str, words: &str) -> (String, Option<std::ops::Range<usize>>) {
    let text = text.trim();
    let (lower, words) = (text.to_lowercase(), words.to_lowercase());
    let word = lower.find(&words).filter(|_| lower.len() == text.len()).map(|at| at..at + words.len()).filter(|word| text.get(word.clone()).is_some());
    let before = word.as_ref().map_or(0, |word| text[..word.start].chars().count());
    let skip = if before > 30 { before - 18 } else { 0 };
    let cut = text.char_indices().nth(skip).map_or(0, |(at, _)| at);
    let mut out = String::from(if skip > 0 { "…" } else { "" });
    let lead = out.len();
    out.extend(text[cut..].chars().take(200));
    let word = word.map(|word| word.start - cut + lead..(word.end - cut + lead).min(out.len()));
    (out, word)
}

struct Merge {
    tree: String,
    clean: bool,
    conflicts: Vec<String>,
}

/// Three-way merge of trees. Conflicted text files in the result carry markers.
fn merge_trees(root: &str, base: &str, ours: &str, theirs: &str, deadline: Instant) -> Result<Merge, String> {
    let commit = |tree: &str, parent: Option<&str>| {
        let mut args = vec!["-c", "user.name=leo", "-c", "user.email=leo@localhost", "commit-tree", tree, "-m", "leo"];
        if let Some(parent) = parent {
            args.extend(["-p", parent]);
        }
        git_timed(root, &args, left(deadline)).map(|s| s.trim().to_string())
    };
    let base = commit(base, None)?;
    let (ours, theirs) = (commit(ours, Some(&base))?, commit(theirs, Some(&base))?);
    let (clean, out) = git_answer(root, &["merge-tree", "--write-tree", "--name-only", "--no-messages", "-z", &ours, &theirs], left(deadline))?;
    let mut parts = out.split_terminator('\0').map(str::to_owned);
    let tree = parts.next().filter(|t| is_tree_id(t)).ok_or("git merge-tree returned no tree")?;
    let conflicts: Vec<_> = parts.collect();
    if !clean && conflicts.is_empty() {
        return Err("Nothing was changed: these conflict in a way leo can't merge, such as a renamed folder".into());
    }
    Ok(Merge { tree, clean, conflicts })
}

/// The files among `paths` in `tree` that hold the markers of a merge made here.
fn marked(root: &str, tree: &str, paths: &[String], deadline: Instant) -> Result<Vec<String>, String> {
    let mut args = vec!["grep", "-I", "-l", "-z", "-E", "^<{7,} [0-9a-f]{40}", tree, "--"];
    args.extend(paths.iter().map(String::as_str));
    let (_, found) = git_answer(root, &args, left(deadline))?;
    Ok(found.split_terminator('\0').filter_map(|l| l.split_once(':').map(|(_, path)| path.to_owned())).collect())
}

/// (base, project folder, worktree) trees. The base is what the worktree's work is measured from: where it
/// forked, updated with whatever has crossed between the two since.
fn three_trees(root: &str, worktree: &str, thread: &str, deadline: Instant) -> Result<(String, String, String), String> {
    let run = |cwd: &str, args: &[&str]| git_timed(cwd, args, left(deadline)).map(|s| s.trim().to_string());
    for dir in [root, worktree] {
        if !run(dir, &["ls-files", "-u"])?.is_empty() {
            return Err(format!("Finish the merge or rebase in {dir} first"));
        }
    }
    let folder = snapshot(root, left(deadline)).map_err(|e| e.replace("undo needs", "bringing changes needs"))?;
    let work = snapshot(worktree, left(deadline))?;
    let base = match run(root, &["rev-parse", "--verify", "-q", &format!("{}^{{tree}}", brought_ref(thread))]) {
        Ok(agreed) => agreed,
        Err(_) => {
            let head = run(worktree, &["rev-parse", "HEAD"])?;
            let (_, fork) = left_at(root, &head, deadline)?;
            run(root, &["rev-parse", &format!("{fork}^{{tree}}")])?
        }
    };
    Ok((base, folder, work))
}

/// `base` with `paths` taken from `from`.
fn with_paths(root: &str, base: &str, from: &str, paths: &[String], deadline: Instant) -> Result<String, String> {
    let temp = TempIndex::new()?;
    let index = temp.file();
    let run = |args: &[&str]| git_timed_at(root, args, left(deadline), None, Some(&index));
    run(&["read-tree", base])?;
    let mut args = vec!["reset", "-q", from, "--"];
    args.extend(paths.iter().map(String::as_str));
    run(&args)?;
    run(&["write-tree"]).map(|s| s.trim().to_string())
}

/// Write what differs between two trees into `folder`'s files, leaving its index alone. git refuses, writing
/// nothing, if a file no longer matches `from` or something it does not know about is where a new one goes.
fn apply(folder: &str, from: &str, to: &str, deadline: Instant) -> Result<(), String> {
    let run = |args: &[&str]| git_timed(folder, args, left(deadline));
    if run(&["diff-tree", "-r", "--no-renames", from, to])?.lines().any(|l| l.split(' ').take(2).any(|mode| mode.ends_with("160000"))) {
        return Err("Submodule changes can't be brought over; update the submodule by hand".into());
    }
    let temp = TempIndex::new()?;
    let patch = temp.0.join("patch");
    let patch = patch.to_str().ok_or("temporary patch: path is not UTF-8")?;
    run(&["diff-tree", "-p", "-r", "--binary", "--no-renames", "--full-index", &format!("--output={patch}"), from, to])?;
    run(&["apply", "--whitespace=nowarn", "--check", patch]).map_err(|e| format!("Nothing was changed: {e}"))?;
    let added = tree_changes(folder, from, to, true, deadline)?;
    let mut old = tree_changes(folder, from, to, false, deadline)?;
    old.retain(|path| !added.contains(path));
    let absent: Vec<_> = added.iter().map(|path| Path::new(folder).join(path)).filter(|path| std::fs::symlink_metadata(path).is_err()).collect();
    let Err(error) = run(&["apply", "--whitespace=nowarn", patch]) else { return Ok(()) };
    // A write can still fail after --check passed, leaving some files changed and others removed.
    for path in absent {
        let _ = std::fs::remove_file(path);
    }
    if !old.is_empty() {
        let source = format!("--source={from}");
        let mut args = vec!["restore", &source, "--worktree", "--"];
        args.extend(old.iter().map(String::as_str));
        run(&args).map_err(|e| format!("{error}. Some files could not be put back ({e}); recover them with: git restore --source={from} -- ."))?;
    }
    Err(format!("Nothing was changed: {error}"))
}

/// Add the worktree's changes to the project folder as uncommitted changes. Nothing is written on a conflict.
pub fn bring(root: &str, worktree: &str, thread: &str) -> Result<Brought, String> {
    let deadline = Instant::now() + ACTION_TIMEOUT;
    let (base, folder, work) = three_trees(root, worktree, thread, deadline)?;
    let merge = merge_trees(root, &base, &folder, &work, deadline)?;
    if !merge.clean {
        return Ok(Brought::Conflicts(merge.conflicts));
    }
    let changed = tree_changes(root, &folder, &merge.tree, false, deadline)?;
    if !changed.is_empty() {
        let unresolved = marked(root, &merge.tree, &changed, deadline)?;
        if !unresolved.is_empty() {
            return Err(format!("Conflict markers are still in: {}", unresolved.join(", ")));
        }
        git_timed(root, &["update-ref", &format!("refs/leo/undo/bring-{thread}"), &folder], left(deadline))?;
        apply(root, &folder, &merge.tree, deadline)?;
        let agreed = with_paths(root, &base, &work, &changed, deadline)?;
        git_timed(root, &["update-ref", &brought_ref(thread), &agreed], left(deadline))?;
    }
    Ok(Brought::Files(changed.len()))
}

const BEHIND: &str = "These changes build on newer commits that your folder does not have. Pull them into your folder, then bring the changes again.";

/// Merge the project folder's work into the worktree, conflict markers included, for its agent to resolve.
/// Returns the conflicted paths.
pub fn merge_into_worktree(root: &str, worktree: &str, thread: &str) -> Result<Vec<String>, String> {
    let deadline = Instant::now() + ACTION_TIMEOUT;
    let (base, mut folder, work) = three_trees(root, worktree, thread, deadline)?;
    let head = git_timed(worktree, &["rev-parse", "HEAD"], left(deadline))?;
    let (left_folder, left_main) = left_at(root, head.trim(), deadline)?;
    let behind = left_folder != left_main;
    if behind {
        let level = merge_trees(root, &format!("{left_folder}^{{tree}}"), &folder, &format!("{left_main}^{{tree}}"), deadline)?;
        if !level.clean {
            return Err(BEHIND.into());
        }
        folder = level.tree;
    }
    let merge = merge_trees(root, &base, &folder, &work, deadline)?;
    if merge.clean {
        return if behind { Err(BEHIND.into()) } else { Ok(vec![]) };
    }
    let text = marked(root, &merge.tree, &merge.conflicts, deadline)?;
    if text.is_empty() || text.len() < merge.conflicts.len() {
        return Err(format!("Deleted, renamed or binary files can't be merged as text: {}. Change one side by hand and try again.", merge.conflicts.join(", ")));
    }
    git_timed(root, &["update-ref", &format!("refs/leo/undo/resolve-{thread}"), &work], left(deadline))?;
    apply(worktree, &work, &merge.tree, deadline)?;
    git_timed(root, &["update-ref", &brought_ref(thread), &folder], left(deadline))?;
    Ok(merge.conflicts)
}

#[cfg(test)]
mod pr_tests {
    use super::*;

    #[test]
    fn a_pull_request_reports_each_check_and_refuses_a_merge_when_one_failed() {
        let pr = parse_pr(r#"{"number":19,"title":"Set up","url":"https://github.com/o/r/pull/19","state":"OPEN","baseRefName":"main","isDraft":false,"mergeable":"MERGEABLE",
            "statusCheckRollup":[{"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"SUCCESS"},
            {"__typename":"CheckRun","name":"build","status":"IN_PROGRESS","conclusion":""},
            {"__typename":"StatusContext","context":"lint","state":"SUCCESS"}]}"#)
        .unwrap();
        assert_eq!((pr.number, pr.base.as_str(), pr.count(CheckState::Passed), pr.count(CheckState::Pending)), (19, "main", 2, 1));
        assert!(!pr.can_merge(), "a check is still running");
        let passed = parse_pr(r#"{"number":2,"state":"OPEN","headRefOid":"abc","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","statusCheckRollup":[{"name":"test","conclusion":"SUCCESS"}]}"#).unwrap();
        assert!(passed.can_merge() && passed.fork, "an unreadable origin counts as a fork");
        let failed = parse_pr(r#"{"number":2,"state":"OPEN","statusCheckRollup":[{"name":"test","conclusion":"FAILURE"}]}"#).unwrap();
        assert!(!failed.can_merge() && failed.count(CheckState::Failed) == 1);
        let merged = parse_pr(r#"{"number":3,"state":"MERGED","mergedAt":"1970-01-01T00:01:00Z"}"#).unwrap();
        assert!(!merged.can_merge());
        assert_eq!(merged.ended, 60);
        assert_eq!(parse_pr(r#"{"number":4,"state":"CLOSED","mergedAt":null,"closedAt":"1970-01-01T00:02:00Z"}"#).unwrap().ended, 120);
        assert!(parse_pr("{}").is_err());
    }

    #[test]
    fn only_a_clean_pull_request_with_passing_checks_can_merge() {
        let of = |status: &str, more: &str| parse_pr(&format!(r#"{{"number":2,"state":"OPEN","headRefOid":"abc","mergeable":"MERGEABLE"{status}{more},"statusCheckRollup":[{{"name":"test","conclusion":"SUCCESS"}}]}}"#)).unwrap();
        let wrong: Vec<&str> = ["", r#","mergeStateStatus":"UNKNOWN""#, r#","mergeStateStatus":"BEHIND""#, r#","mergeStateStatus":"UNSTABLE""#, r#","mergeStateStatus":"DRAFT""#, r#","mergeStateStatus":"BLOCKED""#, r#","mergeStateStatus":"DIRTY""#]
            .into_iter().filter(|s| of(s, "").clear || of(s, "").can_merge()).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
        for good in ["CLEAN", "HAS_HOOKS"] {
            assert!(of(&format!(r#","mergeStateStatus":"{good}""#), "").can_merge(), "{good}");
        }
        assert!(!of(r#","mergeStateStatus":"CLEAN""#, r#","reviewDecision":"CHANGES_REQUESTED""#).can_merge());
        assert!(!Pr { head: String::new(), ..of(r#","mergeStateStatus":"CLEAN""#, "") }.can_merge());
    }

    #[test]
    fn unfinished_checks_are_named_and_leave_the_merge_to_the_person() {
        let of = |status: &str, checks: &str, more: &str| parse_pr(&format!(r#"{{"number":2,"state":"OPEN","headRefOid":"abc","mergeable":"MERGEABLE","mergeStateStatus":"{status}"{more},"statusCheckRollup":[{checks}]}}"#)).unwrap();
        let (failed, running, passed) = (r#"{"name":"a","conclusion":"FAILURE"}"#, r#"{"name":"b","status":"IN_PROGRESS"}"#, r#"{"name":"c","conclusion":"SUCCESS"}"#);
        for (checks, said) in [
            (failed.to_string(), "1 check failed"),
            (format!("{running},{passed}"), "1 check is still running"),
            (format!("{running},{running}"), "2 checks are still running"),
            (format!("{failed},{failed},{running}"), "2 checks failed and 1 is still running"),
        ] {
            let pr = of("UNSTABLE", &checks, "");
            assert_eq!(pr.unfinished().as_deref(), Some(said));
            assert!(pr.mergeable() && !pr.can_merge(), "{said}");
            assert!(!of("BLOCKED", &checks, "").mergeable(), "GitHub refuses a required check that has not passed");
            assert!(!of("UNSTABLE", &checks, r#","isDraft":true"#).mergeable());
            assert!(!of("UNSTABLE", &checks, r#","reviewDecision":"CHANGES_REQUESTED""#).mergeable());
        }
        assert!(!of("UNSTABLE", passed, "").mergeable(), "nothing could be named to the person");
        let done = of("CLEAN", passed, "");
        assert!(done.unfinished().is_none() && done.mergeable() && done.can_merge());
    }

    #[test]
    fn a_pull_request_draft_never_sees_env_values() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(dir.0.join("app")).unwrap();
        let cwd = dir.0.to_str().unwrap();
        let run = |args: &[&str]| assert!(Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).current_dir(cwd).status().unwrap().success());
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.0.join("app/.env.local"), "KEY=old-secret\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-qm", "first"]);
        run(&["switch", "-qc", "work"]);
        std::fs::write(dir.0.join("app/.env.local"), "KEY=new-secret\n").unwrap();
        std::fs::write(dir.0.join("a.rs"), "fn a() {}\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-qm", "second"]);
        let (_, diff) = branch_work(cwd).unwrap();
        assert!(diff.contains("fn a()") && !diff.contains("secret"), "{diff}");
    }

    #[test]
    fn the_pull_request_template_comes_from_the_commit_and_github_folder_first() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(dir.0.join("docs")).unwrap();
        std::fs::create_dir_all(dir.0.join("app")).unwrap();
        let cwd = dir.0.to_str().unwrap();
        let run = |args: &[&str]| assert!(Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).current_dir(cwd).status().unwrap().success());
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.0.join("docs/pull_request_template.md"), "## From docs\n").unwrap();
        assert_eq!(pr_template(cwd), None);
        std::fs::write(dir.0.join("app/a"), "a").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-qm", "docs"]);
        assert_eq!(pr_template(dir.0.join("app").to_str().unwrap()).as_deref(), Some("## From docs"));
        std::fs::create_dir_all(dir.0.join(".github")).unwrap();
        std::fs::write(dir.0.join("secret"), "KEY=1").unwrap();
        std::os::unix::fs::symlink(dir.0.join("secret"), dir.0.join(".github/PULL_REQUEST_TEMPLATE.md")).unwrap();
        run(&["add", ".github"]);
        run(&["commit", "-qm", "link"]);
        assert_eq!(pr_template(cwd).as_deref(), Some("## From docs"), "a link is never followed");
        std::fs::remove_file(dir.0.join(".github/PULL_REQUEST_TEMPLATE.md")).unwrap();
        std::fs::write(dir.0.join(".github/PULL_REQUEST_TEMPLATE.md"), format!("## Why\n{}", "é".repeat(9000))).unwrap();
        run(&["add", ".github"]);
        run(&["commit", "-qm", "own"]);
        let own = pr_template(cwd).unwrap();
        assert!(own.starts_with("## Why") && own.len() <= 8 << 10);
    }

    #[test]
    fn a_merge_method_the_repository_forbids_is_explained() {
        let flags = MergeMethod::ALL.map(|(method, _)| merge_args("url", "abc", method)[3]);
        assert_eq!(flags, ["--merge", "--squash", "--rebase"]);
        let said = merge_refused("GraphQL: Squash merges are not allowed on this repository. (mergePullRequest)".into(), MergeMethod::Squash);
        assert!(said.contains("Squash and merge") && said.contains("Settings"), "{said}");
        assert_eq!(merge_refused("Head sha moved".into(), MergeMethod::Merge), "Head sha moved");
    }

    #[test]
    fn a_fork_lists_the_repository_gh_would_use() {
        let remotes = "origin\tgit@github.com:octocat/web.git (fetch)\norigin\tgit@github.com:octocat/web.git (push)\nupstream\thttps://github.com/acme/web (fetch)\n";
        assert_eq!(base_repo(remotes, "").as_deref(), Some("https://github.com/acme/web"));
        assert_eq!(base_repo(remotes, "remote.origin.gh-resolved base\n").as_deref(), Some("https://github.com/octocat/web"));
        assert_eq!(base_repo("origin\thttps://gitlab.com/acme/web (fetch)\n", ""), None);
    }

    #[test]
    fn repo_url_parses_https_and_ssh_remotes() {
        assert_eq!(canonical_repo_url("https://github.com/orbit/web.git").as_deref(), Some("https://github.com/orbit/web"));
        assert_eq!(canonical_repo_url("git@github.com:orbit/web.git").as_deref(), Some("https://github.com/orbit/web"));
        assert_eq!(canonical_repo_url("ssh://git@github.com:22/orbit/web").as_deref(), Some("https://github.com/orbit/web"));
        assert_eq!(canonical_repo_url("file:///tmp/repo"), None);
        assert_eq!(canonical_repo_url("https://github.com/orbit/web/extra"), None);
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let cwd = dir.0.to_str().unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(cwd).status().unwrap().success());
        assert!(Command::new("git").args(["remote", "add", "origin", "git@github.com:orbit/web.git"]).current_dir(cwd).status().unwrap().success());
        assert_eq!(repo_url(cwd).as_deref(), Some("https://github.com/orbit/web"));
    }
}

#[cfg(test)]
pub(crate) mod pull_worktree_tests {
    use super::*;
    use crate::state::BranchFrom;
    use std::os::unix::fs::PermissionsExt;

    /// Makes `repo` reach `git@github.com:owner/name` in `root` instead of over the network.
    pub(crate) fn local_github(repo: &str, root: &Path) {
        let ssh = root.join("ssh");
        std::fs::write(&ssh, format!("#!/bin/sh\nfor last; do :; done\ncd '{}' && eval \"$last\"\n", root.display())).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (key, value) in [("core.sshCommand", ssh.to_str().unwrap()), ("ssh.variant", "ssh"), ("remote.origin.url", "git@github.com:orbit/web.git")] {
            git(repo, &["config", key, value]).unwrap();
        }
    }

    #[test]
    fn a_remote_that_still_has_the_old_name_is_found_after_a_rename() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let repo = dir.0.to_str().unwrap();
        git(repo, &["init", "-q"]).unwrap();
        git(repo, &["remote", "add", "origin", "https://github.com/leo-remote-test/old.git"]).unwrap();
        let pull = "https://github.com/leo-remote-test/new/pull/7";
        assert!(remote_of(repo, pull, "(push)").is_err());
        crate::github::moved("https://github.com/leo-remote-test/old", "leo-remote-test/new").unwrap();
        assert_eq!(remote_of(repo, pull, "(push)").as_deref(), Ok("origin"));
        assert!(remote_of(repo, "https://github.com/leo-remote-test/other/pull/7", "(push)").is_err());
        git(repo, &["remote", "set-url", "origin", "http://github.com/leo-remote-test/old.git"]).unwrap();
        assert!(remote_of(repo, pull, "(push)").is_err(), "a rename never makes an unencrypted remote count");
    }

    #[test]
    fn a_remote_counts_only_when_host_owner_and_name_all_match() {
        let web = ("github.com", "orbit", "web");
        for url in ["https://github.com/Orbit/web", "https://me@github.com/orbit/web.git/", "git@github.com:orbit/web.git", "ssh://git@ssh.github.com:443/orbit/web.git", "git@github-work:orbit/web.git"] {
            assert!(points_at(url, web), "{url}");
        }
        for url in ["https://github.com/notorbit/web", "https://github.com/x/orbit/web", "https://evil.example/orbit/web", "https://github.com.evil.example/orbit/web", "https://github.com@evil.example/orbit/web", "git@evil.example:orbit/web.git", "/tmp/orbit/web.git", "http://github.com/orbit/web", "https://localhost/orbit/web", "file:///orbit/web"] {
            assert!(!points_at(url, web), "{url}");
        }
    }

    #[test]
    fn pulling_replays_local_commits_and_leaves_a_conflict_untouched() {
        let dir = crate::core::tests::TestDir::new();
        let at = |p: &str| dir.0.join(p).to_string_lossy().into_owned();
        let run = |cwd: &str, args: &[&str]| {
            let out = Command::new("git").args(args).current_dir(cwd).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let (bare, mine, theirs) = (at("web.git"), at("mine"), at("theirs"));
        std::fs::create_dir_all(at("")).unwrap();
        run(&at(""), &["init", "-q", "--bare", "-b", "main", &bare]);
        let commit = |repo: &str, file: &str, text: &str| {
            std::fs::write(format!("{repo}/{file}"), text).unwrap();
            run(repo, &["add", file]);
            run(repo, &["commit", "-q", "-m", text]);
        };
        for repo in [&mine, &theirs] {
            run(&at(""), &["clone", "-q", &bare, repo]);
            for pair in [["user.name", "t"], ["user.email", "t@t"], ["commit.gpgsign", "false"]] {
                run(repo, &["config", pair[0], pair[1]]);
            }
            if repo == &mine {
                commit(repo, "a", "first");
                run(repo, &["push", "-q", "origin", "HEAD:main"]);
            }
        }
        commit(&theirs, "b", "theirs");
        run(&theirs, &["push", "-q", "origin", "HEAD:main"]);
        commit(&mine, "c", "mine");
        assert!(push_head(&mine, true).unwrap_err().contains("rejected"));
        pull_rebase(&mine).unwrap();
        push_head(&mine, true).unwrap();

        commit(&theirs, "d", "one side");
        assert!(push_head(&theirs, true).is_err());
        run(&theirs, &["pull", "-q", "--rebase", "origin", "main"]);
        run(&theirs, &["push", "-q", "origin", "HEAD:main"]);
        commit(&theirs, "a", "their edit");
        run(&theirs, &["push", "-q", "origin", "HEAD:main"]);
        commit(&mine, "a", "my edit");
        let before = run(&mine, &["rev-parse", "HEAD"]);
        assert!(pull_rebase(&mine).is_err());
        assert_eq!(run(&mine, &["rev-parse", "HEAD"]), before);
        assert_eq!(run(&mine, &["status", "--porcelain"]), "");
    }

    #[test]
    fn a_pull_request_opens_on_its_own_branch_and_keeps_local_commits() {
        let dir = crate::core::tests::TestDir::new();
        let at = |p: &str| dir.0.join(p).to_string_lossy().into_owned();
        std::fs::create_dir_all(at("orbit")).unwrap();
        let run = |cwd: &str, args: &[&str]| {
            let id = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
            let out = Command::new("git").args(id).args(args).current_dir(cwd).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let (bare, seed, repo) = (at("orbit/web.git"), at("seed"), at("repo"));
        run(&at(""), &["init", "-q", "--bare", "-b", "main", &bare]);
        run(&at(""), &["init", "-q", "-b", "main", &seed]);
        run(&seed, &["commit", "-q", "--allow-empty", "-m", "first"]);
        run(&seed, &["push", "-q", &bare, "main"]);
        run(&at(""), &["clone", "-q", &bare, &repo]);
        local_github(&repo, &dir.0);
        run(&seed, &["commit", "-q", "--allow-empty", "-m", "fix"]);
        run(&seed, &["push", "-q", &bare, "HEAD:fix/uploads", "HEAD:refs/pull/42/head"]);
        let fix = run(&seed, &["rev-parse", "HEAD"]);
        let from = |name: &str, fork| BranchFrom { name: name.into(), pull: Some(42), fork, url: "https://github.com/orbit/web/pull/42".into(), ticket: String::new() };

        let pr = Pr { base: "main".into(), url: from("", false).url, ..Default::default() };
        run(&seed, &["push", "-q", &bare, "HEAD~1:refs/heads/next"]);
        assert_eq!(fetch_base(&repo, &Pr { base: "next".into(), ..pr.clone() }).as_deref(), Ok("refs/remotes/origin/next"));
        assert_eq!(run(&repo, &["rev-parse", "origin/next"]), run(&seed, &["rev-parse", "HEAD~1"]));
        for wrong in [Pr { base: "--all".into(), ..pr.clone() }, Pr { base: "a`b".into(), ..pr.clone() }, Pr { base: "gone".into(), ..pr.clone() }, Pr { url: "https://github.com/else/web/pull/1".into(), ..pr }] {
            assert!(fetch_base(&repo, &wrong).is_err(), "{wrong:?}");
        }

        let (path, branch) = add_pull_worktree(&repo, "pr-42", &from("fix/uploads", false)).unwrap();
        assert_eq!((branch.as_str(), run(&path, &["rev-parse", "HEAD"])), ("fix/uploads", fix.clone()));
        assert_eq!(run(&path, &["rev-parse", "--abbrev-ref", "@{u}"]), "origin/fix/uploads");
        assert_eq!(managed_worktree(&repo, &path).as_deref(), Some("fix/uploads"));
        assert!(add_pull_worktree(&repo, "again", &from("fix/uploads", false)).is_err(), "already open in another worktree");
        run(&path, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        let mine = run(&path, &["rev-parse", "HEAD"]);
        remove_worktree(&repo, &path).unwrap();
        let (path, _) = add_pull_worktree(&repo, "pr-42", &from("fix/uploads", false)).unwrap();
        assert_eq!(run(&path, &["rev-parse", "HEAD"]), mine);

        let hook = dir.0.join("hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", at("hooked"))).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        run(&repo, &["config", "core.hooksPath", &at("hooks")]);
        let (path, _) = add_pull_worktree(&repo, &free_name(&repo, "pr-42", "", "ab12"), &from("leo/pr-42", true)).unwrap();
        assert!(path.ends_with("/pr-42-ab12"));
        assert!(!dir.0.join("hooked").exists(), "a pull request's own hook ran");
        assert_eq!(run(&path, &["rev-parse", "HEAD"]), fix);
        let core = dir.core();
        let id = core.new_thread(&core.open_project(&repo), crate::state::Provider::Claude, "default", None);
        let worker = core.new_thread(&core.open_project(&repo), crate::state::Provider::Claude, "default", Some(&id));
        assert!(!core.runs_foreign_code(&worker));
        core.edit(&id, |t| t.cwd = Some(path.clone()));
        assert!(core.runs_foreign_code(&id) && core.runs_foreign_code(&worker));
        remove_worktree(&repo, &path).unwrap();
        restore_worktree(&repo, &path, &fix, "leo/pr-42").unwrap();
        assert!(!dir.0.join("hooked").exists(), "a pull request's own hook ran when its worktree came back");
        assert!(add_worktree_from(&repo, "on-fork", "leo/", Some("leo/pr-42"), true).unwrap_err().contains("guard"));
        assert_eq!(run(&repo, &["config", "branch.leo/pr-42.merge"]), "refs/pull/42/head");
        assert!(add_pull_worktree(&repo, "pr-43", &from("fix/uploads", true)).is_err(), "a fork's branch always carries leo's own name");
        std::fs::create_dir_all(at("notorbit")).unwrap();
        let evil = at("notorbit/web.git");
        run(&at(""), &["init", "-q", "--bare", &evil]);
        run(&seed, &["commit", "-q", "--allow-empty", "-m", "evil"]);
        run(&seed, &["push", "-q", &evil, "HEAD:refs/heads/fix/other"]);
        run(&seed, &["push", "-q", &bare, "HEAD~1:refs/heads/fix/other"]);
        run(&repo, &["remote", "add", "aaa", &evil]);
        let (path, _) = add_pull_worktree(&repo, "other", &from("fix/other", false)).unwrap();
        assert_eq!(run(&path, &["rev-parse", "HEAD"]), fix, "taken from the wrong remote");
        for bad in ["--upload-pack=x", "a b", "a..b", ""] {
            assert!(add_pull_worktree(&repo, "bad", &from(bad, false)).is_err(), "{bad:?}");
        }
        assert_eq!(free_name(&repo, "57-login-loops", "leo/", "ab12"), "57-login-loops");
    }
}

const CLONE_TIMEOUT: Duration = Duration::from_secs(600);

pub fn folder_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    let bad = name.is_empty() || name.len() > 100 || name.starts_with(['-', '.'])
        || name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'));
    if bad { Err("Use a plain folder name, without slashes or a leading dot or dash".into()) } else { Ok(name) }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Url(String),
    GitHub(String),
}

fn pasted_address(input: &str) -> &str {
    let text = input.trim();
    let text = text.strip_prefix("$ ").unwrap_or(text);
    let address = match text.strip_prefix("git clone ").or_else(|| text.strip_prefix("gh repo clone ")) {
        Some(rest) => {
            let words = || rest.split_whitespace().map(|word| word.trim_matches(['"', '\'', '<', '>'])).filter(|word| !word.starts_with('-'));
            words().find(|word| word.contains("://") || word.contains('@') && word.contains(':') || word.starts_with("github.com/"))
                .or_else(|| words().find(|word| word.contains('/')))
                .unwrap_or_default()
        }
        None => text,
    };
    address.trim_matches(['"', '\'', '<', '>'])
}

fn github_path(address: &str) -> Option<&str> {
    ["https://github.com/", "http://github.com/", "https://www.github.com/", "github.com/", "www.github.com/"]
        .iter()
        .find_map(|prefix| address.strip_prefix(prefix))
}

fn github_repository(path: &str) -> &str {
    let path = path.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
    let end = path.match_indices('/').nth(1).map_or(path.len(), |(at, _)| at);
    &path[..end]
}

pub fn pasted_source(input: &str) -> Option<Result<(Source, String), String>> {
    let text = input.trim();
    let text = text.strip_prefix("$ ").unwrap_or(text);
    let address = pasted_address(text);
    if text.starts_with("gh repo clone ") || github_path(address).is_some() {
        return Some(github_source(input));
    }
    let link = text.starts_with("git clone ") || address.contains("://") || address.starts_with("git@") || url_source(input).is_ok();
    link.then(|| url_source(input))
}

pub fn url_source(input: &str) -> Result<(Source, String), String> {
    let address = pasted_address(input);
    let url = match github_path(address) {
        Some(path) => format!("https://github.com/{}", github_repository(path)),
        None => address.to_string(),
    };
    let url = url.as_str();
    let plain = !url.starts_with('-') && !url.contains("::") && !url.chars().any(|c| c.is_control() || c.is_whitespace());
    let remote = ["https://", "ssh://"].iter().any(|scheme| url.strip_prefix(scheme).is_some_and(|rest| !rest.is_empty() && !rest.starts_with('-')));
    let scp = !url.contains("://") && url.split_once(':').is_some_and(|(host, path)| {
        host.split_once('@').is_some_and(|(user, host)| {
            let word = |s: &str| !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
            word(user) && word(host) && !path.is_empty()
        })
    });
    if !plain || !(remote || scp) {
        return Err("Enter an https:// or ssh:// address, or user@host:path".into());
    }
    let last = url.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or_default();
    let name = folder_name(last.strip_suffix(".git").unwrap_or(last))?.to_string();
    Ok((Source::Url(url.to_string()), name))
}

pub fn github_part(s: &str) -> bool {
    !s.is_empty() && !s.starts_with(['-', '.']) && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

pub fn github_source(input: &str) -> Result<(Source, String), String> {
    let address = pasted_address(input);
    let web = github_path(address).or_else(|| ["git@github.com:", "ssh://git@github.com/"].iter().find_map(|prefix| address.strip_prefix(prefix)));
    let text = web.map_or_else(|| address.trim_end_matches('/'), github_repository);
    let text = text.strip_suffix(".git").unwrap_or(text);
    match text.split_once('/') {
        Some((owner, name)) if github_part(owner) && github_part(name) => Ok((Source::GitHub(text.to_string()), folder_name(name)?.to_string())),
        _ => Err("Enter a repository as owner/name".into()),
    }
}

fn into_new_folder(dest: &Path, fill: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    std::fs::create_dir(dest).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("{} already exists", dest.display()),
        _ => format!("Could not create {}: {e}", dest.display()),
    })?;
    fill().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(dest);
    })
}

pub const CANCELLED: &str = "Cancelled";

#[derive(Default)]
pub struct Progress {
    cancel: std::sync::atomic::AtomicBool,
    line: std::sync::Mutex<String>,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn line(&self) -> String {
        self.line.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn hear(mut from: impl Read, progress: &Progress, said: &std::sync::Mutex<Vec<String>>) {
    let (mut buffer, mut line) = ([0; 4096], Vec::new());
    let finish = |line: &mut Vec<u8>| {
        let text = String::from_utf8_lossy(line).trim().to_string();
        line.clear();
        if text.is_empty() {
            return;
        }
        progress.line.lock().unwrap_or_else(|e| e.into_inner()).clone_from(&text);
        let mut said = said.lock().unwrap_or_else(|e| e.into_inner());
        if said.len() == 20 {
            said.remove(0);
        }
        said.push(text);
    };
    while let Ok(read @ 1..) = from.read(&mut buffer) {
        for &byte in &buffer[..read] {
            if byte == b'\r' || byte == b'\n' {
                finish(&mut line);
            } else if line.len() < 400 {
                line.push(byte);
            }
        }
    }
    finish(&mut line);
}

fn reason(said: &[String]) -> String {
    let causes: Vec<&str> = said.iter().map(String::as_str).filter(|l| ["fatal:", "error:", "ERROR:"].iter().any(|mark| l.starts_with(mark))).collect();
    if causes.is_empty() {
        said[said.len().saturating_sub(3)..].join("\n")
    } else {
        causes.join("\n")
    }
}

fn run_setup(mut command: Command, progress: &std::sync::Arc<Progress>) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    command.env("PATH", crate::env::login_path()).env("GIT_TERMINAL_PROMPT", "0").env("GH_PROMPT_DISABLED", "1");
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).process_group(0);
    let mut child = command.spawn().map_err(|e| format!("Could not run {}: {e}", command.get_program().to_string_lossy()))?;
    let stderr = child.stderr.take().expect("stderr is piped");
    let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let reader = std::thread::spawn({
        let (progress, said) = (progress.clone(), said.clone());
        move || hear(stderr, &progress, &said)
    });
    let end = Instant::now() + CLONE_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        let cancelled = progress.cancel.load(std::sync::atomic::Ordering::Relaxed);
        if cancelled || Instant::now() >= end {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
            return Err(if cancelled { CANCELLED.into() } else { "Timed out after 10 minutes".into() });
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let grace = Instant::now() + Duration::from_millis(500);
    while !reader.is_finished() && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(2));
    }
    if status.success() {
        return Ok(());
    }
    Err(reason(&said.lock().unwrap_or_else(|e| e.into_inner())))
}

fn gh_signed_in() -> bool {
    let mut command = Command::new("gh");
    command.args(["auth", "status", "--hostname", "github.com"]).env("PATH", crate::env::login_path()).env("GH_PROMPT_DISABLED", "1");
    crate::env::run_capped(&mut command, READ_TIMEOUT, 1 << 14).is_ok_and(|(status, _, _)| status.success())
}

pub fn clone_project(source: &Source, dest: &Path, progress: &std::sync::Arc<Progress>) -> Result<(), String> {
    into_new_folder(dest, || {
        let mut command;
        match source {
            Source::GitHub(slug) if gh_signed_in() => {
                command = Command::new("gh");
                command.args(["repo", "clone", slug]).arg(dest).args(["--", "--progress"]);
            }
            _ => {
                let url = match source {
                    Source::GitHub(slug) => format!("https://github.com/{slug}.git"),
                    Source::Url(url) => url.clone(),
                };
                command = Command::new("git");
                command.args(["-c", "protocol.ext.allow=never", "clone", "--progress", "--"]).arg(url).arg(dest);
            }
        }
        run_setup(command, progress)
    })
}

pub fn new_project(dest: &Path, progress: &std::sync::Arc<Progress>) -> Result<(), String> {
    into_new_folder(dest, || {
        let mut command = Command::new("git");
        command.args(["init", "-q", "--"]).arg(dest);
        run_setup(command, progress)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use std::path::PathBuf;

    fn repo(dir: &TestDir) -> PathBuf {
        let path = PathBuf::from(dir.file("scratch", b"")).with_file_name("repo");
        std::fs::create_dir(&path).unwrap();
        let cwd = path.to_str().unwrap();
        git(cwd, &["init", "-q", "--template="]).unwrap();
        for (key, value) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgSign", "false"), ("core.hooksPath", "/dev/null")] {
            git(cwd, &["config", "--local", key, value]).unwrap();
        }
        path
    }

    fn places(found: &Found) -> Vec<(&str, usize, &str)> {
        found.hits.iter().map(|hit| (hit.path.as_str(), hit.line, hit.text.as_str())).collect()
    }

    #[test]
    fn words_are_found_as_plain_text_and_ignored_files_are_skipped() {
        let dir = TestDir::new();
        let path = repo(&dir);
        let cwd = path.to_str().unwrap();
        for (key, value) in [("grep.column", "true"), ("grep.lineNumber", "false"), ("grep.fullName", "true"), ("grep.patternType", "perl"), ("color.ui", "always"), ("grep.heading", "true")] {
            git(cwd, &["config", "--local", key, value]).unwrap();
        }
        std::fs::create_dir(path.join("sub dir")).unwrap();
        std::fs::write(path.join(".gitignore"), "hidden.txt\n").unwrap();
        std::fs::write(path.join("a.txt"), "one\nrun --HELP now\n\"$(x) `id` a.c\nabc\n").unwrap();
        std::fs::write(path.join("sub dir/b:1.txt"), "x --help").unwrap();
        std::fs::write(path.join("hidden.txt"), "--help\n").unwrap();
        std::fs::write(path.join("data.bin"), b"--help\0\n").unwrap();
        git(cwd, &["add", "a.txt"]).unwrap();
        let look = |root: &str, words: &str| grep(root, words, READ_TIMEOUT, &AtomicBool::new(false));

        let found = look(cwd, "--help");
        assert_eq!((places(&found), found.more), (vec![("a.txt", 2, "run --HELP now"), ("sub dir/b:1.txt", 1, "x --help")], false));
        assert_eq!(places(&look(cwd, "\"$(x) `id`")), [("a.txt", 3, "\"$(x) `id` a.c")]);
        assert_eq!(places(&look(cwd, "a.c")), [("a.txt", 3, "\"$(x) `id` a.c")], "a dot is a dot");
        assert_eq!(places(&look(path.join("sub dir").to_str().unwrap(), "--help")), [("b:1.txt", 1, "x --help")]);
        assert_eq!(look(cwd, "--no-index"), Found::default());
    }

    #[test]
    fn a_folder_without_git_is_searched_too() {
        let dir = TestDir::new();
        let root = dir.0.join("plain");
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("a.md"), "first\nRun --Help\n").unwrap();
        std::fs::write(root.join("node_modules/b.js"), "--help\n").unwrap();
        std::fs::write(dir.0.join("outside.md"), "--help\n").unwrap();
        std::os::unix::fs::symlink(dir.0.join("outside.md"), root.join("link.md")).unwrap();
        let found = grep_files(root.to_str().unwrap(), "--help", READ_TIMEOUT, &AtomicBool::new(false));
        assert_eq!((places(&found), found.more), (vec![("a.md", 2, "Run --Help")], false));
        let stopped = grep_files(root.to_str().unwrap(), "--help", READ_TIMEOUT, &AtomicBool::new(true));
        assert_eq!(stopped, Found { hits: vec![], more: true });
    }

    #[test]
    fn a_search_stops_at_its_limits_and_says_there_is_more() {
        let lines = |file: usize, count: usize| (1..=count).map(|n| format!("f{file}\0{n}\0word\n")).collect::<String>();
        let found = grep_hits(format!("{}{}", lines(1, 21), lines(2, 3)).as_bytes());
        assert_eq!((found.hits.len(), found.more, found.hits[20].path.as_str()), (23, true, "f2"));
        let exact = grep_hits((0..25).map(|file| lines(file, 20)).collect::<String>().as_bytes());
        assert_eq!((exact.hits.len(), exact.more), (500, false));
        let over = grep_hits((0..26).map(|file| lines(file, 20)).collect::<String>().as_bytes());
        assert_eq!((over.hits.len(), over.more), (500, true));
        assert_eq!(places(&grep_hits(b"old\x0012:text\ncut\x003\x00half")), [("old", 12, "text")]);
    }

    #[test]
    fn a_long_line_is_cut_around_the_word() {
        assert_eq!(around("\t let Word = 1;", "word"), ("let Word = 1;".into(), Some(4..8)));
        let (text, word) = around(&format!("{}é needle {}", "a".repeat(90), "b".repeat(900)), "NEEDLE");
        assert_eq!((text.chars().count(), &text[word.unwrap()]), (201, "needle"));
        assert!(text.starts_with("…a"));
        assert_eq!(around("İ word", "word"), ("İ word".into(), None));
    }

    #[cfg(unix)]
    #[test]
    fn linked_instruction_folders_and_devices_outside_the_repository_are_not_read() {
        let dir = crate::core::tests::TestDir::new();
        let (repo, outside) = (dir.0.join("repo"), dir.0.join("outside"));
        for folder in [&repo, &outside] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(outside.join("CLAUDE.md"), "@../repo/secret.md").unwrap();
        std::os::unix::fs::symlink(&outside, repo.join(".claude")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", repo.join("AGENTS.md")).unwrap();
        let found = loaded_files(&repo, std::iter::empty());
        let repo = repo.canonicalize().unwrap();
        assert!(found.contains(&repo.join(".claude")) && found.contains(&repo.join("AGENTS.md")));
        assert!(!found.contains(&repo.join("secret.md")));
    }

    #[test]
    fn reading_changes_runs_the_persons_filters_but_not_the_repositorys() {
        let dir = TestDir::new();
        let path = repo(&dir);
        let cwd = path.to_str().unwrap();
        committed(&path, &[(".gitattributes", b"*.x filter=a=b\n*.y filter=mine\n"), ("f.x", b"old\n"), ("f.y", b"old\n")]);
        let ran = |name: &str| dir.0.join(name).exists();
        let clean = |name: &str| format!("touch '{}'; cat", dir.0.join(name).display());
        for (key, value) in [("filter.a=b.clean", clean("theirs")), ("filter.a=b.required", "true".into()), ("filter.mine.clean", clean("swapped")), ("lfs.extension.e.clean", clean("theirs"))] {
            git(cwd, &["config", "--local", key, &value]).unwrap();
        }
        let personal = dir.file("personal", b"");
        git(cwd, &["config", "--file", &personal, "filter.mine.clean", &clean("mine")]).unwrap();
        for name in ["f.x", "f.y"] {
            std::fs::write(path.join(name), "new\n").unwrap();
        }
        let mut read = Command::new("git");
        read.env("GIT_CONFIG_GLOBAL", &personal);
        personal_filters(&mut read, cwd, None, READ_TIMEOUT).unwrap();
        assert!(read.get_envs().any(|(_, value)| value == Some("cat".as_ref())), "the Git LFS extension is switched off");
        assert!(read.args(["diff"]).current_dir(cwd).output().unwrap().status.success());
        assert!(!ran("theirs") && !ran("swapped"), "the repository's filter ran");

        assert_eq!(changes(cwd).unwrap().len(), 2);
        assert_eq!(crate::git_log::uncommitted(cwd), Some(2));
        diff_bytes(cwd, &["HEAD"], &[], READ_TIMEOUT).unwrap();
        assert!(!ran("theirs") && !ran("swapped"), "the repository's filter ran");
    }

    #[test]
    fn a_repos_state_lists_what_changed_since_its_last_commit() {
        let dir = TestDir::new();
        let path = repo(&dir);
        let cwd = committed(&path, &[("a.txt", b"one\ntwo\n"), ("gone.txt", b"x\n")]);
        assert!(repo_state(&cwd).files.is_empty());
        std::fs::write(path.join("a.txt"), "one\n2\n3\n").unwrap();
        std::fs::remove_file(path.join("gone.txt")).unwrap();
        std::fs::write(path.join("b c.txt"), "new\n").unwrap();
        git(&cwd, &["add", "b c.txt"]).unwrap();
        std::fs::write(path.join("d.txt"), "new\nnew\n").unwrap();
        let state = repo_state(&cwd);
        let files: Vec<_> = state.files.iter().map(|(path, status)| (path.as_str(), *status)).collect();
        assert_eq!(files, [("a.txt", 'M'), ("b c.txt", 'A'), ("gone.txt", 'D'), ("d.txt", 'A')]);
        assert_eq!((state.added, state.removed), (5, 2));
        assert!(state.changed_at.is_some());
    }

    fn initial_commit(cwd: &str) {
        git(cwd, &["commit", "-q", "--allow-empty", "-m", "init"]).unwrap();
    }

    fn committed(dir: &Path, files: &[(&str, &[u8])]) -> String {
        let cwd = dir.to_str().unwrap().to_owned();
        for (path, bytes) in files {
            std::fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            std::fs::write(dir.join(path), bytes).unwrap();
        }
        git(&cwd, &["add", "-A"]).unwrap();
        git(&cwd, &["commit", "-qm", "init"]).unwrap();
        cwd
    }

    fn target(view: &ChangeView, path: &str, staged: bool, hunk: usize) -> Target {
        let list = if staged { &view.staged } else { &view.files };
        let file = list.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} is not listed"));
        let hunk = file.hunks.get(hunk).filter(|h| !h.is_empty()).cloned();
        assert!(hunk.is_some(), "{path} offers no hunk: {:?}", file.note);
        Target { root: view.root.clone(), path: path.into(), renamed_from: file.renamed_from.clone(), staged, hunk, seen: file.seen.clone() }
    }

    fn whole_file(view: &ChangeView, path: &str, staged: bool) -> Target {
        let list = if staged { &view.staged } else { &view.files };
        let file = list.iter().find(|f| f.path == path).unwrap();
        Target { root: view.root.clone(), path: path.into(), renamed_from: file.renamed_from.clone(), staged, hunk: None, seen: file.seen.clone() }
    }

    fn two_hunks(a: &str, b: &str, end: &str) -> Vec<u8> {
        let mut lines: Vec<String> = (0..20).map(|n| format!("line {n}")).collect();
        lines[1] = a.into();
        lines[18] = b.into();
        (lines.join(end) + end).into_bytes()
    }

    #[test]
    fn hunks_stage_unstage_discard_and_undo_one_at_a_time() {
        for (name, end) in [("plain.txt", "\n"), ("with space [1] é\"q.txt", "\r\n")] {
            let temp = TestDir::new();
            let dir = repo(&temp);
            let original = two_hunks("line 1", "line 18", end);
            let edited = two_hunks("first", "second", end);
            let cwd = committed(&dir, &[(name, &original)]);
            std::fs::write(dir.join(name), &edited).unwrap();
            let disk = || std::fs::read(dir.join(name)).unwrap();
            let index = || git(&cwd, &["show", &format!(":{name}")]).unwrap().into_bytes();
            let view = || review_view(&cwd, None).unwrap();

            let before = view();
            assert_eq!((before.staged.len(), before.files[0].hunks.len()), (0, 2));
            assert!(review(&target(&before, name, false, 0), Move::Stage).unwrap().is_none());
            assert_eq!(index(), two_hunks("first", "line 18", end));
            assert_eq!(disk(), edited);

            let split = view();
            assert_eq!((split.staged[0].added, split.files[0].added), (1, 1));
            review(&target(&split, name, true, 0), Move::Unstage).unwrap();
            assert_eq!((index(), disk()), (original.clone(), edited.clone()));

            let undo = review(&target(&view(), name, false, 1), Move::Discard).unwrap().unwrap();
            assert_eq!(disk(), two_hunks("first", "line 18", end));
            assert_eq!(index(), original);
            undo_discard(&before.root, name, &undo).unwrap();
            assert_eq!(disk(), edited);
        }
    }

    #[test]
    fn a_stale_hunk_changes_nothing() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", &two_hunks("line 1", "line 18", "\n"))]);
        std::fs::write(dir.join("a.txt"), two_hunks("first", "second", "\n")).unwrap();
        let shown = review_view(&cwd, None).unwrap();
        let moved = two_hunks("agent", "second", "\n");
        std::fs::write(dir.join("a.txt"), &moved).unwrap();
        for action in [Move::Stage, Move::Discard] {
            assert!(review(&target(&shown, "a.txt", false, 0), action).unwrap_err().contains("Nothing was changed"));
        }
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), moved);
        assert!(git(&cwd, &["diff", "--cached", "--name-only"]).unwrap().is_empty());
        review(&target(&shown, "a.txt", false, 1), Move::Stage).unwrap();
    }

    #[test]
    fn a_missing_final_newline_and_a_deletion_survive_stage_and_discard() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("nonl.txt", b"one\ntwo"), ("gone.txt", b"bye\n")]);
        std::fs::write(dir.join("nonl.txt"), "one\nthree").unwrap();
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        let view = || review_view(&cwd, None).unwrap();

        let undo = review(&target(&view(), "gone.txt", false, 0), Move::Discard).unwrap().unwrap();
        assert_eq!(std::fs::read(dir.join("gone.txt")).unwrap(), b"bye\n");
        undo_discard(&view().root, "gone.txt", &undo).unwrap();
        assert!(!dir.join("gone.txt").exists());

        review(&target(&view(), "nonl.txt", false, 0), Move::Stage).unwrap();
        assert_eq!(git(&cwd, &["show", ":nonl.txt"]).unwrap(), "one\nthree");
        review(&target(&view(), "gone.txt", false, 0), Move::Stage).unwrap();
        assert_eq!(git(&cwd, &["diff", "--cached", "--name-status"]).unwrap(), "D\tgone.txt\nM\tnonl.txt\n");
        review(&target(&view(), "gone.txt", true, 0), Move::Unstage).unwrap();
        assert_eq!(git(&cwd, &["diff", "--cached", "--name-status"]).unwrap(), "M\tnonl.txt\n");
    }

    #[test]
    fn a_staged_hunk_is_discarded_only_when_nothing_unstaged_is_in_the_way() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let original = two_hunks("line 1", "line 18", "\n");
        let cwd = committed(&dir, &[("a.txt", &original)]);
        std::fs::write(dir.join("a.txt"), two_hunks("first", "second", "\n")).unwrap();
        let view = || review_view(&cwd, None).unwrap();
        review(&target(&view(), "a.txt", false, 0), Move::Stage).unwrap();
        assert!(review(&target(&view(), "a.txt", true, 0), Move::Discard).is_err());
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), two_hunks("first", "second", "\n"));
        assert_eq!(git(&cwd, &["show", ":a.txt"]).unwrap().into_bytes(), two_hunks("first", "line 18", "\n"));

        review(&target(&view(), "a.txt", false, 0), Move::Stage).unwrap();
        let undo = review(&target(&view(), "a.txt", true, 1), Move::Discard).unwrap().unwrap();
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), two_hunks("first", "line 18", "\n"));
        undo_discard(&view().root, "a.txt", &undo).unwrap();
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), two_hunks("first", "second", "\n"));
        assert_eq!(git(&cwd, &["show", ":a.txt"]).unwrap().into_bytes(), two_hunks("first", "second", "\n"));
    }

    #[test]
    fn new_binary_and_renamed_files_move_whole_and_a_subfolder_project_reaches_them() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("sub/keep.txt", b"k\n"), ("old name.txt", b"same\nsame\nsame\n"), ("b.bin", b"\0one")]);
        std::fs::write(dir.join("new file.sh"), "echo hi").unwrap();
        std::fs::set_permissions(dir.join("new file.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("b.bin"), b"\0two").unwrap();
        git(&cwd, &["mv", "old name.txt", "new name.txt"]).unwrap();
        let sub = dir.join("sub");
        let view = || review_view(sub.to_str().unwrap(), None).unwrap();

        let first = view();
        let listed = |files: &[FileChange]| files.iter().map(|f| (f.status, f.path.clone(), f.hunks.len(), f.note)).collect::<Vec<_>>();
        assert_eq!(listed(&first.staged), [('R', "new name.txt".into(), 0, None)]);
        assert_eq!(listed(&first.files), [('M', "b.bin".into(), 0, Some(BINARY_NOTE)), ('A', "new file.sh".into(), 0, None)]);

        let undo = review(&whole_file(&first, "new file.sh", false), Move::Discard).unwrap().unwrap();
        assert!(!dir.join("new file.sh").exists());
        undo_discard(&first.root, "new file.sh", &undo).unwrap();
        assert_eq!(std::fs::read(dir.join("new file.sh")).unwrap(), b"echo hi");
        assert_eq!(std::fs::metadata(dir.join("new file.sh")).unwrap().permissions().mode() & 0o777, 0o755);
        let undo = review(&whole_file(&first, "b.bin", false), Move::Discard).unwrap().unwrap();
        assert_eq!(std::fs::read(dir.join("b.bin")).unwrap(), b"\0one");
        undo_discard(&first.root, "b.bin", &undo).unwrap();
        assert_eq!(std::fs::read(dir.join("b.bin")).unwrap(), b"\0two");

        review(&whole_file(&view(), "new file.sh", false), Move::Stage).unwrap();
        review(&whole_file(&view(), "new name.txt", true), Move::Unstage).unwrap();
        assert_eq!(git(&cwd, &["diff", "--cached", "--name-status"]).unwrap(), "A\tnew file.sh\n");
        review(&whole_file(&view(), "new file.sh", true), Move::Unstage).unwrap();
        assert!(git(&cwd, &["diff", "--cached", "--name-only"]).unwrap().is_empty());
        assert_eq!(std::fs::read(dir.join("new file.sh")).unwrap(), b"echo hi");
    }

    #[test]
    fn an_undo_that_no_longer_fits_keeps_the_discarded_text() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", b"one\n")]);
        std::fs::write(dir.join("a.txt"), "mine\n").unwrap();
        let view = review_view(&cwd, None).unwrap();
        let undo = review(&target(&view, "a.txt", false, 0), Move::Discard).unwrap().unwrap();
        std::fs::write(dir.join("a.txt"), "theirs\n").unwrap();
        let error = undo_discard(&view.root, "a.txt", &undo).unwrap_err();
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"theirs\n");
        let saved = std::fs::read_dir(dir.join(".git")).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("leo-discarded-")).unwrap();
        assert!(std::fs::read_to_string(saved.path()).unwrap().contains("+mine"), "{error}");
    }

    #[test]
    fn a_hunk_cut_off_by_the_size_cap_offers_no_action() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", b"a\n"), ("big.txt", b"b\n"), ("z.txt", b"z\n")]);
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        std::fs::write(dir.join("big.txt"), "x\n".repeat(700_000)).unwrap();
        std::fs::write(dir.join("z.txt"), "changed\n").unwrap();
        let view = review_view(&cwd, None).unwrap();
        let offered: Vec<_> = view.files.iter().map(|f| (f.path.as_str(), f.hunks.iter().filter(|h| !h.is_empty()).count(), f.note)).collect();
        assert_eq!(offered, [("a.txt", 1, None), ("big.txt", 0, Some(CUT_NOTE)), ("z.txt", 0, Some(CUT_NOTE))]);
    }

    #[test]
    fn a_viewed_key_follows_the_change_from_new_to_staged_to_committed() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", b"one\ntwo\n")]);
        let long = "line\n".repeat(900);
        let picture = b"\x89PNG\0\x01".as_slice();
        for (name, bytes) in [("a.txt", b"one\nTWO\n".as_slice()), ("crlf.txt", b"a\r\nb"), ("empty.txt", b""), ("long.txt", long.as_bytes()), ("pic.png", picture)] {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let keys = |files: &[FileChange]| files.iter().map(|f| (f.path.clone(), f.viewed.clone())).collect::<BTreeMap<_, _>>();
        let new = keys(&review_view(&cwd, None).unwrap().files);
        assert_eq!(new.len(), 5);
        assert!(new.values().all(|key| key.len() == 16), "{new:?}");
        git(&cwd, &["add", "-A"]).unwrap();
        let view = review_view(&cwd, None).unwrap();
        assert_eq!(keys(&view.staged), new);
        git(&cwd, &["commit", "-qm", "all"]).unwrap();
        let mut pull = parse_diff(&git(&cwd, &["diff", "HEAD~1", "HEAD", "-U3", "--src-prefix=a/", "--dst-prefix=b/"]).unwrap());
        crate::viewed::stamp(&repo_identity(&cwd), &mut pull);
        assert_eq!(keys(&pull), new);
    }

    #[test]
    fn a_viewed_key_changes_with_any_byte_and_not_with_line_numbers() {
        let key = |diff: &str| {
            let mut files = parse_diff(diff);
            crate::viewed::stamp("repo", &mut files);
            files.remove(0).viewed
        };
        let diff = |at: usize, line: &str, end: &str| format!("diff --git a/x b/x\nindex 1111111..2222222 100644\n--- a/x\n+++ b/x\n@@ -{at},2 +{at},2 @@ fn a()\n ctx\n-old\n+{line}\n{end}");
        let first = key(&diff(4, "new", ""));
        assert_eq!(first, key(&diff(90, "new", "")));
        for other in [diff(4, "  new", ""), diff(4, "new ", ""), diff(4, "new\r", ""), diff(4, "new", "\\ No newline at end of file\n")] {
            assert_ne!(first, key(&other), "{other}");
        }
        let binary = |id: &str| key(&format!("diff --git a/p.png b/p.png\nindex 1111111..{id} 100644\nBinary files a/p.png and b/p.png differ\n"));
        assert_ne!(binary("2222222"), binary("3333333"));
        assert_eq!(key("diff --git a/p.png b/p.png\nBinary files a/p.png and b/p.png differ\n"), "", "an unknown change cannot be ticked");
    }

    #[test]
    fn both_versions_of_a_picture_are_read_from_where_they_live() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.png", b"\x89PNG\0one\nend"), ("gone.png", b"\x89PNG\0gone")]);
        let read = |f: &FileChange, disk| {
            let [before, after] = versions(&f.blob).unwrap();
            [(before, false), (after, disk)].map(|(id, disk)| id.map(|id| version_bytes(&cwd, &f.path, id, disk, 1 << 20).unwrap().bytes))
        };
        std::fs::write(dir.join("a.png"), b"\x89PNG\0staged").unwrap();
        git(&cwd, &["add", "-A"]).unwrap();
        std::fs::write(dir.join("a.png"), b"\x89PNG\0disk").unwrap();
        std::fs::write(dir.join("new.png"), b"\x89PNG\0new").unwrap();
        std::fs::remove_file(dir.join("gone.png")).unwrap();
        let view = review_view(&cwd, None).unwrap();
        let some = |bytes: &[u8]| Some(bytes.to_vec());
        assert_eq!(read(&view.staged[0], false), [some(b"\x89PNG\0one\nend"), some(b"\x89PNG\0staged")]);
        let paths: Vec<_> = view.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.png", "gone.png", "new.png"]);
        assert_eq!(read(&view.files[0], true), [some(b"\x89PNG\0staged"), some(b"\x89PNG\0disk")]);
        assert_eq!(read(&view.files[1], true), [some(b"\x89PNG\0gone"), None]);
        assert_eq!(read(&view.files[2], true), [None, some(b"\x89PNG\0new")]);

        let id = versions(&view.staged[0].blob).unwrap()[0].unwrap();
        let large = version_bytes(&cwd, "a.png", id, false, 4).unwrap();
        assert_eq!(large.size, 12, "a version over the limit still tells its size");
        assert!(version_bytes(&cwd, "a.png", "1234567", false, 1 << 20).is_none());
        assert!(version_bytes(&cwd, "a.png", "--textconv", false, 1 << 20).is_none());
        std::fs::remove_file(dir.join("new.png")).unwrap();
        std::os::unix::fs::symlink(dir.join("a.png"), dir.join("new.png")).unwrap();
        assert!(version_bytes(&cwd, "new.png", "1234567", true, 1 << 20).is_none(), "a link is not followed");
    }

    #[test]
    fn a_change_past_the_size_cap_still_gets_a_new_viewed_key() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("big.txt", b"b\n"), ("z.txt", b"z\n")]);
        let big = "x\n".repeat(700_000);
        let write = |end: &str| {
            std::fs::write(dir.join("big.txt"), format!("{big}{end}\n")).unwrap();
            std::fs::write(dir.join("z.txt"), format!("{end}\n")).unwrap();
        };
        let keys = |staged: bool| {
            let view = review_view(&cwd, None).unwrap();
            let files = if staged { view.staged } else { view.files };
            files.into_iter().map(|f| f.viewed).collect::<Vec<_>>()
        };
        for staged in [false, true] {
            let shown = |end: &str| {
                write(end);
                if staged {
                    git(&cwd, &["add", "-A"]).unwrap();
                }
                keys(staged)
            };
            let (before, after) = (shown("first"), shown("other"));
            assert!(before.len() == 2 && before.iter().all(|key| !key.is_empty()), "{before:?}");
            assert!(before[0] != after[0] && before[1] != after[1]);
        }
    }

    #[test]
    fn a_staged_commit_takes_only_the_index_and_only_the_one_that_was_shown() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", &two_hunks("line 1", "line 18", "\n")), ("b.txt", b"b\n")]);
        std::fs::write(dir.join("a.txt"), two_hunks("first", "second", "\n")).unwrap();
        std::fs::write(dir.join("b.txt"), "edited\n").unwrap();
        let view = || review_view(&cwd, None).unwrap();
        review(&target(&view(), "a.txt", false, 0), Move::Stage).unwrap();
        let shown = view();
        git(&cwd, &["add", "b.txt"]).unwrap();
        assert!(commit_staged(&shown.root, "partial", &shown.index, true).unwrap_err().contains("moved"));
        git(&cwd, &["reset", "-q", "--", "b.txt"]).unwrap();
        assert!(commit_staged(&shown.root, "partial", &shown.index, true).unwrap().ends_with(" partial"));
        assert_eq!(git(&cwd, &["show", "HEAD:a.txt"]).unwrap().into_bytes(), two_hunks("first", "line 18", "\n"));
        assert_eq!(git(&cwd, &["show", "HEAD:b.txt"]).unwrap(), "b\n");
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), two_hunks("first", "second", "\n"));
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "edited\n");
    }

    #[test]
    fn a_thread_view_acts_only_on_files_still_as_the_thread_left_them() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", &two_hunks("line 1", "line 18", "\n")), ("b.txt", b"b\n")]);
        let before = snapshot(&cwd, READ_TIMEOUT).unwrap();
        std::fs::write(dir.join("a.txt"), two_hunks("first", "second", "\n")).unwrap();
        std::fs::write(dir.join("b.txt"), "agent\n").unwrap();
        let after = snapshot(&cwd, READ_TIMEOUT).unwrap();
        std::fs::write(dir.join("b.txt"), "mine\n").unwrap();
        let mut trees: BTreeMap<_, _> =
            ["a.txt", "b.txt"].map(|p| (p.to_owned(), (before.clone(), after.clone()))).into_iter().collect();
        let view = |trees: &BTreeMap<String, (String, String)>| {
            review_view(&cwd, Some(thread_changes(&cwd, trees, Some(&before), &[]).unwrap())).unwrap()
        };
        let first = view(&trees);
        assert_eq!(first.files.iter().map(|f| (f.path.as_str(), f.live)).collect::<Vec<_>>(), [("a.txt", true), ("b.txt", false)]);
        let discarded = review(&target(&first, "a.txt", false, 0), Move::Discard).unwrap().unwrap();
        let left = std::fs::read(dir.join("a.txt")).unwrap();
        let expected = reviewed_tree(&first.root, &after, "a.txt").unwrap();
        std::fs::write(dir.join("a.txt"), "agent, meanwhile\n").unwrap();
        trees.get_mut("a.txt").unwrap().1 = tree_without(&first.root, &after, "a.txt", &discarded).unwrap();
        assert_eq!(trees["a.txt"].1, expected);
        std::fs::write(dir.join("a.txt"), left).unwrap();
        let second = view(&trees);
        assert_eq!(second.committable, ["a.txt"]);
        assert_eq!(second.files.iter().find(|f| f.path == "a.txt").map(|f| (f.live, f.added)), Some((true, 1)));

        review(&target(&second, "a.txt", false, 0), Move::Stage).unwrap();
        std::fs::write(dir.join("a.txt"), two_hunks("line 1", "outside", "\n")).unwrap();
        let third = view(&trees);
        assert_eq!(third.files.iter().find(|f| f.path == "a.txt").map(|f| f.live), Some(false));
    }

    #[test]
    fn a_dirty_submodule_offers_nothing_until_its_commit_moves() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let sub = dir.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let inner = sub.to_str().unwrap();
        git(inner, &["init", "-q", "--template="]).unwrap();
        for (key, value) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgSign", "false"), ("core.hooksPath", "/dev/null")] {
            git(inner, &["config", "--local", key, value]).unwrap();
        }
        committed(&sub, &[("f", b"a\n")]);
        let cwd = committed(&dir, &[("top", b"t\n")]);
        let shown = || {
            let file = review_view(&cwd, None).unwrap().files.into_iter().find(|f| f.path == "sub").unwrap();
            (file.live, file.note)
        };
        let blocked = (false, Some("Commit the changes inside the submodule first"));
        std::fs::write(sub.join("f"), "dirty\n").unwrap();
        assert_eq!(shown(), blocked);
        std::fs::write(sub.join("f"), "a\n").unwrap();
        std::fs::write(sub.join("untracked"), "u\n").unwrap();
        assert_eq!(shown(), blocked);
        git(inner, &["add", "-A"]).unwrap();
        git(inner, &["commit", "-qm", "next"]).unwrap();
        assert!(shown().0);
        let view = review_view(&cwd, None).unwrap();
        git(inner, &["commit", "-q", "--allow-empty", "-m", "unseen"]).unwrap();
        assert!(review(&whole_file(&view, "sub", false), Move::Stage).unwrap_err().contains("Nothing was changed"));
    }

    #[test]
    fn a_whole_file_action_refuses_a_file_that_changed_since_it_was_shown() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("b.bin", b"\0one")]);
        std::fs::write(dir.join("b.bin"), b"\0two").unwrap();
        std::fs::write(dir.join("new.txt"), "shown\n").unwrap();
        let view = review_view(&cwd, None).unwrap();
        std::fs::write(dir.join("b.bin"), b"\0agent").unwrap();
        std::fs::write(dir.join("new.txt"), "agent wrote this\n").unwrap();
        for (path, action) in [("b.bin", Move::Stage), ("new.txt", Move::Stage), ("new.txt", Move::Discard)] {
            assert!(review(&whole_file(&view, path, false), action).unwrap_err().contains("Nothing was changed"));
        }
        assert_eq!(std::fs::read(dir.join("new.txt")).unwrap(), b"agent wrote this\n");
        assert!(git(&cwd, &["diff", "--cached", "--name-only"]).unwrap().is_empty());
        review(&whole_file(&review_view(&cwd, None).unwrap(), "new.txt", false), Move::Stage).unwrap();
    }

    #[test]
    fn whole_file_discard_stays_inside_its_file_and_undoes_cleanly() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", b"a\n"), ("b.txt", b"b\n"), ("del.txt", b"d\n")]);
        std::fs::write(dir.join("a.txt"), "a staged\n").unwrap();
        git(&cwd, &["add", "a.txt"]).unwrap();
        std::fs::write(dir.join("a.txt"), "a unstaged\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b edited\n").unwrap();
        std::fs::write(dir.join("only_staged.txt"), "staged\n").unwrap();
        git(&cwd, &["add", "only_staged.txt"]).unwrap();
        std::fs::remove_file(dir.join("del.txt")).unwrap();
        std::fs::write(dir.join("u1.txt"), "untracked 1\n").unwrap();
        std::fs::write(dir.join("u2.txt"), "untracked 2\n").unwrap();

        let view = review_view(&cwd, None).unwrap();
        let undo_a = review(&whole_file(&view, "a.txt", false), Move::Discard).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "a staged\n");
        assert_eq!(git(&cwd, &["show", ":a.txt"]).unwrap(), "a staged\n");
        assert_eq!(git(&cwd, &["show", ":only_staged.txt"]).unwrap(), "staged\n");
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "b edited\n");
        assert_eq!(std::fs::read_to_string(dir.join("u1.txt")).unwrap(), "untracked 1\n");
        assert_eq!(std::fs::read_to_string(dir.join("u2.txt")).unwrap(), "untracked 2\n");
        assert!(!dir.join("del.txt").exists());
        undo_discard(&view.root, "a.txt", &undo_a).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "a unstaged\n");
        assert_eq!(git(&cwd, &["show", ":a.txt"]).unwrap(), "a staged\n");

        let view = review_view(&cwd, None).unwrap();
        let undo_u = review(&whole_file(&view, "u1.txt", false), Move::Discard).unwrap().unwrap();
        assert!(!dir.join("u1.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.join("u2.txt")).unwrap(), "untracked 2\n");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "a unstaged\n");
        assert_eq!(git(&cwd, &["show", ":only_staged.txt"]).unwrap(), "staged\n");
        undo_discard(&view.root, "u1.txt", &undo_u).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("u1.txt")).unwrap(), "untracked 1\n");

        let view = review_view(&cwd, None).unwrap();
        let undo_d = review(&whole_file(&view, "del.txt", false), Move::Discard).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("del.txt")).unwrap(), "d\n");
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "b edited\n");
        undo_discard(&view.root, "del.txt", &undo_d).unwrap();
        assert!(!dir.join("del.txt").exists());

        let view = review_view(&cwd, None).unwrap();
        assert!(review(&whole_file(&view, "only_staged.txt", true), Move::Discard).is_err());
        assert_eq!(git(&cwd, &["show", ":only_staged.txt"]).unwrap(), "staged\n");
        assert_eq!(std::fs::read_to_string(dir.join("only_staged.txt")).unwrap(), "staged\n");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "a unstaged\n");
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "b edited\n");
    }

    #[test]
    fn a_changed_picture_is_discarded_from_the_phone_and_can_be_recovered() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("my pic.png", b"\x89PNG\0before"), ("a.txt", b"a\n")]);
        std::fs::write(dir.join("my pic.png"), b"\x89PNG\0after").unwrap();
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        let view = review_view(&cwd, None).unwrap();
        let file = view.files.iter().find(|f| f.path == "my pic.png").unwrap();
        let saved = discard_file(&view.root, file).unwrap();
        assert_eq!(std::fs::read(dir.join("my pic.png")).unwrap(), b"\x89PNG\0before");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited\n");
        git(&cwd, &["restore", &format!("--source={saved}"), "--", "my pic.png"]).unwrap();
        assert_eq!(std::fs::read(dir.join("my pic.png")).unwrap(), b"\x89PNG\0after");
    }

    #[test]
    fn whitespace_config_cannot_let_a_stale_patch_apply() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", b"  one\ntwo\nthree\n")]);
        std::fs::write(dir.join("a.txt"), "  one\nTWO\nthree\n").unwrap();
        let (patch, _) = diff_bytes(&cwd, &[], &[], READ_TIMEOUT).unwrap();
        std::fs::write(dir.join("a.txt"), "      one\nTWO\nthree\n").unwrap();
        git(&cwd, &["config", "apply.ignoreWhitespace", "change"]).unwrap();
        assert!(apply_patch(&cwd, &patch, &["--reverse"]).is_err());
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"      one\nTWO\nthree\n");
    }

    #[test]
    fn undo_restores_the_exact_bytes_under_autocrlf_and_refuses_a_changed_file() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", &two_hunks("line 1", "line 18", "\r\n"))]);
        git(&cwd, &["config", "core.autocrlf", "true"]).unwrap();
        git(&cwd, &["add", "--renormalize", "a.txt"]).unwrap();
        git(&cwd, &["commit", "-qm", "lf"]).unwrap();
        let mixed = String::from_utf8(two_hunks("first", "second", "\r\n")).unwrap().replace("line 9\r\n", "line 9\n").into_bytes();
        std::fs::write(dir.join("a.txt"), &mixed).unwrap();
        for staged in [false, true] {
            if staged {
                git(&cwd, &["add", "a.txt"]).unwrap();
            }
            let index = git(&cwd, &["show", ":a.txt"]).unwrap();
            let view = review_view(&cwd, None).unwrap();
            let discard = target(&view, "a.txt", staged, 0);
            let undo = review(&discard, Move::Discard).unwrap().unwrap();
            let left = std::fs::read(dir.join("a.txt")).unwrap();
            assert_ne!(left, mixed);
            undo_discard(&view.root, "a.txt", &undo).unwrap();
            assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), mixed);
            assert_eq!(git(&cwd, &["show", ":a.txt"]).unwrap(), index);

            let undo = review(&target(&review_view(&cwd, None).unwrap(), "a.txt", staged, 0), Move::Discard).unwrap().unwrap();
            let edited = [std::fs::read(dir.join("a.txt")).unwrap(), b"later\r\n".to_vec()].concat();
            std::fs::write(dir.join("a.txt"), &edited).unwrap();
            assert!(undo_discard(&view.root, "a.txt", &undo).is_err());
            assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), edited);
            git(&cwd, &["reset", "-q"]).unwrap();
            std::fs::write(dir.join("a.txt"), &mixed).unwrap();
        }
    }

    #[test]
    fn a_rename_is_one_staged_entry_even_when_status_renames_are_off() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("old.txt", b"same\nsame\nsame\n")]);
        git(&cwd, &["config", "status.renames", "false"]).unwrap();
        git(&cwd, &["mv", "old.txt", "new.txt"]).unwrap();
        let view = review_view(&cwd, None).unwrap();
        review(&whole_file(&view, "new.txt", true), Move::Unstage).unwrap();
        assert!(git(&cwd, &["diff", "--cached", "--name-only"]).unwrap().is_empty());
    }

    #[test]
    fn only_untracked_files_count_as_new_for_discard() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = committed(&dir, &[("a.txt", b"a\n")]);
        std::fs::write(dir.join("empty"), "").unwrap();
        std::fs::write(dir.join("intent.bin"), b"\0x").unwrap();
        git(&cwd, &["add", "-N", "empty", "intent.bin"]).unwrap();
        std::fs::write(dir.join("untracked"), "").unwrap();
        let files = review_view(&cwd, None).unwrap().files;
        let untracked: Vec<_> = files.iter().map(|f| (f.path.as_str(), f.untracked)).collect();
        assert_eq!(untracked, [("empty", false), ("intent.bin", false), ("untracked", true)]);
    }

    #[test]
    fn squashed_work_counts_as_landed_only_once_all_of_it_is_there() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let root = dir.to_str().unwrap();
        assert!(!has_commits(root));
        initial_commit(root);
        assert!(has_commits(root) && has_commits(dir.join("src").to_str().unwrap()));
        assert!(!has_commits(temp.0.to_str().unwrap()));
        let (tree, _) = add_worktree(root, "fox-1", "leo/").unwrap();
        for (name, text) in [("one.txt", "1"), ("two.txt", "2")] {
            std::fs::write(Path::new(&tree).join(name), text).unwrap();
            git(&tree, &["add", "."]).unwrap();
            git(&tree, &["commit", "-qm", name]).unwrap();
        }
        assert_eq!(worktree_counts(root, &tree), Ok((0, 2)));
        std::fs::write(dir.join("one.txt"), "1").unwrap();
        git(root, &["add", "."]).unwrap();
        git(root, &["commit", "-qm", "half"]).unwrap();
        assert_eq!(worktree_counts(root, &tree), Ok((0, 2)));
        std::fs::write(dir.join("two.txt"), "2").unwrap();
        git(root, &["add", "."]).unwrap();
        git(root, &["commit", "-qm", "rest"]).unwrap();
        assert_eq!(worktree_counts(root, &tree), Ok((0, 0)));
        std::fs::write(Path::new(&tree).join("two.txt"), "3").unwrap();
        assert_eq!(worktree_counts(root, &tree), Ok((1, 0)));
    }

    fn published(temp: &TestDir) -> (PathBuf, PathBuf) {
        let dir = repo(temp);
        let root = dir.to_str().unwrap();
        committed(&dir, &[("a.txt", b"one\ntwo\nthree\nfour\nfive\n")]);
        git(root, &["branch", "-M", "main"]).unwrap();
        let (origin, other) = (dir.with_file_name("origin.git"), dir.with_file_name("other"));
        git(root, &["clone", "-q", "--bare", ".", origin.to_str().unwrap()]).unwrap();
        git(root, &["remote", "add", "origin", origin.to_str().unwrap()]).unwrap();
        git(root, &["clone", "-q", origin.to_str().unwrap(), other.to_str().unwrap()]).unwrap();
        for (key, value) in [("user.name", "o"), ("user.email", "o@o"), ("commit.gpgSign", "false"), ("core.hooksPath", "/dev/null")] {
            git(other.to_str().unwrap(), &["config", "--local", key, value]).unwrap();
        }
        (dir, other)
    }

    fn published_work(other: &Path, files: &[(&str, &[u8])]) -> String {
        let cwd = committed(other, files);
        git(&cwd, &["push", "-q", "origin", "HEAD:main"]).unwrap();
        head_commit(&cwd).unwrap()
    }

    #[test]
    fn a_copy_from_the_latest_main_counts_and_brings_back_only_its_own_work() {
        let temp = TestDir::new();
        let (dir, other) = published(&temp);
        let root = dir.to_str().unwrap();
        let before = head_commit(root);
        let tip = published_work(&other, &[("team.txt", b"team\n")]);
        assert_eq!(fresh_start(root), Start::Main(tip.clone()));
        assert_eq!((head_commit(root), git(root, &["status", "--porcelain"])), (before, Ok(String::new())), "the folder does not move");

        let (tree, branch) = add_worktree_from(root, "fox-1", "leo/", Some(&tip), true).unwrap();
        assert!(Path::new(&tree).join("team.txt").exists());
        assert_eq!(worktree_counts(root, &tree), Ok((0, 0)));
        std::fs::write(Path::new(&tree).join("own.txt"), "own\n").unwrap();
        let listed: Vec<String> = worktree_changes(root, &tree).unwrap().into_iter().map(|f| f.path).collect();
        assert_eq!(listed, ["own.txt"]);
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Files(1)));
        assert!(dir.join("own.txt").exists() && !dir.join("team.txt").exists());

        git(&tree, &["add", "."]).unwrap();
        git(&tree, &["commit", "-qm", "own"]).unwrap();
        git(&tree, &["push", "-q", "origin", "HEAD:refs/heads/topic"]).unwrap();
        git(root, &["fetch", "-q", "origin"]).unwrap();
        assert!(has_branch(root, &branch) && git(root, &["rev-parse", "--verify", "refs/remotes/origin/topic"]).is_ok());
        assert_eq!(worktree_counts(root, &tree), Ok((0, 1)), "pushed is not merged");
        assert_eq!(clean_worktree_head(root, &tree), None);
        git(&tree, &["push", "-q", "origin", "HEAD:main"]).unwrap();
        assert_eq!(worktree_counts(root, &tree), Ok((0, 0)));
        let head = clean_worktree_head(root, &tree).unwrap();
        remove_clean_worktree(root, &tree, &head).unwrap();
        assert!(!Path::new(&tree).exists() && !has_branch(root, &branch));
    }

    #[test]
    fn a_squash_merge_on_the_latest_main_counts_as_landed_before_the_folder_pulls_it() {
        let temp = TestDir::new();
        let (dir, other) = published(&temp);
        let root = dir.to_str().unwrap();
        let (tree, _) = add_worktree(root, "fox-1", "leo/").unwrap();
        committed(Path::new(&tree), &[("own.txt", b"own\n")]);
        assert_eq!(worktree_counts(root, &tree), Ok((0, 1)));
        published_work(&other, &[("own.txt", b"own\n"), ("team.txt", b"team\n")]);
        git(root, &["fetch", "-q", "origin"]).unwrap();
        assert_eq!(worktree_counts(root, &tree), Ok((0, 0)));
        committed(Path::new(&tree), &[("later.txt", b"later\n")]);
        assert_eq!(worktree_counts(root, &tree), Ok((0, 2)));
        assert_eq!(clean_worktree_head(root, &tree), None);
    }

    #[test]
    fn a_new_copy_keeps_to_the_folder_when_main_cannot_stand_in_for_it() {
        let alone = TestDir::new();
        let lone = repo(&alone);
        assert_eq!(fresh_start(lone.to_str().unwrap()), Start::Folder, "no commits");
        initial_commit(lone.to_str().unwrap());
        assert_eq!(fresh_start(lone.to_str().unwrap()), Start::Folder, "no remote");

        let temp = TestDir::new();
        let (dir, other) = published(&temp);
        let root = dir.to_str().unwrap();
        let tip = published_work(&other, &[("team.txt", b"1")]);
        assert_eq!(fresh_start(root), Start::Main(tip.clone()));
        published_work(&other, &[("team.txt", b"2")]);
        assert_eq!(fresh_start(root), Start::Main(tip), "one fetch serves copies made together");
        initial_commit(root);
        initial_commit(root);
        assert_eq!(fresh_start(root), Start::Ahead(2, "main".into()));

        let gone = TestDir::new();
        let (dir, _) = published(&gone);
        let root = dir.to_str().unwrap();
        git(root, &["fetch", "-q", "origin"]).unwrap();
        std::fs::remove_dir_all(dir.with_file_name("origin.git")).unwrap();
        assert_eq!(fresh_start(root), Start::Offline);
    }

    #[test]
    fn a_clash_with_a_folder_behind_main_never_undoes_the_teams_work_in_the_copy() {
        let temp = TestDir::new();
        let (dir, other) = published(&temp);
        let root = dir.to_str().unwrap();
        let text = |first: &str, last: &str| format!("{first}\ntwo\nthree\nfour\n{last}\n");
        let tip = published_work(&other, &[("team.txt", b"team\n"), ("a.txt", text("team", "five").as_bytes())]);
        assert_eq!(fresh_start(root), Start::Main(tip.clone()));
        let (tree, _) = add_worktree_from(root, "fox-1", "leo/", Some(&tip), true).unwrap();
        let copy = Path::new(&tree);
        std::fs::write(dir.join("a.txt"), text("one", "mine")).unwrap();
        std::fs::write(copy.join("a.txt"), text("team", "agent")).unwrap();
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Conflicts(vec!["a.txt".into()])));
        assert_eq!(merge_into_worktree(root, &tree, "t"), Ok(vec!["a.txt".into()]));
        assert!(copy.join("team.txt").exists());
        assert!(std::fs::read_to_string(copy.join("a.txt")).unwrap().starts_with("team\n"));
        std::fs::write(copy.join("a.txt"), text("team", "both")).unwrap();
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Files(1)));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), text("one", "both"));
        assert!(!dir.join("team.txt").exists());

        std::fs::write(copy.join("a.txt"), text("agent", "both")).unwrap();
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Conflicts(vec!["a.txt".into()])));
        assert_eq!(merge_into_worktree(root, &tree, "t"), Err(BEHIND.into()));
        assert_eq!(std::fs::read_to_string(copy.join("a.txt")).unwrap(), text("agent", "both"));
    }

    #[test]
    fn branch_cleanup_keeps_a_new_tip_and_a_branch_in_use() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let root = dir.to_str().unwrap();
        initial_commit(root);
        let (tree, branch) = add_worktree(root, "fox", "leo/").unwrap();
        let old = head_commit(&tree).unwrap();
        delete_finished_branch(root, &branch, &old);
        assert!(has_branch(root, &branch));
        initial_commit(&tree);
        let new = head_commit(&tree).unwrap();
        remove_worktree(root, &tree).unwrap();
        git(root, &["config", "branch.leo/fox.remote", "origin"]).unwrap();
        delete_finished_branch(root, &branch, &old);
        assert_eq!(git(root, &["rev-parse", &branch]).unwrap().trim(), new);
        assert!(git(root, &["config", "branch.leo/fox.remote"]).is_ok());
        delete_finished_branch(root, &branch, &new);
        assert!(!has_branch(root, &branch));
        assert!(git(root, &["config", "branch.leo/fox.remote"]).is_err());
    }

    #[test]
    fn a_custom_branch_prefix_is_still_cleaned_up_and_restored() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let root = dir.to_str().unwrap();
        initial_commit(root);
        let (tree, branch) = add_worktree(root, "fox-1", "cs/").unwrap();
        assert_eq!(branch, "cs/fox-1");
        assert_eq!(managed_worktree(root, &tree).as_deref(), Some("cs/fox-1"));
        let head = clean_worktree_head(root, &tree).unwrap();
        remove_clean_worktree(root, &tree, &head).unwrap();
        assert!(!Path::new(&tree).exists() && git(root, &["rev-parse", "--verify", "refs/heads/cs/fox-1"]).is_err());
        restore_worktree(root, &tree, &head, "cs/fox-1").unwrap();
        assert_eq!(managed_worktree(root, &tree).as_deref(), Some("cs/fox-1"));
        assert_eq!(clean_worktree_head(root, &tree), Some(head));
    }

    #[test]
    fn a_branch_that_cannot_be_recorded_leaves_no_worktree_and_an_empty_record_is_ignored() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TestDir::new();
        let dir = repo(&temp);
        let root = dir.to_str().unwrap();
        initial_commit(root);
        let (tree, _) = add_worktree(root, "owl-1", "leo/").unwrap();
        std::fs::write(worktree_git_dir(root, &tree).unwrap().join(BRANCH), "").unwrap();
        assert_eq!(managed_worktree(root, &tree).as_deref(), Some("leo/owl-1"));

        let hook = dir.join(".git/hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\nmkdir \"$(git rev-parse --git-dir)/leo-branch\"\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(root, &["config", "--local", "core.hooksPath", hook.parent().unwrap().to_str().unwrap()]).unwrap();
        assert!(add_worktree(root, "fox-1", "cs/").unwrap_err().contains("could not record the branch"));
        assert!(!dir.join(".leo/worktrees/fox-1").exists());
        assert!(git(root, &["rev-parse", "--verify", "refs/heads/cs/fox-1"]).is_err());
    }

    #[test]
    fn a_saved_attempt_shows_its_work_and_can_be_removed_and_restored() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let root = dir.to_str().unwrap();
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(root, &["add", "a.txt"]).unwrap();
        git(root, &["commit", "-qm", "init"]).unwrap();
        let (tree, _) = add_worktree(root, "fox-1", "leo/").unwrap();
        std::fs::write(Path::new(&tree).join("a.txt"), "two\n").unwrap();
        git(&tree, &["commit", "-qam", "agent"]).unwrap();
        std::fs::write(Path::new(&tree).join("new.txt"), "added\n").unwrap();

        let files = worktree_changes(root, &tree).unwrap();
        let counts: Vec<_> = files.iter().map(|f| (f.path.as_str(), f.added, f.removed)).collect();
        assert_eq!(counts, [("a.txt", 1, 1), ("new.txt", 1, 0)]);
        assert_eq!(uncommitted_count(&tree), Ok(1));
        std::fs::create_dir(dir.join("sub")).unwrap();
        assert!(uncommitted_count(dir.join("sub").to_str().unwrap()).unwrap_err().contains("top of its Git repository"));

        std::fs::write(Path::new(&tree).join("big.txt"), "x\n".repeat(700_000)).unwrap();
        std::fs::write(Path::new(&tree).join("z.txt"), "z\n").unwrap();
        let files = worktree_changes(root, &tree).unwrap();
        let cut: Vec<_> = files.iter().map(|f| (f.path.as_str(), f.added, f.lines.is_empty())).collect();
        assert_eq!(cut, [("a.txt", 1, false), ("big.txt", 700_000, true), ("new.txt", 1, true), ("z.txt", 1, true)]);
        for name in ["big.txt", "z.txt"] {
            std::fs::remove_file(Path::new(&tree).join(name)).unwrap();
        }

        let head = commit_worktree(root, &tree).unwrap();
        remove_saved_worktree(root, &tree).unwrap();
        assert!(!Path::new(&tree).exists());
        restore_worktree(root, &tree, &head, "leo/fox-1").unwrap();
        assert_eq!(std::fs::read_to_string(Path::new(&tree).join("new.txt")).unwrap(), "added\n");

        std::fs::remove_dir_all(dir.join(".git/worktrees/fox-1")).unwrap();
        assert!(remove_saved_worktree(root, &tree).unwrap_err().contains("fox-1-leftover"));
        restore_worktree(root, &tree, &head, "leo/fox-1").unwrap();

        std::fs::create_dir(Path::new(&tree).join("nested")).unwrap();
        git(Path::new(&tree).join("nested").to_str().unwrap(), &["init", "-q", "--template="]).unwrap();
        std::fs::write(Path::new(&tree).join("nested/f"), "x").unwrap();
        assert!(commit_worktree(root, &tree).unwrap_err().contains("another repository"));
    }

    #[test]
    fn a_new_worktree_gets_ignored_env_files_or_what_worktreeinclude_lists() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let root = dir.to_str().unwrap();
        let write = |name: &str, text: &str| {
            std::fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
            std::fs::write(dir.join(name), text).unwrap();
        };
        write(".gitignore", ".env*\n!.env.example\nlocal/\ncfg/\nnode_modules/\n");
        write(".env.example", "tracked");
        write("app/main.txt", "x");
        git(root, &["add", "."]).unwrap();
        git(root, &["commit", "-qm", "init"]).unwrap();
        write(".env", "secret");
        write("app/.env.local", "nested");
        write("local/dev.json", "{}");
        write("node_modules/pkg/.env", "dependency");

        let (tree, _) = add_worktree(root, "fox-1", "leo/").unwrap();
        let read = |tree: &str, name: &str| std::fs::read_to_string(Path::new(tree).join(name)).ok();
        std::fs::write(Path::new(&tree).join(".env"), "kept").unwrap();
        copy_ignored(root, &tree).unwrap();
        assert_eq!(read(&tree, ".env").as_deref(), Some("kept"));
        assert_eq!(read(&tree, "app/.env.local").as_deref(), Some("nested"));
        assert_eq!(read(&tree, "local/dev.json"), None);
        assert_eq!(read(&tree, "node_modules/pkg/.env"), None);
        assert_eq!(worktree_counts(root, &tree), Ok((0, 0)));

        write(".worktreeinclude", "local/\napp/main.txt\n");
        let (listed, _) = add_worktree(root, "owl-2", "leo/").unwrap();
        copy_ignored(root, &listed).unwrap();
        assert_eq!(read(&listed, "local/dev.json").as_deref(), Some("{}"));
        assert_eq!(read(&listed, ".env"), None);
        assert_eq!(read(&listed, "app/main.txt").as_deref(), Some("x"));
        assert_eq!(worktree_counts(root, &listed), Ok((0, 0)));
        assert!(clean_worktree_head(root, &listed).is_some());
        std::fs::write(Path::new(&listed).join("local/dev.json"), "edited").unwrap();
        assert!(clean_worktree_head(root, &listed).is_none());

        write("app/.worktreeinclude", "/cfg/\n");
        write("app/cfg/dev.json", "sub");
        let app = dir.join("app");
        let (sub, _) = add_worktree(app.to_str().unwrap(), "elk-3", "leo/").unwrap();
        copy_ignored(app.to_str().unwrap(), &sub).unwrap();
        assert_eq!(read(&sub, "app/cfg/dev.json").as_deref(), Some("sub"));
        assert!(clean_worktree_head(app.to_str().unwrap(), &sub).is_some());
    }

    #[test]
    fn brings_worktree_changes_in_without_touching_anything_on_a_conflict() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let root = dir.to_str().unwrap();
        let write = |folder: &str, name: &str, text: &str| std::fs::write(Path::new(folder).join(name), text).unwrap();
        let read = |folder: &str| std::fs::read_to_string(Path::new(folder).join("a.txt")).unwrap();
        let lines = |first: &str, last: &str| format!("{first}\ntwo\nthree\nfour\n{last}\n");
        write(root, "a.txt", &lines("one", "five"));
        git(root, &["add", "a.txt"]).unwrap();
        git(root, &["commit", "-qm", "init"]).unwrap();
        let (tree, _) = add_worktree(root, "fox-1", "leo/").unwrap();

        write(&tree, "a.txt", &lines("one", "agent"));
        write(&tree, "new.txt", "added\n");
        write(root, "a.txt", &lines("mine", "five"));
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Files(2)));
        assert_eq!(read(root), lines("mine", "agent"));
        assert_eq!(std::fs::read_to_string(dir.join("new.txt")).unwrap(), "added\n");
        assert!(git(root, &["diff", "--cached", "--name-only"]).unwrap().is_empty(), "left uncommitted");
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Files(0)));

        write(&tree, "a.txt", &lines("one", "again"));
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Files(1)), "a later tweak to a brought line is not a conflict");
        assert_eq!(read(root), lines("mine", "again"));

        write(root, "a.txt", &lines("mine", "five"));
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Files(0)), "discarded changes stay discarded");
        assert_eq!(read(root), lines("mine", "five"));

        write(root, "a.txt", &lines("mine", "theirs"));
        write(&tree, "a.txt", &lines("one", "third"));
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Conflicts(vec!["a.txt".into()])));
        assert_eq!(read(root), lines("mine", "theirs"));

        assert_eq!(merge_into_worktree(root, &tree, "t"), Ok(vec!["a.txt".into()]));
        assert!(read(&tree).contains("<<<<<<< "), "{}", read(&tree));
        assert!(bring(root, &tree, "t").unwrap_err().contains("a.txt"));
        assert_eq!(read(root), lines("mine", "theirs"));

        write(&tree, "a.txt", &lines("mine", "both"));
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Files(1)));
        assert_eq!(read(root), lines("mine", "both"));
    }

    #[test]
    fn bring_never_overwrites_what_git_does_not_track() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let root = dir.to_str().unwrap();
        let read = |folder: &str, name: &str| std::fs::read_to_string(Path::new(folder).join(name)).unwrap_or_default();
        std::fs::write(dir.join(".gitignore"), "secret\n").unwrap();
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(root, &["add", ".gitignore", "a.txt"]).unwrap();
        git(root, &["commit", "-qm", "init"]).unwrap();
        let (tree, _) = add_worktree(root, "fox-1", "leo/").unwrap();
        std::fs::write(Path::new(&tree).join("secret"), "agent\n").unwrap();
        std::fs::write(Path::new(&tree).join("a.txt"), "two\n").unwrap();
        git(&tree, &["add", "-f", "secret"]).unwrap();
        std::fs::write(dir.join("secret"), "mine\n").unwrap();

        assert!(bring(root, &tree, "t").unwrap_err().contains("secret"));
        assert_eq!((read(root, "secret").as_str(), read(root, "a.txt").as_str()), ("mine\n", "one\n"));

        std::fs::remove_file(dir.join("secret")).unwrap();
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        assert_eq!(bring(root, &tree, "t"), Ok(Brought::Conflicts(vec!["a.txt".into()])), "deleted here, changed there");
        assert!(merge_into_worktree(root, &tree, "t").unwrap_err().contains("a.txt"));
        assert_eq!(read(&tree, "a.txt"), "two\n");
    }

    #[test]
    fn bring_puts_files_back_when_a_write_fails_part_way() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let root = dir.to_str().unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        std::fs::write(dir.join(".gitignore"), "foo\n").unwrap();
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.join("z.txt"), "one\n").unwrap();
        git(root, &["add", ".gitignore", "a.txt", "z.txt"]).unwrap();
        git(root, &["commit", "-qm", "init"]).unwrap();
        let (tree, _) = add_worktree(root, "fox-1", "leo/").unwrap();
        std::fs::create_dir(Path::new(&tree).join("foo")).unwrap();
        for name in ["a.txt", "z.txt", "foo/bar"] {
            std::fs::write(Path::new(&tree).join(name), "two\n").unwrap();
        }
        git(&tree, &["add", "-f", "foo/bar"]).unwrap();
        std::fs::write(dir.join("foo"), "mine\n").unwrap();

        assert!(bring(root, &tree, "t").unwrap_err().starts_with("Nothing was changed"));
        assert_eq!((read("a.txt"), read("z.txt"), read("foo")), ("one\n".into(), "one\n".into(), "mine\n".into()));
    }

    #[test]
    fn recognizes_a_locally_configured_hooks_path() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        assert!(!can_auto_stage_or_commit(dir.to_str().unwrap()));
    }

    #[test]
    fn timed_command_reports_a_deadline() {
        let mut command = Command::new("/bin/sleep");
        command.arg("10");
        assert!(timed(command, "/", "sleep", Duration::from_millis(50), None).unwrap_err().starts_with("sleep took longer"));
    }

    #[test]
    fn porcelain_kinds() {
        let f = parse_porcelain(" M src/a.rs\0?? \"résumé -> notes\"\n.txt\0A  added.rs\0R  new.rs\0?? old.rs\0 D gone.rs\0");
        let got: Vec<(char, &str)> = f.iter().map(|x| (x.status, x.path.as_str())).collect();
        assert_eq!(got, vec![('M', "src/a.rs"), ('?', "\"résumé -> notes\"\n.txt"), ('A', "added.rs"), ('R', "new.rs"), ('D', "gone.rs")]);
    }

    #[test]
    fn diff_counts() {
        let d = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n+more\n same\n";
        let f = parse_diff(d);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].path.as_str(), f[0].added, f[0].removed), ("src/a.rs", 2, 1));
        assert_eq!(f[0].lines.first().map(String::as_str), Some("@@ -1,2 +1,2 @@"));
    }

    #[test]
    fn diff_line_numbers() {
        let d = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -10,3 +20,4 @@\n ctx\n-old\n--x\n+new\n+more\n tail\n";
        let f = parse_diff(d);
        assert_eq!(f[0].lines.len(), f[0].nums.len());
        assert_eq!(f[0].nums, vec![(0, 0), (10, 20), (11, 0), (12, 0), (0, 21), (0, 22), (13, 23)]);
        assert_eq!((f[0].added, f[0].removed), (2, 2));
    }

    #[test]
    fn changes_include_untracked_in_real_repo() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        initial_commit(d);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("big.txt"), "x\n".repeat(PREVIEW_CAP as usize)).unwrap();
        let c = changes(d).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].status, c[0].added), ('A', 2));
        assert_eq!((c[1].status, c[1].added, c[1].lines.len()), ('A', PREVIEW_CAP as usize / 2, 400));
    }

    #[test]
    fn commit_stages_only_requested_paths() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        let unusual = "résumé[1]\"\\ plan.txt";
        for path in [unusual, "other.txt"] {
            std::fs::write(dir.join(path), "old\n").unwrap();
        }
        git(d, &["add", "-A"]).unwrap();
        git(d, &["commit", "-qm", "init"]).unwrap();
        for path in [unusual, "other.txt"] {
            std::fs::write(dir.join(path), "new\n").unwrap();
        }
        let files = changes(d).unwrap();
        let file = files.iter().find(|f| f.path == unusual).unwrap();
        assert!(file.lines.iter().any(|line| line == "+new"));
        assert!(commit(d, " ", std::slice::from_ref(&file.path), true).is_err());
        assert!(commit(d, "empty", &[], true).is_err());
        assert!(git(d, &["diff", "--cached", "--name-only"]).unwrap().is_empty());
        git(d, &["add", "--", "other.txt"]).unwrap();
        let summary = commit(d, "update", std::slice::from_ref(&file.path), true).unwrap();
        assert!(summary.ends_with(" update"));
        assert_eq!(git(d, &["show", &format!("HEAD:{unusual}")]).unwrap(), "new\n");
        assert_eq!(git(d, &["show", "HEAD:other.txt"]).unwrap(), "old\n");
        assert_eq!(git(d, &["diff", "--cached", "--name-only"]).unwrap(), "other.txt\n");
        assert_eq!(changes(d).unwrap().iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["other.txt"]);
    }

    #[test]
    fn failed_commit_unstages_only_newly_staged_paths() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        std::fs::write(dir.join("a.txt"), "old\n").unwrap();
        std::fs::write(dir.join("b.txt"), "old\n").unwrap();
        git(d, &["add", "-A"]).unwrap();
        git(d, &["commit", "-qm", "init"]).unwrap();
        std::fs::write(dir.join("a.txt"), "new\n").unwrap();
        std::fs::write(dir.join("b.txt"), "new\n").unwrap();
        git(d, &["add", "--", "b.txt"]).unwrap();
        let hooks = dir.join("test-hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        std::fs::write(&hook, "#!/bin/sh\necho nope >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(d, &["config", "core.hooksPath", hooks.to_str().unwrap()]).unwrap();
        assert!(commit(d, "will fail", &["a.txt".into(), "b.txt".into()], true).is_err());
        assert_eq!(git(d, &["diff", "--cached", "--name-only"]).unwrap(), "b.txt\n");
    }

    #[test]
    fn the_branch_list_marks_where_each_branch_is_and_switching_follows_it() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        std::fs::write(dir.join("a.txt"), "hi\n").unwrap();
        git(d, &["add", "-A"]).unwrap();
        git(d, &["commit", "-qm", "init"]).unwrap();
        git(d, &["branch", "-M", "main"]).unwrap();
        git(d, &["branch", "free"]).unwrap();
        git(d, &["branch", "leo/pr-7"]).unwrap();
        let other = temp.0.join("other");
        git(d, &["worktree", "add", "-qb", "taken", other.to_str().unwrap()]).unwrap();
        switch_branch(d, "new", true).unwrap();
        let rows = branch_rows(d);
        let named = |name: &str| rows.iter().find(|r| r.name == name).unwrap();
        assert_eq!((rows[0].name.as_str(), rows[1].name.as_str(), rows.len()), ("new", "main", 4));
        assert!(named("new").current && named("main").default);
        assert!(named("taken").elsewhere && !named("free").elsewhere);
        assert!(switch_branch(d, "taken", false).is_err());
        assert!(switch_branch(d, "--orphan", false).is_err());
        switch_branch(d, "free", false).unwrap();
        assert_eq!(current_branch(d).as_deref(), Some("free"));
    }

    #[test]
    fn current_branch_reports_branch_and_detached_head() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        std::fs::write(dir.join("a.txt"), "hi\n").unwrap();
        git(d, &["add", "-A"]).unwrap();
        git(d, &["commit", "-qm", "init"]).unwrap();
        git(d, &["checkout", "-qb", "feat/overview"]).unwrap();
        assert_eq!(current_branch(d).as_deref(), Some("feat/overview"));
        git(d, &["checkout", "-q", "--detach", "HEAD"]).unwrap();
        let detached = current_branch(d).unwrap();
        assert!(detached.starts_with('@') && detached.len() >= 5, "{detached}");
        assert_eq!(pull_rebase(d), Err("This folder is not on a branch".to_string()));
    }

    #[test]
    fn a_thread_review_counts_the_uncommitted_files_it_does_not_list() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = dir.to_str().unwrap();
        initial_commit(cwd);
        std::fs::write(dir.join("by-hand.txt"), "user work\n").unwrap();
        let view = review_view(cwd, Some(ChangeView::default())).unwrap();
        assert!(view.files.is_empty());
        assert_eq!(view.others, 1);
        assert_eq!(review_view(cwd, None).unwrap().others, 0);
    }

    #[test]
    fn thread_changes_use_legacy_snapshots_for_reported_paths() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let cwd = dir.to_str().unwrap();
        initial_commit(cwd);
        std::fs::write(dir.join("before.txt"), "user work\n").unwrap();
        let before = snapshot(cwd, READ_TIMEOUT).unwrap();
        std::fs::write(dir.join("agent.txt"), "agent work\n").unwrap();
        commit(cwd, "add agent.txt", &["agent.txt".into()], true).unwrap();
        let view = thread_changes(cwd, &Default::default(), Some(&before), &["agent.txt".into(), "before.txt".into()]).unwrap();
        assert_eq!(view.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["agent.txt"]);
        assert!(view.committable.is_empty());
    }

    #[test]
    fn a_change_too_big_to_show_still_names_every_file() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        initial_commit(d);
        let snap = snapshot(d, READ_TIMEOUT).unwrap();
        std::fs::write(dir.join("a-lock.json"), "a line of a lock file\n".repeat(DIFF_CAP / 10)).unwrap();
        std::fs::write(dir.join("z.rs"), "fn main() {}\n").unwrap();
        let files = changed_since(d, &snap).unwrap();
        assert_eq!(files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a-lock.json", "z.rs"]);
        assert!(files[1].note.is_some());
    }

    #[test]
    fn snapshot_uses_the_linked_worktree_index() {
        let temp = TestDir::new();
        let main = repo(&temp);
        let cwd = main.to_str().unwrap();
        initial_commit(cwd);
        let linked = temp.0.join("linked checkout");
        let path = linked.to_str().unwrap();
        git(cwd, &["worktree", "add", "--detach", path, "HEAD"]).unwrap();
        std::fs::write(linked.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(linked.join("tracked.log"), "staged").unwrap();
        git(path, &["add", "-f", "tracked.log"]).unwrap();
        std::fs::write(linked.join("tracked.log"), "edited").unwrap();
        let tree = snapshot(path, READ_TIMEOUT).unwrap();
        assert_eq!(git(path, &["show", &format!("{tree}:tracked.log")]).unwrap(), "edited");
        assert_eq!(git(path, &["show", ":tracked.log"]).unwrap(), "staged");
    }

    #[test]
    fn undo_restores_files_and_leaves_ignored_files_and_the_index_alone() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        let write = |path: &str, text: &str| std::fs::write(dir.join(path), text).unwrap();
        let read = |path: &str| std::fs::read_to_string(dir.join(path)).unwrap();
        for (path, text) in [(".gitignore", "*.log\n"), ("keep.txt", "keep\n"), ("gone.txt", "gone\n"), ("old.txt", "old\n"), ("forced.log", "tracked\n")] {
            write(path, text);
        }
        git(d, &["add", "-A"]).unwrap();
        git(d, &["add", "-f", "forced.log"]).unwrap();
        git(d, &["commit", "-qm", "init"]).unwrap();
        write("untracked.txt", "before\n");
        write("debug.log", "before\n");
        write("staged.txt", "staged\n");
        git(d, &["add", "staged.txt"]).unwrap();
        let index = std::fs::read(dir.join(".git/index")).unwrap();
        let snap = snapshot(d, READ_TIMEOUT).unwrap();
        write("keep.txt", "changed\n");
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        std::fs::rename(dir.join("old.txt"), dir.join("renamed.txt")).unwrap();
        std::fs::create_dir(dir.join("new")).unwrap();
        write("new/file.txt", "new\n");
        write("debug.log", "after\n");
        write("forced.log", "agent\n");
        // keep.txt, gone.txt, old.txt, renamed.txt, new/file.txt, forced.log
        assert_eq!(undo_count(d, &snap), Ok(6));
        assert_eq!(restore(d, &snap, "t1").map(|(n, _, r)| (n, r)), Ok((6, "refs/leo/undo/t1/1".into())));
        for (path, text) in [("keep.txt", "keep\n"), ("gone.txt", "gone\n"), ("old.txt", "old\n"), ("forced.log", "tracked\n"), ("untracked.txt", "before\n"), ("staged.txt", "staged\n")] {
            assert_eq!(read(path), text, "{path}");
        }
        assert!(!dir.join("new/file.txt").exists() && !dir.join("renamed.txt").exists());
        assert_eq!(read("debug.log"), "after\n", "ignored files are not restored");
        assert_eq!(std::fs::read(dir.join(".git/index")).unwrap(), index, "the person's index is untouched");
        assert_eq!(undo_count(d, &snap), Ok(0));
        let saved = git(d, &["rev-parse", "refs/leo/undo/t1/1"]).unwrap();
        assert_eq!(git(d, &["show", &format!("{}:keep.txt", saved.trim())]).unwrap(), "changed\n");
        assert!(restore(d, &"0".repeat(40), "t1").is_err());
        // A file ignored at the snapshot, older than it and un-ignored since, survives; the second undo keeps a second ref.
        write(".gitignore", "*.log\n*.dat\n");
        write("late.dat", "before\n");
        let old = std::time::SystemTime::now() - Duration::from_secs(100);
        std::fs::File::options().write(true).open(dir.join("late.dat")).unwrap().set_modified(old).unwrap();
        let snap2 = format!("{}@{}", snapshot(d, READ_TIMEOUT).unwrap(), crate::core::unix_now());
        write(".gitignore", "*.log\n");
        write("agent.txt", "new\n");
        assert_eq!(restore(d, &snap2, "t1").map(|(n, _, r)| (n, r)), Ok((3, "refs/leo/undo/t1/2".into())));
        assert_eq!((read("late.dat"), read(".gitignore")), ("before\n".into(), "*.log\n*.dat\n".into()));
        assert!(!dir.join("agent.txt").exists());
        assert_eq!(git(d, &["for-each-ref", "--format=%(refname)", "refs/leo/undo/t1"]).unwrap().lines().count(), 2);
        std::fs::create_dir(dir.join("sub")).unwrap();
        assert!(snapshot(dir.join("sub").to_str().unwrap(), READ_TIMEOUT).is_err(), "a subfolder would restore files outside it");
    }

    #[test]
    fn redo_returns_the_files_an_undo_replaced() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        let write = |path: &str, text: &str| std::fs::write(dir.join(path), text).unwrap();
        let read = |path: &str| std::fs::read_to_string(dir.join(path)).unwrap();
        write("a.txt", "one\n");
        git(d, &["add", "-A"]).unwrap();
        git(d, &["commit", "-qm", "init"]).unwrap();
        assert!(redo(d, "t1", "unused").is_err(), "nothing was undone yet");
        let snap = snapshot(d, READ_TIMEOUT).unwrap();
        write("a.txt", "two\n");
        write("b.txt", "new\n");
        restore(d, &snap, "t1").unwrap();
        assert_eq!((read("a.txt"), dir.join("b.txt").exists()), ("one\n".into(), false));
        let after_undo = snapshot(d, READ_TIMEOUT).unwrap();
        write("later.txt", "keep this\n");
        assert!(redo(d, "t1", &after_undo).unwrap_err().contains("changed after the undo"));
        assert_eq!(read("later.txt"), "keep this\n");
        std::fs::remove_file(dir.join("later.txt")).unwrap();
        assert_eq!(redo(d, "t1", &after_undo).map(|(n, _, r)| (n, r)), Ok((2, "refs/leo/undo/t1/2".into())));
        assert_eq!((read("a.txt"), read("b.txt")), ("two\n".into(), "new\n".into()));
    }

    #[test]
    fn undo_refs_count_up_and_replace_the_old_single_ref() {
        assert_eq!(next_undo("", "t1"), (1, None));
        assert_eq!(next_undo("refs/leo/undo/t1/1 aa\nrefs/leo/undo/t1/3 bb\n", "t1"), (4, None));
        assert_eq!(next_undo("refs/leo/undo/t1 cc\nrefs/leo/undo/t10/7 dd\n", "t1"), (1, Some("cc".into())));
        assert_eq!(latest_undo("refs/leo/undo/t1/2 bb\nrefs/leo/undo/t1/10 cc\nrefs/leo/undo/t10/11 dd\nrefs/leo/undo/t1 ee\n", "t1"), Some("cc".into()));
        assert_eq!(latest_undo("", "t1"), None);
        assert_eq!(split_snap("abc@12"), ("abc", Some(12)));
        assert_eq!(split_snap("abc"), ("abc", None));
    }

    #[test]
    fn parallel_worktree_setup_adds_one_rule_and_refuses_symlinks() {
        let temp = TestDir::new();
        let path = temp.0.join("info/exclude");
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| exclude_worktrees(&path).unwrap());
            }
        });
        assert_eq!(std::fs::read(&path).unwrap(), b".leo/\n");
        let link = temp.0.join("link");
        std::fs::write(&path, b"keep").unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(exclude_worktrees(&link).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
    }

    #[test]
    fn only_remote_addresses_and_plain_names_become_projects() {
        for (input, name) in [("https://github.com/o/app.git", "app"), ("ssh://git@host/team/app/", "app"), ("git@github.com:o/my.app.git", "my.app")] {
            assert_eq!(url_source(input), Ok((Source::Url(input.into()), name.into())), "{input}");
        }
        for input in ["ext::sh -c id", "ext::sh", "-oProxyCommand=x", "--upload-pack=x", "file:///etc", "/local/repo", "../repo", "https://", "https://-x/a", "git@-oProxyCommand:x", "https://host/..", "https://host/a b", "http://host/a"] {
            assert!(url_source(input).is_err(), "{input}");
        }
        let app = |source: Source| Ok((source, "app".to_string()));
        let web = || Source::Url("https://github.com/owner/app".into());
        for (pasted, source) in [
            ("git clone https://example.com/owner/app.git", Source::Url("https://example.com/owner/app.git".into())),
            ("$ git clone --branch feature/x git@host.com:team/app.git somewhere", Source::Url("git@host.com:team/app.git".into())),
            ("<https://example.com/a/app>", Source::Url("https://example.com/a/app".into())),
            ("github.com/owner/app", web()),
            ("https://github.com/owner/app/tree/main?tab=readme", web()),
        ] {
            assert_eq!(url_source(pasted), app(source), "{pasted}");
        }
        for pasted in ["github.com/owner/app", "gh repo clone owner/app", "git@github.com:owner/app.git", "https://github.com/owner/app/pull/3", "git clone 'https://github.com/owner/app.git'"] {
            assert_eq!(github_source(pasted), app(Source::GitHub("owner/app".into())), "{pasted}");
        }
        assert!(url_source("git clone --upload-pack=touch").is_err());
        assert!(github_source("a/b/c").is_err());
        assert_eq!(pasted_source("https://github.com/owner/app"), Some(app(Source::GitHub("owner/app".into()))));
        assert_eq!(pasted_source("ssh://host/team/app"), Some(app(Source::Url("ssh://host/team/app".into()))));
        assert_eq!(pasted_source("notes"), None);
        assert_eq!(pasted_source("owner/app"), None);
        assert_eq!(url_source("https://github.com/owner/app/discussions/4"), Ok((web(), "app".into())));
        assert_eq!(url_source("git clone --branch pkg@1.2.0 https://github.com/owner/app"), Ok((web(), "app".into())));
        assert_eq!(pasted_source("deploy@host:team/app.git"), Some(Ok((Source::Url("deploy@host:team/app.git".into()), "app".into()))));
        assert_eq!(github_source("owner/app"), Ok((Source::GitHub("owner/app".into()), "app".into())));
        assert_eq!(github_source("https://github.com/owner/app.git/"), Ok((Source::GitHub("owner/app".into()), "app".into())));
        for input in ["owner", "-owner/app", "owner/-app", "owner/..", "owner/app/extra", "owner/a b", "owner/$(id)"] {
            assert!(github_source(input).is_err(), "{input}");
        }
        for input in ["", "  ", "..", ".git", "-x", "a/b", "a:b", "a\nb"] {
            assert!(folder_name(input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn new_and_cloned_projects_never_touch_an_existing_folder_and_leave_nothing_behind() {
        let temp = TestDir::new();
        let origin = repo(&temp);
        initial_commit(origin.to_str().unwrap());
        let root = origin.parent().unwrap();
        new_project(&root.join("fresh"), &Default::default()).unwrap();
        assert!(root.join("fresh/.git").is_dir());
        clone_project(&Source::Url(origin.to_string_lossy().into_owned()), &root.join("copy"), &Default::default()).unwrap();
        assert!(root.join("copy/.git").is_dir());

        std::fs::write(root.join("fresh/keep.txt"), "mine").unwrap();
        for result in [new_project(&root.join("fresh"), &Default::default()), clone_project(&Source::Url("x".into()), &root.join("fresh"), &Default::default())] {
            assert!(result.unwrap_err().contains("already exists"));
        }
        assert_eq!(std::fs::read_to_string(root.join("fresh/keep.txt")).unwrap(), "mine");
        assert!(clone_project(&Source::Url(root.join("missing").to_string_lossy().into_owned()), &root.join("failed"), &Default::default()).is_err());
        assert!(!root.join("failed").exists());
    }

    #[test]
    fn worktree_add_and_remove() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        initial_commit(d);
        let exclude = dir.join(".git/info/exclude");
        std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        std::fs::write(&exclude, b"# \xff\nlocal.log").unwrap();
        let (path, branch) = add_worktree(d, "fox-1", "leo/").unwrap();
        assert_eq!(branch, "leo/fox-1");
        assert!(std::path::Path::new(&path).join(".git").exists());
        std::fs::write(std::path::Path::new(&path).join("w.txt"), "x").unwrap();
        assert!(changes(d).unwrap().is_empty(), ".leo/ must not show in status");
        add_worktree(d, "fox-2", "leo/").unwrap();
        assert_eq!(std::fs::read(&exclude).unwrap(), b"# \xff\nlocal.log\n.leo/\n");
        assert!(add_worktree(d, "fox-1", "leo/").is_err(), "branch already exists");
        remove_worktree(d, &path).unwrap();
        assert!(!std::path::Path::new(&path).exists());
        assert!(add_worktree(dir.join("missing").to_str().unwrap(), "x", "leo/").is_err());
    }

    #[test]
    fn worktree_state_counts_dirty_and_ahead_and_fails_closed() {
        let temp = TestDir::new();
        let dir = repo(&temp);
        let d = dir.to_str().unwrap();
        initial_commit(d);
        let (path, _) = add_worktree(d, "fox-1", "leo/").unwrap();
        assert_eq!(worktree_state(d, &path), Ok((false, 0)));
        std::fs::write(std::path::Path::new(&path).join("w.txt"), "x").unwrap();
        assert_eq!(worktree_counts(d, &path), Ok((1, 0)));
        git(&path, &["add", "-A"]).unwrap();
        git(&path, &["commit", "-q", "-m", "work"]).unwrap();
        assert_eq!(worktree_state(d, &path), Ok((false, 1)));
        let marker = Path::new(&path).join(".git");
        let original = std::fs::read(&marker).unwrap();
        std::fs::write(&marker, b"gitdir: /nonexistent-leo-gitdir\n").unwrap();
        assert_eq!(worktree_state(d, &path), Ok((false, 1)));
        std::fs::write(&marker, original).unwrap();
        assert!(worktree_state(d, "/nonexistent-leo-path").is_err());
        remove_worktree(d, &path).unwrap();
    }

    #[test]
    fn a_cancelled_or_failed_setup_says_why_and_removes_its_folder() {
        let dir = TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let dest = dir.0.join("slow");
        let progress = std::sync::Arc::<Progress>::default();
        let stop = std::thread::spawn({
            let progress = progress.clone();
            move || {
                std::thread::sleep(Duration::from_millis(200));
                progress.cancel();
            }
        });
        let began = Instant::now();
        let result = into_new_folder(&dest, || {
            let mut command = Command::new("sleep");
            command.arg("30");
            run_setup(command, &progress)
        });
        stop.join().unwrap();
        assert_eq!(result, Err(CANCELLED.into()));
        assert!(!dest.exists() && began.elapsed() < Duration::from_secs(10));
        let mut command = Command::new("sh");
        command.args(["-c", "printf 'Receiving 1%%\\rReceiving 100%%\\n' >&2; echo 'fatal: nope' >&2; echo 'hint: later' >&2; exit 1"]);
        let progress = std::sync::Arc::<Progress>::default();
        assert_eq!(run_setup(command, &progress), Err("fatal: nope".into()));
        assert_eq!(progress.line(), "hint: later");
    }
}

use crate::state::{Item, Kind, State};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LOG_DAYS: u64 = 7;
const BACKUP_DAYS: u64 = 30;
const KEEP_BACKUPS: usize = 3;
const TAIL: u64 = 64 * 1024;

enum Job {
    Write(PathBuf, Vec<u8>),
    Append(PathBuf, Vec<u8>),
    /// Cut the file to the given length, then append: keeps the finished prefix, replaces the in-flight tail.
    Splice(PathBuf, u64, Vec<u8>),
    Remove(PathBuf),
    SweepAttachments(HashSet<std::ffi::OsString>),
    Prune,
    Flush(mpsc::Sender<()>),
}

/// Bounded-growth writer queue: a new `Write` or `Remove` immediately drops older pending
/// `Write`/`Splice` jobs for the same path so a stalled disk cannot pile up duplicate snapshots.
struct WriteQueue {
    inner: Mutex<VecDeque<Job>>,
    ready: Condvar,
    closed: AtomicBool,
}

impl WriteQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self { inner: Mutex::new(VecDeque::new()), ready: Condvar::new(), closed: AtomicBool::new(false) })
    }

    fn send(&self, job: Job) {
        let mut q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match &job {
            Job::Write(path, _) | Job::Remove(path) => {
                q.retain(|j| !matches!(j, Job::Write(p, _) | Job::Splice(p, _, _) if p == path));
            }
            Job::Prune => {
                q.retain(|j| !matches!(j, Job::Prune));
            }
            _ => {}
        }
        q.push_back(job);
        self.ready.notify_one();
    }

    fn recv_batch(&self) -> Option<Vec<Job>> {
        let mut q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        while q.is_empty() {
            if self.closed.load(Ordering::Relaxed) {
                return None;
            }
            q = self.ready.wait(q).unwrap_or_else(|e| e.into_inner());
        }
        let mut batch = Vec::new();
        while let Some(job) = q.pop_front() {
            let flush = matches!(job, Job::Flush(_));
            batch.push(job);
            if flush {
                break;
            }
        }
        Some(batch)
    }
}

/// A full write supersedes earlier writes and splices for its file within the batch.
fn coalesce(batch: Vec<Job>) -> Vec<Job> {
    let mut last = HashMap::new();
    for (i, job) in batch.iter().enumerate() {
        if let Job::Write(path, _) = job {
            last.insert(path.clone(), i);
        }
    }
    batch
        .into_iter()
        .enumerate()
        .filter(|(i, job)| !matches!(job, Job::Write(path, _) | Job::Splice(path, _, _) if last.get(path).is_some_and(|end| i < end)))
        .map(|(_, job)| job)
        .collect()
}

fn splice(path: &Path, keep: u64, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = fs::OpenOptions::new().write(true).open(path)?;
    let len = f.metadata()?.len();
    if len < keep {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "transcript prefix is missing"));
    }
    if len > keep {
        f.set_len(keep)?;
    }
    f.seek(SeekFrom::Start(keep))?;
    f.write_all(bytes)?;
    f.sync_all()
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// UTC date as YYYYMMDD (days-to-civil, no date dependency).
fn ymd(secs: u64) -> String {
    let z = (secs / 86400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}{m:02}{d:02}", yoe + era * 400 + i64::from(m <= 2))
}

fn log_path(dir: &Path, ms: u64) -> PathBuf {
    dir.join("logs").join(format!("leo-{}.jsonl", ymd(ms / 1000)))
}

fn log_line(ms: u64, event: &str, thread: &str, extra: Value) -> Vec<u8> {
    let mut line = json!({"ts": ms, "event": event, "thread": thread});
    if let (Some(o), Value::Object(extra)) = (line.as_object_mut(), extra) {
        o.extend(extra);
    }
    let mut bytes = line.to_string().into_bytes();
    bytes.push(b'\n');
    bytes
}

fn append(path: &Path, bytes: &[u8]) {
    if let Ok(mut f) = fs::OpenOptions::new().append(true).create(true).open(path) {
        let _ = f.write_all(bytes);
    }
}

/// What a transcript file holds of its finished leading items: how many, their bytes, and a hash that
/// changes if any of them is edited, so an edited item forces a full rewrite.
struct Disk {
    count: usize,
    bytes: u64,
    hash: u64,
}

/// An item that can no longer change: done, and not an approval still waiting for an answer.
fn settled(i: &Item) -> bool {
    i.done && !matches!(i.kind, Kind::Approval { answer: None, .. })
}

fn feed(h: &mut DefaultHasher, i: &Item) {
    (&i.id, &i.text, &i.detail, i.done, &i.attachments, i.promoted_turn, &i.snapshot, &i.diff, std::mem::discriminant(&i.kind)).hash(h);
    match &i.kind {
        Kind::Approval { request, answer } => (request, answer).hash(h),
        Kind::Child { thread } => thread.hash(h),
        _ => {}
    }
}

/// Callers serialize under the state lock (fast); one writer thread does the fsync'd writes in
/// order, so a slow disk never stalls the UI, which takes the same lock every frame.
pub struct Store {
    dir: PathBuf,
    tx: Arc<WriteQueue>,
    /// Transcript path -> its finished prefix after queued writes. Locked innermost.
    disk: Arc<Mutex<HashMap<PathBuf, Disk>>>,
    meta_blocked: AtomicBool,
}

impl Drop for Store {
    fn drop(&mut self) {
        self.tx.closed.store(true, Ordering::Relaxed);
        self.tx.ready.notify_all();
    }
}

impl Store {
    pub fn open(dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(dir.join("threads"));
        let _ = fs::create_dir_all(dir.join("logs"));
        let _ = fs::create_dir_all(dir.join("memory"));
        prune_logs(&dir);
        prune_state_backups(&dir);
        let tx = WriteQueue::new();
        let rx = Arc::clone(&tx);
        let root = dir.clone();
        let disk = Arc::new(Mutex::new(HashMap::new()));
        let writer_disk = Arc::clone(&disk);
        std::thread::spawn(move || {
            let mut failed = HashSet::new();
            while let Some(batch) = rx.recv_batch() {
                for job in coalesce(batch) {
                    let (path, result) = match job {
                        Job::Write(path, bytes) => {
                            failed.remove(&path);
                            let result = atomic_write(&path, &bytes);
                            (path, result)
                        }
                        Job::Splice(path, keep, bytes) => {
                            // Already queued splices still depend on the failed write.
                            if failed.contains(&path) {
                                continue;
                            }
                            let result = splice(&path, keep, &bytes).map_err(|e| e.to_string());
                            (path, result)
                        }
                        Job::Append(path, bytes) => {
                            append(&path, &bytes);
                            continue;
                        }
                        Job::Remove(path) => {
                            let _ = fs::remove_file(&path);
                            failed.remove(&path);
                            continue;
                        }
                        Job::SweepAttachments(referenced) => {
                            if let Err(error) = sweep_attachments(&root, referenced, SystemTime::now() - Duration::from_secs(86_400)) {
                                append(&log_path(&root, now_ms()), &log_line(now_ms(), "attachment_cleanup", "", json!({"error": error.to_string()})));
                            }
                            continue;
                        }
                        Job::Prune => {
                            prune_logs(&root);
                            prune_state_backups(&root);
                            continue;
                        }
                        Job::Flush(done) => {
                            let _ = done.send(());
                            continue;
                        }
                    };
                    if let Err(e) = result {
                        writer_disk.lock().unwrap_or_else(|e| e.into_inner()).remove(&path);
                        eprintln!("leo: could not save {}: {e}", path.display());
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                        let ms = now_ms();
                        append(&log_path(&root, ms), &log_line(ms, "store_error", "", json!({"file": name, "error": e})));
                        failed.insert(path);
                    }
                }
            }
        });
        Store { dir, tx, disk, meta_blocked: AtomicBool::new(false) }
    }

    /// One event line in today's `logs/leo-YYYYMMDD.jsonl`. Never pass prompt text or tokens.
    pub fn log(&self, event: &str, thread: &str, extra: Value) {
        let ms = now_ms();
        self.tx.send(Job::Append(log_path(&self.dir, ms), log_line(ms, event, thread, extra)));
    }

    /// Synchronous append for the panic hook so crashes in packaged builds appear in Diagnostics.
    pub fn log_panic(dir: &Path, message: &str, location: &str) {
        let _ = fs::create_dir_all(dir.join("logs"));
        let ms = now_ms();
        append(&log_path(dir, ms), &log_line(ms, "panic", "", json!({"message": message, "location": location})));
    }

    /// The event log of the last `days` days (today included), oldest first.
    pub fn read_logs(&self, days: u64) -> String {
        let now = now_ms();
        (0..days).rev().filter_map(|d| fs::read_to_string(log_path(&self.dir, now - d * 86_400_000)).ok()).collect()
    }

    /// Wait until every queued write is on disk.
    pub fn flush(&self) {
        let (done, wait) = mpsc::channel();
        self.tx.send(Job::Flush(done));
        let _ = wait.recv();
    }

    /// Queue periodic log and recovery-backup pruning on the background writer thread.
    pub(crate) fn prune_old(&self) {
        self.tx.send(Job::Prune);
    }

    /// Hold an exclusive lock on the data folder for the app's lifetime: a second leo would
    /// otherwise sweep the first one's agents and race on the same files.
    pub fn lock(&self) -> Result<fs::File, String> {
        use std::os::fd::AsRawFd;
        let f = fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join("lock")).map_err(|e| e.to_string())?;
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("leo is already running".into());
        }
        Ok(f)
    }

    pub fn default_dir() -> PathBuf {
        if let Ok(d) = std::env::var("LEO_DATA_DIR") {
            return PathBuf::from(d);
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        if cfg!(target_os = "macos") {
            PathBuf::from(home).join("Library/Application Support/leo-code")
        } else {
            PathBuf::from(home).join(".local/share/leo-code")
        }
    }

    pub fn save_attachment(dir: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
        let dir = dir.join("attachments");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.png", uuid::Uuid::new_v4()));
        atomic_write(&path, bytes)?;
        Ok(path)
    }

    /// Thread metadata only; transcripts load on demand with `read_items`. If state.json fails
    /// to load, preserve it and try the last good copy.
    pub fn load(&self) -> State {
        let path = self.dir.join("state.json");
        let backup = || fs::read(path.with_extension("json.bak")).ok().and_then(|b| serde_json::from_slice::<State>(&b).ok());
        let (problem, error) = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(st) => return st,
                Err(e) => ("damaged", e.to_string()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(mut state) = backup() else { return State::default() };
                state.notice = Some("Your saved state was missing. Leo restored the last good copy.".into());
                return state;
            }
            Err(e) => ("unreadable", e.to_string()),
        };
        let kept = self.dir.join(format!("state.{problem}-{}-{}.json", now_ms() / 1000, uuid::Uuid::new_v4()));
        self.log("store_error", "", json!({"file": "state.json", "error": error}));
        let notice = match fs::rename(&path, &kept) {
            Ok(()) => {
                eprintln!("leo: {} was {problem} ({error}) and was set aside as {}", path.display(), kept.display());
                format!("Your saved state was {problem} and was set aside as {}.", kept.display())
            }
            Err(e) => {
                self.meta_blocked.store(true, Ordering::Relaxed);
                eprintln!("leo: {} was {problem} ({error}) and could not be moved: {e}", path.display());
                format!("Your saved state was {problem} and could not be moved. Saving state is disabled for this session.")
            }
        };
        let backup = backup();
        let recovery = if backup.is_some() { "leo restored the last good copy." } else { "leo started fresh." };
        let mut st = backup.unwrap_or_default();
        st.notice = Some(format!("{notice} {recovery}"));
        st
    }

    /// A transcript from disk. Approvals still open in it belong to a provider process that no
    /// longer exists (threads waiting on one are never unloaded), so they come back expired.
    pub fn read_items(&self, thread: &str) -> Vec<Item> {
        let mut items: Vec<Item> = match fs::File::open(self.thread_path(thread)) {
            Ok(f) => BufReader::new(f).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str::<Item>(&l).ok()).collect(),
            Err(_) => vec![],
        };
        for i in &mut items {
            if let crate::state::Kind::Approval { answer: answer @ None, .. } = &mut i.kind {
                *answer = Some(false);
            }
        }
        items
    }

    /// Items from the last ~64 KB of a transcript, so one line can be shown without reading the file.
    pub fn read_tail(&self, thread: &str) -> Vec<Item> {
        let Ok(mut f) = fs::File::open(self.thread_path(thread)) else { return vec![] };
        let len = f.metadata().map_or(0, |m| m.len());
        let cut = len > TAIL;
        let mut buf = Vec::new();
        if (cut && f.seek(SeekFrom::Start(len - TAIL)).is_err()) || f.read_to_end(&mut buf).is_err() {
            return vec![];
        }
        // A cut starts mid-line: drop that first fragment.
        let body = if cut { buf.iter().position(|b| *b == b'\n').map_or(&[][..], |n| &buf[n + 1..]) } else { &buf[..] };
        body.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect()
    }

    pub fn save_meta(&self, st: &State) {
        if !self.meta_blocked.load(Ordering::Relaxed)
            && let Ok(bytes) = serde_json::to_vec(st)
        {
            self.tx.send(Job::Write(self.dir.join("state.json"), bytes));
        }
    }

    /// Rewrites the file only when a finished item changed; otherwise keeps the finished prefix and
    /// replaces just the in-flight tail after it, so a long transcript is not rewritten every checkpoint.
    pub fn save_items(&self, thread: &str, items: &[Item]) {
        let path = self.thread_path(thread);
        let mut disk = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        let done = items.iter().take_while(|i| settled(i)).count();
        let mut h = DefaultHasher::new();
        let keep = disk
            .get(&path)
            .filter(|d| {
                d.count <= done && {
                    items[..d.count].iter().for_each(|i| feed(&mut h, i));
                    h.finish() == d.hash
                }
            })
            .map(|d| (d.count, d.bytes));
        if keep.is_none() {
            h = DefaultHasher::new();
        }
        let (from, offset) = keep.unwrap_or_default();
        let mut bytes = offset;
        let mut out = Vec::new();
        for (n, i) in items.iter().enumerate().skip(from) {
            let Ok(line) = serde_json::to_string(i) else { continue };
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
            if n < done {
                feed(&mut h, i);
                bytes += line.len() as u64 + 1;
            }
        }
        disk.insert(path.clone(), Disk { count: done, bytes, hash: h.finish() });
        self.tx.send(if keep.is_some() { Job::Splice(path, offset, out) } else { Job::Write(path, out) });
    }

    /// The next save of this thread rewrites its file (its transcript was dropped from memory and reloaded).
    pub fn forget(&self, thread: &str) {
        self.disk.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.thread_path(thread));
    }

    /// Queued behind any pending write of the same file, so the delete wins.
    pub fn remove_items(&self, thread: &str) {
        self.forget(thread);
        self.tx.send(Job::Remove(self.thread_path(thread)));
    }

    pub(crate) fn sweep_attachments(&self, st: &State) {
        let queued = st.threads.iter().flat_map(|t| t.queue_images.iter().flatten())
            .filter_map(|path| Path::new(path).file_name().map(ToOwned::to_owned)).collect();
        self.tx.send(Job::SweepAttachments(queued));
    }

    pub(crate) fn worktree_reclaim_saved(&self, path: &str, head: &str) -> bool {
        self.flush();
        fs::read(self.dir.join("state.json")).ok()
            .and_then(|bytes| serde_json::from_slice::<State>(&bytes).ok())
            .is_some_and(|st| st.reclaimed_worktrees.get(path).is_some_and(|saved| saved == head))
    }

    pub(crate) fn disk_usage(&self) -> Option<u64> {
        disk_usage(&self.dir).ok()
    }

    pub(crate) fn read_memory(&self, project: &str) -> Option<Vec<u8>> {
        fs::read(self.memory_path(project)?).ok()
    }

    pub(crate) fn save_memory(&self, project: &str, bytes: Vec<u8>) {
        if let Some(path) = self.memory_path(project) {
            self.tx.send(Job::Write(path, bytes));
        }
    }

    pub(crate) fn remove_memory(&self, project: &str) {
        if let Some(path) = self.memory_path(project) {
            self.tx.send(Job::Remove(path));
        }
    }

    pub(crate) fn quarantine_memory(&self, project: &str, error: &str) {
        let Some(path) = self.memory_path(project) else { return };
        let kept = self.dir.join("memory").join(format!("{project}.damaged-{}.json", now_ms() / 1000));
        if let Err(e) = fs::rename(&path, &kept) {
            self.log("store_error", "", json!({"file": format!("memory/{project}.json"), "error": format!("{error}; rename failed: {e}")}));
        } else {
            self.log("store_error", "", json!({"file": format!("memory/{project}.json"), "error": error, "moved_to": kept.file_name().map(|n| n.to_string_lossy().into_owned())}));
        }
    }

    fn memory_path(&self, project: &str) -> Option<PathBuf> {
        let safe = !project.is_empty() && project.len() <= 128 && project.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        safe.then(|| self.dir.join("memory").join(format!("{project}.json")))
    }

    fn thread_path(&self, id: &str) -> PathBuf {
        self.dir.join("threads").join(format!("{id}.jsonl"))
    }
}

fn sweep_attachments(root: &Path, mut referenced: HashSet<std::ffi::OsString>, cutoff: SystemTime) -> std::io::Result<()> {
    let attachments = root.join("attachments");
    if !fs::symlink_metadata(&attachments).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    for entry in fs::read_dir(root.join("threads"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "jsonl") {
            for line in BufReader::new(fs::File::open(path)?).lines() {
                let item: Item = serde_json::from_str(&line?)?;
                referenced.extend(item.attachments.iter().filter_map(|path| Path::new(path).file_name().map(ToOwned::to_owned)));
            }
        }
    }
    for entry in fs::read_dir(attachments)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry.metadata()?.modified()? < cutoff
            && !referenced.contains(&entry.file_name())
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn prune_logs(dir: &Path) {
    let old = Duration::from_secs(LOG_DAYS * 86400);
    for e in fs::read_dir(dir.join("logs")).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let aged = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > old);
        if aged && name.starts_with("leo-") && name.ends_with(".jsonl") {
            let _ = fs::remove_file(e.path());
        }
    }
}

fn prune_state_backups(dir: &Path) {
    let old = Duration::from_secs(BACKUP_DAYS * 86400);
    let mut backups: Vec<(SystemTime, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_backup = (name.starts_with("state.damaged-") || name.starts_with("state.unreadable-")) && name.ends_with(".json");
            let modified = is_backup.then(|| e.metadata().and_then(|m| m.modified()).ok()).flatten()?;
            Some((modified, e.path()))
        })
        .collect();
    backups.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (modified, path) in backups.into_iter().skip(KEEP_BACKUPS) {
        if modified.elapsed().is_ok_and(|age| age > old) {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn disk_usage(path: &Path) -> std::io::Result<u64> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        fs::read_dir(path)?.try_fold(0u64, |sum, entry| Ok(sum.saturating_add(disk_usage(&entry?.path())?)))
    } else {
        Ok(metadata.len())
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    // An unreadable previous state must never displace the last good backup.
    if path.file_name().is_some_and(|n| n == "state.json")
        && let Ok(previous) = fs::read(path)
        && serde_json::from_slice::<State>(&previous).is_ok()
        && let Err(error) = atomic_replace(&path.with_extension("json.bak"), &previous)
    {
        eprintln!("leo: could not replace the state backup: {error}");
    }
    atomic_replace(path, bytes).map_err(|e| e.to_string())
}

fn atomic_replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    // Reclaim an interrupted stage without following a link or touching the published file.
    if let Err(error) = fs::remove_file(&tmp)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error);
    }
    let mut staged = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    if let Err(error) = staged.write_all(bytes).and_then(|_| staged.sync_all()).and_then(|_| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    // The rename is only durable once the directory entry is synced too.
    if let Some(dir) = path.parent().and_then(|d| fs::File::open(d).ok()) {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use crate::state::*;

    fn open(dir: &TestDir) -> Store {
        Store::open(PathBuf::from(dir.file("scratch", b"")).with_file_name("data"))
    }

    #[test]
    fn attachment_sweep_keeps_references_recent_drafts_and_everything_on_bad_transcripts() {
        let dir = TestDir::new();
        let store = open(&dir);
        let attachment = || Store::save_attachment(&store.dir, b"image").unwrap();
        let referenced = attachment();
        let queued = attachment();
        let unused = attachment();
        let recent = attachment();
        for path in [&referenced, &queued, &unused] {
            fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - Duration::from_secs(90_000)).unwrap();
        }
        let mut st = State::default();
        st.threads.push(serde_json::from_value(json!({
            "id": "queued", "name": "queued", "project": "p", "parent": null,
            "title": "", "provider": "codex", "model": "default", "status": "Idle"
        })).unwrap());
        st.threads[0].queue_images = vec![vec![queued.to_string_lossy().into_owned()]];
        let mut item = Item::new(Kind::User, "image");
        item.attachments.push(referenced.to_string_lossy().into_owned());
        store.save_items("unlisted", &[item]);
        store.flush();
        let bad = store.thread_path("broken");
        fs::write(&bad, b"not JSON").unwrap();
        store.sweep_attachments(&st);
        store.flush();
        assert!(unused.exists());
        fs::remove_file(bad).unwrap();
        store.sweep_attachments(&st);
        store.flush();
        assert!(!unused.exists());
        for path in [referenced, queued, recent] {
            assert!(path.exists());
        }
    }

    #[test]
    fn pasted_attachments_use_distinct_paths() {
        let dir = TestDir::new();
        let store = open(&dir);
        let first = Store::save_attachment(&store.dir, b"first image").unwrap();
        let second = Store::save_attachment(&store.dir, b"second image").unwrap();
        assert_ne!(first, second);
        assert_eq!(first.parent(), Some(store.dir.join("attachments").as_path()));
        assert_eq!(fs::read(first).unwrap().as_slice(), b"first image");
        assert_eq!(fs::read(second).unwrap().as_slice(), b"second image");
    }

    #[test]
    fn damaged_state_is_kept_and_backup_restored() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut st = State::default();
        st.projects.push(Project { id: "p".into(), name: "demo".into(), path: "/tmp".into(), archived: false });
        store.save_meta(&st);
        store.flush();
        store.save_meta(&st); // second write leaves a .bak of the first
        store.flush();
        fs::write(store.dir.join("state.json"), b"{ not json").unwrap();
        let back = store.load();
        store.flush();
        assert_eq!(back.projects.len(), 1, "restored from backup");
        assert!(back.notice.as_deref().unwrap_or("").contains("damaged"));
        assert!(fs::read_dir(&store.dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("state.damaged-")));
    }

    #[test]
    fn missing_state_is_restored_and_the_backup_survives_republication() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut saved = State::default();
        saved.projects.push(Project { id: "p".into(), name: "demo".into(), path: "/tmp".into(), archived: false });
        store.save_meta(&saved);
        store.flush();
        let primary = store.dir.join("state.json");
        let backup = store.dir.join("state.json.bak");
        fs::rename(&primary, &backup).unwrap();
        let bytes = fs::read(&backup).unwrap();
        let recovered = store.load();
        assert_eq!(recovered.projects[0].id, "p");
        assert!(recovered.notice.as_deref().unwrap().contains("missing"));
        store.save_meta(&recovered);
        store.flush();
        assert_eq!(fs::read(primary).unwrap(), bytes);
        assert_eq!(fs::read(backup).unwrap(), bytes);
    }

    #[test]
    fn corrupt_primary_cannot_replace_the_backup() {
        let dir = TestDir::new();
        let store = open(&dir);
        let state = State::default();
        let primary = store.dir.join("state.json");
        let backup = store.dir.join("state.json.bak");
        let bytes = serde_json::to_vec(&state).unwrap();
        fs::write(&primary, b"{ interrupted JSON").unwrap();
        fs::write(&backup, &bytes).unwrap();
        store.save_meta(&state);
        store.flush();
        assert_eq!(fs::read(primary).unwrap(), bytes);
        assert_eq!(fs::read(backup).unwrap(), bytes);
    }

    #[test]
    fn a_later_write_reclaims_an_interrupted_stage() {
        let dir = TestDir::new();
        let store = open(&dir);
        let path = store.dir.join("state.json");
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, b"interrupted write").unwrap();
        store.save_meta(&State::default());
        store.flush();
        assert!(serde_json::from_slice::<State>(&fs::read(path).unwrap()).is_ok());
        assert!(!tmp.exists());
    }

    #[test]
    fn unreadable_state_is_set_aside_before_saving() {
        let dir = TestDir::new();
        let store = open(&dir);
        let path = store.dir.join("state.json");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("original"), b"preserved").unwrap();
        let state = store.load();
        assert!(state.notice.as_deref().unwrap().contains("unreadable"));
        store.save_meta(&state);
        store.flush();
        assert!(path.is_file());
        let kept = fs::read_dir(&store.dir)
            .unwrap()
            .map(Result::unwrap)
            .find(|e| e.file_name().to_string_lossy().starts_with("state.unreadable-"))
            .unwrap();
        assert_eq!(fs::read(kept.path().join("original")).unwrap().as_slice(), b"preserved");
    }

    #[test]
    fn failed_state_recovery_blocks_later_metadata_writes() {
        let dir = TestDir::new();
        let file = PathBuf::from(dir.file("parent", b""));
        let store = Store::open(file.join("data"));
        let state = store.load();
        store.flush();
        assert!(state.notice.as_deref().unwrap().contains("Saving state is disabled"));

        fs::remove_file(file).unwrap();
        fs::create_dir_all(&store.dir).unwrap();
        let original = store.dir.join("state.json");
        fs::write(&original, b"preserved").unwrap();
        store.save_meta(&state);
        store.flush();
        assert_eq!(fs::read(original).unwrap().as_slice(), b"preserved");
    }

    #[test]
    fn a_second_instance_cannot_lock_the_same_data_dir() {
        let dir = TestDir::new();
        let first = open(&dir);
        let second = Store::open(first.dir.clone());
        let lock = first.lock().unwrap();
        assert!(second.lock().is_err());
        drop(lock);
        assert!(second.lock().is_ok());
    }

    #[test]
    fn only_old_event_logs_are_pruned() {
        let dir = TestDir::new();
        let store = open(&dir);
        let logs = store.dir.join("logs");
        let old = logs.join("leo-20000101.jsonl");
        let recent = log_path(&store.dir, now_ms());
        let unrelated = logs.join("other.jsonl");
        for path in [&old, &unrelated] {
            fs::File::create(path).unwrap().set_modified(UNIX_EPOCH).unwrap();
        }
        fs::File::create(&recent).unwrap();
        let _reopened = Store::open(store.dir.clone());
        assert!(!old.exists());
        assert!(recent.exists() && unrelated.exists());
    }

    #[test]
    fn queued_writes_to_one_file_keep_only_the_last() {
        let (a, b) = (PathBuf::from("a"), PathBuf::from("b"));
        let batch = vec![
            Job::Write(a.clone(), b"1".to_vec()),
            Job::Splice(a.clone(), 1, b"a".to_vec()),
            Job::Write(b.clone(), b"x".to_vec()),
            Job::Write(a.clone(), b"2".to_vec()),
        ];
        let jobs = coalesce(batch);
        assert_eq!(jobs.len(), 2);
        let kept: Vec<_> = jobs.into_iter().filter_map(|j| if let Job::Write(p, v) = j { Some((p, v)) } else { None }).collect();
        assert_eq!(kept, [(b, b"x".to_vec()), (a, b"2".to_vec())]);

        let dir = TestDir::new();
        let store = open(&dir);
        for i in 0..20 {
            store.save_items("t", &[Item::new(Kind::User, format!("v{i}"))]);
        }
        store.flush();
        assert_eq!(store.read_items("t")[0].text, "v19");
    }

    #[test]
    fn write_queue_coalesces_on_push_and_drops_removed_writes() {
        let q = WriteQueue::new();
        let a = PathBuf::from("a.json");
        let b = PathBuf::from("b.json");
        q.send(Job::Write(a.clone(), b"1".into()));
        q.send(Job::Splice(a.clone(), 1, b"2".into()));
        q.send(Job::Write(a.clone(), b"3".into()));
        q.send(Job::Write(b.clone(), b"x".into()));
        q.send(Job::Remove(b.clone()));
        let batch = q.recv_batch().unwrap();
        assert_eq!(batch.len(), 2);
        assert!(matches!(&batch[0], Job::Write(p, bytes) if p == &a && bytes == b"3"));
        assert!(matches!(&batch[1], Job::Remove(p) if p == &b));
    }

    #[test]
    fn tail_skips_the_cut_line_and_dates_are_utc() {
        let dir = TestDir::new();
        let store = open(&dir);
        let items: Vec<Item> = (0..2000).map(|i| Item::new(Kind::Assistant, format!("line {i} {}", "x".repeat(100)))).collect();
        store.save_items("t", &items);
        store.flush();
        let tail = store.read_tail("t");
        assert!(!tail.is_empty() && tail.len() < items.len());
        assert!(tail.last().unwrap().text.starts_with("line 1999 "));
        assert_eq!((ymd(0), ymd(1_700_000_000)), ("19700101".to_string(), "20231114".to_string()));
    }

    #[test]
    fn stale_approvals_expire_on_load() {
        let dir = TestDir::new();
        let store = open(&dir);
        store.save_items("t", &[Item::new(Kind::Approval { request: "9".into(), answer: None }, "Run a command")]);
        store.flush();
        assert_eq!(store.read_items("t")[0].kind, Kind::Approval { request: "9".into(), answer: Some(false) });
    }

    #[test]
    fn old_state_loads_with_agent_context_enabled_and_no_collapses() {
        let dir = TestDir::new();
        let store = open(&dir);
        fs::write(store.dir.join("state.json"), br#"{"projects":[],"settings":{"compact_cold":true,"auto_compact_pct":60,"auto_compact_workers":true,"codex_fallback":90},"threads":[{
            "id":"old","project":"p","title":"old","provider":"codex","model":"default","status":"Idle"
        }]}"#).unwrap();
        let st = store.load();
        assert!(st.notice.is_none() && st.settings.agent_context && !st.settings.task_routing);
        let saved = serde_json::to_value(&st.settings).unwrap();
        for key in ["compact_cold", "auto_compact_pct", "auto_compact_workers", "codex_fallback"] {
            assert!(saved.get(key).is_none());
        }
        assert_eq!(st.threads[0].last_active, 0);
        assert_eq!(st.threads[0].context.start, 0);
        assert!(st.threads[0].context.collapses.is_empty());
    }

    #[test]
    fn round_trip() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut st = State::default();
        st.projects.push(Project { id: "p".into(), name: "demo".into(), path: "/tmp".into(), archived: false });
        st.threads.push(Thread {
            id: "t".into(),
            name: String::new(),
            project: "p".into(),
            parent: None,
            title: "hello".into(),
            provider: Provider::Codex,
            model: "default".into(),
            effort: None,
            tier: None,
            status: Status::Idle,
            session: Some("s1".into()),
            depth: 0,
            final_text: None,
            last_turn_stopped: false,
            usage: Default::default(),
            turn: 0,
            archived: false,
            queue: vec![],
            queue_images: vec![],
            last_active: 0,
            context_tokens: 0,
            context_window: 0,
            context: Default::default(),
            touched_paths: vec![],
            change_trees: Default::default(),
            scout: false,
            routed_note: None,
            tried_providers: Vec::new(),
            resume_at: None,
            resume_text: None,
            handoff: None,
            harness: Default::default(),
            cwd: None,
            worktree_pending: false,
            rev: 0,
            items: vec![Item::new(Kind::User, "hi"), Item::new(Kind::Approval { request: "7".into(), answer: Some(true) }, "Run")],
            loaded: true,
            touched: None,
        });
        store.save_meta(&st);
        store.save_items("t", &st.threads[0].items);
        store.flush();
        let back = store.load();
        assert_eq!(back.threads[0].session.as_deref(), Some("s1"));
        assert!(back.threads[0].items.is_empty(), "transcripts load lazily");
        let items = store.read_items("t");
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].kind, Kind::Approval { request: "7".into(), answer: Some(true) });
    }

    fn ino(store: &Store, id: &str) -> u64 {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(store.thread_path(id)).unwrap().ino()
    }

    #[test]
    fn finished_items_are_appended_not_rewritten() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut items: Vec<Item> = vec![Item::new(Kind::User, "go")];
        store.save_items("t", &items);
        store.flush();
        let first = ino(&store, "t");
        for n in 0..30 {
            items.push(Item::new(Kind::Assistant, format!("reply {n}")));
            let mut streaming = Item::new(Kind::Assistant, "partial");
            streaming.done = false;
            let mut view = items.clone();
            view.push(streaming);
            store.save_items("t", &view);
            store.flush();
            assert_eq!(store.read_items("t").len(), view.len(), "the in-flight tail survives a kill");
        }
        store.save_items("t", &items);
        store.flush();
        assert_eq!(ino(&store, "t"), first, "no rewrite happened");
        let back = store.read_items("t");
        assert_eq!(back.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>());
        assert_eq!((back.len(), back[30].text.as_str()), (31, "reply 29"));
    }

    #[test]
    fn failed_rewrite_skips_dependent_splices_and_retries_the_full_transcript() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut items = vec![Item::new(Kind::User, "original")];
        store.save_items("t", &items);
        store.flush();

        let path = store.thread_path("t");
        let original = path.with_extension("saved");
        let original_bytes = fs::read(&path).unwrap();
        fs::rename(&path, &original).unwrap();
        // A directory at the destination makes the final publish fail regardless of the staging name.
        fs::create_dir(&path).unwrap();
        items[0].text = "changed".into();
        store.save_items("t", &items);
        store.tx.send(Job::Splice(path.clone(), 0, b"bad tail\n".to_vec()));
        store.flush();
        assert_eq!(fs::read(&original).unwrap(), original_bytes);
        assert_eq!(store.read_logs(1).lines().filter(|line| line.contains("store_error")).count(), 1);

        fs::remove_dir(&path).unwrap();
        fs::rename(original, path).unwrap();
        items.push(Item::new(Kind::Assistant, "reply"));
        store.save_items("t", &items);
        store.flush();
        let saved = store.read_items("t");
        assert_eq!((saved[0].text.as_str(), saved[1].text.as_str()), ("changed", "reply"));
    }

    #[test]
    fn a_changed_finished_item_rewrites_the_file() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut items = vec![Item::new(Kind::User, "go"), Item::new(Kind::Approval { request: "1".into(), answer: None }, "Run")];
        store.save_items("t", &items);
        items[1].kind = Kind::Approval { request: "1".into(), answer: Some(true) };
        items.push(Item::new(Kind::Assistant, "after"));
        store.save_items("t", &items);
        store.flush();
        let first = ino(&store, "t");
        assert_eq!(store.read_items("t")[1].kind, Kind::Approval { request: "1".into(), answer: Some(true) });
        items.push(Item::new(Kind::Assistant, "more"));
        store.save_items("t", &items);
        store.flush();
        assert_eq!(ino(&store, "t"), first, "answered before it was persisted, so it is appended after");
        items[1].kind = Kind::Approval { request: "1".into(), answer: Some(false) };
        items[0].text = "edited".into();
        store.save_items("t", &items);
        store.flush();
        assert_ne!(ino(&store, "t"), first, "an edit to a persisted item rewrites");
        let back = store.read_items("t");
        assert_eq!(
            (back.len(), back[0].text.as_str(), &back[1].kind),
            (4, "edited", &Kind::Approval { request: "1".into(), answer: Some(false) })
        );
        store.forget("t");
        store.save_items("t", &items);
        store.flush();
        assert_eq!(store.read_items("t").len(), 4);
    }
}

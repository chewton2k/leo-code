use crate::state::{Item, Kind, State};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LOG_DAYS: u64 = 7;
const BACKUP_DAYS: u64 = 30;
const KEEP_BACKUPS: usize = 3;
const TAIL: u64 = 64 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum Durability {
    Full,
    Ordered,
}

enum Job {
    Write(PathBuf, Vec<u8>, Durability),
    Append(PathBuf, Vec<u8>),
    Drafts(Vec<MessageDraft>),
    /// Cut the file to the given length, then append: keeps the finished prefix, replaces the in-flight tail.
    Splice(PathBuf, u64, Vec<u8>, Durability, u64),
    Remove(PathBuf),
    SweepAttachments(HashSet<std::ffi::OsString>),
    Prune,
    Flush(mpsc::Sender<bool>),
}

/// Bounded-growth writer queue: a new `Write` or `Remove` immediately drops older pending
/// `Write`/`Splice` jobs for the same path so a stalled disk cannot pile up duplicate snapshots.
struct WriteQueue {
    inner: Mutex<VecDeque<Job>>,
    ready: Condvar,
    closed: AtomicBool,
}

impl Job {
    fn edits(&self, path: &Path) -> bool {
        matches!(self, Job::Write(p, ..) | Job::Splice(p, ..) if p == path)
    }
}

impl WriteQueue {
    fn holds(&self, path: &Path) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|job| job.edits(path))
    }

    fn new() -> Arc<Self> {
        Arc::new(Self { inner: Mutex::new(VecDeque::new()), ready: Condvar::new(), closed: AtomicBool::new(false) })
    }

    fn send(&self, mut job: Job) {
        let mut q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match &mut job {
            Job::Write(path, _, durability) => {
                if supersede(&mut q, path) {
                    *durability = Durability::Full;
                }
            }
            Job::Remove(path) => {
                supersede(&mut q, path);
            }
            Job::Prune => {
                q.retain(|j| !matches!(j, Job::Prune));
            }
            Job::Drafts(_) => {
                q.retain(|j| !matches!(j, Job::Drafts(_)));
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

fn supersede(q: &mut VecDeque<Job>, path: &Path) -> bool {
    let start = q.iter().rposition(|j| matches!(j, Job::Flush(_))).map_or(0, |i| i + 1);
    let newer = q.split_off(start);
    let mut full = false;
    q.extend(newer.into_iter().filter(|j| match j {
        Job::Write(p, _, durability) | Job::Splice(p, _, _, durability, _) if p == path => {
            full |= *durability == Durability::Full;
            false
        }
        _ => true,
    }));
    full
}

/// A full write supersedes earlier writes and splices for its file within the batch.
fn coalesce(batch: Vec<Job>) -> Vec<Job> {
    let mut last = HashMap::new();
    for (i, job) in batch.iter().enumerate() {
        if let Job::Write(path, ..) = job {
            last.insert(path.clone(), i);
        }
    }
    batch
        .into_iter()
        .enumerate()
        .filter(|(i, job)| !matches!(job, Job::Write(path, ..) | Job::Splice(path, ..) if last.get(path).is_some_and(|end| i < end)))
        .map(|(_, job)| job)
        .collect()
}

fn splice(path: &Path, keep: u64, mut tail: impl Read, durability: Durability) -> std::io::Result<()> {
    atomic_stage(path, durability, |tmp| {
        if fs::copy(path, tmp)? < keep {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "transcript prefix is missing"));
        }
        let mut f = fs::OpenOptions::new().write(true).open(tmp)?;
        f.set_len(keep)?;
        f.seek(SeekFrom::Start(keep))?;
        std::io::copy(&mut tail, &mut f)?;
        Ok(f)
    })
}

pub(crate) fn now_ms() -> u64 {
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
/// changes if any of them is edited, so an edited item forces a rewrite from `turn`, or of the whole file.
struct Disk {
    count: usize,
    bytes: u64,
    hash: DefaultHasher,
    /// The same three up to the latest request, which is saved before its snapshot is known.
    turn: Option<(usize, u64, DefaultHasher)>,
    marks: Option<u64>,
    stamp: Option<Stamp>,
    landing: Landing,
}

#[derive(Clone, Copy, PartialEq)]
enum Landing {
    Landed,
    Queued,
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    len: u64,
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn of(m: &fs::Metadata) -> Self {
        Stamp { len: m.len(), inode: m.ino(), modified: (m.mtime(), m.mtime_nsec()), changed: (m.ctime(), m.ctime_nsec()) }
    }

    fn at(path: &Path) -> Option<Self> {
        fs::metadata(path).ok().map(|m| Self::of(&m))
    }
}

type DiskMap = Mutex<HashMap<PathBuf, Disk>>;

fn land(disk: &DiskMap, path: &Path, stamp: Option<Stamp>, rest: &[Job], queue: &WriteQueue) {
    let mut disk = disk.lock().unwrap_or_else(|e| e.into_inner());
    let Some(known) = disk.get_mut(path).filter(|d| d.landing != Landing::Landed) else { return };
    let waiting = rest.iter().any(|job| job.edits(path)) || queue.holds(path);
    if stamp.is_some() && known.landing == Landing::Queued {
        known.stamp = stamp;
        known.landing = if waiting { Landing::Queued } else { Landing::Landed };
    } else if waiting || stamp.is_none() {
        known.landing = Landing::Failed;
    } else {
        disk.remove(path);
    }
}

/// An item that can no longer change: done, and not an approval still waiting for an answer.
fn settled(i: &Item) -> bool {
    i.done && !matches!(i.kind, Kind::Approval { answer: None, .. })
}

fn feed(h: &mut DefaultHasher, i: &Item) {
    let Item { id, kind, text, detail, done, attachments, approval_generation: _, promoted_turn, snapshot, diff, dispatch, running: _, pictures, peer } = i;
    (id, text, detail, done, attachments, promoted_turn, snapshot, diff, peer, std::mem::discriminant(kind)).hash(h);
    dispatch.as_ref().map(|d| (d.provider, &d.model, &d.why)).hash(h);
    pictures.iter().map(|p| (&p.path, p.time)).collect::<Vec<_>>().hash(h);
    match kind {
        Kind::Approval { request, answer } => (request, answer).hash(h),
        Kind::Child { thread } => thread.hash(h),
        Kind::Review { by, state } | Kind::Opinion { by, state } => (by, state).hash(h),
        Kind::Check { state, ms, then, tries } => (state, ms, then, tries).hash(h),
        Kind::User | Kind::Assistant | Kind::Tool | Kind::Notice | Kind::Thinking => {}
    }
}

fn holds_prefix(path: &Path, keep: u64, prefix: u64) -> bool {
    let mut bytes = Vec::new();
    let read = fs::File::open(path).and_then(|f| f.take(keep).read_to_end(&mut bytes));
    let mut h = DefaultHasher::new();
    read.is_ok_and(|n| n as u64 == keep)
        && bytes.split_inclusive(|b| *b == b'\n').all(|line| serde_json::from_slice::<Item>(line).map(|i| feed(&mut h, &i)).is_ok())
        && h.finish() == prefix
}

fn marks(items: &[Item]) -> u64 {
    let mut h = DefaultHasher::new();
    for i in items {
        match &i.kind {
            Kind::Approval { answer, .. } => answer.hash(&mut h),
            Kind::Review { state, .. } | Kind::Opinion { state, .. } => state.hash(&mut h),
            Kind::Check { state, ms, then, tries } => (state, ms, then, tries).hash(&mut h),
            Kind::Child { .. } | Kind::User | Kind::Assistant | Kind::Tool | Kind::Notice | Kind::Thinking => {}
        }
        (i.pictures.len(), i.dispatch.is_some(), i.peer.is_some()).hash(&mut h);
        (&i.id, i.text.len(), i.detail.len(), i.diff.len(), i.done, i.attachments.len(), i.promoted_turn, i.snapshot.as_ref().map(|s| s.len()), std::mem::discriminant(&i.kind)).hash(&mut h);
    }
    h.finish()
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct EditorDraft {
    pub root: String,
    pub path: String,
    pub saved: String,
    pub buffer: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MessageDraft {
    pub key: String,
    pub text: String,
    #[serde(default)]
    pub pastes: HashMap<String, String>,
    #[serde(default)]
    pub images: Vec<PathBuf>,
    #[serde(default)]
    pub at: i64,
}

const MESSAGE_DRAFTS: &str = "message-drafts.json";

fn write_message_drafts(root: &Path, drafts: Vec<MessageDraft>) -> Result<(), String> {
    let path = root.join(MESSAGE_DRAFTS);
    if drafts.is_empty() {
        return remove_if_exists(&path).map_err(|e| e.to_string());
    }
    let safe: Vec<MessageDraft> = drafts.into_iter().map(|draft| {
        let (text, pastes) = crate::memory::strip_secrets(&draft.text, &draft.pastes, "[key not saved]", |_| false);
        MessageDraft { text, pastes, ..draft }
    }).collect();
    let bytes = serde_json::to_vec(&safe).map_err(|e| e.to_string())?;
    atomic_replace(&path, &bytes, Durability::Full).map_err(|e| e.to_string())
}

/// Callers serialize under the state lock (fast); one writer thread does the fsync'd writes in
/// order, so a slow disk never stalls the UI, which takes the same lock every frame.
pub struct Store {
    dir: PathBuf,
    tx: Arc<WriteQueue>,
    /// Transcript path -> its finished prefix after queued writes. Locked innermost.
    disk: Arc<DiskMap>,
    damaged_blocked: Mutex<HashSet<PathBuf>>,
    meta_blocked: AtomicBool,
    editor_drafts_blocked: AtomicBool,
    message_drafts_blocked: AtomicBool,
    message_drafts_failed: Arc<AtomicBool>,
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
        let _ = fs::create_dir_all(dir.join("pr-findings"));
        let _ = fs::create_dir_all(dir.join("viewed"));
        prune_logs(&dir);
        prune_state_backups(&dir);
        let tx = WriteQueue::new();
        let rx = Arc::clone(&tx);
        let root = dir.clone();
        let disk = Arc::new(Mutex::new(HashMap::new()));
        let writer_disk = Arc::clone(&disk);
        let message_drafts_failed = Arc::new(AtomicBool::new(false));
        let drafts_failed = Arc::clone(&message_drafts_failed);
        std::thread::spawn(move || {
            let mut failed = HashSet::new();
            while let Some(batch) = rx.recv_batch() {
                let mut jobs = coalesce(batch).into_iter();
                while let Some(job) = jobs.next() {
                    let (path, len, result) = match job {
                        Job::Write(path, bytes, durability) => {
                            failed.remove(&path);
                            let result = match durability {
                                Durability::Full => atomic_write(&path, &bytes),
                                Durability::Ordered => atomic_replace(&path, &bytes, durability).map_err(|e| e.to_string()),
                            };
                            (path, bytes.len() as u64, result)
                        }
                        Job::Splice(path, keep, bytes, durability, prefix) => {
                            // Already queued splices still depend on the failed write.
                            if failed.contains(&path) {
                                land(&writer_disk, &path, None, jobs.as_slice(), &rx);
                                continue;
                            }
                            let Some(known) = writer_disk.lock().unwrap_or_else(|e| e.into_inner()).get(&path).map(|d| d.stamp) else { continue };
                            let result = if (known.is_some() && known == Stamp::at(&path)) || holds_prefix(&path, keep, prefix) {
                                splice(&path, keep, bytes.as_slice(), durability).map_err(|e| e.to_string())
                            } else {
                                Err("the file changed outside Leo".into())
                            };
                            (path, keep + bytes.len() as u64, result)
                        }
                        Job::Append(path, bytes) => {
                            append(&path, &bytes);
                            continue;
                        }
                        Job::Remove(path) => {
                            let _ = fs::remove_file(&path);
                            remove_damaged_transcripts(&path);
                            failed.remove(&path);
                            continue;
                        }
                        Job::Drafts(drafts) => {
                            if let Err(error) = write_message_drafts(&root, drafts) {
                                drafts_failed.store(true, Ordering::Relaxed);
                                append(&log_path(&root, now_ms()), &log_line(now_ms(), "store_error", "", json!({"file": MESSAGE_DRAFTS, "error": error})));
                            }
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
                            let _ = done.send(!failed.contains(&root.join("state.json")));
                            continue;
                        }
                    };
                    let stamp = result.is_ok().then(|| Stamp::at(&path)).flatten().filter(|stamp| stamp.len == len);
                    land(&writer_disk, &path, stamp, jobs.as_slice(), &rx);
                    if let Err(e) = result {
                        eprintln!("leo: could not save {}: {e}", path.display());
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                        let ms = now_ms();
                        append(&log_path(&root, ms), &log_line(ms, "store_error", "", json!({"file": name, "error": e})));
                        failed.insert(path);
                    }
                }
            }
        });
        Store {
            dir, tx, disk, damaged_blocked: Mutex::default(), meta_blocked: AtomicBool::new(false),
            editor_drafts_blocked: AtomicBool::new(false), message_drafts_blocked: AtomicBool::new(false), message_drafts_failed,
        }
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

    pub fn read_secret(&self, name: &str) -> Option<String> {
        self.try_read_secret(name).ok().flatten()
    }

    pub fn try_read_secret(&self, name: &str) -> std::io::Result<Option<String>> {
        match fs::read_to_string(self.dir.join("mcp").join(name)) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn remove_secret(&self, name: &str) {
        let _ = fs::remove_file(self.dir.join("mcp").join(name));
    }

    pub fn save_secret(&self, name: &str, value: &str) -> Result<(), String> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
        let folder = self.dir.join("mcp");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder).map_err(|e| e.to_string())?;
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        atomic_stage(&folder.join(name), Durability::Full, |tmp| {
            let mut staged = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(tmp)?;
            staged.write_all(value.as_bytes())?;
            Ok(staged)
        })
        .map_err(|e| e.to_string())
    }

    /// Wait until every queued write is on disk.
    pub fn flush(&self) {
        self.state_saved();
    }

    pub(crate) fn state_saved(&self) -> bool {
        let (done, wait) = mpsc::channel();
        self.tx.send(Job::Flush(done));
        wait.recv().unwrap_or(false) && !self.meta_blocked.load(Ordering::Relaxed)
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
        let started = std::time::Instant::now();
        while unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            if started.elapsed() > Duration::from_secs(1) {
                return Err("leo is already running".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(f)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn icon_path(&self, project: &str) -> PathBuf {
        self.dir.join("icons").join(format!("{project}.png"))
    }

    pub fn save_icon(&self, project: &str, png: &[u8]) -> Result<(), String> {
        let path = self.icon_path(project);
        fs::create_dir_all(self.dir.join("icons")).map_err(|e| e.to_string())?;
        atomic_write(&path, png)
    }

    pub fn remove_icon(&self, project: &str) {
        let _ = remove_if_exists(&self.icon_path(project));
    }

    pub fn captain_home(&self, thread: &str) -> PathBuf {
        let home = self.dir.with_extension("captains").join(thread);
        let _ = fs::create_dir_all(&home);
        home
    }

    pub fn remove_captain_home(&self, thread: &str) {
        let _ = fs::remove_dir_all(self.dir.with_extension("captains").join(thread));
    }

    pub fn chat_home(&self, thread: &str) -> PathBuf {
        self.dir.with_extension(crate::state::CHATS).join(thread)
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

    pub fn save_sound(&self, ext: &str, bytes: &[u8]) -> Result<(), String> {
        let dir = self.dir.join("sounds");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("alert.{ext}"));
        atomic_write(&path, bytes)?;
        for old in fs::read_dir(&dir).into_iter().flatten().flatten().filter(|old| old.path() != path) {
            let _ = fs::remove_file(old.path());
        }
        Ok(())
    }

    pub fn save_attachment(dir: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
        Self::save_attachment_as(dir, bytes, "png")
    }

    pub fn save_attachment_as(dir: &Path, bytes: &[u8], ext: &str) -> Result<PathBuf, String> {
        if ext.is_empty() || ext.len() > 10 || !ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
            return Err("invalid attachment extension".into());
        }
        let dir = dir.join("attachments");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4()));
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
                distrust_restored(&mut state);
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
                format!("Your saved state was {problem}. The old file is kept in Leo's data folder.")
            }
            Err(e) => {
                self.meta_blocked.store(true, Ordering::Relaxed);
                eprintln!("leo: {} was {problem} ({error}) and could not be moved: {e}", path.display());
                format!("Your saved state was {problem} and could not be moved. Saving state is disabled until you restart Leo.")
            }
        };
        let backup = backup();
        let recovery = if backup.is_some() { "Leo restored the last good copy." } else { "Leo started fresh." };
        let mut st = backup.unwrap_or_default();
        distrust_restored(&mut st);
        st.notice = Some(format!("{notice} {recovery}"));
        st
    }

    /// A transcript from disk. Approvals still open in it belong to a provider process that no
    /// longer exists (threads waiting on one are never unloaded), so they come back expired.
    pub fn read_items(&self, thread: &str) -> Vec<Item> {
        self.read_items_for_restart(thread).0
    }

    pub(crate) fn read_items_for_restart(&self, thread: &str) -> (Vec<Item>, bool) {
        let path = self.thread_path(thread);
        let waiting_save = self.disk.lock().unwrap_or_else(|e| e.into_inner()).get(&path).is_some_and(|d| d.landing == Landing::Queued);
        if waiting_save {
            self.flush();
        }
        let mut bytes = Vec::new();
        let mut known = Disk { count: 0, bytes: 0, hash: DefaultHasher::new(), turn: None, marks: None, stamp: None, landing: Landing::Landed };
        let read = match fs::File::open(&path) {
            Ok(mut f) => {
                known.stamp = f.metadata().ok().filter(|_| fs::OpenOptions::new().write(true).open(&path).is_ok()).map(|m| Stamp::of(&m));
                f.read_to_end(&mut bytes)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (vec![], false),
            Err(e) => Err(e),
        };
        let mut damaged = read.is_err();
        let mut waiting = false;
        let mut prefix = true;
        let mut items: Vec<_> = bytes.split_inclusive(|b| *b == b'\n').filter_map(|line| {
            match serde_json::from_slice::<Item>(line) {
                Ok(mut item) => {
                    prefix &= settled(&item);
                    if prefix {
                        feed(&mut known.hash, &item);
                        known.count += 1;
                        known.bytes += line.len() as u64;
                    }
                    if let Kind::Approval { answer: answer @ None, .. } = &mut item.kind {
                        waiting = true;
                        *answer = Some(false);
                        item.diff.clear();
                    }
                    Some(item)
                }
                Err(_) => {
                    damaged = true;
                    None
                }
            }
        }).collect();
        if damaged {
            let mut blocked = self.damaged_blocked.lock().unwrap_or_else(|e| e.into_inner());
            let notice = match keep_damaged_transcript(&path, read.is_ok().then_some(bytes.as_slice())) {
                Ok(kept) => {
                    blocked.remove(&path);
                    format!("Part of this thread's history could not be read. The original was kept at {}.", kept.display())
                }
                Err(error) => {
                    blocked.insert(path.clone());
                    format!("Part of this thread's history could not be read. Saving this transcript is disabled to preserve {} ({error}).", path.display())
                }
            };
            items.push(Item::new(Kind::Notice, notice));
        } else if bytes.ends_with(b"\n") && known.stamp.is_some_and(|stamp| stamp.len == bytes.len() as u64) {
            self.disk.lock().unwrap_or_else(|e| e.into_inner()).entry(path).or_insert(known);
        }
        (items, waiting)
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
        self.write_meta(st, Durability::Full);
    }

    pub fn checkpoint_meta(&self, st: &State) {
        self.write_meta(st, Durability::Ordered);
    }

    fn write_meta(&self, st: &State, durability: Durability) {
        if !self.meta_blocked.load(Ordering::Relaxed)
            && let Ok(bytes) = serde_json::to_vec(st)
        {
            self.tx.send(Job::Write(self.dir.join("state.json"), bytes, durability));
        }
    }

    /// Rewrites the file only when a finished item changed; otherwise keeps the finished prefix and
    /// replaces just the in-flight tail after it, so a long transcript is not rewritten every checkpoint.
    pub fn save_items(&self, thread: &str, items: &[Item]) {
        self.write_items(thread, items, Durability::Full);
    }

    pub fn checkpoint_items(&self, thread: &str, items: &[Item]) {
        self.write_items(thread, items, Durability::Ordered);
    }

    fn write_items(&self, thread: &str, items: &[Item], durability: Durability) {
        let path = self.thread_path(thread);
        if self.damaged_blocked.lock().unwrap_or_else(|e| e.into_inner()).contains(&path) {
            return;
        }
        let mut disk = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        let done = items.iter().take_while(|i| settled(i)).count();
        let holds = |count: usize, hash: &DefaultHasher| {
            let mut h = DefaultHasher::new();
            count <= done && {
                items[..count].iter().for_each(|i| feed(&mut h, i));
                h.finish() == hash.finish()
            }
        };
        let known = disk.get(&path).filter(|d| match d.landing {
            Landing::Landed => d.stamp.is_some() && d.stamp == Stamp::at(&path),
            Landing::Queued => true,
            Landing::Failed => false,
        });
        let keep = known.and_then(|d| {
            let whole = match (durability, d.marks) {
                (Durability::Ordered, Some(known)) => d.count <= done && marks(&items[..d.count]) == known,
                _ => holds(d.count, &d.hash),
            };
            let (count, bytes, hash) = if whole {
                (d.count, d.bytes, d.hash.clone())
            } else {
                d.turn.clone().filter(|(count, _, hash)| *count > 0 && holds(*count, hash))?
            };
            Some((count, bytes, d.stamp, hash))
        });
        let mut turn = known.filter(|_| keep.is_some()).and_then(|d| d.turn.clone());
        let mut h = keep.as_ref().map_or_else(DefaultHasher::new, |(.., hash)| hash.clone());
        let (spliced, prefix) = (keep.is_some(), h.finish());
        let (from, offset, stamp) = keep.map(|(count, bytes, stamp, _)| (count, bytes, stamp)).unwrap_or_default();
        let mut bytes = offset;
        let asked = items[..done].iter().rposition(|i| i.kind == Kind::User);
        let mut out = Vec::new();
        for (n, i) in items.iter().enumerate().skip(from) {
            let Ok(line) = serde_json::to_string(i) else { continue };
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
            if n < done {
                if asked == Some(n) {
                    turn = Some((n, bytes, h.clone()));
                }
                feed(&mut h, i);
                bytes += line.len() as u64 + 1;
            }
        }
        disk.insert(path.clone(), Disk { count: done, bytes, hash: h, turn, marks: Some(marks(&items[..done])), stamp, landing: Landing::Queued });
        self.tx.send(if spliced { Job::Splice(path, offset, out, durability, prefix) } else { Job::Write(path, out, durability) });
    }

    pub fn touch_attachments(&self, paths: &[String]) {
        let dir = self.dir.join("attachments");
        for path in paths.iter().map(Path::new).filter(|p| p.starts_with(&dir)) {
            if let Ok(file) = fs::File::options().append(true).open(path) {
                let _ = file.set_modified(SystemTime::now());
            }
        }
    }

    /// Drop what is known of this thread's file (its transcript was dropped from memory), unless a save is still queued, the last one failed or saving is off: then it says no.
    pub fn forget(&self, thread: &str) -> bool {
        let path = self.thread_path(thread);
        if self.damaged_blocked.lock().unwrap_or_else(|e| e.into_inner()).contains(&path) {
            return false;
        }
        let mut disk = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        if disk.get(&path).is_some_and(|d| d.landing == Landing::Landed) {
            disk.remove(&path);
        }
        !disk.contains_key(&path)
    }

    /// Queued behind any pending write of the same file, so the delete wins.
    pub fn remove_items(&self, thread: &str) {
        let path = self.thread_path(thread);
        self.disk.lock().unwrap_or_else(|e| e.into_inner()).remove(&path);
        self.tx.send(Job::Remove(path));
    }

    pub(crate) fn load_editor_drafts(&self) -> Result<Vec<EditorDraft>, String> {
        let path = self.dir.join("editor-drafts.json");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => {
                self.editor_drafts_blocked.store(true, Ordering::Relaxed);
                return Err(format!("Could not read editor drafts at {} ({e}).", path.display()));
            }
        };
        match serde_json::from_slice(&bytes) {
            Ok(drafts) => Ok(drafts),
            Err(error) => {
                let kept = path.with_extension(format!("damaged-{}.json", uuid::Uuid::new_v4()));
                match fs::rename(&path, &kept) {
                    Ok(()) => Err(format!("Could not read editor drafts. The original was kept at {} ({error}).", kept.display())),
                    Err(e) => {
                        self.editor_drafts_blocked.store(true, Ordering::Relaxed);
                        Err(format!("Could not read or move editor drafts at {} ({error}; {e}).", path.display()))
                    }
                }
            }
        }
    }

    pub(crate) fn save_editor_drafts(&self, drafts: &[EditorDraft]) -> Result<(), String> {
        if self.editor_drafts_blocked.load(Ordering::Relaxed) {
            return Err("The previous editor recovery file could not be read or moved".into());
        }
        let path = self.dir.join("editor-drafts.json");
        if drafts.is_empty() {
            return remove_if_exists(&path).map_err(|e| e.to_string());
        }
        atomic_write(&path, &serde_json::to_vec(drafts).map_err(|e| e.to_string())?)
    }

    pub(crate) fn load_message_drafts(&self) -> Vec<MessageDraft> {
        let path = self.dir.join(MESSAGE_DRAFTS);
        let error = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(drafts) => return drafts,
                Err(error) => error.to_string(),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return vec![],
            Err(e) => e.to_string(),
        };
        let kept = path.with_extension(format!("damaged-{}.json", uuid::Uuid::new_v4()));
        if fs::rename(&path, &kept).is_err() {
            self.message_drafts_blocked.store(true, Ordering::Relaxed);
        }
        self.log("store_error", "", json!({"file": MESSAGE_DRAFTS, "error": error}));
        vec![]
    }

    pub(crate) fn save_message_drafts(&self, drafts: Vec<MessageDraft>) {
        if self.message_drafts_blocked.load(Ordering::Relaxed) {
            self.message_drafts_failed.store(true, Ordering::Relaxed);
        } else {
            self.tx.send(Job::Drafts(drafts));
        }
    }

    pub(crate) fn message_drafts_failed(&self) -> bool {
        self.message_drafts_failed.load(Ordering::Relaxed)
    }

    pub(crate) fn sweep_attachments(&self, st: &State) {
        let mut queued: HashSet<std::ffi::OsString> = st.threads.iter().flat_map(|t| t.queue_images.iter().flatten())
            .filter_map(|path| Path::new(path).file_name().map(ToOwned::to_owned)).collect();
        for msg in st.threads.iter().flat_map(|t| &t.queue) {
            queued.extend(attachment_names(msg));
        }
        for later in st.threads.iter().flat_map(|t| &t.later) {
            queued.extend(later.images.iter().filter_map(|path| Path::new(path).file_name().map(ToOwned::to_owned)));
            queued.extend(attachment_names(&later.text));
        }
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
            self.tx.send(Job::Write(path, bytes, Durability::Full));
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

    pub(crate) fn read_pr_findings(&self, project: &str) -> Option<Vec<u8>> {
        fs::read(self.project_json_path("pr-findings", project)?).ok()
    }

    pub(crate) fn save_pr_findings(&self, project: &str, bytes: Vec<u8>) {
        if let Some(path) = self.project_json_path("pr-findings", project) {
            self.tx.send(Job::Write(path, bytes, Durability::Full));
        }
    }

    pub(crate) fn remove_pr_findings(&self, project: &str) {
        if let Some(path) = self.project_json_path("pr-findings", project) {
            self.tx.send(Job::Remove(path));
        }
    }

    pub(crate) fn save_pr_answers(&self, bytes: Vec<u8>) {
        self.tx.send(Job::Write(self.dir.join("pr-answers.json"), bytes, Durability::Full));
    }

    pub(crate) fn read_viewed(&self, project: &str) -> Option<Vec<u8>> {
        fs::read(self.project_json_path("viewed", project)?).ok()
    }

    pub(crate) fn save_viewed(&self, project: &str, bytes: Vec<u8>) {
        if let Some(path) = self.project_json_path("viewed", project) {
            self.tx.send(Job::Write(path, bytes, Durability::Full));
        }
    }

    pub(crate) fn remove_viewed(&self, project: &str) {
        if let Some(path) = self.project_json_path("viewed", project) {
            self.tx.send(Job::Remove(path));
        }
    }

    pub(crate) fn copilot_usage_path(&self) -> PathBuf {
        self.dir.join("copilot-usage.jsonl")
    }

    pub(crate) fn record_copilot_usage(&self, row: &crate::usage_log::Row) {
        let mut line = serde_json::to_vec(row).unwrap();
        line.push(b'\n');
        self.tx.send(Job::Append(self.copilot_usage_path(), line));
    }

    pub(crate) fn load_usage_cache(&self) -> Option<Vec<u8>> {
        fs::read(self.dir.join("usage-cache.json")).ok()
    }

    pub(crate) fn save_usage_cache(&self, bytes: Vec<u8>) {
        self.tx.send(Job::Write(self.dir.join("usage-cache.json"), bytes, Durability::Full));
        self.flush();
    }

    fn memory_path(&self, project: &str) -> Option<PathBuf> {
        self.project_json_path("memory", project)
    }

    fn project_json_path(&self, folder: &str, project: &str) -> Option<PathBuf> {
        let safe = !project.is_empty() && project.len() <= 128 && project.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        safe.then(|| self.dir.join(folder).join(format!("{project}.json")))
    }

    pub(crate) fn thread_path(&self, id: &str) -> PathBuf {
        self.dir.join("threads").join(format!("{id}.jsonl"))
    }
}

fn keep_damaged_transcript(path: &Path, bytes: Option<&[u8]>) -> std::io::Result<PathBuf> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let Some(bytes) = bytes else {
        let kept = path.with_file_name(format!("{stem}.damaged-{}.jsonl", uuid::Uuid::new_v4()));
        fs::rename(path, &kept)?;
        return Ok(kept);
    };
    let hash = bytes.iter().fold(0xcbf29ce484222325u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3));
    let mut collision = 0;
    loop {
        let kept = path.with_file_name(format!("{stem}.damaged-{hash:016x}-{collision}.jsonl"));
        match fs::read(&kept) {
            Ok(saved) if saved.as_slice() == bytes => return Ok(kept),
            Ok(_) => collision += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                atomic_replace(&kept, bytes, Durability::Full)?;
                return Ok(kept);
            }
            Err(e) => return Err(e),
        }
    }
}

fn remove_damaged_transcripts(path: &Path) {
    if let (Some(dir), Some(stem), Some(ext)) = (path.parent(), path.file_stem(), path.extension())
        && (ext == "jsonl" || stem.to_string_lossy().starts_with("journal-"))
    {
        let prefix = format!("{}.damaged-", stem.to_string_lossy());
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(&prefix) && Path::new(&*name).extension() == Some(ext) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn attachment_names(text: &str) -> Vec<std::ffi::OsString> {
    text.split("attachments/")
        .skip(1)
        .filter_map(|rest| {
            let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ':' | ')' | ']' | '>' | '\\')).unwrap_or(rest.len());
            let name = rest[..end].trim_end_matches('.');
            (!name.is_empty()).then(|| std::ffi::OsString::from(name))
        })
        .collect()
}

fn sweep_attachments(root: &Path, mut referenced: HashSet<std::ffi::OsString>, cutoff: SystemTime) -> std::io::Result<()> {
    let attachments = root.join("attachments");
    if !fs::symlink_metadata(&attachments).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    let mut unreadable = match fs::read(root.join(MESSAGE_DRAFTS)) {
        Ok(drafts) => String::from_utf8_lossy(&drafts).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    for entry in fs::read_dir(root.join("threads"))? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "jsonl") && !entry.file_type()?.is_dir() {
            for line in BufReader::new(fs::File::open(path)?).split(b'\n') {
                let line = line?;
                let Ok(row) = serde_json::from_slice::<Value>(&line) else {
                    unreadable.push_str(&String::from_utf8_lossy(&line));
                    continue;
                };
                if let Some(paths) = row.get("attachments").and_then(Value::as_array) {
                    referenced.extend(paths.iter().filter_map(Value::as_str).filter_map(|path| Path::new(path).file_name().map(ToOwned::to_owned)));
                }
                if let Some(text) = row.get("text").and_then(Value::as_str) {
                    referenced.extend(attachment_names(text));
                }
            }
        }
    }
    for entry in fs::read_dir(attachments)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry.metadata()?.modified()? < cutoff
            && !referenced.contains(&entry.file_name())
            && !entry.file_name().to_str().is_some_and(|name| unreadable.contains(name))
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

fn distrust_restored(st: &mut State) {
    st.settings.remote = false;
    for s in st.schedules.iter_mut().filter(|s| s.enabled) {
        (s.enabled, s.missed_at) = (false, None);
        s.note = "Restored from a backup, so this is paused. Check it before turning it on.".into();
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
        && let Err(error) = atomic_replace(&path.with_extension("json.bak"), &previous, Durability::Full)
    {
        eprintln!("leo: could not replace the state backup: {error}");
    }
    atomic_replace(path, bytes, Durability::Full).map_err(|e| e.to_string())
}

fn atomic_replace(path: &Path, bytes: &[u8], durability: Durability) -> std::io::Result<()> {
    atomic_stage(path, durability, |tmp| {
        let mut staged = fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
        staged.write_all(bytes)?;
        Ok(staged)
    })
}

fn remove_if_exists(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn order(file: &fs::File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    if unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(file), libc::F_BARRIERFSYNC) } != -1 {
        return Ok(());
    }
    file.sync_data()
}

fn atomic_stage(path: &Path, durability: Durability, stage: impl FnOnce(&Path) -> std::io::Result<fs::File>) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    // Reclaim an interrupted stage without following a link or touching the published file.
    remove_if_exists(&tmp)?;
    let push = |file: fs::File| match durability {
        Durability::Full => file.sync_all(),
        Durability::Ordered => order(&file),
    };
    if let Err(error) = stage(&tmp).and_then(push).and_then(|_| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    // The rename is only durable once the directory entry is synced too.
    if durability == Durability::Full
        && let Some(dir) = path.parent().and_then(|d| fs::File::open(d).ok())
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use crate::state::*;

    type Tamper = (&'static str, fn(&Path));

    fn open(dir: &TestDir) -> Store {
        Store::open(PathBuf::from(dir.file("scratch", b"")).with_file_name("data"))
    }

    #[test]
    fn splice_failure_leaves_the_original_and_cleans_the_stage() {
        struct FailingTail;

        impl Read for FailingTail {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("injected tail failure"))
            }
        }

        let dir = TestDir::new();
        let path = PathBuf::from(dir.file("t.jsonl", b"prefix\noriginal tail\n"));
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, b"stale").unwrap();
        let tail = (&b"partial tail\n"[..]).chain(FailingTail);
        assert!(splice(&path, 7, tail, Durability::Ordered).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"prefix\noriginal tail\n");
        assert!(!tmp.exists());
        splice(&path, 7, &b"new tail\n"[..], Durability::Full).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"prefix\nnew tail\n");
    }

    #[test]
    fn a_checkpoint_saves_what_a_full_save_would_and_leaves_the_backup() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut st = State::default();
        store.save_meta(&st);
        st.settings.max_procs = 3;
        store.checkpoint_meta(&st);
        let mut items = vec![Item::new(Kind::User, "ask")];
        store.checkpoint_items("t", &items);
        items.push(Item::new(Kind::Assistant, "answer"));
        store.checkpoint_items("t", &items);
        store.flush();
        assert_eq!(store.read_items("t"), items);
        let saved: State = serde_json::from_slice(&fs::read(store.dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved.settings.max_procs, 3);
        assert!(!store.dir.join("state.json.bak").exists());
    }

    #[test]
    fn a_newer_checkpoint_keeps_the_durability_of_the_save_it_replaces() {
        let queue = WriteQueue::new();
        let path = PathBuf::from("state.json");
        let write = |bytes: &[u8], durability| queue.send(Job::Write(path.clone(), bytes.to_vec(), durability));
        write(b"1", Durability::Full);
        let (done, _wait) = mpsc::channel();
        queue.send(Job::Flush(done));
        write(b"2", Durability::Ordered);
        assert_eq!(queue.inner.lock().unwrap().len(), 3, "the save a flush waits for stays ahead of it");
        write(b"3", Durability::Full);
        write(b"4", Durability::Ordered);
        let q = queue.inner.lock().unwrap();
        assert_eq!(q.len(), 3);
        assert!(matches!(q.back(), Some(Job::Write(_, bytes, Durability::Full)) if bytes == b"4"));
    }

    #[test]
    fn damaged_transcript_is_kept_once_and_good_rows_survive() {
        let dir = TestDir::new();
        let store = open(&dir);
        let path = store.thread_path("t");
        let before = Item::new(Kind::User, "before");
        let after = Item::new(Kind::Assistant, "after");
        let mut original = serde_json::to_vec(&before).unwrap();
        original.extend_from_slice(b"\ninvalid json\n\xff\n");
        original.extend(serde_json::to_vec(&after).unwrap());
        fs::write(&path, &original).unwrap();
        for (mode, unloads) in [(0o555, false), (0o755, true)] {
            fs::set_permissions(path.parent().unwrap(), std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
            store.read_items("t");
            assert_eq!(store.forget("t"), unloads, "a chat leo cannot save stays in memory: {mode:o}");
        }
        let recovered = store.read_items("t");
        assert_eq!(&recovered[..2], &[before, after]);
        let [notice] = &recovered[2..] else { panic!("missing damage notice") };
        assert_eq!(notice.kind, Kind::Notice);
        assert_eq!(store.read_items("t")[2].text, notice.text);
        let kept: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().map(|entry| entry.unwrap().path())
            .filter(|path| path.file_name().unwrap().to_str().unwrap().starts_with("t.damaged-")).collect();
        assert_eq!(kept.len(), 1);
        assert!(notice.text.contains(kept[0].file_name().unwrap().to_str().unwrap()));
        assert_eq!(fs::read(&kept[0]).unwrap(), original);
        store.save_items("t", &recovered);
        store.flush();
        assert_eq!(fs::read(&kept[0]).unwrap(), original);
        store.remove_items("t");
        store.flush();
        assert!(!path.exists() && !kept[0].exists());
        assert!(store.read_items("t").is_empty());
    }

    #[test]
    fn attachment_sweep_keeps_references_in_damaged_transcripts_and_recent_drafts() {
        let dir = TestDir::new();
        let store = open(&dir);
        let attachment = || Store::save_attachment(&store.dir, b"image").unwrap();
        let referenced = attachment();
        let damaged_ref = attachment();
        let queued = attachment();
        let torn_ref = attachment();
        let unused = attachment();
        let recent = attachment();
        let waiting = attachment();
        let waiting_text_ref = Store::save_attachment_as(&store.dir, b"waiting note", "txt").unwrap();
        let sent_text_ref = Store::save_attachment_as(&store.dir, b"sent note", "md").unwrap();
        let queued_text_ref = Store::save_attachment_as(&store.dir, b"queued note", "txt").unwrap();
        for path in [&referenced, &damaged_ref, &torn_ref, &queued, &unused, &sent_text_ref, &queued_text_ref, &waiting, &waiting_text_ref] {
            fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - Duration::from_secs(90_000)).unwrap();
        }
        let mut st = State::default();
        st.threads.push(serde_json::from_value(json!({
            "id": "queued", "name": "queued", "project": "p", "parent": null,
            "title": "", "provider": "codex", "model": "default", "status": "Idle",
            "queue": [format!("see @\"/Users/me/Application Support/leo-code/attachments/{}\"", queued_text_ref.file_name().unwrap().to_string_lossy())]
        })).unwrap());
        st.threads[0].queue_images = vec![vec![queued.to_string_lossy().into_owned()]];
        st.threads[0].later = vec![crate::state::Later {
            text: format!("read @\"{}\"", waiting_text_ref.display()),
            images: vec![waiting.to_string_lossy().into_owned()],
            ..Default::default()
        }];
        let mut item = Item::new(Kind::User, "image");
        item.attachments.push(referenced.to_string_lossy().into_owned());
        let text_item = Item::new(Kind::User, format!("check @\"{}\".", sent_text_ref.display()));
        store.save_items("unlisted", &[item, text_item]);
        store.flush();
        let mut item = Item::new(Kind::User, "damaged reference");
        item.attachments.push(damaged_ref.to_string_lossy().into_owned());
        let mut damaged = format!("{{\"attachments\":[\"{}\"\n", torn_ref.display()).into_bytes();
        damaged.extend(serde_json::to_vec(&item).unwrap());
        fs::write(store.thread_path("broken"), damaged).unwrap();
        assert_eq!(store.read_items("broken")[1].kind, Kind::Notice);
        store.save_items("broken", &[]);
        store.flush();
        store.sweep_attachments(&st);
        store.flush();
        assert!(!unused.exists());
        for path in [referenced, damaged_ref, torn_ref, queued, recent, sent_text_ref, queued_text_ref, waiting, waiting_text_ref] {
            assert!(path.exists());
        }
    }

    #[test]
    fn message_drafts_come_back_without_keys_and_keep_their_pictures() {
        let dir = TestDir::new();
        let store = open(&dir);
        let picture = Store::save_attachment(&store.dir, b"picture").unwrap();
        fs::File::options().write(true).open(&picture).unwrap().set_modified(SystemTime::now() - Duration::from_secs(90_000)).unwrap();
        let key = "ghp_x7Qm2LpV9aTn4RkW8sYd";
        let draft = MessageDraft {
            key: "t".into(),
            text: format!("use {key} and [Pasted 50 lines]"),
            pastes: HashMap::from([("[Pasted 50 lines]".to_string(), format!("TOKEN={key}"))]),
            images: vec![picture.clone()],
            at: 7,
        };
        store.save_message_drafts(vec![draft]);
        store.sweep_attachments(&State::default());
        store.flush();
        assert!(picture.exists());
        for entry in fs::read_dir(&store.dir).unwrap().flatten().filter(|e| e.path().is_file()) {
            assert!(!String::from_utf8_lossy(&fs::read(entry.path()).unwrap()).contains(key), "{:?}", entry.path());
        }
        let back = store.load_message_drafts();
        assert_eq!((back[0].text.as_str(), back[0].at), ("use [key not saved] and [Pasted 50 lines #2]", 7));
        assert_eq!(back[0].pastes["[Pasted 50 lines #2]"], "TOKEN=[key not saved]");
        assert_eq!(back[0].images, [picture]);
        store.save_message_drafts(vec![]);
        store.flush();
        assert!(!store.dir.join(MESSAGE_DRAFTS).exists());
        assert!(!store.message_drafts_failed());
    }

    #[test]
    fn damaged_message_drafts_are_set_aside() {
        let dir = TestDir::new();
        let store = open(&dir);
        fs::write(store.dir.join(MESSAGE_DRAFTS), b"[{").unwrap();
        assert!(store.load_message_drafts().is_empty());
        assert!(!store.dir.join(MESSAGE_DRAFTS).exists());
        let kept = fs::read_dir(&store.dir).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("message-drafts.damaged-")).unwrap();
        assert_eq!(fs::read(kept.path()).unwrap(), b"[{");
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
        st.projects.push(Project { id: "p".into(), name: "demo".into(), path: "/tmp".into(), archived: false, setup: String::new(), cleanup: String::new(), scripts: vec![], checks: Default::default(), muted: false, overrides: Default::default(), parent: None, holds_repos: false, closed_with_main: false, icon: Default::default(), stack: None });
        let schedule = serde_json::json!({"id": "s", "name": "n", "project": "p", "prompt": "go", "enabled": true, "cadence": {"Hours": 1}, "provider": "claude", "model": "m"});
        st.schedules.push(serde_json::from_value(schedule).unwrap());
        store.save_meta(&st);
        store.flush();
        store.save_meta(&st); // second write leaves a .bak of the first
        store.flush();
        fs::write(store.dir.join("state.json"), b"{ not json").unwrap();
        let back = store.load();
        store.flush();
        assert_eq!(back.projects.len(), 1, "restored from backup");
        assert!(!back.schedules[0].enabled && !back.schedules[0].note.is_empty(), "a restored schedule must not run on its own");
        assert!(back.notice.as_deref().unwrap_or("").contains("damaged"));
        assert!(fs::read_dir(&store.dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("state.damaged-")));
    }

    #[test]
    fn missing_state_is_restored_and_the_backup_survives_republication() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut saved = State::default();
        saved.projects.push(Project { id: "p".into(), name: "demo".into(), path: "/tmp".into(), archived: false, setup: String::new(), cleanup: String::new(), scripts: vec![], checks: Default::default(), muted: false, overrides: Default::default(), parent: None, holds_repos: false, closed_with_main: false, icon: Default::default(), stack: None });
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
            Job::Write(a.clone(), b"1".to_vec(), Durability::Full),
            Job::Splice(a.clone(), 1, b"a".to_vec(), Durability::Ordered, 0),
            Job::Write(b.clone(), b"x".to_vec(), Durability::Full),
            Job::Write(a.clone(), b"2".to_vec(), Durability::Ordered),
        ];
        let jobs = coalesce(batch);
        assert_eq!(jobs.len(), 2);
        let kept: Vec<_> = jobs.into_iter().filter_map(|j| if let Job::Write(p, v, _) = j { Some((p, v)) } else { None }).collect();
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
        q.send(Job::Write(a.clone(), b"1".into(), Durability::Full));
        q.send(Job::Splice(a.clone(), 1, b"2".into(), Durability::Full, 0));
        q.send(Job::Write(a.clone(), b"3".into(), Durability::Full));
        q.send(Job::Write(b.clone(), b"x".into(), Durability::Full));
        q.send(Job::Remove(b.clone()));
        let batch = q.recv_batch().unwrap();
        assert_eq!(batch.len(), 2);
        assert!(matches!(&batch[0], Job::Write(p, bytes, _) if p == &a && bytes == b"3"));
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
            "id":"old","read_at":123,"project":"p","title":"old","provider":"codex","model":"default","status":"Idle"
        }]}"#).unwrap();
        let st = store.load();
        assert!(st.notice.is_none() && st.settings.agent_context && !st.settings.task_routing);
        let saved = serde_json::to_value(&st.settings).unwrap();
        for key in ["compact_cold", "auto_compact_pct", "auto_compact_workers", "codex_fallback"] {
            assert!(saved.get(key).is_none());
        }
        assert_eq!(st.settings.settle_days, 7);
        assert_eq!(st.threads[0].asked_at, 0);
        assert!(!st.threads[0].kept);
        assert_eq!(st.threads[0].last_active, 0);
        assert_eq!(st.threads[0].context.start, 0);
        assert!(st.threads[0].context.collapses.is_empty());
    }

    #[test]
    fn round_trip() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut st = State::default();
        st.projects.push(Project { id: "p".into(), name: "demo".into(), path: "/tmp".into(), archived: false, setup: String::new(), cleanup: String::new(), scripts: vec![], checks: Default::default(), muted: false, overrides: Default::default(), parent: None, holds_repos: false, closed_with_main: false, icon: Default::default(), stack: None });
        st.threads.push(Thread {
            served_models: vec![],
            copilot_account: None,
            interactive_turn: None,
            id: "t".into(),
            name: String::new(),
            project: "p".into(),
            parent: None,
            title: "hello".into(),
            provider: Provider::Codex,
            model: "default".into(),
            effort: None,
            options: Default::default(),
            auto: false,
            tier: None,
            status: Status::Idle,
            session: Some("s1".into()),
            imported: None,
            left: None,
            depth: 0,
            final_text: None,
            last_turn_stopped: false,
            read_turn: 0,
            read_to: None,
            turn_ms: 0,
            usage: Default::default(),
            turn: 0,
            archived: false,
            later: vec![],
            queue: vec![],
            queue_images: vec![],
            settled: false, snooze: None, folder: None, asked_at: 0, kept: false, settled_pull: 0, merged: false, pinned: false, place: 0,
            muted: false,
            unread: false,
            last_active: 0,
            context_tokens: 0,
            context_window: 0,
            context: Default::default(),
            touched_paths: vec![],
            change_trees: Default::default(),
            scout: false,
            connectors: false,
            walled: false,
            captain: None,
            ask_push: false,
            approvals: None,
            sessions: vec![],
            routed_note: None,
            tried_providers: Vec::new(),
            overload: Default::default(),
            resume_at: None,
            resume_text: None,
            handoff: None,
            inherited: None,
            recall: None, project_note: None, rebrief: None,
            pair: None,
            side_of: None,
            harness: Default::default(),
            helpers: Default::default(),
            cwd: None,
            worktree_pending: false,
            worktree_base: None,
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

    #[test]
    fn transcript_splices_leave_the_finished_prefix_and_previous_snapshot_intact() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut items: Vec<Item> = vec![Item::new(Kind::User, "go")];
        store.save_items("t", &items);
        store.flush();
        let path = store.thread_path("t");
        let mut previous = fs::File::open(&path).unwrap();
        let prefix = fs::read(&path).unwrap();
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
        assert!(fs::read(&path).unwrap().starts_with(&prefix));
        let mut old_snapshot = Vec::new();
        previous.read_to_end(&mut old_snapshot).unwrap();
        assert_eq!(old_snapshot, prefix);
        let back = store.read_items("t");
        assert_eq!(back.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>());
        assert_eq!((back.len(), back[30].text.as_str()), (31, "reply 29"));
    }

    #[test]
    fn a_restart_waits_for_the_old_app_to_let_go_but_a_second_app_is_refused() {
        let dir = TestDir::new();
        let store = open(&dir);
        let old = store.lock().unwrap();
        assert_eq!(store.lock().unwrap_err(), "leo is already running");
        let leaving = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(old);
        });
        assert!(store.lock().is_ok());
        leaving.join().unwrap();
    }

    #[test]
    fn a_checkpoint_sees_edited_items_and_the_final_save_sees_every_change() {
        let dir = TestDir::new();
        let store = open(&dir);
        let done = |text: &str| Item { done: true, ..Item::new(Kind::Assistant, text) };
        let saved = || {
            store.flush();
            store.read_items("t").into_iter().map(|i| i.text).collect::<Vec<_>>()
        };
        let mut items = vec![done("one"), done("two")];
        store.checkpoint_items("t", &items);
        items.push(done("three"));
        store.checkpoint_items("t", &items);
        assert_eq!(saved(), ["one", "two", "three"]);
        items[0].text = "one, edited".into();
        store.checkpoint_items("t", &items);
        assert_eq!(saved(), ["one, edited", "two", "three"]);
        items[1].text = "TWO".into();
        items.push(done("four"));
        store.checkpoint_items("t", &items);
        store.save_items("t", &items);
        assert_eq!(saved(), ["one, edited", "TWO", "three", "four"]);
        items.remove(1);
        items.push(done("five"));
        store.checkpoint_items("t", &items);
        assert_eq!(saved(), ["one, edited", "three", "four", "five"]);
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
        store.tx.send(Job::Splice(path.clone(), 0, b"bad tail\n".to_vec(), Durability::Full, 0));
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
    fn a_changed_finished_item_is_persisted() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut items = vec![Item::new(Kind::User, "go"), Item::new(Kind::Approval { request: "1".into(), answer: None }, "Run")];
        store.save_items("t", &items);
        items[1].kind = Kind::Approval { request: "1".into(), answer: Some(true) };
        items.push(Item::new(Kind::Assistant, "after"));
        store.save_items("t", &items);
        store.flush();
        assert_eq!(store.read_items("t")[1].kind, Kind::Approval { request: "1".into(), answer: Some(true) });
        items.push(Item::new(Kind::Assistant, "more"));
        store.save_items("t", &items);
        store.flush();
        assert_eq!(store.read_items("t")[3].text, "more");
        items[1].kind = Kind::Approval { request: "1".into(), answer: Some(false) };
        items[0].text = "edited".into();
        store.save_items("t", &items);
        store.flush();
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

    fn rows(path: &Path) -> Vec<Value> {
        let bytes = fs::read(path).unwrap();
        assert!(bytes.is_empty() || bytes.ends_with(b"\n"), "the last line is not finished");
        bytes.split_inclusive(|b| *b == b'\n').map(|line| serde_json::from_slice(line).unwrap()).collect()
    }

    fn values(items: &[Item]) -> Vec<Value> {
        items.iter().map(|i| serde_json::to_value(i).unwrap()).collect()
    }

    fn line(item: &Item) -> Vec<u8> {
        let mut line = serde_json::to_vec(item).unwrap();
        line.push(b'\n');
        line
    }

    fn written_elsewhere(items: &[Item]) -> Vec<u8> {
        values(items).into_iter().flat_map(|mut value| {
            value["unknown_field"] = json!("lost if this line is written again");
            let mut line = serde_json::to_vec(&value).unwrap();
            line.push(b'\n');
            line
        }).collect()
    }

    fn store_errors(store: &Store) -> usize {
        store.read_logs(1).lines().filter(|line| line.contains("store_error")).count()
    }

    #[test]
    fn the_first_save_after_a_reload_writes_only_what_is_new() {
        let dir = TestDir::new();
        let chat: Vec<Item> = (0..2_000).map(|n| Item::new(Kind::Assistant, format!("{n} {}", "x".repeat(2_000)))).collect();
        let original = written_elsewhere(&chat);
        for full in [true, false] {
            let store = open(&dir);
            let path = store.thread_path("t");
            fs::write(&path, &original).unwrap();
            let mut items = store.read_items("t");
            assert!(items == chat);
            let mut expected = original.clone();
            for n in 0..3 {
                items.push(Item::new(Kind::User, format!("new {n}")));
                expected.extend(line(items.last().unwrap()));
                if full { store.save_items("t", &items) } else { store.checkpoint_items("t", &items) }
                store.flush();
                assert!(fs::read(&path).unwrap() == expected, "save {n} touched more than its own line");
            }
            assert!(store.read_items("t") == items);
        }

        let mut store = open(&dir);
        let writer = std::mem::replace(&mut store.tx, WriteQueue::new());
        writer.closed.store(true, Ordering::Relaxed);
        writer.ready.notify_all();
        let path = store.thread_path("t");
        fs::write(&path, &original).unwrap();
        let mut items = store.read_items("t");
        items.push(Item::new(Kind::User, "new"));
        store.save_items("t", &items);
        let jobs = store.tx.recv_batch().unwrap();
        let [Job::Splice(at, keep, bytes, Durability::Full, _)] = &jobs[..] else { panic!("the whole chat was queued") };
        assert_eq!((at, *keep), (&path, original.len() as u64));
        assert!(original.len() > 4_000_000 && bytes.len() < 300, "{} bytes", bytes.len());
    }

    #[test]
    fn a_request_changed_after_its_first_save_rewrites_only_its_own_turn() {
        let dir = TestDir::new();
        let chat: Vec<Item> = ["one", "two", "three"].map(|text| Item::new(Kind::Assistant, text)).into();
        let original = written_elsewhere(&chat);
        for full in [true, false] {
            let store = open(&dir);
            let path = store.thread_path("t");
            fs::write(&path, &original).unwrap();
            let mut items = store.read_items("t");
            let save = |items: &[Item]| {
                if full { store.save_items("t", items) } else { store.checkpoint_items("t", items) }
                store.flush();
            };
            let expected = |items: &[Item]| [original.clone(), items[3..].iter().flat_map(line).collect()].concat();
            items.push(Item::new(Kind::User, "go"));
            save(&items);
            items[3].snapshot = Some("tree@1".into());
            items.push(Item::new(Kind::Assistant, "working"));
            save(&items);
            assert!(fs::read(&path).unwrap() == expected(&items));
            items.push(Item::new(Kind::User, "again"));
            save(&items);
            items[5].snapshot = Some("tree@2".into());
            items[4].text = "an older reply, edited".into();
            save(&items);
            assert_eq!(rows(&path), values(&items));
            assert!(rows(&path)[0].get("unknown_field").is_none(), "an edit before the latest request rewrites the file");
            items.truncate(5);
            save(&items);
            items[3].snapshot = Some("tree@30".into());
            save(&items);
            assert_eq!(rows(&path), values(&items));
            assert!(store.read_items("t") == items);
        }
    }

    #[test]
    fn a_save_cut_at_any_byte_keeps_every_whole_line_and_the_next_save_is_clean() {
        let dir = TestDir::new();
        let first = open(&dir);
        let mut items: Vec<Item> = ["one", "two", "three"].map(|text| Item::new(Kind::Assistant, text)).into();
        first.save_items("t", &items);
        first.flush();
        let store = Store::open(first.dir.clone());
        let path = store.thread_path("t");
        let before = fs::read(&path).unwrap();
        assert_eq!(store.read_items("t"), items);
        items.push(Item::new(Kind::User, "last é"));
        store.save_items("t", &items);
        store.flush();
        let full = fs::read(&path).unwrap();
        assert!(full.starts_with(&before));
        assert_eq!(rows(&path), values(&items));

        for cut in before.len()..=full.len() {
            let id = format!("cut-{cut}");
            let path = store.thread_path(&id);
            fs::write(&path, &full[..cut]).unwrap();
            fs::write(path.with_extension("tmp"), &full[..cut]).unwrap();
            let whole = if cut + 1 >= full.len() { 4 } else { 3 };
            let torn = cut > before.len() && whole == 3;
            let mut back = store.read_items(&id);
            assert_eq!(&back[..whole], &items[..whole], "cut at {cut}");
            assert_eq!(back.len(), whole + usize::from(torn), "cut at {cut}");
            let kept: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap())
                .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{id}.damaged-"))).map(|e| fs::read(e.path()).unwrap()).collect();
            assert_eq!(kept, if torn { vec![full[..cut].to_vec()] } else { vec![] }, "cut at {cut}");
            back.push(Item::new(Kind::Assistant, "next"));
            store.checkpoint_items(&id, &back);
            store.flush();
            assert_eq!(rows(&path), values(&back), "cut at {cut}");
            assert!(!path.with_extension("tmp").exists());
        }
        assert_eq!(store_errors(&store), 0);
    }

    #[test]
    fn old_unfinished_and_broken_files_keep_every_readable_line() {
        let dir = TestDir::new();
        let store = open(&dir);
        let settled = concat!(
            r#"{"id":"a","kind":"User","text":"first","done":true}"#, "\n",
            r#"{"id":"b","kind":{"Approval":{"request":"1","answer":true}},"text":"second","detail":"","done":true}"#, "\n",
        );
        let old = format!("{settled}{}\n", r#"{"id":"c","kind":"Assistant","text":"third"}"#);
        let files = [
            ("old", old.clone(), 3),
            ("unfinished", old.trim_end().to_string(), 3),
            ("finished-but-open", settled.trim_end().to_string(), 2),
            ("broken", old.replacen('\n', "\n{\"id\":\"lost\n", 1), 4),
        ];
        for (id, text, count) in files {
            let path = store.thread_path(id);
            fs::write(&path, &text).unwrap();
            let mut items = store.read_items(id);
            assert_eq!(items.len(), count, "{id}");
            assert!(items.iter().zip(["first", "second", "third"]).all(|(i, text)| i.text == text), "{id}");
            for n in 0..2 {
                items.push(Item::new(Kind::User, format!("new {n}")));
                store.save_items(id, &items);
                store.flush();
                let back: Vec<Item> = rows(&path).into_iter().map(|row| serde_json::from_value(row).unwrap()).collect();
                assert_eq!(back, items, "{id}");
                assert_eq!(fs::read(&path).unwrap().starts_with(settled.as_bytes()), id == "old", "{id}");
            }
        }
    }

    #[test]
    fn a_file_changed_or_removed_behind_leo_is_written_whole() {
        let tampers: [Tamper; 5] = [
            ("longer", |path| fs::OpenOptions::new().append(true).open(path).unwrap().write_all(b"{torn").unwrap()),
            ("shorter", |path| {
                let file = fs::OpenOptions::new().write(true).open(path).unwrap();
                file.set_len(file.metadata().unwrap().len() - 9).unwrap();
            }),
            ("same-length-and-time", |path| {
                let at = fs::metadata(path).unwrap().modified().unwrap();
                let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
                file.write_all(b"XXXX").unwrap();
                file.set_modified(at).unwrap();
            }),
            ("replaced", |path| {
                let other = path.with_extension("other");
                fs::write(&other, vec![b'x'; fs::metadata(path).unwrap().len() as usize]).unwrap();
                fs::rename(other, path).unwrap();
            }),
            ("removed", |path| fs::remove_file(path).unwrap()),
        ];
        let dir = TestDir::new();
        let first = open(&dir);
        for (name, tamper) in tampers {
            for saved in [false, true] {
                let id = format!("{name}-{saved}");
                first.save_items(&id, &[Item::new(Kind::User, "one"), Item::new(Kind::Assistant, "two")]);
                first.flush();
                let store = Store::open(first.dir.clone());
                let path = store.thread_path(&id);
                let mut items = store.read_items(&id);
                if saved {
                    items.push(Item::new(Kind::User, "three"));
                    store.save_items(&id, &items);
                    store.flush();
                }
                std::thread::sleep(Duration::from_millis(20));
                tamper(&path);
                items.push(Item::new(Kind::Assistant, "after"));
                store.save_items(&id, &items);
                store.flush();
                assert_eq!(rows(&path), values(&items), "{id}");
            }
        }
        assert_eq!(store_errors(&first), 0);
    }

    #[test]
    fn a_file_changed_while_a_save_waits_is_left_alone_until_the_next_whole_save() {
        let dir = TestDir::new();
        let store = open(&dir);
        let path = store.thread_path("t");
        let mut items = vec![Item::new(Kind::User, "one")];
        store.save_items("t", &items);
        store.flush();
        std::thread::sleep(Duration::from_millis(20));
        let changed = fs::read_to_string(&path).unwrap().replacen("one", "ONE", 1);
        fs::write(&path, &changed).unwrap();
        store.disk.lock().unwrap().get_mut(&path).unwrap().landing = Landing::Queued;
        items.push(Item::new(Kind::Assistant, "two"));
        store.save_items("t", &items);
        store.flush();
        assert_eq!(fs::read_to_string(&path).unwrap(), changed);
        assert_eq!(store_errors(&store), 1);
        items.push(Item::new(Kind::User, "three"));
        store.save_items("t", &items);
        store.flush();
        assert_eq!(rows(&path), values(&items));
    }

    fn hold_writer(store: &Store) -> PathBuf {
        let gate = store.dir.join("gate");
        assert!(std::process::Command::new("/usr/bin/mkfifo").arg(&gate).status().unwrap().success());
        store.tx.send(Job::Append(gate.clone(), vec![]));
        gate
    }

    #[test]
    fn a_waiting_save_lands_when_another_program_left_the_finished_lines_alone() {
        use std::os::unix::fs::PermissionsExt;
        let touches: [Tamper; 2] = [
            ("mode", |path| fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap()),
            ("longer", |path| fs::OpenOptions::new().append(true).open(path).unwrap().write_all(b"{torn").unwrap()),
        ];
        let dir = TestDir::new();
        let store = open(&dir);
        for (id, touch) in touches {
            let path = store.thread_path(id);
            let mut items = vec![Item::new(Kind::User, "one")];
            store.save_items(id, &items);
            store.flush();
            let gate = hold_writer(&store);
            items.push(Item::new(Kind::Assistant, "two"));
            store.save_items(id, &items);
            std::thread::sleep(Duration::from_millis(20));
            touch(&path);
            assert!(fs::read(&gate).unwrap().is_empty());
            store.flush();
            fs::remove_file(&gate).unwrap();
            assert_eq!(rows(&path), values(&items), "{id}");
        }
        assert_eq!(store_errors(&store), 0);
    }

    #[test]
    fn saves_after_a_refused_one_still_land() {
        let dir = TestDir::new();
        let store = open(&dir);
        let path = store.thread_path("t");
        let mut items = vec![Item::new(Kind::User, "one")];
        store.save_items("t", &items);
        store.flush();
        let gate = hold_writer(&store);
        items.push(Item::new(Kind::Assistant, "two"));
        store.save_items("t", &items);
        fs::write(&path, line(&Item::new(Kind::User, "written by another program"))).unwrap();
        store.tx.send(Job::Flush(mpsc::channel().0));
        items[0].text = "one, edited".into();
        store.save_items("t", &items);
        items.push(Item::new(Kind::User, "three"));
        store.save_items("t", &items);
        assert!(fs::read(&gate).unwrap().is_empty());
        store.flush();
        assert_eq!(rows(&path), values(&items));
        assert_eq!(store_errors(&store), 1);
    }

    #[test]
    fn a_chat_reopened_after_a_failed_save_is_written_whole_by_the_next_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let store = open(&dir);
        let path = store.thread_path("t");
        let folder = path.parent().unwrap();
        let mode = |mode| fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
        let mut items = vec![Item::new(Kind::User, "one")];
        store.save_items("t", &items);
        store.flush();
        items.push(Item::new(Kind::Assistant, "two"));
        mode(0o500);
        store.save_items("t", &items);
        assert!(!store.forget("t"));
        store.flush();
        mode(0o700);
        assert!(!store.forget("t"));
        let mut back = store.read_items("t");
        back.push(Item::new(Kind::User, "three"));
        store.save_items("t", &back);
        store.flush();
        assert_eq!(rows(&path), values(&back));
        assert!(store.forget("t"));
        assert_eq!(store_errors(&store), 1);
    }

    #[test]
    fn a_chat_reopened_while_its_save_waits_comes_back_whole() {
        let dir = TestDir::new();
        let store = open(&dir);
        let mut items = vec![Item::new(Kind::User, "one")];
        store.save_items("t", &items);
        store.flush();
        let gate = hold_writer(&store);
        items.push(Item::new(Kind::Assistant, "two"));
        store.save_items("t", &items);
        store.forget("t");
        let back = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                assert!(fs::read(&gate).unwrap().is_empty());
            });
            store.read_items("t")
        });
        assert_eq!(back, items);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_locked_or_read_only_chat_can_be_saved_again() {
        use std::os::unix::fs::PermissionsExt;
        let flag = |flag: &str, path: &Path| std::process::Command::new("/usr/bin/chflags").arg(flag).arg(path).output().unwrap();
        let dir = TestDir::new();
        let first = open(&dir);
        let path = first.thread_path("t");
        first.save_items("t", &[Item::new(Kind::User, "one")]);
        first.flush();
        let before = fs::read(&path).unwrap();

        flag("uchg", &path);
        let store = Store::open(first.dir.clone());
        let mut items = store.read_items("t");
        items.push(Item::new(Kind::Assistant, "two"));
        store.save_items("t", &items);
        store.flush();
        let locked = fs::read(&path).unwrap();
        flag("nouchg", &path);
        items.push(Item::new(Kind::User, "three"));
        store.save_items("t", &items);
        store.flush();
        flag("nouchg", &path.with_extension("tmp"));
        assert_eq!(locked, before);
        assert_eq!(rows(&path), values(&items));
        assert_eq!(store_errors(&store), 1);

        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        let store = Store::open(first.dir.clone());
        let mut items = store.read_items("t");
        items.push(Item::new(Kind::Assistant, "four"));
        store.save_items("t", &items);
        store.flush();
        assert_eq!(rows(&path), values(&items));
        assert_eq!(store_errors(&store), 1);
    }

    #[test]
    fn a_crlf_chat_and_a_linked_chat_keep_every_line() {
        let dir = TestDir::new();
        let store = open(&dir);
        let chat = [Item::new(Kind::User, "one"), Item::new(Kind::Assistant, "two")];
        let crlf = String::from_utf8(written_elsewhere(&chat)).unwrap().replace('\n', "\r\n");
        let target = PathBuf::from(dir.file("elsewhere.jsonl", crlf.as_bytes()));
        fs::write(store.thread_path("crlf"), &crlf).unwrap();
        std::os::unix::fs::symlink(&target, store.thread_path("linked")).unwrap();
        for id in ["crlf", "linked"] {
            let path = store.thread_path(id);
            let mut items = store.read_items(id);
            assert_eq!(items, chat);
            let mut expected = crlf.clone().into_bytes();
            for text in ["three", "four"] {
                items.push(Item::new(Kind::User, text));
                expected.extend(line(items.last().unwrap()));
                store.save_items(id, &items);
                store.flush();
                assert_eq!(fs::read(&path).unwrap(), expected, "{id}");
            }
        }
        assert_eq!(fs::read_to_string(&target).unwrap(), crlf);
        assert_eq!(store_errors(&store), 0);
    }

    #[test]
    fn a_failed_first_save_leaves_the_chat_and_the_next_one_writes_it_whole() {
        let dir = TestDir::new();
        let first = open(&dir);
        first.save_items("t", &[Item::new(Kind::User, "one"), Item::new(Kind::Assistant, "two")]);
        first.flush();
        let store = Store::open(first.dir.clone());
        let path = store.thread_path("t");
        let before = fs::read(&path).unwrap();
        let mut items = store.read_items("t");
        fs::create_dir(path.with_extension("tmp")).unwrap();
        items.push(Item::new(Kind::User, "three"));
        store.save_items("t", &items);
        store.flush();
        assert_eq!(store_errors(&store), 1);
        assert_eq!(fs::read(&path).unwrap(), before);
        fs::remove_dir(path.with_extension("tmp")).unwrap();
        items.push(Item::new(Kind::Assistant, "four"));
        store.save_items("t", &items);
        store.flush();
        assert_eq!(rows(&path), values(&items));
    }

    #[test]
    fn reading_the_tail_teaches_the_store_nothing() {
        let dir = TestDir::new();
        let first = open(&dir);
        let mut items: Vec<Item> = (0..2_000).map(|n| Item::new(Kind::Assistant, format!("{n} {}", "x".repeat(100)))).collect();
        first.save_items("t", &items);
        first.flush();
        for load in [true, false] {
            let store = Store::open(first.dir.clone());
            let tail = store.read_tail("t");
            assert!(!tail.is_empty() && tail.len() < items.len());
            assert!(store.disk.lock().unwrap().is_empty());
            if load {
                assert!(store.read_items("t") == items);
                store.read_tail("t");
            }
            items.push(Item::new(Kind::User, "new"));
            store.save_items("t", &items);
            store.flush();
            assert!(rows(&store.thread_path("t")) == values(&items));
        }
    }

    #[test]
    fn a_change_to_any_saved_field_reaches_the_file() {
        let changes: [fn(&mut [Item]); 14] = [
            |i| i[0].id = "other".into(),
            |i| i[0].text = "TEXT".into(),
            |i| i[0].detail = "detail".into(),
            |i| i[0].done = false,
            |i| i[0].attachments.push("/a.png".into()),
            |i| i[0].promoted_turn = Some(3),
            |i| i[0].snapshot = Some("tree".into()),
            |i| i[0].diff = "+a".into(),
            |i| i[0].dispatch = Some(Dispatch { provider: Provider::Codex, model: "m".into(), why: String::new() }),
            |i| i[0].pictures.push(Picture { path: "/b.png".into(), time: 1 }),
            |i| i[0].peer = Some(Peer { thread: "x".into(), art: String::new(), who: "Fox".into(), what: PeerNote::Said("hi".into()) }),
            |i| i[0].kind = Kind::Thinking,
            |i| i[1].kind = Kind::Opinion { by: Provider::Codex, state: Reviewed::Found(2) },
            |i| i[2].kind = Kind::Check { state: Checked::Passed, ms: 9, then: Some(Provider::Claude), tries: Default::default() },
        ];
        let dir = TestDir::new();
        let store = open(&dir);
        for (n, change) in changes.into_iter().enumerate() {
            for (reload, full) in [(true, true), (true, false), (false, true), (false, false)] {
                if !reload && !full && n < 2 {
                    continue;
                }
                let id = format!("{n}-{reload}-{full}");
                let mut items = vec![
                    Item::new(Kind::Assistant, "text"),
                    Item::new(Kind::Opinion { by: Provider::Codex, state: Reviewed::Running }, "opinion"),
                    Item::new(Kind::Check { state: Checked::Running, ms: 0, then: None, tries: Default::default() }, "check"),
                ];
                store.save_items(&id, &items);
                store.flush();
                if reload {
                    store.forget(&id);
                    items = store.read_items(&id);
                }
                change(&mut items);
                if full { store.save_items(&id, &items) } else { store.checkpoint_items(&id, &items) }
                store.flush();
                assert_eq!(rows(&store.thread_path(&id)), values(&items), "{id}");
            }
        }
    }

    #[test]
    fn open_items_are_replaced_after_a_reload_and_never_pile_up() {
        let dir = TestDir::new();
        let store = open(&dir);
        let path = store.thread_path("t");
        let mut items = vec![Item::new(Kind::User, "go")];
        for n in 0..30 {
            let mut view = items.clone();
            view.push(Item { done: false, ..Item::new(Kind::Assistant, format!("partial {n}")) });
            store.checkpoint_items("t", &view);
            store.flush();
            assert_eq!(rows(&path), values(&view));
            store.forget("t");
            assert_eq!(store.read_items("t"), view);
            items.push(Item::new(Kind::Assistant, format!("reply {n}")));
        }
        let asked = Item { diff: "+a".into(), ..Item::new(Kind::Approval { request: "9".into(), answer: None }, "Run") };
        items.extend([asked, Item::new(Kind::Notice, "after")]);
        store.save_items("t", &items);
        store.flush();
        store.forget("t");
        let back = store.read_items("t");
        store.save_items("t", &back);
        store.flush();
        assert_eq!(rows(&path), values(&back));
        assert_eq!(rows(&path)[31]["kind"]["Approval"]["answer"], json!(false));
    }

    #[test]
    fn any_mix_of_saves_reloads_and_outside_changes_leaves_the_file_equal_to_memory() {
        let dir = TestDir::new();
        let mut store = open(&dir);
        let path = store.thread_path("t");
        let mut items = vec![Item::new(Kind::User, "start")];
        store.save_items("t", &items);
        let mut seed = 7u64;
        let mut pick = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        for step in 0..400 {
            match pick(20) {
                0 => {
                    items.pop();
                }
                1 if !items.is_empty() => {
                    let n = pick(items.len() as u64) as usize;
                    items[n].text.push_str(" edited");
                }
                2 => {
                    if let Some(last) = items.last_mut() {
                        last.done = !last.done;
                    }
                }
                3 => {
                    store.flush();
                    store.forget("t");
                    items = store.read_items("t");
                }
                4 => {
                    store.flush();
                    store = Store::open(store.dir.clone());
                    items = store.read_items("t");
                }
                5 => {
                    store.flush();
                    fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"{}\n").unwrap();
                }
                6 => {
                    store.forget("t");
                }
                7 => items.push(Item::new(Kind::User, format!("ask {step}"))),
                8 => {
                    if let Some(ask) = items.iter_mut().rfind(|i| i.kind == Kind::User) {
                        ask.snapshot = Some(format!("tree {step}"));
                    }
                }
                9 => {
                    let ask = items.iter().rposition(|i| i.kind == Kind::User).unwrap_or(0);
                    items.truncate(ask);
                }
                _ => items.push(Item::new(Kind::Assistant, format!("step {step}"))),
            }
            if pick(2) == 0 { store.save_items("t", &items) } else { store.checkpoint_items("t", &items) }
            if pick(3) == 0 {
                store.flush();
                assert_eq!(rows(&path), values(&items), "step {step}");
            }
        }
        store.flush();
        assert_eq!(rows(&path), values(&items));
        assert_eq!(store_errors(&store), 0);
    }

    #[test]
    #[ignore]
    fn benchmark_checkpoint() {
        let dir = crate::core::tests::TestDir::new();
        let store = Store::open(dir.0.clone());
        for (count, size) in [(200, 2_000), (3000, 3_000)] {
            let mut items: Vec<Item> = (0..count).map(|n| Item { done: true, ..Item::new(Kind::Assistant, format!("{n} ").repeat(size / 4)) }).collect();
            store.save_items("t", &items);
            let mut times: Vec<u128> = (0..21).map(|n| {
                items.push(Item { done: true, ..Item::new(Kind::Assistant, format!("new {n}")) });
                let start = std::time::Instant::now();
                store.checkpoint_items("t", &items);
                start.elapsed().as_micros()
            }).collect();
            times.sort_unstable();
            eprintln!("BENCH checkpoint of {count} items: median {} us, max {} us", times[10], times[20]);
        }
    }
}

use crate::state::{Item, Kind, State};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LOG_DAYS: u64 = 7;
const TAIL: u64 = 64 * 1024;

enum Job {
    Write(PathBuf, Vec<u8>),
    Append(PathBuf, Vec<u8>),
    /// Cut the file to the given length, then append: keeps the finished prefix, replaces the in-flight tail.
    Splice(PathBuf, u64, Vec<u8>),
    Remove(PathBuf),
    Flush(mpsc::Sender<()>),
}

/// Keep only the last queued write of each file; a flush ends the batch so it still covers every write before it.
fn coalesce(batch: Vec<Job>) -> Vec<Job> {
    let mut last = HashMap::new();
    for (i, job) in batch.iter().enumerate() {
        if let Job::Write(path, _) = job {
            last.insert(path.clone(), i);
        }
    }
    batch.into_iter().enumerate().filter(|(i, job)| !matches!(job, Job::Write(path, _) if last[path] != *i)).map(|(_, job)| job).collect()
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
    (&i.id, &i.text, &i.detail, i.done, i.promoted_turn, std::mem::discriminant(&i.kind)).hash(h);
    match &i.kind {
        Kind::Approval { answer, .. } => answer.hash(h),
        Kind::Child { thread } => thread.hash(h),
        _ => {}
    }
}

/// Callers serialize under the state lock (fast); one writer thread does the fsync'd writes in
/// order, so a slow disk never stalls the UI, which takes the same lock every frame.
pub struct Store {
    dir: PathBuf,
    tx: mpsc::Sender<Job>,
    /// Thread -> its finished prefix on disk. Locked innermost.
    disk: Mutex<HashMap<String, Disk>>,
}

impl Store {
    pub fn open(dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(dir.join("threads"));
        let _ = fs::create_dir_all(dir.join("logs"));
        let old = Duration::from_secs(LOG_DAYS * 86400);
        for e in fs::read_dir(dir.join("logs")).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let aged = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > old);
            if aged && name.starts_with("leo-") && name.ends_with(".jsonl") {
                let _ = fs::remove_file(e.path());
            }
        }
        let (tx, rx) = mpsc::channel();
        let root = dir.clone();
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut batch = vec![first];
                while !matches!(batch.last(), Some(Job::Flush(_))) {
                    let Ok(job) = rx.try_recv() else { break };
                    batch.push(job);
                }
                for job in coalesce(batch) {
                    match job {
                        Job::Write(path, bytes) => {
                            if let Err(e) = atomic_write(&path, &bytes) {
                                eprintln!("leo: could not save {}: {e}", path.display());
                                let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                                let ms = now_ms();
                                append(&log_path(&root, ms), &log_line(ms, "store_error", "", json!({"file": name, "error": e})));
                            }
                        }
                        Job::Append(path, bytes) => append(&path, &bytes),
                        Job::Splice(path, keep, bytes) => {
                            if let Ok(mut f) = fs::OpenOptions::new().write(true).create(true).truncate(false).open(&path) {
                                if f.metadata().is_ok_and(|m| m.len() > keep) {
                                    let _ = f.set_len(keep);
                                }
                                let _ = f.seek(SeekFrom::End(0)).and_then(|_| f.write_all(&bytes));
                            }
                        }
                        Job::Remove(path) => {
                            let _ = fs::remove_file(&path);
                        }
                        Job::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            }
        });
        Store { dir, tx, disk: Mutex::new(HashMap::new()) }
    }

    /// One event line in today's `logs/leo-YYYYMMDD.jsonl`. Never pass prompt text or tokens.
    pub fn log(&self, event: &str, thread: &str, extra: Value) {
        let ms = now_ms();
        let _ = self.tx.send(Job::Append(log_path(&self.dir, ms), log_line(ms, event, thread, extra)));
    }

    /// The event log of the last `days` days (today included), oldest first.
    pub fn read_logs(&self, days: u64) -> String {
        let now = now_ms();
        (0..days).rev().filter_map(|d| fs::read_to_string(log_path(&self.dir, now - d * 86_400_000)).ok()).collect()
    }

    /// Wait until every queued write is on disk.
    pub fn flush(&self) {
        let (done, wait) = mpsc::channel();
        if self.tx.send(Job::Flush(done)).is_ok() {
            let _ = wait.recv();
        }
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

    /// Thread metadata only; transcripts load on demand with `read_items`. A damaged state.json
    /// is never silently replaced: it is set aside and the last good copy is used instead.
    pub fn load(&self) -> State {
        let path = self.dir.join("state.json");
        let Ok(bytes) = fs::read(&path) else { return State::default() };
        if let Ok(st) = serde_json::from_slice(&bytes) {
            return st;
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        self.log("store_error", "", json!({"file": "state.json", "error": "damaged"}));
        let kept = self.dir.join(format!("state.damaged-{stamp}.json"));
        let _ = fs::rename(&path, &kept);
        let backup = fs::read(self.dir.join("state.json.bak")).ok().and_then(|b| serde_json::from_slice::<State>(&b).ok());
        let mut st = backup.unwrap_or_default();
        st.notice = Some(format!(
            "Your saved state was damaged and was set aside as {}. leo {}",
            kept.display(),
            if st.projects.is_empty() { "started fresh." } else { "restored the last good copy." }
        ));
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
        if let Ok(bytes) = serde_json::to_vec(st) {
            let _ = self.tx.send(Job::Write(self.dir.join("state.json"), bytes));
        }
    }

    /// Rewrites the file only when a finished item changed; otherwise keeps the finished prefix and
    /// replaces just the in-flight tail after it, so a long transcript is not rewritten every checkpoint.
    pub fn save_items(&self, thread: &str, items: &[Item]) {
        let mut disk = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        let done = items.iter().take_while(|i| settled(i)).count();
        let mut h = DefaultHasher::new();
        let keep = disk
            .get(thread)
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
        disk.insert(thread.to_string(), Disk { count: done, bytes, hash: h.finish() });
        let path = self.thread_path(thread);
        let _ = self.tx.send(if keep.is_some() { Job::Splice(path, offset, out) } else { Job::Write(path, out) });
    }

    /// The next save of this thread rewrites its file (its transcript was dropped from memory and reloaded).
    pub fn forget(&self, thread: &str) {
        self.disk.lock().unwrap_or_else(|e| e.into_inner()).remove(thread);
    }

    /// Queued behind any pending write of the same file, so the delete wins.
    pub fn remove_items(&self, thread: &str) {
        self.forget(thread);
        let _ = self.tx.send(Job::Remove(self.thread_path(thread)));
    }

    fn thread_path(&self, id: &str) -> PathBuf {
        self.dir.join("threads").join(format!("{id}.jsonl"))
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    fs::File::create(&tmp).and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all())).map_err(|e| e.to_string())?;
    // Keep the previous good state.json, so a damaged file can be recovered.
    if path.file_name().is_some_and(|n| n == "state.json") && path.exists() {
        let _ = fs::copy(path, path.with_extension("json.bak"));
    }
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    // The rename is only durable once the directory entry is synced too.
    if let Some(dir) = path.parent().and_then(|d| fs::File::open(d).ok()) {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::*;

    #[test]
    fn damaged_state_is_kept_and_backup_restored() {
        let dir = std::env::temp_dir().join(format!("leo-damaged-{}", uuid::Uuid::new_v4()));
        let store = Store::open(dir.clone());
        let mut st = State::default();
        st.projects.push(Project { id: "p".into(), name: "demo".into(), path: "/tmp".into(), archived: false });
        store.save_meta(&st);
        store.flush();
        store.save_meta(&st); // second write leaves a .bak of the first
        store.flush();
        fs::write(dir.join("state.json"), b"{ not json").unwrap();
        let back = store.load();
        assert_eq!(back.projects.len(), 1, "restored from backup");
        assert!(back.notice.as_deref().unwrap_or("").contains("damaged"));
        assert!(fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("state.damaged-")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn queued_writes_to_one_file_keep_only_the_last() {
        let (a, b) = (PathBuf::from("a"), PathBuf::from("b"));
        let batch = vec![Job::Write(a.clone(), b"1".to_vec()), Job::Write(b.clone(), b"x".to_vec()), Job::Write(a.clone(), b"2".to_vec())];
        let kept: Vec<_> = coalesce(batch).into_iter().filter_map(|j| if let Job::Write(p, v) = j { Some((p, v)) } else { None }).collect();
        assert_eq!(kept, [(b, b"x".to_vec()), (a, b"2".to_vec())]);

        let dir = std::env::temp_dir().join(format!("leo-coalesce-{}", uuid::Uuid::new_v4()));
        let store = Store::open(dir.clone());
        for i in 0..20 {
            store.save_items("t", &[Item::new(Kind::User, format!("v{i}"))]);
        }
        store.flush();
        assert_eq!(store.read_items("t")[0].text, "v19");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tail_skips_the_cut_line_and_dates_are_utc() {
        let dir = std::env::temp_dir().join(format!("leo-tail-{}", uuid::Uuid::new_v4()));
        let store = Store::open(dir.clone());
        let items: Vec<Item> = (0..2000).map(|i| Item::new(Kind::Assistant, format!("line {i} {}", "x".repeat(100)))).collect();
        store.save_items("t", &items);
        store.flush();
        let tail = store.read_tail("t");
        assert!(!tail.is_empty() && tail.len() < items.len());
        assert!(tail.last().unwrap().text.starts_with("line 1999 "));
        assert_eq!((ymd(0), ymd(1_700_000_000)), ("19700101".to_string(), "20231114".to_string()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stale_approvals_expire_on_load() {
        let dir = std::env::temp_dir().join(format!("leo-stale-{}", uuid::Uuid::new_v4()));
        let store = Store::open(dir.clone());
        store.save_items("t", &[Item::new(Kind::Approval { request: "9".into(), answer: None }, "Run a command")]);
        store.flush();
        assert_eq!(store.read_items("t")[0].kind, Kind::Approval { request: "9".into(), answer: Some(false) });
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("leo-store-{}", uuid::Uuid::new_v4()));
        let store = Store::open(dir.clone());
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
            usage: Default::default(),
            turn: 0,
            archived: false,
            queue: vec![],
            queue_images: vec![],
            last_active: 0,
            context_tokens: 0,
            context_window: 0,
            compact_floor: 0,
            touched_paths: vec![],
            scout: false,
            routed_note: None,
            resume_at: None,
            resume_text: None,
            handoff: None,
            cwd: None,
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
        fs::remove_dir_all(dir).unwrap();
    }

    fn ino(store: &Store, id: &str) -> u64 {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(store.thread_path(id)).unwrap().ino()
    }

    #[test]
    fn finished_items_are_appended_not_rewritten() {
        let dir = std::env::temp_dir().join(format!("leo-append-{}", uuid::Uuid::new_v4()));
        let store = Store::open(dir.clone());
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
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_changed_finished_item_rewrites_the_file() {
        let dir = std::env::temp_dir().join(format!("leo-rewrite-{}", uuid::Uuid::new_v4()));
        let store = Store::open(dir.clone());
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
        assert_eq!((back.len(), back[0].text.as_str(), &back[1].kind), (4, "edited", &Kind::Approval { request: "1".into(), answer: Some(false) }));
        store.forget("t");
        store.save_items("t", &items);
        store.flush();
        assert_eq!(store.read_items("t").len(), 4);
        fs::remove_dir_all(dir).unwrap();
    }
}

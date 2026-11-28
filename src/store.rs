use crate::state::{Item, State};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc;

enum Job {
    Write(PathBuf, Vec<u8>),
    Flush(mpsc::Sender<()>),
}

/// Callers serialize under the state lock (fast); one writer thread does the fsync'd writes in
/// order, so a slow disk never stalls the UI, which takes the same lock every frame.
pub struct Store {
    dir: PathBuf,
    tx: mpsc::Sender<Job>,
}

impl Store {
    pub fn open(dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(dir.join("threads"));
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for job in rx {
                match job {
                    Job::Write(path, bytes) => atomic_write(&path, &bytes),
                    Job::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        Store { dir, tx }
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

    /// Thread metadata only; transcripts load on demand with `read_items`.
    pub fn load(&self) -> State {
        fs::read(self.dir.join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn read_items(&self, thread: &str) -> Vec<Item> {
        match fs::File::open(self.thread_path(thread)) {
            Ok(f) => BufReader::new(f).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str::<Item>(&l).ok()).collect(),
            Err(_) => vec![],
        }
    }

    pub fn save_meta(&self, st: &State) {
        if let Ok(bytes) = serde_json::to_vec_pretty(st) {
            let _ = self.tx.send(Job::Write(self.dir.join("state.json"), bytes));
        }
    }

    pub fn save_items(&self, thread: &str, items: &[Item]) {
        let mut out = Vec::new();
        for i in items {
            if let Ok(line) = serde_json::to_string(i) {
                out.extend_from_slice(line.as_bytes());
                out.push(b'\n');
            }
        }
        let _ = self.tx.send(Job::Write(self.thread_path(thread), out));
    }

    fn thread_path(&self, id: &str) -> PathBuf {
        self.dir.join("threads").join(format!("{id}.jsonl"))
    }
}

fn atomic_write(path: &PathBuf, bytes: &[u8]) {
    let tmp = path.with_extension("tmp");
    let ok = fs::File::create(&tmp).and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all()));
    match ok {
        Ok(()) => {
            if let Err(e) = fs::rename(&tmp, path) {
                eprintln!("leo: could not save {}: {e}", path.display());
            }
        }
        Err(e) => eprintln!("leo: could not save {}: {e}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::*;

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("leo-store-{}", uuid::Uuid::new_v4()));
        let store = Store::open(dir.clone());
        let mut st = State::default();
        st.projects.push(Project { id: "p".into(), name: "demo".into(), path: "/tmp".into() });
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
}

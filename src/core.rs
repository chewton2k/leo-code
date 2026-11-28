use crate::state::*;
use crate::store::Store;
use crate::{claude, codex};
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

pub struct Core {
    pub state: Mutex<State>,
    pub changed: Condvar,
    repaint: Box<dyn Fn() + Send + Sync>,
    store: Store,
    pub(crate) claude: Mutex<HashMap<String, Arc<claude::Proc>>>,
    pub(crate) codex: Mutex<Option<Arc<codex::Server>>>,
    pub mcp: OnceLock<crate::mcp::Endpoint>,
    focus: Mutex<Option<String>>,
}

impl Core {
    pub fn new(store: Store, repaint: impl Fn() + Send + Sync + 'static) -> Arc<Core> {
        let mut st = store.load();
        sweep(&st.procs);
        st.procs.clear();
        for i in 0..st.threads.len() {
            if st.threads[i].name.is_empty() {
                let project = st.threads[i].project.clone();
                st.threads[i].name = pick_name(&st, &project);
            }
        }
        for t in &mut st.threads {
            if t.busy() {
                t.items = store.read_items(&t.id);
                t.loaded = true;
                t.status = Status::Failed;
                t.items.push(Item::new(Kind::Notice, "leo closed during this turn. Send again to continue"));
                store.save_items(&t.id, &t.items);
            }
        }
        store.save_meta(&st);
        let core = Arc::new(Core {
            state: Mutex::new(st),
            changed: Condvar::new(),
            repaint: Box::new(repaint),
            store,
            claude: Mutex::new(HashMap::new()),
            codex: Mutex::new(None),
            mcp: OnceLock::new(),
            focus: Mutex::new(None),
        });
        claude::start_reaper(&core);
        core
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Mutate state, wake waiters and repaint.
    pub fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = f(&mut self.lock());
        self.changed.notify_all();
        (self.repaint)();
        r
    }

    pub fn edit(&self, thread: &str, f: impl FnOnce(&mut Thread)) {
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                t.touched = Some(std::time::Instant::now());
                f(t)
            }
        });
    }

    fn save_thread(&self, t: &Thread) {
        // An unloaded thread's items are empty in memory; writing them would erase its history.
        if t.loaded {
            self.store.save_items(&t.id, &t.items);
        }
    }

    /// Load a thread's transcript from disk if it was dropped or never read.
    pub fn ensure_loaded(&self, thread: &str) {
        if self.lock().thread(thread).is_none_or(|t| t.loaded) {
            return;
        }
        let items = self.store.read_items(thread);
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread)
                && !t.loaded
            {
                t.items = items;
                t.loaded = true;
                t.touched = Some(std::time::Instant::now());
            }
        });
    }

    pub fn set_focus(&self, thread: Option<&str>) {
        let mut f = self.focus.lock().unwrap();
        if f.as_deref() != thread {
            *f = thread.map(str::to_string);
        }
    }

    /// Drop transcripts of threads nobody is looking at and nothing is running in.
    pub fn collect_garbage(&self, idle: Duration) {
        let focus = self.focus.lock().unwrap().clone();
        let mut st = self.lock();
        let busy_parents: Vec<String> = st.threads.iter().filter(|t| t.busy()).filter_map(|t| t.parent.clone()).collect();
        for t in &mut st.threads {
            let idle_long = t.touched.is_none_or(|at| at.elapsed() >= idle);
            if t.loaded && !t.busy() && idle_long && focus.as_deref() != Some(&t.id) && !busy_parents.contains(&t.id) {
                t.items = Vec::new();
                t.loaded = false;
            }
        }
    }

    pub fn open_project(&self, path: &str) -> String {
        self.update(|st| {
            if let Some(p) = st.projects.iter().find(|p| p.path == path) {
                return p.id.clone();
            }
            let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
            let id = uuid::Uuid::new_v4().to_string();
            st.projects.push(Project { id: id.clone(), name, path: path.to_string() });
            self.store.save_meta(st);
            id
        })
    }

    pub fn new_thread(&self, project: &str, provider: Provider, model: &str, parent: Option<&str>) -> String {
        self.update(|st| {
            let depth = parent.and_then(|p| st.thread(p)).map(|p| p.depth + 1).unwrap_or(0);
            let id = uuid::Uuid::new_v4().to_string();
            let name = pick_name(st, project);
            st.threads.push(Thread {
                id: id.clone(),
                name,
                project: project.to_string(),
                parent: parent.map(str::to_string),
                title: "New thread".into(),
                provider,
                model: model.to_string(),
                effort: None,
                tier: None,
                status: Status::Idle,
                session: None,
                depth,
                final_text: None,
                usage: Default::default(),
                turn: 0,
                archived: false,
                queue: vec![],
                last_active: 0,
                context_tokens: 0,
                rev: 0,
                items: vec![],
                loaded: true,
                touched: Some(std::time::Instant::now()),
            });
            self.store.save_meta(st);
            id
        })
    }

    pub fn send(self: &Arc<Self>, thread: &str, text: &str) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.ensure_loaded(thread);
        let mut provider = None;
        self.edit(thread, |t| {
            if t.busy() {
                return;
            }
            if t.title == "New thread" {
                t.title = title_from(&text);
            }
            t.items.push(Item::new(Kind::User, text.clone()));
            t.status = Status::Running;
            t.final_text = None;
            provider = Some(t.provider);
        });
        let Some(provider) = provider else { return };
        self.checkpoint(thread);
        let (core, id) = (self.clone(), thread.to_string());
        std::thread::spawn(move || {
            let res = match provider {
                Provider::Claude => claude::send(&core, &id, &text),
                Provider::Codex => codex::send(&core, &id, &text),
            };
            if let Err(e) = res {
                core.turn_failed(&id, &e);
            }
        });
    }

    pub fn stop(self: &Arc<Self>, thread: &str) {
        let provider = self.lock().thread(thread).map(|t| t.provider);
        match provider {
            Some(Provider::Claude) => claude::interrupt(self, thread),
            Some(Provider::Codex) => codex::interrupt(self, thread),
            None => {}
        }
    }

    /// Stop a thread and all its descendants, marking them cancelled.
    pub fn cancel(self: &Arc<Self>, thread: &str) {
        let mut ids = self.lock().descendants(thread);
        ids.push(thread.to_string());
        for id in ids {
            let busy = self.lock().thread(&id).is_some_and(|t| t.busy());
            if busy {
                self.stop(&id);
                self.edit(&id, |t| t.status = Status::Cancelled);
            }
        }
    }

    pub fn answer(self: &Arc<Self>, thread: &str, item: &str, allow: bool) {
        let mut target = None;
        self.edit(thread, |t| {
            let provider = t.provider;
            if let Some(i) = t.item_mut(item)
                && let Kind::Approval { request, answer } = &mut i.kind
                && answer.is_none()
            {
                *answer = Some(allow);
                target = Some((provider, request.clone()));
            }
            if !t.items.iter().any(|i| matches!(i.kind, Kind::Approval { answer: None, .. })) && t.status == Status::WaitingApproval {
                t.status = Status::Running;
            }
        });
        match target {
            Some((Provider::Claude, req)) => claude::answer(self, thread, &req, allow),
            Some((Provider::Codex, req)) => codex::answer(self, &req, allow),
            None => {}
        }
    }

    /// Save one thread's transcript and the metadata now, so a crash mid-turn loses little.
    pub fn checkpoint(&self, thread: &str) {
        let st = self.lock();
        if let Some(t) = st.thread(thread) {
            self.save_thread(t);
        }
        self.store.save_meta(&st);
    }

    pub fn turn_done(&self, thread: &str, final_text: Option<String>) {
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                finish_items(t);
                if t.status != Status::Cancelled {
                    t.status = Status::Idle;
                }
                t.final_text = final_text;
                self.save_thread(t);
            }
            self.store.save_meta(st);
        });
    }

    pub fn turn_failed(&self, thread: &str, why: &str) {
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                t.items.push(Item::new(Kind::Notice, why));
                if t.status != Status::Cancelled {
                    t.status = Status::Failed;
                }
                finish_items(t);
                self.save_thread(t);
            }
            self.store.save_meta(st);
        });
    }

    pub fn save_settings(&self, settings: Settings) {
        self.update(|st| {
            st.settings = settings;
            self.store.save_meta(st);
        });
    }

    pub fn add_pid(&self, pid: u32) {
        let started = start_time(pid);
        self.update(|st| {
            st.procs.push((pid, started));
            self.store.save_meta(st);
        });
    }

    pub fn remove_pid(&self, pid: u32) {
        self.update(|st| {
            st.procs.retain(|(p, _)| *p != pid);
            self.store.save_meta(st);
        });
    }

    /// Block until `pred` holds or `timeout` passes. Returns the final predicate value.
    pub fn wait_until(&self, timeout: Duration, mut pred: impl FnMut(&State) -> bool) -> bool {
        let guard = self.lock();
        let (guard, _) = self.changed.wait_timeout_while(guard, timeout, |st| !pred(st)).unwrap_or_else(|e| e.into_inner());
        pred(&guard)
    }

    pub fn shutdown(&self) {
        let pids = {
            let mut st = self.lock();
            for t in &mut st.threads {
                self.save_thread(t);
            }
            std::mem::take(&mut st.procs)
        };
        for (pid, _) in pids {
            kill_group(pid);
        }
        self.store.save_meta(&self.lock());
        self.store.flush();
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn title_from(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let mut t: String = line.chars().take(48).collect();
    if line.chars().count() > 48 {
        t.push('…');
    }
    t
}

/// Spawn a provider child in its own process group with the login-shell PATH and piped stdio.
/// The second value holds the last 2 KB of the child's stderr.
pub fn spawn(
    core: &Core,
    program: &str,
    args: &[String],
    cwd: &str,
    envs: &[(&str, String)],
) -> Result<(Child, Arc<Mutex<String>>), String> {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .env("PATH", crate::env::login_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("`{program}` was not found on your PATH. Install it and sign in, then send again")
        } else {
            format!("Could not start {program}: {e}")
        }
    })?;
    core.add_pid(child.id());
    // Drain stderr so a full pipe can never block the child; keep its tail for failure notices.
    let tail = Arc::new(Mutex::new(String::new()));
    if let Some(mut err) = child.stderr.take() {
        let tail = tail.clone();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = [0u8; 4096];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                push_tail(&mut tail.lock().unwrap_or_else(|e| e.into_inner()), &String::from_utf8_lossy(&buf[..n]));
            }
        });
    }
    Ok((child, tail))
}

fn push_tail(tail: &mut String, chunk: &str) {
    tail.push_str(chunk);
    if tail.len() > 2048 {
        let mut cut = tail.len() - 2048;
        while !tail.is_char_boundary(cut) {
            cut += 1;
        }
        tail.drain(..cut);
    }
}

/// `base`, plus the last non-empty stderr line (max 200 chars) when the child printed one.
pub fn with_stderr(base: &str, tail: &Mutex<String>) -> String {
    let t = tail.lock().unwrap_or_else(|e| e.into_inner());
    match t.lines().rev().map(str::trim).find(|l| !l.is_empty()) {
        Some(l) => format!("{base} ({})", l.chars().take(200).collect::<String>()),
        None => base.to_string(),
    }
}

pub fn kill_group(pid: u32) {
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
    }
}

/// Mark every item finished and expire approvals nobody answered, so a stale card can never
/// send its request id to a later turn or a restarted provider.
fn finish_items(t: &mut Thread) {
    for i in &mut t.items {
        i.done = true;
        if let Kind::Approval { answer: answer @ None, .. } = &mut i.kind {
            *answer = Some(false);
        }
    }
}

fn start_time(pid: u32) -> String {
    Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Kill leftover process groups from a previous run (crash or kill -9). A group is only touched
/// when its leader is the same process we started: same PID and same start time.
fn sweep(procs: &[(u32, String)]) {
    for (pid, started) in procs {
        if !started.is_empty() && start_time(*pid) == *started {
            kill_group(*pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stderr_tail_is_bounded_and_summarized() {
        let mut tail = String::new();
        for _ in 0..1000 {
            push_tail(&mut tail, "éé line\n");
        }
        assert!(tail.len() <= 2048);
        push_tail(&mut tail, "boom: bad\n\n  \n");
        let m = Mutex::new(tail);
        assert_eq!(with_stderr("stopped", &m), "stopped (boom: bad)");
        assert_eq!(with_stderr("stopped", &Mutex::new(String::new())), "stopped");
    }

    #[test]
    fn garbage_collection_keeps_history() {
        let dir = std::env::temp_dir().join(format!("leo-gc-{}", uuid::Uuid::new_v4()));
        let core = Core::new(Store::open(dir.clone()), || {});
        let p = core.open_project("/tmp");
        let idle = core.new_thread(&p, Provider::Claude, "claude-haiku-5-5", None);
        let busy = core.new_thread(&p, Provider::Claude, "claude-haiku-5-5", None);
        let shown = core.new_thread(&p, Provider::Claude, "claude-haiku-5-5", None);
        for t in [&idle, &busy, &shown] {
            core.edit(t, |x| x.items.push(Item::new(Kind::User, "hello")));
            core.turn_done(t, None);
        }
        core.edit(&busy, |x| x.status = Status::Running);
        core.set_focus(Some(&shown));
        core.collect_garbage(Duration::ZERO);
        {
            let st = core.lock();
            assert!(!st.thread(&idle).unwrap().loaded && st.thread(&idle).unwrap().items.is_empty());
            assert!(st.thread(&busy).unwrap().loaded, "running threads stay in memory");
            assert!(st.thread(&shown).unwrap().loaded, "the thread on screen stays in memory");
        }
        // Saving an unloaded thread must not erase its file; loading brings the history back.
        core.turn_done(&idle, None);
        core.store.flush();
        core.ensure_loaded(&idle);
        assert_eq!(core.lock().thread(&idle).unwrap().items.len(), 1);
        drop(core);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

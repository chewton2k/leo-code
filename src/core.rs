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
}

impl Core {
    pub fn new(store: Store, repaint: impl Fn() + Send + Sync + 'static) -> Arc<Core> {
        let mut st = store.load();
        sweep(&st.pids);
        st.pids.clear();
        for i in 0..st.threads.len() {
            if st.threads[i].name.is_empty() {
                let project = st.threads[i].project.clone();
                st.threads[i].name = pick_name(&st, &project);
            }
        }
        for t in &mut st.threads {
            if t.busy() {
                t.status = Status::Failed;
                t.items.push(Item::new(Kind::Notice, "leo closed during this turn. Send again to continue"));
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
                f(t)
            }
        });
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

    pub fn new_thread(&self, project: &str, provider: Provider, model: &str, mode: Mode, parent: Option<&str>) -> String {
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
                mode,
                status: Status::Idle,
                session: None,
                depth,
                final_text: None,
                items: vec![],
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

    pub fn turn_done(&self, thread: &str, final_text: Option<String>) {
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                for i in &mut t.items {
                    i.done = true;
                }
                if t.status != Status::Cancelled {
                    t.status = Status::Idle;
                }
                t.final_text = final_text;
                self.store.save_items(&t.id, &t.items);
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
                for i in &mut t.items {
                    i.done = true;
                }
                self.store.save_items(&t.id, &t.items);
            }
            self.store.save_meta(st);
        });
    }

    pub fn add_pid(&self, pid: u32) {
        self.update(|st| {
            st.pids.push(pid);
            self.store.save_meta(st);
        });
    }

    pub fn remove_pid(&self, pid: u32) {
        self.update(|st| {
            st.pids.retain(|p| *p != pid);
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
                self.store.save_items(&t.id, &t.items);
            }
            std::mem::take(&mut st.pids)
        };
        for pid in pids {
            kill_group(pid);
        }
        self.store.save_meta(&self.lock());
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
pub fn spawn(core: &Core, program: &str, args: &[String], cwd: &str, envs: &[(&str, String)]) -> Result<Child, String> {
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
    // Drain stderr so a full pipe can never block the child.
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut sink = [0u8; 4096];
            let mut err = err;
            while matches!(err.read(&mut sink), Ok(n) if n > 0) {}
        });
    }
    Ok(child)
}

pub fn kill_group(pid: u32) {
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
    }
}

/// Kill leftover process groups from a previous run (crash or kill -9).
/// PIDs get reused after a reboot, so only groups still led by claude/codex are touched.
fn sweep(pids: &[u32]) {
    for &pid in pids {
        let comm = Command::new("ps").args(["-o", "comm=", "-p", &pid.to_string()]).output();
        let ours = comm.is_ok_and(|o| {
            let c = String::from_utf8_lossy(&o.stdout).to_lowercase();
            c.contains("claude") || c.contains("codex")
        });
        if ours {
            kill_group(pid);
        }
    }
}

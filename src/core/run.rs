use super::*;

const OUTPUT: usize = 32 * 1024;
const AT_ONCE: usize = 4;
const LONGEST: Duration = Duration::from_secs(7 * 24 * 3600);

pub struct Run {
    pub script: String,
    started: Instant,
    stop: AtomicBool,
    output: Mutex<Vec<u8>>,
    ended: OnceLock<(String, Duration)>,
}

impl Run {
    pub fn running(&self) -> bool {
        self.ended.get().is_none()
    }

    pub fn ended(&self) -> Option<&str> {
        self.ended.get().map(|(how, _)| how.as_str())
    }

    pub fn seconds(&self) -> u64 {
        self.ended.get().map_or_else(|| self.started.elapsed(), |(_, took)| *took).as_secs()
    }

    pub fn output(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
}

impl Core {
    pub fn script_run(&self, thread: &str) -> Option<Arc<Run>> {
        self.runs.lock().unwrap().get(thread).cloned()
    }

    /// Why no script may start in this thread's folder, and that folder when one may.
    pub fn script_dir(&self, thread: &str) -> Result<String, &'static str> {
        let (dir, fixing) = {
            let st = self.lock();
            let t = st.thread(thread).ok_or("The thread is gone")?;
            if t.archived || st.place(t).is_none_or(|(_, closed)| closed) {
                return Err("This thread is read-only");
            }
            let fixing: Vec<String> = st.threads.iter().filter(|o| o.fixing()).map(|o| thread_dir(&st, o)).collect();
            (thread_dir(&st, t), fixing)
        };
        let real = |path: &str| std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
        let here = real(&dir);
        if fixing.iter().map(|other| real(other)).any(|other| here.starts_with(&other) || other.starts_with(&here)) {
            return Err("Leo is fixing a pull request in this folder. Review it on your Mac first");
        }
        Ok(dir)
    }

    pub fn run_script(self: &Arc<Self>, thread: &str, script: &str) -> Result<(), String> {
        let saved = {
            let st = self.lock();
            st.thread(thread).and_then(|t| st.project(&t.project)).is_some_and(|p| p.scripts.iter().any(|s| s == script))
        };
        if !saved {
            return Err("That is not one of this project's saved scripts".into());
        }
        let dir = self.script_dir(thread)?;
        let run = Arc::new(Run {
            script: script.to_string(),
            started: Instant::now(),
            stop: AtomicBool::new(false),
            output: Mutex::default(),
            ended: OnceLock::new(),
        });
        {
            let mut runs = self.runs.lock().unwrap();
            if runs.get(thread).is_some_and(|r| r.running()) {
                return Err("Stop the running script first".into());
            }
            if runs.values().filter(|r| r.running()).count() >= AT_ONCE {
                return Err(format!("{AT_ONCE} scripts are already running. Stop one first"));
            }
            runs.insert(thread.to_string(), run.clone());
        }
        let core = self.clone();
        std::thread::spawn(move || {
            let sink = run.clone();
            let mut group = None;
            let ran = run_shell_into(
                &run.script,
                &dir,
                &[("NO_COLOR", "1"), ("FORCE_COLOR", "0")],
                true,
                LONGEST,
                |pid| {
                    group = Some(pid);
                    core.add_pid(pid);
                },
                || run.stop.load(Ordering::Acquire),
                move |bytes| {
                    let mut output = sink.output.lock().unwrap_or_else(|e| e.into_inner());
                    output.extend_from_slice(bytes);
                    let over = output.len().saturating_sub(OUTPUT);
                    output.drain(..over);
                },
            );
            if let Some(pid) = group {
                core.remove_pid(pid);
            }
            let how = ran.map_or_else(|why| why, |()| "finished".to_string());
            let _ = run.ended.set((how, run.started.elapsed()));
            (core.repaint)();
        });
        Ok(())
    }

    pub fn stop_script(&self, thread: &str) {
        if let Some(run) = self.script_run(thread) {
            run.stop.store(true, Ordering::Release);
        }
    }
}

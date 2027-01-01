use super::*;
use crate::git::Start;

const CLEANUP_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 60 });
pub(crate) const CHANGED: &str = "The clean-up command changed files, so the copy was kept.";

#[derive(Clone, Debug, PartialEq)]
pub enum CleanupNote {
    Failed(String, String),
    Kept,
}

pub(super) enum Cleanup {
    Skipped,
    Stopped,
    Ran(Option<(String, String)>),
}

pub(super) struct Removal<'a> {
    pub repo: &'a str,
    pub path: &'a str,
    pub command: String,
    pub clear: bool,
    pub merged: Option<&'a str>,
    pub keep_record: bool,
}

impl Core {
    pub fn take_cleanup_notes(&self) -> Vec<CleanupNote> {
        std::mem::take(&mut self.cleanup_notes.lock().unwrap())
    }

    pub(super) fn cleanup_of(&self, repo: &str) -> String {
        self.lock().projects.iter().find(|p| p.path == repo).map(|p| p.cleanup.clone()).unwrap_or_default()
    }

    pub(super) fn copy_busy(&self, st: &State, path: &str) -> bool {
        let claude = self.claude.lock().unwrap();
        st.threads.iter().filter(|t| t.cwd.as_deref() == Some(path)).any(|t| {
            t.busy() || t.harness.measuring || claude.contains_key(&t.id) || self.checking.lock().unwrap().contains_key(&t.id)
                || t.parent.as_deref().and_then(|id| st.thread(id)).is_some_and(Thread::busy)
                || st.descendants(&t.id).iter().any(|id| st.thread(id).is_some_and(Thread::busy))
        })
    }

    pub(super) fn choose_start(self: &Arc<Self>, thread: &str, turn: u64) -> Option<String> {
        let (repo, pair) = {
            let st = self.lock();
            let t = st.thread(thread).filter(|t| {
                t.turn == turn && t.status == Status::Running && t.worktree_pending && t.worktree_base.is_none()
                    && t.parent.is_none() && !t.fixing() && t.harness.from.as_ref().is_none_or(|from| from.pull.is_none())
            })?;
            if !st.fresh_copies(&t.project) {
                return None;
            }
            (st.project(&t.project)?.path.clone(), t.pair.clone())
        };
        let (base, line) = match crate::git::fresh_start(&repo) {
            Start::Main(tip) => (Some(tip), None),
            Start::Folder => (None, None),
            Start::Offline => (None, Some("Could not reach GitHub, so this copy starts from your folder.".to_string())),
            Start::Ahead(1, main) => (None, Some(format!("This copy starts from your folder, which has 1 commit that is not on {main}."))),
            Start::Ahead(own, main) => (None, Some(format!("This copy starts from your folder, which has {own} commits that are not on {main}."))),
        };
        if self.lock().thread(thread).is_some_and(|t| t.turn == turn && t.status == Status::Stopping) {
            self.end_turn(thread, turn, TurnEnd::Stopped(None));
            return None;
        }
        let Some(pair) = pair else {
            if let Some(line) = line {
                self.notice(thread, line);
            }
            return base;
        };
        let base = base.or_else(|| crate::git::head_commit(&repo));
        let told: Vec<String> = self.update(|st| {
            if st.thread(thread).is_none_or(|t| t.worktree_base.is_some()) {
                return vec![];
            }
            let halves = st.threads.iter().filter(|t| t.pair.as_ref() == Some(&pair) && t.worktree_pending && t.worktree_base.is_none());
            let ids: Vec<String> = halves.map(|t| t.id.clone()).collect();
            for id in &ids {
                if let Some(t) = st.thread_mut(id) {
                    t.worktree_base = base.clone();
                }
            }
            self.store.save_meta(st);
            ids
        });
        if let Some(line) = line {
            told.iter().for_each(|id| self.notice(id, line.clone()));
        }
        base
    }

    pub(super) fn run_cleanup(&self, repo: &str, path: &str, command: &str) -> Cleanup {
        let command = command.trim();
        if command.is_empty() || !crate::git::may_clean_up(repo, path) {
            return Cleanup::Skipped;
        }
        let closing = || self.closing.load(Ordering::Acquire);
        let Ok(folder) = crate::git::in_worktree(repo, Path::new(path)).map(|f| f.to_string_lossy().into_owned()) else { return Cleanup::Skipped };
        if closing() {
            return Cleanup::Stopped;
        }
        let envs = [("LEO_PROJECT_ROOT", repo), ("LEO_WORKTREE_PATH", folder.as_str())];
        let mut group = None;
        let ran = run_shell(command, &folder, &envs, true, CLEANUP_TIMEOUT, |pid| {
            group = Some(pid);
            self.add_pid(pid);
        }, closing);
        if let Some(pid) = group {
            self.remove_pid(pid);
        }
        if closing() { Cleanup::Stopped } else { Cleanup::Ran(ran.err()) }
    }

    pub(super) fn note_cleanup(&self, ran: Cleanup, kept: bool) {
        let Cleanup::Ran(failed) = ran else { return };
        let note = match failed {
            _ if kept => CleanupNote::Kept,
            Some((why, output)) => CleanupNote::Failed(why, output.trim().to_string()),
            None => return,
        };
        self.cleanup_notes.lock().unwrap().push(note);
        (self.repaint)();
    }

    pub(super) fn remove_copy(&self, copy: &Removal, free: &dyn Fn() -> bool) -> bool {
        let Removal { repo, path, merged, .. } = *copy;
        let Some(head) = crate::git::finished_head(repo, path, merged, copy.clear) else {
            if copy.clear {
                crate::git::clear_build_files(repo, path);
            }
            return false;
        };
        let ran = self.run_cleanup(repo, path, &copy.command);
        if matches!(ran, Cleanup::Stopped) {
            return false;
        }
        if copy.clear {
            crate::git::clear_build_files(repo, path);
        }
        if crate::git::finished_head(repo, path, merged, false).as_deref() != Some(head.as_str()) {
            self.note_cleanup(ran, true);
            return false;
        }
        if !free() || copy.keep_record && !self.record_reclaimed(path, &head) {
            return false;
        }
        if let Err(error) = crate::git::remove_finished_worktree(repo, path, &head, merged) {
            self.log_event("worktree_remove", "", json!({"path": path, "error": error}));
            return false;
        }
        self.note_cleanup(ran, false);
        true
    }

    fn record_reclaimed(&self, path: &str, head: &str) -> bool {
        {
            let mut st = self.lock();
            st.reclaimed_worktrees.insert(path.to_string(), head.to_string());
            self.store.save_meta(&st);
        }
        self.store.worktree_reclaim_saved(path, head)
    }
}

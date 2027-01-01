use super::*;
use crate::git::Start;
use std::path::PathBuf;

const MERGE_RECHECK: i64 = 300;
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 60 });
pub(crate) const CHANGED: &str = "The clean-up command changed files, so the copy was kept.";

#[derive(Clone, Debug, PartialEq)]
pub enum CleanupNote {
    Failed(String, String),
    Kept,
    Removed { copies: usize, bytes: u64, in_use: usize },
}

pub(super) struct Merge {
    pub(super) head: String,
    pub(super) asked: i64,
    pub(super) ended: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct FinishedCopy {
    repo: String,
    pub path: String,
    pub thread: String,
    merged: Option<String>,
    pub merged_at: Option<i64>,
    pub last_active: i64,
    pub size: Option<u64>,
}

impl FinishedCopy {
    pub fn name(&self) -> &str {
        Path::new(&self.path).file_name().and_then(|name| name.to_str()).unwrap_or(&self.path)
    }
}

pub(super) enum Left {
    InUse,
    Told,
}

fn inside(dirs: &[PathBuf], path: &str) -> bool {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
    dirs.iter().any(|dir| dir.starts_with(path) || dir.starts_with(&real))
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

    pub(super) fn remove_copy(&self, copy: &Removal, free: &dyn Fn() -> bool) -> Result<(), Left> {
        let Removal { repo, path, merged, .. } = *copy;
        let Some(head) = crate::git::finished_head(repo, path, merged, copy.clear) else {
            if copy.clear {
                crate::git::clear_build_files(repo, path);
            }
            return Err(Left::InUse);
        };
        let ran = self.run_cleanup(repo, path, &copy.command);
        if matches!(ran, Cleanup::Stopped) {
            return Err(Left::Told);
        }
        if copy.clear {
            crate::git::clear_build_files(repo, path);
        }
        if crate::git::finished_head(repo, path, merged, false).as_deref() != Some(head.as_str()) {
            let told = matches!(ran, Cleanup::Ran(_));
            self.note_cleanup(ran, true);
            return Err(if told { Left::Told } else { Left::InUse });
        }
        if !free() || copy.keep_record && !self.record_reclaimed(path, &head) {
            return Err(Left::InUse);
        }
        if let Err(error) = crate::git::remove_finished_worktree(repo, path, &head, merged) {
            self.log_event("worktree_remove", "", json!({"path": path, "error": error}));
            return Err(Left::InUse);
        }
        self.note_cleanup(ran, false);
        Ok(())
    }

    pub(crate) fn terminal_in(&self, path: &str) -> bool {
        let open: Vec<PathBuf> = self.terminals.list().into_iter().map(|(_, cwd)| cwd.into()).collect();
        inside(&open, path)
    }

    pub(super) fn running_in(&self, serving: &[PathBuf], path: &str) -> bool {
        inside(serving, path) || self.terminal_in(path)
    }

    fn unused_copy<'a>(&self, st: &'a State, repo: &str, path: &str) -> Option<&'a Thread> {
        let here: Vec<&Thread> = st.threads.iter().filter(|t| t.cwd.as_deref() == Some(path)).collect();
        let own = |t: &&Thread| !State::is_captain_lead(t) && st.project(&t.project).is_some_and(|p| p.path == repo);
        if !here.iter().all(own) || st.unread_fixes.iter().any(|dir| Path::new(dir).starts_with(path)) {
            return None;
        }
        let mut family: HashSet<String> = HashSet::new();
        for t in &here {
            let leads = std::iter::successors(Some(*t), |t| st.thread(t.parent.as_deref().or(t.side_of.as_deref())?));
            family.extend(leads.take(st.threads.len()).map(|t| t.id.clone()));
            family.extend(st.family_ids(&t.id));
        }
        let reviews = self.reviews.lock().unwrap();
        let idle = |t: &Thread| {
            self.resting(st, t) && !t.pinned && t.pair.is_none() && t.harness.pull.made.is_none()
                && !t.harness.runs.iter().any(|run| !matches!(run.phase, RunPhase::Ended { .. }))
                && (reviews.is_empty() || t.loaded && !t.items.iter().any(|i| reviews.contains(&i.id)))
        };
        let scheduled = st.schedules.iter().any(|s| s.target.as_ref().is_some_and(|id| family.contains(id)));
        if scheduled || !family.iter().all(|id| st.thread(id).is_some_and(idle)) {
            return None;
        }
        here.iter().find(|t| t.parent.is_none()).or(here.first()).copied()
    }

    fn merged_at(&self, repo: &str, path: &str, head: &str, number: u64) -> Option<i64> {
        let now = unix_now();
        if let Some(known) = self.merges.lock().unwrap().get(path)
            && known.head == head
            && (known.ended.is_some() || (0..MERGE_RECHECK).contains(&(now - known.asked)))
        {
            return known.ended;
        }
        if !crate::git::repo_url(repo).is_some_and(|url| url.starts_with("https://github.com/")) {
            return None;
        }
        let main = crate::git::base_branch(repo).or_else(|| crate::git::default_branch(repo));
        let ended = crate::git::pr_status(path, (number != 0).then_some(number)).ok().flatten()
            .filter(|pr| pr.state == "MERGED" && pr.head == head && main.as_ref() == Some(&pr.base))
            .map(|pr| pr.ended);
        self.merges.lock().unwrap().insert(path.to_string(), Merge { head: head.to_string(), asked: now, ended });
        ended
    }

    pub(super) fn settled_head(&self, repo: &str, path: &str) -> Option<String> {
        let number = self.lock().threads.iter().find(|t| t.cwd.as_deref() == Some(path) && t.settled && t.merged).map(|t| t.settled_pull)?;
        let head = crate::git::head_commit(path)?;
        self.merged_at(repo, path, &head, number).map(|_| head)
    }

    pub(crate) fn finished_copies(&self, held: &[PathBuf]) -> Vec<FinishedCopy> {
        let serving = crate::machine::server_folders();
        self.storage_worktrees().into_iter().filter_map(|(repo, path)| {
            if inside(held, &path) || inside(&serving, &path) {
                return None;
            }
            let (thread, last_active, number) = {
                let st = self.lock();
                let t = self.unused_copy(&st, &repo, &path)?;
                let from = t.harness.from.as_ref().and_then(|from| from.pull);
                let number = [Some(t.harness.pull.number), from, Some(t.settled_pull)].into_iter().flatten().find(|n| *n != 0);
                (t.id.clone(), t.last_active, number.unwrap_or_default())
            };
            let head = crate::git::head_commit(&path)?;
            if crate::git::finished_head(&repo, &path, Some(&head), true)? != head {
                return None;
            }
            let ahead = crate::git::worktree_counts(&repo, &path).ok()?.1 > 0;
            let merged_at = if ahead || number != 0 { self.merged_at(&repo, &path, &head, number) } else { None };
            if ahead && merged_at.is_none() {
                return None;
            }
            Some(FinishedCopy { repo, path, thread, merged: ahead.then_some(head), merged_at, last_active, size: None })
        }).collect()
    }

    pub(crate) fn remove_finished(&self, copies: &[FinishedCopy], held: &[PathBuf]) -> Vec<String> {
        let serving = crate::machine::server_folders();
        let (mut removed, mut bytes, mut in_use) = (vec![], 0u64, 0);
        for copy in copies {
            let (repo, path, merged) = (copy.repo.as_str(), copy.path.as_str(), copy.merged.as_deref());
            let _cleanup = self.worktree_cleanup.lock().unwrap();
            let free = || !inside(held, path) && !self.running_in(&serving, path) && self.unused_copy(&self.lock(), repo, path).is_some();
            let threads: Vec<String> = self.lock().threads.iter().filter(|t| t.cwd.as_deref() == Some(path)).map(|t| t.id.clone()).collect();
            let ready = free() && crate::git::finished_head(repo, path, merged, true).is_some() && self.end_processes(&threads, vec![]).is_ok();
            let removal = Removal { repo, path, command: self.cleanup_of(repo), clear: true, merged, keep_record: true };
            let gone = if ready { self.remove_copy(&removal, &|| free() && !self.copy_busy(&self.lock(), path)) } else { Err(Left::InUse) };
            match gone {
                Ok(()) => {
                    removed.push(copy.path.clone());
                    bytes += copy.size.unwrap_or_default();
                }
                Err(Left::InUse) => in_use += 1,
                Err(Left::Told) => {}
            }
        }
        if !removed.is_empty() || in_use > 0 {
            self.cleanup_notes.lock().unwrap().push(CleanupNote::Removed { copies: removed.len(), bytes, in_use });
            (self.repaint)();
        }
        removed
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

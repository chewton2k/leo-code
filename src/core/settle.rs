use super::*;

const RECHECK: Duration = Duration::from_secs(600);

impl Thread {
    pub fn mark_read(&mut self) {
        self.unread = false;
    }

    pub fn can_fold(&self) -> bool {
        !self.pinned && !self.harness.pull.fix && !self.harness.pull.merge
            && !self.archived && !self.is_side_chat() && self.parent.is_none() && !State::is_captain_lead(self)
            && !self.busy() && self.pair.is_none() && !self.worktree_pending && self.queue.is_empty()
            && self.resume_at.is_none() && self.resume_text.is_none() && !self.harness.measuring
    }

    pub(super) fn due(&self, now: i64, days: u8) -> bool {
        days > 0 && self.last_active > 0 && now.saturating_sub(self.last_active) >= i64::from(days) * 86_400
    }
}

impl Core {
    pub(crate) fn mark_seen(&self, id: &str) {
        let behind = |t: &Thread| !t.busy() && t.read_turn < t.turn;
        let (unread, late) = self.lock().thread(id).map_or((false, false), |t| (t.unread, behind(t)));
        if unread {
            self.set_thread(id, Thread::mark_read);
        }
        if late {
            self.update(|st| {
                if let Some(t) = st.threads.iter_mut().find(|t| t.id == id && behind(t)) {
                    t.read_turn = t.turn;
                }
            });
        }
    }

    pub fn set_settled(&self, id: &str, settled: bool) -> bool {
        if settled {
            return self.fold_thread(id, None);
        }
        self.update(|st| {
            let Some(t) = st.thread_mut_if(id, |t| t.settled && !t.archived) else { return false };
            (t.settled, t.kept) = (false, true);
            self.store.save_meta(st);
            true
        })
    }

    pub(super) fn fold_thread(&self, id: &str, merged: Option<u64>) -> bool {
        self.update(|st| {
            let Some(t) = st.thread(id) else { return false };
            if merged.is_some() && (t.kept || t.walled || !t.later.is_empty()) || !self.can_settle(st, t, &self.terminals.list()) { return false; }
            let t = st.thread_mut(id).unwrap();
            (t.settled, t.snooze) = (true, None);
            if let Some(n) = merged { t.settled_pull = n; }
            t.merged = merged.is_some();
            self.store.save_meta(st);
            true
        })
    }

    pub(super) fn eligible(&self, st: &State, t: &Thread, terminals: &[(u64, String)]) -> bool {
        t.last_active > 0 && !t.walled && t.snooze.is_none() && t.later.is_empty() && st.place(t).is_some_and(|(_, closed)| !closed) && self.can_settle(st, t, terminals)
    }

    pub(super) fn resting(&self, st: &State, x: &Thread) -> bool {
        !x.busy() && !x.harness.pull.fix && !x.harness.pull.merge
            && !self.pulls.lock().unwrap().get(&x.id).is_some_and(|pull| pull.preparing || pull.merging)
            && !x.harness.jobs.iter().any(|job| st.working(job))
            && !x.items.iter().any(|i| matches!(i.kind, Kind::Approval { answer: None, .. }))
            && !st.settling.contains(&x.id) && !x.uncommitted() && !x.worktree_pending
            && x.queue.is_empty() && x.resume_at.is_none() && x.resume_text.is_none() && !x.harness.measuring
            && !x.has_running_helpers() && !self.checking.lock().unwrap().contains_key(&x.id)
            && !self.script_run(&x.id).is_some_and(|r| r.running())
    }

    fn can_settle(&self, st: &State, t: &Thread, terminals: &[(u64, String)]) -> bool {
        if !t.can_fold() || t.settled { return false; }
        let shared = st.project(&t.project).map_or("", |p| p.path.as_str());
        st.family_ids(&t.id).iter().all(|id| {
            st.thread(id).is_some_and(|x| {
                self.resting(st, x) && !asks(&x.items) && (x.loaded || x.final_text.as_ref().is_none_or(|s| !s.trim_end().ends_with('?')))
                    && (thread_dir(st, x) == shared || !terminals.iter().any(|(_, path)| *path == thread_dir(st, x)))
            })
        })
    }

    pub fn settle_finished(&self, project: Option<&str>) -> Vec<String> {
        self.settle_where(project, None, |_| true)
    }

    pub(crate) fn settle_folder(&self, project: &str, folder: &str) -> Vec<String> {
        self.settle_where(Some(project), Some(folder), |_| true)
    }

    pub(super) fn settle_scan(&self, checked: &mut HashMap<String, Instant>) {
        self.settle_where(None, None, |id| {
            let fresh = checked.get(id).is_some_and(|at| at.elapsed() < RECHECK);
            if !fresh {
                checked.insert(id.to_string(), Instant::now());
            }
            !fresh
        });
    }

    fn settle_where(&self, project: Option<&str>, folder: Option<&str>, mut may_check: impl FnMut(&str) -> bool) -> Vec<String> {
        let terminals = self.terminals.list();
        let bulk = project.is_some();
        let candidates: Vec<_> = {
            let st = self.lock();
            let days = st.settings.settle_days;
            st.threads.iter()
                .filter(|t| project.is_none_or(|p| t.project == p) && self.eligible(&st, t, &terminals))
                .filter(|t| !t.kept && (!bulk || !t.unread) && folder.is_none_or(|id| !t.pinned && t.folder.as_deref() == Some(id)))
                .map(|t| {
                    let dir = thread_dir(&st, t);
                    let own = st.project(&t.project).is_some_and(|p| p.path != dir);
                    (t.id.clone(), t.turn, dir, t.harness.pull.number, own, t.due(unix_now(), days))
                })
                .collect()
        };
        let mut folded = Vec::new();
        for (id, turn, dir, number, own, due) in candidates {
            if self.closing.load(Ordering::Acquire) { break; }
            let check_pull = (own || number != 0) && may_check(&id);
            if !bulk && !due && !check_pull { continue; }
            let pull = if check_pull { ended(&dir, number, own) } else { None };
            if self.apply_settle(&id, turn, &dir, number, pull, bulk) {
                folded.push(id);
            }
        }
        folded
    }

    pub(super) fn watched_settle(&self, id: &str, dir: &str, pr: &crate::git::Pr, merged: bool) {
        let turn = {
            let st = self.lock();
            let Some(t) = st.thread(id).filter(|t| t.harness.pull.number == pr.number) else { return };
            t.turn
        };
        self.set_pull_watch(id, pr.number, |w| (w.fix, w.merge) = (false, false));
        self.apply_settle(id, turn, dir, pr.number, Some((pr.number, merged, pr.ended)), false);
    }

    fn apply_settle(&self, id: &str, turn: u64, dir: &str, number: u64, pull: Option<(u64, bool, i64)>, bulk: bool) -> bool {
        self.update(|st| {
            let Some(t) = st.thread(id).filter(|t| t.turn == turn && t.harness.pull.number == number && thread_dir(st, t) == dir
                && self.eligible(st, t, &self.terminals.list())) else { return false };
            let immediate = pull.filter(|&(n, _, at)| n != t.settled_pull && (at == 0 || at >= t.asked_at));
            if t.kept || bulk && t.unread { return false; }
            if !bulk && immediate.is_none() && !t.due(unix_now(), st.settings.settle_days) { return false; }
            let t = st.thread_mut(id).unwrap();
            t.settled = true;
            if let Some((n, merged, _)) = immediate {
                t.settled_pull = n;
                t.merged = merged;
                if merged {
                    self.settled_pulls.lock().unwrap().push((id.to_string(), n));
                }
            }
            self.store.save_meta(st);
            true
        })
    }
}

fn ended(dir: &str, number: u64, own: bool) -> Option<(u64, bool, i64)> {
    if number == 0 && (!own || !crate::git::repo_url(dir).is_some_and(|url| url.starts_with("https://github.com/"))) {
        return None;
    }
    let pr = crate::git::pr_status(dir, (number != 0).then_some(number)).ok().flatten()?;
    matches!(pr.state.as_str(), "MERGED" | "CLOSED").then(|| (pr.number, pr.state == "MERGED", pr.ended))
}

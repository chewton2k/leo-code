use super::*;

const RECHECK: Duration = Duration::from_secs(600);

impl Thread {
    pub fn mark_read(&mut self) {
        self.unread = false;
        self.read_at = unix_now();
    }

    pub fn can_fold(&self) -> bool {
        !self.archived && !self.is_side_chat() && self.parent.is_none() && !State::is_captain_lead(self)
            && !self.busy() && self.pair.is_none() && !self.worktree_pending && self.queue.is_empty()
            && self.resume_at.is_none() && self.resume_text.is_none() && !self.harness.measuring
    }

    pub(super) fn due(&self, now: i64, days: u8) -> bool {
        days > 0 && self.last_active > 0 && now.saturating_sub(self.last_active.max(self.read_at)) >= i64::from(days) * 86_400
    }
}

impl Core {
    pub fn set_settled(&self, id: &str, settled: bool) -> bool {
        if settled {
            return self.fold_thread(id, None);
        }
        self.update(|st| {
            let Some(t) = st.thread_mut_if(id, |t| t.settled && !t.archived) else { return false };
            t.settled = false;
            t.read_at = unix_now();
            self.store.save_meta(st);
            true
        })
    }

    pub(super) fn fold_thread(&self, id: &str, merged: Option<u64>) -> bool {
        self.update(|st| {
            if st.working(id) { return false; }
            let Some(t) = st.thread_mut_if(id, |t| t.can_fold() && !t.settled) else { return false };
            t.settled = true;
            if let Some(n) = merged { t.settled_pull = n; }
            t.merged = merged.is_some();
            self.store.save_meta(st);
            true
        })
    }

    pub(super) fn eligible(&self, st: &State, t: &Thread, terminals: &[(u64, String)]) -> bool {
        if !t.can_fold() || t.settled || t.pinned || t.unread || t.last_active == 0 || t.walled
            || st.project(&t.project).is_none_or(|p| p.archived) {
            return false;
        }
        let focus = self.focus.lock().unwrap().clone();
        let shared = st.project(&t.project).map_or("", |p| p.path.as_str());
        st.family_ids(&t.id).iter().all(|id| {
            st.thread(id).is_some_and(|x| {
                !x.busy() && !asks(&x.items)
                    && !x.items.iter().any(|i| matches!(i.kind, Kind::Approval { answer: None, .. }))
                    && !st.settling.contains(id) && !x.unread && !x.uncommitted() && !x.worktree_pending
                    && x.queue.is_empty() && x.resume_at.is_none() && x.resume_text.is_none() && !x.harness.measuring
                    && !x.has_running_helpers() && !self.checking.lock().unwrap().contains_key(id)
                    && focus.as_ref() != Some(id) && !x.phone_seen.is_some_and(|at| at.elapsed() < Duration::from_secs(30))
                    && !self.script_run(id).is_some_and(|r| r.running())
                    && (thread_dir(st, x) == shared || !terminals.iter().any(|(_, path)| *path == thread_dir(st, x)))
            })
        })
    }

    pub fn settle_finished(&self, project: Option<&str>) -> Vec<String> {
        self.settle_where(project, |_| true)
    }

    pub(super) fn settle_scan(&self, checked: &mut HashMap<String, Instant>) {
        self.settle_where(None, |id| {
            let fresh = checked.get(id).is_some_and(|at| at.elapsed() < RECHECK);
            if !fresh {
                checked.insert(id.to_string(), Instant::now());
            }
            !fresh
        });
    }

    fn settle_where(&self, project: Option<&str>, mut may_check: impl FnMut(&str) -> bool) -> Vec<String> {
        let terminals = self.terminals.list();
        let candidates: Vec<_> = {
            let st = self.lock();
            st.threads.iter().filter(|t| project.is_none_or(|p| t.project == p) && self.eligible(&st, t, &terminals))
                .map(|t| (t.id.clone(), t.turn, thread_dir(&st, t), t.harness.pull.number)).collect()
        };
        let mut folded = Vec::new();
        for (id, turn, dir, number) in candidates {
            if self.closing.load(Ordering::Acquire) { break; }
            let Some((own, touched, due)) = self.tree_of(&id, &dir) else { continue };
            if project.is_none() && (!(due || number != 0) || !may_check(&id)) { continue; }
            let Some(pull) = clean(&dir, number, own, &touched) else { continue };
            if self.unlanded_beside(std::slice::from_ref(&id), &dir).is_err() { continue; }
            if self.apply_settle(&id, turn, &dir, number, pull, project.is_some()) {
                folded.push(id);
            }
        }
        folded
    }

    fn tree_of(&self, id: &str, dir: &str) -> Option<(bool, Vec<String>, bool)> {
        let st = self.lock();
        let t = st.thread(id)?;
        let own = st.project(&t.project)?.path != dir;
        let touched = st.family_ids(id).iter().filter_map(|id| st.thread(id))
            .filter(|x| thread_dir(&st, x) == dir)
            .flat_map(|x| x.touched_paths.iter().filter(|p| !Path::new(p).is_absolute() && !p.starts_with("..")).cloned())
            .collect();
        Some((own, touched, t.due(unix_now(), st.settings.settle_days)))
    }

    pub(super) fn watched_settle(&self, id: &str, dir: &str, pr: &crate::git::Pr, merged: bool) {
        let turn = {
            let st = self.lock();
            let Some(t) = st.thread(id).filter(|t| t.harness.pull.number == pr.number) else { return };
            t.turn
        };
        self.set_pull_watch(id, pr.number, |w| (w.fix, w.merge) = (false, false));
        let Some((own, touched, _)) = self.tree_of(id, dir) else { return };
        if own && crate::git::head_commit(dir).as_ref() != Some(&pr.head)
            || !committed(dir, own, &touched)
            || self.unlanded_beside(&[id.into()], dir).is_err() {
            return;
        }
        self.apply_settle(id, turn, dir, pr.number, Some((pr.number, merged)), false);
    }

    fn apply_settle(&self, id: &str, turn: u64, dir: &str, number: u64, pull: Option<(u64, bool)>, bulk: bool) -> bool {
        self.update(|st| {
            let Some(t) = st.thread(id).filter(|t| t.turn == turn && t.harness.pull.number == number && thread_dir(st, t) == dir
                && self.eligible(st, t, &self.terminals.list())) else { return false };
            let immediate = pull.filter(|(n, _)| *n != t.settled_pull);
            if !bulk && immediate.is_none() && !t.due(unix_now(), st.settings.settle_days) { return false; }
            let t = st.thread_mut(id).unwrap();
            t.settled = true;
            if let Some((n, merged)) = immediate {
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

fn committed(dir: &str, own: bool, touched: &[String]) -> bool {
    if !own && touched.is_empty() {
        return true;
    }
    let mut args = vec!["--literal-pathspecs", "status", "--porcelain", "--untracked-files=all", "--"];
    if !own {
        args.extend(touched.iter().map(String::as_str));
    }
    crate::git::git_timed(dir, &args, Duration::from_secs(5)).is_ok_and(|s| s.is_empty())
}

fn clean(dir: &str, number: u64, own: bool, touched: &[String]) -> Option<Option<(u64, bool)>> {
    let path = Path::new(dir);
    if !path.is_dir() { return None; }
    if !path.ancestors().any(|p| p.join(".git").exists()) {
        return (number == 0).then_some(None);
    }
    if !committed(dir, own, touched) { return None; }
    if !own && number == 0 { return Some(None); }
    let git = |args: &[&str]| crate::git::git_timed(dir, args, Duration::from_secs(5)).ok();
    let remote = !git(&["remote"])?.trim().is_empty();
    let mut closed = None;
    if number != 0 || remote && crate::git::repo_url(dir).is_some_and(|url| url.starts_with("https://github.com/")) {
        let status = crate::git::pr_status(dir, (number != 0).then_some(number));
        match if number == 0 { status.ok().flatten() } else { status.ok()? } {
            Some(pr) if matches!(pr.state.as_str(), "MERGED" | "CLOSED") && (!own || crate::git::head_commit(dir).as_ref() == Some(&pr.head)) => return Some(Some((pr.number, pr.state == "MERGED"))),
            Some(pr) if pr.state == "CLOSED" => closed = Some((pr.number, false)),
            Some(_) => return None,
            None if number != 0 => return None,
            None => {}
        }
    }
    if !own { return Some(closed); }
    if let Some(base) = crate::git::default_branch(dir) {
        let base = if remote { format!("origin/{base}") } else { base };
        if !git(&["rev-list", "-1", &format!("{base}..HEAD")])?.trim().is_empty() { return None; }
    } else if remote || crate::git::head_commit(dir).is_some() {
        return None;
    }
    Some(closed)
}

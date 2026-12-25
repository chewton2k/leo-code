use super::*;
use crate::git::{CheckState, Pr};
use crate::state::{Fixing, PullWatch};

const TICK: Duration = Duration::from_secs(20);
/// Checks can appear a moment after a push, so a green commit has to stay green this long.
const STEADY: Duration = Duration::from_secs(20);
const STEADY_WITHOUT_CHECKS: Duration = Duration::from_secs(120);

/// What leo is doing with a thread's pull request right now.
#[derive(Clone, Default)]
pub struct PullRun {
    pub preparing: bool,
    pub merging: bool,
    /// The check whose log could not be read.
    pub no_log: Option<String>,
    green: Option<(String, Instant)>,
}

#[derive(Debug, PartialEq)]
enum Next {
    Wait,
    Fix,
    GiveUp,
    Merge,
    Settle,
    Off(String),
}

struct Seen {
    idle: bool,
    on_branch: bool,
    green_for: Duration,
}

/// Whether something is broken that no fix was asked for yet.
fn unseen_work(pr: &Pr, w: &PullWatch) -> bool {
    let failed = pr.count(CheckState::Failed) > 0 && pr.head != w.tried_head;
    failed || pr.changes_requested && pr.open_comments(true).iter().any(|c| !w.tried_comments.contains(&c.id))
}

fn next(pr: &Pr, w: &PullWatch, seen: &Seen) -> Next {
    match pr.state.as_str() {
        "OPEN" => {}
        "MERGED" if w.merge && seen.idle => return Next::Settle,
        "MERGED" if w.merge => return Next::Wait,
        "MERGED" => return Next::Off(String::new()),
        _ => return Next::Off(if w.merge { format!("#{} was closed, so leo will not merge it.", pr.number) } else { String::new() }),
    }
    if w.merge && pr.fork && pr.head != w.merge_head {
        return Next::Off(format!("#{} comes from a fork and has a new commit, so merging when ready was turned off. Look at it and turn it on again.", pr.number));
    }
    if w.merge && seen.idle && ready(pr) && seen.green_for >= if pr.checks.is_empty() { STEADY_WITHOUT_CHECKS } else { STEADY } {
        return Next::Merge;
    }
    let settled = pr.count(CheckState::Pending) == 0;
    if w.fix && !w.stopped && !pr.fork && seen.idle && seen.on_branch && settled && unseen_work(pr, w) {
        return if w.tries >= w.cap { Next::GiveUp } else { Next::Fix };
    }
    Next::Wait
}

fn ready(pr: &Pr) -> bool {
    pr.can_merge() && pr.clear && !pr.changes_requested && !pr.head.is_empty()
}

pub fn start(core: &Arc<Core>) {
    let weak = Arc::downgrade(core);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(TICK);
            let Some(core) = weak.upgrade() else { return };
            core.watch_pulls();
        }
    });
}

/// A pull request can be handed to this thread's agent, or merged for it, at all.
pub fn may_watch(t: &Thread) -> bool {
    !t.walled && t.parent.is_none()
}

/// leo can hold back a merge only where it sees each command first.
pub fn may_fix_alone(t: &Thread, pr: &Pr) -> bool {
    may_watch(t) && !pr.fork && t.provider != Provider::Agy
}

impl Core {
    pub fn pull_run(&self, thread: &str) -> PullRun {
        self.pulls.lock().unwrap().get(thread).cloned().unwrap_or_default()
    }

    fn run_pull<T>(&self, thread: &str, change: impl FnOnce(&mut PullRun) -> T) -> T {
        let out = change(self.pulls.lock().unwrap().entry(thread.to_string()).or_default());
        (self.repaint)();
        out
    }

    pub fn take_settled_pulls(&self) -> Vec<(String, u64)> {
        std::mem::take(&mut self.settled_pulls.lock().unwrap())
    }

    pub fn set_pull_watch(&self, thread: &str, number: u64, change: impl FnOnce(&mut PullWatch)) {
        self.update(|st| {
            let Some(t) = st.thread_mut_if(thread, may_watch) else { return };
            let mut watch = t.harness.pull.of(number);
            change(&mut watch);
            t.harness.pull = watch;
            self.store.save_meta(st);
        });
    }

    fn watch_pulls(self: &Arc<Self>) {
        let watched: Vec<(String, String, u64)> = {
            let st = self.lock();
            let on = |t: &&Thread| {
                let w = &t.harness.pull;
                may_watch(t) && !t.worktree_pending && (w.merge || w.fix && !w.stopped && !t.archived)
            };
            st.threads.iter().filter(on).map(|t| (t.id.clone(), thread_dir(&st, t), t.harness.pull.number)).collect()
        };
        for (thread, dir, number) in watched {
            if self.closing.load(Ordering::Acquire) {
                return;
            }
            // A read that fails changes nothing: the next tick asks again.
            if Path::new(&dir).is_dir()
                && let Ok(Some(pr)) = crate::git::pr_status(&dir, Some(number))
            {
                self.step_pull(&thread, &dir, &pr);
            }
        }
    }

    fn step_pull(self: &Arc<Self>, thread: &str, dir: &str, pr: &Pr) {
        let on_branch = crate::git::current_branch(dir).as_ref() == Some(&pr.branch);
        let green_for = self.run_pull(thread, |run| {
            if !ready(pr) {
                run.green = None;
                return Duration::ZERO;
            }
            if run.green.as_ref().is_none_or(|(head, _)| *head != pr.head) {
                run.green = Some((pr.head.clone(), Instant::now()));
            }
            run.green.as_ref().map_or(Duration::ZERO, |(_, at)| at.elapsed())
        });
        let step = {
            let st = self.lock();
            let Some(t) = st.thread(thread).filter(|t| t.harness.pull.number == pr.number) else { return };
            let fits = st.threads.iter().filter(|t| t.busy()).count() < st.settings.max_procs && st.settings.prefs(t.provider).enabled;
            let fixes = PullWatch { fix: t.harness.pull.fix && fits && !t.archived && may_fix_alone(t, pr), ..t.harness.pull.clone() };
            next(pr, &fixes, &Seen { idle: free(&st, t), on_branch, green_for })
        };
        match step {
            Next::Wait => {}
            Next::Fix => self.fix(thread, dir, pr, true, true),
            Next::GiveUp => {
                let check = pr.failed().next().map_or("The review still asks for changes.".into(), |c| format!("The {} check still fails.", c.name));
                let mut tries = 0;
                self.set_pull_watch(thread, pr.number, |w| (w.stopped, tries) = (true, w.tries));
                self.notice(thread, format!("Automatic fixing stopped after {tries} {}. {check}", if tries == 1 { "try" } else { "tries" }));
            }
            Next::Merge => self.merge_ready(thread, dir, pr),
            Next::Settle => self.settle_pull(thread, pr.number),
            Next::Off(why) => {
                self.set_pull_watch(thread, pr.number, |w| (w.fix, w.merge) = (false, false));
                if !why.is_empty() {
                    self.notice(thread, why);
                }
            }
        }
    }

    fn merge_ready(self: &Arc<Self>, thread: &str, dir: &str, pr: &Pr) {
        // The person may have turned it off while GitHub was being asked.
        if !self.lock().thread(thread).is_some_and(|t| t.harness.pull.merge && t.harness.pull.number == pr.number) {
            return;
        }
        self.run_pull(thread, |run| run.merging = true);
        let merged = crate::git::merge_pr(dir, pr.number, &pr.head);
        let now = if merged.is_err() { crate::git::pr_status(dir, Some(pr.number)) } else { Ok(None) };
        self.run_pull(thread, |run| run.merging = false);
        match (merged, now) {
            (Ok(()), _) => self.settle_pull(thread, pr.number),
            (Err(_), Ok(Some(now))) if now.state == "MERGED" => self.settle_pull(thread, pr.number),
            (Err(_), Ok(Some(now))) if now.head != pr.head => {}
            (Err(why), _) => {
                self.set_pull_watch(thread, pr.number, |w| w.merge = false);
                self.notice(thread, format!("Could not merge #{}, so merging when ready was turned off: {}", pr.number, truncate(&why, 300)));
            }
        }
    }

    fn settle_pull(self: &Arc<Self>, thread: &str, number: u64) {
        self.set_pull_watch(thread, number, |w| (w.fix, w.merge) = (false, false));
        self.set_archived(thread, true);
        self.settled_pulls.lock().unwrap().push((thread.to_string(), number));
        (self.repaint)();
    }

    /// Ask the thread's agent to fix what is broken on `pr`; `logs` off sends it without the failed checks' logs.
    pub fn fix_pull(self: &Arc<Self>, thread: &str, dir: &str, pr: &Pr, logs: bool) {
        let (core, thread, dir, pr) = (self.clone(), thread.to_string(), dir.to_string(), pr.clone());
        std::thread::spawn(move || core.fix(&thread, &dir, &pr, logs, false));
    }

    fn fix(self: &Arc<Self>, thread: &str, dir: &str, pr: &Pr, logs: bool, auto: bool) {
        if self.run_pull(thread, |run| std::mem::replace(&mut run.preparing, true)) {
            return;
        }
        let read = if logs { crate::github::failed_logs(dir, pr) } else { Ok(crate::github::no_logs(pr)) };
        let start = match &read {
            Ok(logs) => self.begin_fix(thread, pr, crate::github::fix_request(pr, logs, auto), auto),
            Err(_) => None,
        };
        self.run_pull(thread, |run| (run.preparing, run.no_log) = (false, read.err()));
        if let Some(start) = start {
            self.launch_turn(thread, start);
        }
    }

    /// Claim the try and start its turn in one saved step, so neither a restart nor a message sent meanwhile can repeat it.
    fn begin_fix(&self, thread: &str, pr: &Pr, request: String, auto: bool) -> Option<TurnStart> {
        self.ensure_loaded(thread);
        let claimed = self.update(|st| {
            let t = st.thread(thread)?;
            if !free(st, t) || !may_watch(t) || auto && (t.archived || !t.harness.pull.fix || t.harness.pull.stopped) || !st.settings.prefs(t.provider).enabled {
                return None;
            }
            let t = st.thread_mut(thread)?;
            let before = t.harness.pull.clone();
            let mut watch = before.of(pr.number);
            watch.tries += u8::from(auto);
            watch.tried_head = pr.head.clone();
            watch.tried_comments = pr.open_comments(auto).iter().map(|c| c.id).collect();
            t.harness.pull = watch;
            self.store.save_meta(st);
            Some(())
        });
        claimed?;
        if !self.store.state_saved() {
            self.notice(thread, "Could not save, so the fix was not sent.");
            return None;
        }
        self.update(|st| {
            let idle = st.thread(thread).is_some_and(|t| free(st, t));
            let t = st.thread_mut(thread).filter(|_| idle)?;
            (t.harness.pokes, t.archived) = (0, false);
            self.cancel_measure(t);
            t.harness.pull.fixing = Some(Fixing { turn: t.turn + 1, base: pr.base.clone() });
            let start = self.start_request(t, request, vec![]);
            self.save_thread(t);
            self.store.save_meta(st);
            Some(start)
        })
    }
}

/// Nobody is working or about to: a message now starts a turn of its own.
fn free(st: &State, t: &Thread) -> bool {
    !st.working(&t.id) && t.queue.is_empty() && t.resume_at.is_none() && !t.worktree_pending && !t.harness.measuring
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TestDir, thread};
    use super::*;
    use crate::git::Check;
    use crate::github::Comment;

    fn pr(state: CheckState) -> Pr {
        Pr {
            number: 42,
            url: "https://github.com/orbit/web/pull/42".into(),
            state: "OPEN".into(),
            head: "aaa".into(),
            base: "main".into(),
            branch: "fix".into(),
            clear: true,
            checks: vec![Check { name: "test".into(), state, link: String::new() }],
            ..Default::default()
        }
    }

    const NOW: Seen = Seen { idle: true, on_branch: true, green_for: STEADY };

    #[test]
    fn automatic_fixing_asks_once_per_commit_and_stops_at_its_cap() {
        let failed = pr(CheckState::Failed);
        let on = PullWatch { number: 42, fix: true, cap: 1, ..Default::default() };
        assert_eq!(next(&failed, &on, &NOW), Next::Fix);
        assert_eq!(next(&failed, &PullWatch { fix: false, ..on.clone() }, &NOW), Next::Wait);
        assert_eq!(next(&Pr { fork: true, ..failed.clone() }, &on, &NOW), Next::Wait);
        assert_eq!(next(&failed, &on, &Seen { idle: false, ..NOW }), Next::Wait);
        assert_eq!(next(&failed, &on, &Seen { on_branch: false, ..NOW }), Next::Wait);
        let tried = PullWatch { tries: 1, tried_head: "aaa".into(), ..on.clone() };
        assert_eq!(next(&failed, &tried, &NOW), Next::Wait, "the same commit is not tried twice");
        let newer = Pr { head: "bbb".into(), ..failed.clone() };
        assert_eq!(next(&newer, &tried, &NOW), Next::GiveUp);
        assert_eq!(next(&newer, &PullWatch { stopped: true, ..tried.clone() }, &NOW), Next::Wait);
        let mut half = newer.clone();
        half.checks.push(Check { name: "e2e".into(), state: CheckState::Pending, link: String::new() });
        assert_eq!(next(&half, &on, &NOW), Next::Wait, "checks are still running");
    }

    #[test]
    fn a_review_starts_a_fix_only_when_someone_with_write_access_asks_for_changes() {
        let on = PullWatch { number: 42, fix: true, ..Default::default() };
        let comment = |id, trusted| Comment { id, path: "a".into(), line: None, answered: false, said: vec![("x".into(), trusted, "do".into())] };
        let mut asked = Pr { comments: vec![comment(1, false)], ..pr(CheckState::Passed) };
        assert_eq!(next(&asked, &on, &NOW), Next::Wait);
        asked.changes_requested = true;
        assert_eq!(next(&asked, &on, &NOW), Next::Wait, "a stranger's comment is not enough");
        asked.comments.push(comment(2, true));
        assert_eq!(next(&asked, &on, &NOW), Next::Fix);
        assert_eq!(next(&Pr { head: "bbb".into(), ..asked }, &PullWatch { tried_comments: vec![2], ..on }, &NOW), Next::Wait);
    }

    #[test]
    fn merging_waits_for_green_checks_on_the_newest_commit() {
        let on = PullWatch { number: 42, merge: true, merge_head: "old".into(), ..Default::default() };
        let green = pr(CheckState::Passed);
        assert_eq!(next(&green, &on, &NOW), Next::Merge, "a new commit keeps it on");
        assert_eq!(next(&green, &on, &Seen { green_for: Duration::ZERO, ..NOW }), Next::Wait);
        assert_eq!(next(&green, &on, &Seen { idle: false, ..NOW }), Next::Wait);
        for not_yet in [pr(CheckState::Pending), pr(CheckState::Failed), Pr { conflicting: true, ..green.clone() }, Pr { draft: true, ..green.clone() }, Pr { clear: false, ..green.clone() }, Pr { changes_requested: true, ..green.clone() }, Pr { checks: vec![], ..green.clone() }] {
            assert_eq!(next(&not_yet, &on, &NOW), Next::Wait);
        }
        assert!(matches!(next(&Pr { fork: true, ..green.clone() }, &on, &NOW), Next::Off(_)));
        assert_eq!(next(&green, &PullWatch { merge: false, ..on.clone() }, &NOW), Next::Wait);
        assert_eq!(next(&Pr { state: "MERGED".into(), ..green.clone() }, &on, &NOW), Next::Settle);
        assert!(matches!(next(&Pr { state: "CLOSED".into(), ..green }, &on, &NOW), Next::Off(why) if !why.is_empty()));
    }

    #[test]
    fn a_fix_is_saved_before_it_is_sent_and_guards_its_turn_until_the_person_writes() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.set_pull_watch(&id, 42, |w| w.fix = true);
        let failed = pr(CheckState::Failed);
        let request = crate::github::fix_request(&failed, &crate::github::no_logs(&failed), true);
        let (_, turn, prompt, _) = core.begin_fix(&id, &failed, request.clone(), true).unwrap();
        assert!(prompt.contains(crate::github::FIX_RULES));
        assert!(core.begin_fix(&id, &failed, request, true).is_none(), "the thread is busy");
        let watch = |core: &Core| core.lock().thread(&id).unwrap().harness.pull.clone();
        assert_eq!((watch(&core).tries, watch(&core).tried_head.as_str(), watch(&core).fixing.unwrap().turn), (1, "aaa", turn));
        assert!(!core.lock().thread(&id).unwrap().items.iter().any(|i| i.text.contains(crate::github::FIX_RULES)));
        core.finish_turn(&id, turn, TurnEnd::Completed(None));
        assert!(watch(&core).fixing.is_some());
        core.prepare_send(&id, "thanks", vec![]).unwrap();
        assert!(watch(&core).fixing.is_none());
        core.set_pull_watch(&id, 43, |_| {});
        assert!(!watch(&core).fix, "another pull request starts with everything off");
    }

    #[test]
    fn walled_threads_are_never_watched() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.walled = true);
        core.set_pull_watch(&id, 42, |w| (w.fix, w.merge) = (true, true));
        assert!(!core.lock().thread(&id).unwrap().harness.pull.merge);
        assert!(core.begin_fix(&id, &pr(CheckState::Failed), "fix".into(), false).is_none());
    }
}

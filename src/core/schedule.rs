use super::*;
use std::collections::HashSet;
use crate::state::{Cadence, RunPhase, Schedule, ScheduledRun};

const HORIZON: i64 = 8 * 86_400;
const ASLEEP: i64 = 60;
const TICK: Duration = Duration::from_secs(5);
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const MOST_FAILURES: u8 = 3;

const SKIPPED: &str = "Skipped a run: the previous one was still going.";
const UNSAVED: &str = "Skipped a run: leo could not save, so nothing was sent.";
const TOO_LATE: &str = "Its time has passed. Edit it and pick a new time to run it.";
const GAVE_UP: &str = "Paused after 3 runs in a row that did not finish. Turn it on again to retry.";

pub fn start(core: &Arc<Core>) {
    let weak = Arc::downgrade(core);
    core.resume_checks();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(TICK);
            let Some(core) = weak.upgrade() else { return };
            core.tend_runs(TICK.as_secs());
            core.send_due(unix_now());
            core.run_schedules(unix_now());
        }
    });
}

fn local_day(at: i64) -> (i32, i32) {
    let tm = local_tm(at);
    (tm.tm_year, tm.tm_yday)
}

pub(crate) fn upcoming(cadence: Cadence, now: i64, last: Option<i64>) -> Option<i64> {
    let sane = last.filter(|l| l - now <= HORIZON);
    match cadence {
        Cadence::Once { at } => (last != Some(at)).then_some(at),
        Cadence::Hours(hours) => {
            let step = i64::from(hours.max(1)) * 3600;
            Some(match sane {
                Some(last) if last <= now => last + ((now - last) / step + 1) * step,
                Some(last) => last + step,
                None => now + step,
            })
        }
        Cadence::At { days, hour, min } => {
            let floor = sane.map_or(now, |l| l.max(now));
            let fired = sane.map(local_day);
            (0..=15).find_map(|ahead| {
                let mut tm = local_tm(floor);
                tm.tm_mday += ahead;
                (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (hour.into(), min.into(), 0, -1);
                let at = unsafe { libc::mktime(&mut tm) } as i64;
                (at > floor && days & (1 << tm.tm_wday) != 0 && fired.is_none_or(|f| local_day(at) > f)).then_some(at)
            })
        }
    }
}

fn realign(s: &mut Schedule, now: i64) -> bool {
    match (s.cadence, s.next_at) {
        (Cadence::Once { .. }, _) => return false,
        (Cadence::Hours(hours), Some(at)) if at - now <= i64::from(hours.max(1)) * 3600 => return false,
        (Cadence::At { .. }, Some(at)) if at <= now => return false,
        _ => {}
    }
    let next = upcoming(s.cadence, now, s.last_slot);
    std::mem::replace(&mut s.next_at, next) != next
}

fn unqueue_prompt(st: &mut State, s: &Schedule) {
    for id in [&s.target, &s.last_thread_id].into_iter().flatten() {
        let retrying = |t: &Thread| t.resume_text.as_deref() == Some(s.prompt.as_str());
        let Some(t) = st.thread_mut_if(id, |t| queued_at(t, &s.prompt).is_some() || retrying(t)) else { continue };
        while let Some(at) = queued_at(t, &s.prompt) {
            t.queue_take(at);
        }
        if retrying(t) {
            (t.resume_at, t.resume_text) = (None, None);
        }
    }
}

fn queued_at(t: &Thread, prompt: &str) -> Option<usize> {
    (0..t.queue.len()).find(|&at| t.queued_is(at, prompt, &[]))
}

fn retargets(t: &Thread, s: &Schedule) -> bool {
    t.provider == s.provider && !(t.auto && s.model == AUTO) && (t.model != s.model || t.effort != s.effort || crate::options::ultracode(&t.options))
}

fn await_run(t: &mut Thread, s: &Schedule) {
    if !t.harness.runs.iter().any(|r| r.schedule == s.id && r.phase == RunPhase::Waiting) {
        t.harness.runs.push(ScheduledRun { schedule: s.id.clone(), prompt: s.prompt.clone(), ran: 0, phase: RunPhase::Waiting });
    }
}

impl Core {
    pub(crate) fn run_schedules(self: &Arc<Self>, now: i64) {
        for (id, slot) in self.claim_saved(now) {
            let core = self.clone();
            let run = move || {
                if let Some((thread, start)) = core.fire(&id, slot, now) {
                    core.launch_turn(&thread, start);
                }
            };
            if slot.is_some() {
                std::thread::spawn(run);
            } else {
                run();
            }
        }
    }

    fn claim_saved(&self, now: i64) -> Vec<(String, Option<i64>)> {
        if self.closing.load(Ordering::Acquire) {
            return vec![];
        }
        let claimed = self.claim_due(now);
        if claimed.is_empty() {
            return vec![];
        }
        if !self.store.state_saved() {
            self.update(|st| {
                for s in st.schedules.iter_mut().filter(|s| claimed.iter().any(|c| c.0 == s.id)) {
                    (s.note, s.missed_at, s.checking) = (UNSAVED.into(), None, None);
                }
            });
            return vec![];
        }
        claimed
    }

    fn fire(self: &Arc<Self>, id: &str, slot: Option<i64>, now: i64) -> Option<(String, TurnStart)> {
        let (s, folder, _) = self.ready(id).filter(|(s, ..)| s.checking == slot)?;
        let refresh = {
            let st = self.lock();
            st.settings.copilot.enabled && (s.provider == Provider::Copilot || s.model == AUTO || s.target.as_deref().and_then(|id|st.thread(id)).is_some_and(|t|t.auto || t.provider == Provider::Copilot))
                && !st.copilot.as_ref().is_some_and(|q| q.fresh(now))
        };
        if refresh && !cfg!(test) {
            crate::copilot::read_usage(self);
        }
        if !self.plan_left(&s) {
            return None;
        }
        if let Some(command) = &s.only_if
            && !(self.check_passes(&s, command, &folder) && self.plan_left(&s))
        {
            return None;
        }
        self.dispatch(id, now)
    }

    fn plan_left(&self, s: &Schedule) -> bool {
        let held = {
            let st = self.lock();
            let target = s.target.as_ref().and_then(|t| st.thread(t));
            let provider = target.map_or(s.provider, |t| t.provider);
            let moves = target.map_or(s.model == AUTO, |t| if retargets(t, s) && !t.busy() && t.resume_at.is_none() { s.model == AUTO } else { t.auto });
            if moves && !st.settings.auto_providers().into_iter().any(|p| if p == Provider::Copilot { crate::copilot::available(&st) } else { running_out(&st, p).is_none() }) {
                Some("Skipped a run: Auto has no eligible provider with more than 5% left.".into())
            } else if !moves && provider == Provider::Copilot {
                crate::copilot::refusal(&st).map(|why| format!("Skipped a run: {why}"))
            } else {
                running_out(&st, provider)
                    .filter(|_| !moves && !matches!(s.cadence, Cadence::Once { .. }))
                    .map(|(left, _)| {
                        let (figure, _) = crate::state::limit_figure(left, st.settings.limits_used);
                        let name = provider.short_label();
                        if st.settings.limits_used { format!("Skipped a run: {name} has used {figure:.0}% of its plan.") } else { format!("Skipped a run: {name} has {figure:.0}% of its plan left.") }
                    })
            }
        };
        let Some(why) = held else { return true };
        self.update(|st| {
            let Some(found) = st.schedules.iter_mut().find(|x| x.id == s.id) else { return };
            (found.note, found.missed_at, found.checking) = (why, None, None);
            self.store.save_meta(st);
        });
        false
    }

    pub(crate) fn tend_runs(self: &Arc<Self>, elapsed: u64) {
        let (mut over, mut done) = (vec![], false);
        let checking: HashSet<String> = self.checking.lock().unwrap().keys().cloned().collect();
        {
            let mut st = self.lock();
            let watched: Vec<_> = st
                .threads
                .iter()
                .filter(|t| !t.harness.runs.is_empty())
                .map(|t| {
                    let running = |id: &String| st.thread(id).is_some_and(|c| c.status == Status::Running);
                    let going = t.status == Status::Running || st.descendants(&t.id).iter().any(running);
                    let helping = st.descendants(&t.id).iter().any(|id| st.thread(id).is_some_and(Thread::busy));
                    let h = &t.harness;
                    let owed = st.settings.auto_continue && h.pokes < MAX_POKES && !t.archived && !(h.awaiting.is_empty() && h.jobs.is_empty());
                    let settled = !t.busy() && !helping && !owed && t.resume_at.is_none() && !h.measuring && h.checking.is_none() && !checking.contains(&t.id);
                    (t.id.clone(), going, settled)
                })
                .collect();
            let mut save = false;
            let State { schedules, threads, .. } = &mut *st;
            for (id, going, settled) in watched {
                let Some(t) = threads.iter_mut().find(|t| t.id == id) else { continue };
                let (turn, failed) = (t.turn, t.did_not_finish());
                let mut runs = std::mem::take(&mut t.harness.runs);
                runs.retain(|r| schedules.iter().any(|s| s.id == r.schedule) && (r.phase != RunPhase::Waiting || queued_at(t, &r.prompt).is_some() || t.resume_text.as_ref() == Some(&r.prompt)));
                for run in &mut runs {
                    if run.phase == RunPhase::Active && settled {
                        run.phase = RunPhase::Ended { failed };
                    } else if run.phase == RunPhase::Active && going {
                        run.ran += elapsed;
                        let most = schedules.iter().find(|s| s.id == run.schedule).and_then(|s| s.max_minutes);
                        save |= most.is_some() && run.ran / 60 != (run.ran - elapsed) / 60;
                        if let Some(most) = most.filter(|&most| run.ran >= u64::from(most) * 60) {
                            over.push((id.clone(), turn, run.schedule.clone(), most));
                        }
                    }
                    done |= matches!(run.phase, RunPhase::Ended { .. });
                }
                t.harness.runs = runs;
            }
            if save {
                self.store.save_meta(&st);
            }
        }
        for (thread, turn, schedule, most) in over {
            if let Some(t) = self.lock().thread_mut_if(&thread, |t| t.turn == turn && t.harness.measuring) {
                self.cancel_measure(t);
                self.save_thread(t);
            }
            if !self.stop_threads(&thread, true, false, &|t| t.turn == turn && t.status != Status::WaitingApproval) {
                continue;
            }
            self.edit(&thread, |t| {
                if t.turn != turn {
                    return;
                }
                t.items.push(Item::new(Kind::Notice, format!("Stopped: this scheduled run passed its {most} minute limit")));
                for run in t.harness.runs.iter_mut().filter(|r| r.schedule == schedule && r.phase == RunPhase::Active) {
                    run.phase = RunPhase::Ended { failed: true };
                }
            });
            done = true;
        }
        if done {
            self.record_runs();
        }
    }

    fn record_runs(&self) {
        self.update(|st| {
            let State { schedules, threads, .. } = st;
            for t in threads {
                t.harness.runs.retain(|run| {
                    let RunPhase::Ended { failed } = run.phase else { return true };
                    if let Some(s) = schedules.iter_mut().find(|s| s.id == run.schedule && s.prompt == run.prompt) {
                        s.failures = if failed { s.failures.saturating_add(1) } else { 0 };
                        if s.failures >= MOST_FAILURES && s.enabled {
                            (s.enabled, s.note, s.missed_at, s.checking) = (false, GAVE_UP.into(), None, None);
                        }
                    }
                    false
                });
            }
            self.store.save_meta(st);
        });
    }

    fn check_passes(&self, s: &Schedule, command: &str, folder: &str) -> bool {
        let mut group = None;
        let ran = if fix_in(&self.lock(), folder) {
            Err(("a pull request fix's changes are in the folder".into(), String::new()))
        } else {
            run_shell(command, folder, &[], true, CHECK_TIMEOUT, |pid| {
                group = Some(pid);
                self.add_pid(pid);
            }, || self.closing.load(Ordering::Acquire))
        };
        if let Some(pid) = group {
            self.remove_pid(pid);
        }
        if self.closing.load(Ordering::Acquire) {
            return false;
        }
        let skipped = ran.err().map(|(why, out)| {
            let said: String = out.trim().lines().last().unwrap_or_default().chars().take(120).collect();
            let said = if said.is_empty() { said } else { format!(": {said}") };
            format!("Skipped a run: the “Only run if” command did not pass ({why}){said}")
        });
        let passed = self.update(|st| {
            let same = |x: &&mut Schedule| x.id == s.id && x.enabled && x.checking.is_some() && x.checking == s.checking && (&x.only_if, &x.project) == (&s.only_if, &s.project);
            let Some(found) = st.schedules.iter_mut().find(same) else { return false };
            found.checking = None;
            let passed = skipped.is_none();
            if let Some(why) = skipped {
                (found.note, found.missed_at) = (why, None);
            }
            self.store.save_meta(st);
            passed
        });
        if passed && !self.store.state_saved() {
            self.update(|st| {
                if let Some(found) = st.schedules.iter_mut().find(|x| x.id == s.id) {
                    (found.note, found.missed_at) = (UNSAVED.into(), None);
                }
            });
            return false;
        }
        passed
    }

    fn resume_checks(&self) {
        self.update(|st| {
            let mut resumed = false;
            for s in &mut st.schedules {
                if let Some(slot) = s.checking.take() {
                    (s.next_at, s.last_slot, resumed) = (Some(slot), None, true);
                }
            }
            if resumed {
                self.store.save_meta(st);
            }
        });
    }

    fn claim_due(&self, now: i64) -> Vec<(String, Option<i64>)> {
        let awake_since = {
            let mut ticked = self.ticked.lock().unwrap_or_else(|e| e.into_inner());
            if now - ticked.1 > ASLEEP {
                ticked.0 = now;
            }
            ticked.1 = now;
            ticked.0
        };
        let mut claimed = vec![];
        let mut changed = false;
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            let busy = |threads: &[Thread], id: &Option<String>| {
                id.as_ref().is_some_and(|id| threads.iter().any(|t| &t.id == id && (t.busy() || t.resume_at.is_some())))
            };
            let mut room = st.settings.max_procs.saturating_sub(st.threads.iter().filter(|t| t.busy()).count());
            let working: Vec<String> = st
                .schedules
                .iter()
                .filter_map(|s| s.last_thread_id.clone())
                .filter(|id| st.working(id) || st.thread(id).is_some_and(|t| t.resume_at.is_some()))
                .collect();
            for s in st.schedules.iter_mut().filter(|s| s.enabled && s.checking.is_none()) {
                changed |= realign(s, now);
                let Some(slot) = s.next_at.filter(|at| *at <= now) else { continue };
                let once = matches!(s.cadence, Cadence::Once { .. });
                let skip = !once && s.target.is_none() && s.last_thread_id.as_ref().is_some_and(|id| working.contains(id));
                if !skip && !busy(&st.threads, &s.target) {
                    if room == 0 {
                        continue;
                    }
                    room -= 1;
                }
                s.last_slot = Some(slot);
                s.next_at = upcoming(s.cadence, now, s.last_slot);
                if slot < awake_since && !skip {
                    s.missed_at = Some(slot);
                }
                s.note = if skip { SKIPPED.into() } else { String::new() };
                changed = true;
                if !skip {
                    s.checking = s.only_if.as_ref().map(|_| slot);
                    claimed.push((s.id.clone(), s.checking));
                }
            }
            if changed {
                self.store.save_meta(st);
            }
        }
        if changed {
            self.changed.notify_all();
            (self.repaint)();
        }
        claimed
    }

    fn ready(&self, id: &str) -> Option<(Schedule, String, Option<String>)> {
        let (s, project, provider, enabled, target) = {
            let st = self.lock();
            let s = st.schedules.iter().find(|s| s.id == id && s.enabled)?.clone();
            let project = st.project(&s.project).map(|p| (p.path.clone(), p.archived));
            let target = s.target.as_ref().and_then(|t| st.thread(t)).map(|t| {
                let usable = t.project == s.project && t.parent.is_none() && !t.is_side_chat() && t.captain.is_none() && !t.walled;
                (t.id.clone(), usable, t.archived, t.provider)
            });
            let provider = target.as_ref().map_or(s.provider, |t| t.3);
            let enabled = st.settings.prefs(provider).enabled;
            (s, project, provider, enabled, target)
        };
        let why = match &project {
            None => Some("The project was removed, so this is paused.".to_string()),
            Some((_, true)) => Some("The project is closed, so this is paused.".to_string()),
            Some((path, _)) if !std::path::Path::new(path).is_dir() => {
                Some("The project folder is missing, so this is paused. Turn it on again once the folder is back.".to_string())
            }
            _ if !enabled => Some(format!("{} is turned off in Settings, so this is paused.", provider.short_label())),
            _ if target.as_ref().is_some_and(|t| t.2) => Some("That thread is archived, so this is paused.".to_string()),
            _ if target.as_ref().is_some_and(|t| !t.1) => Some("That thread can no longer take scheduled runs, so this is paused.".to_string()),
            _ => None,
        };
        if let Some(why) = why {
            self.pause_schedule(id, why);
            return None;
        }
        Some((s, project?.0, target.map(|t| t.0)))
    }

    fn dispatch(self: &Arc<Self>, id: &str, now: i64) -> Option<(String, TurnStart)> {
        let (s, _, target) = self.ready(id)?;
        let effort = s.effort.clone();
        let thread = match target {
            Some(thread) => thread,
            None => {
                let thread = self.new_thread(&s.project, s.provider, &s.model, None);
                self.edit(&thread, |t| {
                    (t.title, t.effort) = (s.name.clone(), effort.clone());
                    (t.worktree_pending, t.worktree_base) = (s.worktree, s.base.clone().filter(|_| s.worktree));
                    if s.target.is_some() {
                        t.items.push(Item::new(Kind::Notice, "The thread this schedule sent to is gone, so this run started a new one"));
                    }
                });
                thread
            }
        };
        self.ensure_loaded(&thread);
        let queued = self.update(|st| {
            let Some(t) = st.thread_mut_if(&thread, |t| t.busy() || t.resume_at.is_some()) else { return false };
            if queued_at(t, &s.prompt).is_none() && t.resume_text.as_deref() != Some(s.prompt.as_str()) {
                t.queue_insert(t.queue.len(), s.prompt.clone(), vec![]);
            }
            if queued_at(t, &s.prompt).is_some() {
                await_run(t, &s);
            }
            true
        });
        if !queued {
            self.update(|st| unqueue_prompt(st, &Schedule { target: Some(thread.clone()), ..s.clone() }));
            let now = self.lock().thread(&thread).filter(|t| !t.auto && crate::options::ultracode(&t.options)).map(|t| (t.provider, t.model.clone(), t.effort.clone()));
            if self.lock().thread(&thread).is_some_and(|t| retargets(t, &s)) {
                self.set_plain_model(&thread, s.provider, &s.model, s.effort.as_deref());
            } else if let Some((provider, model, effort)) = now {
                self.set_plain_model(&thread, provider, &model, effort.as_deref());
            }
        }
        self.update(|st| {
            if let Some(found) = st.schedules.iter_mut().find(|x| x.id == id) {
                found.last_run_at = Some(now);
                found.last_thread_id = Some(thread.clone());
                if found.target.is_some() {
                    found.target = Some(thread.clone());
                }
                found.note.clear();
            }
            self.store.save_meta(st);
        });
        if queued {
            return None;
        }
        let start = self.prepare_send(&thread, &s.prompt, vec![]);
        self.update(|st| {
            let Some(t) = st.thread_mut(&thread) else { return };
            if start.is_some() {
                t.harness.runs.push(ScheduledRun { schedule: s.id.clone(), prompt: s.prompt.clone(), ran: 0, phase: RunPhase::Active });
            } else if queued_at(t, &s.prompt).is_some() {
                await_run(t, &s);
            }
            self.store.save_meta(st);
        });
        Some((thread, start?))
    }

    pub fn run_schedule(self: &Arc<Self>, id: &str) {
        if self.ready(id).is_none() {
            return;
        }
        let free = self.update(|st| {
            let Some(s) = st.schedules.iter_mut().find(|s| s.id == id && s.enabled && !s.spent()) else { return false };
            if let Cadence::Once { at } = s.cadence {
                (s.last_slot, s.next_at) = (Some(at), None);
            }
            s.checking = None;
            self.store.save_meta(st);
            true
        });
        if !free {
            return;
        }
        if let Some((thread, start)) = self.dispatch(id, unix_now()) {
            self.launch_turn(&thread, start);
        }
    }

    fn pause_schedule(&self, id: &str, why: String) {
        self.update(|st| {
            if let Some(s) = st.schedules.iter_mut().find(|s| s.id == id) {
                (s.enabled, s.note, s.missed_at, s.checking) = (false, why, None, None);
                self.store.save_meta(st);
            }
        });
    }

    pub fn save_schedule(&self, mut s: Schedule) {
        self.put_schedule(&mut s, unix_now());
    }

    fn put_schedule(&self, s: &mut Schedule, now: i64) {
        s.prompt = s.prompt.trim().to_string();
        s.name = s.name.trim().to_string();
        s.only_if = s.only_if.take().map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
        s.checking = None;
        self.update(|st| {
            let old = st.schedules.iter().position(|x| x.id == s.id);
            s.note.clear();
            if let Some(at) = old {
                let old = st.schedules[at].clone();
                if old.prompt != s.prompt || old.target != s.target || old.project != s.project {
                    unqueue_prompt(st, &old);
                }
                let spent = old.spent();
                (s.last_run_at, s.last_thread_id, s.missed_at) =
                    if old.project == s.project { (old.last_run_at, old.last_thread_id, old.missed_at) } else { (None, None, None) };
                let interrupted = old.checking.is_some() && matches!(old.cadence, Cadence::Once { .. });
                s.last_slot = old.last_slot.filter(|_| old.cadence == s.cadence && !interrupted);
                let over = matches!(old.cadence, Cadence::Once { at } if at <= now || spent);
                s.enabled = old.enabled || over && old.cadence != s.cadence;
                if !s.enabled || old.cadence == s.cadence && spent {
                    s.note = old.note;
                }
            }
            s.next_at = upcoming(s.cadence, now, s.last_slot);
            s.failures = 0;
            match old {
                Some(at) => st.schedules[at] = s.clone(),
                None => st.schedules.push(s.clone()),
            }
            self.store.save_meta(st);
        });
    }

    pub fn set_schedule_enabled(&self, id: &str, on: bool) {
        self.enable_schedule(id, on, unix_now());
    }

    fn enable_schedule(&self, id: &str, on: bool, now: i64) {
        self.update(|st| {
            let Some(s) = st.schedules.iter_mut().find(|s| s.id == id) else { return };
            if on && matches!(s.cadence, Cadence::Once { at } if at <= now || s.spent()) {
                s.note = TOO_LATE.into();
                self.store.save_meta(st);
                return;
            }
            if s.checking.take().is_some() && matches!(s.cadence, Cadence::Once { .. }) {
                s.last_slot = None;
            }
            s.enabled = on;
            if on {
                s.failures = 0;
                s.note.clear();
                s.next_at = upcoming(s.cadence, now, s.last_slot);
            } else {
                let s = s.clone();
                unqueue_prompt(st, &s);
            }
            self.store.save_meta(st);
        });
    }

    pub fn delete_schedule(&self, id: &str) {
        self.update(|st| {
            let Some(at) = st.schedules.iter().position(|s| s.id == id) else { return };
            let s = st.schedules.remove(at);
            unqueue_prompt(st, &s);
            self.store.save_meta(st);
        });
    }

    pub fn dismiss_missed(&self, id: &str) {
        self.update(|st| {
            if let Some(s) = st.schedules.iter_mut().find(|s| s.id == id) {
                s.missed_at = None;
                self.store.save_meta(st);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;
    use crate::state::{WEEK, WEEKDAYS};

    fn local(year: i32, month: i32, day: i32, hour: i32, min: i32) -> i64 {
        let mut tm = local_tm(0);
        (tm.tm_year, tm.tm_mon, tm.tm_mday) = (year - 1900, month - 1, day);
        (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (hour, min, 0, -1);
        unsafe { libc::mktime(&mut tm) as i64 }
    }

    fn at(days: u8, hour: u8, min: u8) -> Cadence {
        Cadence::At { days, hour, min }
    }

    fn setup(dir: &Arc<TestDir>) -> (Arc<Core>, String) {
        let core = dir.core();
        core.update(|st| {
            st.settings.claude.path = "/usr/bin/false".into();
            st.settings.codex.path = "/usr/bin/false".into();
        });
        let project = core.open_project(&dir.0.to_string_lossy());
        (core, project)
    }

    fn schedule(project: &str, cadence: Cadence, target: Option<&str>) -> Schedule {
        Schedule {
            id: "s".into(),
            name: "Check".into(),
            project: project.into(),
            prompt: "look around".into(),
            enabled: true,
            cadence,
            provider: Provider::Claude,
            model: "claude-sonnet-5-6".into(),
            effort: Some("low".into()),
            target: target.map(str::to_string),
            next_at: None,
            last_slot: None,
            last_run_at: None,
            last_thread_id: None,
            missed_at: None,
            note: String::new(),
            worktree: false,
            base: None,
            only_if: None,
            checking: None,
            max_minutes: None,
            failures: 0,
        }
    }

    impl Core {
        fn fire_due(self: &Arc<Self>, now: i64) -> Vec<(String, TurnStart)> {
            self.claim_saved(now).iter().filter_map(|(id, slot)| self.fire(id, *slot, now)).collect()
        }
    }

    fn create(core: &Core, mut s: Schedule, now: i64) -> i64 {
        core.put_schedule(&mut s, now);
        s.next_at.unwrap()
    }

    fn get(core: &Core) -> Schedule {
        core.lock().schedules[0].clone()
    }

    fn sent(core: &Core) -> usize {
        core.lock().threads.iter().flat_map(|t| &t.items).filter(|i| i.kind == Kind::User && i.text == "look around").count()
    }

    fn end_turns(core: &Core) {
        core.update(|st| st.threads.iter_mut().for_each(|t| t.status = Status::Idle));
    }

    fn settle(core: &Arc<Core>, id: &str, status: Status) {
        core.edit(id, |t| t.status = status);
        core.tend_runs(0);
    }

    #[test]
    fn the_next_run_follows_the_local_clock() {
        let friday = local(2026, 1, 2, 10, 0);
        assert_eq!(upcoming(at(WEEK, 9, 0), friday, None), Some(local(2026, 1, 3, 9, 0)));
        assert_eq!(upcoming(at(WEEK, 11, 0), friday, None), Some(local(2026, 1, 2, 11, 0)));
        assert_eq!(upcoming(at(WEEKDAYS, 9, 0), friday, None), Some(local(2026, 1, 5, 9, 0)));
        assert_eq!(upcoming(at(1 << 3, 9, 0), friday, None), Some(local(2026, 1, 7, 9, 0)));
        assert_eq!(upcoming(at(0, 9, 0), friday, None), None);
        assert_eq!(upcoming(Cadence::Hours(6), friday, None), Some(friday + 6 * 3600));
        assert_eq!(upcoming(Cadence::Hours(6), friday, Some(friday - 14 * 3600)), Some(friday + 4 * 3600));
        assert_eq!(upcoming(Cadence::Hours(0), friday, None), Some(friday + 3600));
        let ran = local(2026, 1, 2, 9, 0);
        assert_eq!(upcoming(at(WEEK, 9, 0), ran - 3600, Some(ran)), Some(local(2026, 1, 3, 9, 0)));
        assert_eq!(upcoming(at(WEEK, 9, 0), friday, Some(local(2030, 1, 1, 9, 0))), Some(local(2026, 1, 3, 9, 0)));
    }

    #[test]
    #[ignore]
    fn every_day_of_a_year_has_exactly_one_slot() {
        for (hour, min) in [(1, 30), (2, 30), (9, 0)] {
            let mut last = local(2026, 1, 1, hour, min);
            for _ in 0..400 {
                let next = upcoming(at(WEEK, hour as u8, min as u8), last, Some(last)).unwrap();
                let gap = next - last;
                assert!((22 * 3600..=26 * 3600).contains(&gap), "{hour}:{min} {last} {next}");
                assert!(local_day(next) > local_day(last));
                last = next;
            }
        }
    }

    #[test]
    fn daylight_saving_neither_skips_nor_repeats_a_day() {
        for zone in ["America/New_York", "Australia/Lord_Howe"] {
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "core::schedule::tests::every_day_of_a_year_has_exactly_one_slot"])
                .env("TZ", zone)
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && report.contains("1 passed"), "{zone}: {report}");
        }
    }

    #[test]
    fn a_slot_fires_once_even_across_a_restart_and_clock_changes() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let start = local(2026, 3, 2, 8, 0);
        let slot = create(&core, schedule(&project, at(WEEK, 9, 0), None), start);
        assert!(core.fire_due(slot - 1).is_empty());
        assert_eq!(core.fire_due(slot).len(), 1);
        end_turns(&core);
        for now in [slot, slot + 5, slot - 3600, slot, slot - 86_400, slot + 1] {
            assert!(core.fire_due(now).is_empty(), "{now}");
        }
        assert_eq!(sent(&core), 1);
        let next = get(&core).next_at.unwrap();
        assert_eq!(next, local(2026, 3, 3, 9, 0));
        core.shutdown();
        drop(core);
        let core = dir.core();
        assert_eq!(get(&core).next_at, Some(next));
        assert!(core.fire_due(slot + 10).is_empty());
        assert_eq!(core.lock().threads.len(), 1);
    }

    #[test]
    fn missed_runs_fire_once_and_a_wrong_clock_does_not_strand_the_schedule() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let start = local(2026, 3, 2, 8, 0);
        let slot = create(&core, schedule(&project, at(WEEK, 9, 0), None), start);
        let late = slot + 5 * 86_400 + 600;
        assert_eq!(core.fire_due(late).len(), 1);
        end_turns(&core);
        assert!(core.fire_due(late + 5).is_empty());
        assert_eq!(get(&core).missed_at, Some(slot));
        assert_eq!(get(&core).next_at, Some(local(2026, 3, 8, 9, 0)));
        core.dismiss_missed("s");
        let wrong = local(2030, 1, 1, 12, 0);
        assert_eq!(core.fire_due(wrong).len(), 1);
        end_turns(&core);
        assert!(core.fire_due(late + 10).is_empty());
        assert_eq!(get(&core).next_at, Some(local(2026, 3, 9, 9, 0)), "the 8th already ran under the wrong clock");
    }

    #[test]
    fn three_runs_in_a_row_that_did_not_finish_pause_the_schedule() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        let run = |at: i64, status: Status| {
            assert_eq!(core.fire_due(slot + at * 3600).len(), 1);
            settle(&core, &get(&core).last_thread_id.unwrap(), status);
        };
        run(0, Status::Failed);
        run(1, Status::Failed);
        run(2, Status::Idle);
        assert_eq!(get(&core).failures, 0, "one that finished starts the count again");
        run(3, Status::Failed);
        run(4, Status::Cancelled);
        run(5, Status::Failed);
        assert_eq!((get(&core).enabled, get(&core).note.as_str()), (false, GAVE_UP));
        core.enable_schedule("s", true, slot + 6 * 3600);
        core.tend_runs(0);
        assert_eq!(get(&core).failures, 0);
        assert_eq!(core.fire_due(slot + 8 * 3600).len(), 1);
    }

    #[test]
    fn what_the_person_does_in_the_thread_later_is_not_the_run() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        assert_eq!(core.fire_due(slot).len(), 1);
        let id = get(&core).last_thread_id.unwrap();
        core.edit(&id, |t| t.status = Status::Idle);
        assert!(core.prepare_send(&id, "something of mine", vec![]).is_some());
        settle(&core, &id, Status::Failed);
        assert_eq!(get(&core).failures, 0);
        assert!(core.lock().thread(&id).unwrap().harness.runs.is_empty());
    }

    #[test]
    fn a_queued_run_is_timed_and_counted_once_it_starts() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let id = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        core.edit(&id, |t| t.status = Status::Running);
        let slot = create(&core, Schedule { max_minutes: Some(30), ..schedule(&project, Cadence::Hours(1), Some(&id)) }, 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        core.tend_runs(3600);
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Running, "the turn before it is not timed");
        core.edit(&id, |t| {
            t.status = Status::Idle;
            let (text, _) = t.queue_take(0);
            t.take_over_runs(&text, &[]);
            t.status = Status::Running;
            t.turn += 1;
        });
        core.tend_runs(29 * 60);
        core.edit(&id, |t| t.turn += 1);
        core.tend_runs(60);
        assert_ne!(core.lock().thread(&id).unwrap().status, Status::Running, "the limit outlives a new turn of the same run");
        assert_eq!(get(&core).failures, 1);
    }

    #[test]
    fn copilot_schedule_skips_unknown_allowance() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        core.update(|st| st.settings.copilot.enabled = true);
        let mut run = schedule(&project, Cadence::Hours(1), None);
        run.provider = Provider::Copilot;
        run.model = "copilot:auto".into();
        let slot = create(&core, run, 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        assert!(get(&core).note.contains("not known yet"));
    }

    #[test]
    fn an_auto_run_goes_ahead_on_a_spent_copilot_only_with_unattended_use_on() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        core.update(|st| {
            st.settings.claude.enabled = false;
            st.settings.codex.enabled = false;
            st.settings.agy.enabled = false;
            st.settings.copilot.enabled = true;
            st.copilot = Some(crate::copilot::tests::spent_but_paid());
        });
        let auto = Schedule { provider: Provider::Copilot, model: AUTO.into(), ..schedule(&project, Cadence::Hours(1), None) };
        assert!(!core.plan_left(&auto));
        core.update(|st| st.settings.copilot_unattended = Some("me@github.com".into()));
        assert!(core.plan_left(&auto));
        core.update(|st| st.settings.claude.enabled = true);
        assert_eq!(super::super::auto_start(&core.lock()).unwrap().0, Provider::Claude);
    }

    #[test]
    fn a_repeating_run_is_skipped_while_the_plan_is_nearly_used_up() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        core.update(|st| st.claude_limits = vec![("five_hour".into(), 97.0, Some(i64::MAX))]);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        assert_eq!(get(&core).note, "Skipped a run: Claude has 3% of its plan left.");
        assert!(get(&core).enabled);
    }

    #[test]
    fn a_skipped_run_does_not_leave_the_schedule_stuck() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        core.update(|st| st.claude_limits = vec![("24h".into(), 97.0, Some(i64::MAX))]);
        let only_if = Some("true".to_string());
        let slot = create(&core, Schedule { only_if, ..schedule(&project, Cadence::Hours(1), None) }, 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        assert_eq!((get(&core).checking, get(&core).note.as_str()), (None, "Skipped a run: Claude has 3% of its plan left."));
        core.update(|st| st.claude_limits.clear());
        assert!(!core.claim_saved(slot + 3600).is_empty());
    }

    #[test]
    fn a_new_effort_takes_an_auto_thread_off_auto_so_the_plan_is_checked() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let id = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        core.edit(&id, |t| (t.auto, t.effort) = (true, Some("high".into())));
        core.update(|st| st.claude_limits = vec![("five_hour".into(), 97.0, Some(i64::MAX))]);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), Some(&id)), 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        assert!(get(&core).note.starts_with("Skipped a run"));
    }

    #[test]
    fn a_run_of_the_old_prompt_does_not_count_against_the_edited_schedule() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        assert_eq!(core.fire_due(slot).len(), 1);
        let id = get(&core).last_thread_id.unwrap();
        create(&core, Schedule { prompt: "look elsewhere".into(), ..schedule(&project, Cadence::Hours(1), None) }, slot);
        settle(&core, &id, Status::Failed);
        assert_eq!(get(&core).failures, 0);
    }

    #[test]
    fn a_lead_with_no_follow_ups_left_still_settles() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        assert_eq!(core.fire_due(slot).len(), 1);
        let id = get(&core).last_thread_id.unwrap();
        core.edit(&id, |t| (t.harness.pokes, t.harness.awaiting) = (MAX_POKES, vec!["gone".into()]));
        settle(&core, &id, Status::Failed);
        assert_eq!(get(&core).failures, 1);
    }

    #[test]
    fn a_worker_waiting_for_approval_keeps_the_run_open() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        assert_eq!(core.fire_due(slot).len(), 1);
        let id = get(&core).last_thread_id.unwrap();
        let worker = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", Some(&id));
        core.edit(&worker, |t| t.status = Status::WaitingApproval);
        settle(&core, &id, Status::Failed);
        assert_eq!(get(&core).failures, 0);
        core.edit(&worker, |t| t.status = Status::Idle);
        core.edit(&id, |t| t.harness.checking = Some(Default::default()));
        core.tend_runs(0);
        assert_eq!(get(&core).failures, 0, "its work is still being checked");
        core.edit(&id, |t| t.harness.checking = None);
        core.tend_runs(0);
        assert_eq!(get(&core).failures, 1);
    }

    #[test]
    fn a_picture_message_with_the_same_words_is_not_the_scheduled_run() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let id = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        core.edit(&id, |t| {
            t.status = Status::Running;
            t.queue_insert(0, "look around".into(), vec!["shot.png".into()]);
        });
        let slot = create(&core, schedule(&project, Cadence::Hours(1), Some(&id)), 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        let queue = |core: &Core| core.lock().thread(&id).unwrap().queue_images.clone();
        assert_eq!(queue(&core), vec![vec!["shot.png".to_string()], vec![]]);
        let s = get(&core);
        core.update(|st| unqueue_prompt(st, &s));
        assert_eq!(queue(&core), vec![vec!["shot.png".to_string()]]);
    }

    #[test]
    fn a_run_past_its_time_limit_is_stopped() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, Schedule { max_minutes: Some(30), ..schedule(&project, Cadence::Hours(1), None) }, 1_800_000_000);
        assert_eq!(core.fire_due(slot).len(), 1);
        let id = get(&core).last_thread_id.unwrap();
        let status = || core.lock().thread(&id).unwrap().status;
        core.edit(&id, |t| t.status = Status::WaitingApproval);
        core.tend_runs(3600);
        core.edit(&id, |t| t.status = Status::Running);
        core.tend_runs(29 * 60);
        assert_eq!(status(), Status::Running);
        core.tend_runs(60);
        assert_ne!(status(), Status::Running);
        assert!(core.lock().thread(&id).unwrap().items.iter().any(|i| i.text == "Stopped: this scheduled run passed its 30 minute limit"));
    }

    #[test]
    fn a_run_on_time_is_not_reported_missed() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        assert!(core.fire_due(slot - 3).is_empty());
        assert_eq!(core.fire_due(slot + 2).len(), 1);
        assert_eq!((get(&core).missed_at, get(&core).next_at), (None, Some(slot + 3600)));
    }

    #[test]
    fn disabled_and_deleted_schedules_never_fire_and_enabling_does_not_catch_up() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(2), None), 1_800_000_000);
        core.enable_schedule("s", false, 1_800_000_100);
        assert!(core.fire_due(slot + 86_400).is_empty());
        core.enable_schedule("s", true, slot + 86_400);
        assert!(core.fire_due(slot + 86_401).is_empty());
        core.delete_schedule("s");
        assert!(core.fire_due(slot + 10 * 86_400).is_empty());
        assert_eq!(sent(&core), 0);
    }

    #[test]
    fn saving_an_edit_keeps_a_paused_schedule_paused_and_never_fires_it() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        core.pause_schedule("s", "why".into());
        create(&core, schedule(&project, Cadence::Hours(1), None), slot);
        assert_eq!((get(&core).enabled, get(&core).note.as_str()), (false, "why"));
        assert!(core.fire_due(slot + 86_400).is_empty());
    }

    #[test]
    fn a_busy_thread_queues_the_run_once() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let id = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        core.edit(&id, |t| t.status = Status::WaitingApproval);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), Some(&id)), 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        assert!(core.fire_due(slot + 3600).is_empty());
        assert_eq!(core.lock().thread(&id).unwrap().queue, ["look around"]);
        assert_eq!(core.lock().threads.len(), 1);
        core.enable_schedule("s", false, slot + 3700);
        assert!(core.lock().thread(&id).unwrap().queue.is_empty());
    }

    #[test]
    fn a_run_waiting_on_a_usage_limit_is_not_queued_again_and_pausing_disarms_it() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let id = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), Some(&id)), 1_800_000_000);
        core.edit(&id, |t| (t.status, t.resume_at, t.resume_text) = (Status::Failed, Some(slot + 9000), Some("look around".into())));
        assert!(core.fire_due(slot).is_empty());
        assert!(core.lock().thread(&id).unwrap().queue.is_empty());
        core.enable_schedule("s", false, slot + 10);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!((t.resume_at, t.resume_text.as_deref()), (None, None));
    }

    #[test]
    fn a_run_in_a_thread_set_to_ultracode_goes_without_it() {
        for (provider, waits) in [(Provider::Claude, true), (Provider::Codex, false)] {
            let dir = TestDir::new();
            let (core, project) = setup(&dir);
            let id = core.new_thread(&project, Provider::Claude, "claude-opus-5-6", None);
            core.edit(&id, |t| t.options = [(crate::options::ULTRACODE.to_string(), crate::options::ON.to_string())].into());
            let plan = Schedule { provider, ..schedule(&project, Cadence::Hours(1), Some(&id)) };
            let slot = create(&core, plan, 1_800_000_000);
            if waits {
                core.edit(&id, |t| drop(crate::core::begin_turn(t, "mine".into())));
            }
            assert_eq!(core.fire_due(slot).is_empty(), waits);
            if waits {
                assert!(crate::options::ultracode(&core.lock().thread(&id).unwrap().options), "the person's own turn keeps it");
                assert!(core.finish_turn(&id, 1, TurnEnd::Completed(None)).is_some());
            }
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert!(t.busy() && t.provider == Provider::Claude);
            assert!(!crate::options::ultracode(&st.picks_for(t)), "{provider:?}");
        }
    }

    #[test]
    fn an_archived_thread_pauses_the_schedule_instead_of_being_replaced() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let id = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        core.edit(&id, |t| t.archived = true);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), Some(&id)), 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        assert_eq!((get(&core).enabled, get(&core).target, core.lock().threads.len()), (false, Some(id), 1));
    }

    #[test]
    fn a_new_thread_run_is_skipped_while_the_last_one_is_still_going() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        assert_eq!(core.fire_due(slot).len(), 1);
        assert!(core.fire_due(slot + 3600).is_empty());
        assert_eq!((get(&core).note.as_str(), core.lock().threads.len()), (SKIPPED, 1));
        assert_eq!(get(&core).next_at, Some(slot + 7200));
        end_turns(&core);
        assert_eq!(core.fire_due(slot + 7200).len(), 1);
        assert_eq!(core.lock().threads.len(), 2);
    }

    #[test]
    fn a_run_waits_for_room_among_running_agents() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        core.update(|st| st.settings.max_procs = 1);
        let other = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        core.edit(&other, |t| t.status = Status::Running);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        assert_eq!(get(&core).next_at, Some(slot));
        end_turns(&core);
        assert_eq!(core.fire_due(slot + 5).len(), 1);
    }

    #[test]
    fn a_deleted_thread_is_replaced_and_the_schedule_follows_it() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), Some("gone")), 1_800_000_000);
        let fired = core.fire_due(slot);
        assert_eq!(fired.len(), 1);
        let id = fired[0].0.clone();
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!((t.title.as_str(), t.effort.as_deref(), t.walled), ("Check", Some("low"), false));
        assert_eq!(t.items.iter().map(|i| i.kind.clone()).collect::<Vec<_>>(), [Kind::Notice, Kind::User]);
        assert_eq!(st.schedules[0].target.as_deref(), Some(id.as_str()));
    }

    #[test]
    fn walled_threads_captains_and_side_chats_are_never_messaged() {
        for kind in ["walled", "captain", "side"] {
            let dir = TestDir::new();
            let (core, project) = setup(&dir);
            let id = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
            core.edit(&id, |t| match kind {
                "walled" => t.walled = true,
                "captain" => t.captain = Some(Default::default()),
                _ => t.side_of = Some("lead".into()),
            });
            let slot = create(&core, schedule(&project, Cadence::Hours(1), Some(&id)), 1_800_000_000);
            assert!(core.fire_due(slot).is_empty());
            assert_eq!((sent(&core), core.lock().threads.len()), (0, 1));
            assert!(!get(&core).enabled && !get(&core).note.is_empty());
        }
    }

    #[test]
    fn a_missing_folder_or_a_provider_turned_off_pauses_instead_of_sending() {
        for off in [true, false] {
            let dir = TestDir::new();
            let (core, project) = setup(&dir);
            core.update(|st| match off {
                true => st.settings.claude.enabled = false,
                false => st.projects[0].path.push_str("/gone"),
            });
            let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
            assert!(core.fire_due(slot).is_empty());
            assert_eq!((get(&core).enabled, core.lock().threads.len()), (false, 0));
        }
    }

    #[test]
    fn nothing_is_sent_when_the_next_run_cannot_be_saved() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = create(&core, schedule(&project, Cadence::Hours(1), None), 1_800_000_000);
        core.store.flush();
        let state = dir.0.join("state.json");
        std::fs::remove_file(&state).unwrap();
        std::fs::create_dir_all(state.join("blocked")).unwrap();
        assert!(core.fire_due(slot).is_empty());
        assert_eq!((get(&core).note.as_str(), core.lock().threads.len()), (UNSAVED, 0));
        assert!(core.fire_due(slot + 5).is_empty());
    }

    #[test]
    fn schedules_saved_by_the_last_release_load_and_fire_as_before() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = local(2026, 3, 2, 9, 0);
        for (cadence, next) in [(r#"{"At":{"days":62,"hour":9,"min":0}}"#, local(2026, 3, 3, 9, 0)), (r#"{"Hours":6}"#, slot + 6 * 3600)] {
            let old = format!(
                r#"{{"id":"s","name":"Check","project":"{project}","prompt":"look around","enabled":true,"cadence":{cadence},"provider":"claude","model":"claude-sonnet-5-6","effort":"low","target":null,"next_at":{slot},"last_slot":null,"last_run_at":null,"last_thread_id":null,"missed_at":null,"note":""}}"#
            );
            let s: Schedule = serde_json::from_str(&old).unwrap();
            assert_eq!((s.worktree, &s.base, &s.only_if, s.checking), (false, &None, &None, None));
            core.update(|st| (st.schedules, st.threads) = (vec![s], vec![]));
            assert!(core.fire_due(slot - 1).is_empty());
            assert_eq!(core.fire_due(slot).len(), 1);
            assert_eq!(get(&core).next_at, Some(next));
            let st = core.lock();
            assert_eq!((st.threads[0].title.as_str(), st.threads[0].worktree_pending), ("Check", false));
        }
        let least = r#"{"id":"s","name":"n","project":"p","prompt":"go","enabled":true,"cadence":{"Hours":1},"provider":"codex","model":"m"}"#;
        assert_eq!(serde_json::from_str::<Schedule>(least).unwrap().cadence, Cadence::Hours(1));
    }

    #[test]
    fn a_one_time_task_runs_once_across_restarts_edits_and_clock_changes() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = local(2026, 3, 2, 9, 0);
        create(&core, schedule(&project, Cadence::Once { at: slot }, None), slot - 600);
        assert!(core.fire_due(slot - 1).is_empty());
        core.shutdown();
        drop(core);
        let core = dir.core();
        assert_eq!(core.fire_due(slot + 86_400).len(), 1, "missed while closed, so it runs on launch");
        end_turns(&core);
        assert_eq!((get(&core).missed_at, get(&core).next_at, get(&core).spent()), (Some(slot), None, true));
        core.put_schedule(&mut get(&core), slot + 86_500);
        core.enable_schedule("s", false, slot + 86_500);
        core.enable_schedule("s", true, slot + 86_500);
        assert_eq!((get(&core).enabled, get(&core).note.as_str()), (false, TOO_LATE));
        core.run_schedule("s");
        core.shutdown();
        drop(core);
        let core = dir.core();
        for now in [slot - 30 * 86_400, slot, slot + 90_000, slot + 365 * 86_400] {
            assert!(core.fire_due(now).is_empty(), "{now}");
        }
        assert_eq!(core.lock().threads.len(), 1);
        let again = slot + 400 * 86_400;
        core.put_schedule(&mut Schedule { cadence: Cadence::Once { at: again }, ..get(&core) }, again - 60);
        assert_eq!(core.fire_due(again).len(), 1, "a new time is a new run");
    }

    #[test]
    fn a_one_time_task_paused_past_its_time_does_not_catch_up_and_run_now_uses_it_up() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = 1_800_000_000;
        create(&core, schedule(&project, Cadence::Once { at: slot }, None), slot - 600);
        core.enable_schedule("s", false, slot - 500);
        core.enable_schedule("s", true, slot + 10);
        assert!(core.fire_due(slot + 20).is_empty());
        assert!(!get(&core).enabled);
        core.put_schedule(&mut Schedule { cadence: Cadence::Once { at: slot + 900 }, ..get(&core) }, slot + 30);
        assert!(get(&core).enabled);
        core.run_schedule("s");
        assert!(get(&core).spent());
        assert!(core.fire_due(slot + 900).is_empty());
        assert_eq!(core.lock().threads.len(), 1);
    }

    #[test]
    fn a_command_decides_whether_an_occurrence_runs() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let gated = |command: &str| Schedule { only_if: Some(command.into()), ..schedule(&project, Cadence::Hours(1), None) };
        let slot = create(&core, gated("pwd > ran; echo not yet; exit 3"), 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        let ran_in = std::fs::read_to_string(dir.0.join("ran")).unwrap();
        assert_eq!(std::path::Path::new(ran_in.trim()).canonicalize().unwrap(), dir.0.canonicalize().unwrap());
        let s = get(&core);
        assert!(s.note.contains("exit 3") && s.note.contains("not yet"), "{}", s.note);
        assert_eq!((s.enabled, s.checking, s.missed_at, s.next_at), (true, None, None, Some(slot + 3600)));
        assert_eq!(core.lock().threads.len(), 0);
        create(&core, gated("true"), slot + 10);
        assert_eq!(core.fire_due(slot + 3610).len(), 1);
        assert_eq!(get(&core).note, "");
    }

    #[test]
    fn a_long_noisy_reason_is_cut_short() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let command = "head -c 500000 /dev/zero | tr '\\0' x; exit 1";
        let slot = create(&core, Schedule { only_if: Some(command.into()), ..schedule(&project, Cadence::Hours(1), None) }, 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        assert!(get(&core).note.chars().count() < 250);
    }

    #[test]
    fn the_command_runs_off_the_calling_thread_without_the_state_lock() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let command = "while [ ! -e go ]; do sleep 0.05; done; exit 1";
        let slot = create(&core, Schedule { only_if: Some(command.into()), ..schedule(&project, Cadence::Hours(1), None) }, 1_800_000_000);
        core.run_schedules(slot);
        assert_eq!(get(&core).checking, Some(slot));
        dir.file("go", b"");
        assert!(core.wait_until(Duration::from_secs(20), |st| st.schedules[0].checking.is_none()));
        assert!(get(&core).note.contains("exit 1"));
    }

    #[test]
    fn a_check_cut_off_by_quitting_is_made_again_and_pausing_cancels_it() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let slot = 1_800_000_000;
        let once = Schedule { only_if: Some("true".into()), ..schedule(&project, Cadence::Once { at: slot }, None) };
        create(&core, once, slot - 60);
        assert_eq!(core.claim_saved(slot), [("s".to_string(), Some(slot))]);
        core.shutdown();
        assert!(core.fire("s", Some(slot), slot).is_none());
        drop(core);
        let core = dir.core();
        core.resume_checks();
        assert_eq!(core.fire_due(slot + 60).len(), 1);
        assert!(core.fire_due(slot + 120).is_empty());
        assert!(get(&core).spent());

        let mut next = Schedule { cadence: Cadence::Once { at: slot + 900 }, ..get(&core) };
        core.put_schedule(&mut next, slot + 200);
        assert_eq!(core.claim_saved(slot + 900).len(), 1);
        core.enable_schedule("s", false, slot + 901);
        assert!(core.fire("s", Some(slot + 900), slot + 902).is_none());
        assert_eq!((get(&core).spent(), core.lock().threads.len()), (false, 1));
    }

    #[test]
    fn a_command_never_runs_for_a_walled_thread() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let id = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        core.edit(&id, |t| t.walled = true);
        let slot = create(&core, Schedule { only_if: Some("touch ran".into()), ..schedule(&project, Cadence::Hours(1), Some(&id)) }, 1_800_000_000);
        assert!(core.fire_due(slot).is_empty());
        assert!(!dir.0.join("ran").exists() && !get(&core).enabled);
    }

    #[test]
    fn a_check_never_runs_in_a_folder_a_fix_is_in() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let id = core.new_thread(&project, Provider::Claude, "claude-sonnet-5-6", None);
        core.edit(&id, |t| t.harness.pull.fixing = Some(Default::default()));
        let s = schedule(&project, Cadence::Hours(1), None);
        assert!(!core.check_passes(&s, "touch ran", &dir.0.to_string_lossy()));
        assert!(!dir.0.join("ran").exists());
    }

    #[test]
    fn an_old_check_never_answers_for_a_newer_one() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let gated = Schedule { only_if: Some("true".into()), ..schedule(&project, Cadence::Hours(1), None) };
        let slot = create(&core, gated, 1_800_000_000);
        assert_eq!(core.claim_saved(slot).len(), 1);
        let old = get(&core);
        core.enable_schedule("s", false, slot + 1);
        core.enable_schedule("s", true, slot + 2);
        let later = get(&core).next_at.unwrap();
        assert_eq!(core.claim_saved(later).len(), 1);
        for command in ["true", "exit 1"] {
            assert!(!core.check_passes(&old, command, &dir.0.to_string_lossy()), "{command}");
            assert_eq!((get(&core).checking, get(&core).note.as_str()), (Some(later), ""), "{command}");
        }
        assert!(core.claim_saved(later + 7200).is_empty());
        assert_eq!(get(&core).checking, Some(later));
    }

    #[test]
    fn run_now_during_a_check_never_runs_twice() {
        for cadence in [Cadence::Hours(1), Cadence::Once { at: 1_800_003_600 }] {
            let dir = TestDir::new();
            let (core, project) = setup(&dir);
            let gated = Schedule { only_if: Some("true".into()), ..schedule(&project, cadence, None) };
            let slot = create(&core, gated, 1_800_000_000);
            let (id, claimed) = core.claim_saved(slot).pop().unwrap();
            core.run_schedule("s");
            core.fire(&id, claimed, slot);
            assert_eq!(core.lock().threads.len(), 1, "{cadence:?}");
            assert_eq!(get(&core).checking, None, "{cadence:?}");
        }
    }

    #[test]
    fn run_now_on_a_one_time_task_that_cannot_start_leaves_its_time_ahead() {
        let dir = TestDir::new();
        let (core, project) = setup(&dir);
        let at = unix_now() + 86_400;
        create(&core, schedule(&project, Cadence::Once { at }, None), at - 60);
        core.update(|st| st.settings.claude.enabled = false);
        core.run_schedule("s");
        assert_eq!((get(&core).enabled, get(&core).spent()), (false, false));
        core.update(|st| st.settings.claude.enabled = true);
        core.enable_schedule("s", true, at - 30);
        assert_eq!(core.fire_due(at).len(), 1);
    }

    #[test]
    fn only_the_schedules_page_can_write_a_schedule() {
        fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    found.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![];
        sources(&root, &mut files);
        let users: std::collections::BTreeSet<String> = files
            .iter()
            .filter(|path| {
                let text = std::fs::read_to_string(path).unwrap();
                ["save_schedule(", "put_schedule(", "only_if"].iter().any(|name| text.contains(name))
            })
            .map(|path| path.strip_prefix(&root).unwrap().to_string_lossy().into_owned())
            .collect();
        let allowed = ["core/schedule.rs", "mcp.rs", "remote.rs", "state.rs", "ui/schedules.rs"];
        assert!(users.iter().all(|f| allowed.contains(&f.as_str())), "{users:?}");
        for agent_facing in ["mcp.rs", "remote.rs"] {
            let text = std::fs::read_to_string(root.join(agent_facing)).unwrap();
            let live = text.split("\nmod tests {").next().unwrap();
            assert!(!live.contains("schedules") && !live.contains("only_if") && !live.contains("_schedule("), "{agent_facing}");
        }
    }

    #[test]
    fn a_worktree_task_starts_its_thread_from_the_chosen_branch() {
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgSign=false", "-C"]).arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&["branch", "old"]);
        let old = git(&["rev-parse", "HEAD"]);
        git(&["commit", "-q", "--allow-empty", "-m", "two"]);
        let mut branches = crate::git::branches(repo.to_str().unwrap()).unwrap();
        branches.sort();
        assert_eq!(branches, ["main", "old"]);
        git(&["branch", "leo/bear"]);
        git(&["checkout", "-q", "--detach"]);
        git(&["branch", "-D", "-q", "main"]);
        git(&["branch", "-m", "old", "leo/old"]);
        assert_eq!(crate::git::branches(repo.to_str().unwrap()), Some(vec![]));
        git(&["branch", "-m", "leo/old", "old"]);
        git(&["checkout", "-q", "-b", "main"]);
        let empty = dir.0.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        git(&["init", "-q", empty.to_str().unwrap()]);
        assert_eq!(crate::git::branches(empty.to_str().unwrap()), None);
        assert_eq!(crate::git::branches("/usr"), None);
        let (core, _) = setup(&dir);
        let project = core.open_project(repo.to_str().unwrap());
        let s = Schedule { worktree: true, base: Some("old".into()), ..schedule(&project, Cadence::Hours(1), None) };
        let slot = create(&core, s, 1_800_000_000);
        let (id, start) = core.fire_due(slot).pop().unwrap();
        assert!(core.prepare_worktree(&id, start.1, None));
        let path = core.lock().thread(&id).unwrap().cwd.clone().unwrap();
        assert!(path.contains(".leo/worktrees/"), "{path}");
        assert_eq!(git(&["-C", &path, "rev-parse", "HEAD"]), old);
    }

    #[test]
    fn a_save_from_an_older_leo_loads_without_schedules() {
        let st: State = serde_json::from_str(r#"{"projects":[],"threads":[]}"#).unwrap();
        assert!(st.schedules.is_empty());
    }
}

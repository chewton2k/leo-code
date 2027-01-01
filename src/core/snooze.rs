use super::*;
use crate::theme::format_time;

const TONIGHT_ENDS: i64 = 1800;
const FURTHEST: i64 = 8 * 86_400;

pub(crate) fn on_day(now: i64, days: i32, hour: i32, min: i32) -> i64 {
    let mut tm = local_tm(now);
    (tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (tm.tm_mday + days, hour, min, 0, -1);
    // SAFETY: mktime only normalizes the struct it is given.
    unsafe { libc::mktime(&mut tm) as i64 }
}

pub(crate) fn times(now: i64) -> Vec<(&'static str, i64)> {
    let weekday = local_tm(now).tm_wday;
    let (tonight, monday) = (on_day(now, 0, 18, 0), 7 - (weekday + 6) % 7);
    let mut times = vec![("In 1 hour", now + 3600)];
    if tonight - now > TONIGHT_ENDS {
        times.push(("Tonight", tonight));
    }
    times.push(("Tomorrow morning", on_day(now, 1, 9, 0)));
    if monday > 1 {
        times.push(("Monday", on_day(now, monday, 9, 0)));
    }
    times
}

pub(crate) fn clock(at: i64) -> String {
    let tm = local_tm(at);
    format_time(tm.tm_hour, tm.tm_min, false)
}

fn days_ahead(now: i64, at: i64) -> i64 {
    (on_day(at, 0, 12, 0) - on_day(now, 0, 12, 0) + 43_200).div_euclid(86_400)
}

pub(crate) fn short_label(now: i64, at: i64) -> String {
    let day = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][local_tm(at).tm_wday as usize % 7];
    if days_ahead(now, at) == 0 { clock(at) } else { format!("{day} {}", clock(at)) }
}

pub(crate) fn long_label(now: i64, at: i64) -> String {
    let tm = local_tm(at);
    let day = match days_ahead(now, at) {
        0 if tm.tm_hour >= 18 => "tonight ",
        0 => "",
        1 => "tomorrow ",
        _ => ["Sunday ", "Monday ", "Tuesday ", "Wednesday ", "Thursday ", "Friday ", "Saturday "][tm.tm_wday as usize % 7],
    };
    format!("{day}{}", clock(at))
}

impl State {
    pub(crate) fn snoozable(&self, t: &Thread) -> bool {
        !t.archived && self.project(&t.project).is_some() && t.parent.is_none() && !t.is_side_chat() && !Self::is_captain_lead(t)
    }

    pub(super) fn attempts(&self, id: &str) -> Vec<String> {
        let pair = self.thread(id).and_then(|t| t.pair.as_deref());
        self.threads.iter().filter(|t| t.id == id || pair.is_some() && t.pair.as_deref() == pair).map(|t| t.id.clone()).collect()
    }

    pub(crate) fn needs_answer(&self, id: &str) -> bool {
        self.attempts(id).iter().flat_map(|id| self.family_ids(id)).any(|id| self.thread(&id).is_some_and(|t| t.status == Status::WaitingApproval))
    }
}

impl Core {
    pub(crate) fn snooze(&self, id: &str, until: i64) -> bool {
        let now = unix_now();
        if until <= now || until > now + FURTHEST {
            return false;
        }
        self.update(|st| {
            if !st.thread(id).is_some_and(|t| st.snoozable(t)) || st.needs_answer(id) {
                return false;
            }
            for id in st.attempts(id) {
                if let Some(t) = st.thread_mut(&id) {
                    t.snooze = Some(Snooze { until, failed: t.status == Status::Failed });
                    t.settled = false;
                }
            }
            self.store.save_meta(st);
            true
        })
    }

    pub(crate) fn unsnooze(&self, id: &str) -> bool {
        self.end_snooze(id, false)
    }

    pub(crate) fn undo_snooze(&self, id: &str, settled: bool) {
        self.end_snooze(id, settled);
    }

    fn end_snooze(&self, id: &str, settled: bool) -> bool {
        if self.lock().thread(id).is_none_or(|t| t.snooze.is_none()) {
            return false;
        }
        self.update(|st| {
            let (now, days) = (unix_now(), st.settings.settle_days);
            for id in st.attempts(id) {
                if let Some(t) = st.thread_mut_if(&id, |t| t.snooze.is_some()) {
                    t.back_from_snooze(now, days);
                    t.settled = settled && !t.busy();
                }
            }
            self.store.save_meta(st);
        });
        true
    }

    pub(crate) fn wake_due(&self, now: i64, quiet: bool) {
        let due: Vec<(String, Snooze)> = {
            let st = self.lock();
            let due = |t: &Thread, s: Snooze| s.until <= now || !s.failed && t.status == Status::Failed && t.resume_at.is_none() || st.needs_answer(&t.id);
            st.threads.iter().filter_map(|t| t.snooze.filter(|s| due(t, *s)).map(|s| (t.id.clone(), s))).collect()
        };
        if due.is_empty() {
            return;
        }
        self.update(|st| {
            let days = st.settings.settle_days;
            for (id, snooze) in due {
                if st.thread(&id).and_then(|t| t.snooze) != Some(snooze) {
                    continue;
                }
                for id in st.attempts(&id) {
                    if let Some(t) = st.thread_mut_if(&id, |t| t.snooze.is_some()) {
                        t.back_from_snooze(now, days);
                        t.unread = true;
                    }
                }
                let closed = st.thread(&id).and_then(|t| st.project(&t.project)).is_none_or(|p| p.archived);
                if snooze.until <= now && !quiet && !closed {
                    self.woken.lock().unwrap().push(id);
                }
            }
            self.store.save_meta(st);
        });
    }

    pub(crate) fn take_woken(&self) -> Vec<String> {
        std::mem::take(&mut self.woken.lock().unwrap())
    }
}

impl Thread {
    fn back_from_snooze(&mut self, now: i64, settle_days: u8) {
        self.snooze = None;
        self.kept |= self.due(now, settle_days);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TestDir, thread};
    use super::*;

    fn weekday(day: i32, hour: i32, min: i32) -> i64 {
        (0..7).map(|ahead| on_day(1_767_200_000, ahead, hour, min)).find(|at| local_tm(*at).tm_wday == day).unwrap()
    }

    fn asleep(core: &Core, id: &str) -> bool {
        core.lock().thread(id).unwrap().snooze.is_some()
    }

    #[test]
    fn times_drop_the_ones_that_make_no_sense_and_read_like_a_person_says_them() {
        let names = |now| times(now).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        let noon = weekday(3, 14, 10);
        assert_eq!(names(noon), ["In 1 hour", "Tonight", "Tomorrow morning", "Monday"]);
        assert_eq!(names(weekday(3, 17, 30)), ["In 1 hour", "Tomorrow morning", "Monday"]);
        assert_eq!(names(weekday(0, 14, 10)), ["In 1 hour", "Tonight", "Tomorrow morning"]);
        let all = times(noon);
        assert!(all.iter().all(|(_, at)| *at > noon && *at <= noon + FURTHEST));
        let long: Vec<String> = all.iter().map(|(_, at)| long_label(noon, *at)).collect();
        let (six, nine) = (clock(on_day(noon, 0, 18, 0)), clock(on_day(noon, 0, 9, 0)));
        assert_eq!(long, [clock(noon + 3600), format!("tonight {six}"), format!("tomorrow {nine}"), format!("Monday {nine}")]);
        assert_eq!([all[1].1, all[2].1, all[3].1].map(|at| short_label(noon, at)), [six, format!("Thu {nine}"), format!("Mon {nine}")]);
        let monday = weekday(1, 14, 10);
        assert_eq!(times(monday)[3].1, on_day(monday, 7, 9, 0));
    }

    #[test]
    fn a_snoozed_thread_comes_back_at_its_time_or_when_it_needs_the_person_and_not_for_finishing() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let now = unix_now();
        core.edit(&id, |t| (t.status, t.last_active) = (Status::Running, now - 8 * 86_400));
        assert!(!core.snooze(&id, now - 1));
        assert!(core.snooze(&id, now + 3600));
        core.edit(&id, |t| t.status = Status::Idle);
        core.wake_due(now, false);
        assert!(asleep(&core, &id), "finishing does not bring it back");
        let told = |status| {
            core.edit(&id, |t| t.status = status);
            let st = core.lock();
            end_worth_telling(&st, st.thread(&id).unwrap())
        };
        assert!(told(Status::Failed) && !told(Status::Idle), "only a failure is worth an alert while it is away");
        assert!(core.settle_finished(None).is_empty() && !core.lock().thread(&id).unwrap().settled, "it is never settled while away");
        core.wake_due(now + 3600, false);
        assert_eq!(core.take_woken(), std::slice::from_ref(&id));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert!(t.snooze.is_none() && t.unread && t.kept, "an old thread is not settled again the moment it is back");
        }
        core.wake_due(now + 3600, false);
        assert!(core.take_woken().is_empty());

        assert!(core.snooze(&id, now + 60));
        core.wake_due(now + 60, true);
        assert!(!asleep(&core, &id) && core.take_woken().is_empty(), "a time that passed while leo was closed is quiet");

        let project = core.lock().thread(&id).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Claude, "default", None);
        core.edit(&worker, |t| t.parent = Some(id.clone()));
        assert!(!core.snooze(&worker, now + 3600), "a worker follows its lead");
        assert!(core.snooze(&id, now + 3600));
        core.edit(&worker, |t| t.status = Status::WaitingApproval);
        core.wake_due(now, false);
        assert!(!asleep(&core, &id) && core.take_woken().is_empty());
        assert!(!core.snooze(&id, now + 3600), "it has to be answered first");
    }

    #[test]
    fn only_a_new_failure_brings_a_failed_thread_back() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let now = unix_now();
        core.edit(&id, |t| t.status = Status::Failed);
        assert!(core.snooze(&id, now + 3600));
        core.wake_due(now, false);
        assert!(asleep(&core, &id));
        core.edit(&id, |t| {
            start_turn(t, "again".into());
            t.status = Status::Failed;
            t.resume_at = Some(now + 600);
        });
        core.wake_due(now, false);
        assert!(asleep(&core, &id), "it will try again by itself");
        core.edit(&id, |t| t.resume_at = None);
        core.wake_due(now, false);
        assert!(!asleep(&core, &id));
    }

    #[test]
    fn a_message_from_the_person_settling_and_archiving_end_a_snooze_and_a_restart_keeps_it() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let until = unix_now() + 3600;
        core.update(|st| st.settings.codex.enabled = false);
        assert!(core.snooze(&id, until));
        core.prepare_send(&id, "from a schedule", vec![]);
        assert!(asleep(&core, &id));
        core.store.flush();
        assert_eq!(core.store.load().thread(&id).unwrap().snooze, Some(Snooze { until, failed: false }));
        core.send(&id, "from me");
        assert!(!asleep(&core, &id));

        assert!(core.snooze(&id, until) && core.set_settled(&id, true));
        assert!(!asleep(&core, &id));
        assert!(core.snooze(&id, until) && !core.lock().thread(&id).unwrap().settled);
        core.undo_snooze(&id, true);
        assert!(!asleep(&core, &id) && core.lock().thread(&id).unwrap().settled, "undo puts it back where it was");
        assert!(core.snooze(&id, until));
        core.set_archived(&id, true);
        assert!(!asleep(&core, &id) && !core.snooze(&id, until));

        let saved = serde_json::to_value(core.lock().thread(&id).unwrap()).unwrap();
        assert!(saved.get("snooze").is_none());
        assert!(serde_json::from_value::<Thread>(saved).unwrap().snooze.is_none());
    }

    #[test]
    fn two_attempts_leave_and_return_together() {
        let dir = TestDir::new();
        let (core, first) = thread(&dir);
        let project = core.lock().thread(&first).unwrap().project.clone();
        let second = core.new_thread(&project, Provider::Claude, "default", None);
        [&first, &second].iter().for_each(|id| core.edit(id, |t| t.pair = Some("try".into())));
        let now = unix_now();
        assert!(core.snooze(&second, now + 60));
        assert!(asleep(&core, &first));
        core.wake_due(now + 60, false);
        assert!(!asleep(&core, &first) && !asleep(&core, &second));
        assert_eq!(core.take_woken().len(), 1, "one banner for the pair");
    }
}

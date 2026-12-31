use super::*;

const DAY: i64 = 86_400;
const DAY_SHARES: usize = 40;
const OTHER_SHARE: &str = "other";
/// A rise first seen this long after the previous reading cannot be pinned on a day, unless a thread ran.
const STALE_AFTER: i64 = 6 * 3600;
const SAVE_EVERY: i64 = 600;

impl Core {
    pub(crate) fn plan_ran(&self, provider: Provider, thread: &str) {
        self.plan_ran.lock().unwrap_or_else(|e| e.into_inner()).insert((provider, thread.to_string()));
    }

    pub(crate) fn week_reading(&self, provider: Provider, percent: f64, resets_at: Option<i64>) {
        let now = unix_now();
        self.update(|st| {
            let mut ran = self.plan_ran.lock().unwrap_or_else(|e| e.into_inner());
            let used: HashSet<&str> = ran
                .iter()
                .filter(|(p, _)| *p == provider)
                .map(|(_, id)| id.as_str())
                .chain(st.threads.iter().filter(|t| t.provider == provider && t.busy()).map(|t| t.id.as_str()))
                .collect();
            let mut threads: Vec<(String, String)> = used.into_iter().filter_map(|id| lead_of(st, id)).collect();
            threads.sort();
            threads.dedup();
            let Some(week) = st.plan_use.week_mut(provider) else { return };
            let before = week.clone();
            if record(week, percent, resets_at, now, &threads) {
                ran.retain(|(p, _)| *p != provider);
            }
            if unchanged(&before, week, now) {
                *week = before;
            } else if *week != before {
                self.store.save_meta(st);
            }
        });
    }

    fn claim_plan(&self, provider: Provider) -> bool {
        let mut fetching = self.plan_fetching.lock().unwrap_or_else(|e| e.into_inner());
        let status = fetching.entry(provider).or_insert(true);
        std::mem::replace(status, false)
    }

    pub(super) fn fetch_plan(self: &Arc<Self>, provider: Provider, read: impl FnOnce(&Arc<Self>) -> bool + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
        if !self.claim_plan(provider) {
            return None;
        }
        (self.repaint)();
        let core = self.clone();
        match std::thread::Builder::new().spawn(move || {
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(&core))).unwrap_or(false);
            core.plan_fetch(provider, (!ok).then_some(true));
        }) {
            Ok(task) => Some(task),
            Err(_) => {
                self.plan_fetch(provider, Some(true));
                None
            }
        }
    }

    pub(crate) fn plan_fetch(&self, provider: Provider, failed: Option<bool>) {
        self.update(|_| {
            let mut fetching = self.plan_fetching.lock().unwrap_or_else(|e| e.into_inner());
            match failed {
                Some(failed) => fetching.insert(provider, failed),
                None => {
                    *self.plan_updated.lock().unwrap_or_else(|e| e.into_inner()) = Some(unix_now());
                    fetching.remove(&provider)
                }
            };
        });
    }

    pub fn plan_fetching(&self, provider: Provider) -> Option<bool> {
        self.plan_fetching.lock().unwrap_or_else(|e| e.into_inner()).get(&provider).copied()
    }

    pub(crate) fn note_plan_updated(&self) {
        *self.plan_updated.lock().unwrap_or_else(|e| e.into_inner()) = Some(unix_now());
    }

    pub fn plan_updated(&self) -> Option<i64> {
        *self.plan_updated.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn unchanged(before: &WeekUse, week: &WeekUse, now: i64) -> bool {
    let (Some(old), Some(new)) = (before.reading, week.reading) else { return false };
    (old.percent, old.resets_at) == (new.percent, new.resets_at) && before.days == week.days && (0..SAVE_EVERY).contains(&(now - old.at))
}

fn lead_of(st: &State, id: &str) -> Option<(String, String)> {
    let mut t = st.thread(id)?;
    while let Some(parent) = t.parent.as_deref().and_then(|p| st.thread(p)) {
        t = parent;
    }
    Some((t.id.clone(), truncate(&t.title, 80)))
}

fn record(week: &mut WeekUse, percent: f64, resets_at: Option<i64>, now: i64, threads: &[(String, String)]) -> bool {
    let reset = resets_at.unwrap_or(0);
    let Some(last) = week.reading else {
        week.reading = Some(Reading { percent, resets_at: reset, at: now });
        return false;
    };
    let known = reset != 0 && last.resets_at != 0;
    if known && reset < last.resets_at - DAY {
        return false;
    }
    let renewed = known && reset > last.resets_at + DAY || percent < last.percent - 5.0;
    let rise = if renewed { percent } else { percent - last.percent };
    let resets_at = if reset == 0 { last.resets_at } else { reset };
    if rise <= 0.01 {
        week.reading = Some(Reading { percent: if renewed { percent } else { last.percent }, resets_at, at: now });
        return false;
    }
    week.reading = Some(Reading { percent, resets_at, at: now });
    if threads.is_empty() && now - last.at > STALE_AFTER {
        return false;
    }
    let today = day_start(now);
    let oldest = day_start(today - 6 * DAY + DAY / 2);
    week.days.retain(|d| d.day >= oldest && d.day < today + 7 * DAY);
    let at = week.days.binary_search_by_key(&today, |d| d.day).unwrap_or_else(|at| {
        week.days.insert(at, DayUse { day: today, shares: vec![] });
        at
    });
    let day = &mut week.days[at];
    let outside = [(String::new(), "Outside Leo Code".to_string())];
    let threads = if threads.is_empty() { &outside[..] } else { threads };
    for (id, title) in threads {
        let share = rise / threads.len() as f64;
        match day.shares.iter_mut().find(|s| s.thread == *id) {
            Some(s) => (s.percent, s.title) = (s.percent + share, title.clone()),
            None => day.shares.push(Share { thread: id.clone(), title: title.clone(), percent: share }),
        }
    }
    day.shares.sort_by(|a, b| b.percent.total_cmp(&a.percent));
    if day.shares.len() > DAY_SHARES {
        let mut rest = 0.0;
        day.shares.retain(|s| {
            let folded = s.thread == OTHER_SHARE;
            if folded {
                rest += s.percent;
            }
            !folded
        });
        rest += day.shares.split_off(DAY_SHARES - 1).iter().map(|s| s.percent).sum::<f64>();
        day.shares.push(Share { thread: OTHER_SHARE.into(), title: "Other threads".into(), percent: rest });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TestDir, thread};
    use super::*;

    #[test]
    fn overlapping_quota_refreshes_claim_once_and_failures_allow_a_retry() {
        let dir = TestDir::new();
        let core = dir.core();
        let (release, wait) = std::sync::mpsc::channel();
        let running = core.fetch_plan(Provider::Codex, move |_| {
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            false
        }).unwrap();
        assert_eq!(core.plan_fetching(Provider::Codex), Some(false));
        assert!(core.fetch_plan(Provider::Codex, |_| panic!("overlapping request")).is_none());
        release.send(()).unwrap();
        running.join().unwrap();
        assert_eq!(core.plan_fetching(Provider::Codex), Some(true));
        core.fetch_plan(Provider::Codex, |_| panic!("fixture panic")).unwrap().join().unwrap();
        assert_eq!(core.plan_fetching(Provider::Codex), Some(true));
        core.fetch_plan(Provider::Codex, |_| true).unwrap().join().unwrap();
        assert_eq!(core.plan_fetching(Provider::Codex), None);
    }

    #[test]
    fn a_rise_is_split_between_the_threads_that_ran_and_kept_for_a_week() {
        let now = day_start(1_800_000_000) + DAY / 2;
        let mut week = WeekUse::default();
        let two = [("a".to_string(), "Alpha".to_string()), ("b".to_string(), "Beta".to_string())];
        assert!(!record(&mut week, 10.0, Some(now + 3 * DAY), now, &two), "the first reading only sets the starting point");
        assert!(!record(&mut week, 10.0, Some(now + 3 * DAY + 60), now + 60, &two), "no rise, so they stay counted");
        assert!(record(&mut week, 16.0, Some(now + 3 * DAY), now + 120, &two));
        assert!(record(&mut week, 17.0, Some(now + 3 * DAY), now + 180, &two[..1]));
        let shares = |w: &WeekUse| w.days.last().unwrap().shares.iter().map(|s| (s.title.clone(), s.percent)).collect::<Vec<_>>();
        assert_eq!(shares(&week), [("Alpha".to_string(), 4.0), ("Beta".to_string(), 3.0)]);

        assert!(record(&mut week, 2.0, Some(now + 10 * DAY), now + 4 * DAY, &two[1..]), "a new window counts from zero");
        assert_eq!((week.days.len(), shares(&week)), (2, vec![("Beta".to_string(), 2.0)]));
        assert!(!record(&mut week, 9.0, Some(now + 10 * DAY), now + 8 * DAY, &[]), "a rise from days ago has no day");
        assert!(record(&mut week, 11.0, Some(now + 10 * DAY), now + 8 * DAY + 60, &[]));
        assert_eq!((week.days.len(), shares(&week)), (2, vec![("Outside Leo Code".to_string(), 2.0)]));

        let many: Vec<(String, String)> = (0..60).map(|n| (n.to_string(), n.to_string())).collect();
        assert!(record(&mut week, 71.0, Some(now + 10 * DAY), now + 8 * DAY + 120, &many));
        assert_eq!(week.days.last().unwrap().shares.len(), DAY_SHARES);
    }

    #[test]
    fn an_unchanged_reading_is_saved_only_every_ten_minutes() {
        let dir = TestDir::new();
        let core = dir.core();
        let at = || core.lock().plan_use.codex.reading.unwrap().at;
        let aged = |by: i64| core.update(|st| st.plan_use.codex.reading.as_mut().unwrap().at = unix_now() - by);
        core.week_reading(Provider::Codex, 10.0, Some(5));
        aged(300);
        let before = at();
        core.week_reading(Provider::Codex, 10.0, Some(5));
        assert_eq!(at(), before);
        core.week_reading(Provider::Codex, 11.0, Some(5));
        assert!(at() > before, "a new percentage is saved");
        aged(300);
        core.week_reading(Provider::Codex, 11.0, Some(6));
        assert!(at() > before, "a new reset is saved");
        aged(SAVE_EVERY);
        let before = at();
        core.week_reading(Provider::Codex, 11.0, Some(6));
        assert!(at() > before);
    }

    #[test]
    fn folded_threads_keep_one_row_and_a_clock_set_back_keeps_one_entry_a_day() {
        let now = day_start(1_800_000_000) + DAY / 2;
        let reset = Some(now + 5 * DAY);
        let threads = |from: usize| (from..from + 60).map(|n| (n.to_string(), n.to_string())).collect::<Vec<_>>();
        let mut week = WeekUse::default();
        record(&mut week, 0.0, reset, now, &[]);
        record(&mut week, 30.0, reset, now, &threads(0));
        record(&mut week, 40.0, reset, now, &threads(100));
        let shares = &week.days[0].shares;
        assert_eq!(shares.iter().filter(|s| s.thread == OTHER_SHARE).count(), 1);
        assert_eq!(shares.len(), DAY_SHARES);
        assert!((shares.iter().map(|s| s.percent).sum::<f64>() - 40.0).abs() < 1e-9);

        for (percent, at) in [(41.0, now + DAY), (42.0, now), (43.0, now + DAY)] {
            assert!(record(&mut week, percent, reset, at, &threads(0)));
        }
        assert_eq!(week.days.iter().map(|d| d.day).collect::<Vec<_>>(), [day_start(now), day_start(now + DAY)]);
    }

    #[test]
    fn a_workers_use_counts_for_its_lead_and_survives_a_restart() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        core.edit(&lead, |t| t.title = "Retry uploads".into());
        core.week_reading(Provider::Agy, 10.0, None);
        core.plan_ran(Provider::Agy, &lead);
        core.week_reading(Provider::Agy, 15.0, None);
        core.week_reading(Provider::Codex, 3.0, None);
        core.plan_ran(Provider::Codex, &worker);
        core.plan_ran(Provider::Claude, &lead);
        core.week_reading(Provider::Codex, 8.0, None);
        core.store.flush();
        let saved: State = serde_json::from_slice(&std::fs::read(dir.0.join("state.json")).unwrap()).unwrap();
        let shares = &saved.plan_use.codex.days.last().unwrap().shares;
        assert_eq!((shares.len(), shares[0].thread.as_str(), shares[0].title.as_str(), shares[0].percent), (1, lead.as_str(), "Retry uploads", 5.0));
        assert!(saved.plan_use.claude.days.is_empty());
        assert_eq!(saved.plan_use.agy.days.last().unwrap().shares[0].percent, 5.0);
    }
}

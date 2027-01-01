use super::*;
use crate::state::Later;

const LATE: i64 = 60;
const TOO_LATE: i64 = 86_400;
const FURTHEST: i64 = 40 * 86_400;
const MOST: usize = 10;
const UNSAVED: &str = "leo could not save, so this message was not sent";
pub(crate) const FULL: &str = "Ten messages are already waiting";

impl Later {
    pub(crate) fn missed(&self, now: i64) -> bool {
        now - self.at > TOO_LATE
    }
}

impl State {
    pub(crate) fn held(&self, t: &Thread, later: &Later, now: i64) -> Option<String> {
        if later.missed(now) {
            return Some(format!("Missed {}", snooze::short_label(now, later.at)));
        }
        if let Some(was) = later.reset_of.filter(|&was| was != t.provider && !t.auto) {
            return Some(format!("Was for {}", was.short_label()));
        }
        if t.archived {
            return Some("Held while archived".into());
        }
        if self.place(t).is_none_or(|(_, closed)| closed) {
            return Some("Held while its project is closed".into());
        }
        (later.at <= now && !self.settings.prefs(t.provider).enabled).then(|| format!("{} is off", t.provider.short_label()))
    }

    fn ready_to_send(&self, t: &Thread, later: &Later, now: i64) -> bool {
        let busy = || self.threads.iter().filter(|t| t.busy()).count();
        later.at <= now && t.status != Status::Stopping && t.resume_at.is_none() && self.held(t, later, now).is_none() && (t.busy() || busy() < self.settings.max_procs)
    }

    pub(crate) fn waiting_messages(&self, now: i64) -> usize {
        self.threads.iter().filter(|t| !t.archived).flat_map(|t| &t.later).filter(|later| !later.missed(now)).count()
    }

    pub(crate) fn sends_later(&self, t: &Thread) -> bool {
        !t.archived && !t.is_worker() && !t.is_side_chat() && t.pair.is_none()
    }

    pub(crate) fn next_provider(&self, t: &Thread) -> Provider {
        auto_next(self, t).map_or(t.provider, |next| next.provider)
    }

    pub(crate) fn first_provider(&self, provider: Provider, model: &str) -> Provider {
        resolve_auto(self, provider, model).0
    }

    pub(crate) fn reset_time(&self, provider: Provider, now: i64) -> Option<i64> {
        let at = if provider == Provider::Copilot {
            self.copilot.as_ref().map(|q| q.reset).filter(|at| *at > now)
        } else {
            let ahead: Vec<_> = crate::ui::plan_limits(self, provider).into_iter()
                .filter_map(|(window, left, at)| Some((window, left?, at.filter(|at| *at > now)?)))
                .collect();
            let full = ahead.iter().filter(|(window, left, _)| *left <= 0.0 && matches!(window.as_str(), "5h" | "7d" | "24h")).map(|(.., at)| *at).max();
            full.or_else(|| ahead.iter().find(|(window, ..)| window == "5h").map(|(.., at)| *at))
        };
        at.map(|at| at + 60)
    }
}

impl Core {
    pub(crate) fn send_later(&self, thread: &str, text: &str, images: Vec<String>, at: i64, reset_of: Option<Provider>) -> Result<(), &'static str> {
        let (text, now) = (text.trim(), unix_now());
        if text.is_empty() && images.is_empty() {
            return Err("Write a message to send");
        }
        if at <= now || at > now + FURTHEST {
            return Err("Pick a time that is still ahead");
        }
        self.update(|st| {
            let Some(t) = st.thread(thread).filter(|t| st.sends_later(t)) else { return Err("This thread can't send later") };
            if t.later.len() >= MOST {
                return Err(FULL);
            }
            let Some(t) = st.thread_mut(thread) else { return Err("The thread is gone") };
            if t.title == "New thread" && !text.is_empty() {
                t.title = title_from(&crate::github::shown(text));
            }
            t.add_later(Later { id: uuid::Uuid::new_v4().to_string(), text: text.into(), images, at, reset_of });
            self.store.save_meta(st);
            Ok(())
        })
    }

    pub(crate) fn take_later(&self, thread: &str, id: &str) -> Option<(String, Later)> {
        self.update(|st| {
            let t = st.thread_mut_if(thread, |t| t.later.iter().any(|l| l.id == id))?;
            let at = t.later.iter().position(|l| l.id == id)?;
            let later = (t.project.clone(), t.later.remove(at));
            self.store.save_meta(st);
            Some(later)
        })
    }

    pub(crate) fn put_later(&self, thread: &str, (project, later): (String, Later)) {
        self.update(|st| {
            if let Some(t) = st.thread_mut_if(thread, |t| t.project == project && !t.later.iter().any(|l| l.id == later.id)) {
                t.add_later(later);
                self.store.save_meta(st);
            }
        });
    }

    pub(crate) fn send_waiting_now(self: &Arc<Self>, thread: &str, id: &str) -> Result<(), Option<String>> {
        self.ensure_loaded(thread);
        match self.claim_later(thread, id, None)? {
            Some(start) => {
                let (core, thread) = (self.clone(), thread.to_string());
                std::thread::spawn(move || core.launch_later(&thread, start));
            }
            None => _ = self.unsnooze(thread),
        }
        Ok(())
    }

    pub(crate) fn send_due(self: &Arc<Self>, now: i64) {
        if self.closing.load(Ordering::Acquire) {
            return;
        }
        for (thread, id) in self.due_later(now) {
            self.ensure_loaded(&thread);
            match self.claim_later(&thread, &id, Some(now)) {
                Ok(Some(start)) => self.launch_later(&thread, start),
                Ok(None) => _ = self.unsnooze(&thread),
                Err(_) => {}
            }
        }
    }

    fn due_later(&self, now: i64) -> Vec<(String, String)> {
        let st = self.lock();
        st.threads.iter()
            .flat_map(|t| t.later.iter().map(move |later| (t, later)))
            .filter(|(t, later)| st.ready_to_send(t, later, now))
            .map(|(t, later)| (t.id.clone(), later.id.clone()))
            .collect()
    }

    fn launch_later(self: &Arc<Self>, thread: &str, start: TurnStart) {
        if !self.store.state_saved() {
            self.end_turn(thread, start.1, TurnEnd::SendFailed(UNSAVED.into()));
            return;
        }
        self.unsnooze(thread);
        self.launch_asked(thread, start);
    }

    fn claim_later(&self, thread: &str, id: &str, due: Option<i64>) -> Result<Option<TurnStart>, Option<String>> {
        self.update(|st| {
            let t = st.thread(thread).filter(|t| t.loaded).ok_or(None)?;
            let at = t.later.iter().position(|l| l.id == id).ok_or(None)?;
            let later = &t.later[at];
            if due.is_some_and(|now| !st.ready_to_send(t, later, now)) {
                return Err(None);
            }
            if !st.settings.prefs(t.provider).enabled {
                return Err(Some(format!("{} is turned off in Settings", t.provider.short_label())));
            }
            let late = due.filter(|now| now - later.at > LATE).map(|now| format!("Was due {}", snooze::short_label(now, later.at)));
            let t = st.thread_mut(thread).ok_or(None)?;
            let mut later = t.later.remove(at);
            let flags = (t.asked_at, t.kept, t.settled, t.harness.pokes);
            (t.asked_at, t.kept, t.harness.pokes) = (unix_now(), false, 0);
            let busy = t.busy();
            if busy {
                let slot = t.queue.len();
                t.queue_insert(slot, std::mem::take(&mut later.text), std::mem::take(&mut later.images));
                self.store.save_meta(st);
                if !self.store.state_saved() {
                    let t = st.thread_mut(thread).ok_or(None)?;
                    (later.text, later.images) = t.queue_take(slot);
                    (t.asked_at, t.kept, t.settled, t.harness.pokes) = flags;
                    t.later.insert(at, later);
                    return Err(Some(UNSAVED.into()));
                }
            }
            let t = st.thread_mut(thread).ok_or(None)?;
            t.items.retain(|i| i.id != later.id);
            self.cancel_measure(t);
            let start = if busy { None } else { Some(self.start_asked(st, thread, later.text, later.images).ok_or(None)?) };
            let t = st.thread_mut(thread).ok_or(None)?;
            if start.is_some()
                && let Some(sent) = t.items.iter_mut().rev().find(|i| i.kind == Kind::User)
            {
                sent.id = later.id;
            }
            if let Some(late) = late {
                let waits = if start.is_some() { "" } else { ", so it is next in the queue" };
                t.items.push(Item::new(Kind::Notice, format!("{late}{waits}")));
            }
            self.save_thread(t);
            if start.is_some() {
                self.store.save_meta(st);
            }
            Ok(start)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TestDir, thread};
    use super::*;

    fn wait(core: &Core, id: &str, text: &str, ahead: i64) -> i64 {
        let at = unix_now() + ahead;
        core.send_later(id, text, vec![], at, None).unwrap();
        at
    }

    fn claim(core: &Core, now: i64) -> Vec<TurnStart> {
        core.due_later(now).into_iter().filter_map(|(thread, id)| {
            core.ensure_loaded(&thread);
            core.claim_later(&thread, &id, Some(now)).ok().flatten()
        }).collect()
    }

    fn said(core: &Core, id: &str, text: &str) -> usize {
        core.lock().thread(id).unwrap().items.iter().filter(|i| i.kind == Kind::User && i.text == text).count()
    }

    fn left(core: &Core, id: &str) -> usize {
        core.lock().thread(id).unwrap().later.len()
    }

    #[test]
    fn a_waiting_message_is_sent_once_at_its_time_and_the_rest_join_the_queue() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let second = wait(&core, &id, "and the docs", 7200);
        let first = wait(&core, &id, "run the tests", 3600);
        assert_eq!(core.lock().thread(&id).unwrap().title, "and the docs");
        assert!(claim(&core, first - 1).is_empty());
        let starts = claim(&core, second);
        assert_eq!(starts.len(), 1);
        assert_eq!(core.lock().thread(&id).unwrap().queue, ["and the docs"]);
        assert!(claim(&core, second + 5).is_empty());
        assert_eq!((said(&core, &id, "run the tests"), left(&core, &id)), (1, 0));
        let st = core.lock();
        let notes: Vec<_> = st.thread(&id).unwrap().items.iter().filter(|i| i.text.starts_with("Was due")).collect();
        assert_eq!(notes.len(), 1, "only the one that is an hour late says so");
    }

    #[test]
    fn a_failed_save_cannot_launch_a_waiting_message_even_after_queue_promotion() {
        for busy in [false, true] {
            let dir = TestDir::new();
            let (core, id) = thread(&dir);
            if busy {
                core.prepare_send(&id, "first", vec![]).unwrap();
            }
            let at = wait(&core, &id, "run the tests", 60);
            core.store.flush();
            let stage = dir.0.join("state.tmp");
            std::fs::create_dir(&stage).unwrap();
            core.send_due(at);
            if busy {
                assert!(core.finish_turn(&id, 1, TurnEnd::Completed(None)).is_none());
                assert_eq!(left(&core, &id), 1);
            } else {
                assert_eq!(core.lock().thread(&id).unwrap().status, Status::Failed);
                assert!(core.turn_started_at(&id, 1).is_none());
            }
            assert!(!core.store.state_saved());
            assert_eq!(core.store.load().thread(&id).unwrap().later.len(), 1);
            drop(core);
            std::fs::remove_dir(stage).unwrap();

            let core = dir.core();
            let start = claim(&core, at).pop().unwrap();
            assert!(core.turn_started_at(&id, start.1).is_some());
            assert!(core.store.state_saved());
            assert!(core.store.load().thread(&id).unwrap().later.is_empty());
            assert!(claim(&core, at).is_empty());
            assert_eq!(said(&core, &id, "run the tests"), 1);
        }
    }

    #[test]
    fn a_busy_thread_hands_off_to_the_durable_queue_before_promotion() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let first = core.prepare_send(&id, "first", vec![]).unwrap();
        let at = wait(&core, &id, "next", 60);
        core.send_due(at);
        let disk = core.store.load();
        let saved = disk.thread(&id).unwrap();
        assert!(saved.later.is_empty());
        assert_eq!(saved.queue, ["next"]);
        let next = core.finish_turn(&id, first.1, TurnEnd::Completed(None)).unwrap();
        assert_eq!(next.2, "next");
        assert!(core.turn_started_at(&id, next.1).is_some());
        assert!(core.finish_turn(&id, next.1, TurnEnd::Completed(None)).is_none());
        core.store.flush();
        drop(core);
        let core = dir.core();
        assert!(claim(&core, at).is_empty());
        assert!(core.lock().thread(&id).unwrap().queue.is_empty());
    }

    #[test]
    fn a_message_due_while_the_agent_is_stopping_waits_and_is_sent_after() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let first = core.prepare_send(&id, "first", vec![]).unwrap();
        let at = wait(&core, &id, "next", 60);
        core.edit(&id, |t| t.status = Status::Stopping);
        core.send_due(at);
        assert_eq!(left(&core, &id), 1, "a stop hands the queue back, so the message stays out of it");
        assert!(core.finish_turn(&id, first.1, TurnEnd::Stopped(None)).is_none());
        assert_eq!(claim(&core, at).len(), 1);
        assert_eq!((said(&core, &id, "next"), left(&core, &id)), (1, 0));
    }

    #[test]
    fn a_due_message_ends_the_snooze_even_when_it_joins_the_queue() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.prepare_send(&id, "first", vec![]).unwrap();
        let at = wait(&core, &id, "next", 60);
        assert!(core.snooze(&id, unix_now() + 3600));
        core.send_due(at);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.queue, ["next"]);
        assert!(t.snooze.is_none());
    }

    #[test]
    fn a_message_more_than_a_day_late_stays_until_the_person_sends_it() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let at = wait(&core, &id, "run the tests", 60);
        assert!(claim(&core, at + TOO_LATE + 1).is_empty());
        let held = || {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            st.held(t, &t.later[0], at + TOO_LATE + 1)
        };
        assert!(held().unwrap().starts_with("Missed "));
        let waiting = core.lock().thread(&id).unwrap().later[0].id.clone();
        assert!(core.claim_later(&id, &waiting, None).unwrap().is_some());
        assert_eq!(left(&core, &id), 0);
    }

    #[test]
    fn nothing_is_sent_while_it_must_wait() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let at = wait(&core, &id, "run the tests", 60);
        let project = core.lock().thread(&id).unwrap().project.clone();
        type Change = fn(&mut State, &str, &str, bool);
        let changes: [(&str, Change); 5] = [
            ("archived", |st, id, _, on| st.thread_mut(id).unwrap().archived = on),
            ("its project is closed", |st, _, project, on| st.projects.iter_mut().find(|p| p.id == project).unwrap().archived = on),
            ("its provider is off", |st, _, _, on| st.settings.codex.enabled = !on),
            ("the failed message goes first", |st, id, _, on| st.thread_mut(id).unwrap().resume_at = on.then_some(i64::MAX)),
            ("too many agents work", |st, _, _, on| st.settings.max_procs = if on { 0 } else { 4 }),
        ];
        for (why, change) in changes {
            core.update(|st| change(st, &id, &project, true));
            assert!(claim(&core, at).is_empty(), "{why}");
            assert_eq!(left(&core, &id), 1, "{why}");
            core.update(|st| change(st, &id, &project, false));
        }
        assert_eq!(claim(&core, at).len(), 1);
    }

    #[test]
    fn a_message_for_a_reset_follows_its_provider() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let at = unix_now() + 60;
        core.send_later(&id, "go on", vec![], at, Some(Provider::Codex)).unwrap();
        core.edit(&id, |t| t.provider = Provider::Claude);
        assert!(claim(&core, at).is_empty());
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!(st.held(t, &t.later[0], at).as_deref(), Some("Was for Codex"));
        }
        core.edit(&id, |t| t.provider = Provider::Codex);
        assert_eq!(claim(&core, at).len(), 1);
    }

    #[test]
    fn the_reset_is_the_one_that_really_blocks() {
        let now = unix_now();
        let mut st = State::default();
        let at = |st: &State, provider| st.reset_time(provider, now).map(|at| at - now - 60);
        assert_eq!(Provider::ALL.map(|p| at(&st, p)), [None; Provider::ALL.len()]);
        st.claude_limits = vec![("five_hour".into(), 20.0, Some(now + 3600)), ("seven_day".into(), 50.0, Some(now + 86_400))];
        assert_eq!(at(&st, Provider::Claude), Some(3600));
        st.claude_limits[0].1 = 100.0;
        assert_eq!(at(&st, Provider::Claude), Some(3600));
        st.claude_limits[1].1 = 100.0;
        assert_eq!(at(&st, Provider::Claude), Some(86_400));
        st.claude_limits = vec![("five_hour".into(), 100.0, Some(now - 5))];
        assert_eq!(at(&st, Provider::Claude), None, "a reset that has passed says nothing about the next one");
    }

    #[test]
    fn taking_one_back_gives_everything_and_undo_keeps_its_place() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let shot = dir.file("shot.png", b"image");
        let at = unix_now() + 60;
        core.send_later(&id, "look", vec![shot.clone()], at, None).unwrap();
        wait(&core, &id, "then this", 120);
        let waiting = core.lock().thread(&id).unwrap().later[0].id.clone();
        let taken = core.take_later(&id, &waiting).unwrap();
        assert_eq!((taken.1.text.as_str(), &taken.1.images), ("look", &vec![shot]));
        assert!(core.take_later(&id, &waiting).is_none());
        core.put_later(&id, taken.clone());
        core.put_later(&id, taken);
        assert_eq!(core.lock().thread(&id).unwrap().later.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["look", "then this"]);
        core.store.flush();
        assert_eq!(core.store.load().thread(&id).unwrap().later, core.lock().thread(&id).unwrap().later);
        core.update(|st| st.thread_mut(&id).unwrap().later.clear());
        assert!(serde_json::to_value(core.lock().thread(&id).unwrap()).unwrap().get("later").is_none());
    }

    #[test]
    fn undo_cannot_send_a_removed_message_in_another_project() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let to = core.open_project(&dir.0.to_string_lossy());
        wait(&core, &id, "change the config", 60);
        let waiting = core.lock().thread(&id).unwrap().later[0].id.clone();
        let taken = core.take_later(&id, &waiting).unwrap();
        core.move_thread(&id, &to).unwrap();
        core.put_later(&id, taken);
        assert_eq!(left(&core, &id), 0);
    }

    #[test]
    fn it_refuses_an_eleventh_a_past_time_an_empty_message_and_an_agents_thread() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let now = unix_now();
        assert!(core.send_later(&id, "x", vec![], now - 1, None).is_err());
        assert!(core.send_later(&id, "x", vec![], now + FURTHEST + 60, None).is_err());
        assert!(core.send_later(&id, "  ", vec![], now + 60, None).is_err());
        for n in 0..MOST {
            wait(&core, &id, &format!("message {n}"), 60);
        }
        assert_eq!(core.send_later(&id, "one more", vec![], now + 60, None), Err(FULL));
        let project = core.lock().thread(&id).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&id));
        assert!(core.send_later(&worker, "x", vec![], now + 60, None).is_err());
    }

    #[test]
    fn a_thread_with_a_waiting_message_is_settled_only_by_the_person() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| (t.turn, t.last_active) = (1, 1));
        let at = wait(&core, &id, "run the tests", 60);
        assert!(core.settle_finished(None).is_empty() && !core.fold_thread(&id, Some(7)));
        assert!(core.set_settled(&id, true));
        assert_eq!(claim(&core, at).len(), 1);
        assert!(!core.lock().thread(&id).unwrap().settled, "sending brings it back");
    }
}

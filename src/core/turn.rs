use super::*;

impl Core {
    pub(crate) fn end_turn(self: &Arc<Self>, thread: &str, turn: u64, end: TurnEnd) {
        if self.change_turns.lock().unwrap().get(thread).is_some_and(|w| w.turn == turn && w.ending) {
            return;
        }
        if matches!(end, TurnEnd::Failed(_) | TurnEnd::SendFailed(_)) && self.closing.load(Ordering::Acquire) {
            return;
        }
        if matches!(end, TurnEnd::SendFailed(_)) && self.retried.lock().unwrap().get(thread).is_some_and(|r| r.turn == turn && r.waiting) {
            return;
        }
        if let TurnEnd::Failed(why) | TurnEnd::SendFailed(why) = &end
            && why.contains(LOST_SESSION)
            && let Some(start) = self.start_over(thread, turn)
        {
            self.kill_agent(thread);
            self.launch_turn(thread, start);
            return;
        }
        if let TurnEnd::Failed(why) | TurnEnd::SendFailed(why) = &end
            && let Some((text, images, delay)) = self.schedule_retry(thread, turn, why)
        {
            let (core, id) = (self.clone(), thread.to_string());
            std::thread::spawn(move || {
                if let Some(start) = core.await_retry(&id, turn, text, images, delay) {
                    core.launch_turn(&id, start);
                }
            });
            return;
        }
        let capture = {
            let mut windows = self.change_turns.lock().unwrap();
            match windows.get_mut(thread).filter(|w| w.turn == turn) {
                Some(window) if window.ending => return,
                Some(window) if let Some(before) = window.before.clone() => {
                    window.ending = true;
                    Some((window.dir.clone(), before))
                }
                Some(_) => {
                    windows.remove(thread);
                    None
                }
                None => None,
            }
        };
        if let Some((dir, before)) = capture {
            // The provider's stream reader must stay responsive while Git scans the checkout.
            let (core, id) = (self.clone(), thread.to_string());
            std::thread::spawn(move || {
                core.save_turn_changes(&id, turn, &dir, &before);
                core.settle_turn(&id, turn, end);
            });
        } else {
            self.settle_turn(thread, turn, end);
        }
    }

    fn find_new_repos(self: &Arc<Self>, thread: &str) {
        let main = {
            let st = self.lock();
            st.thread(thread).map(|t| st.main_project(&t.project).to_string()).filter(|main| st.holds_repos(main))
        };
        if let Some(main) = main {
            let core = self.clone();
            std::thread::spawn(move || core.find_repos(&main, false));
        }
    }

    fn settle_turn(self: &Arc<Self>, thread: &str, turn: u64, end: TurnEnd) {
        self.find_new_repos(thread);
        // The turn's retries are over: its one notice says how they ended instead of a countdown.
        let retried = {
            let mut retries = self.retried.lock().unwrap();
            if retries.get(thread).is_some_and(|r| r.turn == turn) { retries.remove(thread) } else { None }
        };
        if let Some(r) = retried {
            let backup = {
                let st = self.lock();
                st.thread(thread)
                    .filter(|t| t.items.iter().any(|i| i.id == r.notice && i.detail == OVERLOAD_NOTE))
                    .and_then(|t| t.overload.backup.as_ref())
                    .map(|(model, _)| crate::state::model_label(&st, model))
            };
            let outcome = match &end {
                TurnEnd::Completed(_) => match backup {
                    Some(model) => format!(". {model} answered on retry {}", r.tries),
                    None => format!(". Recovered on retry {}", r.tries),
                },
                TurnEnd::Failed(_) | TurnEnd::SendFailed(_) => format!(". Gave up after {} retries", r.tries),
                _ => ". Retry stopped".to_string(),
            };
            self.edit(thread, |t| {
                if let Some(i) = t.item_mut(&r.notice) {
                    end_retry_note(i, &outcome);
                }
            });
        }
        if let Some(start) = self.finish_turn(thread, turn, end) {
            self.unsettle(thread);
            self.launch_turn(thread, start);
        } else if self.lock().thread(thread).is_some_and(|t| t.turn == turn && t.harness.measuring) {
            self.unsettle(thread);
            self.measure(thread, turn);
        } else {
            self.run_checks(thread, turn);
            self.wake(thread);
        }
    }

    fn unsettle(&self, thread: &str) {
        if self.lock().settling.contains(thread) {
            self.update(|st| st.settling.remove(thread));
        }
    }

    pub(crate) fn wake(self: &Arc<Self>, thread: &str) {
        for (id, start) in self.wakes(thread) {
            self.launch_turn(&id, start);
        }
    }

    pub(crate) fn wakes(&self, thread: &str) -> Vec<(String, TurnStart)> {
        let mut woken: Vec<_> = self.wake_lead(thread).into_iter().collect();
        self.unsettle(thread);
        let callers: Vec<String> = {
            let st = self.lock();
            let chain: Vec<&str> = std::iter::successors(Some(thread), |id| st.thread(id)?.parent.as_deref()).collect();
            let waits = |t: &&Thread| !t.harness.jobs.is_empty() && (t.id == thread || t.harness.jobs.iter().any(|job| chain.contains(&job.as_str())));
            st.threads.iter().filter(waits).map(|t| t.id.clone()).collect()
        };
        woken.extend(callers.iter().filter_map(|caller| self.wake_jobs(caller)));
        woken
    }

    pub(crate) fn wake_jobs(&self, caller: &str) -> Option<(String, TurnStart)> {
        if self.lock().thread(caller)?.harness.jobs.is_empty() {
            return None;
        }
        self.ensure_loaded(caller);
        self.update(|st| {
            let t = st.thread(caller)?;
            if !t.loaded || !st.settings.auto_continue || t.busy() || !t.queue.is_empty() || t.archived || asks(&t.items) {
                return None;
            }
            if t.harness.jobs.iter().any(|job| st.working(job)) {
                return None;
            }
            let report: String = t.harness.jobs.iter().filter_map(|job| st.thread(job)).map(|c| worker_report(st, c)).collect();
            let t = st.thread_mut(caller)?;
            if t.harness.pokes >= MAX_POKES && !report.is_empty() {
                say_poked_out(t);
                self.save_thread(t);
                self.store.save_meta(st);
                return None;
            }
            t.harness.jobs.clear();
            if report.is_empty() {
                self.store.save_meta(st);
                return None;
            }
            let start = self.auto_turn(t, format!("{JOBS_DONE}{report}"));
            self.save_thread(t);
            self.store.save_meta(st);
            Some((caller.to_string(), start))
        })
    }

    pub(crate) fn wake_lead(&self, worker: &str) -> Option<(String, TurnStart)> {
        let lead = self.lock().thread(worker)?.parent.clone()?;
        self.ensure_loaded(&lead);
        self.update(|st| {
            let t = st.thread(&lead)?;
            if !t.loaded || !st.settings.auto_continue || t.busy() || !t.queue.is_empty() || t.archived {
                return None;
            }
            if t.harness.awaiting.is_empty() || st.children(&lead).any(Thread::busy) {
                return None;
            }
            let report: String = st.children(&lead).filter(|c| c.harness.unheard || t.harness.awaiting.contains(&c.id)).map(|c| worker_report(st, c)).collect();
            let t = st.thread_mut(&lead)?;
            if t.harness.pokes >= MAX_POKES {
                say_poked_out(t);
                self.save_thread(t);
                self.store.save_meta(st);
                return None;
            }
            let start = self.auto_turn(t, format!("{WORKERS_DONE}{report}"));
            self.save_thread(t);
            hear_workers(st, &lead);
            self.store.save_meta(st);
            Some((lead, start))
        })
    }

    pub(crate) fn start_over(&self, thread: &str, turn: u64) -> Option<TurnStart> {
        self.update(|st| {
            let t = st.thread_mut_if(thread, |t| t.active_turn(turn) && t.session.is_some())?;
            let notice = format!("{} could not reopen the earlier conversation, so this turn starts fresh", t.provider.short_label());
            let asked = turn_opening(&t.items).filter(|_| !t.harness.self_started);
            let request = asked
                .filter(|&at| t.status == Status::Running && !t.items[at + 1..].iter().any(|i| matches!(i.kind, Kind::Assistant | Kind::Tool | Kind::Thinking) || i.text == notice))
                .map(|at| (at, t.items[at].text.clone(), t.items[at].attachments.clone()))
                .filter(|(_, text, _)| text != "/compact" && (!t.fixing() || t.is_worker() || crate::github::has_data(text)));
            t.handoff = Some(handoff(t, request.as_ref().map(|(_, text, _)| text.as_str())));
            t.reset_context();
            t.session = None;
            let start = request.map(|(at, text, images)| {
                t.context.start = at;
                t.items.push(Item::new(Kind::Notice, notice));
                (t.provider, turn, turn_prompt(t, &text), images)
            });
            self.save_thread(t);
            self.store.save_meta(st);
            start
        })
    }

    pub(crate) fn heard(&self, lead: &str, worker: &str, turn: u64) {
        let finished = |t: &Thread| t.parent.as_deref() == Some(lead) && t.turn == turn && !t.busy();
        let owed = |st: &State| {
            st.thread(worker).is_some_and(|t| finished(t) && t.harness.unheard)
                || st.thread(worker).is_some_and(finished) && st.thread(lead).is_some_and(|t| t.harness.awaiting.iter().any(|id| id == worker))
        };
        if !owed(&self.lock()) {
            return;
        }
        self.update(|st| {
            let Some(t) = st.thread_mut_if(worker, finished) else { return };
            t.harness.unheard = false;
            if let Some(t) = st.thread_mut(lead) {
                t.harness.awaiting.retain(|id| id != worker);
            }
            self.store.save_meta(st);
        });
    }

    /// A transiently failed turn stays Running and is sent again after 5, 20, then 60 s, resuming its
    /// session; the next failure ends it as usual. An overloaded model is instead waited for, or covered
    /// by the next model down for this one turn. Returns the request to resend and the wait.
    pub(super) fn schedule_retry(&self, thread: &str, turn: u64, why: &str) -> Option<(String, Vec<String>, Duration)> {
        let now = unix_now();
        // Read before the state lock: reap_idle takes the codex slot first, then the state.
        let live = crate::mcp::CODEX_TIERS.map(|(_, class, _)| crate::codex::codex_model(self, class));
        self.update(|st| {
            let codex_reset = st.codex_limits.as_ref().filter(|l| l.used_percent >= 100.0).and_then(|l| l.resets_at);
            let copilot_reset = st.copilot.as_ref().map(|q| q.reset);
            let t = st.thread(thread).filter(|t| t.active_turn(turn) && t.status != Status::Stopping && t.context.rebuilding == 0)?;
            if self.compacting.lock().unwrap().get(thread) == Some(&turn) {
                return None;
            }
            let mut retried = self.retried.lock().unwrap();
            let (tries, soft, waits, old) = retried
                .get(thread)
                .filter(|r| r.turn == turn)
                .map_or((0, 0, 0, String::new()), |r| (r.tries, r.soft, r.waits, r.notice.clone()));
            let busy = overloaded(why);
            let held = t.overload.backup.clone();
            let next = (busy && held.is_none() && st.settings.overload_backup)
                .then(|| {
                    let listed = provider::Listed { codex_live: &live, codex: &st.codex_models, agy: &st.agy_models };
                    provider::backup_model(t.provider, &t.model, &st.settings, listed)
                })
                .flatten();
            let delay = if next.is_some() {
                0
            } else if busy {
                (waits < OVERLOAD_WAITS).then_some(OVERLOAD_WAIT)?
            } else {
                let reset = provider::reset_at(t.provider, why, now, codex_reset, copilot_reset);
                *transient(why, reset.map(|at| at - now)).then(|| RETRY_DELAYS.get(soft)).flatten()?
            };
            let asked = t.items.iter().rposition(|i| i.kind == Kind::User && i.detail != STEER_DETAIL)?;
            let produced = t.harness.self_started || t.session.is_some() && t.items[asked..].iter().any(|i| matches!(i.kind, Kind::Assistant | Kind::Tool | Kind::Thinking));
            let (text, images) = if produced {
                ("Continue where you left off.".to_string(), vec![])
            } else {
                (turn_prompt(t, &t.items[asked].text), t.items[asked].attachments.clone())
            };
            let label = |model: &str| match model {
                "default" => t.provider.short_label().to_string(),
                model => crate::state::model_label(st, model),
            };
            let (note, detail) = match (&next, &held) {
                (Some((backup, _)), _) => (format!("{} is overloaded. {} is answering this turn.", label(&t.model), label(backup)), BACKUP_NOTE),
                (None, Some((backup, _))) if busy => {
                    (format!("{} and {} are both overloaded. Trying again in {delay} s.", label(&t.model), label(backup)), OVERLOAD_NOTE)
                }
                (None, None) if busy => (format!("{} is overloaded. Trying again in {delay} s.", label(&t.model)), OVERLOAD_NOTE),
                _ => {
                    let short = truncate(why.lines().next().unwrap_or_default(), 160).replace(". Send again to continue", "");
                    (format!("{} error: {short}. Retrying in {delay} s ({}/{})", t.provider.short_label(), soft + 1, RETRY_DELAYS.len()), "")
                }
            };
            let overload = Overload {
                waiting: (busy && next.is_none()).then_some(if held.is_some() { OverloadWait::Both } else { OverloadWait::Model }),
                backup: next.clone().or(held),
            };
            let t = st.thread_mut(thread).unwrap();
            // The failed attempt's steps and approvals are over; the retry starts its own.
            finish_thread(t);
            t.status = Status::Running;
            t.overload = overload;
            self.kill_agent(thread);
            // The line saying which backup answered stays; a later unrelated retry gets its own.
            let notice = match t.item_mut(&old).filter(|i| i.detail != BACKUP_NOTE || !detail.is_empty()) {
                Some(i) => {
                    (i.text, i.detail) = (note, detail.into());
                    old
                }
                None => {
                    let mut i = Item::new(Kind::Notice, note);
                    i.detail = detail.into();
                    let id = i.id.clone();
                    t.items.push(i);
                    id
                }
            };
            let retry = Retry {
                turn,
                tries: tries + 1,
                soft: soft + usize::from(!busy),
                waits: waits + usize::from(busy && next.is_none()),
                notice,
                waiting: true,
            };
            retried.insert(thread.to_string(), retry);
            self.save_thread(t);
            self.log_event("retry", thread, json!({"turn": turn, "try": tries + 1, "delay_s": delay, "overloaded": busy, "backup": next.map(|b| b.0)}));
            Some((text, images, Duration::from_secs(delay)))
        })
    }

    pub fn retry_now(&self, thread: &str) {
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                t.overload.waiting = None;
            }
        });
    }

    /// Sleep out the backoff; a Stop, cancel or new message in the meantime wakes this at once and ends or drops the retry.
    pub(super) fn await_retry(self: &Arc<Self>, thread: &str, turn: u64, text: String, images: Vec<String>, delay: Duration) -> Option<TurnStart> {
        let held = delay == Duration::from_secs(OVERLOAD_WAIT);
        self.wait_until(delay, |st| {
            !st.thread(thread).is_some_and(|t| t.active_turn(turn) && t.status == Status::Running && (!held || t.overload.waiting.is_some()))
        });
        self.retry_now(thread);
        let (provider, status) = {
            let st = self.lock();
            // Under the state lock, so a send after this queues behind the retry instead of replacing it.
            if let Some(r) = self.retried.lock().unwrap().get_mut(thread).filter(|r| r.turn == turn) {
                r.waiting = false;
            }
            st.thread(thread).filter(|t| t.active_turn(turn)).map(|t| (t.provider, t.status))?
        };
        match status {
            Status::Running => Some((provider, turn, text, images)),
            Status::Stopping => {
                self.end_turn(thread, turn, TurnEnd::Stopped(None));
                None
            }
            _ => None,
        }
    }

    pub(super) fn finish_turn(&self, thread: &str, turn: u64, end: TurnEnd) -> Option<TurnStart> {
        let focus = self.focus.lock().unwrap().clone();
        // Read before the state lock: reap_idle takes the codex slot first, then the state.
        let live = crate::mcp::CODEX_TIERS.map(|(_, class, _)| crate::codex::codex_model(self, class));
        self.update(|st| {
            if !st.thread(thread).is_some_and(|t| t.active_turn(turn)) {
                return None;
            }
            if st.thread(thread).is_some_and(|t| t.parent.is_some()) {
                st.settling.insert(thread.to_string());
            }
            // Codex collaborators are only reported while their lead's turn runs, and Copilot's end with its process.
            if let Some(t) = st.thread_mut(thread).filter(|t| matches!(t.provider, Provider::Codex | Provider::Copilot)) {
                t.stop_helpers();
            }
            let settings = st.settings.clone();
            let copilot_ready = crate::copilot::available(st);
            let codex_on = settings.codex.enabled;
            let codex_reset = st.codex_limits.as_ref().and_then(|l| l.resets_at);
            let copilot_reset = st.copilot.as_ref().map(|q| q.reset);
            let listed = if codex_on { st.codex_models.clone() } else { vec![] };
            let agy_listed = if settings.agy.enabled { st.agy_models.clone() } else { vec![] };
            let task_routing = settings.task_routing || st.thread(thread).is_some_and(|t| t.auto);
            let auto_next = st.thread(thread).and_then(|t| super::auto_next(st, t));
            let checks = st.thread(thread).and_then(|t| super::checks::plan(st, t));
            let mut codex_spent = false;
            let busy_workers: Vec<String> = st.children(thread).filter(|c| c.busy()).map(|c| c.id.clone()).collect();
            let (children_busy, auto_continue) = (!busy_workers.is_empty(), settings.auto_continue);
            let low_plan = st.thread(thread).is_some_and(|t| {
                !(t.provider == Provider::Copilot && crate::copilot::may_overspend(st)) && crate::ui::plan_limits(st, t.provider).iter().any(|(_, remaining, _)| remaining.is_some_and(|n| n <= 10.0))
            });
            // Workers a self-started turn's lead was still waiting on that have finished since.
            let waited = st.thread(thread).map(|t| t.harness.awaiting.clone()).unwrap_or_default();
            let (main, note) = super::project_place(st, thread);
            let unheard: String =
                st.children(thread).filter(|c| !c.busy() && (c.harness.unheard || waited.contains(&c.id))).map(|c| worker_report(st, c)).collect();
            let owed = st.thread(thread).filter(|t| !t.harness.task.is_empty()).and_then(|t| st.thread(t.parent.as_deref()?)).is_some_and(|lead| {
                lead.busy() && lead.status != Status::Stopping || lead.harness.awaiting.iter().any(|id| id == thread)
            });
            let mut reported = false;
            let t = st.thread_mut(thread).unwrap();
            // A provider may report completion while the MCP response is still being written.
            // Its stop acknowledgement or the existing stop timeout finishes the rebuild after the reply.
            if t.context.rebuilding > 0 && t.status != Status::Stopping {
                return None;
            }
            let end = if t.status == Status::Stopping {
                match end {
                    TurnEnd::Completed(text) => TurnEnd::Stopped(text),
                    TurnEnd::Failed(_) => TurnEnd::Stopped(None),
                    TurnEnd::SendFailed(_) => return None,
                    other => other,
                }
            } else {
                end
            };
            let compacted = {
                let mut compacting = self.compacting.lock().unwrap();
                compacting.get(thread) == Some(&turn) && compacting.remove(thread).is_some()
            };
            // A failed compaction must not swallow the user's message waiting in the queue.
            let end = match end {
                TurnEnd::Failed(why) | TurnEnd::SendFailed(why) if compacted && !t.worktree_pending => {
                    t.items.push(Item::new(Kind::Notice, format!("Compaction failed: {why}")));
                    TurnEnd::Completed(None)
                }
                other => other,
            };
            let (ms, tin, tout, tcached, writes) = match self.started.lock().unwrap().remove(thread).filter(|(n, ..)| *n == turn) {
                Some((_, at, u, _)) => (
                    at.elapsed().as_millis() as u64,
                    t.usage.input.saturating_sub(u.input),
                    t.usage.output.saturating_sub(u.output),
                    t.usage.cached.saturating_sub(u.cached),
                    t.usage.claude_cache_writes.saturating_sub(u.claude_cache_writes),
                ),
                None => (0, 0, 0, 0, 0),
            };
            if ms > 0 {
                t.turn_ms = ms;
            }
            if tin + tout + tcached > 0 {
                self.last_turn.lock().unwrap().insert(thread.to_string(), (tin, tcached, tout));
            }
            // A compaction rebuilds the prompt on purpose, so its turn neither warns nor sets the baseline.
            if !compacted {
                let mut hits = self.cache_hit.lock().unwrap();
                let (pct, missed) = cache_share(hits.get(thread).copied(), tin, tcached);
                if let Some(missed) = missed {
                    t.items.push(Item::new(Kind::Notice, format!("Prompt cache missed: {}k tokens re-read at full price", missed / 1000)));
                    self.log_event("cache_miss", thread, json!({"turn": turn, "tokens": missed, "pct": pct, "prev_pct": hits.get(thread)}));
                }
                if let Some(pct) = pct {
                    hits.insert(thread.to_string(), pct);
                }
            }
            t.unread = t.parent.is_none() && !t.is_side_chat() && !compacted;
            let (trail, spike) = if compacted { Default::default() } else { confidence(&t.items[turn_opening(&t.items).map_or(0, |n| n + 1)..]) };
            let run = json!({
                "turn": turn, "end": end.kind(), "worker": t.is_worker(), "provider": t.provider.name(), "model": t.run_model(),
                "effort": t.run_effort(), "tier": t.tier, "tokens_in": tin, "tokens_cached": tcached, "tokens_out": tout, "duration_ms": ms,
                "claude_cache_writes": writes,
                "confidence_first": trail.first(), "confidence_last": trail.last(), "spiked": spike.is_some(),
            });
            self.log_event("turn_end", thread, run);
            self.plan_ran(t.provider, thread);
            // Record finished initial worker turns for failure hints and adaptive routing (skip transient/quota outages).
            let worker_traj = (!compacted && !t.fixing() && t.is_worker() && t.turn == 1).then(|| {
                let tier = t.tier.clone().unwrap_or_default();
                let (ok, failure) = match &end {
                    TurnEnd::Completed(_) => (true, String::new()),
                    TurnEnd::Failed(why) | TurnEnd::SendFailed(why) if !transient(why, None) && !setup_failure(why) => (false, why.clone()),
                    _ => return None,
                };
                Some((
                    main.clone(),
                    crate::memory::Trajectory {
                        task: t.harness.task.clone(),
                        tier,
                        provider: t.provider.name().to_string(),
                        ok,
                        spiked: spike.is_some(),
                        confidence_first: trail.first().copied(),
                        confidence_last: trail.last().copied(),
                        duration_ms: ms,
                        tokens_in: tin,
                        tokens_cached: tcached,
                        tokens_out: tout,
                        touched: t.touched_paths.iter().take(12).cloned().collect(),
                        failure,
                        ts: unix_now(),
                        worker: t.id.clone(),
                        passed: None,
                    },
                ))
            }).flatten();
            // Recorded under the state lock, so a woken lead can judge the run at once.
            if let Some((project, traj)) = worker_traj {
                self.memory.record_trajectory(&self.store, &project, traj);
            }
            // A compaction turn has no replies of its own, so the trail stays the last real turn's.
            if !compacted {
                (t.harness.confidence, t.harness.spiked) = (trail, spike.is_some());
            }
            self.saved.lock().unwrap().remove(thread);
            let asking = t.items.iter().any(|i| matches!(i.kind, Kind::Approval { answer: None, .. }));
            finish_thread(t);
            if matches!(end, TurnEnd::Failed(_) | TurnEnd::SendFailed(_) | TurnEnd::StopTimedOut) {
                self.kill_agent(thread);
            }
            let rebuilding = std::mem::take(&mut t.context.rebuilding);
            t.harness.checking = None;
            let start = match end {
                TurnEnd::Stopped(_) | TurnEnd::StopTimedOut if rebuilding > 0 && t.status == Status::Stopping => {
                    self.kill_agent(thread);
                    t.handoff = Some(rebuilt_context(t));
                    t.session = None;
                    t.context_tokens = 0;
                    t.items.push(Item::new(Kind::Notice, format!("Context rebuilt by the agent: {rebuilding} events collapsed")));
                    let prompt = turn_prompt(t, "Continue the task from where you left off.");
                    let start = start_turn(t, prompt);
                    self.log_turn_start(t, false);
                    Some(start)
                }
                TurnEnd::Completed(text) => {
                    if !compacted {
                        t.handoff = None;
                    }
                    if t.rebrief.is_some_and(|at| at < turn) && !turn_opening(&t.items).is_some_and(|at| t.items[at].text.starts_with('/')) {
                        t.rebrief = None;
                    }
                    t.status = Status::Idle;
                    t.last_turn_stopped = false;
                    // A worker's answer outlives the compaction turn that follows it.
                    t.final_text = if compacted && text.is_none() { t.final_text.take() } else { text.map(|s| truncate(&s, FINAL_CAP)) };
                    if t.queue.is_empty() {
                        if asks(&t.items) {
                            t.harness.awaiting.clear();
                        } else {
                            t.harness.awaiting.retain(|id| !busy_workers.contains(id));
                            t.harness.awaiting.extend(busy_workers);
                        }
                        // A compaction that just finished still owes the turn before it its follow-up.
                        let next = if asking || rebuilding > 0 { FollowUp::None } else { follow_up(t, children_busy, auto_continue, unix_now()) };
                        let next = if low_plan && matches!(next, FollowUp::Until { .. }) {
                            FollowUp::EndUntil("Stopped working: plan has 10% or less left".into())
                        } else if low_plan && matches!(next, FollowUp::Measure) && t.harness.goal.as_ref().is_some_and(|g| g.cmd == REVIEW) {
                            t.harness.goal = None;
                            FollowUp::Stop("Stopped working: plan has 10% or less left".into())
                        } else {
                            next
                        };
                        let report = !unheard.is_empty() && !children_busy && !asking && !asks(&t.items) && auto_continue;
                        reported = report && t.harness.pokes < MAX_POKES;
                        let start = if reported {
                            Some(self.auto_turn(t, format!("{WORKERS_DONE}{unheard}")))
                        } else {
                            let start = self.follow(t, next);
                            if report && start.is_none() && !t.harness.measuring {
                                say_poked_out(t);
                            }
                            start
                        };
                        // A worker nobody is watching frees its process; the next send resumes it.
                        if start.is_none()
                            && !t.has_running_helpers()
                            && t.is_worker()
                            && t.provider == Provider::Claude
                            && t.session.is_some()
                            && focus.as_deref() != Some(thread)
                        {
                            let mut processes = self.claude.lock().unwrap();
                            if processes.get(thread).is_some_and(|p| !p.has_background())
                                && let Some(proc) = processes.remove(thread)
                            {
                                kill_group(proc.pid);
                            }
                        }
                        if start.is_none() && !asking && !asks(&t.items) && !children_busy && rebuilding == 0 && !compacted && !t.harness.measuring {
                            (t.harness.checking, t.harness.once) = (checks, None);
                        }
                        start
                    } else {
                        let (text, images) = t.queue_take(0);
                        let scheduled = t.harness.runs.iter().any(|r| r.phase == RunPhase::Waiting && r.prompt == text);
                        if scheduled && t.options.remove(crate::options::ULTRACODE).is_some() {
                            self.kill_agent(thread);
                        }
                        let from_captain = text.starts_with(super::JOB_PREFIX);
                        let why = self.auto_apply(t, auto_next);
                        let start = self.start_request(t, (&main, note), text, images);
                        t.interactive_turn = (!scheduled && !from_captain).then_some(t.turn);
                        super::set_why(t, why);
                        t.items.last_mut().unwrap().promoted_turn = Some(t.turn);
                        Some(start)
                    }
                }
                // Ordered provider auto-switch along `settings.provider_order`:
                // tries each enabled fallback once (no ping-pong) when usage runs out or when
                // auto_switch is enabled and a worker/thread hits a usage limit.
                TurnEnd::Failed(why) | TurnEnd::SendFailed(why)
                    if t.captain.as_ref().map_or(settings.auto_switch || (t.auto && settings.auto_move != AutoMove::Ask) || (t.is_worker() && task_routing && t.routed_note.is_none()), |c| c.switch)
                        && (if t.provider == Provider::Copilot { why == crate::copilot::EXHAUSTED } else { usage_spent(&why) })
                        && settings.fallback_providers(t.provider, &t.tried_providers).iter().any(|p| (*p != Provider::Copilot || copilot_ready) && !(t.auto && settings.auto_skip.contains(p))) =>
                {
                    let from = t.provider;
                    if from == Provider::Codex {
                        codex_spent = true;
                    }
                    if !t.tried_providers.contains(&from) {
                        t.tried_providers.push(from);
                    }
                    let next = settings.fallback_providers(from, &t.tried_providers).into_iter().find(|p| (*p != Provider::Copilot || copilot_ready) && !(t.auto && settings.auto_skip.contains(p))).expect("checked above");
                    let tier = t.tier.as_deref().unwrap_or(crate::mcp::DEFAULT_TIER);
                    let listed = provider::Listed { codex_live: &live, codex: &listed, agy: &agy_listed };
                    let (model, effort) = provider::fallback_model(next, task_routing || t.is_worker(), tier, &settings, listed);
                    let (task, images) = unfinished_request(t).unwrap_or_default();
                    t.handoff = Some(handoff(t, Some(&task)));
                    t.reset_context();
                    t.context_window = 0;
                    t.items.push(Item::new(Kind::Notice, format!("{}{LIMIT_MOVE}{}", from.short_label(), next.short_label())));
                    t.routed_note = Some(format!("{} hit its usage limit; moved to {}", from.short_label(), next.short_label()));
                    t.provider = next;
                    t.model = model;
                    t.effort = Some(effort);
                    t.options.clear();
                    t.harness.routed = None;
                    t.session = None;
                    let start = begin_turn_with(t, task, images);
                    self.log_turn_start(t, false);
                    Some(start)
                }
                TurnEnd::Failed(why) | TurnEnd::SendFailed(why) => {
                    t.status = Status::Failed;
                    t.final_text = Some(truncate(&why, FINAL_CAP));
                    let now = unix_now();
                    let reset = usage_spent(&why).then(|| provider::resume_at(t.provider, &why, now, codex_reset, copilot_reset)).flatten();
                    if let Some(at) = reset
                        && !t.is_worker()
                        && !t.archived
                        && t.captain.as_ref().is_none_or(|c| c.resume)
                        && let Some((task, _)) = unfinished_request(t)
                    {
                        (t.resume_at, t.resume_text) = (Some(at), Some(task));
                        t.items.push(Item::new(Kind::Notice, format!("Resumes at {}", reset_label(at))));
                    }
                    t.items.push(Item::new(Kind::Notice, why));
                    None
                }
                TurnEnd::Stopped(_) | TurnEnd::StopTimedOut => {
                    t.status = Status::Idle;
                    t.last_turn_stopped = true;
                    t.final_text = if let TurnEnd::Stopped(text) = end { text.map(|s| truncate(&s, FINAL_CAP)) } else { None };
                    t.items.push(Item::new(Kind::Notice, "Stopped"));
                    None
                }
            };
            t.harness.unheard |= owed && start.is_none();
            self.save_thread(t);
            if reported {
                hear_workers(st, thread);
            }
            if codex_spent {
                st.codex_limits = Some(Limits { used_percent: 100.0, ..st.codex_limits.clone().unwrap_or_default() });
            }
            self.store.save_meta(st);
            start
        })
    }
}

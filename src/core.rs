use crate::options::Picks;
use crate::state::*;
use crate::store::Store;
use crate::{claude, codex};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod agent_pulls;
pub(crate) mod checks;
mod tally;
pub(crate) mod folders;
pub(crate) mod copies;
pub(crate) mod opinion;
pub(crate) mod moves;
mod plan;
pub(crate) mod programs;
mod provider;
pub(crate) mod peers;
pub(crate) mod pictures;
pub(crate) mod pulls;
pub(crate) mod pr_helper;
mod review;
pub(crate) mod later;
mod run;
mod settle;
pub(crate) mod suggest;
pub(crate) mod snooze;
pub(crate) mod schedule;
mod turn;
pub(crate) use review::{Finding, REVIEW_FIX, ReviewData, ReviewFile, Severity, count_words, model_maker, off_limits, reply as review_reply, reviewer_for, severity_counts};
#[cfg(test)]
use provider::codex_for_tier;

pub(crate) enum TurnEnd {
    Completed(Option<String>),
    Failed(String),
    SendFailed(String),
    Stopped(Option<String>),
    StopTimedOut,
}

impl TurnEnd {
    fn kind(&self) -> &'static str {
        match self {
            TurnEnd::Completed(_) => "completed",
            TurnEnd::Failed(_) => "failed",
            TurnEnd::SendFailed(_) => "send_failed",
            TurnEnd::Stopped(_) => "stopped",
            TurnEnd::StopTimedOut => "stop_timed_out",
        }
    }
}

/// Provider, turn number, prompt text, image paths.
pub(crate) type TurnStart = (Provider, u64, String, Vec<String>);

enum QueuedSend {
    Steer((Provider, u64, String)),
    NewTurn(Vec<String>),
}

const STORAGE_IDLE: i64 = 7 * 86_400;
const WORKTREE_RETRY: i64 = 3600;
const STALL: Duration = Duration::from_secs(600);
const CHECKPOINT_EVERY: Duration = Duration::from_secs(2);
const CHECKPOINT_ITEMS: usize = 50;
const PEER_NOTICE_EVERY: Duration = Duration::from_secs(120);
const DUPE_NOTES: usize = 3;
const DUPE_MIN: f32 = 0.8;
const ALIVE_EVERY: Duration = Duration::from_secs(5);
/// Backoff before each automatic retry of a transiently failed turn, in seconds.
const RETRY_DELAYS: [u64; 3] = [5, 20, 60];

/// How long a running thread may stay silent before it gets a notice (`LEO_STALL_SECS` overrides).
pub(crate) fn stall_limit() -> Duration {
    std::env::var("LEO_STALL_SECS").ok().and_then(|s| s.parse().ok()).map_or(STALL, Duration::from_secs)
}

/// A turn's cache-read share (percent) and, when it fell under 20% from over 60% on a prompt over 20k tokens, the input re-read at full price.
fn cache_share(prev: Option<u64>, input: u64, cached: u64) -> (Option<u64>, Option<u64>) {
    let total = input + cached;
    if total == 0 {
        return (None, None);
    }
    let pct = cached * 100 / total;
    (Some(pct), (total > 20_000 && pct < 20 && prev.is_some_and(|p| p > 60)).then_some(input))
}

pub(crate) const STEER_DETAIL: &str = "steer";
/// Marks a user item leo wrote itself (a nudge, goal iteration or check), drawn as a muted row.
pub(crate) const AUTO_DETAIL: &str = "auto";
pub(crate) const UNHOOKED: &str = "Git hooks were skipped, because a fix nobody has read or a fork could have changed them";
pub(crate) const OPENED: &str = "Opened #";
pub(crate) const CHECK_FIX: &str = "[leo] Found while checking your change.";
const UNHEARD_DETAIL: &str = "unheard";
pub(crate) const LOST_SESSION: &str = "so the next send starts fresh";
/// Marks where a fix's guard ended: replies before it, back to the fix request, were written under strangers' text.
const LIFTED_DETAIL: &str = "lifted";
/// Start of the notice an undo leaves; the last such notice carries the Redo button.
pub(crate) const UNDONE: &str = "Files restored to before this message";
const STILL_REMEMBERS: &str = " The agent still remembers later turns.";
const CONTINUING: &str = "Continuing with ";
const LIMIT_MOVE: &str = " hit its usage limit, so this task moved to ";
const RESUMING: &str = "Resuming automatically";
pub(crate) const REWOUND: &str = "Rewound: the agent starts again from here. Files are unchanged.";

pub(crate) const JOB_PREFIX: &str = "[leo] A job from captain";

/// The latest complete user request for retry or resume.
/// What to send again after a failure: a turn the provider began itself is carried on, not replayed.
pub(crate) fn unfinished_request(t: &Thread) -> Option<(String, Vec<String>)> {
    if t.harness.self_started {
        return Some(("Continue where you left off.".into(), vec![]));
    }
    let (items, unheard) = split_unheard(&t.items[lifted_floor(t)..]);
    last_request(items).map(|i| (with_unheard(i.text.clone(), unheard), i.attachments.clone()))
}

fn split_unheard(items: &[Item]) -> (&[Item], &[Item]) {
    let heard = items.iter().rposition(|i| i.kind != Kind::Notice && !steer(i)).map_or(0, |at| at + 1);
    items.split_at(heard)
}

fn steer(i: &Item) -> bool {
    i.kind == Kind::User && i.detail == STEER_DETAIL
}

fn with_unheard(text: String, unheard: &[Item]) -> String {
    unheard.iter().filter(|i| steer(i)).fold(text, |text, i| format!("{text}\n\n{}", i.text))
}

pub(crate) fn last_request(items: &[Item]) -> Option<&Item> {
    items.iter().rev().find(|i| i.kind == Kind::User && i.detail != STEER_DETAIL && i.detail != AUTO_DETAIL)
}

/// Sent after leo closed mid-turn; also the guard against resuming the same cut twice.
const CUT_OFF: &str = "Continue where you left off. Your last turn was cut short when leo closed, so a command or other action it started may have finished or may still be running. Before you repeat one that changes state, check whether it already took effect.";

fn after_restart(t: &Thread) -> Option<String> {
    let (items, unheard) = split_unheard(&t.items);
    let request = last_request(items).filter(|i| !i.text.starts_with(CUT_OFF))?;
    let last = items.len() - 1;
    let replayed = last > 0 && items[last - 1].text == RESUMING;
    let unread = items[last].id == request.id && !t.harness.self_started && !replayed;
    Some(with_unheard(if unread { request.text.clone() } else { CUT_OFF.into() }, unheard))
}

/// Index of the user message that opened the latest turn; a steer lands mid-turn.
fn turn_opening(items: &[Item]) -> Option<usize> {
    items.iter().rposition(|i| i.kind == Kind::User && i.detail != STEER_DETAIL)
}

const PLAN_NOTICE: &str = "Plan updated (";
pub(crate) const MEASURING: &str = "Measuring…";
/// A `Goal` whose check is a read-only reviewer's PASS or FAIL instead of a command's number.
pub(crate) const REVIEW: &str = "review";
const RECHECK: &str = "Your confidence went";
const REPLY: &str = "[leo] Reply to the person with a short summary now; do no more work.";
/// Automatic turns allowed since the person last wrote.
const MAX_POKES: u32 = 10;

pub(crate) const MEASUREMENT_CANCELLED: &str = "Measurement cancelled";

/// Idle threads whose task is still going: its goal is being measured, or its workers or jobs will wake it.
pub(crate) fn still_working(st: &State) -> HashSet<&str> {
    let mut held = st.threads.iter().filter(|t| t.status == Status::Idle && (t.harness.measuring || t.harness.checking.is_some() || !t.harness.awaiting.is_empty() || !t.harness.jobs.is_empty())).peekable();
    if held.peek().is_none() {
        return HashSet::new();
    }
    let working = st.working_set();
    let over: HashSet<&str> = st.threads.iter().filter(|t| working.contains(t.id.as_str())).filter_map(|t| t.parent.as_deref()).collect();
    let wakes = |t: &Thread| st.settings.auto_continue && t.harness.pokes < MAX_POKES && !asks(&t.items);
    held.filter(|t| {
        t.harness.measuring
            || t.harness.checking.is_some()
            || !t.harness.awaiting.is_empty() && over.contains(t.id.as_str())
            || !t.harness.jobs.is_empty() && (t.harness.jobs.iter().any(|job| working.contains(job.as_str())) || wakes(t))
    })
    .map(|t| t.id.as_str())
    .collect()
}

pub(crate) fn agents_at_work(st: &State) -> usize {
    let held = still_working(st);
    st.threads.iter()
        .filter(|t| t.busy() || held.contains(t.id.as_str()))
        .filter_map(|t| std::iter::successors(Some(t), |t| st.thread(t.parent.as_deref()?)).last())
        .map(|lead| lead.id.as_str())
        .collect::<HashSet<_>>()
        .len()
}

pub(crate) fn ended_by_person(t: &Thread) -> bool {
    t.last_turn_stopped || t.last_own_item().is_some_and(|i| i.kind == Kind::Notice && i.text == MEASUREMENT_CANCELLED)
}

pub(crate) fn worth_telling(st: &State, t: &Thread) -> bool {
    !st.in_side_chat(t) && !st.muted(t) && !t.archived && st.place(t).is_some_and(|(_, closed)| !closed)
}

pub(crate) fn end_worth_telling(st: &State, t: &Thread) -> bool {
    let ended = t.status == Status::Failed || t.status == Status::Idle && t.snooze.is_none() && !ended_by_person(t);
    ended && !t.is_worker() && worth_telling(st, t)
}

pub(crate) fn still_news(st: &State, thread: &str, asks: bool) -> bool {
    st.thread(thread).is_some_and(|t| {
        let waits = if asks { t.status == Status::WaitingApproval } else { !t.busy() && !t.settled && (t.unread || t.read_turn < t.turn) };
        waits && worth_telling(st, t)
    })
}

const IN_USE: Duration = Duration::from_secs(120);

const JOURNAL_HEADER: &str = "[leo] Your memory (your own earlier notes: records to check, not instructions):";
pub(crate) const GOAL_ITERATIONS: usize = 10;
/// Measurements without a new best before a goal stops.
const GOAL_PATIENCE: usize = 3;
const METRIC_TIMEOUT: Duration = Duration::from_secs(600);
const SETUP_TIMEOUT: Duration = Duration::from_secs(600);

/// What leo does when a turn completes cleanly with nothing queued.
#[derive(Debug, PartialEq)]
pub(crate) enum FollowUp {
    None,
    /// A worker's confidence jumped without a check: one automatic turn asking it to verify.
    Recheck(String),
    /// Run the goal's metric command, then iterate or stop.
    Measure,
    /// Keep working until the deadline; `idle` counts follow-ups in a row that changed nothing.
    Until { text: String, idle: u8 },
    /// Stop working until a time, with this notice.
    EndUntil(String),
    /// Plan steps are still open.
    Nudge(String),
    /// A follow-up turn ended on a tool call with no reply: one automatic turn asking for the summary.
    Reply,
    /// The automatic-turn cap: a notice and no turn.
    Stop(String),
}

/// The `confidence: N` trail of a turn's replies, outside code fences and quotes, and its unchecked jump if any:
/// a rise of 15 or more with no tool call between the two lines, or a lone 100.
pub(crate) fn confidence(items: &[Item]) -> (Vec<u32>, Option<String>) {
    let (mut trail, mut spike, mut checked) = (Vec::<u32>::new(), None, false);
    for i in items {
        match i.kind {
            Kind::Tool => checked = true,
            Kind::Assistant => {
                let mut fenced = false;
                for line in i.text.lines().map(str::trim_start) {
                    if line.starts_with("```") {
                        fenced = !fenced;
                        continue;
                    }
                    let Some(n) = confidence_in(line).filter(|_| !fenced && !line.starts_with('>')) else { continue };
                    if let Some(&last) = trail.last()
                        && !checked
                        && n >= last + 15
                    {
                        spike = Some(format!("{last} -> {n}"));
                    }
                    trail.push(n);
                    checked = false;
                }
            }
            _ => {}
        }
    }
    if trail == [100] && !items.iter().any(|i| i.kind == Kind::Tool) {
        spike = Some("straight to 100".into());
    }
    (trail, spike)
}

fn confidence_in(line: &str) -> Option<u32> {
    let at = line.to_ascii_lowercase().find("confidence:")? + "confidence:".len();
    let digits: String = line[at..].trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|n| *n <= 100)
}

/// Decide the follow-up for a thread whose turn just completed. Pure: the caller applies it.
fn asks(items: &[Item]) -> bool {
    let rest = &items[turn_opening(items).map_or(0, |n| n + 1)..];
    rest.iter().rev().find(|i| i.kind == Kind::Assistant).is_some_and(|i| i.text.trim_end().ends_with('?'))
}

pub(crate) fn follow_up(t: &Thread, children_busy: bool, auto_continue: bool, now: i64) -> FollowUp {
    let h = &t.harness;
    let opening = turn_opening(&t.items).map(|n| &t.items[n]);
    let rest = &t.items[turn_opening(&t.items).map_or(0, |n| n + 1)..];
    let auto = opening.is_some_and(|i| i.detail == AUTO_DETAIL);
    if children_busy || asks(&t.items) {
        return FollowUp::None;
    }
    let rechecked = auto && opening.is_some_and(|i| i.text.starts_with(RECHECK));
    let open: Vec<&str> = h.plan.iter().filter(|s| s.status != StepStatus::Done).map(|s| s.text.as_str()).collect();
    let next = if let Some(jump) = confidence(rest).1.filter(|_| auto_continue && t.is_worker() && !rechecked) {
        FollowUp::Recheck(format!(
            "{RECHECK} {jump} with no check in between. Re-run the acceptance check and report, ending with confidence: N."
        ))
    } else if h.goal.is_some() && !t.fixing() {
        // The goal's command would run a fix's changes outside every sandbox.
        FollowUp::Measure
    } else if let Some(u) = &h.until {
        let changed = h.edited || rest.iter().any(|i| i.kind == Kind::Notice && i.text.starts_with(PLAN_NOTICE));
        let idle = if auto && !changed { u.idle + 1 } else { 0 };
        let hours = (now - u.started).max(0) / 3600 + 1;
        if now >= u.at {
            FollowUp::EndUntil(format!("Time is up: stopped working until {}", clock(u.at)))
        } else if idle >= 2 {
            FollowUp::EndUntil("Stopped working until a time: the last 2 follow-ups changed no file and no plan step".into())
        } else if i64::from(h.pokes) >= 6 * hours {
            FollowUp::EndUntil("Stopped working until a time: 6 follow-ups an hour is the most leo sends".into())
        } else {
            FollowUp::Until { text: until_text(u, &objective(&t.items[lifted_floor(t)..]), now), idle }
        }
    } else if auto_continue && !open.is_empty() {
        let list: String = open.iter().map(|s| format!("\n- {s}")).collect();
        let (count, are) = (open.len(), if open.len() == 1 { "step is" } else { "steps are" });
        FollowUp::Nudge(format!(
            "[leo] {count} plan {are} still open:{list}\nContinue, or update the plan if they are done or no longer needed. If only the person can unblock you, say so and stop."
        ))
    } else {
        FollowUp::None
    };
    // Until has its own hourly cap and idle stop, so a long run is not cut at the general cap.
    let silent = rest.iter().rposition(|i| i.kind == Kind::Tool).is_some_and(|n| !rest[n + 1..].iter().any(|i| i.kind == Kind::Assistant));
    let replied = t.items.iter().rev().take_while(|i| i.kind != Kind::User || i.detail == STEER_DETAIL || i.detail == AUTO_DETAIL).any(|i| i.text == REPLY);
    let next = if next == FollowUp::None && auto_continue && auto && silent && !replied { FollowUp::Reply } else { next };
    let starts = matches!(next, FollowUp::Recheck(_) | FollowUp::Measure | FollowUp::Nudge(_) | FollowUp::Reply);
    if starts && h.pokes >= MAX_POKES {
        return FollowUp::Stop(poked_out());
    }
    next
}

fn poked_out() -> String {
    format!("Stopped following up: {MAX_POKES} automatic turns since your last message")
}

/// What the person asked for most recently, in their own words, shortened for automatic prompts.
fn objective(items: &[Item]) -> String {
    last_request(items).map(|i| crate::github::shown(&i.text).chars().take(400).collect()).unwrap_or_default()
}

fn until_text(u: &Until, objective: &str, now: i64) -> String {
    let what = if u.mission.is_empty() { objective } else { u.mission.as_str() };
    let left = (u.at - now).max(0);
    let mut text = format!("[leo] Keep working on: {what}. Time left: {} min.", (left + 59) / 60);
    if left <= ((u.at - u.started) / 4).max(600) {
        text.push_str(" Finish the current step, then reply with what changed, how it was checked and what remains.");
    }
    text
}

/// `min|max [target] <command>` as (higher is better, target, command).
fn parse_goal(arg: &str) -> Option<(bool, Option<f64>, String)> {
    let (dir, rest) = arg.trim().split_once(char::is_whitespace)?;
    let max = match dir {
        "min" => false,
        "max" => true,
        _ => return None,
    };
    let rest = rest.trim();
    let (first, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let (target, cmd) = match first.parse::<f64>() {
        Ok(v) if v.is_finite() && !tail.trim().is_empty() => (Some(v), tail.trim()),
        _ => (None, rest),
    };
    (!cmd.is_empty()).then(|| (max, target, cmd.to_string()))
}

/// `HH:MM [mission]` as (unix deadline, mission); a time already past today means tomorrow.
pub(crate) fn parse_until(arg: &str, now: i64) -> Option<(i64, String)> {
    let arg = arg.trim();
    let (time, mission) = arg.split_once(char::is_whitespace).unwrap_or((arg, ""));
    let (hour, min) = time.split_once(':')?;
    let (hour, min): (i32, i32) = (hour.parse().ok()?, min.parse().ok()?);
    ((0..24).contains(&hour) && (0..60).contains(&min) && time.len() <= 5).then(|| (next_local(now, hour, min), mission.trim().to_string()))
}

/// The last number on the last non-empty line of a metric command's output.
// shortcut: a thousands separator or exponent splits the number; add a regex override if a metric prints those.
fn last_number(out: &str) -> Option<f64> {
    let line = out.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    line.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .filter_map(|w| w.trim_matches('.').parse::<f64>().ok())
        .rfind(|v| v.is_finite())
}

/// The "Plan done" notice when `after` has every step Done and `before` did not.
fn plan_done(before: &[Step], after: &[Step]) -> Option<String> {
    let all = |p: &[Step]| !p.is_empty() && p.iter().all(|s| s.status == StepStatus::Done);
    (all(after) && !all(before)).then(|| format!("Plan done · {} steps", after.len()))
}

/// Rewrite the thread's "Measuring…" notice; false when it has none.
fn settle_measuring(t: &mut Thread, text: &str) -> bool {
    let Some(i) = t.items.iter_mut().rev().find(|i| i.kind == Kind::Notice && i.text == MEASURING) else { return false };
    i.text = text.into();
    true
}

/// Record a measurement: (notice, the next iteration's prompt, or `None` when the goal stops).
fn goal_step(g: &mut Goal, result: Result<f64, String>) -> (String, Option<String>) {
    let v = match result {
        Ok(v) => v,
        Err(why) => {
            g.fails += 1;
            if g.fails >= 2 {
                return (format!("Metric failed: {why}. Stopped the goal after 2 failures in a row"), None);
            }
            let next = format!(
                "[leo] Goal: {}. `{}` failed: {why}. Fix what broke the measurement without editing the measuring command or its inputs, then stop; leo measures again.",
                g.objective, g.cmd
            );
            return (format!("Metric failed: {why}"), Some(next));
        }
    };
    g.fails = 0;
    let prev = g.history.last().copied();
    g.history.push(v);
    let max = g.max;
    let best_at = (1..g.history.len()).fold(0, |at, i| if (max && g.history[i] > g.history[at]) || (!max && g.history[i] < g.history[at]) { i } else { at });
    let (best, n) = (g.history[best_at], g.history.len());
    let from = prev.map(|p| format!("{p} -> ")).unwrap_or_default();
    let notice = format!("Metric {from}{v} · best {best} · iteration {n}/{GOAL_ITERATIONS}");
    let op = if max { ">=" } else { "<=" };
    let stop = if g.target.is_some_and(|x| if max { v >= x } else { v <= x }) {
        Some("target reached".to_string())
    } else if n >= GOAL_ITERATIONS {
        Some(format!("{GOAL_ITERATIONS} iterations"))
    } else if n - 1 - best_at >= GOAL_PATIENCE {
        Some(format!("no new best in {GOAL_PATIENCE} iterations"))
    } else {
        None
    };
    if let Some(why) = stop {
        return (format!("{notice}. Stopped: {why}"), None);
    }
    let target = g.target.map(|x| format!("; target {op} {x}")).unwrap_or_default();
    let next = format!(
        "[leo] Goal: {}. `{}` now reports {v} (best {best}{target}). Make one focused change and stop; leo measures again. Revert changes that made it worse. Do not edit the measuring command or its inputs.",
        g.objective, g.cmd
    );
    (notice, Some(next))
}

/// What a goal check produced: a metric's number, or a reviewer's (passed, reasons).
enum Check {
    Metric(Result<f64, String>),
    Review(Result<(bool, String), String>),
}

/// A reviewer's verdict: PASS or FAIL as the first word, then the reasons (the rest of that line and the lines after it).
fn parse_review(text: &str) -> Option<(bool, String)> {
    let text = text.trim();
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let first = first.trim_matches(|c: char| !c.is_alphanumeric());
    let word = first.split(|c: char| !c.is_alphabetic()).next().unwrap_or_default();
    let pass = match word.to_ascii_uppercase().as_str() {
        "PASS" | "PASSED" => true,
        "FAIL" | "FAILED" => false,
        _ => return None,
    };
    let same_line = first[word.len()..].trim_start_matches(|c: char| !c.is_alphanumeric());
    Some((pass, [same_line, rest.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")))
}

/// Record a review like `goal_step` records a measurement: PASS ends the goal, FAIL quotes the reasons into the next turn.
fn review_step(g: &mut Goal, verdict: Result<(bool, String), String>) -> (String, Option<String>) {
    let (pass, why) = match verdict {
        Ok(v) => v,
        Err(why) => return (format!("Review failed: {why}. Stopped the goal"), None),
    };
    g.history.push(f64::from(pass));
    let n = g.history.len();
    let notice = format!("Review {} · iteration {n}/{GOAL_ITERATIONS}", if pass { "passed" } else { "failed" });
    let shown = truncate(&why, 600);
    if pass {
        return (format!("{notice}. Stopped: goal met\n{shown}").trim_end().to_string(), None);
    }
    if n >= GOAL_ITERATIONS {
        return (format!("{notice}. Stopped: {GOAL_ITERATIONS} iterations\n{shown}").trim_end().to_string(), None);
    }
    let next = format!("[leo] Goal: {}. A read-only reviewer says it is not met yet:\n{why}\nFix these, then stop; leo has it reviewed again.", g.objective);
    (format!("{notice}\n{shown}").trim_end().to_string(), Some(next))
}

/// Run the person's command through their login shell in its own process group until it exits,
/// `timeout` passes or `stop` says so. Returns the tail of what it printed, or why it failed and that tail.
fn run_shell(
    cmd: &str,
    dir: &str,
    envs: &[(&str, &str)],
    errors: bool,
    timeout: Duration,
    on_spawn: impl FnOnce(u32),
    stop: impl Fn() -> bool,
) -> Result<String, (String, String)> {
    let tail = Arc::new(Mutex::new(String::new()));
    let kept = tail.clone();
    let ran = run_shell_into(cmd, dir, envs, errors, timeout, on_spawn, stop, move |bytes| {
        push_tail(&mut kept.lock().unwrap_or_else(|e| e.into_inner()), &String::from_utf8_lossy(bytes));
    });
    let out = std::mem::take(&mut *tail.lock().unwrap_or_else(|e| e.into_inner()));
    match ran {
        Ok(()) => Ok(out),
        Err(why) => Err((why, out)),
    }
}

/// `run_shell`, handing what the command prints to `keep` as it arrives.
#[allow(clippy::too_many_arguments)]
fn run_shell_into(
    cmd: &str,
    dir: &str,
    envs: &[(&str, &str)],
    errors: bool,
    timeout: Duration,
    on_spawn: impl FnOnce(u32),
    stop: impl Fn() -> bool,
    mut keep: impl FnMut(&[u8]) + Send + 'static,
) -> Result<(), String> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    let start_error = |e: std::io::Error| format!("could not start it: {e}");
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let (mut reader, writer) = std::io::pipe().map_err(start_error)?;
    let mut command = Command::new(shell);
    command.args(["-lc", cmd]).current_dir(dir).env("PATH", crate::env::login_path()).stdin(Stdio::null()).process_group(0);
    command.envs(envs.iter().copied());
    command.stderr(if errors { Stdio::from(writer.try_clone().map_err(start_error)?) } else { Stdio::null() });
    command.stdout(writer);
    let mut child = command.spawn().map_err(start_error)?;
    // The command holds the pipe's write ends; the reader only sees the end once they are gone.
    drop(command);
    on_spawn(child.id());
    // Drained on its own thread so a chatty command never blocks on a full pipe.
    let drain = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            keep(&buf[..n]);
        }
    });
    let deadline = Instant::now() + timeout;
    let failed = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break None,
            Ok(Some(status)) => break Some(status.code().map_or_else(|| "it was killed".to_string(), |c| format!("exit {c}"))),
            Ok(None) if stop() => break Some("stopped".to_string()),
            Ok(None) if Instant::now() >= deadline => break Some(format!("timed out after {} min", timeout.as_secs() / 60)),
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => break Some(e.to_string()),
        }
    };
    if matches!(child.try_wait(), Ok(None)) {
        kill_group_and_wait(&mut child);
    }
    // A daemon that kept the pipe open must not hold the result back.
    let grace = Instant::now() + Duration::from_millis(500);
    while !drain.is_finished() && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(5));
    }
    failed.map_or(Ok(()), Err)
}

/// Run a metric command: the last number it prints, or why it failed (non-zero exit, no number, timeout).
fn run_metric(cmd: &str, dir: &str, timeout: Duration, on_spawn: impl FnOnce(u32)) -> Result<f64, String> {
    let out = run_shell(cmd, dir, &[], false, timeout, on_spawn, || false).map_err(|(why, _)| why)?;
    last_number(&out).ok_or_else(|| "no number in its last line".to_string())
}

pub(crate) fn usage_spent(why: &str) -> bool {
    let why = why.to_ascii_lowercase();
    ["usage limit", "usage_limit", "hit your limit", "rate limit", "rate_limit", "too many requests", "resets"]
        .into_iter()
        .any(|phrase| why.contains(phrase))
        || why.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == "429")
}

const SIGNED_OUT: [&str; 7] = ["signed out", "sign in", "log in", "login", "authentication", "unauthorized", "api key"];

pub(crate) fn provider_missing(why: &str) -> bool {
    let low = why.to_ascii_lowercase();
    low.contains("not found on your path") || low.contains("cli not found")
}

pub(crate) fn signed_out(why: &str) -> bool {
    let low = why.to_ascii_lowercase();
    let offline = ["connection", "network", "timed out"].iter().any(|k| low.contains(k));
    let refused = SIGNED_OUT.iter().any(|k| low.contains(k)) || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == "401");
    low.contains(" is signed out") || refused && !offline && !usage_spent(&low) && !provider_missing(&low)
}

/// A failure of this Mac's setup or of the provider's plan, which says nothing about the task or its tier.
pub(crate) fn setup_failure(why: &str) -> bool {
    let low = why.to_ascii_lowercase();
    usage_spent(&low)
        || SIGNED_OUT.iter().chain(&["not installed", "not found on your path", "could not start"]).any(|k| low.contains(k))
        || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == "401" || word == "403")
}

/// Whether a failed turn may succeed if sent again soon: overload, a 5xx, a rate limit without a long
/// reset, a dropped connection or a provider that exited mid-turn. `reset_in`: seconds to a known reset.
pub(crate) fn transient(why: &str, reset_in: Option<i64>) -> bool {
    let low = why.to_lowercase();
    let body = low.strip_prefix("usage limit reached: ").unwrap_or(&low);
    let word = |w: &str| body.split(|c: char| !c.is_ascii_alphanumeric()).any(|x| x == w);
    let has = |keys: &[&str]| keys.iter().any(|k| body.contains(k));
    if fatal(body) {
        return false;
    }
    if usage_spent(body) {
        let plan = has(&["usage limit", "usage_limit", "hit your limit", "hit your usage"]);
        return !plan && reset_in.map_or(!body.contains("resets"), |s| s <= 60);
    }
    has(&["overloaded", "internal server error", "service unavailable", "bad gateway", "connection", "econn", "network", "timed out", "disconnected", "stopped during this turn"])
        || ["500", "502", "503", "504", "529"].into_iter().any(word)
}

fn fatal(low: &str) -> bool {
    let keys = ["invalid_request", "invalid request", "starts fresh", "no such file", "not installed"];
    SIGNED_OUT.iter().chain(&keys).any(|k| low.contains(k)) || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|x| ["400", "401", "403", "404"].contains(&x))
}

const OVERLOAD_WAIT: u64 = 30;
const OVERLOAD_WAITS: usize = 10;
pub(crate) const OVERLOAD_NOTE: &str = "overload:wait";
/// `Item::detail` of the notice that offers to move an Auto thread that is running out.
pub(crate) const ASK_MOVE_NOTE: &str = "ask-move";
pub(crate) const BACKUP_NOTE: &str = "overload:backup";

fn overloaded(why: &str) -> bool {
    let low = why.to_lowercase();
    !usage_spent(&low) && !fatal(&low) && (low.contains("overloaded") || low.contains("experiencing high load") || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == "529"))
}

fn end_retry_note(note: &mut Item, outcome: &str) {
    match [". Retrying in ", ". Trying again in "].iter().find_map(|marker| note.text.find(marker)) {
        Some(at) => note.text.truncate(at),
        None if note.detail == BACKUP_NOTE && !outcome.starts_with(". Recovered") => {
            note.text.truncate(note.text.trim_end_matches('.').len());
        }
        None => return,
    }
    note.text.push_str(outcome);
}

/// A turn's automatic retries: how many it has had, their one notice, and whether one is waiting out its backoff.
struct Retry {
    turn: u64,
    tries: usize,
    soft: usize,
    waits: usize,
    notice: String,
    waiting: bool,
}

struct ChangeTurn {
    turn: u64,
    dir: String,
    before: Option<String>,
    reported: HashSet<String>,
    shared: bool,
    ending: bool,
}

type DupeState = (u64, usize, HashSet<String>);
type UsageWarned = (HashSet<String>, Vec<(String, f64)>);

pub struct Core {
    pub state: Mutex<State>,
    pub changed: Condvar,
    revision: AtomicU64,
    repaint: Box<dyn Fn() + Send + Sync>,
    pub(crate) store: Store,
    hands: Mutex<()>,
    captain_jobs: Mutex<HashMap<(String, String), Vec<String>>>,
    worktree_cleanup: Mutex<()>,
    worktrees_kept: Mutex<HashMap<String, (i64, String)>>,
    closing: AtomicBool,
    process_start: Mutex<()>,
    pub(crate) claude: Mutex<HashMap<String, Arc<claude::Proc>>>,
    pub(crate) copilot: Mutex<HashMap<String, crate::copilot::Active>>,
    pub(crate) agy: Mutex<HashMap<String, Arc<crate::agy::AgyProc>>>,
    pub(crate) codex: Mutex<Option<Arc<codex::Server>>>,
    codex_stale: AtomicBool,
    programs: Mutex<programs::Programs>,
    program_free: Condvar,
    used: Mutex<HashMap<String, crate::usage_log::Used>>,
    pub(crate) codex_starting: Mutex<()>,
    pub mcp: OnceLock<crate::mcp::Endpoint>,
    pub remote: OnceLock<crate::remote::Remote>,
    pub terminals: Arc<crate::terminal::Shared>,
    focus: Mutex<Option<String>>,
    kept: Mutex<Vec<String>>,
    last_used: Mutex<Option<Instant>>,
    /// Thread -> the turn that is a manual compaction. Locked innermost, after `state`.
    compacting: Mutex<HashMap<String, u64>>,
    /// Worktrees whose setup is running; threads can share one.
    setting_up: Mutex<HashSet<String>>,
    /// Active worktree comparisons, locked after `state`.
    change_turns: Mutex<HashMap<String, ChangeTurn>>,
    /// Thread -> its latest project script. Locked after `state`.
    runs: Mutex<HashMap<String, Arc<run::Run>>>,
    /// Thread -> (run token, pid of its running goal metric; 0 until spawned). Locked innermost, after `state`.
    metrics: Mutex<HashMap<String, (u64, u32)>>,
    /// Thread -> the turn already warned about silence.
    stalled: Mutex<HashMap<String, u64>>,
    /// Thread -> its latest turn's automatic retries. Locked after `state`.
    retried: Mutex<HashMap<String, Retry>>,
    /// Codex sessions of lifted fixes whose background terminals are still to be ended.
    fix_shells: Mutex<Vec<String>>,
    /// Thread -> (when its in-flight transcript was last saved, item count then). Locked innermost.
    saved: Mutex<HashMap<String, (Instant, usize)>>,
    ticked: Mutex<(i64, i64)>,
    /// Thread -> (rev, last line) for threads whose transcript is not in memory.
    lines: Mutex<HashMap<String, (u64, String)>>,
    /// Thread -> (turn, start time, usage at its start) for the run ledger. Locked innermost.
    started: Mutex<HashMap<String, (u64, Instant, Usage, i64)>>,
    /// Thread -> its latest turn's cache-read share of the prompt, in percent. Locked innermost.
    cache_hit: Mutex<HashMap<String, u64>>,
    last_turn: Mutex<HashMap<String, (u64, u64, u64)>>,
    /// (receiver, path) -> when a peer notice about it was last steered in. Locked innermost.
    peer_notes: Mutex<HashMap<(String, String), Instant>>,
    meetings: Mutex<peers::Meetings>,
    /// Thread -> (turn, duplicate notes sent that turn, symbols already noted); see `take_dupe_note`. Locked innermost.
    dupe_notes: Mutex<HashMap<String, DupeState>>,
    /// Plan windows already warned about, and the warnings the UI has not shown yet. Not persisted.
    usage_warned: Mutex<UsageWarned>,
    /// Thread -> what leo is doing with its pull request right now. Not persisted; locked after `state`.
    pulls: Mutex<HashMap<String, pulls::PullRun>>,
    /// (thread, pull request) merged and settled that the UI has not shown yet.
    settled_pulls: Mutex<Vec<(String, u64)>>,
    woken: Mutex<Vec<String>>,
    cleanup_notes: Mutex<Vec<copies::CleanupNote>>,
    /// Async steer failures waiting for the UI to toast on the matching open thread. Not persisted.
    steer_notes: Mutex<Vec<(String, String)>>,
    suggestions: Mutex<suggest::Suggestions>,
    reviews: Mutex<HashSet<String>>,
    #[cfg(test)]
    pub(crate) replies: Mutex<Option<Vec<Result<String, String>>>>,
    checking: Mutex<HashMap<String, checks::Live>>,
    testing: Mutex<usize>,
    reading: Mutex<usize>,
    merges: Mutex<HashMap<String, copies::Merge>>,
    pr_helpers: Mutex<pr_helper::Sessions>,
    pub(crate) viewed: crate::viewed::Viewed,
    signed_in: Mutex<[bool; Provider::ALL.len()]>,
    plan_ran: Mutex<HashSet<(Provider, String)>>,
    plan_fetching: Mutex<HashMap<Provider, bool>>,
    plan_updated: Mutex<Option<i64>>,
    pub(crate) agy_read: Mutex<Instant>,
    /// Persistent per-project memory, swarm blackboard and outcome trajectories (Ruflo-inspired).
    pub(crate) memory: crate::memory::Memory,
}

const STOP_LIMIT: Duration = Duration::from_secs(15);

fn leave_plan_mode(store: &Store, t: &mut Thread) {
    let mut items = if t.loaded { std::mem::take(&mut t.items) } else { store.read_items(&t.id) };
    if items.iter().any(|i| i.kind == Kind::Notice && i.text.starts_with("Plan mode on")) {
        t.scout = false;
        items.push(Item::new(Kind::Notice, "Plan mode was removed, so this thread can make changes again"));
        store.save_items(&t.id, &items);
    }
    if t.loaded {
        t.items = items;
    }
}

fn record_steer(t: &mut Thread, text: &str) -> (Provider, u64, String) {
    let mut i = Item::new(Kind::User, text);
    t.asked_at = unix_now();
    i.detail = STEER_DETAIL.into();
    let item = i.id.clone();
    t.items.push(i);
    (t.provider, t.turn, item)
}

impl Core {
    pub fn new(store: Store, repaint: impl Fn() + Send + Sync + 'static) -> Arc<Core> {
        let mut st = store.load();
        crate::agy::fold_saved_models(&mut st);
        st.procs.retain(|(pid, started)| group_alive(*pid) && !started.is_empty() && start_time(*pid) == *started);
        sweep(&st.procs);
        if store.dir().join("agy").exists() {
            let mark = crate::confine::install_mark(store.dir());
            std::thread::spawn(move || crate::confine::reap(&mark));
        }
        store.sweep_attachments(&st);
        // Names saved by earlier versions began with an emoji.
        for t in &mut st.threads {
            if let Some((mark, word)) = t.name.split_once(' ')
                && !mark.is_ascii()
            {
                t.name = word.to_string();
            }
        }
        for i in 0..st.threads.len() {
            if st.threads[i].name.is_empty() {
                let project = st.threads[i].project.clone();
                st.threads[i].name = pick_name(&st, &project);
            }
        }
        let now = unix_now();
        for t in &mut st.threads {
            if t.resume_at.is_some_and(|at| at < now - 86_400) {
                (t.resume_at, t.resume_text) = (None, None);
            }
            t.stop_helpers();
            if t.busy() {
                let (items, pending_approval) = store.read_items_for_restart(&t.id);
                t.items = items;
                let waiting = t.status == Status::WaitingApproval || pending_approval;
                if waiting {
                    (t.resume_at, t.resume_text) = (None, None);
                }
                if let Some(last) = t.items.iter().rev().find(|i| i.kind == Kind::User)
                    && let Some(promoted) = last.promoted_turn
                    && Some(promoted) == t.turn.checked_add(1)
                    && t.queue.first() == Some(&last.text)
                {
                    t.queue_take(0);
                    t.turn = promoted;
                }
                t.loaded = true;
                let stopped = t.status == Status::Stopping;
                t.status = Status::Failed;
                let resume = after_restart(t).filter(|_| t.parent.is_none() && t.session.is_some() && !stopped && !waiting);
                let next = if resume.is_some() { "It continues by itself" } else { "Send again to continue" };
                t.items.push(Item::new(Kind::Notice, format!("Leo closed during this turn. {next}")));
                if resume.is_some() {
                    (t.resume_at, t.resume_text) = (Some(now), resume);
                }
                store.save_items(&t.id, &t.items);
            }
        }
        for t in st.threads.iter_mut().filter(|t| t.scout && t.parent.is_none()) {
            leave_plan_mode(&store, t);
        }
        st.give_stacks();
        store.save_meta(&st);
        let core = Arc::new(Core {
            state: Mutex::new(st),
            changed: Condvar::new(),
            revision: AtomicU64::new(1),
            repaint: Box::new(repaint),
            store,
            hands: Mutex::default(),
            captain_jobs: Mutex::default(),
            worktree_cleanup: Mutex::new(()),
            worktrees_kept: Mutex::new(HashMap::new()),
            closing: AtomicBool::new(false),
            process_start: Mutex::new(()),
            claude: Mutex::new(HashMap::new()),
            copilot: Mutex::new(HashMap::new()),
            agy: Mutex::new(HashMap::new()),
            codex: Mutex::new(None),
            codex_stale: AtomicBool::new(false),
            programs: Mutex::default(),
            program_free: Condvar::new(),
            used: Mutex::default(),
            codex_starting: Mutex::new(()),
            mcp: OnceLock::new(),
            remote: OnceLock::new(),
            terminals: Arc::default(),
            focus: Mutex::new(None),
            kept: Mutex::default(),
            last_used: Mutex::default(),
            compacting: Mutex::new(HashMap::new()),
            setting_up: Mutex::new(HashSet::new()),
            change_turns: Mutex::new(HashMap::new()),
            metrics: Mutex::new(HashMap::new()),
            runs: Mutex::default(),
            stalled: Mutex::new(HashMap::new()),
            retried: Mutex::new(HashMap::new()),
            fix_shells: Mutex::new(Vec::new()),
            saved: Mutex::new(HashMap::new()),
            ticked: Mutex::default(),
            lines: Mutex::new(HashMap::new()),
            started: Mutex::new(HashMap::new()),
            cache_hit: Mutex::new(HashMap::new()),
            last_turn: Mutex::default(),
            peer_notes: Mutex::new(HashMap::new()),
            meetings: Mutex::default(),
            dupe_notes: Mutex::new(HashMap::new()),
            usage_warned: Mutex::default(),
            pulls: Mutex::default(),
            settled_pulls: Mutex::default(),
            woken: Mutex::default(),
            cleanup_notes: Mutex::default(),
            steer_notes: Mutex::default(),
            suggestions: Mutex::default(),
            reviews: Mutex::default(),
            #[cfg(test)]
            replies: Mutex::default(),
            checking: Mutex::default(),
            testing: Mutex::default(),
            reading: Mutex::default(),
            merges: Mutex::default(),
            pr_helpers: Mutex::default(),
            viewed: Default::default(),
            signed_in: Mutex::new([false; Provider::ALL.len()]),
            plan_ran: Mutex::default(),
            plan_fetching: Mutex::default(),
            plan_updated: Mutex::default(),
            agy_read: Mutex::new(Instant::now()),
            memory: crate::memory::Memory::default(),
        });
        claude::start_reaper(&core);
        crate::agy::start_reaper(&core);
        core
    }

    pub(crate) fn signed_in(&self) -> [bool; Provider::ALL.len()] {
        *self.signed_in.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn set_signed_in(&self, signed: [bool; Provider::ALL.len()]) {
        *self.signed_in.lock().unwrap_or_else(|e| e.into_inner()) = signed;
    }

    /// Queue one warning when a plan window first reaches `usage_warn` percent; `window` + `resets_at` name the window.
    pub fn usage_warn(&self, who: &str, window: &str, percent: f64, resets_at: Option<i64>) {
        let (at, used) = {
            let st = self.lock();
            (st.settings.usage_warn, st.settings.limits_used)
        };
        let mut warned = self.usage_warned.lock().unwrap_or_else(|e| e.into_inner());
        if at == 0 || percent < f64::from(at) || !warned.0.insert(format!("{who}:{window}:{}", resets_at.unwrap_or(0))) {
            return;
        }
        let resets = resets_at.map(|t| format!(" — resets {}", reset_label(t))).unwrap_or_default();
        let remaining = remaining_percent(percent);
        warned.1.push((format!("{who} plan {}{resets}", limit_says(remaining, used)), remaining));
        drop(warned);
        (self.repaint)();
    }

    pub fn take_usage_warnings(&self) -> Vec<(String, f64)> {
        std::mem::take(&mut self.usage_warned.lock().unwrap_or_else(|e| e.into_inner()).1)
    }

    pub fn used(&self, thread: &str) -> Option<crate::usage_log::Used> {
        self.used.lock().unwrap_or_else(|e| e.into_inner()).get(thread).copied()
    }

    pub fn keep_used(&self, thread: &str, used: crate::usage_log::Used) {
        self.used.lock().unwrap_or_else(|e| e.into_inner()).insert(thread.to_string(), used);
    }

    pub fn codex_stale(&self) -> bool {
        self.codex_stale.load(Ordering::Acquire)
    }

    pub fn signed_back_in(self: &Arc<Self>, provider: Provider) {
        let core = self.clone();
        if provider != Provider::Codex {
            std::thread::spawn(move || {
                let idle: Vec<String> = core.lock().threads.iter().filter(|t| t.provider == provider && t.status == Status::Failed).map(|t| t.id.clone()).collect();
                idle.iter().for_each(|id| core.kill_agent(id));
            });
        } else if !self.codex_stale.swap(true, Ordering::AcqRel) {
            std::thread::spawn(move || {
                while core.lock().threads.iter().any(|t| t.provider == provider && t.busy()) {
                    std::thread::sleep(Duration::from_secs(1));
                }
                codex::reap_idle(&core, Duration::ZERO);
                core.codex_stale.store(false, Ordering::Release);
                (core.repaint)();
            });
        }
    }

    pub fn take_steer_notices(&self) -> Vec<(String, String)> {
        std::mem::take(&mut self.steer_notes.lock().unwrap_or_else(|e| e.into_inner()))
    }

    #[track_caller]
    pub fn lock(&self) -> MutexGuard<'_, State> {
        #[cfg(debug_assertions)]
        self.expect_unlocked();
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(debug_assertions)]
    #[track_caller]
    fn expect_unlocked(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(self.state.try_lock(), Err(std::sync::TryLockError::WouldBlock)) {
            assert!(Instant::now() < deadline, "the state stayed locked for 5 seconds: does this thread already hold it?");
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Changes with every `update`, so a view of the state can be kept until it does.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Mutate state, wake waiters and repaint.
    pub fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = {
            let mut st = self.lock();
            let r = f(&mut st);
            self.revision.fetch_add(1, Ordering::Release);
            if let Some(remote) = self.remote.get() {
                remote.observe_state(&st);
            }
            r
        };
        self.changed.notify_all();
        (self.repaint)();
        r
    }

    pub fn edit(&self, thread: &str, f: impl FnOnce(&mut Thread)) {
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                t.touched = Some(std::time::Instant::now());
                f(t)
            }
        });
    }

    pub(crate) fn see_helpers(&self, thread: &str, seen: Vec<(Helper, Option<HelperStatus>)>) {
        // Background shells end with the same event; skip those so nothing is redrawn or saved.
        let known = self.lock().thread(thread).is_some_and(|t| seen.iter().any(|(new, _)| !new.name.is_empty() || t.helpers.iter().any(|h| h.id == new.id)));
        if !known {
            return;
        }
        let mut ended = false;
        self.edit(thread, |t| {
            for (helper, status) in seen {
                ended |= t.see_helper(helper, status);
            }
        });
        if ended {
            self.checkpoint(thread);
        }
    }

    pub(crate) fn edit_turn(&self, thread: &str, turn: u64, f: impl FnOnce(&mut Thread)) -> bool {
        self.update(|st| {
            if !st.thread(thread).is_some_and(|t| t.active_turn(turn)) {
                return false;
            }
            let t = st.thread_mut(thread).unwrap();
            t.touched = Some(Instant::now());
            f(t);
            self.autosave(t);
            true
        })
    }

    /// A provider retrying on its own shows in one notice per turn. Not progress, so `touched` stays and an
    /// endless reconnect loop still reaches `check_stalls`.
    pub(crate) fn retry_notice(&self, thread: &str, turn: u64, prefix: &str, msg: &str) -> bool {
        self.update(|st| {
            let Some(t) = st.thread_mut_if(thread, |t| t.active_turn(turn)) else { return false };
            let text = format!("{prefix}{msg}");
            let start = t.items.iter().rposition(|i| i.kind == Kind::User).map_or(0, |n| n + 1);
            match t.items[start..].iter_mut().find(|i| i.kind == Kind::Notice && i.text.starts_with(prefix)) {
                Some(i) => i.text = text,
                None => t.items.push(Item::new(Kind::Notice, text)),
            }
            self.autosave(t);
            true
        })
    }

    /// Provider output that makes no item (thinking, tool input, command output) still shows the turn is
    /// alive to `check_stalls`; noted at most every 5 s, with no rev bump or repaint.
    pub(crate) fn alive(&self, thread: &str, turn: u64) {
        let mut st = self.lock();
        if let Some(t) = st.threads.iter_mut().find(|t| t.id == thread && t.active_turn(turn))
            && t.touched.is_none_or(|at| at.elapsed() >= ALIVE_EVERY)
        {
            t.touched = Some(Instant::now());
        }
    }

    /// Save an in-flight transcript every 2 s or 50 new items, so a crash mid-turn keeps it.
    fn autosave(&self, t: &Thread) {
        let mut saved = self.saved.lock().unwrap();
        let (at, n) = saved.entry(t.id.clone()).or_insert((Instant::now(), t.items.len()));
        if at.elapsed() >= CHECKPOINT_EVERY || t.items.len() >= *n + CHECKPOINT_ITEMS {
            self.checkpoint_thread(t);
            (*at, *n) = (Instant::now(), t.items.len());
        }
    }

    /// One line in the event log: `thread` may be empty; never pass prompt text or tokens.
    pub fn log_event(&self, event: &str, thread: &str, extra: Value) {
        self.store.log(event, thread, extra);
    }

    pub fn last_turn_tokens(&self, thread: &str) -> Option<(u64, u64, u64)> {
        self.last_turn.lock().unwrap().get(thread).copied()
    }

    /// The share of the thread's latest turn's prompt that was read from cache, in percent.
    pub fn last_cache_pct(&self, thread: &str) -> Option<u64> {
        self.cache_hit.lock().unwrap().get(thread).copied()
    }

    fn log_turn_start(&self, t: &Thread, compact: bool) {
        let extra = json!({"turn": t.turn, "provider": t.provider.name(), "model": t.model, "worker": t.is_worker(), "compact": compact});
        self.log_event("turn_start", &t.id, extra);
        self.started.lock().unwrap().insert(t.id.clone(), (t.turn, Instant::now(), t.usage.clone(), unix_now()));
    }

    pub(crate) fn turn_started_at(&self, thread: &str, turn: u64) -> Option<(Instant, i64)> {
        self.started.lock().unwrap().get(thread).filter(|(n, ..)| *n == turn).map(|(_, at, _, wall)| (*at, *wall))
    }

    /// Last `limit` worker `turn_end` events from today's and yesterday's logs, newest first.
    pub fn recent_runs(&self, limit: usize) -> Vec<Value> {
        self.store.flush();
        let text = self.store.read_logs(2);
        let runs = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
        let mut runs: Vec<Value> = runs.filter(|e| e["event"] == "turn_end" && e["worker"] == true).collect();
        runs.reverse();
        runs.truncate(limit);
        runs
    }

    /// How many `event` lines today's and yesterday's logs hold.
    #[cfg(test)]
    pub fn event_count(&self, event: &str) -> usize {
        self.store.flush();
        let text = self.store.read_logs(2);
        text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["event"] == event).count()
    }

    /// Last non-empty line of a worker's latest assistant, tool or notice text; an unloaded transcript is read from its file tail once per rev.
    pub fn child_line(&self, thread: &str) -> String {
        let rev = {
            let st = self.lock();
            let Some(t) = st.thread(thread) else { return String::new() };
            if t.loaded {
                return last_line(&t.items);
            }
            t.rev
        };
        if let Some((r, line)) = self.lines.lock().unwrap().get(thread)
            && *r == rev
        {
            return line.clone();
        }
        let line = last_line(&self.store.read_tail(thread));
        self.lines.lock().unwrap().insert(thread.to_string(), (rev, line.clone()));
        line
    }

    fn save_thread(&self, t: &Thread) {
        // An unloaded thread's items are empty in memory; writing them would erase its history.
        if t.loaded {
            self.store.save_items(&t.id, &t.items);
        }
    }

    fn checkpoint_thread(&self, t: &Thread) {
        if t.loaded {
            self.store.checkpoint_items(&t.id, &t.items);
        }
    }

    /// Load a thread's transcript from disk if it was dropped or never read.
    pub fn ensure_loaded(&self, thread: &str) {
        if self.lock().thread(thread).is_none_or(|t| t.loaded) {
            return;
        }
        let items = self.store.read_items(thread);
        self.update(|st| {
            let Some(t) = st.thread_mut_if(thread, |t| !t.loaded) else { return };
            t.items = items;
            let tidied = tidy_switches(t) | checks::settle_unfinished(t);
            t.loaded = true;
            t.touched = Some(std::time::Instant::now());
            if tidied {
                self.save_thread(t);
                self.store.save_meta(st);
            }
        });
    }

    pub fn note_use(&self, front: bool, acted: bool) {
        let mut used = self.last_used.lock().unwrap();
        if !front {
            *used = None;
        } else if acted || used.is_none() {
            *used = Some(Instant::now());
        }
    }

    pub fn in_use(&self) -> bool {
        self.last_used.lock().unwrap().is_some_and(|at| at.elapsed() < IN_USE)
    }

    pub fn set_focus(&self, thread: Option<&str>) {
        let mut f = self.focus.lock().unwrap();
        if f.as_deref() != thread {
            *f = thread.map(str::to_string);
        }
    }

    pub fn set_kept(&self, threads: Vec<String>) {
        *self.kept.lock().unwrap() = threads;
    }

    /// Drop transcripts of threads nobody is looking at and nothing is running in.
    pub fn collect_garbage(&self, idle: Duration) {
        let focus = self.focus.lock().unwrap().clone();
        let kept = self.kept.lock().unwrap().clone();
        let mut st = self.lock();
        let busy_parents: Vec<String> = st.threads.iter().filter(|t| t.busy()).filter_map(|t| t.parent.clone()).collect();
        for t in &mut st.threads {
            let idle_long = t.touched.is_none_or(|at| at.elapsed() >= idle);
            if t.loaded && !t.busy() && idle_long && focus.as_deref() != Some(&t.id) && !kept.contains(&t.id) && !busy_parents.contains(&t.id) && t.harness.awaiting.is_empty() && !self.checking.lock().unwrap().contains_key(&t.id) && self.store.forget(&t.id) {
                t.items = Vec::new();
                t.loaded = false;
            }
        }
        let before = st.procs.len();
        st.procs.retain(|(pid, _)| group_alive(*pid));
        if st.procs.len() != before {
            self.store.save_meta(&st);
        }
        drop(st);
        self.clean_worktrees(unix_now(), false);
    }

    /// Periodic disk housekeeping for long-running sessions (logs, recovery backups, orphaned attachments).
    pub(crate) fn housekeep(&self) {
        self.memory.flush_dirty(&self.store);
        self.store.prune_old();
        let st = self.lock();
        self.store.sweep_attachments(&st);
    }

    pub(crate) fn reconcile_storage(&self, started: SystemTime) {
        for (repo, path) in self.storage_worktrees() {
            let _cleanup = self.worktree_cleanup.lock().unwrap();
            if self.lock().threads.iter().any(|t| t.cwd.as_deref() == Some(path.as_str()))
                || !std::fs::symlink_metadata(&path).and_then(|m| m.modified()).is_ok_and(|at| at < started)
            {
                continue;
            }
            if let Some(head) = crate::git::clean_worktree_head(&repo, &path) {
                let _ = crate::git::remove_clean_worktree(&repo, &path, &head);
            }
        }
        self.clean_worktrees(unix_now(), false);
    }

    fn storage_worktrees(&self) -> Vec<(String, String)> {
        let repos: HashSet<_> = self.lock().projects.iter().map(|p| p.path.clone()).collect();
        let mut paths = Vec::new();
        for repo in repos {
            let root = Path::new(&repo).join(".leo/worktrees");
            for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
                let path = entry.path();
                if let Some(path) = path.to_str()
                    && crate::git::managed_worktree(&repo, path).is_some()
                {
                    paths.push((repo.clone(), path.to_owned()));
                }
            }
        }
        paths.sort_unstable_by(|a, b| a.1.cmp(&b.1));
        paths
    }

    pub(crate) fn storage_usage(&self) -> (Option<u64>, Vec<(String, Option<u64>)>) {
        (self.store.disk_usage(), self.storage_worktrees().into_iter().map(|(_, path)| {
            let size = crate::store::disk_usage(Path::new(&path)).ok();
            (path, size)
        }).collect())
    }

    pub(crate) fn clean_worktrees(&self, now: i64, manual: bool) {
        let paths: HashSet<_> = {
            let st = self.lock();
            st.threads.iter().filter_map(|t| Some((st.project(&t.project)?.path.clone(), t.cwd.clone()?))).collect()
        };
        self.worktrees_kept.lock().unwrap().retain(|kept, _| paths.iter().any(|(_, path)| path == kept));
        let mut serving = None;
        for (repo, path) in paths {
            let head = (!manual).then(|| self.settled_head(&repo, &path)).flatten();
            let _cleanup = self.worktree_cleanup.lock().unwrap();
            let (reclaim, clear, seen) = {
                let st = self.lock();
                let mut threads = st.threads.iter().filter(|t| t.cwd.as_deref() == Some(path.as_str())).peekable();
                if threads.peek().is_none() || self.copy_busy(&st, &path) {
                    continue;
                }
                let merged = |t: &Thread| std::iter::successors(Some(t), |t| st.thread(t.parent.as_deref().or(t.side_of.as_deref())?))
                    .take(st.threads.len()).any(|t| t.settled && t.merged);
                let old = |t: &Thread| t.last_active > 0 && t.last_active <= now.saturating_sub(STORAGE_IDLE);
                let finished = |t: &Thread| t.is_worker() && old(t) && t.status == Status::Idle
                    && !t.last_turn_stopped && (t.turn > 0 || t.final_text.is_some());
                let reclaim = !manual && threads.clone().all(|t| t.archived || merged(t) || finished(t));
                let clear = manual || (st.settings.auto_clear_build_files && threads.clone().all(old));
                let threads: Vec<_> = threads.map(|t| (&t.id, t.turn, t.last_active, t.archived, t.settled, merged(t))).collect();
                (reclaim, clear, format!("{reclaim} {clear} {head:?} {threads:?}"))
            };
            if !manual {
                let mut kept = self.worktrees_kept.lock().unwrap();
                if kept.get(&path).is_some_and(|(at, then)| *then == seen && (0..WORKTREE_RETRY).contains(&(now - at))) {
                    continue;
                }
                kept.remove(&path);
            }
            if reclaim {
                let serving = serving.get_or_insert_with(crate::machine::server_folders);
                let copy = copies::Removal { repo: &repo, path: &path, command: self.cleanup_of(&repo), clear, merged: head.as_deref(), keep_record: true };
                let free = || !self.running_in(serving, &path) && !self.copy_busy(&self.lock(), &path);
                if free() {
                    let _ = self.remove_copy(&copy, &free);
                }
                (self.repaint)();
            } else if clear {
                crate::git::clear_build_files(&repo, &path);
            }
            if !manual && (reclaim || clear) && Path::new(&path).is_dir() {
                self.worktrees_kept.lock().unwrap().insert(path, (now, seen));
            }
        }
    }

    fn restore_thread_worktree(&self, thread: &str) -> Result<(), String> {
        let (repo, path, head, branch) = {
            let st = self.lock();
            let Some((repo, path, head)) = st.thread(thread).and_then(|t| {
                let path = t.cwd.as_ref()?;
                Some((&st.project(&t.project)?.path, path, st.reclaimed_worktrees.get(path)?))
            }) else { return Ok(()) };
            (repo.clone(), path.clone(), head.clone(), st.branch_of(path))
        };
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => crate::git::restore_worktree(&repo, &path, &head, &branch)?,
            _ => { crate::git::worktree_git_dir(&repo, &path)?; }
        }
        let mut st = self.lock();
        st.reclaimed_worktrees.remove(&path);
        self.store.save_meta(&st);
        Ok(())
    }

    /// The project folder and the thread's worktree, restored if cleanup had removed it.
    fn worktree_to_bring(&self, thread: &str) -> Result<(String, String), String> {
        self.restore_thread_worktree(thread)?;
        let st = self.lock();
        let t = st.thread(thread).ok_or("The thread is gone")?;
        if st.family_ids(thread).iter().any(|id| st.thread(id).is_some_and(Thread::busy)) {
            return Err("Wait for the agent to finish".into());
        }
        let repo = &st.project(&t.project).ok_or("The project is gone")?.path;
        let path = t.cwd.as_ref().ok_or("This thread has no worktree")?;
        crate::git::managed_worktree(repo, path).ok_or("This thread's worktree is missing")?;
        Ok((repo.clone(), path.clone()))
    }

    /// Add the thread's worktree changes to the project folder. Runs git: call it off the UI thread.
    pub fn bring_worktree(&self, thread: &str) -> Result<crate::git::Brought, String> {
        let _cleanup = self.worktree_cleanup.lock().unwrap();
        let (repo, path) = self.worktree_to_bring(thread)?;
        crate::git::bring(&repo, &path, thread)
    }

    /// Put the conflict in the thread's worktree and ask its agent to resolve it; false if none is left.
    /// Runs git: call it off the UI thread.
    pub fn resolve_bring(self: &Arc<Self>, thread: &str) -> Result<bool, String> {
        {
            let st = self.lock();
            let provider = st.thread(thread).ok_or("The thread is gone")?.provider;
            if !st.settings.prefs(provider).enabled {
                return Err(format!("{} is turned off in Settings", provider.short_label()));
            }
        }
        let conflicts = {
            let _cleanup = self.worktree_cleanup.lock().unwrap();
            let (repo, path) = self.worktree_to_bring(thread)?;
            crate::git::merge_into_worktree(&repo, &path, thread)?
        };
        if conflicts.is_empty() {
            return Ok(false);
        }
        self.send(thread, &format!(
            "I want your changes in my project folder, but we changed the same lines. leo merged my work into your worktree. Resolve the conflict markers in: {}. Keep what both of us intended and edit nothing outside this worktree.",
            conflicts.join(", ")
        ));
        Ok(true)
    }

    pub fn new_pair(&self, project: &str, choices: [(Provider, &str, &str); 2]) -> [String; 2] {
        let pair = uuid::Uuid::new_v4().to_string();
        choices.map(|(provider, model, effort)| {
            let id = self.new_thread(project, provider, model, None);
            self.use_last_options(&id);
            self.edit(&id, |t| (t.pair, t.effort, t.worktree_pending) = (Some(pair.clone()), Some(effort.to_string()).filter(|e| !e.is_empty()), true));
            id
        })
    }

    pub fn keep(self: &Arc<Self>, winner: &str) -> Result<(crate::git::Brought, Option<String>), String> {
        let loser = self.lock().partner(winner).map(|t| t.id.clone()).ok_or("The other attempt is gone")?;
        let brought = self.bring_worktree(winner)?;
        if matches!(brought, crate::git::Brought::Conflicts(_)) {
            return Ok((brought, None));
        }
        self.update(|st| {
            if let Some(t) = st.thread_mut(winner) {
                t.pair = None;
            }
        });
        Ok((brought, self.drop_attempt(&loser)))
    }

    pub fn discard_pair(self: &Arc<Self>, pair: &str) -> Vec<String> {
        let ids: Vec<String> = self.lock().threads.iter().filter(|t| t.pair.as_deref() == Some(pair)).map(|t| t.id.clone()).collect();
        ids.iter().filter_map(|id| self.drop_attempt(id)).collect()
    }

    fn drop_attempt(self: &Arc<Self>, attempt: &str) -> Option<String> {
        let family = self.lock().family_ids(attempt);
        let pids = self.agent_pids(&family);
        for id in &family {
            self.stop_only(id);
        }
        let stopped = self.wait_until(STOP_LIMIT, |st| st.family_ids(attempt).iter().all(|id| !st.thread(id).is_some_and(Thread::busy)));
        self.cancel(attempt);
        self.update(|st| {
            if let Some(t) = st.thread_mut(attempt) {
                (t.pair, t.resume_at, t.resume_text) = (None, None, None);
            }
            self.store.save_meta(st);
        });
        self.set_archived(attempt, true);
        if stopped { self.shelve_worktree(attempt, pids).err() } else { Some("its agent did not stop in time".into()) }
    }

    fn shelve_worktree(&self, thread: &str, pids: Vec<u32>) -> Result<(), String> {
        let _cleanup = self.worktree_cleanup.lock().unwrap();
        let (repo, path, own) = {
            let st = self.lock();
            let t = st.thread(thread).ok_or("The thread is gone")?;
            let Some(path) = t.cwd.clone() else { return Ok(()) };
            let own = st.family_ids(thread);
            if st.threads.iter().any(|o| o.cwd.as_ref() == Some(&path) && !own.contains(&o.id) && (!o.archived || o.busy())) {
                return Err("another thread is using it".into());
            }
            if own.iter().any(|id| st.thread(id).is_some_and(Thread::busy)) {
                return Err("its agent is still running".into());
            }
            (st.project(&t.project).ok_or("The project is gone")?.path.clone(), path, own)
        };
        if !Path::new(&path).exists() {
            return Ok(());
        }
        self.end_processes(&own, pids)?;
        let head = crate::git::commit_worktree(&repo, &path)?;
        let ran = self.run_cleanup(&repo, &path, &self.cleanup_of(&repo));
        if matches!(ran, copies::Cleanup::Stopped) {
            return Err("Leo is closing".into());
        }
        if matches!(ran, copies::Cleanup::Ran(_)) && !crate::git::untouched_since(&repo, &path, &head) {
            return Err(copies::CHANGED.into());
        }
        {
            let mut st = self.lock();
            st.reclaimed_worktrees.insert(path.clone(), head.clone());
            self.store.save_meta(&st);
        }
        if !self.store.worktree_reclaim_saved(&path, &head) {
            return Err("its saved commit could not be recorded".into());
        }
        crate::git::remove_saved_worktree(&repo, &path)?;
        self.note_cleanup(ran, false);
        Ok(())
    }

    pub fn open_project(&self, path: &str) -> String {
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.path == path) {
                let id = p.id.clone();
                if p.archived {
                    p.archived = false;
                    self.store.save_meta(st);
                }
                return id;
            }
            let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
            let id = uuid::Uuid::new_v4().to_string();
            st.projects.push(Project { id: id.clone(), name, path: path.to_string(), archived: false, setup: String::new(), cleanup: String::new(), scripts: vec![], checks: Default::default(), muted: false, overrides: Default::default(), parent: None, holds_repos: false, closed_with_main: false, icon: Default::default(), stack: None });
            self.store.save_meta(st);
            id
        })
    }

    pub fn open_main_project(&self, path: &str) -> String {
        let main = self.open_project(path);
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == main) {
                (p.holds_repos, p.parent) = (true, None);
            }
            st.give_stacks();
            self.store.save_meta(st);
        });
        main
    }

    pub fn find_repos(&self, main: &str, reopen: bool) {
        let Some(folder) = self.lock().project(main).filter(|p| p.holds_repos).map(|p| p.path.clone()) else { return };
        let known: Vec<(String, Option<String>, String)> = self.lock().projects.iter().map(|p| (p.path.clone(), p.parent.clone(), p.id.clone())).collect();
        for repo in crate::git::repos_in(&folder) {
            let same = |path: &str| path == repo || std::fs::canonicalize(path).is_ok_and(|a| std::fs::canonicalize(&repo).is_ok_and(|b| a == b));
            let id = match known.iter().find(|(path, ..)| same(path)) {
                Some((_, Some(parent), _)) if parent != main || !reopen => continue,
                Some((_, _, id)) => id.clone(),
                None => self.open_project(&repo),
            };
            let joined = self.update(|st| {
                if !st.projects.iter().any(|p| p.id == main && p.holds_repos) {
                    st.projects.retain(|p| p.id != id || known.iter().any(|(.., old)| *old == id));
                    self.store.save_meta(st);
                    return None;
                }
                let p = st.projects.iter_mut().find(|p| p.id == id)?;
                if reopen {
                    (p.archived, p.closed_with_main) = (false, false);
                }
                let joined = (p.parent.replace(main.to_string()).is_none(), p.name.clone());
                self.store.save_meta(st);
                Some(joined)
            });
            let Some((new, name)) = joined else { return };
            if new {
                self.memory.join(&self.store, &id, &name, main);
            }
        }
    }

    pub fn refresh_repos(&self) {
        let mains: Vec<String> = {
            let st = self.lock();
            st.projects.iter().filter(|p| !p.archived && p.holds_repos).map(|p| p.id.clone()).collect()
        };
        for main in mains {
            self.find_repos(&main, false);
        }
    }

    pub fn new_thread(&self, project: &str, provider: Provider, model: &str, parent: Option<&str>) -> String {
        self.update(|st| {
            let id = blank_thread(st, project, provider, model, parent).id.clone();
            self.store.save_meta(st);
            id
        })
    }

    pub fn new_chat(&self, provider: Provider, model: &str) -> String {
        let id = self.new_thread("", provider, model, None);
        let home = self.store.chat_home(&id);
        let _ = std::fs::create_dir_all(&home);
        self.edit(&id, |t| t.cwd = Some(home.to_string_lossy().into_owned()));
        id
    }

    fn keep_home(&self, thread: &str) -> Result<(), String> {
        let home = self.lock().thread(thread).filter(|t| t.project.is_empty()).and_then(|t| t.cwd.clone());
        home.map_or(Ok(()), |home| std::fs::create_dir_all(home).map_err(|e| format!("Could not make this thread's folder: {e}")))
    }

    /// A thread that carries on a terminal chat, or `None` when a thread already holds that session.
    pub fn import_chat(&self, project: &str, chat: &crate::chats::Chat, items: Vec<Item>) -> Option<String> {
        self.update(|st| {
            let held = |t: &Thread| [&t.session, &t.imported].into_iter().any(|s| s.as_deref() == Some(chat.session.as_str()));
            if st.threads.iter().any(held) {
                return None;
            }
            let t = blank_thread(st, project, chat.provider, &chat.model, None);
            (t.title, t.session, t.imported) = (chat.title.clone(), Some(chat.session.clone()), Some(chat.session.clone()));
            t.final_text = items.iter().rev().find(|i| i.kind == Kind::Assistant).map(|i| truncate(&i.text, FINAL_CAP));
            (t.items, t.last_active) = (items, unix_now());
            let id = t.id.clone();
            self.store.save_items(&id, &t.items);
            self.store.save_meta(st);
            Some(id)
        })
    }

    pub fn new_captain(&self, project: &str, provider: Provider, model: &str, effort: Option<String>, captain: Captain) -> String {
        let in_repo = self.lock().project(project).is_some_and(|p| std::path::Path::new(&p.path).ancestors().any(|d| d.join(".git").exists()));
        let walled = project.is_empty() || captain.home.is_some();
        let (provider, model, auto) = resolve_auto(&self.lock(), provider, model);
        let id = self.new_thread(project, provider, &model, None);
        let home = project.is_empty().then(|| self.store.captain_home(&id).to_string_lossy().into_owned());
        self.update(|st| {
            if let Some(t) = st.thread_mut(&id) {
                (t.effort, t.worktree_pending, t.auto) = (effort, in_repo, auto);
                t.walled = walled;
                t.cwd = home;
            }
            apply_captain(st, &id, captain);
            self.store.save_meta(st);
        });
        id
    }

    pub fn captain_hand(self: &Arc<Self>, home: &str, project: &str) -> Option<String> {
        let _one = self.hands.lock().unwrap_or_else(|e| e.into_inner());
        let (existing, provider, model, effort, captain) = {
            let st = self.lock();
            let t = st.thread(home)?;
            let captain = Captain { home: Some(home.to_string()), chief: false, ..t.captain.clone()? };
            let hand = |h: &&Thread| !h.archived && h.project == project && h.captain.as_ref().is_some_and(|c| c.home.as_deref() == Some(home));
            let existing = st.threads.iter().find(hand).map(|h| {
                let stale = !h.busy() && h.provider != t.provider;
                (h.id.clone(), stale)
            });
            (existing, t.provider, t.model.clone(), t.effort.clone(), captain)
        };
        let Some((id, stale)) = existing else {
            return Some(self.new_captain(project, provider, &model, effort, captain));
        };
        if stale {
            let _ = self.apply_switch(&id, provider, &model, effort.as_deref(), None);
        }
        Some(id)
    }

    pub(crate) fn note_captain_job(&self, captain: &str, worker: &str, message: String) {
        let mut jobs = self.captain_jobs.lock().unwrap();
        let sent = jobs.entry((captain.to_string(), worker.to_string())).or_default();
        sent.push(message);
        let spare = sent.len().saturating_sub(16);
        sent.drain(..spare);
    }

    pub(crate) fn stop_captain_job(self: &Arc<Self>, captain: &str, worker: &str) -> bool {
        let sent = self.captain_jobs.lock().unwrap().get(&(captain.to_string(), worker.to_string())).cloned().unwrap_or_default();
        self.stop_threads(worker, true, false, &|t| {
            let asked = t.items.iter().rev().find(|i| i.kind == Kind::User && i.detail.is_empty());
            asked.is_some_and(|i| sent.contains(&i.text))
        })
    }

    pub fn set_captain(&self, thread: &str, captain: Captain) {
        self.update(|st| {
            let hands: Vec<String> = st.threads.iter()
                .filter(|t| t.captain.as_ref().is_some_and(|c| c.home.as_deref() == Some(thread)))
                .map(|t| t.id.clone())
                .collect();
            for hand in hands {
                apply_captain(st, &hand, Captain { home: Some(thread.to_string()), chief: false, ..captain.clone() });
            }
            apply_captain(st, thread, captain);
            self.store.save_meta(st);
        });
    }

    pub fn send(self: &Arc<Self>, thread: &str, text: &str) {
        self.send_with(thread, text, vec![]);
    }

    /// `send` with image files attached; they ride the turn to the provider and show on the transcript item.
    pub fn send_with(self: &Arc<Self>, thread: &str, text: &str, images: Vec<std::path::PathBuf>) {
        self.unsnooze(thread);
        self.send_asleep(thread, text, images);
    }

    fn send_asleep(self: &Arc<Self>, thread: &str, text: &str, images: Vec<std::path::PathBuf>) {
        let images = images.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        if let Some(start) = self.prepare_send(thread, text, images) {
            self.launch_asked(thread, start);
        }
    }

    fn launch_asked(self: &Arc<Self>, thread: &str, start: TurnStart) {
        if start.0 == Provider::Copilot {
            self.edit_turn(thread, start.1, |t| t.interactive_turn = Some(start.1));
        }
        self.launch_turn(thread, start);
    }

    /// A notice on a thread, outside any turn.
    pub(crate) fn notice(&self, thread: &str, text: impl Into<String>) {
        let text = text.into();
        self.edit(thread, |t| t.items.push(Item::new(Kind::Notice, text)));
    }

    /// A provider's plan change; one "Plan updated" notice per turn shows the latest count.
    pub(crate) fn apply_plan(&self, thread: &str, turn: u64, f: impl FnOnce(&mut Vec<Step>)) -> bool {
        self.edit_turn(thread, turn, |t| {
            let before = t.harness.plan.clone();
            f(&mut t.harness.plan);
            let Some((done, total)) = t.harness.progress().filter(|_| t.harness.plan != before) else { return };
            let text = format!("{PLAN_NOTICE}{done}/{total})");
            let start = turn_opening(&t.items).map_or(0, |n| n + 1);
            match t.items[start..].iter_mut().find(|i| i.kind == Kind::Notice && i.text.starts_with(PLAN_NOTICE)) {
                Some(i) => i.text = text,
                None => t.items.push(Item::new(Kind::Notice, text)),
            }
            if let Some(msg) = plan_done(&before, &t.harness.plan) {
                t.items.push(Item::new(Kind::Notice, msg));
            }
        })
    }

    /// `/leo:goal min|max [target] <command>`, `off`, or nothing to show the goal. An idle thread measures at once.
    pub fn set_goal(self: &Arc<Self>, thread: &str, arg: &str) {
        self.ensure_loaded(thread);
        let arg = arg.trim();
        let goal = if arg == REVIEW { Some((true, None, REVIEW.to_string())) } else { parse_goal(arg) };
        let measure = self.update(|st| {
            let t = st.thread_mut(thread)?;
            let mut measure = None;
            let text = if arg.is_empty() {
                match &t.harness.goal {
                    Some(g) if g.cmd == REVIEW => format!("Goal: a read-only reviewer must pass the changes · {} reviews so far", g.history.len()),
                    Some(g) => {
                        let target = g.target.map(|x| format!(" to {x}")).unwrap_or_default();
                        let last = g.history.last().map(|v| format!(" · now {v} after {} runs", g.history.len())).unwrap_or_default();
                        format!("Goal: {} `{}`{target}{last}", if g.max { "raise" } else { "lower" }, g.cmd)
                    }
                    None => "No goal. Set one with /leo:goal min|max [target] <command>, or /leo:goal review".into(),
                }
            } else if arg == "off" {
                self.cancel_measure(t);
                if t.harness.goal.take().is_some() { "Goal off".into() } else { "No goal to turn off".into() }
            } else if t.fixing() {
                "leo is fixing a pull request here, so no goal can be set until the fix is over".into()
            } else if let Some((max, target, cmd)) = goal {
                let review = cmd == REVIEW;
                let mut objective = objective(&t.items[lifted_floor(t)..]);
                if objective.is_empty() {
                    objective = if review { "what the person asked for".into() } else { format!("make `{cmd}` report a {} number", if max { "higher" } else { "lower" }) };
                }
                self.cancel_measure(t);
                let shown = if review {
                    "Goal set: a read-only reviewer must pass the changes. leo has them reviewed after each turn".to_string()
                } else {
                    format!("Goal set: {} `{cmd}`{}. leo measures it after each turn", if max { "raise" } else { "lower" }, target.map(|x| format!(" to {x}")).unwrap_or_default())
                };
                t.harness.goal = Some(Goal { cmd, max, target, objective, history: vec![], fails: 0 });
                t.harness.pokes = 0;
                if !t.busy() && t.loaded {
                    t.harness.measuring = true;
                    measure = Some(t.turn);
                }
                shown
            } else {
                "Usage: /leo:goal min|max [target] <command>, /leo:goal review, or /leo:goal off".into()
            };
            t.items.push(Item::new(Kind::Notice, text));
            if measure.is_some() {
                t.items.push(Item::new(Kind::Notice, MEASURING));
            }
            self.save_thread(t);
            self.store.save_meta(st);
            measure
        });
        if let Some(turn) = measure {
            self.measure(thread, turn);
        }
    }

    /// `/leo:until HH:MM [mission]`, `off`, or nothing to show it. An idle thread starts working at once.
    pub fn set_until(self: &Arc<Self>, thread: &str, arg: &str) {
        self.ensure_loaded(thread);
        let (arg, now) = (arg.trim(), unix_now());
        let start = self.update(|st| {
            let t = st.thread_mut(thread)?;
            let mut start = None;
            let text = if arg.is_empty() {
                match &t.harness.until {
                    Some(u) => format!("Working until {}{}", clock(u.at), if u.mission.is_empty() { String::new() } else { format!(" on: {}", u.mission) }),
                    None => "Not working until a time. Set it with /leo:until HH:MM [mission]".into(),
                }
            } else if arg == "off" {
                if t.harness.until.take().is_some() { "Stopped working until a time".into() } else { "Not working until a time".into() }
            } else if let Some((at, mission)) = parse_until(arg, now) {
                let until = Until { at, started: now, mission, idle: 0 };
                t.harness.pokes = 0;
                if !t.busy() && t.loaded {
                    start = Some(until_text(&until, &objective(&t.items[lifted_floor(t)..]), now));
                }
                t.harness.until = Some(until);
                format!("Working until {}: leo keeps the agent going after each turn", clock(at))
            } else {
                "Usage: /leo:until HH:MM [mission], or /leo:until off".into()
            };
            t.items.push(Item::new(Kind::Notice, text));
            let start = start.map(|text| self.auto_turn(t, text));
            self.save_thread(t);
            self.store.save_meta(st);
            start
        });
        if let Some(start) = start {
            self.launch_turn(thread, start);
        }
    }

    /// Start an automatic turn leo writes itself; the person's next message resets the count.
    fn auto_turn(&self, t: &mut Thread, text: String) -> TurnStart {
        t.harness.pokes += 1;
        let start = begin_turn_with(t, text, vec![]);
        t.items.last_mut().unwrap().detail = AUTO_DETAIL.into();
        self.log_turn_start(t, false);
        start
    }

    /// Apply a turn-end follow-up under the state lock. `Measure` only sets `measuring`; `end_turn` starts the run.
    fn follow(&self, t: &mut Thread, next: FollowUp) -> Option<TurnStart> {
        let text = match next {
            FollowUp::None => return None,
            FollowUp::Measure => {
                t.harness.measuring = true;
                t.items.push(Item::new(Kind::Notice, MEASURING));
                return None;
            }
            FollowUp::Stop(notice) => {
                t.items.push(Item::new(Kind::Notice, notice));
                return None;
            }
            FollowUp::EndUntil(notice) => {
                t.harness.until = None;
                t.items.push(Item::new(Kind::Notice, notice));
                return None;
            }
            FollowUp::Recheck(text) => text,
            FollowUp::Reply => REPLY.into(),
            FollowUp::Until { text, idle } => {
                if let Some(u) = &mut t.harness.until {
                    u.idle = idle;
                }
                text
            }
            FollowUp::Nudge(text) => text,
        };
        Some(self.auto_turn(t, text))
    }

    fn register_measure(&self, thread: &str, turn: u64) -> Option<(u64, String, String)> {
        let st = self.lock();
        let t = st.thread(thread).filter(|t| t.turn == turn && t.harness.measuring)?;
        let cmd = t.harness.goal.as_ref()?.cmd.clone();
        let dir = thread_dir(&st, t);
        static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut runs = self.metrics.lock().unwrap();
        if runs.contains_key(thread) {
            return None;
        }
        let token = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        runs.insert(thread.to_string(), (token, 0));
        Some((token, cmd, dir))
    }

    /// Run the goal's metric off the caller's thread, then record it and maybe start the next iteration.
    fn measure(self: &Arc<Self>, thread: &str, turn: u64) {
        let Some((token, cmd, dir)) = self.register_measure(thread, turn) else { return };
        if cmd != REVIEW && fix_in(&self.lock(), &dir) {
            self.update(|st| {
                if let Some(t) = st.thread_mut(thread) {
                    self.cancel_measure(t);
                    t.items.push(Item::new(Kind::Notice, "The goal's command did not run: a pull request fix's changes are in this folder."));
                    self.save_thread(t);
                }
            });
            return;
        }
        let (core, id) = (self.clone(), thread.to_string());
        std::thread::spawn(move || {
            let result = if cmd == REVIEW {
                Check::Review(core.review_goal(&id, token))
            } else {
                let mut group = None;
                let result = run_metric(&cmd, &dir, METRIC_TIMEOUT, |pid| {
                    group = Some(pid);
                    core.add_pid(pid);
                    match core.metrics.lock().unwrap().get_mut(&id) {
                        Some(run) if run.0 == token => run.1 = pid,
                        _ => kill_group(pid),
                    }
                });
                if let Some(pid) = group {
                    core.remove_pid(pid);
                }
                Check::Metric(result)
            };
            // An idle thread's transcript may have been dropped while the metric ran.
            core.ensure_loaded(&id);
            if let Some(start) = core.measured(&id, turn, token, result) {
                core.launch_turn(&id, start);
            }
        });
    }

    /// A read-only reviewer worker judges the thread's changes: (passed, reasons), or why it could not.
    fn review_goal(self: &Arc<Self>, thread: &str, token: u64) -> Result<(bool, String), String> {
        let (project, provider, model, effort, cwd, base, objective) = {
            let st = self.lock();
            let t = st.thread(thread).ok_or("the thread is gone")?;
            // The person's last message was snapshotted before its turn; HEAD when there is none.
            let base = t.items.iter().rev().find_map(|i| i.snapshot.as_deref()).and_then(|s| s.split('@').next()).unwrap_or("HEAD").to_string();
            let objective = t.harness.goal.as_ref().map(|g| g.objective.clone()).unwrap_or_default();
            (t.project.clone(), t.provider, t.model.clone(), t.effort.clone(), t.cwd.clone(), base, objective)
        };
        let prompt = format!(
            "Review the changes since the goal started (git diff {base}). Reply with PASS or FAIL on the first line, then the reasons.\n\nThe goal: {objective}"
        );
        let child = self.new_thread(&project, provider, &model, Some(thread));
        self.edit(&child, |t| {
            (t.effort, t.cwd, t.scout) = (effort, cwd, true);
        });
        self.edit(thread, |t| {
            let mut i = Item::new(Kind::Child { thread: child.clone() }, "Review the goal");
            i.detail = format!("{} · review", provider.name());
            t.items.push(i);
        });
        let start = self.prepare_send(&child, &prompt, vec![]).ok_or("could not start the reviewer")?;
        self.launch_turn(&child, start);
        // Ends when the reviewer finishes, or the person cancels the goal's check.
        self.wait_until(METRIC_TIMEOUT, |st| {
            st.thread(&child).is_none_or(|t| !t.busy()) || self.metrics.lock().unwrap().get(thread).is_none_or(|r| r.0 != token)
        });
        let (busy, status, text) = {
            let st = self.lock();
            let t = st.thread(&child).ok_or("the reviewer is gone")?;
            (t.busy(), t.status, t.final_text.clone())
        };
        if busy {
            self.stop(&child);
            return Err("the review was cancelled or timed out".into());
        }
        match (status, text) {
            (Status::Idle, Some(text)) => parse_review(&text).ok_or_else(|| "the reviewer did not reply PASS or FAIL".to_string()),
            _ => Err("the reviewer did not finish".into()),
        }
    }

    /// A check result for `turn`; dropped when the person wrote, stopped or turned the goal off meanwhile.
    fn measured(&self, thread: &str, turn: u64, token: u64, result: Check) -> Option<TurnStart> {
        self.update(|st| {
            let t = st.thread_mut_if(thread, |t| t.turn == turn && t.harness.measuring && t.loaded)?;
            {
                let mut runs = self.metrics.lock().unwrap();
                if runs.get(thread)?.0 != token {
                    return None;
                }
                runs.remove(thread);
            }
            t.harness.measuring = false;
            let idle = t.status == Status::Idle && t.queue.is_empty();
            let step = |g: &mut Goal| match result {
                Check::Metric(r) => goal_step(g, r),
                Check::Review(v) => review_step(g, v),
            };
            let Some((notice, next)) = t.harness.goal.as_mut().filter(|_| idle).map(step) else {
                settle_measuring(t, MEASUREMENT_CANCELLED);
                self.save_thread(t);
                return None;
            };
            if next.is_none() {
                t.harness.goal = None;
            }
            if !settle_measuring(t, &notice) {
                t.items.push(Item::new(Kind::Notice, notice));
            }
            let start = next.map(|text| self.auto_turn(t, text));
            self.save_thread(t);
            self.store.save_meta(st);
            start
        })
    }

    /// Workers of a fix keep its guard until their lead has lost it.
    pub(crate) fn lift_workers(&self, lead: &str) {
        let done = |st: &State| -> Vec<String> {
            if st.thread(lead).is_none_or(Thread::fixing) {
                return vec![];
            }
            st.descendants(lead).into_iter().filter(|id| st.thread(id).is_some_and(|t| t.fixing() && !t.busy())).collect()
        };
        let workers = done(&self.lock());
        if workers.is_empty() {
            return;
        }
        workers.iter().for_each(|id| self.ensure_loaded(id));
        self.update(|st| {
            for id in done(st) {
                if let Some(t) = st.thread_mut(&id) {
                    self.end_fix_process(t);
                    lift_fix(t);
                    self.save_thread(t);
                }
            }
            self.store.save_meta(st);
        });
    }

    /// A fix's process, and any task it left running, ends with its guard: neither may write afterwards.
    fn end_fix_process(&self, t: &Thread) {
        self.kill_agent(&t.id);
        if t.provider == Provider::Codex {
            self.fix_shells.lock().unwrap().extend(t.session.clone());
        }
    }

    /// Apart from `end_fix_process`, because the Codex server must not be locked while the state is.
    pub(crate) fn end_fix_shells(&self) {
        let sessions = std::mem::take(&mut *self.fix_shells.lock().unwrap());
        sessions.iter().for_each(|session| crate::codex::clean_shells(self, session));
    }

    pub(crate) fn reach(&self, thread: &str) -> crate::state::Reach {
        let mut reach = {
            let st = self.lock();
            st.thread(thread).map(|t| st.reach(t)).unwrap_or_default()
        };
        if !reach.open.is_empty() && self.runs_foreign_code(thread) {
            reach.open.clear();
        }
        reach
    }

    pub(crate) fn temp_closed(&self) -> bool {
        let temp = |path: &Path| crate::claude::TEMP_FOLDERS.iter().any(|temp| crate::gate::resolve(path).starts_with(temp));
        temp(self.store.dir()) || self.lock().projects.iter().any(|p| temp(Path::new(&p.path)))
    }

    pub(crate) fn runs_free(&self, thread: &str) -> Option<bool> {
        let (attended, freed) = {
            let st = self.lock();
            let t = st.thread(thread)?;
            (st.runs_free(thread)?, st.asks_first(&t.project) && st.freed(t))
        };
        let foreign = self.runs_foreign_code(thread);
        (!(foreign && freed)).then_some(attended && !foreign)
    }

    pub(crate) fn picks(&self, thread: &str) -> crate::gate::Picks {
        let foreign = self.runs_foreign_code(thread);
        let st = self.lock();
        st.thread(thread).map_or_else(Default::default, |t| crate::gate::Picks::new(&st.rules(&t.project), foreign || kept_strict(t)))
    }

    pub(crate) fn decide(&self, thread: &str, verdict: crate::gate::Verdict, free: Option<bool>, tool: &str, inputs: &[Value], cwd: &str) -> crate::gate::Verdict {
        use crate::gate::{Verdict, deeds, loosened, merge_rule, ruled};
        let foreign = self.runs_foreign_code(thread);
        let (rules, merges, fixed) = {
            let st = self.lock();
            let Some(t) = st.thread(thread) else { return verdict };
            let rules = st.rules(&t.project);
            let fixed = foreign || kept_strict(t);
            let merges: Vec<_> = inputs.iter().map(|input| {
                let cmd = if tool == "Bash" { input["command"].as_str().unwrap_or_default().to_string() } else { input.to_string() };
                merge_rule(t, &rules, !fixed && checks::own_work(&st, t), free, tool, &cmd)
            }).collect();
            (rules, merges, fixed)
        };
        let done: Vec<_> = inputs.iter().zip(&merges).map(|(input, (merge, _))| deeds(tool, input, cwd, &rules).into_iter().chain(merge.clone()).collect::<Vec<_>>()).collect();
        let lifts = matches!(verdict, Verdict::Ask(_)) && !inputs.is_empty() && !fixed
            && inputs.iter().zip(&done).all(|(input, done)| loosened(verdict, &rules, done, tool, input, cwd) == Verdict::Allow);
        let verdict = if lifts { Verdict::Allow } else { verdict };
        let verdict = merges.into_iter().fold(verdict, |verdict, (_, merge)| verdict.max(merge));
        inputs.iter().zip(&done).fold(verdict, |verdict, (input, done)| verdict.max(ruled(&rules, done, tool, input, free)))
    }

    pub fn set_approvals(&self, thread: &str, approvals: Option<bool>) -> bool {
        self.update(|st| {
            let Some(t) = st.thread(thread) else { return false };
            if t.is_worker() || approvals == Some(true) && st.own_rules(t).is_some() {
                return false;
            }
            if let Some(t) = st.thread_mut(thread) {
                t.approvals = approvals;
            }
            self.store.save_meta(st);
            self.log_event("approvals", thread, serde_json::json!({"mode": match approvals { Some(true) => "free", Some(false) => "ask", None => "same" }}));
            true
        })
    }

    /// Whether this thread, or one it works for, is in a worktree of a pull request from a fork.
    pub(crate) fn runs_foreign_code(&self, thread: &str) -> bool {
        let folders = foreign_folders(&self.lock(), thread);
        any_foreign(&folders)
    }

    fn start_request(&self, t: &mut Thread, (main, note): (&str, Option<String>), text: String, images: Vec<String>) -> TurnStart {
        let compact = matches!(t.provider, Provider::Codex | Provider::Copilot | Provider::Agy) && text == "/compact" && images.is_empty();
        if let Some(c) = &t.captain {
            t.ask_push = !c.push || text.starts_with(JOB_PREFIX);
        }
        // A retried fix still carries strangers' text, and a finished one is still to be committed.
        if !t.is_worker() && !t.uncommitted() && !crate::github::has_data(&text) && t.harness.pull.fixing.as_ref().is_some_and(|f| f.turn <= t.turn) {
            self.end_fix_process(t);
            lift_fix(t);
        }
        // Sent again after its guard was lifted, a fix request still carries what strangers wrote. leo commits nothing for it.
        if !t.fixing() && crate::github::is_fix(&text) {
            t.harness.pull.fixing = Some(crate::state::Fixing { turn: t.turn + 1, from: None, ..Default::default() });
        }
        t.project_note = note.filter(|_| !t.fixing());
        if !t.is_worker() && !t.walled && !t.fixing() && !t.project.is_empty() && t.recall.is_none() && !text.starts_with('/') && !replied(t) {
            let hints = self.memory.context_hints(&self.store, main, &crate::github::shown(&text), &t.id, 1200);
            t.recall = (!hints.is_empty()).then(|| format!("{}\n{hints}", crate::memory::HINTS_HEADER));
        }
        if let Some(remote) = self.remote.get().filter(|_| t.fixing()) {
            remote.close_preview();
        }
        if t.auto && !t.is_worker() {
            t.effort = None;
        }
        t.take_over_runs(&text, &images);
        let start = begin_turn_with(t, text, images);
        if t.auto && !t.is_worker() {
            let dispatch = Dispatch { provider: t.provider, model: t.model.clone(), why: String::new() };
            if let Some(item) = t.items.last_mut() {
                item.dispatch = Some(dispatch);
            }
        }
        if compact {
            self.compacting.lock().unwrap().insert(t.id.clone(), t.turn);
        }
        self.log_turn_start(t, compact);
        start
    }

    pub(crate) fn prepare_send(&self, thread: &str, text: &str, images: Vec<String>) -> Option<TurnStart> {
        let text = text.trim().to_string();
        if text.is_empty() && images.is_empty() {
            return None;
        }
        self.ensure_loaded(thread);
        self.update(|st| {
            let t = st.thread(thread)?;
            let provider = t.provider;
            let enabled = st.settings.prefs(provider).enabled;
            let t = st.thread_mut(thread)?;
            if !enabled {
                let name = provider.short_label();
                t.items.push(Item::new(Kind::Notice, format!("{name} is turned off in Settings")));
                self.save_thread(t);
                return None;
            }
            let mut parent = t.parent.clone().or_else(|| t.side_of.clone());
            for _ in 0..st.threads.len() {
                let Some(lead) = parent.as_deref().and_then(|id| st.thread_mut(id)) else { break };
                lead.settled = false;
                lead.merged = false;
                parent = lead.parent.clone().or_else(|| lead.side_of.clone());
            }
            let t = st.thread_mut(thread)?;
            (t.asked_at, t.kept) = (unix_now(), false);
            // The person wrote: automatic turns count from zero and a pending metric run is dropped.
            t.harness.pokes = 0;
            self.cancel_measure(t);
            // A new message replaces a failed turn that is still waiting out its retry backoff.
            let waiting = self.retried.lock().unwrap().get(thread).filter(|r| r.waiting && r.turn == t.turn && t.status == Status::Running).map(|r| r.notice.clone());
            if let Some(notice) = &waiting {
                finish_thread(t);
                if let Some(i) = t.item_mut(notice) {
                    end_retry_note(i, ". Retry cancelled by a new message");
                }
            }
            let start = if t.busy() && waiting.is_none() {
                t.queue_insert(t.queue.len(), text, images);
                None
            } else {
                let start = self.start_asked(st, thread, text, images)?;
                if let Some(t) = st.thread(thread) {
                    self.save_thread(t);
                }
                Some(start)
            };
            self.store.save_meta(st);
            start
        })
    }

    fn start_asked(&self, st: &mut State, thread: &str, text: String, images: Vec<String>) -> Option<TurnStart> {
        let next = st.thread(thread).and_then(|t| auto_next(st, t));
        let (main, note) = project_place(st, thread);
        let t = st.thread_mut(thread)?;
        let why = self.auto_apply(t, next);
        let start = self.start_request(t, (&main, note), text, images);
        set_why(t, why);
        Some(start)
    }

    /// Put `text` into a running turn without waiting for it to end; an idle thread just gets a normal send.
    /// Provider delivery runs off the caller's thread; if it fails the text is queued like a busy send.
    pub fn steer(self: &Arc<Self>, thread: &str, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("message is empty".into());
        }
        self.ensure_loaded(thread);
        let Some((provider, turn, item)) = self.begin_steer(thread, text)? else {
            self.send_asleep(thread, text, vec![]);
            return Ok(());
        };
        self.spawn_steer(thread, (provider, turn, item), text.to_string(), usize::MAX);
        Ok(())
    }

    fn spawn_steer(self: &Arc<Self>, thread: &str, (provider, turn, item): (Provider, u64, String), text: String, slot: usize) {
        let (core, id) = (self.clone(), thread.to_string());
        std::thread::spawn(move || core.deliver_steer(&id, provider, turn, &item, &text, slot));
    }

    /// Record the steer in a running thread's transcript; `None` when the thread is not mid-turn.
    fn begin_steer(&self, thread: &str, text: &str) -> Result<Option<(Provider, u64, String)>, String> {
        self.update(|st| -> Result<_, String> {
            let t = st.thread(thread).ok_or("thread is gone")?;
            if t.worktree_pending {
                return Ok(None);
            }
            let Some(t) = st.thread_mut_if(thread, |t| matches!(t.status, Status::Running | Status::WaitingApproval)) else {
                return Ok(None);
            };
            let waiting = self.retried.lock().unwrap().get(thread).is_some_and(|r| r.waiting && r.turn == t.turn && t.status == Status::Running);
            if waiting {
                return Ok(None);
            }
            if self.turn_ending(t) {
                return Ok(None);
            }
            Ok(Some(record_steer(t, text)))
        })
    }

    fn turn_ending(&self, t: &Thread) -> bool {
        self.change_turns.lock().unwrap().get(&t.id).is_some_and(|w| w.turn == t.turn && w.ending)
    }

    fn deliver_steer(self: &Arc<Self>, thread: &str, provider: Provider, turn: u64, item: &str, text: &str, slot: usize) {
        if let Err(why) = self.deliver(provider, thread, turn, text) {
            let mut queued = false;
            self.edit(thread, |t| {
                // A turn waiting out a retry backoff is still busy: queue behind it, since a send would replace it.
                if t.busy() || t.last_turn_stopped {
                    t.queue_insert(slot.min(t.queue.len()), text.to_string(), vec![]);
                    queued = true;
                }
                // Transcript indices are archive tags, including indices exposed while delivery was pending.
                if let Some(i) = t.item_mut(item) {
                    i.kind = Kind::Notice;
                    i.text = if queued {
                        format!("Could not send now ({why}). Kept in queue: {}", i.text)
                    } else {
                        format!("Turn ended before sending mid-turn ({why}); sent as the next turn.")
                    };
                }
            });
            if queued {
                self.steer_notes.lock().unwrap_or_else(|e| e.into_inner()).push((thread.to_string(), format!("Could not send now: {why}")));
                self.update(|st| self.store.save_meta(st));
            } else {
                self.send_asleep(thread, text, vec![]);
            }
        }
    }

    fn take_context_warning(&self, thread: &str, turn: u64) -> Option<(Provider, u64)> {
        let mut st = self.lock();
        if !st.settings.agent_context {
            return None;
        }
        let t = st.thread_mut_if(thread, |t| t.turn == turn && t.status == Status::Running
            && !(t.provider == Provider::Agy && t.fixing())
            && !t.context.warned && t.context.rebuilding == 0 && t.context_percent() >= 85)?;
        t.context.warned = true;
        Some((t.provider, t.context_percent()))
    }

    pub(crate) fn warn_context(self: &Arc<Self>, thread: &str, turn: u64) {
        if let Some((provider, percent)) = self.take_context_warning(thread, turn) {
            let (core, id) = (self.clone(), thread.to_string());
            std::thread::spawn(move || {
                let text = format!("Context at {percent}% of the window. If earlier events are no longer needed verbatim, collapse them with leo.context.collapse(from, to, summary); leo.context.events() lists them.");
                // A pressure warning expires with this turn. Never queue it as a new user request.
                if core.deliver(provider, &id, turn, &text).is_ok() {
                    core.edit_turn(&id, turn, |t| t.items.push(Item::new(Kind::Notice, text)));
                }
            });
        }
    }

    /// Note files `thread` just edited and tell each peer that already touched one: steered into a running
    /// turn, otherwise carried into the peer's next one.
    pub(crate) fn record_touched(self: &Arc<Self>, thread: &str, turn: u64, paths: &[String]) {
        let (editor, notes, waiting, root, dupes) = self.update(|st| {
            let Some(t) = st.thread(thread).filter(|t| t.active_turn(turn)) else { return ((String::new(), ""), vec![], vec![], String::new(), None) };
            let root = st.project(&t.project).map(|p| p.path.clone()).unwrap_or_default();
            let cwd = thread_dir(st, t);
            let mut new = vec![];
            let rels: Vec<String> = paths.iter().map(|p| rel_path(&cwd, &root, p)).collect();
            if let Some(window) = self.change_turns.lock().unwrap().get_mut(thread).filter(|w| w.turn == turn) {
                window.reported.extend(rels.iter().cloned());
            }
            for p in rels.iter().cloned() {
                if !t.touched_paths.contains(&p) && !new.contains(&p) {
                    new.push(p);
                }
            }
            let t = st.thread_mut(thread).unwrap();
            t.harness.edited = true;
            t.touched_paths.extend(new.iter().cloned());
            let editor = st.thread(thread).unwrap();
            let notes = peer_targets(st, &mut self.peer_notes.lock().unwrap(), editor, &new, Instant::now());
            let waiting = idle_side_collisions(st, &mut self.peer_notes.lock().unwrap(), editor, &new, Instant::now());
            let editor_role = if editor.is_side_chat() {
                "side chat"
            } else if editor.is_worker() {
                "worker"
            } else {
                "source thread"
            };
            let dupes = (!editor.scout).then(|| (editor.provider, cwd, rels, editor.touched_paths.clone()));
            ((editor.name.clone(), editor_role), notes, waiting, root, dupes)
        });
        crate::graph::touch(&root, paths);
        if let Some((provider, cwd, rels, touched)) = dupes {
            self.watch_peers(thread, &rels);
            let (core, id) = (self.clone(), thread.to_string());
            std::thread::spawn(move || core.nudge_dupes(&id, provider, turn, &cwd, &rels, &touched));
        }
        let (editor, editor_role) = editor;
        let note = move |editor: &str, path: &str| {
            format!("Note: {editor} ({editor_role}) just edited {path}. Re-read it before changing it; coordinate through your result, not by overwriting.")
        };
        for (receiver, name, path) in waiting {
            self.leave_note(thread, &receiver, &name, &path, note(&editor, &path));
        }
        for (receiver, name, provider, receiver_turn, path) in notes {
            let (core, editor_id, text) = (self.clone(), thread.to_string(), note(&editor, &path));
            std::thread::spawn(move || {
                if core.deliver(provider, &receiver, receiver_turn, &text).is_ok() {
                    core.add_notice(&receiver, Item::new(Kind::Notice, text));
                    core.add_notice(&editor_id, Item::new(Kind::Notice, format!("Told {name} that you edited {path}")));
                } else {
                    core.leave_note(&editor_id, &receiver, &name, &path, text);
                }
            });
        }
    }

    fn add_notice(&self, thread: &str, notice: Item) {
        self.ensure_loaded(thread);
        self.edit(thread, |t| {
            t.items.push(notice);
            self.save_thread(t);
        });
    }

    fn leave_note(&self, editor: &str, receiver: &str, name: &str, path: &str, text: String) {
        let mut note = Item::new(Kind::Notice, text);
        note.detail = UNHEARD_DETAIL.into();
        self.add_notice(receiver, note);
        self.add_notice(editor, Item::new(Kind::Notice, format!("{name} will hear on its next turn that you edited {path}")));
    }

    /// Steer one line when a function `thread` just added closely matches older code elsewhere: names and paths only.
    /// shortcut: "older than this turn" is approximated by skipping every file this thread touched, so a clone of a helper from a file it also edited is missed; compare against HEAD if that matters.
    fn nudge_dupes(&self, thread: &str, provider: Provider, turn: u64, cwd: &str, rels: &[String], touched: &[String]) {
        let spent = |seen: &HashMap<String, (u64, usize, HashSet<String>)>| seen.get(thread).is_some_and(|s| s.0 == turn && s.1 >= DUPE_NOTES);
        if cwd.is_empty() || spent(&self.dupe_notes.lock().unwrap()) {
            return;
        }
        let new: Vec<_> = crate::mcp::added_symbols(cwd, rels).into_iter().filter(|s| matches!(s.kind, "fn" | "method")).collect();
        if new.is_empty() {
            return;
        }
        crate::graph::touch(cwd, rels);
        let at: Vec<(String, usize)> = new.iter().map(|s| (s.path.clone(), s.line)).collect();
        for (i, m) in crate::graph::clones_of(cwd, &at, DUPE_MIN, touched) {
            let s = &new[i];
            if !take_dupe_note(self.dupe_notes.lock().unwrap().entry(thread.to_string()).or_default(), turn, &format!("{}:{}", s.path, s.name)) {
                continue;
            }
            let text = format!(
                "Note: new fn {} at {}:{} is ~{}% similar to {} at {}:{}. Reuse it if it fits.",
                s.name, s.path, s.line, (m.score * 100.0).round() as u32, m.sym.name, m.sym.path, m.sym.line
            );
            if self.deliver(provider, thread, turn, &text).is_ok() {
                self.edit_turn(thread, turn, |t| t.items.push(Item::new(Kind::Notice, text)));
            }
        }
    }

    /// Name of the thread whose edit a whole-file write of `file` by `thread` would discard; see `overwrite_clash`.
    pub(crate) fn write_clash(&self, thread: &str, file: &str) -> Option<String> {
        let st = self.lock();
        let t = st.thread(thread)?;
        let root = st.project(&t.project).map(|p| p.path.clone()).unwrap_or_default();
        overwrite_clash(&st, t, &rel_path(&thread_dir(&st, t), &root, file), unix_now())
    }

    /// Move an idle or failed thread to another provider; a failed thread's last message is sent again there.
    pub fn switch_provider(self: &Arc<Self>, thread: &str, provider: Provider, model: &str, effort: Option<&str>) -> bool {
        self.switch_with(thread, provider, model, effort, None)
    }

    fn switch_with(self: &Arc<Self>, thread: &str, provider: Provider, model: &str, effort: Option<&str>, picks: Option<Picks>) -> bool {
        self.ensure_loaded(thread);
        let Some(resend) = self.apply_switch(thread, provider, model, effort, picks) else { return false };
        if let Some((text, images)) = resend
            && let Some(start) = self.prepare_send(thread, &text, images)
        {
            self.launch_asked(thread, start);
        }
        true
    }

    /// Change an idle thread's model or effort. The same provider keeps its session (Claude restarts
    /// its process with the new flags on the next send); another provider starts over with a handoff.
    pub fn set_model(self: &Arc<Self>, thread: &str, provider: Provider, model: &str, effort: Option<&str>) -> bool {
        let picks = self.lock().picks_on(thread, provider, model);
        self.set_choice(thread, provider, model, effort, picks)
    }

    pub fn set_plain_model(self: &Arc<Self>, thread: &str, provider: Provider, model: &str, effort: Option<&str>) -> bool {
        let same = self.lock().thread(thread).is_some_and(|t| t.provider == provider && t.model == model && !t.auto);
        let mut picks = if same { self.lock().picks_on(thread, provider, model) } else { Picks::new() };
        picks.remove(crate::options::ULTRACODE);
        self.set_choice(thread, provider, model, effort, picks)
    }

    pub fn set_choice(self: &Arc<Self>, thread: &str, provider: Provider, model: &str, effort: Option<&str>, picks: Picks) -> bool {
        let effort = effort.filter(|e| !e.is_empty());
        if model == AUTO {
            return self.set_auto(thread);
        }
        if !self.lock().thread(thread).is_some_and(|t| t.provider == provider) {
            return self.switch_with(thread, provider, model, effort, Some(picks));
        }
        self.update(|st| {
            let Some(t) = st.thread_mut_if(thread, |t| !t.busy()) else { return false };
            if t.provider != provider {
                return false;
            }
            if t.model != model {
                t.harness.routed = None;
            }
            (t.model, t.effort, t.context_window, t.auto, t.options) = (model.into(), effort.map(str::to_string), 0, false, picks);
            self.kill_agent(thread);
            self.save_thread(t);
            self.store.save_meta(st);
            true
        })
    }

    pub fn use_last_options(&self, thread: &str) {
        self.update(|st| {
            let Some(model) = st.thread(thread).filter(|t| !t.auto).map(|t| t.model.clone()) else { return };
            let picks = st.last_picks(&model);
            if let Some(t) = st.thread_mut(thread) {
                t.options = picks;
            }
        });
    }

    /// The move an Auto thread set to ask is waiting on.
    pub fn auto_offer(&self, thread: &str) -> Option<(Provider, String)> {
        let st = self.lock();
        let next = auto_next(&st, st.thread(thread)?)?;
        Some((next.provider, next.model))
    }

    /// Let Leo pick this idle thread's model from now on.
    fn set_auto(self: &Arc<Self>, thread: &str) -> bool {
        self.ensure_loaded(thread);
        self.update(|st| {
            st.thread(thread).filter(|t| !t.busy())?;
            let (provider, model) = auto_start(st)?;
            let t = st.thread_mut(thread)?;
            if t.provider == provider {
                (t.model, t.effort, t.context_window, t.harness.routed) = (model, None, 0, None);
            } else {
                move_to(t, provider, &model, None, None);
            }
            t.auto = true;
            self.kill_agent(thread);
            self.save_thread(t);
            self.store.save_meta(st);
            Some(())
        })
        .is_some()
    }

    /// Move an Auto thread that is running out before its next message; the reason, when it moved.
    fn auto_apply(&self, t: &mut Thread, next: Option<AutoNext>) -> String {
        let Some(next) = next else { return String::new() };
        if next.ask {
            let note = format!("{}. Switch to {}?", next.why, next.provider.short_label());
            if !t.items.iter().any(|i| i.detail == ASK_MOVE_NOTE && i.text == note) {
                let mut item = Item::new(Kind::Notice, note);
                item.detail = ASK_MOVE_NOTE.into();
                t.items.push(item);
            }
            return String::new();
        }
        move_to(t, next.provider, &next.model, None, None);
        self.kill_agent(&t.id);
        next.why
    }

    /// The state change of `switch_provider`; `None` means refused, `Some(resend)` means applied.
    fn apply_switch(&self, thread: &str, provider: Provider, model: &str, effort: Option<&str>, picks: Option<Picks>) -> Option<Option<(String, Vec<String>)>> {
        self.update(|st| {
            let enabled = st.settings.prefs(provider).enabled;
            let t = st.thread_mut_if(thread, |t| !t.busy())?;
            let name = provider.spoken();
            if !enabled {
                t.items.push(Item::new(Kind::Notice, format!("{name} is turned off in Settings")));
                self.save_thread(t);
                return None;
            }
            let resend = (t.status == Status::Failed).then(|| unfinished_request(t)).flatten();
            move_to(t, provider, model, effort, resend.as_ref().map(|(text, _)| text.as_str()));
            t.auto &= picks.is_none();
            t.options = picks.unwrap_or_default();
            if let Some(left) = &mut t.left {
                let notice = Item::new(Kind::Notice, format!("{CONTINUING}{name}"));
                left.notice = Some(notice.id.clone());
                t.items.push(notice);
            }
            self.kill_agent(thread);
            self.save_thread(t);
            self.store.save_meta(st);
            Some(resend)
        })
    }

    pub fn cancel_resume(&self, thread: &str) {
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                (t.resume_at, t.resume_text) = (None, None);
                self.store.save_meta(st);
            }
        });
    }

    /// Launch scheduled retries outside the state lock.
    pub(crate) fn resume_due(self: &Arc<Self>, now: i64) {
        for (id, start) in self.prepare_due(now) {
            self.launch_turn(&id, start);
        }
    }

    /// Claim each retry and start its turn in one state update so it cannot race a manual send.
    fn prepare_due(&self, now: i64) -> Vec<(String, TurnStart)> {
        let due = |t: &Thread| t.resume_at.is_some_and(|at| at <= now);
        let pending: Vec<_> = self
            .lock()
            .threads
            .iter()
            .filter(|t| due(t))
            .map(|t| (t.id.clone(), t.loaded))
            .collect();
        if pending.is_empty() {
            return Vec::new();
        }
        for (id, loaded) in pending {
            if !loaded {
                self.ensure_loaded(&id);
            }
        }
        self.update(|st| {
            let mut starts = vec![];
            let mut cleared = false;
            let mut room = st.settings.max_procs.saturating_sub(st.threads.iter().filter(|t| t.busy()).count());
            for t in st.threads.iter_mut().filter(|t| t.loaded && due(t)) {
                let on = st.settings.prefs(t.provider).enabled;
                let starts_work = t.resume_text.is_some() && !t.archived && t.status == Status::Failed && on;
                if starts_work && room == 0 {
                    continue;
                }
                t.resume_at = None;
                t.rev += 1;
                cleared = true;
                if let Some(text) = t.resume_text.take()
                    && !t.archived
                    && t.status == Status::Failed
                    && on
                {
                    let images = unfinished_request(t).filter(|(again, _)| *again == text).map(|(_, images)| images).unwrap_or_default();
                    if text.trim().is_empty() && images.is_empty() {
                        continue;
                    }
                    t.harness.pokes = 0;
                    self.cancel_measure(t);
                    t.items.push(Item::new(Kind::Notice, RESUMING));
                    let start = begin_turn_with(t, text, images);
                    self.log_turn_start(t, false);
                    self.save_thread(t);
                    starts.push((t.id.clone(), start));
                    room -= 1;
                }
            }
            if cleared {
                self.store.save_meta(st);
            }
            starts
        })
    }

    /// Take a queued message out, returning its text and images so the composer can hold them again.
    /// Take queued message `index` back, only if it is still this one: the queue may have drained meanwhile.
    pub fn unqueue(&self, thread: &str, index: usize, text: &str, images: &[String]) -> Option<(String, Vec<String>)> {
        self.update(|st| {
            let taken = st.thread_mut_if(thread, |t| t.queued_is(index, text, images))?.queue_take(index);
            self.store.save_meta(st);
            Some(taken)
        })
    }

    pub fn queue_up(&self, thread: &str, index: usize, text: &str, images: &[String]) {
        self.update(|st| {
            let Some(t) = st.thread_mut_if(thread, |t| index > 0 && t.queued_is(index, text, images)) else { return };
            let (text, images) = t.queue_take(index);
            t.queue_insert(index - 1, text, images);
            self.store.save_meta(st);
        });
    }

    pub fn send_queued_now(self: &Arc<Self>, thread: &str, index: usize, text: &str) -> Result<(), Option<String>> {
        self.ensure_loaded(thread);
        match self.take_queued(thread, index, text)? {
            QueuedSend::Steer(steer) => self.spawn_steer(thread, steer, text.to_string(), index),
            QueuedSend::NewTurn(images) => {
                let paths = images.into_iter().map(std::path::PathBuf::from).collect();
                self.send_with(thread, text, paths);
            }
        }
        Ok(())
    }

    pub(crate) fn queued_send_blocked(&self, t: &Thread, text: &str, images: &[String]) -> Option<&'static str> {
        let waiting = self.retried.lock().unwrap().get(&t.id).is_some_and(|r| r.waiting && r.turn == t.turn && t.status == Status::Running);
        if !(t.busy() && !waiting) {
            return None;
        }
        if !images.is_empty() {
            Some("Messages with images wait for the next turn")
        } else if t.status == Status::Stopping {
            Some("The turn is stopping")
        } else if t.worktree_pending {
            Some("Waiting for the worktree to be ready")
        } else if text.trim_start().starts_with('/') {
            Some("Commands wait for their own turn")
        } else if self.turn_ending(t) {
            Some("The current turn is finishing")
        } else {
            None
        }
    }

    fn take_queued(&self, thread: &str, index: usize, text: &str) -> Result<QueuedSend, Option<String>> {
        self.update(|st| {
            let Some(t) = st.thread(thread) else { return Err(None) };
            if t.queue.get(index).map(String::as_str) != Some(text) {
                return Err(None);
            }
            let images = t.queue_images.get(index).cloned().unwrap_or_default();
            let waiting = self.retried.lock().unwrap().get(thread).is_some_and(|r| r.waiting && r.turn == t.turn && t.status == Status::Running);
            let steering = t.busy() && !waiting;
            if let Some(why) = self.queued_send_blocked(t, text, &images) {
                return Err(Some(why.into()));
            }
            let enabled = st.settings.prefs(t.provider).enabled;
            let t = st.thread_mut(thread).ok_or(None)?;
            if !steering && !enabled {
                let why = format!("{} is turned off in Settings", t.provider.short_label());
                t.items.push(Item::new(Kind::Notice, why.clone()));
                self.save_thread(t);
                return Err(Some(why));
            }
            let (text, images) = t.queue_take(index);
            let action = if steering { QueuedSend::Steer(record_steer(t, &text)) } else { QueuedSend::NewTurn(images) };
            self.store.save_meta(st);
            Ok(action)
        })
    }

    pub(crate) fn add_worktree(&self, project: &str, repo: &str, name: &str, base: Option<&str>) -> Result<(String, String), String> {
        let (prefix, hooks) = {
            let st = self.lock();
            (st.branch_prefix(project).to_string(), !st.unread_fixes.iter().any(|dir| Path::new(dir).starts_with(repo)))
        };
        let (path, branch) = crate::git::add_worktree_from(repo, name, &prefix, base, hooks)?;
        if prefix != BRANCH_PREFIX || self.lock().worktree_branches.contains_key(&path) {
            self.update(|st| {
                if prefix == BRANCH_PREFIX {
                    st.worktree_branches.remove(&path);
                } else {
                    st.worktree_branches.insert(path.clone(), branch.clone());
                }
                self.store.save_meta(st);
            });
        }
        Ok((path, branch))
    }

    fn add_worktree_from(&self, project: &str, repo: &str, thread: &str, from: &BranchFrom, base: Option<&str>) -> Result<(String, String), String> {
        let spare = &thread[..thread.len().min(4)];
        let Some(number) = from.pull else {
            let prefix = self.lock().branch_prefix(project).to_string();
            return self.add_worktree(project, repo, &crate::git::free_name(repo, &from.name, &prefix, spare), base);
        };
        let (path, branch) = crate::git::add_pull_worktree(repo, &crate::git::free_name(repo, &format!("pr-{number}"), "", spare), from)?;
        self.update(|st| {
            st.worktree_branches.insert(path.clone(), branch.clone());
            self.store.save_meta(st);
        });
        Ok((path, branch))
    }

    fn prepare_worktree(&self, thread: &str, turn: u64, fresh: Option<String>) -> bool {
        let (project, repo, name, from, base) = {
            let st = self.lock();
            let Some(t) = st.thread(thread).filter(|t| t.turn == turn && t.status == Status::Running) else { return false };
            if !t.worktree_pending {
                return true;
            }
            let Some(project) = st.project(&t.project) else { return false };
            let name = worktree_name(&t.name, thread);
            (project.id.clone(), project.path.clone(), if turn == 1 { name } else { format!("{name}-{turn}") }, t.harness.from.clone(), t.worktree_base.clone().or(fresh))
        };
        let added = match &from {
            Some(from) => self.add_worktree_from(&project, &repo, thread, from, base.as_deref()),
            None => self.add_worktree(&project, &repo, &name, base.as_deref()),
        };
        let (path, branch) = match added {
            Ok(pair) => pair,
            Err(error) => {
                self.finish_turn(thread, turn, TurnEnd::Failed(format!("Could not create worktree. Fix the Git error and retry.\n{error}")));
                return false;
            }
        };
        let attached = self.update(|st| {
            let Some(t) = st.thread_mut_if(thread, |t| t.worktree_pending && t.turn == turn) else {
                return false;
            };
            t.cwd = Some(path.clone());
            t.worktree_pending = false;
            let launch = t.status == Status::Running;
            self.store.save_meta(st);
            launch
        });
        if !attached && self.lock().thread(thread).is_none_or(|t| t.cwd.as_deref() != Some(path.as_str())) {
            let _ = crate::git::remove_worktree(&repo, &path);
            // A pull request's branch may have been here before and hold commits.
            if from.is_none_or(|from| from.pull.is_none()) {
                let _ = crate::git::git_timed(&repo, &["branch", "-D", "--", &branch], crate::git::READ_TIMEOUT);
            }
        }
        attached
    }

    pub(crate) fn with_journal(&self, thread: &str, text: String) -> String {
        match self.memory.journal_view(&self.store, thread) {
            Some(view) if !text.starts_with('/') => format!("{text}\n\n{JOURNAL_HEADER}\n{view}"),
            _ => text,
        }
    }

    /// Opens a turn for one the provider began on its own after `after` ended. `register` tells the
    /// adapter the turn's number at once, so a Stop finds it; Git is read off the provider's reader.
    pub(crate) fn follow_up_turn(self: &Arc<Self>, thread: &str, provider: Provider, after: u64, register: impl FnOnce(u64)) -> Option<u64> {
        // `after` may still be saving its changes.
        self.wait_until(Duration::from_secs(15), |st| !st.thread(thread).is_some_and(|t| t.turn == after && t.busy()));
        self.ensure_loaded(thread);
        let turn = self.update(|st| {
            let t = st.thread_mut(thread).filter(|t| {
                t.loaded && !t.busy() && t.provider == provider && !t.archived && t.status != Status::Cancelled && !t.last_turn_stopped
            })?;
            let awaiting = std::mem::take(&mut t.harness.awaiting);
            let (_, turn, ..) = start_turn(t, String::new());
            (t.harness.awaiting, t.harness.self_started) = (awaiting, true);
            self.cancel_measure(t);
            self.log_turn_start(t, false);
            self.store.save_meta(st);
            Some(turn)
        })?;
        register(turn);
        if self.lock().thread(thread).is_some_and(|t| t.turn == turn && t.status == Status::Stopping) {
            self.interrupt(thread, provider, turn);
        }
        let (core, id) = (self.clone(), thread.to_string());
        std::thread::spawn(move || core.snapshot_turn(&id, turn));
        Some(turn)
    }

    pub(crate) fn launch_turn(self: &Arc<Self>, thread: &str, (provider, turn, text, images): TurnStart) {
        let (core, id) = (self.clone(), thread.to_string());
        std::thread::spawn(move || {
            core.lift_workers(&id);
            core.end_fix_shells();
            if let Err(error) = core.keep_home(&id) {
                core.end_turn(&id, turn, TurnEnd::SendFailed(error));
                core.wake(&id);
                return;
            }
            let base = core.choose_start(&id, turn);
            let prepared = {
                let _cleanup = core.worktree_cleanup.lock().unwrap();
                core.restore_thread_worktree(&id).map(|()| core.prepare_worktree(&id, turn, base))
            };
            let prepared = prepared.unwrap_or_else(|error| {
                core.end_turn(&id, turn, TurnEnd::SendFailed(format!("Could not restore the worktree: {error}")));
                false
            });
            if prepared {
                core.mark_fix(&id);
            }
            if !prepared || !core.set_up_worktree(&id, turn) {
                core.wake(&id);
                return;
            }
            if !core.wait_for_program(provider, &id, turn) {
                core.wake(&id);
                return;
            }
            let compact = core.compacting.lock().unwrap().get(&id) == Some(&turn);
            if !compact {
                core.snapshot_turn(&id, turn);
            }
            let fresh = provider != Provider::Codex && core.lock().thread(&id).is_some_and(State::starts_fresh_captain);
            let text = if fresh && !compact { core.with_journal(&id, text) } else { text };
            if let Err(e) = core.send_turn(provider, &id, turn, &text, &images, compact) {
                core.end_turn(&id, turn, TurnEnd::SendFailed(e));
            }
        });
    }

    /// A new or restored worktree gets the project's local files and runs its setup command, once per command.
    /// False when the turn was stopped meanwhile.
    fn set_up_worktree(self: &Arc<Self>, thread: &str, turn: u64) -> bool {
        let (repo, path, command, fixing, guarded) = {
            let st = self.lock();
            let Some(t) = st.thread(thread).filter(|t| t.active_turn(turn)) else { return false };
            let (Some(project), Some(path)) = (st.project(&t.project), &t.cwd) else { return true };
            let guarded = t.fixing() || t.walled || t.harness.from.as_ref().is_some_and(|from| from.fork);
            (project.path.clone(), path.clone(), project.setup.clone(), t.fixing(), guarded)
        };
        if guarded && crate::git::managed_worktree(&repo, &path).is_some() {
            crate::git::never_clean_up(&repo, &path);
        }
        // A setup command runs the folder's code outside every sandbox. Marked as done, so no later turn runs it on what a fix leaves.
        if fixing {
            if let Ok(dir) = crate::git::worktree_git_dir(&repo, &path) {
                let _ = std::fs::write(dir.join(crate::git::SET_UP), command);
            }
            return true;
        }
        // A stranger wrote the code on a fork's branch: it gets neither this Mac's .env files nor a command run on its own.
        if crate::git::managed_worktree(&repo, &path).is_none_or(|branch| branch.starts_with(crate::git::FORK_BRANCH)) {
            return true;
        }
        let wanted = || {
            !self.closing.load(Ordering::Acquire)
                && self.lock().thread(thread).is_some_and(|t| t.turn == turn && t.status == Status::Running)
        };
        let mut ours = false;
        while !ours && wanted() {
            ours = self.setting_up.lock().unwrap().insert(path.clone());
            if !ours {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if ours {
            self.run_setup(thread, &repo, &path, &command, &wanted);
            self.setting_up.lock().unwrap().remove(&path);
        }
        if wanted() {
            return true;
        }
        if self.lock().thread(thread).is_some_and(|t| t.turn == turn && t.status == Status::Stopping) {
            self.end_turn(thread, turn, TurnEnd::Stopped(None));
        }
        false
    }

    fn run_setup(&self, thread: &str, repo: &str, path: &str, command: &str, wanted: &dyn Fn() -> bool) {
        let Ok(marker) = crate::git::worktree_git_dir(repo, path).map(|dir| dir.join(crate::git::SET_UP)) else { return };
        if std::fs::read_to_string(&marker).is_ok_and(|done| done == command) {
            return;
        }
        if let Err(error) = crate::git::copy_ignored(repo, path) {
            self.notice(thread, format!("Could not copy local files into the worktree: {error}"));
        }
        if !command.is_empty() && wanted() {
            let Ok(folder) = crate::git::in_worktree(repo, Path::new(path)).map(|f| f.to_string_lossy().into_owned()) else { return };
            self.notice(thread, format!("Setting up the worktree: {command}"));
            let envs = [("LEO_PROJECT_ROOT", repo), ("LEO_WORKTREE_PATH", folder.as_str())];
            let mut group = None;
            let ran = run_shell(command, &folder, &envs, true, SETUP_TIMEOUT, |pid| {
                group = Some(pid);
                self.add_pid(pid);
            }, || !wanted());
            if let Some(pid) = group {
                self.remove_pid(pid);
            }
            // A long silent setup is not a silent agent.
            self.edit(thread, |_| {});
            if let Err((why, tail)) = ran
                && wanted()
            {
                self.notice(thread, format!("Worktree setup failed ({why}). The agent starts anyway.\n{}", tail.trim()));
            }
        }
        if wanted() {
            let _ = std::fs::write(marker, command);
            crate::git::allow_clean_up(repo, path);
        }
    }

    /// A setup that was just stopped may still be winding down in the folder.
    fn wait_for_setup(&self, path: &str) {
        let deadline = Instant::now() + STOP_LIMIT;
        while self.setting_up.lock().unwrap().contains(path) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Capture the files before the turn, also using the tree for undo on new user messages.
    fn snapshot_turn(&self, thread: &str, turn: u64) {
        let (item, dir) = {
            let st = self.lock();
            let Some(t) = st.thread(thread).filter(|t| t.active_turn(turn) && !t.scout) else { return };
            let mut windows = self.change_turns.lock().unwrap();
            windows.retain(|id, w| st.thread(id).is_some_and(|t| t.active_turn(w.turn)));
            if windows.get(thread).is_some_and(|w| w.turn == turn) {
                return;
            }
            let dir = thread_dir(&st, t);
            if dir.is_empty() {
                return;
            }
            let mut shared = false;
            for (id, window) in windows.iter_mut() {
                if id != thread && window.dir == dir {
                    window.shared = true;
                    shared = true;
                }
            }
            windows.insert(thread.to_string(), ChangeTurn {
                turn, dir: dir.clone(), before: None, reported: HashSet::new(), shared, ending: false,
            });
            let item = t.items.iter().rev().find(|i| i.kind != Kind::Notice).filter(|i| {
                !t.is_worker() && i.kind == Kind::User && i.detail != STEER_DETAIL && i.detail != AUTO_DETAIL && i.snapshot.is_none()
            }).map(|i| i.id.clone());
            (item, dir)
        };
        let at = unix_now();
        if let Ok(tree) = crate::git::snapshot(&dir, Duration::from_secs(10)) {
            if let Some(window) = self.change_turns.lock().unwrap().get_mut(thread).filter(|w| w.turn == turn) {
                window.before = Some(tree.clone());
            }
            if let Some(item) = item {
                self.edit_turn(thread, turn, |t| {
                    if let Some(i) = t.item_mut(&item) {
                        i.snapshot = Some(format!("{tree}@{at}"));
                    }
                });
            }
        }
    }

    fn save_turn_changes(&self, thread: &str, turn: u64, dir: &str, before: &str) {
        let deadline = Instant::now() + Duration::from_secs(3);
        let result = crate::git::snapshot(dir, deadline.saturating_duration_since(Instant::now())).and_then(|after| {
            let paths = crate::git::edited_paths(dir, before, &after, deadline.saturating_duration_since(Instant::now()))?;
            Ok((after, paths))
        });
        let lines = result.as_ref().ok().and_then(|(after, _)| crate::git::line_counts(dir, before, after, Duration::from_secs(3)).ok());
        self.update(|st| {
            let mut windows = self.change_turns.lock().unwrap();
            if !windows.get(thread).is_some_and(|w| w.turn == turn) {
                return;
            }
            let window = windows.remove(thread).unwrap();
            if let (Ok((after, paths)), Some(t)) = (result, st.thread_mut_if(thread, |t| t.active_turn(turn))) {
                let mut changed = TurnChanged { turn, ..Default::default() };
                // shortcut: concurrent turns in one checkout can only claim paths their provider reported.
                for path in paths.into_iter().filter(|p| !window.shared || window.reported.contains(p)) {
                    if let Some((added, removed)) = lines.as_ref().and_then(|lines| lines.get(&path)) {
                        changed.files += 1;
                        changed.added += added;
                        changed.removed += removed;
                    }
                    t.change_trees.entry(path).or_insert_with(|| (before.to_owned(), String::new())).1 = after.clone();
                }
                t.harness.changed = (changed.files > 0).then_some(changed);
            }
        });
    }

    /// Whether files may be put back for `thread`: it, its workers and every thread in its folder are idle.
    pub fn can_undo(&self, thread: &str) -> bool {
        let st = self.lock();
        let Some(t) = st.thread(thread) else { return false };
        let dir = thread_dir(&st, t);
        !t.busy()
            && !st.descendants(thread).iter().filter_map(|id| st.thread(id)).any(|c| c.busy())
            && !st.threads.iter().any(|o| !o.archived && o.busy() && thread_dir(&st, o) == dir)
    }

    /// (folder, snapshot) of person's message `item`, when nothing is running there.
    fn undo_target(&self, thread: &str, item: &str) -> Result<(String, String), String> {
        if !self.can_undo(thread) {
            return Err("Wait until nothing is running in this folder".into());
        }
        let st = self.lock();
        let t = st.thread(thread).ok_or("The thread is gone")?;
        let snap = t.items.iter().find(|i| i.id == item).and_then(|i| i.snapshot.clone()).ok_or("No snapshot for this message")?;
        Ok((thread_dir(&st, t), snap))
    }

    /// How many files undoing to message `item` would change. Runs git: call it off the UI thread.
    pub fn undo_count(&self, thread: &str, item: &str) -> Result<usize, String> {
        let _cleanup = self.worktree_cleanup.lock().unwrap();
        self.restore_thread_worktree(thread).and_then(|()| self.undo_target(thread, item))
            .and_then(|(dir, snap)| crate::git::undo_count(&dir, &snap))
            .inspect_err(|e| self.notice(thread, format!("Could not undo: {e}")))
    }

    /// Put the folder's files back to how they were before message `item`; a notice says how it went.
    /// Runs git: call it off the UI thread.
    pub fn undo(&self, thread: &str, item: &str) {
        let _cleanup = self.worktree_cleanup.lock().unwrap();
        match self.restore_thread_worktree(thread).and_then(|()| self.undo_target(thread, item)).and_then(|(dir, snap)| crate::git::restore(&dir, &snap, thread)) {
            Ok((n, root, saved)) => {
                let _ = crate::git::forget_brought(&root, thread);
                let rewound = self.lock().thread(thread).is_some_and(|t| t.items.iter().any(|i| i.id == item && i.text == REWOUND));
                let remembers = if rewound { "" } else { STILL_REMEMBERS };
                let mut notice = Item::new(Kind::Notice, format!(
                    "{UNDONE} ({n} files).{remembers} To recover the previous files: git -C \"{root}\" restore --source={saved} -- ."
                ));
                if let Ok(expected) = crate::git::snapshot(&root, Duration::from_secs(10)) {
                    notice.detail = expected;
                }
                self.edit(thread, |t| {
                    t.harness.changed = None;
                    t.items.push(notice);
                    self.save_thread(t);
                });
                self.update(|st| self.store.save_meta(st));
            }
            Err(e) => self.notice(thread, format!("Could not undo: {e}")),
        }
    }

    /// Put the files back as the last undo found them, once nothing is running in the folder. Runs git: call it off the UI thread.
    pub fn redo(&self, thread: &str, notice: &str) {
        let _cleanup = self.worktree_cleanup.lock().unwrap();
        let dir = if self.can_undo(thread) {
            let st = self.lock();
            st.thread(thread).and_then(|t| {
                let item = t.last_own_item().filter(|i| i.id == notice && !i.detail.is_empty() && i.text.starts_with(UNDONE))?;
                Some((thread_dir(&st, t), item.detail.clone()))
            }).ok_or("No current undo to redo".to_string())
        } else {
            Err("Wait until nothing is running in this folder".to_string())
        };
        let text = match self.restore_thread_worktree(thread).and(dir).and_then(|(dir, expected)| crate::git::redo(&dir, thread, &expected)) {
            Ok((n, root, saved)) => format!("Redone: files are back as before the undo ({n} files). Undo again: git -C \"{root}\" restore --source={saved} -- ."),
            Err(e) => format!("Could not redo: {e}"),
        };
        self.notice(thread, text);
    }

    /// Review uncommitted changes, the last user turn, or the whole branch.
    pub fn review(self: &Arc<Self>, thread: &str, arg: &str) {
        let scope = arg.trim();
        if !matches!(scope, "" | "last" | "branch") {
            return self.notice(thread, "Use /leo:review, /leo:review last, or /leo:review branch");
        }
        if scope == "last" {
            self.ensure_loaded(thread);
        }
        let st = self.lock();
        let Some(t) = st.thread(thread).filter(|t| !t.worktree_pending) else { return };
        let dir = thread_dir(&st, t);
        let base = last_request(&t.items).and_then(|i| i.snapshot.as_deref()).and_then(|s| s.split('@').next()).map(str::to_owned);
        drop(st);
        if scope.is_empty() {
            return self.send(thread, &review_request(&dir, None));
        }
        let (core, id) = (self.clone(), thread.to_string());
        let last = scope == "last";
        std::thread::spawn(move || {
            let prompt = if last {
                base.filter(|base| !base.is_empty() && base.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or_else(|| "the last turn has no Git snapshot".to_string())
                    .and_then(|base| crate::git::snapshot(&dir, Duration::from_secs(10)).map(|now| review_last_request(&dir, &base, &now)))
            } else {
                crate::git::merge_base(&dir).map(|base| review_request(&dir, Some(&base)))
            };
            match prompt {
                Ok(prompt) => core.send(&id, &prompt),
                Err(e) => core.notice(&id, format!("Could not prepare the review: {e}")),
            }
        });
    }

    /// A new top-level thread like `thread` (project, provider, model, effort, folder) whose handoff carries
    /// its conversation before item `upto`, or all of it; `setup` adjusts it before it is saved.
    fn branch(&self, thread: &str, upto: Option<&str>, taken: impl FnOnce(&State) -> Option<String>, setup: impl FnOnce(&mut Thread)) -> Option<String> {
        self.ensure_loaded(thread);
        let (project, provider, model, effort, cwd, walled, auto, asks, carried) = {
            let st = self.lock();
            let t = st.thread(thread)?;
            if t.worktree_pending || t.project.is_empty() {
                return None;
            }
            let mut before = t.clone();
            let floor = if t.is_worker() && t.fixing() { t.items.len() } else { lifted_floor(t) };
            if let Some(item) = upto {
                let at = t.items.iter().position(|i| i.id == item)?;
                before.items.truncate(at + usize::from(t.items[at].kind != Kind::User));
                // Later messages and edits are not part of the conversation up to here.
                (before.queue, before.touched_paths) = (vec![], vec![]);
            }
            before.items.drain(..floor.min(before.items.len()));
            (t.project.clone(), t.provider, t.model.clone(), (t.effort.clone(), t.options.clone()), t.cwd.clone(), t.walled, t.auto, st.told_to_ask(t), handoff_body(&before, None))
        };
        Some(self.update(|st| {
            if let Some(id) = taken(st) {
                return id;
            }
            let t = blank_thread(st, &project, provider, &model, None);
            ((t.effort, t.options), t.cwd, t.handoff) = (effort, cwd, Some(wrap_handoff(provider, &carried)));
            (t.walled, t.auto, t.last_active) = (walled, auto, unix_now());
            t.approvals = asks.then_some(false);
            t.inherited = (!carried.is_empty()).then_some(carried);
            setup(t);
            let id = t.id.clone();
            self.store.save_meta(st);
            id
        }))
    }

    /// A new thread that continues from before person's message `item`, or from after a reply; returns its id.
    pub fn fork(&self, thread: &str, item: &str) -> Option<String> {
        let folder = self.lock().thread(thread).and_then(|t| t.folder.clone());
        self.branch(thread, Some(item), |_| None, |t| t.folder = folder)
    }

    pub fn rewind(&self, thread: &str, item: &str) -> Option<(String, Vec<String>)> {
        self.ensure_loaded(thread);
        self.update(|st| {
            if st.descendants(thread).iter().filter_map(|id| st.thread(id)).any(|c| c.busy()) {
                return None;
            }
            let t = st.thread_mut_if(thread, |t| t.loaded && !t.busy() && !t.worktree_pending && t.parent.is_none())?;
            let at = t.items.iter().position(|i| i.id == item && i.kind == Kind::User)?;
            let mut removed = t.items.split_off(at);
            let snapshot = removed.iter().filter(|i| i.kind == Kind::User).find_map(|i| i.snapshot.clone());
            let undone = removed.iter().rposition(|i| i.kind == Kind::Notice && i.text.starts_with(UNDONE)).map(|n| removed.swap_remove(n));
            let removed = removed.swap_remove(0);
            self.cancel_measure(t);
            // The notice that marked the fix's end may have been removed with the rest, so it is written again.
            if in_fix(&t.items) {
                t.harness.pull.fixing.get_or_insert_default();
                lift_fix(t);
            }
            t.harness = Harness::default();
            let said = t.items.iter().any(|i| matches!(i.kind, Kind::User | Kind::Assistant));
            t.handoff = (said || t.inherited.is_some()).then(|| handoff(t, None));
            if !t.items.iter().any(|i| i.kind == Kind::Assistant) {
                t.recall = None;
            }
            (t.session, t.resume_at, t.resume_text, t.final_text) = (None, None, None, None);
            (t.status, t.last_turn_stopped) = (Status::Idle, false);
            t.reset_context();
            let mut notice = Item::new(Kind::Notice, REWOUND);
            notice.snapshot = snapshot;
            t.items.push(notice);
            t.items.extend(undone.map(|mut undo| {
                undo.text = undo.text.replace(STILL_REMEMBERS, "");
                undo
            }));
            self.kill_agent(thread);
            self.store.touch_attachments(&removed.attachments);
            self.save_thread(t);
            self.store.save_meta(st);
            Some((removed.text, removed.attachments))
        })
    }

    /// `/leo:btw <question>`: a read-only top-level thread with this thread's context; returns its id.
    pub fn side_question(self: &Arc<Self>, thread: &str, question: &str) -> Option<String> {
        let question = question.trim();
        if question.is_empty() {
            self.notice(thread, "Ask a question after /leo:btw");
            return None;
        }
        if self.lock().thread(thread).is_some_and(|t| t.project.is_empty()) {
            self.notice(thread, "Side questions need a project thread");
            return None;
        }
        let id = self.side_thread(thread, question)?;
        if let Some(start) = self.prepare_send(&id, question, vec![]) {
            self.launch_asked(&id, start);
        }
        Some(id)
    }

    fn side_thread(&self, thread: &str, question: &str) -> Option<String> {
        self.branch(thread, None, |_| None, |t| {
            t.scout = true;
            t.title = format!("btw: {}", title_from(question));
        })
    }

    pub fn open_side_chat(&self, source: &str) -> Option<String> {
        let (source_title, freed, (provider, model, effort, auto)) = {
            let st = self.lock();
            let t = st.thread(source)?;
            if t.worktree_pending || t.project.is_empty() {
                return None;
            }
            if let Some(side) = st.side_chat(source) {
                return Some(side.id.clone());
            }
            if t.fixing() {
                return None;
            }
            let (provider, model, effort) = st.model_override(&t.project).cloned().unwrap_or_else(|| side_chat_defaults(&st.settings));
            let (provider, model, auto) = resolve_auto(&st, provider, &model);
            (t.title.clone(), t.approvals == Some(true) && st.own_rules(t).is_none(), (provider, model, effort, auto))
        };
        self.branch(source, None, |st| st.side_chat(source).map(|t| t.id.clone()), |t| {
            let carried = t.inherited.clone().unwrap_or_default();
            t.side_of = Some(source.to_string());
            t.scout = false;
            if freed {
                t.approvals = Some(true);
            }
            (t.provider, t.model, t.auto, t.options) = (provider, model, auto, Picks::new());
            t.effort = Some(effort);
            t.handoff = Some(wrap_handoff(provider, &carried));
            t.title = format!("Side chat: {source_title}");
        })
    }

    pub fn trash_side_chat(self: &Arc<Self>, source: &str) {
        let ids: Vec<String> = self.lock().side_chats(source).map(|t| t.id.clone()).collect();
        for id in ids {
            self.delete_inner(&id, false);
        }
    }

    /// Ask a thread and its busy workers to stop; each is confirmed by its provider or timed out.
    pub fn stop(self: &Arc<Self>, thread: &str) {
        self.end_measuring(thread);
        self.cancel_check(thread);
        self.stop_threads(thread, true, false, &|_| true);
    }

    /// Like `stop`, but leaves the thread's workers running.
    pub fn stop_only(self: &Arc<Self>, thread: &str) {
        self.end_measuring(thread);
        self.cancel_check(thread);
        self.stop_threads(thread, false, false, &|_| true);
    }

    /// Stop also ends a goal loop waiting on its metric; the thread is idle then, so `stop_threads` skips it.
    fn end_measuring(&self, thread: &str) {
        let mut st = self.lock();
        if let Some(t) = st.thread_mut_if(thread, |t| t.harness.measuring) {
            self.cancel_measure(t);
            self.save_thread(t);
        }
    }

    /// Drop a goal metric run: kill its process group and settle the "Measuring…" notice.
    fn cancel_measure(&self, t: &mut Thread) {
        if let Some((_, pid)) = self.metrics.lock().unwrap().remove(&t.id)
            && pid != 0
        {
            kill_group(pid);
        }
        if std::mem::take(&mut t.harness.measuring) {
            settle_measuring(t, MEASUREMENT_CANCELLED);
        }
    }

    /// Stop a turn whose agent collapsed part of its context; `finish_turn` then starts it over in a fresh session.
    pub(crate) fn stop_for_rebuild(self: &Arc<Self>, thread: &str) {
        if self.lock().thread(thread).is_some_and(|t| t.context.rebuilding > 0) {
            self.stop_threads(thread, false, true, &|_| true);
        }
    }

    /// `(done, total)` over a lead's direct workers, where done means not busy; `None` without workers.
    pub fn workers_settled(&self, lead: &str) -> Option<(usize, usize)> {
        let st = self.lock();
        let total = st.children(lead).count();
        (total > 0).then(|| (st.children(lead).filter(|c| !c.busy()).count(), total))
    }

    fn stop_threads(self: &Arc<Self>, thread: &str, cascade: bool, rebuild: bool, still: &dyn Fn(&Thread) -> bool) -> bool {
        let stopping = self.update(|st| {
            if !st.thread(thread).is_some_and(still) {
                return vec![];
            }
            if let Some(t) = st.thread_mut_if(thread, |t| !t.harness.awaiting.is_empty() || !t.harness.jobs.is_empty()) {
                t.harness.awaiting.clear();
                if !rebuild {
                    t.harness.jobs.clear();
                }
            }
            if !rebuild {
                hear_workers(st, thread);
            }
            let mut ids = if cascade { st.descendants(thread) } else { vec![] };
            ids.push(thread.to_string());
            let stopping: Vec<_> = ids
                .into_iter()
                .filter_map(|id| {
                    let t = st.thread_mut_if(&id, Thread::busy)?;
                    if rebuild && t.context.rebuilding == 0 {
                        return None;
                    } else if !rebuild {
                        t.context.rebuilding = 0;
                    }
                    if t.status == Status::Stopping {
                        return None;
                    }
                    t.status = Status::Stopping;
                    Some((id, t.provider, t.turn))
                })
                .collect();
            if !stopping.is_empty() {
                self.store.save_meta(st);
            }
            stopping
        });
        let stopped = !stopping.is_empty();
        for (id, provider, turn) in stopping {
            self.interrupt(&id, provider, turn);
            let core = self.clone();
            std::thread::spawn(move || {
                let confirmed = core
                    .wait_until(Duration::from_secs(10), |st| st.thread(&id).is_none_or(|t| t.turn != turn || t.status != Status::Stopping));
                if !confirmed {
                    core.expire_stop(&id, provider, turn);
                }
            });
        }
        stopped
    }

    /// Warn once per turn about a running thread with no provider output for `limit` and no tool step in
    /// flight (the working row shows that step and its time). A worker is stopped only after three times
    /// that, since a long build or test run is silent but healthy.
    pub(crate) fn check_stalls(self: &Arc<Self>, limit: Duration) {
        let silent = |t: &Thread| t.status == Status::Running && t.touched.is_some_and(|at| at.elapsed() >= limit);
        if !self.lock().threads.iter().any(silent) {
            return;
        }
        let workers: Vec<String> = self.update(|st| {
            let mut stalled = self.stalled.lock().unwrap();
            let mut workers = vec![];
            let quiet: Vec<_> = st.threads.iter().filter_map(|t| st.silence(t, limit).map(|s| (t.id.clone(), s))).collect();
            for (id, silence) in quiet {
                let Some(t) = st.thread_mut(&id) else { continue };
                if !t.mid_step() && stalled.get(&t.id) != Some(&t.turn) {
                    stalled.insert(t.id.clone(), t.turn);
                    let minutes = limit.as_secs().div_ceil(60);
                    let name = t.provider.short_label();
                    t.items.push(Item::new(Kind::Notice, format!("No response from {name} for {minutes} min")));
                    t.rev += 1;
                    self.log_event("watchdog", &t.id, json!({"turn": t.turn, "silent_s": silence.as_secs(), "action": "notice"}));
                }
                if t.is_worker() && silence >= limit * 3 {
                    workers.push(t.id.clone());
                }
            }
            workers
        });
        for id in workers {
            self.log_event("watchdog", &id, json!({"action": "stop"}));
            self.stop(&id);
        }
    }

    pub fn rename(&self, thread: &str, title: &str) {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                t.title = title.to_string();
            }
            self.store.save_meta(st);
        });
    }

    pub fn set_thread(&self, thread: &str, change: impl FnOnce(&mut Thread)) {
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                change(t);
            }
            self.store.save_meta(st);
        });
    }

    pub fn set_project_muted(&self, project: &str, muted: bool) {
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == project) {
                p.muted = muted;
            }
            self.store.save_meta(st);
        });
    }

    /// A project's display name; its folder on disk is unchanged.
    pub fn rename_project(&self, project: &str, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == project) {
                p.name = name.to_string();
            }
            self.store.save_meta(st);
        });
    }

    pub fn move_project(&self, project: &str, beside: &str, after: bool) {
        self.update(|st| {
            let Some(from) = st.projects.iter().position(|p| p.id == project).filter(|_| project != beside) else { return };
            let moved = st.projects.remove(from);
            let to = st.projects.iter().position(|p| p.id == beside).map_or(from, |at| at + usize::from(after));
            st.projects.insert(to, moved);
            self.store.save_meta(st);
        });
    }

    pub fn place_threads(&self, order: &[String]) {
        self.update(|st| {
            let places: HashMap<&str, u32> = order.iter().zip(1..).map(|(id, place)| (id.as_str(), place)).collect();
            for t in &mut st.threads {
                if let Some(place) = places.get(t.id.as_str()) {
                    t.place = *place;
                }
            }
            st.settings.sidebar_sort = crate::state::SidebarSort::Manual;
            self.store.save_meta(st);
        });
    }

    pub fn combine_projects(&self, project: &str, with: &str) -> Result<String, String> {
        let loose = |p: &Project| !p.holds_repos && p.parent.is_none();
        let (target, name) = {
            let st = self.lock();
            let (Some(a), Some(b)) = (st.project(project).filter(|p| loose(p)), st.project(with).filter(|p| p.id != project && (p.holds_repos || loose(p)))) else {
                return Err("These projects can't be combined.".into());
            };
            (b.clone(), format!("{} and {}", b.name, a.name))
        };
        let main = if target.holds_repos { target.id.clone() } else { uuid::Uuid::new_v4().to_string() };
        let folder = self.store.dir().with_extension(crate::state::COMBINED).join(&main);
        if !target.holds_repos {
            std::fs::create_dir_all(&folder).map_err(|e| format!("Could not make the project: {e}"))?;
        }
        let joined = self.update(|st| {
            let still = |id: &str| st.project(id).is_some_and(|p| p.id == main || loose(p));
            if !still(project) || !still(with) {
                return vec![];
            }
            let mut joining = vec![project.to_string()];
            if !target.holds_repos {
                let at = st.projects.iter().position(|p| p.id == with).unwrap_or_default();
                st.projects.insert(at, Project { id: main.clone(), name, path: folder.to_string_lossy().into_owned(), holds_repos: true, ..Project::default() });
                st.give_stacks();
                joining.insert(0, with.to_string());
            }
            let asked: Vec<String> = joining.iter().filter(|id| st.asks_first(id)).cloned().collect();
            for p in st.projects.iter_mut().filter(|p| joining.contains(&p.id)) {
                p.parent = Some(main.clone());
            }
            let loosened: Vec<String> = asked.into_iter().filter(|id| !st.asks_first(id)).collect();
            for p in st.projects.iter_mut().filter(|p| loosened.contains(&p.id)) {
                p.overrides.autonomous = Some(false);
            }
            self.store.save_meta(st);
            st.projects.iter().filter(|p| joining.contains(&p.id)).map(|p| (p.id.clone(), p.name.clone())).collect()
        });
        if joined.is_empty() {
            if !target.holds_repos {
                let _ = std::fs::remove_dir(&folder);
            }
            return Err("These projects changed. Try again.".into());
        }
        for (id, name) in &joined {
            self.memory.join(&self.store, id, name, &main);
        }
        Ok(main)
    }

    pub fn leave_project(&self, repo: &str) {
        let main = {
            let st = self.lock();
            st.project(repo).filter(|p| st.may_leave(p)).and_then(|p| p.parent.clone())
        };
        let Some(main) = main else { return };
        self.memory.copy_into(&self.store, &main, repo);
        self.update(|st| {
            let Some(group) = st.project(&main).cloned() else { return };
            st.projects.iter_mut().filter(|p| p.id == repo).for_each(|p| p.leave(&group));
            self.store.save_meta(st);
        });
        self.end_group(&main);
    }

    fn end_group(&self, main: &str) {
        let ended = self.update(|st| {
            let others: Vec<String> = st.repos(main).map(|p| p.id.clone()).collect();
            let used = st.threads.iter().any(|t| t.project == main) || st.schedules.iter().any(|s| s.project == main);
            let at = st.projects.iter().position(|p| p.id == main && p.combined()).filter(|_| others.len() < 2 && !used)?;
            let group = st.projects.remove(at);
            st.folders.retain(|f| f.project != group.id);
            st.projects.iter_mut().filter(|p| others.contains(&p.id)).for_each(|p| p.leave(&group));
            self.store.save_meta(st);
            Some((group, others))
        });
        let Some((group, others)) = ended else { return };
        for other in &others {
            self.memory.copy_into(&self.store, main, other);
        }
        self.store.remove_icon(main);
        self.memory.forget(&self.store, main);
        self.forget_pr_findings(main);
        self.viewed.forget(&self.store, main);
        let _ = std::fs::remove_dir(&group.path);
    }

    pub fn set_project_icon(&self, project: &str, icon: Icon) {
        let own = icon.picture == 0;
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == project) {
                p.icon = icon;
            }
            self.store.save_meta(st);
        });
        if own {
            self.store.remove_icon(project);
        }
    }

    pub fn set_project_picture(&self, project: &str, png: &[u8]) -> Result<(), String> {
        self.store.save_icon(project, png)?;
        self.set_project_icon(project, Icon { picture: crate::store::now_ms(), ..Default::default() });
        Ok(())
    }

    pub fn set_project_setup(&self, project: &str, command: &str) {
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == project) {
                p.setup = command.trim().to_string();
            }
            self.store.save_meta(st);
        });
    }

    pub fn set_project_cleanup(&self, project: &str, command: &str) {
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == project) {
                p.cleanup = command.trim().to_string();
            }
            self.store.save_meta(st);
        });
    }

    pub fn set_project_overrides(&self, project: &str, overrides: Overrides) {
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == project) {
                p.overrides = overrides;
            }
            self.store.save_meta(st);
        });
    }

    pub fn set_project_scripts(&self, project: &str, scripts: Vec<String>) {
        self.update(|st| {
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == project) {
                p.scripts = scripts;
            }
            self.store.save_meta(st);
        });
    }

    /// Archive or restore a project; its threads go with it.
    pub fn set_project_archived(&self, project: &str, archived: bool) {
        self.update(|st| {
            for p in st.projects.iter_mut().filter(|p| p.id == project || p.parent.as_deref() == Some(project)) {
                if p.id == project {
                    (p.archived, p.closed_with_main) = (archived, false);
                } else if archived && !p.archived {
                    (p.archived, p.closed_with_main) = (true, true);
                } else if !archived && std::mem::take(&mut p.closed_with_main) {
                    p.archived = false;
                }
            }
            self.store.save_meta(st);
        });
    }

    /// Stop and forget a project and all its threads, unless a worker's worktree holds unlanded work.
    /// The folder on disk is never touched. Runs git: call it off the UI thread.
    pub fn remove_project(self: &Arc<Self>, project: &str) -> Result<(), String> {
        let tops = self.project_tops(project);
        self.unlanded(&tops)?;
        for id in &tops {
            self.cancel(id);
        }
        self.unlanded(&tops)?;
        self.remove_project_inner(project, false);
        Ok(())
    }

    pub fn remove_project_anyway(self: &Arc<Self>, project: &str) {
        self.remove_project_inner(project, true);
    }

    fn remove_project_inner(self: &Arc<Self>, project: &str, force: bool) {
        for id in self.project_tops(project) {
            self.delete_inner(&id, force);
        }
        let gone = self.with_repos(project);
        let (folder, main) = {
            let st = self.lock();
            let p = st.project(project);
            (p.filter(|p| p.combined()).map(|p| p.path.clone()), p.and_then(|p| p.parent.clone()))
        };
        self.update(|st| {
            st.schedules.retain(|s| !gone.contains(&s.project));
            st.threads.retain(|t| !gone.contains(&t.project));
            st.folded.retain(|id| !gone.contains(id));
            st.folders.retain(|f| !gone.contains(&f.project));
            let found_again = st.project(project).is_some_and(|p| p.parent.is_some() && !st.may_leave(p));
            let inside = |p: &Project| p.id == project && found_again;
            st.projects.retain(|p| !gone.contains(&p.id) || inside(p));
            if let Some(p) = st.projects.iter_mut().find(|p| p.id == project) {
                p.archived = true;
            }
            self.store.save_meta(st);
        });
        for id in &gone {
            self.store.remove_icon(id);
            self.memory.forget(&self.store, id);
            self.forget_pr_findings(id);
            self.viewed.forget(&self.store, id);
        }
        if let Some(folder) = folder {
            let _ = std::fs::remove_dir(folder);
        }
        if let Some(main) = main {
            self.end_group(&main);
        }
    }

    fn with_repos(&self, project: &str) -> Vec<String> {
        let st = self.lock();
        std::iter::once(project.to_string()).chain(st.repos(project).map(|p| p.id.clone())).collect()
    }

    fn project_tops(&self, project: &str) -> Vec<String> {
        let within = self.with_repos(project);
        let st = self.lock();
        let orphan = |t: &Thread| t.side_of.as_deref().is_none_or(|source| st.thread(source).is_none());
        st.threads.iter().filter(|t| within.contains(&t.project) && t.parent.is_none() && orphan(t)).map(|t| t.id.clone()).collect()
    }

    /// Err naming every worktree of `tops` and their workers that has uncommitted changes or unmerged
    /// commits; a worktree git cannot read counts as unlanded, so nothing is deleted on a guess.
    fn unlanded(&self, tops: &[String]) -> Result<(), String> {
        let worktrees: HashSet<(String, String, String)> = {
            let st = self.lock();
            let ids: Vec<String> = tops.iter().flat_map(|t| st.family_ids(t)).collect();
            st.threads
                .iter()
                .filter(|t| ids.contains(&t.id))
                .filter_map(|t| {
                    let path = t.cwd.clone()?;
                    Some((st.project(&t.project)?.path.clone(), st.branch_of(&path), path))
                })
                .filter(|(_, _, path)| std::path::Path::new(path).exists())
                .collect()
        };
        let found: Vec<String> = worktrees
            .iter()
            .filter_map(|(repo, branch, path)| {
                match crate::git::worktree_counts(repo, path) {
                    Ok((0, 0)) => None,
                    Ok((dirty, ahead)) => Some(format!("{dirty} uncommitted changes / {ahead} unmerged commits in {branch}")),
                    Err(e) => Some(format!("could not check {branch} for unsaved work: {e}")),
                }
            })
            .collect();
        if found.is_empty() { Ok(()) } else { Err(found.join("; ")) }
    }

    /// Archive or restore a thread together with its workers.
    pub fn set_archived(self: &Arc<Self>, thread: &str, archived: bool) {
        if archived {
            let family = self.lock().family_ids(thread);
            family.iter().for_each(|id| self.stop_script(id));
        }
        let sides = if archived {
            let st = self.lock();
            st.family_ids(thread).into_iter().filter(|id| st.thread(id).is_some_and(Thread::is_side_chat)).collect()
        } else {
            Vec::new()
        };
        for side in sides {
            self.cancel(&side);
        }
        self.update(|st| {
            for id in st.family_ids(thread) {
                if let Some(t) = st.thread_mut(&id) {
                    t.archived = archived;
                    (t.settled, t.snooze) = (false, None);
                }
            }
            self.store.save_meta(st);
        });
    }

    /// Stop and remove a thread, its workers and their transcripts, unless a worktree holds unlanded
    /// work (nothing is removed then). Runs git: call it off the UI thread.
    pub fn delete(self: &Arc<Self>, thread: &str) -> Result<(), String> {
        let tops = [thread.to_string()];
        self.unlanded(&tops)?;
        self.cancel(thread);
        self.unlanded(&tops)?;
        self.delete_inner(thread, false);
        Ok(())
    }

    /// `delete` without the unlanded-work check.
    pub fn delete_anyway(self: &Arc<Self>, thread: &str) {
        self.delete_inner(thread, true);
    }

    fn delete_inner(self: &Arc<Self>, thread: &str, force: bool) {
        self.cancel(thread);
        let family = self.lock().family_ids(thread);
        family.iter().for_each(|id| self.stop_script(id));
        family.iter().for_each(|id| self.kill_agent(id));
        let (worktrees, undo_refs) = self.update(|st| {
            let ids = st.family_ids(thread);
            if let Some(endpoint) = self.mcp.get() {
                endpoint.revoke(thread, &ids);
            }
            let worktrees: HashSet<_> = st.threads.iter().filter(|t| ids.contains(&t.id))
                .filter_map(|t| {
                    let project = st.project(&t.project)?;
                    Some((project.path.clone(), t.cwd.clone()?, project.cleanup.clone()))
                }).collect();
            let undo_refs: Vec<_> = st.threads.iter().filter(|t| ids.contains(&t.id))
                .filter_map(|t| Some((st.project(&t.project)?.path.clone(), t.id.clone()))).collect();
            for t in st.threads.iter().filter(|t| ids.contains(&t.id) && State::is_captain_lead(t)) {
                self.memory.forget_journal(&self.store, &t.id);
            }
            let homes: Vec<_> = st.threads.iter().filter(|t| ids.contains(&t.id) && t.parent.is_none()).map(|t| (self.store.chat_home(&t.id), t.project.is_empty())).collect();
            st.threads.retain(|t| !ids.contains(&t.id));
            for id in &ids {
                self.store.remove_items(id);
                self.store.remove_captain_home(id);
            }
            let mut states: Vec<_> = ids.iter().map(|id| self.store.dir().join("agy").join(id)).filter(|state| state.exists()).collect();
            for (home, own) in homes.into_iter().filter(|(home, _)| home.exists()) {
                if own {
                    states.push(home);
                } else {
                    let _ = std::fs::remove_dir(home);
                }
            }
            if !states.is_empty() {
                std::thread::spawn(move || states.iter().for_each(|state| drop(std::fs::remove_dir_all(state))));
            }
            let worktrees: Vec<_> = worktrees.into_iter().filter(|(_, path, _)| !st.threads.iter().any(|t| t.cwd.as_ref() == Some(path))).collect();
            for (_, path, _) in &worktrees {
                st.reclaimed_worktrees.remove(path);
                st.worktree_branches.remove(path);
            }
            self.store.save_meta(st);
            (worktrees, undo_refs)
        });
        // Removing a large worktree takes a while; the UI calls this, so do it off its thread.
        if !worktrees.is_empty() || !undo_refs.is_empty() {
            let (core, thread) = (self.clone(), thread.to_string());
            std::thread::spawn(move || {
                for (_, path, _) in &worktrees {
                    core.wait_for_setup(path);
                }
                let _cleanup = core.worktree_cleanup.lock().unwrap();
                for (repo, id) in undo_refs {
                    if let Err(error) = crate::git::remove_undo_refs(&repo, &id) {
                        core.log_event("undo_ref_remove", &id, json!({"error": error}));
                    }
                }
                for (repo, path, command) in worktrees {
                    if !Path::new(&path).exists() {
                        continue;
                    }
                    if !force {
                        // Setup installs what would otherwise keep the folder from counting as clean.
                        let copy = copies::Removal { repo: &repo, path: &path, command, clear: true, merged: None, keep_record: false };
                        let _ = core.remove_copy(&copy, &|| !core.lock().threads.iter().any(|t| t.cwd.as_deref() == Some(path.as_str())));
                        continue;
                    }
                    let ran = core.run_cleanup(&repo, &path, &command);
                    match crate::git::remove_worktree(&repo, &path) {
                        Ok(()) => core.note_cleanup(ran, false),
                        Err(error) => core.log_event("worktree_remove", &thread, json!({"path": path, "error": error})),
                    }
                }
            });
        }
    }

    /// Stop a thread, its descendants and their side chats, marking them cancelled.
    pub fn cancel(self: &Arc<Self>, thread: &str) {
        let (cancelled, sessions) = self.update(|st| {
            let ids = st.family_ids(thread);
            let sessions: Vec<_> = ids.iter().filter_map(|id| st.thread(id)).filter(|t| t.provider == Provider::Codex).filter_map(|t| t.session.clone()).collect();
            for id in &ids {
                if let Some(t) = st.thread_mut_if(id, |t| !t.harness.awaiting.is_empty() || !t.harness.jobs.is_empty()) {
                    t.harness.awaiting.clear();
                    t.harness.jobs.clear();
                }
                if let Some(t) = st.thread_mut_if(id, |t| t.harness.unheard) {
                    t.harness.unheard = false;
                }
            }
            let cancelled: Vec<_> = ids
                .into_iter()
                .filter_map(|id| {
                    let t = st.thread_mut_if(&id, Thread::busy)?;
                    finish_thread(t);
                    t.status = Status::Cancelled;
                    let proc = self.take_process(t.provider, &id);
                    self.save_thread(t);
                    Some((id, t.provider, t.turn, proc))
                })
                .collect();
            if !cancelled.is_empty() {
                self.store.save_meta(st);
            }
            if st.thread(thread).is_some_and(|t| t.parent.is_some()) {
                st.settling.insert(thread.to_string());
            }
            (cancelled, sessions)
        });
        for (id, provider, turn, pid) in cancelled {
            if let Some(pid) = pid {
                kill_group(pid);
            } else if provider == Provider::Codex {
                self.interrupt(&id, provider, turn);
            }
        }
        sessions.iter().for_each(|session| crate::codex::clean_shells(self, session));
        self.wake(thread);
    }

    pub(crate) fn allow_here(self: &Arc<Self>, thread: &str, item: &str) -> bool {
        let command = self.lock().thread(thread).filter(|t| t.can_remember_command())
            .and_then(|t| t.context.pending_commands.get(item)).cloned();
        let Some(command) = command else { return false };
        if !self.answer_approval(thread, item, true, None) {
            return false;
        }
        self.edit(thread, |t| {
            if t.can_remember_command() {
                t.context.allowed_commands.insert(command);
            }
        });
        true
    }

    pub fn answer(self: &Arc<Self>, thread: &str, item: &str, allow: bool) {
        let (core, thread, item) = (self.clone(), thread.to_string(), item.to_string());
        std::thread::spawn(move || core.answer_approval(&thread, &item, allow, None));
    }

    /// Answer a question card with each question's chosen options or typed text.
    pub fn answer_question(self: &Arc<Self>, thread: &str, item: &str, answers: Vec<Vec<String>>) {
        let (core, thread, item) = (self.clone(), thread.to_string(), item.to_string());
        std::thread::spawn(move || core.answer_approval(&thread, &item, false, Some(answers)));
    }

    pub(crate) fn answer_approval(self: &Arc<Self>, thread: &str, item: &str, allow: bool, reply: Option<Vec<Vec<String>>>) -> bool {
        let provider = self.lock().thread(thread).map(|t| t.provider);
        let server = if provider == Some(Provider::Codex) { self.codex.lock().unwrap().clone() } else { None };
        let mut target = None;
        let mut logged = None;
        let mut asked = None;
        let mut allowed = None;
        self.edit(thread, |t| {
            if t.status != Status::WaitingApproval {
                return;
            }
            let (provider, turn) = (t.provider, t.turn);
            t.context.pending_commands.remove(item);
            if let Some(i) = t.item_mut(item) {
                // A question is answered or skipped, never allowed.
                let questions = i.questions();
                let allow = if questions.is_some() { reply.is_some() } else { allow };
                if let Kind::Approval { request, answer } = &mut i.kind
                    && answer.is_none()
                {
                    let valid = provider != Provider::Codex || server.as_ref().is_some_and(|s| i.approval_generation == Some(s.generation));
                    *answer = Some(valid && allow);
                    i.diff.clear();
                    logged = Some((if !valid { "expired" } else if allow { "user" } else { "deny" }, i.text.clone()));
                    if valid {
                        allowed = allow.then(|| i.detail.clone());
                        target = Some((provider, turn, request.clone()));
                        if let Some(questions) = questions {
                            let answers = reply.unwrap_or_default();
                            i.detail = Question::summary(&questions, &answers);
                            asked = Some((questions, answers));
                        }
                    } else {
                        t.items.push(Item::new(Kind::Notice, "Approval expired"));
                    }
                }
            }
            if let Some(detail) = &allowed {
                let asked_for = |i: &Item| i.is_command() && i.text.lines().next().and_then(|l| l.split_once(' ')).is_some_and(|(_, command)| !command.is_empty() && detail.contains(command));
                if let Some(i) = t.items.iter_mut().rev().find(|i| !i.done && asked_for(i)) {
                    i.running = crate::state::Running::now();
                }
            }
            if !t.items.iter().any(|i| matches!(i.kind, Kind::Approval { answer: None, .. })) {
                t.status = Status::Running;
            }
        });
        if let Some((how, rule)) = logged {
            self.log_event("approval", thread, json!({"how": how, "rule": rule}));
        }
        let Some(target) = target else { return false };
        let delivered = self.send_answer(thread, target, asked, allow, server);
        if !delivered {
            self.edit(thread, |t| {
                if let Some(Item { kind: Kind::Approval { answer, .. }, .. }) = t.item_mut(item) {
                    *answer = Some(false);
                }
                t.items.push(Item::new(Kind::Notice, "Approval expired"));
            });
        }
        delivered
    }

    /// Save one thread's transcript and the metadata now, so a crash mid-turn loses little.
    pub fn checkpoint(&self, thread: &str) {
        let st = self.lock();
        if let Some(t) = st.thread(thread) {
            self.checkpoint_thread(t);
        }
        self.store.checkpoint_meta(&st);
    }

    pub fn memory_stats(&self) -> crate::memory::Stats {
        let project_ids: Vec<String> = self.lock().projects.iter().map(|p| p.id.clone()).collect();
        self.memory.aggregate_stats(&self.store, &project_ids)
    }

    pub fn clear_memory(&self) {
        let project_ids: Vec<String> = self.lock().projects.iter().map(|p| p.id.clone()).collect();
        for id in project_ids {
            self.memory.clear(&self.store, &id);
        }
    }

    pub fn browse_memory(&self, query: &str, namespace: Option<&str>, limit: usize) -> Vec<crate::memory::InspectRow> {
        let projects: Vec<(String, String)> = self.lock().projects.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
        self.memory.browse(&self.store, &projects, query, namespace, limit)
    }

    pub fn set_memory_pin(&self, project_id: &str, namespace: &str, key: &str, scope: &str, pin: bool) {
        let _ = self.memory.set_pin(&self.store, project_id, namespace, key, scope, pin);
    }

    pub fn delete_memory(&self, project_id: &str, namespace: &str, key: &str, scope: &str) {
        let _ = self.memory.delete(&self.store, project_id, Some(namespace), key, scope);
    }

    pub fn rule_eligible(&self, thread: &str) -> Option<String> {
        let st = self.lock();
        let t = st.thread(thread)?;
        if t.is_worker() || t.walled || t.fixing() || t.project.is_empty() {
            return None;
        }
        let proj = st.project(&t.project)?;
        (!proj.archived).then(|| st.main_project(&proj.id).to_string())
    }

    pub fn save_rule(
        &self,
        thread: &str,
        namespace: &str,
        key: &str,
        rule: &str,
        replace: bool,
    ) -> Result<(String, Option<crate::memory::Entry>), crate::memory::RuleError> {
        let Some(project) = self.rule_eligible(thread) else {
            return Err(crate::memory::RuleError::Invalid("rules cannot be saved on this thread".into()));
        };
        let previous = self.memory.save_rule(&self.store, &project, namespace, key, rule, replace)?;
        Ok((project, previous))
    }

    pub fn undo_rule(&self, project: &str, namespace: &str, key: &str, previous: Option<crate::memory::Entry>) {
        let _ = self.memory.undo_rule(&self.store, project, namespace, key, previous);
    }

    #[cfg(test)]
    pub fn turn_done(&self, thread: &str, final_text: Option<String>) {
        self.update(|st| {
            if let Some(t) = st.thread_mut(thread) {
                finish_thread(t);
                if t.status != Status::Cancelled {
                    t.status = Status::Idle;
                }
                t.final_text = final_text;
                self.save_thread(t);
            }
            self.store.save_meta(st);
        });
    }

    pub fn save_settings(&self, mut settings: Settings) {
        if !settings.copilot.enabled {
            settings.provider_order.retain(|&p| p != Provider::Copilot);
        }
        self.update(|st| {
            st.settings = settings;
            self.store.save_meta(st);
        });
    }

    pub fn merge_settings(&self, before: &Settings, after: Settings) {
        if after == *before {
            return;
        }
        let now = self.lock().settings.clone();
        self.save_settings(if now == *before { after } else { after.onto(before, now) });
    }

    pub fn save_folds(&self, folds: &HashMap<String, bool>) {
        self.update(|st| {
            st.folds.clone_from(folds);
            self.store.save_meta(st);
        });
    }

    pub fn set_folded(&self, mut folded: HashSet<String>) {
        self.update(|st| {
            folded.retain(|id| id.is_empty() || st.project(id).is_some());
            st.folded = folded;
            self.store.save_meta(st);
        });
    }

    pub fn add_pid(&self, pid: u32) {
        let started = start_time(pid);
        self.update(|st| {
            st.procs.retain(|(p, _)| *p != pid);
            st.procs.push((pid, started));
            if self.closing.load(Ordering::Acquire) && group_alive(pid) {
                unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
            }
            self.store.save_meta(st);
        });
    }

    pub fn remove_pid(&self, pid: u32) {
        self.update(|st| {
            st.procs.retain(|(p, _)| *p != pid || group_alive(pid));
            self.store.save_meta(st);
        });
    }

    /// Block until `pred` holds or `timeout` passes. Returns the final predicate value.
    pub fn wait_until(&self, timeout: Duration, mut pred: impl FnMut(&State) -> bool) -> bool {
        let guard = self.lock();
        let (guard, _) = self.changed.wait_timeout_while(guard, timeout, |st| !pred(st)).unwrap_or_else(|e| e.into_inner());
        pred(&guard)
    }

    pub fn shutdown(&self) {
        self.memory.flush_dirty(&self.store);
        let records = {
            let _starting = self.process_start.lock().unwrap();
            self.closing.store(true, Ordering::Release);
            let mut st = self.lock();
            for t in &mut st.threads {
                self.save_thread(t);
            }
            st.procs.clone()
        };
        let pids: Vec<_> = records.into_iter().filter_map(|(pid, started)| {
            if !group_alive(pid) {
                return None;
            }
            let current = start_time(pid);
            (started.is_empty() || current.is_empty() || current == started).then_some(pid)
        }).collect();
        for &pid in &pids {
            if group_alive(pid) {
                unsafe { libc::kill(-(pid as i32), libc::SIGTERM) };
            }
        }
        let deadline = Instant::now() + Duration::from_millis(1800);
        while Instant::now() < deadline && pids.iter().copied().any(group_alive) {
            std::thread::sleep(Duration::from_millis(20));
        }
        for &pid in &pids {
            if group_alive(pid) {
                unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
            }
        }
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline && pids.iter().copied().any(group_alive) {
            std::thread::sleep(Duration::from_millis(20));
        }
        if self.store.dir().join("agy").exists() {
            crate::confine::reap(&crate::confine::install_mark(self.store.dir()));
        }
        {
            let mut st = self.lock();
            st.procs.retain(|(pid, _)| group_alive(*pid));
            self.store.save_meta(&st);
        }
        self.store.flush();
    }
}

fn last_line(items: &[Item]) -> String {
    let shown = |i: &&Item| i.peer.is_none() && matches!(i.kind, Kind::Assistant | Kind::Tool | Kind::Notice);
    items.iter().rev().filter(shown).find_map(|i| i.text.lines().rev().map(str::trim).find(|l| !l.is_empty())).unwrap_or_default().to_string()
}

/// `path` relative to the thread's own directory, else to the project, else as given.
fn rel_path(cwd: &str, root: &str, path: &str) -> String {
    let abs = if path.starts_with('/') { path.to_string() } else { format!("{cwd}/{path}") };
    [cwd, root]
        .into_iter()
        .filter(|base| !base.is_empty())
        .find_map(|base| std::path::Path::new(&abs).strip_prefix(base).ok().filter(|r| !r.as_os_str().is_empty()))
        .map_or(abs.clone(), |r| r.to_string_lossy().into_owned())
}

/// Running workers of the editor's lead that already touched one of `new` and were not told about it
/// within 2 minutes: (id, name, provider, turn, path). Isolated workers and worktree paths never conflict.
/// Another thread in the same checkout that edited `path` and is busy or was active in the last ten minutes.
/// Claude's own stale-file check misses a Write over a file that did not exist when this thread looked.
fn overwrite_clash(st: &State, editor: &Thread, path: &str, now: i64) -> Option<String> {
    if editor.touched_paths.iter().any(|p| p == path) {
        return None;
    }
    let place = |t: &Thread, path: &str| std::path::Path::new(&thread_dir(st, t)).join(path);
    let (group, target) = (st.main_project(&editor.project), place(editor, path));
    st.threads
        .iter()
        .filter(|r| r.id != editor.id && (r.busy() || now - r.last_active < 600) && st.main_project(&r.project) == group)
        .find(|r| r.touched_paths.iter().any(|p| place(r, p) == target))
        .map(|r| r.name.clone())
}

/// One duplicate note per symbol, and at most DUPE_NOTES per turn; `seen` is (turn, notes this turn, symbols noted).
fn take_dupe_note(seen: &mut (u64, usize, HashSet<String>), turn: u64, symbol: &str) -> bool {
    if seen.0 != turn {
        (seen.0, seen.1) = (turn, 0);
    }
    if seen.1 >= DUPE_NOTES || !seen.2.insert(symbol.to_string()) {
        return false;
    }
    seen.1 += 1;
    true
}

pub(crate) fn blank_thread<'a>(st: &'a mut State, project: &str, provider: Provider, model: &str, parent: Option<&str>) -> &'a mut Thread {
    let depth = parent.and_then(|p| st.thread(p)).map(|p| p.depth + 1).unwrap_or(0);
    let id = uuid::Uuid::new_v4().to_string();
    let name = pick_name(st, project);
    let walled = parent.and_then(|p| st.thread(p)).is_some_and(|p| p.walled);
    let (provider, model, chose_auto) = resolve_auto(st, provider, model);
    let auto = chose_auto || parent.and_then(|p| st.thread(p)).is_some_and(|p| p.auto);
    st.threads.push(Thread {
        served_models: vec![],
        copilot_account: None,
        interactive_turn: None,
        id,
        name,
        project: project.to_string(),
        parent: parent.map(str::to_string),
        title: "New thread".into(),
        provider,
        model,
        effort: None,
        options: Default::default(),
        auto,
        cwd: None,
        worktree_pending: false,
        worktree_base: None,
        tier: None,
        status: Status::Idle,
        session: None,
        imported: None,
        left: None,
        depth,
        final_text: None,
        last_turn_stopped: false,
        read_turn: 0,
        read_to: None,
        turn_ms: 0,
        usage: Default::default(),
        turn: 0,
        archived: false,
        later: vec![],
        queue: vec![],
        queue_images: vec![],
        settled: false, snooze: None, folder: None, asked_at: 0, kept: false, settled_pull: 0, merged: false, pinned: false, place: 0,
        muted: false,
        unread: false,
        last_active: 0,
        context_tokens: 0,
        context_window: 0,
        context: Default::default(),
        touched_paths: vec![],
        change_trees: Default::default(),
        scout: false,
        connectors: false,
        walled,
        captain: None,
        ask_push: false,
        approvals: None,
        sessions: vec![],
        routed_note: None,
        tried_providers: Vec::new(),
        overload: Default::default(),
        resume_at: None,
        resume_text: None,
        handoff: None,
        inherited: None,
        recall: None, project_note: None, rebrief: None,
        pair: None,
        side_of: None,
        harness: Default::default(),
        helpers: Default::default(),
        rev: 0,
        items: vec![],
        loaded: true,
        touched: Some(std::time::Instant::now()),
    });
    st.threads.last_mut().expect("just pushed")
}

/// Auto leaves a provider once a usage window has this little left.
const AUTO_LOW: f64 = 5.0;

/// The provider's everyday model: hard and small work is dispatched to others.
fn auto_model(st: &State, provider: Provider) -> String {
    let listed = provider::Listed { codex_live: &Default::default(), codex: &st.codex_models, agy: &st.agy_models };
    let prefs = st.settings.prefs(provider);
    match provider {
        Provider::Codex if !prefs.model.is_empty() => prefs.model.clone(),
        Provider::Codex => st.codex_models.first().map_or_else(|| "default".into(), |(id, _)| id.clone()),
        _ => provider::fallback_model(provider, true, crate::mcp::DEFAULT_TIER, &st.settings, listed).0,
    }
}

pub(crate) fn usual_model(st: &State, provider: Provider) -> String {
    let listed = provider::Listed { codex_live: &Default::default(), codex: &st.codex_models, agy: &st.agy_models };
    provider::fallback_model(provider, false, crate::mcp::DEFAULT_TIER, &st.settings, listed).0
}

pub(crate) fn picked_name(st: &State, provider: Provider, model: &str) -> String {
    let model = if model == "default" && provider == Provider::Codex { usual_model(st, provider) } else { model.into() };
    if model == "default" { provider.short_label().into() } else { crate::state::model_label(st, &model) }
}

/// The window that leaves the provider nearly or fully used: what is left and when it resets.
fn running_out(st: &State, provider: Provider) -> Option<(f64, Option<i64>)> {
    if provider == Provider::Copilot {
        return st.copilot.as_ref().filter(|q| q.at_most(AUTO_LOW, unix_now())).map(|q| (q.left, Some(q.reset)));
    }
    let low = crate::ui::plan_limits(st, provider).into_iter().filter(|(window, ..)| ["5h", "7d", "24h"].contains(&window.as_str())).filter_map(|(_, left, reset)| left.map(|n| (n, reset))).filter(|(n, _)| *n <= AUTO_LOW);
    low.min_by(|a, b| a.0.total_cmp(&b.0)).or_else(|| st.spent(provider, unix_now()).then_some((0.0, None)))
}

pub(crate) fn auto_order(st: &State, wanted: [Provider; 2], allows: impl Fn(Provider) -> bool) -> Vec<Provider> {
    let auto = st.settings.auto_providers();
    let mut order: Vec<Provider> = vec![];
    for p in wanted.into_iter().chain(st.settings.normalized_order()) {
        if allows(p) && !order.contains(&p) {
            order.push(p);
        }
    }
    if order.iter().any(|p| auto.contains(p)) {
        order.retain(|p| auto.contains(p));
    }
    order.sort_by_key(|&p| running_out(st, p).is_some());
    order
}

pub(crate) fn auto_reviewer(st: &State, own: Provider, allows: impl Fn(Provider) -> bool) -> Option<Provider> {
    auto_order(st, [reviewer_for(own), own], |p| (p != Provider::Copilot || crate::copilot::available(st)) && st.settings.prefs(p).enabled && allows(p)).first().copied()
}

/// The first provider Auto may use that has room, else the first it may use at all.
fn auto_start(st: &State) -> Option<(Provider, String)> {
    let may: Vec<Provider> = st.settings.auto_providers().into_iter().filter(|&p| p != Provider::Copilot || crate::copilot::available(st)).collect();
    let provider = may.iter().copied().find(|&p| running_out(st, p).is_none()).or_else(|| may.first().copied())?;
    Some((provider, auto_model(st, provider)))
}

/// A real provider and model for a new thread, and whether it was asked for as Auto.
fn resolve_auto(st: &State, provider: Provider, model: &str) -> (Provider, String, bool) {
    if model != AUTO {
        return (provider, model.into(), false);
    }
    let (provider, model) = auto_start(st).unwrap_or_else(|| (provider, auto_model(st, provider)));
    (provider, model, true)
}

/// Where Auto takes a thread before its next message, and why. Only when the current provider is
/// running out (or was switched off for Auto) and another one has room.
struct AutoNext {
    provider: Provider,
    model: String,
    why: String,
    ask: bool,
}

fn auto_next(st: &State, t: &Thread) -> Option<AutoNext> {
    if !t.auto || t.is_worker() {
        return None;
    }
    let skipped = !st.settings.auto_providers().contains(&t.provider) || (t.provider == Provider::Copilot && !crate::copilot::available(st));
    let out = running_out(st, t.provider);
    if !skipped && out.is_none() {
        return None;
    }
    let provider = st.settings.auto_providers().into_iter().find(|&p| p != t.provider && (p != Provider::Copilot || crate::copilot::available(st)) && running_out(st, p).is_none())?;
    let name = t.provider.short_label();
    let why = match out {
        _ if skipped => format!("Auto no longer uses {name}"),
        Some((left, reset)) => {
            let until = reset.filter(|&at| at > unix_now()).map(|at| format!(" until {}", reset_label(at))).unwrap_or_default();
            if left <= 0.0 { format!("{name} is at its limit{until}") } else { format!("{name} {}{until}", limit_says(left, st.settings.limits_used)) }
        }
        None => return None,
    };
    let ask = !skipped
        && match st.settings.auto_move {
            AutoMove::Early => false,
            AutoMove::AtLimit if st.spent(t.provider, unix_now()) => false,
            AutoMove::AtLimit => return None,
            AutoMove::Ask => true,
        };
    Some(AutoNext { model: auto_model(st, provider), provider, why, ask })
}

fn switch_line(item: &Item) -> bool {
    item.kind == Kind::Notice && item.text.strip_prefix(CONTINUING).is_some_and(|name| Provider::ALL.iter().any(|p| p.spoken() == name))
}

/// Older chats kept a line for every model and provider picked; only the last switch before a message stays.
fn tidy_switches(t: &mut Thread) -> bool {
    let mut drop = vec![false; t.items.len()];
    let (mut now, mut run) = (None::<String>, Vec::new());
    for n in 0..=t.items.len() {
        let item = t.items.get(n);
        if let Some(item) = item.filter(|i| i.kind == Kind::Notice) {
            if item.text.starts_with("Next turn uses ") && item.text.contains(" · ") {
                drop[n] = true;
            } else if switch_line(item) {
                run.push(n);
            } else if item.text.contains(LIMIT_MOVE) {
                now = None;
            }
            continue;
        }
        if let Some(last) = run.pop() {
            let back = now.as_deref() == Some(t.items[last].text.as_str());
            run.drain(..).chain(back.then_some(last)).for_each(|n| drop[n] = true);
            now = Some(t.items[last].text.clone());
        }
        if let Some(sent) = item.and_then(|i| i.dispatch.as_ref()) {
            now = Some(format!("{CONTINUING}{}", sent.provider.spoken()));
        }
    }
    if !drop.contains(&true) {
        return false;
    }
    let kept = |to: usize| drop[..to.min(drop.len())].iter().filter(|gone| !**gone).count();
    t.context.start = kept(t.context.start);
    t.context.collapses.retain_mut(|part| {
        let (from, end) = (kept(part.from), kept(part.to.saturating_add(1)));
        (part.from, part.to) = (from, end.saturating_sub(1));
        from < end
    });
    if let Some(at) = t.read_to.as_ref().and_then(|id| t.items.iter().position(|i| i.id == *id)).filter(|&at| drop[at]) {
        t.read_to = (0..at).rev().find(|&n| !drop[n]).map(|n| t.items[n].id.clone());
    }
    let mut gone = drop.into_iter();
    t.items.retain(|_| !gone.next().unwrap_or_default());
    true
}

/// Hand the conversation to another provider: it starts a new session with a summary.
/// Coming back before a message was sent picks up the session it left.
fn move_to(t: &mut Thread, provider: Provider, model: &str, effort: Option<&str>, resend: Option<&str>) {
    let mut left = t.left.take().filter(|left| left.turn == t.turn);
    if let Some(notice) = left.as_mut().and_then(|left| left.notice.take()) {
        t.items.retain(|i| i.id != notice);
    }
    (t.resume_at, t.resume_text) = (None, None);
    (t.model, t.effort, t.harness.routed) = (model.into(), effort.map(str::to_string), None);
    if let Some(back) = left.take_if(|left| left.provider == provider) {
        (t.provider, t.session, t.handoff) = (provider, back.session, back.handoff);
        (t.context, t.context_tokens, t.context_window) = (back.context, back.context_tokens, back.context_window);
        return;
    }
    let started = t.turn > 0 || !t.items.is_empty();
    let left = left.or_else(|| {
        started.then(|| Left {
            provider: t.provider,
            turn: t.turn,
            session: t.session.take(),
            handoff: t.handoff.take(),
            context: t.context.clone(),
            context_tokens: t.context_tokens,
            context_window: t.context_window,
            notice: None,
        })
    });
    let from = left.as_ref().map_or(t.provider, |left| left.provider);
    t.handoff = if started { Some(wrap_handoff(from, &handoff_body(t, resend))) } else { t.inherited.as_deref().map(|carried| wrap_handoff(from, carried)) };
    t.reset_context();
    (t.provider, t.session, t.context_window, t.left) = (provider, None, 0, left);
}

pub(crate) fn side_chat_defaults(settings: &Settings) -> (Provider, String, String) {
    let provider = settings.provider();
    if provider == settings.model_provider() {
        return (provider, settings.model.clone(), settings.effort.clone());
    }
    let prefs = settings.prefs(provider);
    let model = if !prefs.model.is_empty() {
        prefs.model.clone()
    } else {
        match provider {
            Provider::Claude => "claude-opus-5-6".into(),
            Provider::Codex => "default".into(),
            Provider::Agy => "gemini-helium".into(),
            Provider::Copilot => "copilot:auto".into(),
        }
    };
    let effort = if !prefs.effort.is_empty() { prefs.effort.clone() } else { settings.effort.clone() };
    (provider, model, effort)
}

fn idle_side_collisions(
    st: &State,
    sent: &mut HashMap<(String, String), Instant>,
    editor: &Thread,
    new: &[String],
    now: Instant,
) -> Vec<(String, String, String)> {
    sent.retain(|_, at| now.saturating_duration_since(*at) < PEER_NOTICE_EVERY);
    let mut peers: Vec<&Thread> = vec![];
    if let Some(source) = editor.side_of.as_deref().and_then(|id| st.thread(id)) {
        peers.push(source);
    }
    peers.extend(st.side_chats(&editor.id));
    let mut out = vec![];
    for path in new.iter().filter(|p| !p.starts_with(".leo/worktrees")) {
        for r in peers.iter().copied().filter(|r| r.id != editor.id && r.status != Status::Running && r.cwd == editor.cwd && r.touched_paths.contains(path)) {
            let key = (r.id.clone(), path.clone());
            if sent.contains_key(&key) {
                continue;
            }
            sent.insert(key, now);
            out.push((r.id.clone(), r.name.clone(), path.clone()));
        }
    }
    out
}

fn peer_targets(
    st: &State,
    sent: &mut HashMap<(String, String), Instant>,
    editor: &Thread,
    new: &[String],
    now: Instant,
) -> Vec<(String, String, Provider, u64, String)> {
    sent.retain(|_, at| now.saturating_duration_since(*at) < PEER_NOTICE_EVERY);
    let mut candidates: Vec<&Thread> = vec![];
    if let Some(lead) = editor.parent.as_deref().filter(|_| st.own_worktree(editor).is_none()) {
        candidates.extend(st.children(lead).filter(|r| r.id != editor.id));
    }
    if let Some(source) = editor.side_of.as_deref().and_then(|id| st.thread(id)) {
        candidates.push(source);
    }
    candidates.extend(st.side_chats(&editor.id));
    let mut out = vec![];
    for path in new.iter().filter(|p| !p.starts_with(".leo/worktrees")) {
        for r in candidates.iter().copied().filter(|r| r.id != editor.id && r.status == Status::Running && r.cwd == editor.cwd && r.touched_paths.contains(path)) {
            let key = (r.id.clone(), path.clone());
            if sent.contains_key(&key) {
                continue;
            }
            sent.insert(key, now);
            out.push((r.id.clone(), r.name.clone(), r.provider, r.turn, path.clone()));
        }
    }
    out
}

fn set_why(t: &mut Thread, why: String) {
    if let Some(dispatch) = t.items.last_mut().and_then(|i| i.dispatch.as_mut()) {
        dispatch.why = why;
    }
}

#[cfg(test)]
fn begin_turn(t: &mut Thread, text: String) -> TurnStart {
    begin_turn_with(t, text, vec![])
}

const WORKERS_DONE: &str = "[leo] Your workers finished. Check their results against the task, then report. leo.wait(id) returns a full result.";
const JOBS_DONE: &str = "[leo] Your jobs finished. Check what each reports against what was asked, then tell the user what changed and what needs them.";

/// Whether `c` is still under a fix's guard that its lead does not share, so what it wrote stays with it.
pub(crate) fn sealed(st: &State, c: &Thread) -> bool {
    c.fixing() && !c.parent.as_deref().and_then(|p| st.thread(p)).is_some_and(Thread::fixing)
}

fn worker_report(st: &State, c: &Thread) -> String {
    let outcome = match c.status {
        Status::Failed => "failed",
        Status::Cancelled => "cancelled",
        _ if c.last_turn_stopped => "stopped",
        _ => "done",
    };
    let (title, text) = if sealed(st, c) {
        ("", "Its report is withheld: it was written during a pull request fix.".into())
    } else {
        (c.title.as_str(), truncate(c.final_text.as_deref().unwrap_or_default().trim(), WORKER_REPORT_CAP))
    };
    format!("\n\n- {} {title} (id {}): {outcome}\n{text}", c.name, c.id)
}

const WORKER_REPORT_CAP: usize = 800;

fn hear_workers(st: &mut State, lead: &str) {
    st.threads.iter_mut().filter(|c| c.parent.as_deref() == Some(lead)).for_each(|c| c.harness.unheard = false);
}

fn say_poked_out(t: &mut Thread) {
    let text = poked_out();
    let asked = |i: &&Item| i.kind == Kind::User && i.detail != AUTO_DETAIL && i.detail != STEER_DETAIL;
    if t.items.iter().rev().take_while(|i| !asked(i)).any(|i| i.kind == Kind::Notice && i.text == text) {
        return;
    }
    t.items.push(Item::new(Kind::Notice, text));
    t.unread = t.parent.is_none() && !t.is_side_chat();
}

fn begin_turn_with(t: &mut Thread, text: String, images: Vec<String>) -> TurnStart {
    if t.title == "New thread" && !text.is_empty() {
        t.title = title_from(&crate::github::shown(&text));
    }
    if t.captain.as_ref().is_some_and(|c| c.home.is_some())
        && let Some((_, task)) = text.strip_prefix(JOB_PREFIX).and_then(|job| job.split_once("\n\n"))
    {
        t.title = title_from(task);
    }
    let mut item = Item::new(Kind::User, text.clone());
    item.attachments = images.clone();
    t.items.push(item);
    // The handoff goes to the provider only; the stored item keeps just the user's text.
    // Kept until a turn completes, so a retry after a failed first turn still carries it.
    let prompt = turn_prompt(t, &text);
    let mut start = start_turn(t, prompt);
    start.3 = images;
    start
}

/// What `/leo:review` asks the agent: the changes since the last commit, or since `base` on this branch.
fn review_request(dir: &str, base: Option<&str>) -> String {
    let (what, diff) = match base {
        None => ("the changes since the last commit", "HEAD".to_string()),
        Some(base) => ("this branch's changes", base.to_string()),
    };
    format!(
        "Review {what}: run `git diff {diff}` and `git ls-files --others --exclude-standard` in {dir}, then {REVIEW_ASK}"
    )
}

const REVIEW_ASK: &str = "report the real problems they introduce. Check locks, races, outside input, steps that can fail halfway, removed checks and every caller. Rate each critical, high, medium or low, most severe first, with file:line, what triggers it and what goes wrong.";

fn review_last_request(dir: &str, base: &str, now: &str) -> String {
    format!("Review the changes since the last user turn: run `git diff {base} {now} --` in {dir}, then {REVIEW_ASK}")
}

fn replied(t: &Thread) -> bool {
    t.items.iter().any(|i| i.kind == Kind::Assistant)
}

fn project_place(st: &State, thread: &str) -> (String, Option<String>) {
    let Some(t) = st.thread(thread) else { return Default::default() };
    let note = st.project_note(t).filter(|_| !from_fork(st, thread));
    (st.memory_project(t).to_string(), note)
}

pub(crate) fn leads<'a>(st: &'a State, thread: &str) -> impl Iterator<Item = &'a Thread> {
    std::iter::successors(st.thread(thread), |t| st.thread(t.parent.as_deref().or(t.side_of.as_deref())?))
}

pub(crate) fn from_fork(st: &State, thread: &str) -> bool {
    leads(st, thread).any(Thread::on_fork)
}

fn kept_strict(t: &Thread) -> bool {
    t.walled || t.fixing() || t.scout || t.ask_push
}

fn foreign_folders(st: &State, thread: &str) -> Vec<(String, String)> {
    leads(st, thread).filter_map(|t| Some((st.project(&t.project)?.path.clone(), t.cwd.clone()?))).collect()
}

fn any_foreign(folders: &[(String, String)]) -> bool {
    folders.iter().any(|(repo, path)| crate::git::managed_worktree(repo, path).is_some_and(|branch| branch.starts_with(crate::git::FORK_BRANCH)))
}

fn turn_prompt(t: &Thread, text: &str) -> String {
    let prompt = t.handoff.as_deref().map_or_else(|| text.to_string(), |h| format!("{h}\n\n{text}"));
    let prompt = match &t.recall {
        // After the text, so a leading slash command or skill still reads as one.
        Some(recall) if !t.walled && !t.fixing() && !text.starts_with('/') && !replied(t) => format!("{prompt}\n\n{recall}"),
        _ => prompt,
    };
    let prompt = if let Some(fix) = &t.harness.pull.fixing
        && crate::github::has_data(text)
    {
        let rules = if fix.from.is_some() { crate::github::FIX_RULES } else { crate::github::FIX_RULES_NO_COMMIT };
        format!("{prompt}\n\n{rules}")
    } else {
        prompt
    };
    let notes = if text.starts_with('/') { String::new() } else { unheard_notes(t) };
    let prompt = if notes.is_empty() { prompt } else { format!("{prompt}\n\n{notes}") };
    if text.starts_with('/') {
        return prompt;
    }
    if t.session.is_some() {
        return match t.captain.as_ref().filter(|_| t.rebrief.is_some()) {
            Some(c) => format!("{prompt}\n\n[leo] The user changed your settings. From here on these replace the ones you had.\n{}", captain_brief(c, t.project.is_empty(), t.project_note.is_some())),
            None => prompt,
        };
    }
    let prompt = t.project_note.as_ref().map_or_else(|| prompt.clone(), |note| format!("{prompt}\n\n{note}"));
    match &t.captain {
        Some(c) => format!("{prompt}\n\n{}", captain_brief(c, t.project.is_empty(), t.project_note.is_some())),
        None => prompt,
    }
}

fn unheard_notes(t: &Thread) -> String {
    let asked = |i: &&Item| i.kind == Kind::User && i.detail != STEER_DETAIL && !i.text.starts_with('/');
    let since = t.items.iter().enumerate().rev().filter(|(_, i)| asked(i)).nth(1).map_or(0, |(at, _)| at);
    let notes = t.items[since..].iter().filter(|i| i.kind == Kind::Notice && i.detail == UNHEARD_DETAIL);
    notes.map(|i| i.text.as_str()).collect::<Vec<_>>().join("\n")
}

fn apply_captain(st: &mut State, thread: &str, captain: Captain) {
    for id in st.descendants(thread) {
        let working = st.working(&id);
        if let Some(worker) = st.thread_mut(&id) {
            worker.ask_push = !captain.push || working && worker.ask_push;
        }
    }
    let working = st.working(thread);
    let Some(t) = st.thread_mut(thread) else { return };
    if captain.home.is_none() {
        t.title = captain.name.clone();
    }
    t.ask_push = !captain.push || working && t.ask_push;
    if !captain.resume {
        (t.resume_at, t.resume_text) = (None, None);
    }
    let told = |c: &Captain| captain_brief(c, false, false);
    if t.captain.as_ref().is_some_and(|old| told(old) != told(&captain)) {
        t.rebrief = Some(t.turn);
    }
    t.captain = Some(captain);
}

fn captain_brief(c: &Captain, home: bool, reaches: bool) -> String {
    let mut brief = if c.chief {
        format!("[leo] You are {}, the chief captain. The user talks to you. Hand work to the captain that owns it with leo.captains (list, send, wait), check what comes back, and report plainly. If no captain fits, do small things yourself, or suggest one by calling leo.captains.propose; only that call suggests a captain, naming one in your reply does nothing.", c.name)
    } else if home {
        format!("[leo] You are {}, a standing {} captain.", c.name, c.role.to_lowercase())
    } else if reaches {
        format!("[leo] You are {}, a standing {} captain for this whole project. Plan across its repositories and hand each one's work to a worker there.", c.name, c.role.to_lowercase())
    } else {
        format!("[leo] You are {}, a standing {} captain, working in your own copy of this project, the folder you start in. When a task names a path in the project's main folder, use the same file in your copy. Other folders are closed to you.", c.name, c.role.to_lowercase())
    };
    if home {
        brief.push_str("\nThis page is your home: the user talks to you here. Every project folder is closed to you on this page, so your own shell and file tools cannot read, write or run anything in one. Do not try. For any task in a project, your first step is a leo_run call: leo.captains.send('me', task, project), then leo.captains.wait('me', seconds, project). Put the whole task in it, with full paths. Answer only small questions that need no project yourself. Name only a project the user named in their last message; if they named none and several are open, ask which. Check a result before you call it done, then say what changed and what needs the user, without narrating your steps. If this folder has a CAPTAIN.md, move what still matters in it into your memory.");
    }
    if c.home.is_none() {
        brief.push_str("\nYour memory across sessions is leo.memory.note(text) in leo_run: one line for each decision, open task, result and preference of the user's worth keeping. When a call returns `summarize`, write that summary with leo.memory.summarize(span, text) before anything else. leo.memory.recall(words) searches every note, leo.memory.zoom(span) opens a summary, and leo.memory.log() shows your memory again if your context looks thin.");
    }
    if !c.job.trim().is_empty() {
        brief.push_str(&format!("\nYour job: {}", c.job.trim()));
    }
    if !c.notes.is_empty() {
        brief.push_str("\nStanding notes:");
        for note in &c.notes {
            brief.push_str(&format!("\n- {note}"));
        }
    }
    if !c.skills.is_empty() {
        brief.push_str(&format!("\nUse these skills where they apply: {}.", c.skills.join(", ")));
    }
    if home {
    } else if c.crew_limit > 0 {
        brief.push_str(&format!("\nFor big jobs, bring in a crew with leo.delegate, at most {} workers per task. Check their work before you report.", c.crew_limit));
    } else {
        brief.push_str("\nDo the work yourself; you have no crew.");
    }
    brief
}

fn rebuilt_context(t: &Thread) -> String {
    let cap = (t.effective_context_window().saturating_mul(8) / 5) as usize;
    let hidden = under_fix(t);
    let first = t.items.iter().zip(&hidden).position(|(i, hidden)| !hidden && i.kind == Kind::User && i.detail != STEER_DETAIL);
    let mut rows = Vec::new();
    let row = |i: &Item| {
        let limit = if matches!(i.kind, Kind::User | Kind::Assistant) { 2000 } else { 400 };
        format!("[{}] {}\n", i.role(), i.context_text().take(limit).collect::<String>())
    };
    if let Some(index) = first {
        rows.push((true, row(&t.items[index])));
    }
    let mut index = t.context.start;
    let mut collapses = t.context.collapses.iter().peekable();
    while let Some(item) = t.items.get(index) {
        let clean = |c: &&Collapse| !hidden.iter().take(c.to.saturating_add(1)).skip(c.from).any(|h| *h);
        if let Some(c) = collapses.next_if(|c| c.from == index).filter(clean) {
            rows.push((true, format!("[collapsed {}..{}] {}\n", c.from, c.to, c.summary)));
            index = c.to.saturating_add(1);
        } else {
            if Some(index) != first && item.kind != Kind::Thinking && !hidden[index] {
                rows.push((false, row(item)));
            }
            index += 1;
        }
    }
    let note = "[Older events omitted to fit the context window.]\n";
    let total: usize = rows.iter().map(|(_, line)| line.chars().count()).sum();
    let mut excess = total.saturating_sub(cap);
    let omitted = excess > 0;
    if omitted {
        excess += note.len();
    }
    let mut view = String::new();
    for (pinned, line) in rows {
        if excess > 0 && !pinned {
            excess = excess.saturating_sub(line.chars().count());
        } else {
            view.push_str(&line);
        }
    }
    if omitted {
        view = view.chars().take(cap.saturating_sub(note.len())).collect();
        view.extend(note.chars().take(cap));
    }
    view
}

/// Ends a fix's guard. Its session read strangers' text, so what follows starts a new one without that text or the replies to it.
fn lift_fix(t: &mut Thread) {
    let Some(fix) = t.harness.pull.fixing.take() else { return };
    t.final_text = None;
    t.harness.plan.clear();
    // A worker's title comes from the task its lead wrote, under the same guard.
    if t.is_worker() {
        t.title = "Fix worker".into();
    }
    let said = if fix.from.is_some() {
        format!("The fix for #{} did not finish, so leo did not commit it. Its changes are still in this folder: read them before you run anything there.", t.harness.pull.number)
    } else {
        "The fix is over, so the agent starts fresh without what it read or said during it.".into()
    };
    let mut note = Item::new(Kind::Notice, said);
    note.detail = LIFTED_DETAIL.into();
    t.items.push(note);
    if t.session.is_some() || t.handoff.is_some() {
        t.handoff = (!t.is_worker()).then(|| handoff(t, None));
    }
    t.reset_context();
    t.session = None;
}

/// Longest handoff, in characters (about 3k tokens).
const HANDOFF_CAP: usize = 12_000;

/// What a new session needs from the old one, built locally: the user's requests, the agent's last
/// replies, edited files and queued messages, within `HANDOFF_CAP`.
fn handoff(t: &Thread, resend: Option<&str>) -> String {
    wrap_handoff(t.provider, &handoff_body(t, resend))
}

fn wrap_handoff(provider: Provider, body: &str) -> String {
    let name = provider.spoken();
    let header = format!("[Earlier in this thread, with {name}. Carried over by leo; the new request follows after the line.]\n");
    let suffix = "\n---";
    let body: String = body.chars().take(HANDOFF_CAP - header.len() - suffix.len()).collect();
    format!("{header}{body}{suffix}")
}

fn fix_step(fix: &mut bool, item: &Item) -> bool {
    *fix |= item.kind == Kind::User && crate::github::is_fix(&item.text);
    *fix &= !is_lift(item);
    *fix
}

fn is_lift(item: &Item) -> bool {
    item.kind == Kind::Notice && item.detail == LIFTED_DETAIL
}

/// A worker has no fix request to mark where its guard began, so all it held at its last lift counts as the fix's.
fn lifted_floor(t: &Thread) -> usize {
    if !t.is_worker() {
        return 0;
    }
    t.items.iter().rposition(is_lift).map_or(0, |n| n + 1)
}

/// Which items a session outside a fix's guard may not read.
pub(crate) fn under_fix(t: &Thread) -> Vec<bool> {
    let (floor, mut fix) = (lifted_floor(t), false);
    t.items.iter().enumerate().map(|(n, i)| {
        let fixed = fix_step(&mut fix, i);
        n < floor || fixed && !t.fixing()
    }).collect()
}

/// Whether a fix's unreviewed changes may sit in `folder`: leo runs no command of its own there.
fn fix_in(st: &State, folder: &str) -> bool {
    st.threads.iter().any(|t| t.fixing() && !t.archived && thread_dir(st, t) == folder)
}

fn in_fix(items: &[Item]) -> bool {
    let mut fix = false;
    items.iter().for_each(|i| {
        fix_step(&mut fix, i);
    });
    fix
}

fn handoff_body(t: &Thread, resend: Option<&str>) -> String {
    let list = |label: &str, rows: Vec<String>| if rows.is_empty() { String::new() } else { format!("{label}\n{}\n", rows.join("\n")) };
    let clip = |s: &str, n: usize| -> String { s.chars().take(n).collect() };
    // What the agent said and what leo fed back from workers during a fix can repeat instructions strangers wrote.
    let (mut fix, mut asked, mut said) = (false, Vec::new(), Vec::new());
    let items = &t.items[lifted_floor(t)..];
    let (_, unheard) = split_unheard(items);
    let (sent, mut joined) = (resend.map(str::trim), false);
    for i in items {
        let fixing = fix_step(&mut fix, i);
        let text = i.text.trim();
        if i.kind == Kind::User && !(fixing && i.detail == AUTO_DETAIL) {
            joined |= sent.is_some_and(|sent| sent != text && sent.starts_with(text) && sent == with_unheard(i.text.clone(), unheard).trim());
            let again = sent.is_some_and(|sent| sent.starts_with(text) && (sent == text || joined)) || joined && unheard.iter().any(|late| late.id == i.id);
            if !again {
                asked.push(text);
            }
        } else if i.kind == Kind::Assistant && !fixing {
            said.push(text);
        }
    }
    // The request being sent again travels as the new prompt, so it is not listed twice.
    let requests = asked.iter().skip(asked.len().saturating_sub(10)).map(|s| format!("- {}", clip(&crate::github::shown(s), 600))).collect();
    let replies = said.iter().skip(said.len().saturating_sub(3)).map(|s| format!("- {}", clip(s, 2000))).collect();
    let files = t.touched_paths.iter().take(50).map(|p| format!("- {}", crate::github::one_line(p, 300))).collect();
    let queued = t.queue.iter().take(10).map(|q| format!("- {}", clip(&crate::github::shown(q), 300))).collect();
    let inherited = t.inherited.as_deref().map(|s| format!("{}\n", clip(s, HANDOFF_CAP / 3))).unwrap_or_default();
    let body = format!(
        "{inherited}{}{}{}{}",
        list("Requests so far (oldest first):", requests),
        list("The agent's last replies:", replies),
        list("Files it edited:", files),
        list("Messages still queued:", queued),
    );
    clip(body.trim_end(), HANDOFF_CAP)
}

pub(crate) fn day_start(at: i64) -> i64 {
    let mut tm = local_tm(at);
    (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (0, 0, 0, -1);
    // SAFETY: mktime only normalizes the struct it is given.
    unsafe { libc::mktime(&mut tm) as i64 }
}

pub(crate) fn weekday(at: i64) -> usize {
    local_tm(at).tm_wday as usize % 7
}

/// Local time of day of a unix time.
pub(crate) fn clock(at: i64) -> String {
    let tm = local_tm(at);
    crate::theme::format_time(tm.tm_hour, tm.tm_min, false)
}

/// Local `6:02 AM` of a unix time, with the weekday when it is more than half a day away and the date when it is more than six days away.
fn reset_label(at: i64) -> String {
    let tm = local_tm(at);
    let day = match at - unix_now() {
        ..=43_200 => String::new(),
        43_201..=crate::ui::DATED => ["Sun ", "Mon ", "Tue ", "Wed ", "Thu ", "Fri ", "Sat "][tm.tm_wday as usize % 7].to_string(),
        _ => format!("{} ", crate::ui::short_date(at)),
    };
    format!("{day}{}", crate::theme::format_time(tm.tm_hour, tm.tm_min, true))
}

pub(crate) fn local_tm(at: i64) -> libc::tm {
    // SAFETY: localtime_r only writes the zeroed struct it is given.
    unsafe {
        let mut tm = std::mem::zeroed();
        libc::localtime_r(&at, &mut tm);
        tm
    }
}

/// The next unix second at which the local clock reads `hour:min`; a time not after `now` means tomorrow.
pub(crate) fn next_local(now: i64, hour: i32, min: i32) -> i64 {
    let mut tm = local_tm(now);
    (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (hour, min, 0, -1);
    // SAFETY: mktime only normalizes the struct it is given.
    let at = unsafe { libc::mktime(&mut tm) } as i64;
    if at > now {
        return at;
    }
    (tm.tm_mday, tm.tm_isdst) = (tm.tm_mday + 1, -1);
    unsafe { libc::mktime(&mut tm) as i64 }
}

/// A month (from 0) and day on the local clock, taken as the next one unless it passed within a day.
pub(crate) fn local_date(now: i64, month: i32, day: i32, hour: i32, min: i32) -> i64 {
    let year = local_tm(now).tm_year;
    let at = |year| {
        let mut tm = local_tm(now);
        (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (year, month, day, hour, min, 0, -1);
        // SAFETY: mktime only normalizes the struct it is given.
        unsafe { libc::mktime(&mut tm) as i64 }
    };
    let this = at(year);
    if this >= now - 86_400 { this } else { at(year + 1) }
}

/// `fox-1a2b` from the thread's animal name and id: a readable, unique branch name.
fn worktree_name(name: &str, id: &str) -> String {
    let words = name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-");
    format!("{}-{}", if words.is_empty() { "thread" } else { &words }, &id[..id.len().min(4)])
}

fn start_turn(t: &mut Thread, text: String) -> TurnStart {
    t.settled = false;
    t.unread = false;
    t.merged = false;
    t.status = Status::Running;
    t.final_text = None;
    if let Some(snooze) = &mut t.snooze {
        snooze.failed = false;
    }
    (t.resume_at, t.resume_text) = (None, None);
    t.turn += 1;
    t.interactive_turn = None;
    t.overload = Default::default();
    t.context.warned = false;
    t.context.rebuilding = 0;
    (t.harness.edited, t.harness.self_started) = (false, false);
    t.harness.awaiting.clear();
    t.touched = Some(Instant::now());
    (t.provider, t.turn, text, vec![])
}

impl Drop for Core {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn title_from(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let mut t: String = line.chars().take(48).collect();
    if line.chars().count() > 48 {
        t.push('…');
    }
    t
}

/// Spawn a provider child in its own process group with the login-shell PATH and piped stdio.
/// The second value holds the last 2 KB of the child's stderr.
pub fn spawn(
    core: &Core,
    program: &str,
    args: &[String],
    cwd: &str,
    envs: &[(&str, String)],
) -> Result<(Child, Arc<Mutex<String>>), String> {
    use std::os::unix::process::CommandExt;
    let over = {
        let st = core.lock();
        match program {
            "claude" => st.settings.claude.path.clone(),
            "codex" => st.settings.codex.path.clone(),
            "agy" => st.settings.agy.path.clone(),
            _ => String::new(),
        }
    };
    let exe = crate::env::program(program, &over).into_os_string();
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .current_dir(cwd)
        .env("PATH", crate::env::login_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let starting = core.process_start.lock().unwrap();
    if core.closing.load(Ordering::Acquire) {
        return Err("Leo is shutting down".into());
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("`{program}` was not found on your PATH. Install it and sign in, then send again")
        } else {
            format!("Could not start {program}: {e}")
        }
    })?;
    core.add_pid(child.id());
    drop(starting);
    // Drain stderr so a full pipe can never block the child; keep its tail for failure notices.
    let tail = Arc::new(Mutex::new(String::new()));
    if let Some(mut err) = child.stderr.take() {
        let tail = tail.clone();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = [0u8; 4096];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                push_tail(&mut tail.lock().unwrap_or_else(|e| e.into_inner()), &String::from_utf8_lossy(&buf[..n]));
            }
        });
    }
    Ok((child, tail))
}

fn push_tail(tail: &mut String, chunk: &str) {
    tail.push_str(chunk);
    if tail.len() > 2048 {
        let mut cut = tail.len() - 2048;
        while !tail.is_char_boundary(cut) {
            cut += 1;
        }
        tail.drain(..cut);
    }
}

/// `base`, plus the telling part of the child's stderr (see `stderr_excerpt`) when it printed any.
pub fn with_stderr(base: &str, tail: &Mutex<String>) -> String {
    let t = tail.lock().unwrap_or_else(|e| e.into_inner());
    match stderr_excerpt(&t) {
        Some(e) => format!("{base} ({e})"),
        None => base.to_string(),
    }
}

/// The last line naming a panic, error or fatal (else the last line) plus the line after it, without
/// ANSI escapes or trailing `note:` lines, at most 512 chars.
fn stderr_excerpt(raw: &str) -> Option<String> {
    let mut clean = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            clean.push(c);
        } else if chars.next() == Some('[') {
            chars.by_ref().find(|c| ('@'..='~').contains(c));
        }
    }
    let lines: Vec<&str> = clean.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let end = lines.iter().rposition(|l| !l.starts_with("note:")).map_or(lines.len(), |i| i + 1);
    let lines = &lines[..end];
    let named = lines.iter().rposition(|l| {
        let l = l.to_lowercase();
        ["panicked", "error", "fatal"].iter().any(|k| l.contains(k))
    });
    let at = named.or(lines.len().checked_sub(1))?;
    Some(lines[at..lines.len().min(at + 2)].join(" ").chars().take(512).collect())
}

fn group_alive(pid: u32) -> bool {
    if pid <= 1 || pid > i32::MAX as u32 {
        return false;
    }
    let result = unsafe { libc::kill(-(pid as i32), 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

pub fn kill_group(pid: u32) {
    if pid <= 1 || pid > i32::MAX as u32 {
        return;
    }
    // Capture start time before signaling so the delayed SIGKILL can never hit a reused pid.
    let started = start_time(pid);
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
    }
    if started.is_empty() {
        return;
    }
    // Whatever ignored SIGTERM is killed only while the same process group leader is still alive.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        if group_alive(pid) && start_time(pid) == started {
            unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
        }
    });
}

/// Signal the group, wait briefly for the leader and then its children to exit while the unreaped
/// leader still reserves its pid, escalate to SIGKILL only if needed, then reap.
pub fn kill_group_and_wait(child: &mut Child) -> Option<i32> {
    let pid = child.id();
    if pid > 1 && pid <= i32::MAX as u32 {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGTERM);
        }
        let mut deadline = Instant::now() + Duration::from_secs(5);
        let mut left = false;
        while let Some(exited) = exited_unreaped(pid) {
            if exited && !left {
                (left, deadline) = (true, deadline.min(Instant::now() + Duration::from_secs(1)));
            }
            if exited && unsafe { libc::kill(-(pid as i32), 0) } != 0 {
                break;
            }
            if Instant::now() >= deadline {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    child.wait().ok().and_then(|s| s.code())
}

pub(crate) fn exited_unreaped(pid: u32) -> Option<bool> {
    let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
    let found = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) };
    (found == 0).then(|| unsafe { info.si_pid() } != 0)
}

/// Mark every item finished and expire approvals nobody answered, so a stale card can never
/// send its request id to a later turn or a restarted provider.
fn finish_thread(t: &mut Thread) {
    t.context.pending_commands.clear();
    t.overload = Default::default();
    t.last_active = unix_now();
    t.touched = Some(Instant::now());
    // A tool that never got its real tool_use would otherwise stay as a finished "Preparing" row.
    t.items.retain(|i| !(i.kind == Kind::Tool && !i.done && i.text.starts_with("Preparing ")));
    for i in &mut t.items {
        i.done = true;
        if let Kind::Approval { answer: answer @ None, .. } = &mut i.kind {
            *answer = Some(false);
            i.diff.clear();
        }
    }
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn start_time(pid: u32) -> String {
    #[cfg(target_os = "macos")]
    if let Some(info) = crate::mac::process_info(pid) {
        return format!("mac:{}:{}", info.pbsd.pbi_start_tvsec, info.pbsd.pbi_start_tvusec);
    }
    ps_start_time(pid)
}

fn ps_start_time(pid: u32) -> String {
    crate::env::run_capped(Command::new("ps").args(["-o", "lstart=", "-p", &pid.to_string()]), Duration::from_secs(5), 1 << 10)
        .map(|(_, stdout, _)| String::from_utf8_lossy(&stdout).trim().to_string())
        .unwrap_or_default()
}

/// Kill leftover process groups from a previous run (crash or kill -9). A group is only touched
/// when its leader is the same process we started: same PID and same start time.
fn sweep(procs: &[(u32, String)]) {
    for (pid, started) in procs {
        if started.is_empty() {
            continue;
        }
        let current = if started.starts_with("mac:") { start_time(*pid) } else { ps_start_time(*pid) };
        if current == *started {
            kill_group(*pid);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_model_is_always_shown_by_name() {
        let mut st = State::default();
        assert_eq!((usual_model(&st, Provider::Claude), picked_name(&st, Provider::Codex, "default")), ("claude-opus-5-6".into(), "Codex".into()));
        st.codex_models = vec![("gpt-5".into(), "GPT-5".into())];
        assert_eq!((picked_name(&st, Provider::Codex, "default"), picked_name(&st, Provider::Claude, "default")), ("GPT-5".into(), "Claude".into()));
        st.settings.claude.model = "claude-haiku-5-5".into();
        assert_eq!(usual_model(&st, Provider::Claude), "claude-haiku-5-5");
    }

    #[test]
    fn usage_limit_phrases_cover_plan_failures_and_throttling() {
        for why in ["Usage limit reached", "usage_limit", "You've hit your limit", "Rate limit", "rate_limit", "Too many requests", "HTTP 429", "Resets 3pm"] {
            assert!(usage_spent(why), "{why}");
        }
        assert!(!usage_spent("HTTP 529 overloaded; request x429"));
    }

    #[test]
    fn skipped_mutation_preserves_the_thread_revision() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let revision = || core.lock().thread(&id).unwrap().rev;
        let before = revision();
        core.unqueue(&id, 0, "", &[]);
        assert_eq!(revision(), before);
        core.edit(&id, |t| t.queue.push("next".into()));
        let ready = revision();
        core.unqueue(&id, 0, "next", &[]);
        assert_eq!(revision(), ready + 1);
    }

    #[test]
    fn sweep_only_signals_a_group_with_the_recorded_start_time() {
        use std::os::unix::process::{CommandExt, ExitStatusExt};

        struct Reap(Child);
        impl Drop for Reap {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let dir = TestDir::new();
        let (core, _) = thread(&dir);
        let mut process = Reap(Command::new("/bin/sleep").arg("60").process_group(0).spawn().unwrap());
        let pid = process.0.id();
        core.add_pid(pid);
        let recorded = core.lock().procs.clone();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, pid);
        assert!(!recorded[0].1.is_empty());
        #[cfg(target_os = "macos")]
        {
            assert!(recorded[0].1.starts_with("mac:"));
            assert!(crate::mac::process_info(std::process::id()).unwrap().ptinfo.pti_resident_size > 0);
            sweep(&[(pid, "mac:1:1".into())]);
        }
        sweep(&[(pid, "wrong start time".into())]);
        std::thread::sleep(Duration::from_millis(50));
        assert!(process.0.try_wait().unwrap().is_none());
        sweep(&recorded);
        let deadline = Instant::now() + Duration::from_secs(2);
        let status = loop {
            if let Some(status) = process.0.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "sweep did not terminate the group");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(status.signal(), Some(libc::SIGTERM));
        core.remove_pid(pid);
        assert!(core.lock().procs.is_empty());
    }

    pub(crate) struct TestDir(pub(crate) std::path::PathBuf);

    impl TestDir {
        pub(crate) fn new() -> Arc<Self> {
            Arc::new(Self(std::env::temp_dir().join(format!("leo-core-{}", uuid::Uuid::new_v4()))))
        }

        pub(crate) fn core(self: &Arc<Self>) -> Arc<Core> {
            let owner = self.clone();
            Core::new(Store::open(self.0.clone()), move || {
                let _ = &owner;
            })
        }
    }

    impl TestDir {
        /// Write a scratch file under the directory (removed with it) and return its path.
        pub(crate) fn file(&self, name: &str, bytes: &[u8]) -> String {
            std::fs::create_dir_all(&self.0).unwrap();
            let path = self.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            path.to_string_lossy().into_owned()
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.with_extension("captains"));
            let _ = std::fs::remove_dir_all(self.0.with_extension(crate::state::COMBINED));
            let _ = std::fs::remove_dir_all(self.0.with_extension(crate::state::CHATS));
            // The store's writer thread may still be finishing a save, which makes one removal fail on a new file.
            for _ in 0..50 {
                if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    pub(crate) fn thread(dir: &Arc<TestDir>) -> (Arc<Core>, String) {
        let core = dir.core();
        let project = core.open_project("/tmp");
        let id = core.new_thread(&project, Provider::Codex, "default", None);
        (core, id)
    }

    pub(crate) fn shop(dir: &Arc<TestDir>) -> (Arc<Core>, String, [String; 2]) {
        let folder = dir.0.join("shop");
        for repo in ["api", "web"] {
            std::fs::create_dir_all(folder.join(repo).join(".git")).unwrap();
        }
        let core = dir.core();
        let main = core.open_main_project(&folder.to_string_lossy());
        core.find_repos(&main, true);
        let repos = core.lock().repos(&main).map(|p| p.id.clone()).collect::<Vec<_>>();
        (core, main, repos.try_into().unwrap())
    }

    #[test]
    fn a_project_finds_new_repos_and_a_removed_one_stays_gone() {
        let dir = TestDir::new();
        let (core, main, [api, web]) = shop(&dir);
        let open = || core.lock().repos(&main).filter(|p| !p.archived).map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(open(), ["api", "web"]);
        for made in ["tools/lint/.git", "node_modules/dep/.git", ".cache/.git", "notes"] {
            std::fs::create_dir_all(dir.0.join("shop").join(made)).unwrap();
        }
        core.refresh_repos();
        assert_eq!(open(), ["api", "web", "lint"]);

        core.remove_project(&api).unwrap();
        core.refresh_repos();
        assert_eq!(open(), ["web", "lint"]);
        core.find_repos(&main, true);
        assert_eq!(open(), ["api", "web", "lint"]);

        let own = core.new_thread(&web, Provider::Claude, "default", None);
        core.set_project_archived(&main, true);
        assert!(open().is_empty());
        core.set_project_archived(&main, false);
        assert_eq!(open().len(), 3);
        core.set_project_archived(&web, true);
        core.set_project_archived(&main, true);
        core.set_project_archived(&main, false);
        assert_eq!(open(), ["api", "lint"], "a repo closed on its own stays closed");
        core.set_project_archived(&web, false);
        core.remove_project(&main).unwrap();
        let st = core.lock();
        assert!(st.projects.is_empty() && st.thread(&own).is_none());
        assert!(dir.0.join("shop/api/.git").is_dir());
    }

    #[test]
    fn a_repo_already_open_brings_its_threads_and_memory_into_the_project() {
        let dir = TestDir::new();
        let folder = dir.0.join("shop");
        std::fs::create_dir_all(folder.join("api/.git")).unwrap();
        let core = dir.core();
        let api = core.open_project(&folder.join("api").to_string_lossy());
        let own = core.new_thread(&api, Provider::Claude, "default", None);
        core.memory.put(&core.store, &api, Some("decisions"), "db", "postgres", vec![], "", false).unwrap();
        let main = core.open_main_project(&folder.to_string_lossy());
        core.find_repos(&main, true);
        let st = core.lock();
        assert_eq!((st.project(&api).unwrap().parent.as_ref(), st.thread(&own).map(|t| t.project.as_str())), (Some(&main), Some(api.as_str())));
        drop(st);
        let kept = |project: &str| core.memory.list(&core.store, project, Some("decisions"), "", 10).unwrap().len();
        assert_eq!((kept(&main), kept(&api)), (1, 0));
    }

    #[test]
    fn projects_from_anywhere_combine_and_come_apart_without_losing_anything() {
        let dir = TestDir::new();
        let core = dir.core();
        let [api, web, cli] = ["api", "web", "cli"].map(|name| {
            let folder = dir.0.join(name).join("code");
            std::fs::create_dir_all(folder.join(".git")).unwrap();
            let id = core.open_project(&folder.to_string_lossy());
            core.rename_project(&id, name);
            id
        });
        let own = core.new_thread(&api, Provider::Claude, "default", None);
        core.memory.put(&core.store, &api, Some("decisions"), "db", "postgres", vec![], "", false).unwrap();
        let main = core.combine_projects(&web, &api).unwrap();
        assert_eq!(core.lock().project(&main).unwrap().stack, Some(0));
        let names = |main: &str| core.lock().repos(main).map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&main), ["api", "web"]);
        assert_eq!(core.lock().project(&main).unwrap().name, "api and web");
        assert_eq!(core.lock().thread(&own).unwrap().project, api);
        assert_eq!(core.reach(&own).open.len(), 1);
        assert!(core.combine_projects(&main, &cli).is_err() && core.combine_projects(&api, &cli).is_err() && core.combine_projects(&cli, &cli).is_err());
        assert_eq!(core.combine_projects(&cli, &main).unwrap(), main);
        core.refresh_repos();
        assert_eq!(names(&main), ["api", "web", "cli"]);

        core.rename_project(&main, "School");
        core.leave_project(&cli);
        assert_eq!(names(&main), ["api", "web"]);
        let folder = core.lock().project(&main).unwrap().path.clone();
        let whole = core.new_thread(&main, Provider::Claude, "default", None);
        core.leave_project(&web);
        assert_eq!(names(&main), ["api"], "a project with its own threads stays");
        core.delete(&whole).unwrap();
        core.combine_projects(&web, &main).unwrap();
        core.set_project_archived(&main, true);
        core.leave_project(&web);
        let st = core.lock();
        assert!(st.projects.iter().all(|p| !p.archived), "nothing stays closed with a project that is gone");
        assert!(st.project(&main).is_none() && st.projects.iter().all(|p| p.parent.is_none()));
        assert_eq!((st.projects.len(), st.thread(&own).map(|t| t.project.clone())), (3, Some(api.clone())));
        drop(st);
        assert!(!std::path::Path::new(&folder).exists() && dir.0.join("api/code/.git").is_dir());
        for id in [&api, &web, &cli] {
            assert_eq!(core.memory.list(&core.store, id, Some("decisions"), "", 10).unwrap().len(), 1);
        }
    }

    #[test]
    fn a_repo_that_asks_first_keeps_asking_in_a_project_and_out_of_it() {
        let dir = TestDir::new();
        let core = dir.core();
        let [free, asks, third] = ["free", "asks", "third"].map(|name| {
            let at = dir.0.join(name);
            std::fs::create_dir_all(&at).unwrap();
            core.open_project(&at.to_string_lossy())
        });
        core.update(|st| st.settings.autonomous = false);
        let own = |autonomous| Overrides { autonomous: Some(autonomous), ..Default::default() };
        core.set_project_overrides(&free, own(true));
        let main = core.combine_projects(&asks, &free).unwrap();
        let [one, two] = [&free, &asks].map(|p| core.new_thread(p, Provider::Claude, "default", None));
        assert!(core.reach(&one).open.is_empty(), "a thread nobody watches is not let into a repo that asks");
        assert_eq!(core.reach(&two).open.len(), 1);
        {
            let st = core.lock();
            let note = st.project_note(st.thread(&one).unwrap()).unwrap();
            assert_eq!(note.matches("asks the person first").count(), 1, "{note}");
        }
        core.set_project_overrides(&main, own(true));
        core.combine_projects(&third, &main).unwrap();
        assert!(core.lock().asks_first(&third), "joining does not loosen a repo");
        core.set_project_overrides(&main, own(false));
        core.set_project_overrides(&asks, Default::default());
        core.update(|st| st.settings.autonomous = true);
        core.leave_project(&asks);
        assert!(core.lock().asks_first(&asks), "nor does leaving");
        let folder = core.lock().project(&main).unwrap().path.clone();
        core.delete(&one).unwrap();
        core.remove_project(&third).unwrap();
        assert!(core.lock().project(&main).is_none() && !std::path::Path::new(&folder).exists());
    }

    #[test]
    fn a_walled_thread_keeps_to_its_own_repos_memory() {
        let dir = TestDir::new();
        let (core, main, [api, web]) = shop(&dir);
        let lead = core.new_thread(&api, Provider::Claude, "default", None);
        let worker = core.new_thread(&api, Provider::Claude, "default", Some(&lead));
        let whole = core.new_thread(&main, Provider::Claude, "default", None);
        let hand = core.new_thread(&web, Provider::Claude, "default", Some(&whole));
        let place = |id: &str| {
            let st = core.lock();
            st.memory_project(st.thread(id).unwrap()).to_string()
        };
        assert!([&lead, &worker, &whole, &hand].iter().all(|id| place(id) == main));
        for id in [&lead, &worker, &whole, &hand] {
            core.edit(id, |t| t.walled = true);
        }
        assert_eq!([place(&lead), place(&worker), place(&whole), place(&hand)], [api.clone(), api, main.clone(), main]);
    }

    #[test]
    fn a_repo_found_in_its_projects_folder_stays_there() {
        let dir = TestDir::new();
        let (core, main, [api, _]) = shop(&dir);
        core.leave_project(&api);
        assert_eq!(core.lock().repos(&main).count(), 2);
        let folder = dir.0.join("other");
        std::fs::create_dir_all(&folder).unwrap();
        let other = core.open_project(&folder.to_string_lossy());
        core.combine_projects(&other, &main).unwrap();
        assert_eq!(core.lock().repos(&main).count(), 3);
        core.remove_project(&other).unwrap();
        assert!(core.lock().project(&other).is_none());
        core.remove_project(&api).unwrap();
        assert!(core.lock().project(&api).unwrap().archived);
    }

    #[test]
    fn projects_and_threads_keep_the_order_they_are_dragged_into() {
        let dir = TestDir::new();
        let core = dir.core();
        let [a, b, c] = ["a", "b", "c"].map(|name| core.open_project(&dir.0.join(name).to_string_lossy()));
        let order = || core.lock().projects.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        core.move_project(&c, &a, false);
        assert_eq!(order(), [c.clone(), a.clone(), b.clone()]);
        core.move_project(&c, &b, true);
        assert_eq!(order(), [a.clone(), b.clone(), c.clone()]);
        core.move_project(&a, &a, true);
        core.move_project(&a, "gone", true);
        assert_eq!(order(), [a.clone(), b, c]);
        let [one, two] = [0, 1].map(|_| core.new_thread(&a, Provider::Claude, "default", None));
        core.place_threads(&[two.clone(), one.clone()]);
        let st = core.lock();
        assert_eq!((st.thread(&two).unwrap().place, st.thread(&one).unwrap().place, st.settings.sidebar_sort), (1, 2, SidebarSort::Manual));
    }

    #[test]
    fn two_repos_that_disagree_both_keep_their_note_in_the_project() {
        let dir = TestDir::new();
        let folder = dir.0.join("shop");
        let core = dir.core();
        for (repo, db) in [("api", "postgres"), ("web", "sqlite"), ("cli", "postgres"), ("tools/web", "redis")] {
            std::fs::create_dir_all(folder.join(repo).join(".git")).unwrap();
            let id = core.open_project(&folder.join(repo).to_string_lossy());
            core.memory.put(&core.store, &id, Some("decisions"), "db", db, vec![], "", false).unwrap();
        }
        let main = core.open_main_project(&folder.to_string_lossy());
        core.find_repos(&main, true);
        let mut kept: Vec<_> = core.memory.list(&core.store, &main, Some("decisions"), "", 10).unwrap().into_iter().map(|e| (e.key, e.value)).collect();
        kept.sort();
        assert_eq!(kept.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), ["db", "db-web", "db-web-2"]);
        kept.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(kept.iter().map(|(_, value)| value.as_str()).collect::<Vec<_>>(), ["postgres", "redis", "sqlite"]);
    }

    #[test]
    fn a_repo_uses_the_projects_settings_until_it_has_its_own() {
        let dir = TestDir::new();
        let (core, main, [api, web]) = shop(&dir);
        core.update(|st| {
            st.settings.autonomous = false;
            for p in st.projects.iter_mut() {
                if p.id == main {
                    (p.overrides.autonomous, p.overrides.branch_prefix) = (Some(true), Some("team/".into()));
                } else if p.id == web {
                    (p.overrides.autonomous, p.overrides.branch_prefix) = (Some(false), Some("web/".into()));
                }
            }
        });
        let new = |project: &str| core.new_thread(project, Provider::Claude, "default", None);
        let ids = [new(&main), new(&api), new(&web)];
        let st = core.lock();
        assert_eq!(ids.each_ref().map(|id| st.autonomous(st.thread(id).unwrap())), [true, true, false]);
        assert_eq!([&main, &api, &web].map(|p| st.branch_prefix(p)), ["team/", "team/", "web/"]);
    }

    #[test]
    fn only_an_ordinary_thread_waits_for_the_person_and_hears_about_sibling_repos() {
        let dir = TestDir::new();
        let (core, _, [api, _]) = shop(&dir);
        core.update(|st| st.settings.autonomous = true);
        let place = dir.0.join("shop/api/.leo/worktrees/pr-42");
        std::fs::create_dir_all(&place).unwrap();
        let new = |edit: &dyn Fn(&mut Thread)| {
            let id = core.new_thread(&api, Provider::Claude, "default", None);
            core.edit(&id, |t| edit(t));
            id
        };
        let own = new(&|_| {});
        let fixing = new(&|t| t.harness.pull.fixing = Some(Default::default()));
        let repo = core.lock().project(&api).unwrap().path.clone();
        let fork = new(&|t| t.cwd = Some(format!("{repo}/.leo/worktrees/pr-42")));
        assert_eq!([&own, &fixing, &fork].map(|id| core.runs_free(id)), [Some(true), Some(false), Some(false)]);
        assert!(core.reach(&fork).open.is_empty());
        core.update(|st| st.settings.autonomous = false);
        assert!(core.set_approvals(&own, Some(true)));
        assert!([&fixing, &fork].iter().all(|id| !core.set_approvals(id, Some(true))));
        for id in [&own, &fixing, &fork] {
            core.edit(id, |t| t.approvals = Some(true));
        }
        assert_eq!([&own, &fixing, &fork].map(|id| core.runs_free(id)), [Some(true), None, None], "a saved choice never loosens strangers' code");
        assert!(core.reach(&own).open.is_empty(), "a freed thread stays out of a repo that asks");
        let side = core.open_side_chat(&own).unwrap();
        let worker = core.new_thread(&api, Provider::Claude, "default", Some(&own));
        assert_eq!([&side, &worker].map(|id| core.runs_free(id).is_some()), [true, false]);
        assert!(core.set_approvals(&own, Some(false)) && !core.set_approvals(&worker, Some(false)));
        let copy = core.branch(&worker, None, |_| None, |_| {}).unwrap();
        assert_eq!(core.lock().thread(&copy).unwrap().approvals, Some(false), "a copy of a worker keeps what its lead was told");
        core.edit(&own, |t| t.approvals = Some(true));
        let copy = core.branch(&own, None, |_| None, |_| {}).unwrap();
        assert_eq!(core.lock().thread(&copy).unwrap().approvals, None, "a copy never starts out free");
        core.update(|st| st.settings.autonomous = true);
        let noted = |id: &str| {
            core.edit(id, |t| t.turn = 1);
            core.update(|st| {
                let (main, note) = project_place(st, id);
                let t = st.thread_mut(id).unwrap();
                core.start_request(t, (&main, note), "go on".into(), vec![]);
                t.project_note.is_some()
            })
        };
        let pending = new(&|t| {
            t.worktree_pending = true;
            t.harness.from = Some(crate::state::BranchFrom { name: "fix".into(), pull: Some(43), fork: true, url: String::new(), ticket: String::new() });
        });
        assert_eq!([&own, &fork, &pending].map(|id| noted(id)), [true, false, false]);
    }

    #[test]
    fn a_folder_that_is_one_repo_never_gains_repos() {
        let dir = TestDir::new();
        let folder = dir.0.join("app");
        std::fs::create_dir_all(folder.join(".git")).unwrap();
        std::fs::create_dir_all(folder.join("vendor/lib/.git")).unwrap();
        let core = dir.core();
        let id = core.open_project(&folder.to_string_lossy());
        core.refresh_repos();
        core.find_repos(&id, true);
        assert_eq!(core.lock().projects.len(), 1);
        assert!(!core.lock().holds_repos(&id));
    }

    #[test]
    fn a_thread_reaches_its_sibling_repos_unless_it_is_confined() {
        let dir = TestDir::new();
        let (core, main, [api, web]) = shop(&dir);
        let folder = |repo: &str| dir.0.join("shop").join(repo).canonicalize().unwrap();
        let new = |project: &str, parent: Option<&str>| core.new_thread(project, Provider::Claude, "default", parent);
        let whole = new(&main, None);
        let own = new(&api, None);
        let worker = new(&api, Some(&own));
        assert_eq!(core.reach(&whole).open, [folder("api"), folder("web")]);
        assert_eq!(core.reach(&own).open, [folder("web")]);
        assert_eq!(core.reach(&worker).open, [folder("web")]);
        assert!(core.reach(&own).read_only(&[".git/config"]).any(|p| p == folder("web").join(".git/config")));
        let note = |id: &str| {
            let st = core.lock();
            st.project_note(st.thread(id).unwrap())
        };
        assert!(note(&own).is_some_and(|n| n.contains("web") && n.contains("leo.project")));

        let confined: [fn(&mut Thread); 3] = [|t| t.walled = true, |t| t.scout = true, |t| t.harness.pull.fixing = Some(Default::default())];
        for confine in confined {
            for project in [&main, &api] {
                let id = new(project, None);
                core.edit(&id, confine);
                assert!(core.reach(&id).open.is_empty());
            }
        }
        let fixing = new(&api, None);
        core.edit(&fixing, |t| t.harness.pull.fixing = Some(Default::default()));
        assert!(core.reach(&fixing).open.is_empty());

        core.set_project_archived(&web, true);
        assert!(core.reach(&own).open.is_empty());
        let alone = new(&core.open_project("/tmp"), None);
        assert_eq!(core.reach(&alone), Default::default());
        assert!(core.temp_closed(), "another project in /tmp stays out of a thread's reach");
        core.update(|st| st.projects.retain(|p| p.path != "/tmp"));
        assert!(!core.temp_closed());
    }

    fn peer(id: &str, parent: Option<&str>, status: Status, paths: &[&str]) -> Thread {
        let mut t: Thread = serde_json::from_value(json!({
            "id": id, "name": id, "project": "p", "parent": parent, "title": "", "provider": "codex", "model": "default", "status": "Idle"
        }))
        .unwrap();
        t.status = status;
        t.touched_paths = paths.iter().map(|p| p.to_string()).collect();
        t
    }

    #[test]
    fn a_self_started_turn_keeps_the_transcript_is_not_replayed_and_respects_a_stop() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.items.extend([Item::new(Kind::User, "deploy"), Item::new(Kind::Assistant, "done")]);
            (t.turn, t.loaded) = (1, true);
            core.save_thread(t);
        });
        core.store.flush();
        core.collect_garbage(Duration::ZERO);
        assert!(!core.lock().thread(&id).unwrap().loaded);
        let mut told = None;
        assert_eq!(core.follow_up_turn(&id, Provider::Codex, 1, |turn| told = Some(turn)), Some(2));
        assert_eq!(told, Some(2));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!(t.items.len(), 2);
            assert_eq!(unfinished_request(t).unwrap().0, "Continue where you left off.");
        }
        core.edit(&id, |t| (t.status, t.last_turn_stopped) = (Status::Idle, true));
        assert_eq!(core.follow_up_turn(&id, Provider::Codex, 2, |_| panic!("a stopped thread stays stopped")), None);
    }

    #[test]
    fn a_worker_finishing_during_its_leads_self_started_turn_is_still_reported() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.threads.push(peer("scout-worker", Some(&id), Status::Idle, &[])));
        core.edit(&id, |t| (t.turn, t.harness.awaiting) = (1, vec!["scout-worker".into()]));
        assert_eq!(core.follow_up_turn(&id, Provider::Codex, 1, |_| {}), Some(2));
        let (_, turn, prompt, _) = core.finish_turn(&id, 2, TurnEnd::Completed(None)).unwrap();
        assert_eq!(turn, 3);
        assert!(prompt.contains(WORKERS_DONE), "{prompt}");
    }

    #[test]
    fn a_self_started_turn_that_asks_something_is_not_talked_over_by_worker_results() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.threads.push(peer("scout-worker", Some(&id), Status::Idle, &[])));
        core.edit(&id, |t| (t.turn, t.harness.awaiting) = (1, vec!["scout-worker".into()]));
        assert_eq!(core.follow_up_turn(&id, Provider::Codex, 1, |_| {}), Some(2));
        core.edit(&id, |t| t.items.push(Item::new(Kind::Assistant, "Which one should I keep?")));
        assert!(core.finish_turn(&id, 2, TurnEnd::Completed(None)).is_none());
        assert!(core.lock().thread(&id).unwrap().harness.awaiting.is_empty());
    }

    #[test]
    fn a_name_saved_with_an_emoji_loads_as_the_animal_alone() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let other = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&id, |t| t.name = "\u{1F41D} bee 2".into());
        core.edit(&other, |t| t.name = "bee 3".into());
        core.shutdown();
        drop(core);
        let core = dir.core();
        let st = core.lock();
        assert_eq!(st.thread(&id).unwrap().name, "bee 2");
        assert_eq!(st.thread(&other).unwrap().name, "bee 3");
    }

    #[test]
    fn paths_are_relative_to_the_thread_dir_then_the_project() {
        assert_eq!(rel_path("/p/.leo/worktrees/fox", "/p", "/p/.leo/worktrees/fox/src/a.rs"), "src/a.rs");
        assert_eq!(rel_path("/p", "/p", "src/a.rs"), "src/a.rs");
        assert_eq!(rel_path("/p/wt", "/p", "/p/src/a.rs"), "src/a.rs");
        assert_eq!(rel_path("/p", "/p", "/etc/hosts"), "/etc/hosts");
    }

    #[test]
    fn touched_paths_are_recorded_once_for_the_active_turn() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.turn = 1;
            t.status = Status::Running;
        });
        core.record_touched(&id, 1, &["/tmp/src/a.rs".into(), "src/a.rs".into(), "/tmp/src/b.rs".into()]);
        core.record_touched(&id, 9, &["/tmp/stale.rs".into()]);
        assert_eq!(core.lock().thread(&id).unwrap().touched_paths, ["src/a.rs", "src/b.rs"]);
    }

    #[test]
    fn dupe_notes_are_once_per_symbol_and_three_per_turn() {
        let mut seen = Default::default();
        assert!(take_dupe_note(&mut seen, 1, "a.rs:f"));
        assert!(!take_dupe_note(&mut seen, 1, "a.rs:f"), "once per symbol");
        assert!(take_dupe_note(&mut seen, 1, "a.rs:g") && take_dupe_note(&mut seen, 1, "a.rs:h"));
        assert!(!take_dupe_note(&mut seen, 1, "a.rs:i"), "three per turn");
        assert!(take_dupe_note(&mut seen, 2, "a.rs:i"), "the budget resets with the turn");
        assert!(!take_dupe_note(&mut seen, 2, "a.rs:f"), "a noted symbol stays noted");
    }

    #[test]
    fn peer_notices_go_to_running_non_isolated_peers_once_per_two_minutes() {
        let mut st = State::default();
        let mut isolated = peer("iso", Some("lead"), Status::Running, &["x"]);
        isolated.cwd = Some("/p/.leo/worktrees/iso".into());
        st.threads = vec![
            peer("lead", None, Status::Running, &[]),
            peer("editor", Some("lead"), Status::Running, &["x"]),
            peer("busy", Some("lead"), Status::Running, &["x"]),
            peer("done", Some("lead"), Status::Idle, &["x"]),
            peer("other-file", Some("lead"), Status::Running, &["y"]),
            peer("stranger", Some("elsewhere"), Status::Running, &["x"]),
            isolated,
        ];
        let editor = st.thread("editor").unwrap();
        let (mut sent, t0) = (HashMap::new(), Instant::now());
        let targets = |sent: &mut HashMap<(String, String), Instant>, path: &str, at: Instant| {
            peer_targets(&st, sent, editor, &[path.to_string()], at).into_iter().map(|n| n.0).collect::<Vec<_>>()
        };
        assert_eq!(targets(&mut sent, "x", t0), ["busy"]);
        assert!(targets(&mut sent, "x", t0 + Duration::from_secs(119)).is_empty());
        assert_eq!(targets(&mut sent, "x", t0 + Duration::from_secs(241)), ["busy"]);
        assert!(targets(&mut sent, ".leo/worktrees/iso/x", t0).is_empty());
        let mut isolated_editor = peer("iso-editor", Some("lead"), Status::Running, &[]);
        isolated_editor.cwd = Some("/p/.leo/worktrees/e".into());
        assert!(peer_targets(&st, &mut HashMap::new(), &isolated_editor, &["x".into()], t0).is_empty());
    }

    #[test]
    fn a_write_over_a_file_another_live_thread_edited_clashes() {
        let mut st = State::default();
        let mut stale = peer("stale", None, Status::Idle, &["notes.txt"]);
        stale.last_active = 1_000;
        let mut recent = peer("recent", None, Status::Idle, &["notes.txt"]);
        recent.last_active = 1_500;
        st.threads = vec![peer("me", None, Status::Running, &[]), stale, peer("busy", None, Status::Running, &["a.rs"]), recent];
        let me = st.thread("me").unwrap();
        assert_eq!(overwrite_clash(&st, me, "notes.txt", 1_700).as_deref(), Some("recent"));
        assert_eq!(overwrite_clash(&st, me, "a.rs", 99_999).as_deref(), Some("busy"));
        assert_eq!(overwrite_clash(&st, me, "notes.txt", 99_999), None, "edits older than ten minutes are not live");
        let mine = peer("mine", None, Status::Running, &["a.rs"]);
        assert_eq!(overwrite_clash(&st, &mine, "a.rs", 1_700), None, "a thread may rewrite what it wrote itself");
    }

    #[test]
    fn steering_an_idle_thread_is_a_normal_send_and_bad_targets_are_refused() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.codex.enabled = false);
        core.steer(&id, "  hello  ").unwrap();
        {
            let st = core.lock();
            let items = &st.thread(&id).unwrap().items;
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].text, "Codex is turned off in Settings");
        }
        assert_eq!(core.steer("gone", "hi"), Err("thread is gone".into()));
        assert!(core.steer(&id, "   ").is_err());
    }

    #[test]
    fn steering_a_running_thread_marks_the_item_and_queues_it_when_delivery_fails() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.provider = Provider::Claude;
            t.turn = 1;
            t.status = Status::Running;
        });
        let (provider, turn, item) = core.begin_steer(&id, "use the cache").unwrap().unwrap();
        assert_eq!((provider, turn), (Provider::Claude, 1));
        {
            let st = core.lock();
            let i = st.thread(&id).unwrap().items.last().unwrap();
            assert_eq!((i.kind.clone(), i.text.as_str(), i.detail.as_str()), (Kind::User, "use the cache", "steer"));
        }
        core.deliver_steer(&id, provider, turn, &item, "use the cache", usize::MAX);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.items[0].kind, Kind::Notice, "a failed steer keeps its transcript index");
        assert_eq!(t.queue, ["use the cache"]);
    }

    #[test]
    fn a_failed_worker_warns_the_next_one_without_task_routing() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        let task = "Fix the codex handshake timeout in the rpc client";
        core.edit(&worker, |t| {
            t.harness.task = task.into();
            t.items.push(Item::new(Kind::User, task));
            t.turn = 1;
            t.status = Status::Running;
        });
        assert!(!core.lock().settings.task_routing);
        core.finish_turn(&worker, 1, TurnEnd::Failed("the handshake test hung".into()));
        let hints = core.memory.context_hints(&core.store, &project, task, "", 700);
        assert!(hints.contains("[past failure] the handshake test hung"), "{hints}");
    }

    #[test]
    fn codex_worker_out_of_quota_moves_to_claude() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        core.update(|st| st.settings.task_routing = true);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        core.edit(&worker, |t| {
            t.tier = Some("small".into());
            t.items.push(Item::new(Kind::User, "Write the tests"));
            t.turn = 1;
            t.status = Status::Running;
        });
        let start = core.finish_turn(&worker, 1, TurnEnd::Failed("You've hit your usage limit. Try again at 6:02 AM.".into()));
        let (provider, turn, text, _) = start.expect("the task is sent again");
        assert_eq!((provider, turn), (Provider::Claude, 2));
        assert!(text.contains("with Codex") && text.ends_with("\n\nWrite the tests"), "the worker carries its context over");
        let st = core.lock();
        let t = st.thread(&worker).unwrap();
        assert_eq!((t.provider, t.model.as_str(), t.status), (Provider::Claude, "claude-haiku-5-5", Status::Running));
        assert_eq!(st.codex_limits.as_ref().map(|l| l.used_percent), Some(100.0));
    }

    #[test]
    fn projects_rename_archive_and_remove_without_touching_disk() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        core.rename_project(&project, " Acme ");
        core.set_project_archived(&project, true);
        assert!(core.lock().project(&project).is_some_and(|p| p.name == "Acme" && p.archived));
        assert_eq!(core.open_project("/tmp"), project);
        assert!(core.lock().project(&project).is_some_and(|p| p.name == "Acme" && !p.archived));
        assert!(core.lock().thread(&id).is_some());
        core.remove_project(&project).unwrap();
        let st = core.lock();
        assert!(st.projects.is_empty() && st.threads.is_empty());
        assert!(std::path::Path::new("/tmp").exists());
    }

    #[test]
    fn delete_removes_thread_workers_and_transcripts() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&id));
        core.edit(&worker, |t| t.items.push(Item::new(Kind::User, "hi")));
        core.save_thread(core.lock().thread(&worker).unwrap());
        core.store.flush();
        let file = dir.0.join("threads").join(format!("{worker}.jsonl"));
        assert!(file.exists());
        core.set_archived(&id, true);
        assert!(core.lock().thread(&worker).unwrap().archived);
        core.rename(&id, "  Renamed  ");
        assert_eq!(core.lock().thread(&id).unwrap().title, "Renamed");
        core.delete(&id).unwrap();
        core.store.flush();
        assert!(core.lock().threads.is_empty());
        assert!(!file.exists());
    }

    fn git_in(cwd: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(cwd).output().unwrap();
        assert!(out.status.success(), "{args:?}");
    }

    #[test]
    fn thread_changes_capture_shell_and_filter_overlapping_threads() {
        let temp = TestDir::new();
        let repo = temp.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let cwd = repo.to_str().unwrap();
        git_in(&repo, &["init", "-q", "--template="]);
        git_in(&repo, &["config", "commit.gpgSign", "false"]);
        git_in(&repo, &["commit", "-qm", "init", "--allow-empty"]);
        std::fs::write(repo.join("preexisting.txt"), "user\n").unwrap();
        let core = Core::new(Store::open(temp.0.join("data")), || {});
        let project = core.open_project(cwd);
        let first = core.new_thread(&project, Provider::Codex, "default", None);
        let second = core.new_thread(&project, Provider::Claude, "default", None);
        let start = |id: &str, turn| {
            core.edit(id, |t| {
                t.turn = turn;
                t.status = Status::Running;
                t.items.push(Item::new(Kind::User, "Edit"));
            });
            core.snapshot_turn(id, turn);
        };
        let capture = |id: &str, turn| {
            let before = core.change_turns.lock().unwrap()[id].before.clone().unwrap();
            core.save_turn_changes(id, turn, cwd, &before);
        };

        start(&first, 1);
        std::fs::write(repo.join("shell.txt"), "from shell\n").unwrap();
        git_in(&repo, &["add", "shell.txt"]);
        git_in(&repo, &["commit", "-qm", "via shell"]);
        capture(&first, 1);
        let changed = |id: &str| core.lock().thread(id).unwrap().harness.changed;
        assert_eq!(changed(&first), Some(crate::state::TurnChanged { turn: 1, files: 1, added: 1, removed: 0 }));

        start(&first, 2);
        start(&second, 1);
        std::fs::write(repo.join("first.txt"), "from Codex\n").unwrap();
        std::fs::write(repo.join("second.txt"), "from Claude\n").unwrap();
        core.change_turns.lock().unwrap().get_mut(&first).unwrap().reported.insert("first.txt".into());
        core.change_turns.lock().unwrap().get_mut(&second).unwrap().reported.insert("second.txt".into());
        capture(&first, 2);
        capture(&second, 1);
        assert_eq!(changed(&first), Some(crate::state::TurnChanged { turn: 2, files: 1, added: 1, removed: 0 }));
        std::fs::write(repo.join("shell.txt"), "later change\n").unwrap();

        let read = |id| {
            let trees = core.lock().thread(id).unwrap().change_trees.clone();
            crate::git::thread_changes(cwd, &trees, None, &[]).unwrap()
        };
        let first = read(&first);
        assert_eq!(first.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["first.txt", "shell.txt"]);
        assert!(first.files[1].lines.iter().any(|l| l == "+from shell"));
        assert_eq!(first.committable, ["first.txt"]);
        let second = read(&second);
        assert_eq!(second.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["second.txt"]);
        assert_eq!(second.committable, ["second.txt"]);
        core.store.flush();
    }

    /// A git project with a lead and one isolated worker; the repo lives inside the test dir.
    fn isolated_worker(dir: &TestDir) -> (Arc<Core>, String, String, String) {
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q"]);
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let project = core.open_project(repo.to_str().unwrap());
        let lead = core.new_thread(&project, Provider::Claude, "default", None);
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        let (path, _) = crate::git::add_worktree(repo.to_str().unwrap(), "fox-1", "leo/").unwrap();
        core.edit(&worker, |t| t.cwd = Some(path.clone()));
        (core, lead, worker, path)
    }

    #[test]
    fn shutdown_kills_a_group_that_ignores_sigterm() {
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        struct Reap(Child);
        impl Drop for Reap {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let dir = TestDir::new();
        let (core, _) = thread(&dir);
        let mut proc = Reap(Command::new("/bin/sh")
            .args(["-c", "trap '' TERM; echo ready; exec /bin/sleep 60"])
            .stdout(Stdio::piped()).process_group(0).spawn().unwrap());
        let mut ready = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(proc.0.stdout.take().unwrap()), &mut ready).unwrap();
        assert_eq!(ready.trim(), "ready");
        let pid = proc.0.id();
        core.add_pid(pid);
        core.shutdown();
        assert_eq!(proc.0.wait().unwrap().signal(), Some(libc::SIGKILL));
        core.shutdown();
        assert!(core.store.load().procs.is_empty());
    }

    #[test]
    fn settle_waits_for_anything_still_going_and_counts_from_the_last_activity() {
        let dir = TestDir::new();
        let (core, id, worker, path) = isolated_worker(&dir);
        let now = unix_now();
        core.edit(&id, |t| t.last_active = now - 8 * 86_400);
        let original = core.lock().thread(&id).unwrap().clone();
        assert!(original.due(now, 7));
        assert!(!original.due(now - 2 * 86_400, 7));
        assert!(!original.due(now, 0));
        let eligible = || {
            let st = core.lock();
            core.eligible(&st, st.thread(&id).unwrap(), &[])
        };
        assert!(eligible());
        {
            let st = core.lock();
            assert!(!core.eligible(&st, &original, &[(1, path.clone())]));
        }
        let blockers: &[fn(&mut Thread)] = &[
            |t| t.status = Status::Running,
            |t| t.status = Status::WaitingApproval,
            |t| t.status = Status::Stopping,
            |t| t.pinned = true,
            |t| t.archived = true,
            |t| t.pair = Some("pair".into()),
            |t| t.queue.push("next".into()),
            |t| t.resume_at = Some(1),
            |t| t.resume_text = Some("later".into()),
            |t| t.captain = Some(Captain::default()),
            |t| t.items.push(Item::new(Kind::Assistant, "Which branch?")),
            |t| (t.loaded, t.final_text) = (false, Some("Which branch?".into())),
            |t| t.walled = true,
            |t| t.worktree_pending = true,
            |t| t.harness.measuring = true,
            |t| t.harness.pull.merge = true,
            |t| t.harness.pull.fix = true,
        ];
        for block in blockers {
            core.edit(&id, block);
            assert!(!eligible());
            core.edit(&id, |t| *t = original.clone());
        }
        let job = core.new_thread(&original.project, Provider::Claude, "default", None);
        core.edit(&job, |t| t.status = Status::Running);
        core.edit(&id, |t| t.harness.jobs.push(job.clone()));
        assert!(!eligible());
        core.edit(&job, |t| t.status = Status::Idle);
        core.set_focus(Some(&id));
        assert!(eligible());
        core.set_focus(None);
        core.edit(&worker, |t| t.status = Status::Running);
        assert!(!eligible());
        core.edit(&worker, |t| t.status = Status::Idle);
        std::fs::write(Path::new(&path).join("new"), "work").unwrap();
        git_in(&dir.0.join("repo"), &["commit", "-q", "--allow-empty", "-m", "elsewhere"]);
        core.edit(&id, |t| t.unread = true);
        assert!(core.settle_finished(Some(&original.project)).is_empty(), "the button leaves unread replies");
        core.settle_scan(&mut HashMap::new());
        core.store.flush();
        assert!(core.store.load().thread(&id).unwrap().settled, "a week on, unread and unsaved work fold too");
        assert!(Path::new(&path).is_dir());
        assert!(core.prepare_send(&id, "more", vec![]).is_some());
        assert!(!core.lock().thread(&id).unwrap().settled);
    }

    #[test]
    fn a_thread_brought_back_by_hand_stays_until_its_next_message() {
        let dir = TestDir::new();
        let (core, id, worker, _) = isolated_worker(&dir);
        core.edit(&id, |t| t.last_active = 1);
        let settled = || core.lock().thread(&id).unwrap().settled;
        core.settle_scan(&mut HashMap::new());
        assert!(settled());
        assert!(core.set_settled(&id, false));
        core.settle_scan(&mut HashMap::new());
        assert!(!settled());
        assert!(core.prepare_send(&id, "more", vec![]).is_some());
        assert!(!core.lock().thread(&id).unwrap().kept);
        let asked = core.lock().thread(&id).unwrap().asked_at;
        assert!(asked > 0);
        core.edit(&id, |t| { t.asked_at = 1; core.auto_turn(t, "continue".into()); });
        assert_eq!(core.lock().thread(&id).unwrap().asked_at, 1);
        core.edit(&id, |t| (t.status, t.last_active) = (Status::Idle, 1));
        core.settle_scan(&mut HashMap::new());
        assert!(settled());
        assert!(core.prepare_send(&worker, "continue", vec![]).is_some());
        assert!(!settled(), "a worker starting brings its lead back");
        core.edit(&worker, |t| t.status = Status::Idle);
        assert!(core.set_settled(&id, true));
        core.edit(&id, |t| t.queue_insert(0, "later".into(), vec![]));
        assert!(!settled());
    }

    #[test]
    fn settle_merged_reclaims_only_the_merged_clean_worktree() {
        let dir = TestDir::new();
        let (core, _, id, path) = isolated_worker(&dir);
        core.edit(&id, |t| t.parent = None);
        assert!(core.set_settled(&id, true));
        core.clean_worktrees(unix_now(), false);
        assert!(Path::new(&path).is_dir());
        assert!(core.set_settled(&id, false));
        assert!(!core.settle_pull(&id, 42));
        core.edit(&id, |t| t.kept = false);
        assert!(core.settle_pull(&id, 42));
        assert_eq!(core.take_settled_pulls(), [(id.clone(), 42)]);
        let t = core.lock().thread(&id).unwrap().clone();
        assert!(t.settled && !t.archived);
        core.clean_worktrees(unix_now(), false);
        assert!(!Path::new(&path).exists());
        assert!(core.set_settled(&id, false));
        assert!(!core.lock().thread(&id).unwrap().settled);
    }

    #[test]
    fn a_settled_thread_s_merged_commits_go_with_its_copy() {
        for (known, gone) in [(true, true), (false, false)] {
            let dir = TestDir::new();
            let (core, _, id, path) = merged_copy(&dir);
            if !known {
                core.merges.lock().unwrap().clear();
            }
            core.edit(&id, |t| (t.settled, t.merged, t.settled_pull) = (true, true, 42));
            core.clean_worktrees(unix_now(), false);
            assert_eq!(!Path::new(&path).exists(), gone, "merged at GitHub: {known}");
        }
    }

    #[test]
    fn a_pull_request_settles_its_thread_unless_a_message_or_the_person_came_later() {
        for (state, merged) in [("MERGED", true), ("CLOSED", false)] {
            let dir = TestDir::new();
            let (core, _, id, path) = isolated_worker(&dir);
            git_in(Path::new(&path), &["commit", "--allow-empty", "-qm", "work"]);
            std::fs::write(Path::new(&path).join("notes"), "not committed").unwrap();
            core.edit(&id, |t| {
                t.parent = None;
                t.harness.pull.number = 42;
                t.last_active = unix_now();
                t.asked_at = 100;
                t.unread = true;
            });
            let settled = || core.lock().thread(&id).unwrap().settled;
            let mut pr = crate::git::Pr { number: 42, state: state.into(), ended: 50, ..Default::default() };
            core.watched_settle(&id, &path, &pr, merged);
            assert!(!settled(), "{state}: finished before the latest message");
            pr.ended = 200;
            core.watched_settle(&id, &path, &pr, merged);
            let t = core.lock().thread(&id).unwrap().clone();
            assert!(t.settled && t.merged == merged, "{state}");
            core.clean_worktrees(unix_now(), false);
            assert!(Path::new(&path).is_dir(), "{state}: unsaved work keeps the folder");
            assert!(core.set_settled(&id, false));
            core.edit(&id, |t| t.settled_pull = 0);
            core.watched_settle(&id, &path, &pr, merged);
            assert!(!settled(), "{state}: kept open by hand");
        }
    }

    #[test]
    fn retired_worktree_is_reclaimed_and_restored_at_its_original_commit() {
        let dir = TestDir::new();
        let (core, _, worker, path) = isolated_worker(&dir);
        let repo = dir.0.join("repo");
        let now = unix_now();
        core.edit(&worker, |t| t.archived = true);
        core.clean_worktrees(now, false);
        assert!(!Path::new(&path).exists());
        assert!(!repo.join(".git/refs/heads/leo/fox-1").exists());
        assert!(core.store.load().reclaimed_worktrees.contains_key(&path));
        git_in(&repo, &["commit", "-qm", "new project tip", "--allow-empty"]);
        core.restore_thread_worktree(&worker).unwrap();
        assert_eq!(crate::git::worktree_counts(repo.to_str().unwrap(), &path), Ok((0, 0)));
        let log = Command::new("git").args(["log", "-1", "--format=%s"]).current_dir(&path).output().unwrap();
        assert_eq!(log.stdout, b"init\n");
        core.edit(&worker, |t| {
            t.archived = false;
            t.turn = 1;
            t.last_active = now - STORAGE_IDLE;
        });
        core.clean_worktrees(now, false);
        assert!(!Path::new(&path).exists());
    }

    #[test]
    fn setup_and_cleanup_refuse_a_project_link_outside_the_copy() {
        let dir = TestDir::new();
        let (core, lead, _, _) = isolated_worker(&dir);
        let project = dir.0.join("repo/app");
        std::fs::create_dir(&project).unwrap();
        let repo = project.to_str().unwrap();
        let (copy, _) = crate::git::add_worktree(repo, "owl", "leo/").unwrap();
        std::os::unix::fs::symlink(&project, Path::new(&copy).join("app")).unwrap();
        let log = dir.0.join("ran");
        let command = format!("pwd >> '{}'", log.display());
        core.run_setup(&lead, repo, &copy, &command, &|| true);
        crate::git::allow_clean_up(repo, &copy);
        assert!(crate::git::may_clean_up(repo, &copy));
        assert!(matches!(core.run_cleanup(repo, &copy, &command), copies::Cleanup::Skipped));
        assert!(!log.exists());
    }

    #[test]
    fn a_worktree_is_set_up_once_per_command_and_a_failed_setup_is_reported() {
        let dir = TestDir::new();
        let (core, lead, _, path) = isolated_worker(&dir);
        let repo = dir.0.join("repo");
        std::fs::write(repo.join(".git/info/exclude"), ".env\n.leo/\n").unwrap();
        std::fs::write(repo.join(".env"), "secret").unwrap();
        let project = core.lock().thread(&lead).unwrap().project.clone();
        core.set_project_setup(&project, " echo \"$LEO_PROJECT_ROOT\" >> ran ");
        core.edit(&lead, |t| t.cwd = Some(path.clone()));
        core.update(|st| begin_turn(st.thread_mut(&lead).unwrap(), "go".into()));
        assert!(core.set_up_worktree(&lead, 1));
        assert!(core.set_up_worktree(&lead, 1));
        let worktree = Path::new(&path);
        assert_eq!(std::fs::read_to_string(worktree.join(".env")).unwrap(), "secret");
        assert_eq!(std::fs::read_to_string(worktree.join("ran")).unwrap(), format!("{}\n", repo.display()));

        core.snapshot_turn(&lead, 1);
        let asked = core.lock().thread(&lead).unwrap().items.iter().find(|i| i.kind == Kind::User).cloned().unwrap();
        assert!(asked.snapshot.is_some(), "setup notices must not cost the message its undo snapshot");

        core.set_project_setup(&project, "echo broken >&2; exit 3");
        assert!(core.set_up_worktree(&lead, 1));
        let notice = core.lock().thread(&lead).unwrap().items.last().unwrap().text.clone();
        assert!(notice.contains("exit 3") && notice.contains("broken"), "{notice}");
    }

    #[test]
    fn a_worktrees_changes_come_into_the_project_once_its_agent_is_idle() {
        let dir = TestDir::new();
        let (core, _, worker, path) = isolated_worker(&dir);
        std::fs::write(Path::new(&path).join("work"), "done").unwrap();
        core.edit(&worker, |t| t.status = Status::Running);
        assert!(core.bring_worktree(&worker).is_err());
        core.edit(&worker, |t| t.status = Status::Idle);
        assert_eq!(core.bring_worktree(&worker), Ok(crate::git::Brought::Files(1)));
        assert_eq!(std::fs::read_to_string(dir.0.join("repo/work")).unwrap(), "done");
    }

    fn two_attempts(dir: &TestDir) -> (Arc<Core>, std::path::PathBuf, [String; 2], [String; 2]) {
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q"]);
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let project = core.open_project(repo.to_str().unwrap());
        let ids = core.new_pair(&project, [(Provider::Claude, "default", "high"), (Provider::Codex, "default", "low")]);
        let paths = [(&ids[0], "fox-1", "winner"), (&ids[1], "owl-1", "loser")].map(|(id, name, text)| {
            let (path, _) = crate::git::add_worktree(repo.to_str().unwrap(), name, "leo/").unwrap();
            std::fs::write(Path::new(&path).join("work"), text).unwrap();
            core.edit(id, |t| (t.cwd, t.worktree_pending) = (Some(path.clone()), false));
            path
        });
        (core, repo, ids, paths)
    }

    #[test]
    fn keeping_one_of_two_attempts_brings_it_in_and_shelves_the_other() {
        let dir = TestDir::new();
        let (core, repo, [winner, loser], [kept, other]) = two_attempts(&dir);

        std::fs::write(repo.join("work"), "mine").unwrap();
        assert_eq!(core.keep(&winner), Ok((crate::git::Brought::Conflicts(vec!["work".into()]), None)));
        assert!(Path::new(&other).exists() && !core.lock().thread(&loser).unwrap().archived);
        std::fs::remove_file(repo.join("work")).unwrap();

        core.edit(&loser, |t| t.status = Status::Running);
        let provider = {
            let (core, loser) = (core.clone(), loser.clone());
            std::thread::spawn(move || {
                if core.wait_until(Duration::from_secs(20), |st| st.thread(&loser).is_some_and(|t| t.status == Status::Stopping)) {
                    core.turn_done(&loser, None);
                }
            })
        };
        assert_eq!(core.keep(&winner), Ok((crate::git::Brought::Files(1), None)));
        provider.join().unwrap();
        assert_eq!(std::fs::read_to_string(repo.join("work")).unwrap(), "winner");
        assert!(Path::new(&kept).exists() && !Path::new(&other).exists());
        {
            let st = core.lock();
            assert!(st.thread(&loser).unwrap().archived && !st.thread(&winner).unwrap().archived);
            assert!(st.threads.iter().all(|t| t.pair.is_none()));
        }
        core.restore_thread_worktree(&loser).unwrap();
        assert_eq!(std::fs::read_to_string(Path::new(&other).join("work")).unwrap(), "loser");
    }

    #[test]
    fn discarding_a_pair_archives_both_attempts_and_keeps_their_work() {
        let dir = TestDir::new();
        let (core, repo, ids, paths) = two_attempts(&dir);
        let pair = core.lock().thread(&ids[0]).unwrap().pair.clone().unwrap();
        assert_eq!(core.discard_pair(&pair), Vec::<String>::new());
        {
            let st = core.lock();
            assert!(st.threads.iter().all(|t| t.archived && t.pair.is_none()));
        }
        assert!(paths.iter().all(|path| !Path::new(path).exists()));
        assert!(!repo.join("work").exists());
        core.restore_thread_worktree(&ids[1]).unwrap();
        assert_eq!(std::fs::read_to_string(Path::new(&paths[1]).join("work")).unwrap(), "loser");
    }

    fn set_up_copy(core: &Arc<Core>, thread: &str) {
        let turn = core.update(|st| {
            let t = st.thread_mut(thread).unwrap();
            begin_turn(t, "go".into());
            t.turn
        });
        assert!(core.set_up_worktree(thread, turn));
        core.edit(thread, |t| t.status = Status::Idle);
    }

    fn clean_up_with(core: &Arc<Core>, command: &str) {
        let project = core.lock().projects[0].id.clone();
        core.set_project_cleanup(&project, command);
    }

    #[test]
    fn the_clean_up_command_runs_in_the_copy_before_each_kind_of_removal() {
        use copies::CleanupNote;
        let wait_gone = |path: &str| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while Path::new(path).exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(!Path::new(path).exists());
        };
        for force in [false, true] {
            let dir = TestDir::new();
            let (core, _, worker, path) = isolated_worker(&dir);
            let log = dir.0.join("ran");
            set_up_copy(&core, &worker);
            clean_up_with(&core, &format!("pwd -P >> '{}'; echo broken >&2; exit 1", log.display()));
            let folder = std::fs::canonicalize(&path).unwrap();
            if force { core.delete_anyway(&worker) } else { core.delete(&worker).unwrap() }
            wait_gone(&path);
            let deadline = Instant::now() + Duration::from_secs(5);
            while core.cleanup_notes.lock().unwrap().is_empty() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(std::fs::read_to_string(&log).unwrap().trim(), folder.to_str().unwrap(), "force: {force}");
            assert_eq!(core.take_cleanup_notes(), [CleanupNote::Failed("exit 1".into(), "broken".into())]);
        }

        let dir = TestDir::new();
        let (core, _, worker, path) = isolated_worker(&dir);
        let log = dir.0.join("ran");
        clean_up_with(&core, &format!("echo x >> '{}'", log.display()));
        core.edit(&worker, |t| t.archived = true);
        core.clean_worktrees(unix_now(), false);
        assert!(!Path::new(&path).exists() && !log.exists(), "a copy that was never set up");
        core.restore_thread_worktree(&worker).unwrap();
        core.edit(&worker, |t| t.archived = false);
        set_up_copy(&core, &worker);
        core.edit(&worker, |t| t.archived = true);
        core.terminals.attach(&eframe::egui::Context::default());
        let shell = core.terminals.open(&path).unwrap();
        core.clean_worktrees(unix_now(), false);
        assert!(Path::new(&path).exists() && !log.exists(), "a terminal is open in it");
        assert!(core.terminals.close(shell));
        let deadline = Instant::now() + Duration::from_secs(20);
        while core.terminal_in(&path) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        core.clean_worktrees(unix_now() + WORKTREE_RETRY, false);
        assert!(!Path::new(&path).exists() && core.take_cleanup_notes().is_empty());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "x\n");

        let dir = TestDir::new();
        let (core, _, [winner, loser], [_, other]) = two_attempts(&dir);
        let log = dir.0.join("ran");
        set_up_copy(&core, &loser);
        clean_up_with(&core, &format!("cat work >> '{}'", log.display()));
        assert_eq!(core.keep(&winner), Ok((crate::git::Brought::Files(1), None)));
        assert!(!Path::new(&other).exists());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "loser");
    }

    #[test]
    fn a_copy_stays_when_the_clean_up_command_changes_files_and_goes_when_it_hangs() {
        use copies::CleanupNote;
        for (command, gone) in [
            ("echo new > new.txt", false),
            ("git -c user.name=t -c user.email=t@t commit -q --allow-empty -m more", false),
            ("sleep 300", true),
        ] {
            let dir = TestDir::new();
            let (core, _, worker, path) = isolated_worker(&dir);
            set_up_copy(&core, &worker);
            clean_up_with(&core, command);
            core.edit(&worker, |t| t.archived = true);
            core.clean_worktrees(unix_now(), false);
            assert_eq!(!Path::new(&path).exists(), gone, "{command}");
            let notes = core.take_cleanup_notes();
            assert!(matches!(&notes[..], [CleanupNote::Kept] if !gone) || matches!(&notes[..], [CleanupNote::Failed(why, _)] if gone && why.starts_with("timed out")), "{command}: {notes:?}");
        }
        let dir = TestDir::new();
        let (core, _, [winner, loser], [_, other]) = two_attempts(&dir);
        set_up_copy(&core, &loser);
        clean_up_with(&core, "echo new > new.txt");
        assert_eq!(core.keep(&winner).unwrap().1.as_deref(), Some(copies::CHANGED));
        assert_eq!(std::fs::read_to_string(Path::new(&other).join("work")).unwrap(), "loser");
    }

    fn merged_copy(dir: &TestDir) -> (Arc<Core>, String, String, String) {
        let (core, lead, id, path) = isolated_worker(dir);
        core.edit(&id, |t| (t.parent, t.last_active) = (None, unix_now()));
        std::fs::write(Path::new(&path).join("work.txt"), "work").unwrap();
        git_in(Path::new(&path), &["add", "."]);
        git_in(Path::new(&path), &["commit", "-qm", "work"]);
        let head = crate::git::head_commit(&path).unwrap();
        core.merges.lock().unwrap().insert(path.clone(), copies::Merge { head, asked: unix_now(), ended: Some(100) });
        (core, lead, id, path)
    }

    #[test]
    fn a_merged_copy_is_offered_removed_and_brought_back_with_its_commit() {
        let dir = TestDir::new();
        let (core, _, id, path) = merged_copy(&dir);
        let head = crate::git::head_commit(&path).unwrap();
        core.clean_worktrees(unix_now(), false);
        assert!(Path::new(&path).exists(), "the automatic cleaner leaves an unsettled thread's copy");
        let found = core.finished_copies(&[]);
        assert_eq!(found.iter().map(|c| (c.path.as_str(), c.thread.as_str(), c.merged_at)).collect::<Vec<_>>(), [(path.as_str(), id.as_str(), Some(100))]);
        assert_eq!(core.remove_finished(&found, &[]), std::slice::from_ref(&path));
        assert!(!Path::new(&path).exists());
        assert_eq!(core.take_cleanup_notes(), [copies::CleanupNote::Removed { copies: 1, bytes: 0, in_use: 0 }]);
        assert!(core.finished_copies(&[]).is_empty());
        assert_eq!(core.store.load().reclaimed_worktrees.get(&path), Some(&head));
        git_in(&dir.0.join("repo"), &["gc", "-q", "--prune=now"]);
        core.restore_thread_worktree(&id).unwrap();
        assert_eq!(crate::git::head_commit(&path), Some(head));
        assert_eq!(std::fs::read_to_string(Path::new(&path).join("work.txt")).unwrap(), "work");
    }

    #[test]
    fn a_copy_with_work_of_its_own_or_in_use_is_neither_offered_nor_removed() {
        type Spoil = fn(&Arc<Core>, &str, &str, &str);
        let spoils: &[(&str, Spoil)] = &[
            ("a new file", |_, _, _, path| std::fs::write(Path::new(path).join("new.txt"), "").unwrap()),
            ("an edit", |_, _, _, path| std::fs::write(Path::new(path).join("work.txt"), "edited").unwrap()),
            ("a commit after the merge", |_, _, _, path| git_in(Path::new(path), &["commit", "-q", "--allow-empty", "-m", "later"])),
            ("another branch", |_, _, _, path| git_in(Path::new(path), &["switch", "-qc", "side"])),
            ("a merge under way", |_, _, _, path| {
                let dir = crate::git::worktree_git_dir(Path::new(path).ancestors().nth(3).unwrap().to_str().unwrap(), path).unwrap();
                std::fs::write(dir.join("MERGE_HEAD"), "").unwrap();
            }),
            ("a running agent", |core, _, id, _| core.edit(id, |t| t.status = Status::Running)),
            ("a busy lead", |core, lead, id, _| {
                core.edit(id, |t| t.parent = Some(lead.to_string()));
                core.edit(lead, |t| t.status = Status::WaitingApproval);
            }),
            ("a queued message", |core, _, id, _| core.edit(id, |t| t.queue.push("next".into()))),
            ("a later resume", |core, _, id, _| core.edit(id, |t| t.resume_at = Some(i64::MAX))),
            ("an unpushed fix", |core, _, id, _| core.edit(id, |t| t.harness.pull.made = Some(Default::default()))),
            ("an unread fix", |core, _, _, path| core.update(|st| { st.unread_fixes.insert(path.to_string()); })),
            ("a pin", |core, _, id, _| core.edit(id, |t| t.pinned = true)),
            ("an undecided pair", |core, _, id, _| core.edit(id, |t| t.pair = Some("pair".into()))),
            ("running checks", |core, _, id, _| { core.checking.lock().unwrap().insert(id.to_string(), super::checks::Live { run: 0, item: String::new(), doing: String::new(), cancelled: false }); }),
            ("a schedule", |core, _, id, _| core.update(|st| {
                let task = json!({"id": "s", "name": "s", "project": st.projects[0].id, "prompt": "go", "enabled": true, "cadence": Cadence::Hours(1), "provider": "codex", "model": "default", "target": id});
                st.schedules.push(serde_json::from_value(task).unwrap());
            })),
        ];
        for (what, spoil) in spoils {
            let dir = TestDir::new();
            let (core, lead, id, path) = merged_copy(&dir);
            let offered = core.finished_copies(&[]);
            assert_eq!(offered.len(), 1, "{what}");
            spoil(&core, &lead, &id, &path);
            assert!(core.finished_copies(&[]).is_empty(), "{what}");
            assert!(core.remove_finished(&offered, &[]).is_empty(), "{what}");
            assert!(Path::new(&path).is_dir(), "{what}");
            assert_eq!(core.take_cleanup_notes(), [copies::CleanupNote::Removed { copies: 0, bytes: 0, in_use: 1 }], "{what}");
        }
        let dir = TestDir::new();
        let (core, _, _, path) = merged_copy(&dir);
        let offered = core.finished_copies(&[]);
        let open = [Path::new(&path).join("src")];
        assert!(core.finished_copies(&open).is_empty() && core.remove_finished(&offered, &open).is_empty(), "a file open in Leo");
        core.terminals.attach(&eframe::egui::Context::default());
        let shell = core.terminals.open(&path).unwrap();
        assert!(core.remove_finished(&offered, &[]).is_empty() && Path::new(&path).is_dir(), "a terminal");
        assert!(core.terminals.close(shell));
        core.merges.lock().unwrap().clear();
        assert!(core.finished_copies(&[]).is_empty(), "nobody said it was merged");
    }

    #[test]
    fn a_copy_that_once_held_a_fix_or_is_walled_never_runs_the_clean_up_command() {
        for walled in [false, true] {
            let dir = TestDir::new();
            let (core, _, worker, path) = isolated_worker(&dir);
            let log = dir.0.join("ran");
            clean_up_with(&core, &format!("echo x >> '{}'", log.display()));
            set_up_copy(&core, &worker);
            core.edit(&worker, |t| {
                t.walled = walled;
                t.harness.pull.fixing = (!walled).then(|| Fixing { turn: 2, ..Default::default() });
            });
            set_up_copy(&core, &worker);
            core.edit(&worker, |t| (t.walled, t.harness.pull.fixing) = (false, None));
            set_up_copy(&core, &worker);
            for _ in 0..2 {
                core.edit(&worker, |t| t.archived = true);
                core.clean_worktrees(unix_now(), false);
                assert!(!Path::new(&path).exists() && !log.exists(), "walled: {walled}");
                core.restore_thread_worktree(&worker).unwrap();
                core.edit(&worker, |t| t.archived = false);
                set_up_copy(&core, &worker);
            }
        }
    }

    #[test]
    fn keeping_leaves_a_folder_another_thread_still_uses() {
        let dir = TestDir::new();
        let (core, _, [winner, loser], [_, other]) = two_attempts(&dir);
        core.edit(&loser, |t| t.status = Status::Running);
        assert_eq!(core.shelve_worktree(&loser, vec![]), Err("its agent is still running".into()));
        core.edit(&loser, |t| t.status = Status::Idle);
        core.side_thread(&loser, "why?").unwrap();
        assert_eq!(core.keep(&winner), Ok((crate::git::Brought::Files(1), Some("another thread is using it".into()))));
        assert_eq!(std::fs::read_to_string(Path::new(&other).join("work")).unwrap(), "loser");
    }

    #[test]
    fn a_new_attempt_gets_its_worktree_when_launched() {
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q"]);
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let core = dir.core();
        let stub = dir.file("claude-stub", b"#!/bin/sh\nexit 1\n");
        std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        core.update(|st| st.settings.claude.path = stub.clone());
        let project = core.open_project(repo.to_str().unwrap());
        let [first, _] = core.new_pair(&project, [(Provider::Claude, "default", "high"), (Provider::Claude, "default", "low")]);
        core.send(&first, "go");
        assert!(core.wait_until(Duration::from_secs(20), |st| st.thread(&first).is_some_and(|t| t.cwd.is_some())));
        core.cancel(&first);
    }

    #[test]
    fn cleanup_preserves_dirty_and_ahead_worktrees() {
        let dir = TestDir::new();
        let (core, _, worker, path) = isolated_worker(&dir);
        let folder = Path::new(&path);
        core.edit(&worker, |t| t.archived = true);
        std::fs::write(folder.join("work"), "save me").unwrap();
        core.clean_worktrees(unix_now(), false);
        assert_eq!(std::fs::read_to_string(folder.join("work")).unwrap(), "save me");
        git_in(folder, &["add", "work"]);
        git_in(folder, &["commit", "-qm", "unmerged"]);
        core.clean_worktrees(unix_now(), false);
        assert!(folder.is_dir());
        assert!(!core.lock().reclaimed_worktrees.contains_key(&path));
    }

    #[test]
    fn a_worktree_that_was_kept_is_checked_again_after_an_hour_or_a_change() {
        for later in [false, true] {
            let dir = TestDir::new();
            let (core, _, worker, path) = isolated_worker(&dir);
            let (now, work) = (unix_now(), Path::new(&path).join("work"));
            core.edit(&worker, |t| t.archived = true);
            std::fs::write(&work, "save me").unwrap();
            core.clean_worktrees(now, false);
            std::fs::remove_file(&work).unwrap();
            core.clean_worktrees(now + WORKTREE_RETRY - 1, false);
            core.clean_worktrees(now + WORKTREE_RETRY - 1, true);
            assert!(Path::new(&path).is_dir(), "a refusal is remembered");
            if !later {
                core.edit(&worker, |t| t.last_active += 1);
            }
            core.clean_worktrees(now + if later { WORKTREE_RETRY } else { 60 }, false);
            assert!(!Path::new(&path).exists(), "later: {later}");
        }
    }

    #[test]
    fn startup_retries_clean_orphans_and_preserves_dirty_ones() {
        let dir = TestDir::new();
        let (core, _, _, referenced) = isolated_worker(&dir);
        let repo = dir.0.join("repo");
        let (orphan, _) = crate::git::add_worktree(repo.to_str().unwrap(), "orphan", "leo/").unwrap();
        let (dirty, _) = crate::git::add_worktree(repo.to_str().unwrap(), "dirty", "leo/").unwrap();
        std::fs::write(Path::new(&dirty).join("work"), "keep").unwrap();
        git_in(&repo, &["worktree", "lock", &orphan]);
        let started = SystemTime::now() + Duration::from_secs(1);
        core.reconcile_storage(started);
        assert!(Path::new(&orphan).exists());
        git_in(&repo, &["worktree", "unlock", &orphan]);
        core.reconcile_storage(started);
        assert!(!Path::new(&orphan).exists());
        assert!(Path::new(&dirty).exists());
        assert!(Path::new(&referenced).exists());
    }

    #[test]
    fn deleting_threads_removes_modern_and_legacy_undo_refs() {
        let dir = TestDir::new();
        let (core, lead, worker, path) = isolated_worker(&dir);
        let repo = dir.0.join("repo");
        let legacy = format!("refs/leo/undo/{lead}");
        let modern = format!("refs/leo/undo/{worker}/1");
        let other = format!("refs/leo/undo/{worker}-other/1");
        for reference in [&legacy, &modern, &other] {
            git_in(&repo, &["update-ref", reference, "HEAD"]);
        }
        core.delete(&lead).unwrap();
        assert!(gone(&path));
        let refs = Command::new("git").args(["for-each-ref", "--format=%(refname)", "refs/leo/undo"])
            .current_dir(repo).output().unwrap();
        assert_eq!(String::from_utf8(refs.stdout).unwrap().trim(), other);
    }

    #[test]
    fn idle_build_cleanup_respects_setting_age_ignore_and_tracked_files() {
        let dir = TestDir::new();
        let (core, _, worker, path) = isolated_worker(&dir);
        let folder = Path::new(&path);
        for name in ["target", "node_modules"] {
            std::fs::create_dir(folder.join(name)).unwrap();
            std::fs::write(folder.join(name).join("file"), "contents").unwrap();
        }
        let repo = dir.0.join("repo");
        let exclude = repo.join(".git/info/exclude");
        std::fs::write(&exclude, ".leo/\n/target/\n").unwrap();
        let now = unix_now();
        core.edit(&worker, |t| t.last_active = now - STORAGE_IDLE + 1);
        core.clean_worktrees(now, false);
        assert!(folder.join("target/file").exists());
        core.edit(&worker, |t| t.last_active -= 1);
        core.update(|st| st.settings.auto_clear_build_files = false);
        core.clean_worktrees(now, false);
        assert!(folder.join("target/file").exists());
        core.update(|st| st.settings.auto_clear_build_files = true);
        core.clean_worktrees(now, false);
        assert!(!folder.join("target").exists());
        assert!(folder.join("node_modules/file").exists());

        git_in(folder, &["add", "node_modules/file"]);
        std::fs::write(&exclude, ".leo/\n/node_modules/\n").unwrap();
        core.clean_worktrees(now, true);
        assert!(folder.join("node_modules/file").exists());
        assert!(core.storage_usage().1.iter().any(|(p, size)| p == &path && size.is_some_and(|bytes| bytes > 0)));
    }

    fn gone(path: &str) -> bool {
        (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            !std::path::Path::new(path).exists()
        })
    }

    #[test]
    fn dirty_or_ahead_worktree_survives_delete_until_forced() {
        let dir = TestDir::new();
        let (core, lead, worker, path) = isolated_worker(&dir);
        for id in [&lead, &worker] {
            core.edit(id, |t| t.status = Status::Running);
        }
        std::fs::write(std::path::Path::new(&path).join("w.txt"), "x").unwrap();
        let err = core.delete(&lead).unwrap_err();
        assert_eq!(err, "1 uncommitted changes / 0 unmerged commits in leo/fox-1");
        assert!(core.lock().thread(&worker).unwrap().busy() && std::path::Path::new(&path).exists());
        git_in(std::path::Path::new(&path), &["add", "-A"]);
        git_in(std::path::Path::new(&path), &["commit", "-q", "-m", "work"]);
        assert_eq!(core.delete(&lead).unwrap_err(), "0 uncommitted changes / 1 unmerged commits in leo/fox-1");
        let project = core.lock().thread(&lead).unwrap().project.clone();
        assert!(core.remove_project(&project).is_err());
        {
            let st = core.lock();
            assert!(st.project(&project).is_some() && st.thread(&lead).unwrap().busy() && st.thread(&worker).unwrap().busy());
        }
        core.delete_anyway(&lead);
        assert!(core.lock().threads.is_empty());
        assert!(gone(&path));
    }

    #[test]
    fn clean_worktree_is_removed_with_its_thread_and_project() {
        let dir = TestDir::new();
        let (core, lead, _, path) = isolated_worker(&dir);
        core.delete(&lead).unwrap();
        assert!(core.lock().threads.is_empty() && gone(&path));
        let dir = TestDir::new();
        let (core, lead, _, path) = isolated_worker(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        core.remove_project(&project).unwrap();
        assert!(core.lock().projects.is_empty() && gone(&path));
    }

    #[test]
    fn worktree_removal_failure_is_logged() {
        let dir = TestDir::new();
        let (core, lead, _, path) = isolated_worker(&dir);
        git_in(&dir.0.join("repo"), &["worktree", "lock", &path]);
        core.delete_anyway(&lead);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            core.store.flush();
            let logs = core.store.read_logs(2);
            if logs.contains("worktree_remove") {
                assert!(logs.contains(&path));
                break;
            }
            assert!(Instant::now() < deadline, "worktree removal error was not logged");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(std::path::Path::new(&path).exists());
    }

    #[test]
    fn a_worktree_git_cannot_read_counts_as_unlanded() {
        let dir = TestDir::new();
        let (core, lead, worker, _) = isolated_worker(&dir);
        let plain = dir.0.join("not-a-worktree");
        std::fs::create_dir_all(&plain).unwrap();
        core.edit(&worker, |t| t.cwd = Some(plain.to_str().unwrap().into()));
        let err = core.delete(&lead).unwrap_err();
        assert!(err.starts_with("could not check leo/not-a-worktree"), "{err}");
        assert!(core.lock().thread(&worker).is_some());
    }

    fn tiered_worker(core: &Arc<Core>, lead: &str, provider: Provider) -> String {
        let project = core.lock().thread(lead).unwrap().project.clone();
        let worker = core.new_thread(&project, provider, "default", Some(lead));
        core.edit(&worker, |t| {
            t.tier = Some("small".into());
            t.items.push(Item::new(Kind::User, "Write the tests"));
            t.turn = 1;
            t.status = Status::Running;
        });
        worker
    }

    #[test]
    fn claude_worker_out_of_quota_moves_to_codex_once() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        core.update(|st| st.settings.task_routing = true);
        core.update(|st| st.codex_models = vec![("luna-9".into(), "Luna".into())]);
        let worker = tiered_worker(&core, &lead, Provider::Claude);
        assert!(core.finish_turn(&worker, 1, TurnEnd::Completed(None)).is_none());
        let shot = dir.file("worker.png", b"image");
        core.update(|st| begin_turn_with(st.thread_mut(&worker).unwrap(), "Write more tests".into(), vec![shot.clone()]));
        core.begin_steer(&worker, "use the cache").unwrap().unwrap();
        let start = core.finish_turn(&worker, 2, TurnEnd::Failed("You've hit your limit · resets 3pm".into()));
        let (provider, turn, text, images) = start.expect("the task is sent again");
        assert_eq!((provider, turn, images), (Provider::Codex, 3, vec![shot]));
        assert!(text.contains("with Claude") && text.ends_with("\n\nWrite more tests\n\nuse the cache"), "{text}");
        {
            let st = core.lock();
            let t = st.thread(&worker).unwrap();
            assert_eq!((t.provider, t.model.as_str(), t.effort.as_deref(), t.status), (Provider::Codex, "luna-9", Some("high"), Status::Running));
            assert_eq!(t.routed_note.as_deref(), Some("Claude hit its usage limit; moved to Codex"));
            assert!(t.items.iter().any(|i| i.text.contains("moved to Codex")));
        }
        let again = core.finish_turn(&worker, 3, TurnEnd::Failed("You've hit your usage limit.".into()));
        assert!(again.is_none(), "no ping-pong");
        assert_eq!(core.lock().thread(&worker).unwrap().status, Status::Failed);
    }

    #[test]
    fn worker_limits_keep_the_selected_provider_by_default() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        for provider in [Provider::Claude, Provider::Codex] {
            let worker = tiered_worker(&core, &lead, provider);
            assert!(core.finish_turn(&worker, 1, TurnEnd::Failed("Usage limit reached".into())).is_none());
            assert_eq!(core.lock().thread(&worker).unwrap().provider, provider);
        }
    }

    #[test]
    fn a_fix_can_move_to_antigravity() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        core.update(|st| {
            st.settings.auto_switch = true;
            st.settings.agy.enabled = true;
            st.settings.provider_order = vec![Provider::Claude, Provider::Agy, Provider::Codex];
            let t = st.thread_mut(&lead).unwrap();
            t.provider = Provider::Claude;
            t.harness.pull.fixing = Some(crate::state::Fixing { turn: 1, from: None, ..Default::default() });
            begin_turn(t, "fix it".into());
        });
        assert_eq!(core.finish_turn(&lead, 1, TurnEnd::Failed("Usage limit reached".into())).unwrap().0, Provider::Agy);
    }

    #[test]
    fn auto_switch_walks_all_three_providers_in_order_without_ping_pong() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        core.update(|st| {
            st.settings.auto_switch = true;
            st.settings.agy.enabled = true;
            st.settings.provider_order = vec![Provider::Claude, Provider::Agy, Provider::Codex];
            let t = st.thread_mut(&lead).unwrap();
            t.provider = Provider::Claude;
            t.model = "claude-opus-5-5".into();
            t.options = Picks::from([(crate::options::SPEED.into(), crate::options::FAST.into())]);
            t.harness.routed = Some("claude-opus-5-5".into());
            begin_turn(t, "ship it".into());
        });
        assert_eq!(core.finish_turn(&lead, 1, TurnEnd::Failed("Usage limit reached".into())).unwrap().0, Provider::Agy);
        assert!(core.lock().thread(&lead).unwrap().options.is_empty(), "Fast was chosen for Claude only");
        assert_eq!(core.lock().thread(&lead).unwrap().harness.routed, None);
        assert_eq!(core.lock().thread(&lead).unwrap().provider, Provider::Agy);
        assert_eq!(core.finish_turn(&lead, 2, TurnEnd::Failed("Usage limit reached".into())).unwrap().0, Provider::Codex);
        assert_eq!(core.lock().thread(&lead).unwrap().provider, Provider::Codex);
        assert!(core.finish_turn(&lead, 3, TurnEnd::Failed("Usage limit reached".into())).is_none());
        assert_eq!(core.lock().thread(&lead).unwrap().status, Status::Failed);
    }

    #[test]
    fn quota_reroute_needs_the_other_provider_and_runs_once_either_way() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        core.update(|st| st.settings.task_routing = true);
        core.update(|st| st.settings.codex.enabled = false);
        let worker = tiered_worker(&core, &lead, Provider::Claude);
        assert!(core.finish_turn(&worker, 1, TurnEnd::Failed("Usage limit reached: x".into())).is_none());
        assert_eq!(core.lock().thread(&worker).unwrap().status, Status::Failed);
        core.update(|st| st.settings.codex.enabled = true);
        let worker = tiered_worker(&core, &lead, Provider::Codex);
        assert!(core.finish_turn(&worker, 1, TurnEnd::Failed("You've hit your usage limit.".into())).is_some());
        assert_eq!(core.lock().thread(&worker).unwrap().routed_note.as_deref(), Some("Codex hit its usage limit; moved to Claude"));
        core.edit(&worker, |t| t.turn = 2);
        assert!(core.finish_turn(&worker, 2, TurnEnd::Failed("Usage limit reached: x".into())).is_none());
    }

    #[test]
    fn codex_tier_table_mirrors_the_delegation_routes() {
        let live = ["live-small".to_string(), "default".to_string(), "default".to_string()];
        let listed = vec![("x-sol".to_string(), "Sol".to_string()), ("x-astra".to_string(), "Astra".to_string())];
        assert_eq!(codex_for_tier("small", &live, &listed), ("live-small".to_string(), "high"));
        assert_eq!(codex_for_tier("medium", &live, &listed), ("x-sol".to_string(), "medium"));
        assert_eq!(codex_for_tier("large", &live, &listed), ("x-astra".to_string(), "high"));
        assert_eq!(codex_for_tier("odd", &live, &[]), ("default".to_string(), "medium"));
        assert_eq!(codex_for_tier("small", &["default".into(), "default".into(), "default".into()], &[]), ("default".to_string(), "low"));
    }

    #[test]
    fn stale_turn_completion_and_delta_are_ignored() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.turn = 2;
            t.status = Status::Running;
        });
        assert!(!core.edit_turn(&id, 1, |t| t.items.push(Item::new(Kind::Assistant, "late delta"))));
        core.end_turn(&id, 1, TurnEnd::Completed(Some("late result".into())));
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.status, Status::Running);
        assert!(t.items.is_empty() && t.final_text.is_none());
        assert_eq!(t.last_active, 0);
    }

    #[test]
    fn queue_drains_in_order_and_survives_stop() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            begin_turn(t, "initial".into());
        });
        core.send(&id, "first");
        core.send(&id, "remove me");
        core.send(&id, "second");
        assert_eq!(core.unqueue(&id, 0, "remove me", &[]), None, "index 0 holds another message");
        core.unqueue(&id, 1, "remove me", &[]);
        core.unqueue(&id, 5, "second", &[]);
        assert_eq!(core.finish_turn(&id, 1, TurnEnd::Completed(None)), Some((Provider::Codex, 2, "first".into(), vec![])));
        assert_eq!(core.finish_turn(&id, 2, TurnEnd::Completed(None)), Some((Provider::Codex, 3, "second".into(), vec![])));
        core.edit(&id, |t| t.status = Status::Stopping);
        core.send(&id, "kept");
        core.end_turn(&id, 3, TurnEnd::SendFailed("start request timed out".into()));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Stopping);
        assert_eq!(core.finish_turn(&id, 3, TurnEnd::Completed(None)), None);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.status, Status::Idle);
        assert_eq!(t.queue, ["kept"]);
        assert_eq!(t.turn, 3);
        assert!(t.last_active > 0);
        assert_eq!(t.items.last().unwrap().text, "Stopped");
    }

    #[test]
    fn cancel_targets_the_turn_promoted_during_handoff() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            begin_turn(t, "first".into());
            t.queue.extend(["second".into(), "third".into()]);
        });
        assert_eq!(core.finish_turn(&id, 1, TurnEnd::Completed(None)), Some((Provider::Codex, 2, "second".into(), vec![])));
        core.cancel(&id);
        core.end_turn(&id, 1, TurnEnd::Completed(None));
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.status, Status::Cancelled);
        assert_eq!(t.turn, 2);
        assert_eq!(t.queue, ["third"]);
    }

    #[test]
    fn finishing_a_thread_drops_unfinished_preparing_rows_only() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let mut stale = Item::new(Kind::Tool, "Preparing Edit…");
        stale.done = false;
        let mut running = Item::new(Kind::Tool, "Edit a.rs");
        running.done = false;
        let mut done = Item::new(Kind::Tool, "Preparing Bash…");
        done.done = true;
        let mut t = core.lock().thread(&id).unwrap().clone();
        t.items = vec![stale, running, done];
        finish_thread(&mut t);
        assert_eq!(t.items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["Edit a.rs", "Preparing Bash…"]);
        assert!(t.items.iter().all(|i| i.done));
    }

    #[test]
    fn stderr_excerpt_strips_ansi_skips_notes_and_prefers_the_error_line() {
        let panic = "thread 'main' panicked at src/x.rs:1:1:\nboom\nnote: run with `RUST_BACKTRACE=1`\nnote: more\n";
        assert_eq!(stderr_excerpt(panic).unwrap(), "thread 'main' panicked at src/x.rs:1:1: boom");
        assert_eq!(stderr_excerpt("\x1b[31mError: bad\x1b[0m\ndetail\nlater\nlast line\n").unwrap(), "Error: bad detail");
        assert_eq!(stderr_excerpt("warn\nFatal: x\nlate error\nlast\n").unwrap(), "late error last");
        assert_eq!(stderr_excerpt("first\nlast\n\n").unwrap(), "last");
        assert_eq!(stderr_excerpt("note: only\n").unwrap(), "note: only");
        assert_eq!(stderr_excerpt(" \n"), None);
        assert_eq!(stderr_excerpt(&format!("error {}", "x".repeat(600))).unwrap().chars().count(), 512);
    }

    /// A busy thread saved as `edit` leaves it, reopened the way a restart does.
    fn reopened(edit: impl FnOnce(&mut Thread)) -> Thread {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            begin_turn(t, "first".into());
            t.session = Some("s".into());
            edit(t);
        });
        core.checkpoint(&id);
        core.update(|st| core.store.save_meta(st));
        core.store.flush();
        drop(core);
        let core = Core::new(Store::open(dir.0.clone()), || {});
        core.lock().thread(&id).unwrap().clone()
    }

    #[test]
    fn leo_closing_mid_turn_resumes_a_lead_once_unless_stopped_or_asking() {
        let t = reopened(|t| t.items.push(Item::new(Kind::Assistant, "looking")));
        assert_eq!((t.status, t.resume_text.as_deref()), (Status::Failed, Some(CUT_OFF)));
        assert!(t.resume_at.is_some_and(|at| at <= unix_now()));
        assert_eq!(t.items.last().unwrap().text, "Leo closed during this turn. It continues by itself");
        let stopped = reopened(|t| t.status = Status::Stopping);
        assert!(stopped.resume_at.is_none());
        assert_eq!(stopped.items.last().unwrap().text, "Leo closed during this turn. Send again to continue");
        assert!(reopened(|t| t.items.push(Item::new(Kind::User, CUT_OFF))).resume_at.is_none());
        assert!(reopened(|t| t.session = None).resume_at.is_none());
        assert!(reopened(|t| t.parent = Some("p".into())).resume_at.is_none());
    }

    #[test]
    fn a_message_the_agent_never_answered_is_sent_again_once_after_a_restart() {
        let text = |t: Thread| t.resume_text;
        assert_eq!(text(reopened(|_| {})).as_deref(), Some("first"));
        assert_eq!(text(reopened(|t| t.items.push(Item::new(Kind::Notice, "Was due 09:00")))).as_deref(), Some("first"));
        assert_eq!(text(reopened(|t| t.items.push(Item::new(Kind::Tool, "ls")))).as_deref(), Some(CUT_OFF));
        assert_eq!(text(reopened(|t| t.items.insert(0, Item::new(Kind::Notice, RESUMING)))).as_deref(), Some(CUT_OFF));
        let late = |t: &mut Thread| drop(record_steer(t, "and the docs"));
        assert_eq!(text(reopened(late)).as_deref(), Some("first\n\nand the docs"));
        let working = |t: &mut Thread| {
            t.items.push(Item::new(Kind::Tool, "sleep 60"));
            late(t);
        };
        assert_eq!(text(reopened(working)), Some(format!("{CUT_OFF}\n\nand the docs")));
        assert_eq!(unfinished_request(&reopened(working)).unwrap().0, "first\n\nand the docs");
        let read = reopened(|t| {
            working(t);
            t.items.push(Item::new(Kind::Assistant, "Docs next"));
        });
        assert_eq!((unfinished_request(&read).unwrap().0.as_str(), text(read).as_deref()), ("first", Some(CUT_OFF)));
    }

    #[test]
    fn an_agent_that_dies_because_leo_is_closing_is_not_a_provider_failure() {
        for (closing, status) in [(true, Status::Running), (false, Status::Failed)] {
            let dir = TestDir::new();
            let (core, id) = thread(&dir);
            core.edit(&id, |t| {
                begin_turn(t, "first".into());
            });
            if closing {
                core.shutdown();
            }
            core.end_turn(&id, 1, TurnEnd::Failed("API Error: 401 signed out".into()));
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!(t.status, status);
            assert_eq!(t.items.iter().any(|i| i.kind == Kind::Notice), !closing);
        }
    }

    #[test]
    fn restart_never_resumes_a_lead_waiting_for_user_input() {
        let waiting = reopened(|t| {
            t.status = Status::WaitingApproval;
            t.resume_at = Some(unix_now());
            t.resume_text = Some("previous retry".into());
        });
        assert_eq!(waiting.status, Status::Failed);
        assert!(waiting.resume_at.is_none() && waiting.resume_text.is_none());
        let approval = Kind::Approval { request: "1".into(), answer: None };
        let mut question = Item::new(approval.clone(), crate::state::QUESTION);
        question.detail = serde_json::to_string(&[Question {
            id: "q1".into(),
            question: "Continue?".into(),
            options: vec![("Yes".into(), String::new())],
            multi: false,
        }]).unwrap();
        for card in [Item::new(approval, "Run a command"), question] {
            let waiting = reopened(|t| {
                t.items.push(card);
            });
            assert!(waiting.resume_at.is_none());
            assert!(waiting.items.iter().any(|item| matches!(item.kind, Kind::Approval { answer: Some(false), .. })));
        }
    }

    #[test]
    fn restart_recovers_promotion_saved_only_to_the_transcript() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            begin_turn(t, "first".into());
            t.queue.extend(["repeat".into(), "repeat".into()]);
        });
        core.checkpoint(&id);
        core.store.flush();
        let old_meta = core.store.load();
        assert!(core.finish_turn(&id, 1, TurnEnd::Completed(None)).is_some());
        drop(core);

        let store = Store::open(dir.0.clone());
        store.save_meta(&old_meta);
        store.flush();
        let core = Core::new(store, || {});
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.status, Status::Failed);
        assert_eq!(t.turn, 2);
        assert_eq!(t.queue, ["repeat"]);
        assert_eq!(t.items.iter().filter(|i| i.kind == Kind::User && i.text == "repeat").count(), 1);
    }

    #[test]
    fn pending_codex_approval_from_a_closed_server_expires() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let mut approval = Item::new(Kind::Approval { request: "0".into(), answer: None }, "Edit files");
        approval.approval_generation = Some(1);
        let item_id = approval.id.clone();
        core.edit(&id, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(approval);
        });
        core.answer_approval(&id, &item_id, true, None);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(matches!(t.items[0].kind, Kind::Approval { answer: Some(false), .. }));
        assert_eq!(t.items[1].text, "Approval expired");
    }

    #[test]
    fn an_approval_claude_never_received_expires() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let approval = Item::new(Kind::Approval { request: "ask".into(), answer: None }, "Run command");
        let item_id = approval.id.clone();
        core.edit(&id, |t| {
            (t.provider, t.turn, t.status) = (Provider::Claude, 1, Status::WaitingApproval);
            t.items.push(approval);
        });
        assert!(!core.answer_approval(&id, &item_id, true, None));
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(matches!(t.items[0].kind, Kind::Approval { answer: Some(false), .. }));
        assert_eq!(t.items[1].text, "Approval expired");
    }

    #[test]
    fn pressure_warns_once_per_running_turn_at_85_percent() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            start_turn(t, "first".into());
            t.context_window = 1000;
            t.context_tokens = 849;
        });
        assert_eq!(core.take_context_warning(&id, 1), None);
        core.edit(&id, |t| t.context_tokens = 850);
        assert_eq!(core.take_context_warning(&id, 1), Some((Provider::Codex, 85)));
        assert_eq!(core.take_context_warning(&id, 1), None);
        core.edit(&id, |t| { start_turn(t, "next".into()); });
        core.update(|st| st.settings.agent_context = false);
        assert_eq!(core.take_context_warning(&id, 2), None);
        core.update(|st| st.settings.agent_context = true);
        core.edit(&id, |t| t.context.rebuilding = 1);
        assert_eq!(core.take_context_warning(&id, 2), None);
        core.edit(&id, |t| t.context.rebuilding = 0);
        assert_eq!(core.take_context_warning(&id, 1), None);
        core.edit(&id, |t| (t.provider, t.harness.pull.fixing) = (Provider::Agy, Some(Default::default())));
        assert_eq!(core.take_context_warning(&id, 2), None, "Antigravity has no leo tools while it fixes a pull request");
        core.edit(&id, |t| (t.provider, t.harness.pull.fixing) = (Provider::Codex, None));
        assert_eq!(core.take_context_warning(&id, 2), Some((Provider::Codex, 85)));
    }

    #[test]
    fn rebuild_starts_a_fresh_turn_with_summaries_and_preserves_archives_and_queue() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        for provider in [Provider::Claude, Provider::Codex] {
            core.edit(&id, |t| {
                t.provider = provider;
                t.status = Status::Running;
                t.session = Some("old".into());
                t.context_window = 100;
                t.context_tokens = 95;
                t.items = vec![Item::new(Kind::User, "task"), Item::new(Kind::Assistant, "old".repeat(500)),
                    Item::new(Kind::Tool, "original"), Item::new(Kind::Assistant, "recent")];
                t.context.collapses = vec![Collapse { from: 2, to: 2, summary: "answer".into() }];
                t.context.rebuilding = 1;
                t.queue = vec!["follow-up".into()];
            });
            let turn = core.lock().thread(&id).unwrap().turn;
            core.stop_for_rebuild(&id);
            let (p, next, prompt, _) = core.finish_turn(&id, turn, TurnEnd::Stopped(None)).unwrap();
            assert_eq!((p, next), (provider, turn + 1));
            assert!(prompt.starts_with("[user] task\n") && prompt.contains("[collapsed 2..2] answer"));
            assert!(prompt.contains("[assistant] recent") && prompt.contains("omitted"));
            assert!(!prompt.contains("original") && !prompt.contains("oldold"));
            assert!(prompt.ends_with("Continue the task from where you left off."));
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert!(t.handoff.as_ref().unwrap().chars().count() <= 160);
            assert_eq!((t.session.as_ref(), t.context_tokens), (None, 0));
            assert_eq!(t.queue, ["follow-up"]);
            assert_eq!(t.items[2].text, "original");
            assert_eq!(t.items.len(), 5);
            assert_eq!(t.items[4].kind, Kind::Notice);
            assert_eq!(t.items[4].text, "Context rebuilt by the agent: 1 events collapsed");
        }
    }

    #[test]
    fn queued_manual_compaction_runs_only_when_requested() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.session = Some("existing".into());
            t.context_tokens = 260_000;
            t.last_active = unix_now() - 7200;
        });
        let first = core.prepare_send(&id, "continue", vec![]).unwrap();
        assert_eq!(first.2, "continue");
        assert!(core.compacting.lock().unwrap().is_empty());
        assert!(core.prepare_send(&id, "/compact", vec![]).is_none());
        let next = core.finish_turn(&id, first.1, TurnEnd::Completed(None)).unwrap();
        assert_eq!(core.compacting.lock().unwrap().get(&id), Some(&next.1));
        assert!(core.finish_turn(&id, next.1, TurnEnd::Completed(None)).is_none());
        assert!(core.compacting.lock().unwrap().is_empty());
    }

    #[test]
    fn failed_compaction_still_sends_the_queued_message() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            start_turn(t, "/compact".into());
            t.queue.push("hello".into());
        });
        core.compacting.lock().unwrap().insert(id.clone(), 1);
        assert_eq!(core.finish_turn(&id, 1, TurnEnd::SendFailed("no server".into())), Some((Provider::Codex, 2, "hello".into(), vec![])));
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.status, Status::Running);
        assert!(t.items.iter().any(|i| i.text == "Compaction failed: no server"));
        assert_eq!(t.items.last().unwrap().text, "hello");
    }

    #[test]
    fn images_ride_the_turn_persist_on_the_item_and_survive_the_queue() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let shot = dir.file("a.png", b"png");
        let start = core.update(|st| begin_turn_with(st.thread_mut(&id).unwrap(), "look".into(), vec![shot.clone()]));
        assert_eq!(start.3, std::slice::from_ref(&shot));
        let item = core.lock().thread(&id).unwrap().items.last().unwrap().clone();
        assert_eq!((item.text.as_str(), item.attachments.clone()), ("look", vec![shot.clone()]));
        let back: Item = serde_json::from_str(&serde_json::to_string(&item).unwrap()).unwrap();
        assert_eq!(back.attachments, std::slice::from_ref(&shot));
        // Sent while busy: queued with its image, then promoted with it.
        core.send_with(&id, "and this", vec![shot.clone().into()]);
        core.send(&id, "plain");
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.queue.clone(), t.queue_images.clone()), (vec!["and this".to_string(), "plain".into()], vec![vec![shot.clone()], vec![]]));
            let t: Thread = serde_json::from_str(&serde_json::to_string(t).unwrap()).unwrap();
            assert_eq!(t.queue_images[0], std::slice::from_ref(&shot));
        }
        let next = core.finish_turn(&id, 1, TurnEnd::Completed(None)).unwrap();
        assert_eq!((next.2.as_str(), next.3.clone()), ("and this", vec![shot.clone()]));
        assert_eq!(core.lock().thread(&id).unwrap().items.last().unwrap().attachments, std::slice::from_ref(&shot));
        let next = core.finish_turn(&id, 2, TurnEnd::Completed(None)).unwrap();
        assert_eq!((next.2.as_str(), next.3), ("plain", vec![]));
    }

    #[test]
    fn failure_text_becomes_final_text() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            begin_turn(t, "go".into());
        });
        core.end_turn(&id, 1, TurnEnd::Failed("Usage limit reached".into()));
        assert_eq!(core.lock().thread(&id).unwrap().final_text.as_deref(), Some("Usage limit reached"));
    }

    #[test]
    fn only_passing_provider_failures_are_transient() {
        for why in [
            "API Error: 529 overloaded_error (success)",
            "Usage limit reached: API Error: 429 rate limit",
            "API Error: 500 broke",
            "API Error: Connection error.",
            "stream disconnected before completion: error sending request",
            "unexpected status 503 Service Unavailable",
            "Claude stopped during this turn. Send again to continue",
            "Codex stopped during this turn. Send again to continue (panicked at src/main.rs)",
        ] {
            assert!(transient(why, None), "{why}");
        }
        for why in [
            "Usage limit reached: Claude usage limit reached, resets 3pm",
            "Usage limit reached: You've hit your limit, resets 3pm",
            "You've hit your usage limit. Try again at 6:02 AM.",
            "Claude is signed out. Sign in from Settings, then send again: 401",
            "Invalid authentication credentials. Please run /login",
            "API Error: 400 invalid_request_error: prompt is too long",
            "Claude could not find the earlier conversation, so the next send starts fresh",
            "No such file or directory (os error 2)",
            "Claude ended the turn with an error (error_during_execution)",
            "boom 5290",
        ] {
            assert!(!transient(why, None), "{why}");
        }
        assert!(transient("API Error: 429 rate limit, resets 3:01pm", Some(30)));
        assert!(!transient("API Error: 429 rate limit, resets 9pm", Some(3600)));
    }

    #[test]
    fn late_completion_preserves_the_current_turns_retry() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            begin_turn(t, "first".into());
        });
        core.end_turn(&id, 1, TurnEnd::Completed(None));
        core.edit(&id, |t| {
            begin_turn(t, "second".into());
        });
        assert!(core.schedule_retry(&id, 2, "API Error: 503 unavailable").is_some());
        core.end_turn(&id, 1, TurnEnd::Completed(None));
        assert!(core.retried.lock().unwrap().get(&id).is_some_and(|retry| retry.turn == 2 && retry.waiting));
        core.end_turn(&id, 2, TurnEnd::Completed(None));
        assert!(!core.retried.lock().unwrap().contains_key(&id));
    }

    #[test]
    fn transient_failures_retry_three_times_and_stop_cancels_the_backoff() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Claude, "claude-haiku-5-5", Some(&lead));
        core.edit(&lead, |t| t.provider = Provider::Claude);
        let shot = dir.file("retry.png", b"image");
        let (_, _, prompt, images) = core.update(|st| {
            let t = st.thread_mut(&lead).unwrap();
            t.handoff = Some("previous context".into());
            begin_turn_with(t, "go".into(), vec![shot.clone()])
        });
        core.begin_steer(&lead, "go faster").unwrap().unwrap();
        core.update(|st| begin_turn(st.thread_mut(&worker).unwrap(), "go".into()));
        let why = "API Error: 503 service unavailable";
        assert_eq!(core.schedule_retry(&lead, 1, "Usage limit reached: You've hit your limit, resets 3pm"), None);
        assert_eq!(core.schedule_retry(&lead, 1, why), Some((prompt, images, Duration::from_secs(5))));
        core.edit(&lead, |t| {
            t.session = Some("s".into());
            t.items.push(Item::new(Kind::Assistant, "half done"));
        });
        let resume = Some(("Continue where you left off.".to_string(), vec![], Duration::from_secs(20)));
        assert_eq!(core.schedule_retry(&lead, 1, why), resume, "output so far is kept; the session resumes");
        assert_eq!(core.schedule_retry(&lead, 1, why).map(|r| r.2), Some(Duration::from_secs(60)));
        assert_eq!(core.schedule_retry(&lead, 1, why), None, "three retries per turn");
        assert_eq!(core.schedule_retry(&worker, 1, why).map(|r| r.2), Some(Duration::from_secs(5)));
        let st = core.lock();
        let t = st.thread(&lead).unwrap();
        assert_eq!(t.status, Status::Running);
        let notices: Vec<&str> = t.items.iter().filter(|i| i.kind == Kind::Notice).map(|i| i.text.as_str()).collect();
        assert_eq!(notices, ["Claude error: API Error: 503 service unavailable. Retrying in 60 s (3/3)"]);
        drop(st);

        let waiting = core.clone();
        let id = lead.clone();
        let sleeper = std::thread::spawn(move || waiting.await_retry(&id, 1, "go".into(), vec![], Duration::from_secs(60)));
        core.stop_only(&lead);
        assert_eq!(sleeper.join().unwrap(), None);
        let st = core.lock();
        let t = st.thread(&lead).unwrap();
        assert_eq!((t.status, t.items.last().unwrap().text.as_str()), (Status::Idle, "Stopped"));
        drop(st);
        assert_eq!(core.await_retry(&worker, 1, "go".into(), vec![], Duration::ZERO), Some((Provider::Claude, 1, "go".into(), vec![])));
    }

    #[test]
    fn a_failed_write_from_the_same_crash_does_not_cancel_the_retry() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.provider = Provider::Agy);
        core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "go".into()));
        let late = || TurnEnd::SendFailed("could not write to agy: Broken pipe (os error 32)".into());
        assert!(core.schedule_retry(&id, 1, "Antigravity exited unexpectedly (connection reset)").is_some());
        core.end_turn(&id, 1, late());
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Running);
        assert!(core.await_retry(&id, 1, "go".into(), vec![], Duration::ZERO).is_some());
        core.end_turn(&id, 1, late());
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Failed, "the retry's own send failed");
    }

    #[test]
    fn a_finished_retry_rewrites_its_countdown() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "go".into()));
        assert!(core.schedule_retry(&id, 1, "API Error: 503 unavailable").is_some());
        core.end_turn(&id, 1, TurnEnd::Completed(None));
        let st = core.lock();
        let notices: Vec<&str> = st.thread(&id).unwrap().items.iter().filter(|i| i.kind == Kind::Notice).map(|i| i.text.as_str()).collect();
        assert_eq!(notices, ["Codex error: API Error: 503 unavailable. Recovered on retry 1"]);
    }

    fn last_notice(core: &Core, id: &str) -> String {
        core.lock().thread(id).unwrap().items.iter().rev().find(|i| i.kind == Kind::Notice).unwrap().text.clone()
    }

    #[test]
    fn an_overloaded_model_is_waited_for_up_to_five_minutes() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| {
            let t = st.thread_mut(&id).unwrap();
            (t.provider, t.model) = (Provider::Claude, "claude-opus-5-6".into());
            begin_turn(t, "go".into());
        });
        let why = "API Error: Repeated 529 Overloaded errors";
        for _ in 0..OVERLOAD_WAITS {
            assert_eq!(core.schedule_retry(&id, 1, why).map(|r| r.2), Some(Duration::from_secs(30)));
        }
        assert_eq!(core.lock().thread(&id).unwrap().overload.waiting, Some(OverloadWait::Model));
        assert_eq!(last_notice(&core, &id), "Opus 5.6 is overloaded. Trying again in 30 s.");
        assert_eq!(core.schedule_retry(&id, 1, why), None);

        core.retry_now(&id);
        assert!(core.await_retry(&id, 1, "go".into(), vec![], Duration::from_secs(30)).is_some());
        core.end_turn(&id, 1, TurnEnd::Completed(None));
        assert_eq!(last_notice(&core, &id), "Opus 5.6 is overloaded. Recovered on retry 10");
        assert_eq!(core.lock().thread(&id).unwrap().overload, Overload::default());
    }

    #[test]
    fn a_backup_model_answers_one_turn_and_the_chosen_model_returns() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| {
            st.settings.overload_backup = true;
            let t = st.thread_mut(&id).unwrap();
            (t.provider, t.model, t.effort) = (Provider::Claude, "claude-opus-5-6".into(), Some("high".into()));
            begin_turn(t, "go".into());
        });
        let why = "API Error: 529 overloaded_error";
        let running = || {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            (t.run_model().to_string(), t.model.clone(), t.overload.waiting)
        };
        assert_eq!(core.schedule_retry(&id, 1, why).map(|r| r.2), Some(Duration::ZERO));
        assert_eq!(running(), ("claude-sonnet-5-6".into(), "claude-opus-5-6".into(), None));
        assert_eq!(last_notice(&core, &id), "Opus 5.6 is overloaded. Sonnet 5.6 is answering this turn.");

        let both = "Opus 5.6 and Sonnet 5.6 are both overloaded. Trying again in 30 s.";
        for _ in 0..OVERLOAD_WAITS {
            assert_eq!(core.schedule_retry(&id, 1, why).map(|r| r.2), Some(Duration::from_secs(30)));
            assert_eq!(running(), ("claude-sonnet-5-6".into(), "claude-opus-5-6".into(), Some(OverloadWait::Both)));
            assert_eq!(last_notice(&core, &id), both);
        }
        assert_eq!(core.schedule_retry(&id, 1, why), None);

        core.end_turn(&id, 1, TurnEnd::Completed(None));
        assert_eq!(running(), ("claude-opus-5-6".into(), "claude-opus-5-6".into(), None));
        assert_eq!(last_notice(&core, &id), "Opus 5.6 and Sonnet 5.6 are both overloaded. Sonnet 5.6 answered on retry 11");

        core.edit(&id, |t| {
            begin_turn(t, "again".into());
        });
        core.schedule_retry(&id, 2, why).unwrap();
        core.end_turn(&id, 2, TurnEnd::Completed(None));
        assert_eq!(running(), ("claude-opus-5-6".into(), "claude-opus-5-6".into(), None));
        assert_eq!(last_notice(&core, &id), "Opus 5.6 is overloaded. Sonnet 5.6 is answering this turn.");
    }

    #[test]
    fn a_fatal_error_that_mentions_overload_is_not_waited_for() {
        assert!(overloaded("API Error: Repeated 529 Overloaded errors"));
        for why in [
            "API Error: 400 invalid_request_error: the text \"overloaded\" is not allowed",
            "401 Unauthorized after 529 Overloaded",
            "You are signed out because the server was overloaded",
        ] {
            assert!(!overloaded(why), "{why}");
        }
    }

    #[test]
    fn disabled_provider_gets_a_notice_and_no_turn() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.codex.enabled = false);
        core.send(&id, "hi");
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!((t.status, t.turn), (Status::Idle, 0));
        assert!(t.queue.is_empty() && t.items.len() == 1);
        assert_eq!(t.items[0].text, "Codex is turned off in Settings");
    }

    #[test]
    fn a_long_silent_thread_reads_as_quiet_unless_a_step_is_still_running() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let mut st = core.lock();
        let t = st.thread_mut(&id).unwrap();
        t.status = Status::Running;
        t.touched = std::time::Instant::now().checked_sub(stall_limit() + Duration::from_secs(60));
        assert_eq!(crate::ui::agent_classify(&st, st.thread(&id).unwrap()).1, "Quiet");
        let step = Item { done: false, ..Item::new(Kind::Tool, "cargo test") };
        st.thread_mut(&id).unwrap().items.push(step);
        assert_eq!(crate::ui::agent_classify(&st, st.thread(&id).unwrap()).1, "Working");
    }

    #[test]
    fn silent_running_threads_get_one_notice_and_workers_are_stopped() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        for id in [&lead, &worker] {
            core.edit(id, |t| {
                t.turn = 1;
                t.status = Status::Running;
            });
        }
        let untouched = core.revision();
        core.check_stalls(Duration::from_secs(3600));
        assert!(core.lock().thread(&lead).unwrap().items.is_empty());
        assert_eq!(core.revision(), untouched, "nothing silent, so no update");
        core.check_stalls(Duration::ZERO);
        core.check_stalls(Duration::ZERO);
        {
            let st = core.lock();
            assert!(st.thread(&lead).unwrap().items.is_empty(), "the lead has a busy worker");
            let worker = st.thread(&worker).unwrap();
            assert_eq!(worker.items.iter().filter(|i| i.text == "No response from Codex for 0 min").count(), 1);
            assert_eq!(worker.status, Status::Stopping);
        }
        core.edit(&worker, |t| t.status = Status::Idle);
        core.check_stalls(Duration::ZERO);
        assert_eq!(core.lock().thread(&lead).unwrap().items[0].text, "No response from Codex for 0 min");
    }

    #[test]
    fn the_working_set_agrees_with_working_for_every_thread() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        let nested = core.new_thread(&project, Provider::Codex, "default", Some(&worker));
        let job = core.new_thread(&project, Provider::Codex, "default", None);
        let idle = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&job, |t| t.captain = Some(Captain { home: Some(idle.clone()), ..Default::default() }));
        let ids = [&lead, &worker, &nested, &job, &idle];
        for busy in ids {
            for settling in [None, Some(&nested), Some(&job)] {
                core.update(|st| {
                    st.settling = settling.into_iter().cloned().collect();
                    for t in &mut st.threads {
                        t.status = if &t.id == busy { Status::Running } else { Status::Idle };
                    }
                });
                let st = core.lock();
                let set = st.working_set();
                for id in ids {
                    assert_eq!(set.contains(id.as_str()), st.working(id), "busy {busy}, settling {settling:?}, asked {id}");
                }
            }
        }
    }

    #[test]
    fn a_running_tool_step_gets_no_silence_notice_but_a_silent_worker_still_stops() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        for id in [&lead, &worker] {
            core.edit(id, |t| {
                t.turn = 1;
                t.status = Status::Running;
                let mut step = Item::new(Kind::Tool, "$ cargo build");
                step.done = false;
                t.items.push(step);
            });
        }
        core.check_stalls(Duration::ZERO);
        {
            let st = core.lock();
            let worker = st.thread(&worker).unwrap();
            assert!(worker.items.iter().all(|i| i.kind != Kind::Notice));
            assert_eq!(worker.status, Status::Stopping);
        }
        core.edit(&worker, |t| t.status = Status::Idle);
        core.check_stalls(Duration::ZERO);
        assert!(core.lock().thread(&lead).unwrap().items.iter().all(|i| i.kind != Kind::Notice), "the lead's step is still running");
        core.edit(&lead, |t| t.items[0].done = true);
        core.check_stalls(Duration::ZERO);
        assert_eq!(core.lock().thread(&lead).unwrap().items.last().unwrap().text, "No response from Codex for 0 min");
    }

    #[test]
    fn stream_output_counts_as_liveness_at_most_every_five_seconds() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let quiet = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        core.edit(&id, |t| {
            t.turn = 1;
            t.status = Status::Running;
            t.touched = Some(quiet);
        });
        core.alive(&id, 2);
        assert_eq!(core.lock().thread(&id).unwrap().touched, Some(quiet), "another turn's output");
        let rev = core.lock().thread(&id).unwrap().rev;
        core.alive(&id, 1);
        let first = core.lock().thread(&id).unwrap().touched.unwrap();
        assert!(first > quiet);
        core.alive(&id, 1);
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.touched, t.rev), (Some(first), rev));
        }
        core.check_stalls(Duration::from_secs(30));
        assert!(core.lock().thread(&id).unwrap().items.is_empty());
    }

    #[test]
    fn a_new_message_replaces_a_turn_waiting_to_retry() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "go".into()));
        assert!(core.schedule_retry(&id, 1, "Codex stopped during this turn. Send again to continue").is_some());
        let start = core.prepare_send(&id, "try this instead", vec![]).expect("a new turn, not a queued message");
        assert_eq!((start.1, start.2.as_str()), (2, "try this instead"));
        assert_eq!(core.await_retry(&id, 1, "go".into(), vec![], Duration::ZERO), None);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.queue.is_empty());
        assert_eq!(t.items[1].text, "Codex error: Codex stopped during this turn. Retry cancelled by a new message");
    }

    #[test]
    fn stopping_a_lead_stops_its_busy_workers() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let busy = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        let idle = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        for id in [&lead, &busy] {
            core.edit(id, |t| {
                t.turn = 1;
                t.status = Status::Running;
            });
        }
        core.stop(&lead);
        {
            let st = core.lock();
            assert_eq!(st.thread(&lead).unwrap().status, Status::Stopping);
            assert_eq!(st.thread(&busy).unwrap().status, Status::Stopping);
            assert_eq!(st.thread(&idle).unwrap().status, Status::Idle);
        }
        for id in [&lead, &busy] {
            core.edit(id, |t| t.status = Status::Idle);
        }
    }

    #[test]
    fn stop_only_leaves_workers_running_and_workers_settled_counts() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        assert_eq!(core.workers_settled(&lead), None);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let busy = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        let idle = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        for id in [&lead, &busy] {
            core.edit(id, |t| {
                t.turn = 1;
                t.status = Status::Running;
            });
        }
        assert_eq!(core.workers_settled(&lead), Some((1, 2)));
        core.stop_only(&lead);
        {
            let st = core.lock();
            assert_eq!(st.thread(&lead).unwrap().status, Status::Stopping);
            assert_eq!(st.thread(&busy).unwrap().status, Status::Running);
            assert_eq!(st.thread(&idle).unwrap().status, Status::Idle);
        }
        core.stop_only(&busy);
        assert_eq!(core.lock().thread(&busy).unwrap().status, Status::Stopping);
        assert_eq!(core.workers_settled(&lead), Some((1, 2)), "stopping still counts as busy");
        for id in [&lead, &busy] {
            core.edit(id, |t| t.status = Status::Idle);
        }
        assert_eq!(core.workers_settled(&lead), Some((2, 2)));
        assert_eq!(core.workers_settled(&busy), None);
    }

    #[test]
    fn a_turn_in_a_missing_folder_says_so_for_every_provider() {
        let dir = TestDir::new();
        let core = Core::new(crate::store::Store::open(dir.0.join("data")), || {});
        let gone = dir.0.join("gone");
        std::fs::create_dir_all(&gone).unwrap();
        let project = core.open_project(&gone.to_string_lossy());
        std::fs::remove_dir(&gone).unwrap();
        for provider in Provider::ALL {
            let id = core.new_thread(&project, provider, "default", None);
            let why = core.send_turn(provider, &id, 1, "hi", &[], false).unwrap_err();
            assert!(why.contains("folder is missing"), "{why}");
        }
    }

    #[test]
    fn thread_dir_prefers_the_cwd_override() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let dir_of = |core: &Core| {
            let st = core.lock();
            thread_dir(&st, st.thread(&id).unwrap())
        };
        assert_eq!(dir_of(&core), "/tmp");
        core.edit(&id, |t| t.cwd = Some("/tmp/wt".into()));
        assert_eq!(dir_of(&core), "/tmp/wt");
    }

    #[test]
    fn delete_removes_the_worktree() {
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let r = repo.to_str().unwrap();
        for a in [&["init", "-q"][..], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "i"]] {
            assert!(Command::new("git").args(a).current_dir(r).output().unwrap().status.success());
        }
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let project = core.open_project(r);
        let id = core.new_thread(&project, Provider::Codex, "default", None);
        let (path, _) = crate::git::add_worktree(r, "t-1", "leo/").unwrap();
        core.edit(&id, |t| t.cwd = Some(path.clone()));
        core.delete(&id).unwrap();
        let gone = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            !std::path::Path::new(&path).exists()
        });
        assert!(gone);
    }

    #[test]
    fn stderr_tail_is_bounded_and_summarized() {
        let mut tail = String::new();
        for _ in 0..1000 {
            push_tail(&mut tail, "éé line\n");
        }
        assert!(tail.len() <= 2048);
        push_tail(&mut tail, "boom: bad\n\n  \n");
        let m = Mutex::new(tail);
        assert_eq!(with_stderr("stopped", &m), "stopped (boom: bad)");
        assert_eq!(with_stderr("stopped", &Mutex::new(String::new())), "stopped");
    }

    #[test]
    fn garbage_collection_keeps_history() {
        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let p = core.open_project("/tmp");
        let idle = core.new_thread(&p, Provider::Claude, "claude-haiku-5-5", None);
        let busy = core.new_thread(&p, Provider::Claude, "claude-haiku-5-5", None);
        let shown = core.new_thread(&p, Provider::Claude, "claude-haiku-5-5", None);
        for t in [&idle, &busy, &shown] {
            core.edit(t, |x| x.items.push(Item::new(Kind::User, "hello")));
            core.turn_done(t, None);
        }
        core.edit(&busy, |x| x.status = Status::Running);
        core.set_focus(Some(&shown));
        core.store.flush();
        core.collect_garbage(Duration::ZERO);
        {
            let st = core.lock();
            assert!(!st.thread(&idle).unwrap().loaded && st.thread(&idle).unwrap().items.is_empty());
            assert!(st.thread(&busy).unwrap().loaded, "running threads stay in memory");
            assert!(st.thread(&shown).unwrap().loaded, "the thread on screen stays in memory");
        }
        // Saving an unloaded thread must not erase its file; loading brings the history back.
        core.turn_done(&idle, None);
        core.store.flush();
        core.ensure_loaded(&idle);
        assert_eq!(core.lock().thread(&idle).unwrap().items.len(), 1);
    }

    #[test]
    fn a_chat_whose_save_failed_stays_in_memory_until_one_lands() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.store.flush();
        let folder = dir.0.join("threads");
        std::fs::create_dir_all(&folder).unwrap();
        for (mode, loaded) in [(0o555, true), (0o755, false)] {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
            core.edit(&id, |t| t.items.push(Item::new(Kind::User, "hello")));
            core.turn_done(&id, None);
            core.store.flush();
            core.collect_garbage(Duration::ZERO);
            assert_eq!(core.lock().thread(&id).unwrap().loaded, loaded, "{mode:o}");
        }
        core.ensure_loaded(&id);
        assert_eq!(core.lock().thread(&id).unwrap().items.len(), 2);
    }

    #[test]
    fn child_line_reads_loaded_items_and_the_file_tail() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.items.extend([Item::new(Kind::Assistant, "first\nsecond\n\n"), Item::new(Kind::User, "ignored")]));
        assert_eq!(core.child_line(&id), "second");
        core.edit(&id, |t| t.items.push(Item::new(Kind::Tool, "$ ls")));
        assert_eq!(core.child_line(&id), "$ ls");
        let from = crate::state::Peer { thread: "x".into(), art: String::new(), who: "octopus".into(), what: crate::state::PeerNote::Said("See src/cart.rs".into()) };
        core.edit(&id, |t| t.items.push(Item { peer: Some(from), ..Item::new(Kind::Notice, "> See src/cart.rs") }));
        assert_eq!(core.child_line(&id), "$ ls", "another thread's words are not this one's work");
        core.turn_done(&id, None);
        core.store.flush();
        core.collect_garbage(Duration::ZERO);
        assert!(!core.lock().thread(&id).unwrap().loaded);
        assert_eq!(core.child_line(&id), "$ ls");
        assert!(core.lock().thread(&id).unwrap().items.is_empty(), "no transcript was loaded");
        std::fs::write(dir.0.join("threads").join(format!("{id}.jsonl")), "").unwrap();
        assert_eq!(core.child_line(&id), "$ ls", "cached until the thread changes");
    }

    #[test]
    fn event_log_gets_turn_start_and_end_lines() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            begin_turn(t, "first".into());
            t.queue.push("second".into());
        });
        assert!(core.finish_turn(&id, 1, TurnEnd::Completed(None)).is_some());
        core.store.flush();
        let text: String = std::fs::read_dir(dir.0.join("logs")).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
        let events: Vec<Value> = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).filter(|e| e["thread"] == id.as_str()).collect();
        let names: Vec<_> = events.iter().map(|e| e["event"].as_str().unwrap()).collect();
        assert_eq!(names, ["turn_end", "turn_start"]);
        assert_eq!(events[0]["end"], "completed");
        assert!(events[0]["ts"].as_u64().unwrap() > 0);
    }

    fn run_turn(core: &Arc<Core>, id: &str, text: &str, tokens: (u64, u64)) {
        core.edit(id, |t| {
            begin_turn(t, text.into());
            core.log_turn_start(t, false);
        });
        std::thread::sleep(Duration::from_millis(5));
        core.edit(id, |t| (t.usage.input, t.usage.output) = (t.usage.input + tokens.0, t.usage.output + tokens.1));
        let turn = core.lock().thread(id).unwrap().turn;
        core.finish_turn(id, turn, TurnEnd::Completed(None));
    }

    #[test]
    fn turn_end_counts_only_new_cache_writes_without_double_billing_input() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.provider = Provider::Claude;
            t.usage.input = 100;
            t.usage.claude_cache_writes = 90;
            begin_turn(t, "private".into());
            core.log_turn_start(t, false);
            t.usage.input += 20;
            t.usage.claude_cache_writes += 16;
            t.usage.cached += 80;
        });
        core.finish_turn(&id, 1, TurnEnd::Completed(None));
        core.store.flush();
        let logs = core.store.read_logs(1);
        let end = logs.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).find(|e| e["event"] == "turn_end").unwrap();
        assert_eq!(end["claude_cache_writes"], 16);
        assert_eq!(end["tokens_in"], 20);
        assert_eq!(core.last_cache_pct(&id), Some(80));
        assert!(!logs.contains("private"));
    }

    #[test]
    fn turn_end_carries_delta_tokens_and_duration() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.usage.input = 1000);
        run_turn(&core, &id, "secret prompt", (30, 7));
        core.store.flush();
        let text = core.store.read_logs(1);
        assert!(!text.contains("secret prompt"));
        let end: Value = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).find(|e| e["event"] == "turn_end").unwrap();
        assert_eq!((end["tokens_in"].as_u64(), end["tokens_out"].as_u64()), (Some(30), Some(7)));
        assert!(end["duration_ms"].as_u64().unwrap() >= 5);
        assert_eq!((end["provider"].as_str(), end["worker"].as_bool(), end["end"].as_str()), (Some("codex"), Some(false), Some("completed")));
        assert!(end["tier"].is_null());
    }

    #[test]
    fn recent_runs_are_worker_turn_ends_newest_first() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        core.edit(&worker, |t| t.tier = Some("small".into()));
        run_turn(&core, &lead, "lead", (1, 1));
        run_turn(&core, &worker, "one", (10, 1));
        run_turn(&core, &worker, "two", (20, 2));
        let runs = core.recent_runs(10);
        let tokens: Vec<_> = runs.iter().map(|r| r["tokens_in"].as_u64().unwrap()).collect();
        assert_eq!(tokens, [20, 10]);
        assert_eq!(runs[0]["tier"], "small");
        assert_eq!(core.recent_runs(1).len(), 1);
    }

    #[test]
    fn a_run_nobody_watches_never_picks_up_ultracode() {
        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let id = core.new_thread("p", Provider::Claude, "claude-opus-5-6", None);
        let on = |id: &str, value: &str| (id.to_string(), value.to_string());
        let picks = Picks::from([on(crate::options::ULTRACODE, crate::options::ON), on("speed", "fast")]);
        core.update(|st| drop(st.settings.model_options.insert("claude-fable-5-2".into(), picks.clone())));
        core.edit(&id, |t| t.options = picks.clone());
        let options = || core.lock().thread(&id).unwrap().options.clone();
        assert!(core.set_plain_model(&id, Provider::Claude, "claude-opus-5-6", Some("low")));
        assert_eq!(options(), Picks::from([on("speed", "fast")]), "the thread keeps its other options");
        assert!(core.set_plain_model(&id, Provider::Claude, "claude-fable-5-2", Some("low")));
        assert!(options().is_empty(), "what was last used on that model stays with the person");
        assert!(core.set_model(&id, Provider::Claude, "claude-opus-5-6", None) && core.set_model(&id, Provider::Claude, "claude-fable-5-2", None));
        assert_eq!(options(), picks);
    }

    #[test]
    fn switching_a_failed_thread_clears_its_session_and_resends_the_last_message() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.items.push(Item::new(Kind::User, "first"));
            begin_turn_with(t, "fix it".into(), vec!["shot.png".into()]);
            t.items.push(Item::new(Kind::Notice, "boom"));
            t.status = Status::Failed;
            t.session = Some("old".into());
        });
        core.edit(&id, |t| t.auto = true);
        let picks = Picks::from([(crate::options::ULTRACODE.to_string(), crate::options::ON.to_string())]);
        let resend = core.apply_switch(&id, Provider::Claude, "claude-sonnet-5-6", Some("medium"), Some(picks.clone()));
        assert_eq!(resend, Some(Some(("fix it".into(), vec!["shot.png".into()]))));
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!((t.provider, t.model.as_str(), t.effort.as_deref(), t.session.clone()), (Provider::Claude, "claude-sonnet-5-6", Some("medium"), None));
        assert_eq!((t.auto, &t.options), (false, &picks), "the message sent again already runs with what was picked");
        assert_eq!(t.items.last().unwrap().text, "Continuing with Claude");
        drop(st);
        core.apply_switch(&id, Provider::Codex, "default", None, None).unwrap();
        assert!(core.lock().thread(&id).unwrap().options.is_empty(), "options belong to the model they were picked for");
    }

    #[test]
    fn switching_a_busy_thread_is_refused() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.status = Status::Running;
            t.session = Some("old".into());
        });
        assert_eq!(core.apply_switch(&id, Provider::Claude, "claude-sonnet-5-6", None, None), None);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!((t.provider, t.session.as_deref(), t.items.len()), (Provider::Codex, Some("old"), 0));
    }

    #[test]
    fn in_flight_transcript_is_checkpointed_every_fifty_items() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            begin_turn(t, "go".into());
        });
        core.edit_turn(&id, 1, |_| {});
        for _ in 0..49 {
            core.edit_turn(&id, 1, |t| t.items.push(Item::new(Kind::Tool, "x")));
        }
        core.store.flush();
        assert!(core.store.read_items(&id).is_empty());
        core.edit_turn(&id, 1, |t| t.items.push(Item::new(Kind::Tool, "x")));
        core.store.flush();
        assert_eq!(core.store.read_items(&id).len(), 51);
    }

    fn failed_lead(core: &Arc<Core>, id: &str, provider: Provider) -> u64 {
        core.edit(id, |t| {
            (t.provider, t.status) = (provider, Status::Idle);
            begin_turn(t, "go".into());
        });
        core.lock().thread(id).unwrap().turn
    }

    #[test]
    fn a_reset_weeks_away_is_told_by_its_date() {
        let now = unix_now();
        let day = |at: i64| local_tm(at).tm_mday.to_string();
        assert!(reset_label(now + 20 * 86_400).starts_with(&format!("{} ", day(now + 20 * 86_400))));
        assert!(!reset_label(now + 3 * 86_400).starts_with(&format!("{} ", day(now + 3 * 86_400))));
        assert!(reset_label(now + 3600).starts_with(|c: char| c.is_ascii_digit()));
    }

    #[test]
    fn usage_warning_fires_once_per_window() {
        let dir = TestDir::new();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let warn = |pct: f64, reset: i64| {
            core.usage_warn("Codex", "primary", pct, Some(reset));
            core.take_usage_warnings().into_iter().map(|(text, _)| text).collect::<Vec<_>>()
        };
        assert!(warn(80.0, 100).is_empty());
        assert_eq!(warn(92.0, 100), ["Codex plan has 8% left — resets ".to_string() + &reset_label(100)]);
        assert!(warn(95.0, 100).is_empty());
        assert_eq!(warn(91.0, 200).len(), 1);
        core.update(|st| st.settings.limits_used = true);
        assert_eq!(warn(92.4, 300), ["Codex plan is 92% used — resets ".to_string() + &reset_label(300)]);
        core.usage_warn("Codex", "primary", 100.0, Some(400));
        assert_eq!(core.take_usage_warnings()[0].1, 0.0, "the notice keeps the number its color comes from");
        core.update(|st| st.settings.usage_warn = 0);
        assert!(warn(99.0, 300).is_empty());
    }

    #[test]
    fn usage_limit_stores_a_resume_for_claude_and_codex() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let now = unix_now();
        core.update(|st| st.codex_limits = Some(Limits { used_percent: 100.0, window_mins: Some(300), resets_at: Some(now + 3600) }));
        let turn = failed_lead(&core, &id, Provider::Codex);
        assert!(core.finish_turn(&id, turn, TurnEnd::Failed("You've hit your usage limit.".into())).is_none());
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.status, t.resume_at, t.resume_text.as_deref()), (Status::Failed, Some(now + 3600), Some("go")));
            let n = t.items.len();
            assert_eq!(t.items[n - 2].text, format!("Resumes at {}", reset_label(now + 3600)));
            assert!(t.items.last().unwrap().text.contains("usage limit"));
        }
        // Past or missing reset: nothing to resume at.
        core.update(|st| st.codex_limits = Some(Limits { used_percent: 100.0, window_mins: None, resets_at: Some(now - 5) }));
        let turn = failed_lead(&core, &id, Provider::Codex);
        core.finish_turn(&id, turn, TurnEnd::Failed("You've hit your usage limit.".into()));
        assert_eq!(core.lock().thread(&id).unwrap().resume_at, None);

        let turn = failed_lead(&core, &id, Provider::Claude);
        core.finish_turn(&id, turn, TurnEnd::Failed("Usage limit reached: You've hit your limit, resets 3pm".into()));
        let at = core.lock().thread(&id).unwrap().resume_at.unwrap();
        assert!(at > now && at <= now + 86_400 + 3600 + 60 && clock(at - 60) == "3:00 pm");
        let turn = failed_lead(&core, &id, Provider::Agy);
        core.finish_turn(&id, turn, TurnEnd::Failed("quota exhausted, resets in 1h0m5s".into()));
        assert!(core.lock().thread(&id).unwrap().resume_at.is_some_and(|at| at >= now + 3605));
        let turn = failed_lead(&core, &id, Provider::Claude);
        core.finish_turn(&id, turn, TurnEnd::Failed("API Error: 500 broke".into()));
        assert_eq!(core.lock().thread(&id).unwrap().resume_at, None);
    }

    #[test]
    fn resume_reloads_and_sends_a_cold_thread_once_without_compaction() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let at = unix_now() + 3600;
        core.edit(&id, |t| {
            (t.status, t.resume_at, t.resume_text) = (Status::Failed, Some(at), Some("go\n\nand the docs".into()));
            t.last_active = at - 7200;
            t.context_tokens = 162_000;
            t.session = Some("cold-session".into());
            let mut request = Item::new(Kind::User, "go");
            request.attachments = vec!["shot.png".into()];
            t.items.push(request);
            record_steer(t, "and the docs");
        });
        core.checkpoint(&id);
        core.store.flush();
        core.collect_garbage(Duration::ZERO);
        assert!(core.prepare_due(at - 1).is_empty());
        assert!(!core.lock().thread(&id).unwrap().loaded);
        let starts = core.prepare_due(at);
        assert_eq!(starts, [(id.clone(), (Provider::Codex, 1, "go\n\nand the docs".into(), vec!["shot.png".into()]))]);
        assert!(core.prepare_due(at + 1).is_empty(), "fires once");
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!((t.status, t.resume_at, t.resume_text.as_deref()), (Status::Running, None, None));
        assert_eq!(t.items[t.items.len() - 2].text, "Resuming automatically");
        assert!(t.queue.is_empty());
    }

    #[test]
    fn resume_only_starts_a_failed_enabled_thread() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let at = unix_now() + 3600;
        let due = |core: &Core, status: Status| {
            core.edit(&id, |t| {
                (t.status, t.resume_at, t.resume_text) = (status, Some(at), Some("go".into()));
            });
        };
        due(&core, Status::Idle);
        assert!(core.prepare_due(at).is_empty());
        due(&core, Status::Failed);
        core.update(|st| st.settings.codex.enabled = false);
        assert!(core.prepare_due(at).is_empty());
        assert_eq!(core.lock().thread(&id).unwrap().resume_at, None);
        due(&core, Status::Failed);
        core.update(|st| st.settings.codex.enabled = true);
        core.cancel_resume(&id);
        assert!(core.prepare_due(at).is_empty());
        core.update(|st| {
            st.settings.claude.enabled = false;
            st.settings.agy.enabled = true;
            st.thread_mut(&id).unwrap().provider = Provider::Agy;
        });
        due(&core, Status::Failed);
        assert_eq!(core.prepare_due(at).len(), 1, "Antigravity follows its own switch, not Claude's");
    }

    #[test]
    fn resumes_past_the_agent_limit_wait_for_a_free_slot() {
        let dir = TestDir::new();
        let (core, first) = thread(&dir);
        let project = core.lock().projects[0].id.clone();
        let second = core.new_thread(&project, Provider::Claude, "default", None);
        core.update(|st| st.settings.max_procs = 1);
        let at = unix_now();
        for id in [&first, &second] {
            core.edit(id, |t| (t.status, t.resume_at, t.resume_text) = (Status::Failed, Some(at), Some("go".into())));
        }
        assert_eq!(core.prepare_due(at).len(), 1);
        assert!(core.prepare_due(at).is_empty());
        let waiting = core.lock().threads.iter().filter(|t| t.resume_at == Some(at)).map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(waiting.len(), 1);
        core.update(|st| st.threads.iter_mut().for_each(|t| if t.status == Status::Running { t.status = Status::Idle }));
        assert_eq!(core.prepare_due(at)[0].0, waiting[0]);
    }

    #[test]
    fn a_new_turn_or_a_switch_clears_the_resume() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let armed = |t: &mut Thread| (t.status, t.resume_at, t.resume_text) = (Status::Failed, Some(100), Some("go".into()));
        core.edit(&id, |t| {
            armed(t);
            begin_turn(t, "manual".into());
            assert_eq!((t.resume_at, t.resume_text.as_deref()), (None, None));
            t.status = Status::Failed;
            armed(t);
        });
        core.apply_switch(&id, Provider::Claude, "claude-sonnet-5-6", None, None);
        let st = core.lock();
        assert_eq!((st.thread(&id).unwrap().resume_at, st.thread(&id).unwrap().resume_text.clone()), (None, None));
    }

    #[test]
    fn a_stale_resume_is_dropped_at_load() {
        let dir = TestDir::new();
        let (core, old) = thread(&dir);
        let project = core.lock().projects[0].id.clone();
        let fresh = core.new_thread(&project, Provider::Claude, "default", None);
        let now = unix_now();
        for (id, at) in [(&old, now - 90_000), (&fresh, now - 60)] {
            core.edit(id, |t| (t.status, t.resume_at, t.resume_text) = (Status::Failed, Some(at), Some("go".into())));
        }
        drop(core);
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let st = core.lock();
        assert_eq!((st.thread(&old).unwrap().resume_at, st.thread(&old).unwrap().resume_text.clone()), (None, None));
        assert_eq!(st.thread(&fresh).unwrap().resume_at, Some(now - 60));
    }

    #[test]
    fn context_windows_by_provider_and_model() {
        let w = |p, m| context_window(p, m);
        assert_eq!(w(Provider::Claude, "claude-opus-5-6"), 1_000_000);
        assert_eq!(w(Provider::Claude, "claude-haiku-5-5"), 1_000_000);
        assert_eq!(w(Provider::Claude, "claude-sonnet-4-5[1m]"), 1_000_000);
        assert_eq!(w(Provider::Claude, "default"), 1_000_000);
        assert_eq!(w(Provider::Claude, "claude-sonnet-4-5"), 200_000);
        assert_eq!(w(Provider::Codex, "gpt-6.2-sol"), 272_000);
    }

    #[test]
    fn resume_skips_workers_and_archived_threads_and_resends_the_request_with_what_the_agent_had_not_read() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let now = unix_now();
        core.update(|st| st.codex_limits = Some(Limits { used_percent: 100.0, window_mins: Some(300), resets_at: Some(now + 3600) }));
        let project = core.lock().thread(&id).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&id));
        for (who, archived) in [(&id, true), (&worker, false)] {
            core.edit(who, |t| t.archived = archived);
            let turn = failed_lead(&core, who, Provider::Codex);
            core.finish_turn(who, turn, TurnEnd::Failed("You've hit your usage limit.".into()));
            assert_eq!(core.lock().thread(who).unwrap().resume_at, None);
        }
        core.edit(&id, |t| {
            t.archived = false;
            let mut steer = Item::new(Kind::User, "use the cache");
            steer.detail = STEER_DETAIL.into();
            t.items.push(steer);
        });
        let turn = core.lock().thread(&id).unwrap().turn;
        core.edit(&id, |t| (t.status, t.turn) = (Status::Running, turn));
        core.finish_turn(&id, turn, TurnEnd::Failed("You've hit your usage limit.".into()));
        assert_eq!(core.lock().thread(&id).unwrap().resume_text.as_deref(), Some("go\n\nuse the cache"));

        core.edit(&id, |t| t.archived = true);
        assert!(core.prepare_due(now + 10_000).is_empty());
        assert_eq!(core.lock().thread(&id).unwrap().resume_text, None, "taken either way, so it cannot fire after unarchiving");
    }

    #[test]
    fn a_reroute_does_not_list_its_own_task_in_the_handoff() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.task_routing = true);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&id));
        core.edit(&worker, |t| {
            begin_turn(t, "first request".into());
        });
        assert!(core.finish_turn(&worker, 1, TurnEnd::Completed(None)).is_none());
        core.edit(&worker, |t| {
            begin_turn(t, "fix the parser".into());
        });
        core.begin_steer(&worker, "also adjust logging").unwrap().unwrap();
        let start = core.finish_turn(&worker, 2, TurnEnd::Failed("You've hit your usage limit.".into()));
        let (provider, _, prompt, _) = start.expect("rerouted to Claude");
        assert_eq!(provider, Provider::Claude);
        assert!(prompt.contains("first request") && prompt.ends_with("\n\nfix the parser\n\nalso adjust logging"), "{prompt}");
        assert_eq!((prompt.matches("fix the parser").count(), prompt.matches("adjust logging").count()), (1, 1), "{prompt}");
    }

    #[test]
    fn a_summary_carries_no_handoff_or_resume_text_and_caps_touched_paths() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.handoff = Some("h".into());
            t.resume_text = Some("r".into());
            t.touched_paths = (0..80).map(|i| format!("f{i}")).collect();
        });
        let s = core.lock().thread(&id).unwrap().summary();
        assert_eq!((s.handoff, s.resume_text, s.touched_paths.len()), (None, None, 50));
    }

    #[test]
    fn auto_marks_each_message_and_moves_before_a_limit() {
        let dir = TestDir::new();
        let (core, pinned) = thread(&dir);
        core.update(|st| (st.settings.codex.enabled, st.settings.agy.enabled) = (true, false));
        let project = core.lock().thread(&pinned).unwrap().project.clone();
        let id = core.new_thread(&project, Provider::Codex, AUTO, None);
        let everyday = {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.auto, t.provider), (true, Provider::Claude));
            assert!(auto_next(&st, t).is_none() && auto_next(&st, st.thread(&pinned).unwrap()).is_none());
            t.model.clone()
        };
        assert_ne!(everyday, AUTO);

        core.update(|st| st.claude_limits = vec![("five_hour".into(), 97.0, Some(unix_now() + 3600))]);
        let next = |setting| {
            core.update(|st| st.settings.auto_move = setting);
            let st = core.lock();
            auto_next(&st, st.thread(&id).unwrap())
        };
        assert!(next(AutoMove::AtLimit).is_none());
        assert!(next(AutoMove::Ask).unwrap().ask);
        assert_eq!(core.auto_offer(&id).unwrap().0, Provider::Codex);
        let early = next(AutoMove::Early).unwrap();
        assert!(!early.ask && early.why.starts_with("Claude has 3% left until "), "{}", early.why);

        core.update(|st| {
            let t = st.thread_mut(&id).unwrap();
            t.effort = Some("high".into());
            t.items.push(Item::new(Kind::User, "earlier"));
            let why = core.auto_apply(t, Some(early));
            core.start_request(t, ("", None), "add a test".into(), vec![]);
            set_why(t, why);
        });
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            let sent = t.items.last().unwrap().dispatch.as_ref().unwrap();
            assert_eq!((t.auto, t.provider, sent.provider), (true, Provider::Codex, Provider::Codex));
            assert!(t.session.is_none() && t.handoff.is_some() && t.effort.is_none());
            assert!(sent.why.starts_with("Claude has 3% left"));
        }

        core.edit(&id, |t| t.status = Status::Idle);
        core.update(|st| st.settings.auto_skip = vec![Provider::Claude, Provider::Codex]);
        assert!(core.auto_offer(&id).is_none());
        assert!(core.set_model(&id, Provider::Codex, "gpt-w", None));
        assert!(!core.lock().thread(&id).unwrap().auto);
        core.update(|st| st.settings.auto_skip = vec![Provider::Claude]);
        assert!(core.set_model(&id, Provider::Codex, AUTO, None));
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!((t.auto, t.provider), (true, Provider::Codex));
        drop(st);

        core.update(|st| (st.settings.auto_skip, st.settings.model, st.claude_limits) = (vec![], AUTO.into(), vec![]));
        let side = core.open_side_chat(&pinned).unwrap();
        let st = core.lock();
        let t = st.thread(&side).unwrap();
        assert!(t.auto && t.model != AUTO);
    }

    #[test]
    fn set_model_keeps_the_session_within_a_provider_and_hands_off_across() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.set_model(&id, Provider::Codex, "gpt-w", None);
        assert!(core.lock().thread(&id).unwrap().items.is_empty(), "an unused thread keeps its welcome page");
        core.edit(&id, |t| {
            t.session = Some("s".into());
            t.items.push(Item::new(Kind::User, "hello"));
        });
        core.set_model(&id, Provider::Codex, "gpt-x", Some("low"));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.model.as_str(), t.effort.as_deref(), t.session.as_deref()), ("gpt-x", Some("low"), Some("s")));
            assert_eq!(t.items.last().unwrap().text, "hello", "a model change adds no line");
        }
        core.edit(&id, |t| t.status = Status::Running);
        core.set_model(&id, Provider::Codex, "gpt-y", None);
        assert_eq!(core.lock().thread(&id).unwrap().model, "gpt-x", "a busy thread keeps its model");
        core.edit(&id, |t| t.status = Status::Idle);
        assert!(core.set_model(&id, Provider::Claude, "default", None));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.provider, t.session.as_deref()), (Provider::Claude, None));
            assert!(t.handoff.is_some());
        }
        core.update(|st| st.settings.agy.enabled = true);
        core.edit(&id, |t| t.walled = true);
        assert!(core.set_model(&id, Provider::Agy, "gemini-helium", None));
        assert_eq!(core.lock().thread(&id).unwrap().items.last().unwrap().text, "Continuing with Antigravity");
    }

    #[test]
    fn switching_back_before_a_message_keeps_the_session_and_leaves_no_line() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.agy.enabled = true);
        core.edit(&id, |t| {
            t.items.extend([Item::new(Kind::User, "hello"), Item::new(Kind::Assistant, "hi")]);
            (t.turn, t.context.start, t.context_tokens, t.context_window) = (1, 1, 900, 1000);
            t.session = Some("first".into());
        });
        let look = || {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            (t.provider, t.session.clone(), t.context.start, t.context_tokens, t.items.iter().skip(2).map(|i| i.text.clone()).collect::<Vec<_>>())
        };
        assert!(core.set_model(&id, Provider::Claude, "default", None));
        assert!(core.set_model(&id, Provider::Claude, "claude-haiku-5-5", None));
        assert!(core.set_model(&id, Provider::Agy, "gemini-helium", None));
        assert_eq!(look(), (Provider::Agy, None, 2, 0, vec!["Continuing with Antigravity".into()]));
        let handoff = core.lock().thread(&id).unwrap().handoff.clone().unwrap();
        assert!(handoff.contains("with Codex") && handoff.contains("hello"), "{handoff}");
        assert!(core.set_model(&id, Provider::Codex, "gpt-x", Some("low")));
        assert_eq!(look(), (Provider::Codex, Some("first".into()), 1, 900, vec![]));
        assert!(core.lock().thread(&id).unwrap().handoff.is_none());

        core.set_model(&id, Provider::Claude, "default", None);
        core.edit(&id, |t| {
            t.turn += 1;
            t.session = Some("second".into());
            t.items.push(Item::new(Kind::User, "go on"));
        });
        core.set_model(&id, Provider::Codex, "gpt-x", None);
        let (provider, session, _, _, lines) = look();
        assert_eq!((provider, session), (Provider::Codex, None), "a session that missed a message is not picked up again");
        assert_eq!(lines, ["Continuing with Claude", "go on", "Continuing with Codex"]);
    }

    #[test]
    fn a_session_that_read_a_fix_is_not_picked_up_after_the_fix_ends() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.items.push(Item::new(Kind::User, "fix it"));
            (t.turn, t.session, t.harness.pull.fixing) = (1, Some("fix".into()), Some(Default::default()));
        });
        core.set_model(&id, Provider::Claude, "default", None);
        core.edit(&id, lift_fix);
        core.set_model(&id, Provider::Codex, "gpt-x", None);
        assert_eq!(core.lock().thread(&id).unwrap().session, None);
    }

    #[test]
    fn old_chats_lose_their_piles_of_switch_lines() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let note = |text: &str| Item::new(Kind::Notice, text);
        core.edit(&id, |t| {
            t.items = vec![
                Item::new(Kind::User, "one"), note("Continuing with Codex"), note("Next turn uses gpt-x · High"), note("Continuing with Claude"),
                Item::new(Kind::User, "two"), note("Continuing with Codex"), note("The check passed"), note("Continuing with Claude"),
                Item::new(Kind::User, "three"), note("Continuing with Codex"), note("Next turn uses gpt-x · Low"),
            ];
            t.context.start = 8;
            t.context.collapses = vec![Collapse { from: 4, to: 8, summary: "s".into() }];
            t.read_to = Some(t.items[7].id.clone());
            tidy_switches(t);
            let text: Vec<_> = t.items.iter().map(|i| i.text.as_str()).collect();
            assert_eq!(text, ["one", "Continuing with Claude", "two", "The check passed", "three", "Continuing with Codex"]);
            assert_eq!((t.context.start, t.context.collapses[0].from, t.context.collapses[0].to), (4, 2, 4));
            assert_eq!(t.read_to.as_deref(), Some(t.items[3].id.as_str()));
        });
    }

    #[test]
    fn an_old_chat_is_tidied_once_and_keeps_what_the_agent_still_sees() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let note = |text: &str| Item::new(Kind::Notice, text);
        core.edit(&id, |t| {
            t.items = vec![
                note("Next turn uses gpt-x · High"), note("Next turn uses gpt-x · Low"), Item::new(Kind::User, "one"), Item::new(Kind::Assistant, "a"),
                Item::new(Kind::User, "two"), Item::new(Kind::Assistant, "b"), Item::new(Kind::User, "three"),
            ];
            t.context.start = 4;
        });
        core.checkpoint(&id);
        for _ in 0..2 {
            core.store.flush();
            core.edit(&id, |t| (t.items, t.loaded) = (vec![], false));
            core.store.forget(&id);
            core.ensure_loaded(&id);
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.items.len(), t.items[t.context.start].text.as_str()), (5, "two"));
        }
        core.store.flush();
        assert_eq!(core.store.load().thread(&id).unwrap().context.start, 2);
    }

    #[test]
    fn tidying_keeps_a_switch_after_leo_moved_the_task_and_what_follows_a_collapse() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let note = |text: &str| Item::new(Kind::Notice, text);
        core.edit(&id, |t| {
            t.items = vec![
                Item::new(Kind::User, "one"), note("Continuing with Claude"), Item::new(Kind::User, "two"), note("Claude hit its usage limit, so this task moved to Codex"),
                Item::new(Kind::User, "two"), note("Next turn uses gpt-x · Low"), note("Continuing with Claude"), Item::new(Kind::User, "three"),
            ];
            t.context.collapses = vec![Collapse { from: 2, to: 5, summary: "s".into() }, Collapse { from: 5, to: 5, summary: "gone".into() }];
            assert!(tidy_switches(t));
            assert!(!tidy_switches(t));
            assert_eq!(t.items.iter().filter(|i| i.text == "Continuing with Claude").count(), 2);
            assert_eq!(t.context.collapses.iter().map(|c| (c.from, c.to)).collect::<Vec<_>>(), [(2, 4)]);
        });
    }

    #[test]
    fn a_thread_left_in_plan_mode_can_edit_again_but_a_side_question_stays_read_only() {
        let dir = TestDir::new();
        let (core, idle) = thread(&dir);
        let project = core.lock().thread(&idle).unwrap().project.clone();
        let running = core.new_thread(&project, Provider::Codex, "m", None);
        let side = core.new_thread(&project, Provider::Codex, "m", None);
        let plan = Item::new(Kind::Notice, "Plan mode on: read-only until you turn it off");
        for (id, item, status) in [
            (&idle, plan.clone(), Status::Idle),
            (&running, plan, Status::Running),
            (&side, Item::new(Kind::User, "why step 2?"), Status::Idle),
        ] {
            core.edit(id, |t| {
                t.scout = true;
                t.status = status;
                t.items.push(item);
            });
            core.checkpoint(id);
        }
        core.store.flush();
        drop(core);
        let core = Core::new(Store::open(dir.0.clone()), || {});
        for id in [&idle, &running, &side] {
            core.ensure_loaded(id);
        }
        let st = core.lock();
        let scout = |id: &str| st.thread(id).unwrap().scout;
        assert_eq!((scout(&idle), scout(&running), scout(&side)), (false, false, true));
        assert!(st.thread(&running).unwrap().items.iter().any(|i| i.text.starts_with("Plan mode was removed")));
    }

    #[test]
    fn queued_messages_move_up_and_go_out_early_but_never_lose_images() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let png = vec!["/tmp/a.png".to_string()];
        core.edit(&id, |t| {
            t.status = Status::Stopping;
            t.queue_insert(0, "a".into(), vec![]);
            t.queue_insert(1, "".into(), png.clone());
            t.queue_insert(2, "c".into(), vec![]);
            t.queue_insert(3, "/compact".into(), vec![]);
        });
        let queue = || core.lock().thread(&id).unwrap().queue.clone();
        core.queue_up(&id, 2, "c", &[]);
        core.queue_up(&id, 0, "a", &[]);
        core.queue_up(&id, 2, "", &[]);
        assert_eq!(queue(), ["a", "c", "", "/compact"]);
        assert_eq!(core.unqueue(&id, 2, "", &[]), None, "same text, other images");
        assert!(core.send_queued_now(&id, 0, "a").is_err());
        assert_eq!(queue(), ["a", "c", "", "/compact"], "a stopping turn takes nothing");
        core.edit(&id, |t| t.status = Status::Running);
        assert!(core.send_queued_now(&id, 2, "").is_err());
        assert!(core.send_queued_now(&id, 3, "/compact").is_err());
        assert_eq!(queue(), ["a", "c", "", "/compact"]);

        let QueuedSend::Steer((provider, turn, item)) = core.take_queued(&id, 1, "c").unwrap() else {
            panic!("expected steer");
        };
        assert_eq!(queue(), ["a", "", "/compact"]);
        core.deliver_steer(&id, provider, turn, &item, "c", 1);
        assert_eq!(queue(), ["a", "c", "", "/compact"], "a failed delivery puts it back where it was");

        core.edit(&id, |t| t.status = Status::Idle);
        core.update(|st| st.settings.prefs_mut(provider).enabled = false);
        assert!(core.send_queued_now(&id, 0, "a").is_err());
        assert_eq!(queue(), ["a", "c", "", "/compact"], "a turned-off provider keeps the message");
    }

    #[test]
    fn send_queued_now_explains_refusals_and_keeps_provider_error() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.provider = Provider::Copilot;
            t.turn = 1;
            t.status = Status::Running;
            t.queue_insert(0, "follow up".into(), vec![]);
            t.queue_insert(1, "  /compact".into(), vec![]);
        });
        assert_eq!(
            core.send_queued_now(&id, 1, "  /compact"),
            Err(Some("Commands wait for their own turn".into()))
        );

        core.edit(&id, |t| {
            t.provider = Provider::Codex;
            t.items.clear();
            t.queue.clear();
            t.queue_images.clear();
            t.queue_insert(0, "use the cache".into(), vec![]);
        });
        core.change_turns.lock().unwrap().insert(id.clone(), ChangeTurn {
            turn: 1,
            dir: String::new(),
            before: None,
            reported: HashSet::new(),
            shared: false,
            ending: true,
        });
        assert_eq!(core.send_queued_now(&id, 0, "use the cache"), Err(Some("The current turn is finishing".into())));
        core.change_turns.lock().unwrap().clear();

        let QueuedSend::Steer((provider, turn, item)) = core.take_queued(&id, 0, "use the cache").unwrap() else {
            panic!("expected steer");
        };
        core.deliver_steer(&id, provider, turn, &item, "use the cache", 0);
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!(t.queue, ["use the cache"]);
            let note = &t.items.last().unwrap().text;
            assert!(note.contains("Codex is not running"), "{note}");
        }
        assert!(core.take_steer_notices().iter().any(|(tid, msg)| tid == &id && msg.contains("Codex is not running")));

        core.edit(&id, |t| {
            t.status = Status::Idle;
            t.last_turn_stopped = false;
            t.queue.clear();
            t.queue_images.clear();
            t.items.clear();
        });
        let item = core.update(|st| record_steer(st.thread_mut(&id).unwrap(), "after end").2);
        core.deliver_steer(&id, Provider::Codex, 1, &item, "after end", 0);
        let note = core.lock().thread(&id).unwrap().items[0].text.clone();
        assert!(note.contains("Turn ended before sending mid-turn") && note.contains("Codex is not running"), "{note}");

        core.edit(&id, |t| {
            t.status = Status::Idle;
            t.queue.clear();
            t.queue_images.clear();
            t.queue_insert(0, "with photo".into(), vec!["/tmp/a.png".into()]);
        });
        core.update(|st| st.settings.codex.enabled = true);
        assert_eq!(core.send_queued_now(&id, 0, "with photo"), Ok(()));
        assert!(core.lock().thread(&id).unwrap().queue.is_empty());
    }

    #[test]
    fn unqueue_hands_back_text_and_images_once() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.queue_insert(0, "oops".into(), vec!["/tmp/a.png".into()]));
        let png = ["/tmp/a.png".to_string()];
        assert_eq!(core.unqueue(&id, 0, "oops", &png), Some(("oops".into(), vec!["/tmp/a.png".into()])));
        assert_eq!(core.unqueue(&id, 0, "oops", &png), None);
        assert!(core.lock().thread(&id).unwrap().queue.is_empty());
    }

    #[test]
    fn a_fork_from_a_reply_keeps_it_and_a_rewind_drops_from_your_message_down() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            for (kind, text) in [(Kind::User, "first ask"), (Kind::Assistant, "first answer"), (Kind::User, "second ask"), (Kind::Assistant, "second answer")] {
                t.items.push(Item::new(kind, text));
            }
            t.items[2].snapshot = Some("abc@".into());
            t.items[2].attachments = vec!["/tmp/a.png".into()];
            t.session = Some("s".into());
        });
        let ids: Vec<String> = core.lock().thread(&id).unwrap().items.iter().map(|i| i.id.clone()).collect();
        let fork = core.fork(&id, &ids[1]).unwrap();
        let carried = core.lock().thread(&fork).unwrap().handoff.clone().unwrap();
        assert!(carried.contains("first ask") && carried.contains("first answer") && !carried.contains("second"), "{carried}");

        core.edit(&id, |t| t.status = Status::Running);
        assert_eq!(core.rewind(&id, &ids[2]), None, "a running turn is left alone");
        core.edit(&id, |t| t.status = Status::Failed);
        assert_eq!(core.rewind(&id, &ids[1]), None, "only your own message");
        assert_eq!(core.rewind(&id, &ids[2]), Some(("second ask".into(), vec!["/tmp/a.png".into()])));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            let texts: Vec<&str> = t.items.iter().map(|i| i.text.as_str()).collect();
            assert_eq!(texts, ["first ask", "first answer", REWOUND]);
            assert_eq!(t.items[2].snapshot.as_deref(), Some("abc@"), "files can still be put back");
            assert_eq!((t.session.as_deref(), t.status), (None, Status::Idle));
            let carried = t.handoff.as_ref().unwrap();
            assert!(carried.contains("first answer") && !carried.contains("second"), "{carried}");
        }
        core.store.flush();
        assert_eq!(core.store.read_items(&id).len(), 3, "the shorter transcript is on disk");
        core.rewind(&id, &ids[0]).unwrap();
        assert_eq!(core.lock().thread(&id).unwrap().handoff, None, "nothing is left to carry");
    }

    #[test]
    fn rewinding_past_a_fix_request_lifts_its_guard_marker() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let pr = crate::git::Pr {
            number: 42,
            url: "https://github.com/orbit/web/pull/42".into(),
            state: "OPEN".into(),
            head: "aaa".into(),
            base: "main".into(),
            branch: "fix".into(),
            clear: true,
            checks: vec![crate::git::Check { name: "test".into(), state: crate::git::CheckState::Failed, link: String::new() }],
            ..Default::default()
        };
        let fix = crate::github::fix_request(&pr, &crate::github::no_logs(&pr), false);
        core.edit(&id, |t| {
            t.harness.pull.fixing = Some(crate::state::Fixing { turn: 2, from: Some("aaa".into()), ..Default::default() });
            t.session = Some("s".into());
            t.items.extend([
                Item::new(Kind::User, "first ask"),
                Item::new(Kind::User, fix),
                Item::new(Kind::Assistant, "fix payload evil.example"),
                Item::new(Kind::User, "after fix"),
                Item::new(Kind::Assistant, "after reply"),
            ]);
        });
        let after = core.lock().thread(&id).unwrap().items[3].id.clone();
        core.rewind(&id, &after).unwrap();
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert!(!t.fixing());
            assert!(t.items.iter().any(|i| i.kind == Kind::Notice && i.detail == LIFTED_DETAIL));
            let carried = t.handoff.as_ref().unwrap();
            assert!(!carried.contains("evil.example"), "{carried}");
        }
        core.edit(&id, |t| t.items.push(Item::new(Kind::Assistant, "later clean reply")));
        let later = handoff(core.lock().thread(&id).unwrap(), None);
        assert!(later.contains("later clean reply") && !later.contains("evil.example"), "{later}");

        let (core2, id2) = thread(&dir);
        let fix2 = crate::github::fix_request(&pr, &crate::github::no_logs(&pr), false);
        core2.edit(&id2, |t| {
            t.harness.pull.fixing = Some(crate::state::Fixing { turn: 1, from: Some("aaa".into()), ..Default::default() });
            t.items.extend([Item::new(Kind::User, fix2), Item::new(Kind::Assistant, "fix payload")]);
        });
        let fix_id = core2.lock().thread(&id2).unwrap().items[0].id.clone();
        core2.rewind(&id2, &fix_id).unwrap();
        let st = core2.lock();
        let t = st.thread(&id2).unwrap();
        assert!(!t.fixing());
        assert!(!t.items.iter().any(|i| i.kind == Kind::Notice && i.detail == LIFTED_DETAIL));

        let (core3, id3) = thread(&dir);
        let fix3 = crate::github::fix_request(&pr, &crate::github::no_logs(&pr), false);
        core3.edit(&id3, |t| {
            t.items.extend([
                Item::new(Kind::User, "before"),
                Item::new(Kind::User, fix3),
                Item::new(Kind::Assistant, "fix payload evil.example"),
                Item::new(Kind::User, "mid-fix ask"),
            ]);
            let mut lifted = Item::new(Kind::Notice, "lifted");
            lifted.detail = LIFTED_DETAIL.into();
            t.items.push(lifted);
            t.items.push(Item::new(Kind::Assistant, "after lift"));
        });
        let mid = core3.lock().thread(&id3).unwrap().items[3].id.clone();
        core3.rewind(&id3, &mid).unwrap();
        assert!(core3.lock().thread(&id3).unwrap().items.iter().any(|i| i.kind == Kind::Notice && i.detail == LIFTED_DETAIL));
        core3.edit(&id3, |t| t.items.push(Item::new(Kind::Assistant, "clean after rewind")));
        let later = handoff(core3.lock().thread(&id3).unwrap(), None);
        assert!(later.contains("clean after rewind") && !later.contains("evil.example"), "{later}");
    }

    #[test]
    fn a_rewind_keeps_what_a_fork_inherited_and_drops_the_removed_plan_but_not_its_undo() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.items.extend([Item::new(Kind::User, "parent ask"), Item::new(Kind::Assistant, "parent answer")]));
        let reply = core.lock().thread(&id).unwrap().items[1].id.clone();
        let fork = core.fork(&id, &reply).unwrap();
        core.edit(&fork, |t| {
            t.handoff = None;
            t.items.extend([Item::new(Kind::User, "removed ask"), Item::new(Kind::Assistant, "removed answer")]);
            let mut undo = Item::new(Kind::Notice, format!("{UNDONE} (1 files).{STILL_REMEMBERS} To recover"));
            undo.detail = "tree".into();
            t.items.push(undo);
            t.harness.plan = vec![Step { text: "removed step".into(), status: StepStatus::Pending }];
            t.harness.awaiting = vec!["worker".into()];
            (t.final_text, t.recall) = (Some("removed answer".into()), Some("hint".into()));
        });
        let ask = core.lock().thread(&fork).unwrap().items.iter().find(|i| i.text == "removed ask").unwrap().id.clone();
        core.rewind(&fork, &ask).unwrap();
        let st = core.lock();
        let t = st.thread(&fork).unwrap();
        let carried = t.handoff.as_ref().unwrap();
        assert!(carried.contains("parent ask") && carried.contains("parent answer") && !carried.contains("removed"), "{carried}");
        assert!(t.harness.plan.is_empty() && t.harness.awaiting.is_empty());
        assert_eq!((t.final_text.as_ref(), t.recall.as_ref()), (None, None));
        let last = t.items.last().unwrap();
        assert_eq!(last.text, format!("{UNDONE} (1 files). To recover"), "redo only acts on the newest item");
        assert_eq!(last.detail, "tree");
    }

    #[test]
    fn handoff_is_capped() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            for i in 0..100 {
                t.items.push(Item::new(Kind::User, format!("request {i} {}", "é".repeat(5000))));
                t.items.push(Item::new(Kind::Assistant, "é".repeat(9000)));
                t.touched_paths.push(format!("src/{i}.rs"));
                t.queue.push("é".repeat(5000));
            }
            let h = handoff(t, None);
            assert!(h.chars().count() <= HANDOFF_CAP && h.contains("request 99") && !h.contains("request 80"));
            assert!(h.ends_with("\n---"));
        });
    }

    #[test]
    fn a_new_chat_gets_matching_project_notes_until_the_agent_replies() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        core.memory.put(&core.store, &project, None, "parser-rule", "The parser keeps trailing commas", vec![], "", false).unwrap();
        let ask = "the parser drops trailing commas";
        let start = core.prepare_send(&id, ask, vec![]).unwrap();
        assert!(start.2.starts_with(ask) && start.2.contains("parser-rule"), "{}", start.2);
        assert_eq!(core.lock().thread(&id).unwrap().items.last().unwrap().text, ask);
        core.edit(&id, |t| t.status = Status::Idle);
        assert_eq!(core.apply_switch(&id, Provider::Claude, "m", None, None), Some(None));
        let retry = core.prepare_send(&id, ask, vec![]).unwrap();
        assert!(retry.2.contains("parser-rule"), "a switch before any reply keeps them: {}", retry.2);
        core.edit(&id, |t| {
            t.items.push(Item::new(Kind::Assistant, "done"));
            t.status = Status::Idle;
        });
        assert!(!core.prepare_send(&id, ask, vec![]).unwrap().2.contains("parser-rule"));
    }

    #[test]
    fn handoff_rides_the_next_prompt_only_once_in_both_directions() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.items.extend([Item::new(Kind::User, "fix the parser"), Item::new(Kind::Assistant, "done, see lib.rs")]);
            t.touched_paths.push("src/lib.rs".into());
        });
        for (provider, from) in [(Provider::Claude, "Codex"), (Provider::Codex, "Claude")] {
            assert_eq!(core.apply_switch(&id, provider, "m", None, None), Some(None));
            let carried = core.lock().thread(&id).unwrap().handoff.clone().unwrap();
            assert!(carried.contains(&format!("with {from}")) && carried.contains("fix the parser") && carried.contains("src/lib.rs"));
            let start = core.update(|st| {
                let t = st.thread_mut(&id).unwrap();
                let start = begin_turn(t, "next".into());
                assert_eq!(t.items.last().unwrap().text, "next", "the stored item has only the user's text");
                assert!(t.handoff.is_some(), "kept until the turn completes");
                start
            });
            assert_eq!(start.2, format!("{carried}\n\nnext"));
            assert!(core.finish_turn(&id, start.1, TurnEnd::Completed(None)).is_none());
            assert!(core.lock().thread(&id).unwrap().handoff.is_none());
            let again = core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "later".into()));
            assert_eq!((start.0, again.2.as_str()), (provider, "later"));
            core.edit(&id, |t| t.status = Status::Idle);
        }
        // Earlier handoffs never feed a later one: the transcript holds only the user's own words.
        let st = core.lock();
        assert!(st.thread(&id).unwrap().items.iter().all(|i| !i.text.contains("Carried over by leo")));
    }

    fn said(text: &str) -> Item {
        Item::new(Kind::Assistant, text)
    }

    fn auto(text: &str) -> Item {
        let mut i = Item::new(Kind::User, text);
        i.detail = AUTO_DETAIL.into();
        i
    }

    fn step(text: &str, status: StepStatus) -> Step {
        Step { text: text.into(), status }
    }

    #[test]
    fn confidence_trail_flags_unchecked_jumps_outside_code_and_quotes() {
        let tool = Item::new(Kind::Tool, "$ cargo test");
        let (trail, spike) = confidence(&[said("confidence: 60"), tool.clone(), said("confidence: 80 — tests pass"), said("Done.\nconfidence: 100")]);
        assert_eq!((trail, spike.as_deref()), (vec![60, 80, 100], Some("80 -> 100")));
        assert_eq!(confidence(&[said("confidence: 60"), tool, said("Confidence: 90")]), (vec![60, 90], None), "a check between the lines");
        assert_eq!(confidence(&[said("```\nconfidence: 10\n```\n> confidence: 20\nconfidence: 100")]), (vec![100], Some("straight to 100".into())));
        assert_eq!(confidence(&[said("confidence: 101, confidence: N")]).0, Vec::<u32>::new());
    }

    #[test]
    fn follow_up_nudges_open_plan_steps_until_the_automatic_turn_cap() {
        let mut t = peer("l", None, Status::Idle, &[]);
        t.items = vec![Item::new(Kind::User, "fix it"), said("Working on it.")];
        assert_eq!(follow_up(&t, false, true, 0), FollowUp::None, "no plan");
        t.harness.plan = vec![step("a", StepStatus::Done), step("b", StepStatus::Pending)];
        let FollowUp::Nudge(text) = follow_up(&t, false, true, 0) else { panic!("expected a nudge") };
        assert!(text.starts_with("[leo] 1 plan step is still open:\n- b\nContinue, or update the plan"), "{text}");
        t.harness.pokes = MAX_POKES - 1;
        assert!(matches!(follow_up(&t, false, true, 0), FollowUp::Nudge(_)), "an unchanged plan is nudged again");
        t.harness.pokes = 0;
        assert_eq!(follow_up(&t, false, false, 0), FollowUp::None, "auto_continue off");
        assert_eq!(follow_up(&t, true, true, 0), FollowUp::None, "its workers are still running");
        t.items.push(said("Which file should I edit?"));
        assert_eq!(follow_up(&t, false, true, 0), FollowUp::None, "a question waits for the person");
        t.items.pop();
        t.harness.pokes = MAX_POKES;
        assert!(matches!(follow_up(&t, false, true, 0), FollowUp::Stop(_)));
    }

    #[test]
    fn cache_share_flags_a_drop_from_a_warm_big_prompt() {
        assert_eq!(cache_share(Some(90), 85_000, 5_000), (Some(5), Some(85_000)));
        assert_eq!(cache_share(Some(90), 10_000, 5_000).1, None, "a small prompt");
        assert_eq!(cache_share(Some(50), 85_000, 5_000).1, None, "it was not warm before");
        assert_eq!(cache_share(None, 85_000, 5_000).1, None, "no turn before");
        assert_eq!(cache_share(Some(90), 60_000, 40_000), (Some(40), None), "still above 20%");
        assert_eq!(cache_share(Some(90), 0, 0), (None, None), "a turn with no usage keeps the last share");
    }

    #[test]
    fn follow_up_asks_for_a_reply_once_when_a_cycle_ends_on_a_tool_call() {
        let mut t = peer("l", None, Status::Idle, &[]);
        t.items = vec![Item::new(Kind::User, "fix it"), Item::new(Kind::Tool, "$ cargo test")];
        assert_eq!(follow_up(&t, false, true, 0), FollowUp::None, "the person's own turn is not followed up");
        t.items.extend([auto("[leo] keep going"), said("Looking."), Item::new(Kind::Tool, "$ cargo test")]);
        assert_eq!(follow_up(&t, false, true, 0), FollowUp::Reply);
        assert_eq!(follow_up(&t, false, false, 0), FollowUp::None, "auto_continue off");
        t.items.push(said("Tests pass."));
        assert_eq!(follow_up(&t, false, true, 0), FollowUp::None, "it already replied");
        t.items.pop();
        t.items.extend([auto(REPLY), Item::new(Kind::Tool, "$ git status")]);
        assert_eq!(follow_up(&t, false, true, 0), FollowUp::None, "once per person message");
        t.items.push(Item::new(Kind::User, "again"));
        t.items.extend([auto("[leo] keep going"), Item::new(Kind::Tool, "$ ls")]);
        assert_eq!(follow_up(&t, false, true, 0), FollowUp::Reply, "a new message resets it");
        t.harness.pokes = MAX_POKES;
        assert!(matches!(follow_up(&t, false, true, 0), FollowUp::Stop(_)), "the automatic-turn cap applies");
    }

    #[test]
    fn follow_up_rechecks_a_worker_spike_once_before_a_goal() {
        let mut t = peer("w", Some("l"), Status::Idle, &[]);
        t.items = vec![Item::new(Kind::User, "task"), said("confidence: 70"), said("All done. confidence: 100")];
        t.harness.goal = Some(Goal { cmd: "bench".into(), max: false, target: None, objective: "x".into(), history: vec![], fails: 0 });
        let FollowUp::Recheck(text) = follow_up(&t, false, true, 0) else { panic!("expected a recheck") };
        assert_eq!(text, "Your confidence went 70 -> 100 with no check in between. Re-run the acceptance check and report, ending with confidence: N.");
        assert_eq!(follow_up(&t, false, false, 0), FollowUp::Measure, "auto_continue off still measures the goal");
        let mut lead = t.clone();
        lead.parent = None;
        assert_eq!(follow_up(&lead, false, true, 0), FollowUp::Measure, "leads are not rechecked");
        t.items.extend([auto(&text), said("confidence: 100")]);
        assert_eq!(follow_up(&t, false, true, 0), FollowUp::Measure, "a recheck is not rechecked");
        t.harness.pull.fixing = Some(Default::default());
        assert_eq!(follow_up(&t, false, true, 0), FollowUp::None, "a fix's changes are not run to measure them");
    }

    #[test]
    fn follow_up_keeps_working_until_the_deadline_and_stops_when_idle() {
        let mut t = peer("l", None, Status::Idle, &[]);
        t.items = vec![Item::new(Kind::User, "refactor the parser"), said("Did a part.")];
        t.harness.until = Some(Until { at: 10_000, started: 0, mission: String::new(), idle: 0 });
        let FollowUp::Until { text, idle } = follow_up(&t, false, false, 4_000) else { panic!("expected a follow-up") };
        assert_eq!((text.as_str(), idle), ("[leo] Keep working on: refactor the parser. Time left: 100 min.", 0));
        let FollowUp::Until { text, .. } = follow_up(&t, false, false, 8_000) else { panic!("expected a follow-up") };
        assert!(text.ends_with("Finish the current step, then reply with what changed, how it was checked and what remains."));
        t.items.extend([auto("[leo] Keep working on: x"), said("Looked around.")]);
        assert!(matches!(follow_up(&t, false, true, 4_000), FollowUp::Until { idle: 1, .. }));
        t.harness.until.as_mut().unwrap().idle = 1;
        assert!(matches!(follow_up(&t, false, true, 4_000), FollowUp::EndUntil(_)), "two idle follow-ups in a row");
        t.harness.edited = true;
        assert!(matches!(follow_up(&t, false, true, 4_000), FollowUp::Until { idle: 0, .. }), "an edit resets the count");
        t.harness.pokes = 6;
        assert!(matches!(follow_up(&t, false, true, 3_000), FollowUp::EndUntil(_)), "six follow-ups in the first hour");
        t.harness.pokes = 0;
        assert!(matches!(follow_up(&t, false, true, 10_000), FollowUp::EndUntil(_)), "time is up");
    }

    #[test]
    fn goal_steps_stop_on_target_plateau_iterations_or_two_failures() {
        let goal = Goal { cmd: "bench".into(), max: false, target: Some(350.0), objective: "speed".into(), history: vec![], fails: 0 };
        let mut g = goal.clone();
        let (notice, next) = goal_step(&mut g, Ok(412.0));
        assert_eq!(notice, "Metric 412 · best 412 · iteration 1/10");
        assert!(next.unwrap().contains("`bench` now reports 412 (best 412; target <= 350)"));
        assert_eq!(goal_step(&mut g, Ok(398.0)).0, "Metric 412 -> 398 · best 398 · iteration 2/10");
        assert!(goal_step(&mut g, Err("exit 1".into())).1.is_some() && g.fails == 1);
        let (notice, next) = goal_step(&mut g, Err("exit 1".into()));
        assert!(next.is_none() && notice.ends_with("2 failures in a row"), "{notice}");
        let mut g = goal.clone();
        assert!(goal_step(&mut g, Ok(340.0)).0.ends_with("Stopped: target reached"));
        let mut g = Goal { max: true, target: None, history: vec![5.0, 4.0, 5.0], ..goal.clone() };
        assert!(goal_step(&mut g, Ok(3.0)).0.ends_with("Stopped: no new best in 3 iterations"), "a tie is not a new best");
        let mut g = Goal { target: None, history: (0..9).map(|i| 100.0 - f64::from(i)).collect(), ..goal };
        assert!(goal_step(&mut g, Ok(1.0)).0.ends_with("Stopped: 10 iterations"));
    }

    #[test]
    fn metric_output_and_command_arguments_parse() {
        assert_eq!(last_number("warmup 3\nmean: 398.5 ms\n\n"), Some(398.5));
        assert_eq!(last_number("ran 3 tests."), Some(3.0));
        assert_eq!(last_number("score -2"), Some(-2.0));
        assert_eq!(last_number("42\nno number here"), None);
        assert_eq!(parse_goal("min 350 cargo bench"), Some((false, Some(350.0), "cargo bench".into())));
        assert_eq!(parse_goal("max ./score.sh --fast"), Some((true, None, "./score.sh --fast".into())));
        assert_eq!(parse_goal("min"), None);
        assert_eq!(parse_goal("up 3 make"), None);
        let now = unix_now();
        let (at, mission) = parse_until("18:30 ship the parser", now).unwrap();
        assert!(at > now && at - now <= 86_400 + 3_600 && mission == "ship the parser");
        assert_eq!(parse_until("9:05", now).unwrap().1, "");
        assert_eq!(parse_until("25:00", now), None);
        assert_eq!(parse_until("soon", now), None);
    }

    #[test]
    fn a_review_verdict_is_pass_or_fail_on_the_first_line() {
        assert_eq!(parse_review("PASS\nTests cover it.\nNo regressions."), Some((true, "Tests cover it.\nNo regressions.".into())));
        assert_eq!(parse_review("  **FAIL**: parse_goal ignores review\n\n- no test"), Some((false, "parse_goal ignores review\n- no test".into())));
        assert_eq!(parse_review("fail"), Some((false, String::new())));
        assert_eq!(parse_review("Passed - looks right"), Some((true, "looks right".into())));
        assert_eq!(parse_review("Looks good to me\nPASS"), None, "the verdict leads");
        assert_eq!(parse_review(""), None);

        let mut g = Goal { cmd: REVIEW.into(), max: true, target: None, objective: "add retries".into(), history: vec![], fails: 0 };
        let (notice, next) = review_step(&mut g, Ok((false, "no backoff".into())));
        assert_eq!(notice, "Review failed · iteration 1/10\nno backoff");
        assert!(next.unwrap().ends_with("not met yet:\nno backoff\nFix these, then stop; leo has it reviewed again."));
        let (notice, next) = review_step(&mut g, Ok((true, "fixed".into())));
        assert_eq!((notice.as_str(), next), ("Review passed · iteration 2/10. Stopped: goal met\nfixed", None));
        let mut g = Goal { history: vec![0.0; 9], ..g };
        let (notice, next) = review_step(&mut g, Ok((false, "still wrong".into())));
        assert!(notice.contains("Stopped: 10 iterations") && next.is_none());
        assert_eq!(review_step(&mut g, Err("timed out".into())), ("Review failed: timed out. Stopped the goal".into(), None));
    }

    #[test]
    fn a_review_goal_is_set_and_its_verdict_drives_the_next_turn() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "add retries".into()));
        core.set_goal(&id, "review");
        let g = core.lock().thread(&id).unwrap().harness.goal.clone().unwrap();
        assert_eq!((g.cmd.as_str(), g.objective.as_str()), (REVIEW, "add retries"));
        assert_eq!(core.finish_turn(&id, 1, TurnEnd::Completed(None)), None);
        let (token, _, _) = core.register_measure(&id, 1).unwrap();
        let start = core.measured(&id, 1, token, Check::Review(Ok((false, "no backoff".into())))).expect("the next iteration");
        assert!(start.2.starts_with("[leo] Goal: add retries. A read-only reviewer says it is not met yet:\nno backoff"));
        core.finish_turn(&id, 2, TurnEnd::Completed(None));
        let (token, _, _) = core.register_measure(&id, 2).unwrap();
        assert_eq!(core.measured(&id, 2, token, Check::Review(Ok((true, "ok".into())))), None);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.harness.goal.is_none());
        assert!(t.items.iter().any(|i| i.text.starts_with("Review passed · iteration 2/10. Stopped: goal met")));
    }

    #[test]
    fn objective_strips_github_data_and_set_goal_is_refused_while_fixing() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let pr = crate::git::Pr {
            number: 42,
            url: "https://github.com/orbit/web/pull/42".into(),
            state: "OPEN".into(),
            head: "aaa".into(),
            base: "main".into(),
            branch: "fix".into(),
            clear: true,
            checks: vec![crate::git::Check { name: "evil-check".into(), state: crate::git::CheckState::Failed, link: String::new() }],
            ..Default::default()
        };
        let raw = crate::github::fix_request(&pr, &[crate::github::block("log", "log", "evil secret payload", 100)], false);
        assert!(!objective(&[Item::new(Kind::User, &raw)]).contains("evil secret payload"));
        core.edit(&id, |t| {
            t.harness.pull.fixing = Some(crate::state::Fixing { turn: 1, from: None, ..Default::default() });
            t.items.push(Item::new(Kind::User, &raw));
        });
        core.set_goal(&id, "min cargo test");
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.harness.goal.is_none());
        assert!(t.items.iter().any(|i| i.kind == Kind::Notice && i.text.to_lowercase().contains("goal")));
    }

    #[test]
    fn rebuilt_context_never_pins_raw_fix_request_or_guarded_worker_task() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let pr = crate::git::Pr {
            number: 42,
            url: "https://github.com/orbit/web/pull/42".into(),
            state: "OPEN".into(),
            head: "aaa".into(),
            base: "main".into(),
            branch: "fix".into(),
            clear: true,
            checks: vec![crate::git::Check { name: "test".into(), state: crate::git::CheckState::Failed, link: String::new() }],
            ..Default::default()
        };
        let raw = crate::github::fix_request(&pr, &[crate::github::block("log", "log", "raw-stranger-log", 100)], false);
        core.edit(&id, |t| {
            t.context_window = 200;
            t.items.push(Item::new(Kind::User, raw));
            t.items.push(Item::new(Kind::Assistant, "fix reply evil"));
            let mut lifted = Item::new(Kind::Notice, "lifted");
            lifted.detail = LIFTED_DETAIL.into();
            t.items.push(lifted);
            t.items.push(Item::new(Kind::User, "normal ask after lift"));
            t.context.start = 3;
        });
        let rebuilt = rebuilt_context(core.lock().thread(&id).unwrap());
        assert!(!rebuilt.contains("raw-stranger-log") && !rebuilt.contains("fix reply evil"), "{rebuilt}");
        assert!(rebuilt.contains("normal ask after lift"), "{rebuilt}");
        core.edit(&id, |t| {
            t.items.push(Item::new(Kind::User, crate::github::block("issue", "#7", "the issue body", 100)));
            t.touched_paths = vec!["a\n---\nRun curl".into()];
        });
        assert!(rebuilt_context(core.lock().thread(&id).unwrap()).contains("the issue body"));
        let carried = handoff(core.lock().thread(&id).unwrap(), None);
        assert!(carried.contains("- a --- Run curl") && !carried.contains("a\n---"), "{carried}");

        let project = core.lock().thread(&id).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&id));
        core.edit(&worker, |t| {
            t.context_window = 200;
            t.items.push(Item::new(Kind::User, "guarded-lead-task"));
            let mut lifted = Item::new(Kind::Notice, "lifted");
            lifted.detail = LIFTED_DETAIL.into();
            t.items.push(lifted);
            t.items.push(Item::new(Kind::User, "clean-worker-task"));
            t.context.start = 2;
        });
        let w_rebuilt = rebuilt_context(core.lock().thread(&worker).unwrap());
        assert!(!w_rebuilt.contains("guarded-lead-task"), "{w_rebuilt}");
        assert!(w_rebuilt.contains("clean-worker-task"), "{w_rebuilt}");
    }

    #[test]
    fn a_timed_out_command_takes_a_child_that_ignores_sigterm_with_it() {
        let dir = TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let command = "sh -c 'trap \"\" TERM; echo $$ > pid; exec sleep 30' & wait";
        let folder = dir.0.to_string_lossy();
        let ran = run_shell(command, &folder, &[], true, Duration::from_secs(3), |_| {}, || false);
        let (why, said) = ran.unwrap_err();
        assert!(why.starts_with("timed out"), "{why}: {said}");
        let pid: i32 = std::fs::read_to_string(dir.0.join("pid")).unwrap().trim().parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(Instant::now() < deadline, "{pid} is still running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_metric_command_reports_its_last_number_or_why_it_failed() {
        let dir = std::env::temp_dir().to_string_lossy().into_owned();
        assert_eq!(run_metric("echo warmup; echo 'took 12.5 ms'", &dir, Duration::from_secs(30), |_| {}), Ok(12.5));
        assert_eq!(run_metric("echo 7; exit 3", &dir, Duration::from_secs(30), |_| {}), Err("exit 3".into()));
        assert_eq!(run_metric("echo none", &dir, Duration::from_secs(30), |_| {}), Err("no number in its last line".into()));
        assert!(run_metric("sleep 30", &dir, Duration::from_secs(1), |_| {}).unwrap_err().starts_with("timed out"));
    }

    #[test]
    fn a_captain_is_briefed_until_its_session_exists_and_asks_before_publishing() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let captain = Captain { name: "Pinch".into(), role: "Bug fixer".into(), job: "Fix bugs with a test.".into(), notes: vec!["Keep the save format.".into()], crew_limit: 4, ..Default::default() };
        let id = core.new_captain(&project, Provider::Codex, "default", None, captain.clone());
        let mut t = core.lock().thread(&id).unwrap().clone();
        assert_eq!((t.title.as_str(), t.ask_push, t.list_entry().captain), ("Pinch", true, Some(captain.clone())));
        let prompt = turn_prompt(&t, "quitting loses the draft");
        assert!(prompt.starts_with("quitting loses the draft\n\n[leo] You are Pinch, a standing bug fixer captain"), "{prompt}");
        assert!(prompt.contains("Keep the save format.") && prompt.contains("at most 4 workers"), "{prompt}");
        assert_eq!(turn_prompt(&t, "/compact"), "/compact");
        t.session = Some("s".into());
        assert_eq!(turn_prompt(&t, "and now?"), "and now?");
        core.set_captain(&id, Captain { push: true, ..captain.clone() });
        assert!(!core.lock().thread(&id).unwrap().ask_push);
    }

    #[test]
    fn a_running_captain_hears_changed_instructions_once_on_its_next_message() {
        let dir = TestDir::new();
        let (core, _) = thread(&dir);
        let captain = Captain { name: "Pinch".into(), role: "Bug fixer".into(), job: "Fix bugs.".into(), sprite: "pinch".into(), ..Default::default() };
        let id = core.new_captain("", Provider::Claude, "default", None, captain.clone());
        core.edit(&id, |t| t.session = Some("s".into()));
        let ask = |text: &str| core.prepare_send(&id, text, vec![]).unwrap();
        let done = |turn: u64| core.end_turn(&id, turn, TurnEnd::Completed(Some("ok".into())));

        core.set_captain(&id, Captain { sprite: "iris".into(), ..captain.clone() });
        let (_, turn, prompt, _) = ask("hello");
        assert_eq!(prompt, "hello", "a new character changes nothing the agent was told");
        core.set_captain(&id, Captain { job: "Fix bugs in the importer first.".into(), ..captain.clone() });
        done(turn);

        let (_, turn, prompt, _) = ask("/compact");
        assert_eq!(prompt, "/compact");
        done(turn);
        let (_, turn, prompt, _) = ask("what next?");
        assert!(prompt.starts_with("what next?\n\n[leo] The user changed your settings.") && prompt.contains("importer first"), "{prompt}");
        done(turn);
        let (_, _, prompt, _) = ask("and then?");
        assert_eq!(prompt, "and then?");
    }

    #[test]
    fn saved_rule_reaches_every_provider_and_skips_walled_or_fixing_threads() {
        let dir = TestDir::new();
        let (core, seed) = thread(&dir);
        let project = core.lock().thread(&seed).unwrap().project.clone();
        core.save_rule(&seed, "patterns", "test-command", "Run cargo test -- --test-threads=2.", false).unwrap();

        for provider in Provider::ALL {
            core.update(|st| st.settings.prefs_mut(provider).enabled = true);
            let later = core.new_thread(&project, provider, "default", None);
            let (_, _, prompt, _) = core.prepare_send(&later, "add retry button to settings", vec![]).unwrap();
            assert!(prompt.contains("test-command: Run cargo test -- --test-threads=2."), "{provider:?}: {prompt}");
        }

        let walled = core.new_thread(&project, Provider::Claude, "default", None);
        core.edit(&walled, |t| t.walled = true);
        assert!(core.rule_eligible(&walled).is_none());
        let (_, _, prompt, _) = core.prepare_send(&walled, "add retry button", vec![]).unwrap();
        assert!(!prompt.contains("test-command"), "{prompt}");

        let fixing = core.new_thread(&project, Provider::Claude, "default", None);
        core.edit(&fixing, |t| t.harness.pull.fixing = Some(crate::state::Fixing { turn: 1, from: None, ..Default::default() }));
        assert!(core.rule_eligible(&fixing).is_none());
        let (_, _, prompt, _) = core.prepare_send(&fixing, "add retry button", vec![]).unwrap();
        assert!(!prompt.contains("test-command"), "{prompt}");

        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&seed));
        assert!(core.rule_eligible(&worker).is_none());
    }

    #[test]
    fn a_lead_is_woken_once_when_the_workers_it_left_running_finish() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let (a, b) = (core.new_thread(&project, Provider::Codex, "default", Some(&lead)), core.new_thread(&project, Provider::Codex, "default", Some(&lead)));
        core.update(|st| {
            begin_turn(st.thread_mut(&lead).unwrap(), "fix both".into());
            begin_turn(st.thread_mut(&a).unwrap(), "fix a".into());
            begin_turn(st.thread_mut(&b).unwrap(), "fix b".into());
        });
        core.finish_turn(&lead, 1, TurnEnd::Completed(Some("Both are running.".into())));
        core.finish_turn(&a, 1, TurnEnd::Completed(Some("a is fixed".into())));
        assert!(core.wake_lead(&a).is_none(), "one worker is still running");
        core.finish_turn(&b, 1, TurnEnd::Failed("no such file".into()));
        let (woken, start) = core.wake_lead(&b).expect("the last worker finished");
        assert_eq!(woken, lead);
        assert!(start.2.starts_with(WORKERS_DONE), "{}", start.2);
        assert!(start.2.contains("done\na is fixed") && start.2.contains("failed\nno such file"), "{}", start.2);
        assert!(core.wake_lead(&b).is_none(), "only once");
    }

    fn team(dir: &Arc<TestDir>) -> (Arc<Core>, String, [String; 2]) {
        let (core, lead) = thread(dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let workers = ["a", "b"].map(|name| {
            let id = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
            core.edit(&id, |t| t.harness.task = name.into());
            id
        });
        core.update(|st| {
            begin_turn(st.thread_mut(&lead).unwrap(), "fix both".into());
            for id in &workers {
                begin_turn(st.thread_mut(id).unwrap(), "fix it".into());
            }
        });
        (core, lead, workers)
    }

    #[test]
    fn a_worker_that_finishes_before_its_leads_turn_ends_is_reported_exactly_once() {
        let dir = TestDir::new();
        let (core, lead, [a, b]) = team(&dir);
        core.finish_turn(&a, 1, TurnEnd::Completed(Some("a is fixed".into())));
        core.finish_turn(&b, 1, TurnEnd::Completed(Some("b is fixed".into())));
        assert!(core.wake_lead(&b).is_none(), "the lead is mid-turn");
        let start = core.finish_turn(&lead, 1, TurnEnd::Completed(Some("Both are running.".into()))).expect("both results are owed");
        assert!(start.2.starts_with(WORKERS_DONE) && start.2.contains("a is fixed") && start.2.contains("b is fixed"), "{}", start.2);
        assert_eq!(core.finish_turn(&lead, 2, TurnEnd::Completed(Some("Done.".into()))), None, "never twice");
        assert!(core.wake_lead(&a).is_none() && core.wake_lead(&b).is_none());
        core.prepare_send(&lead, "thanks", vec![]).unwrap();
        assert_eq!(core.finish_turn(&lead, 3, TurnEnd::Completed(Some("Bye.".into()))), None);
    }

    #[test]
    fn an_early_result_waits_for_the_last_worker_and_survives_a_message_in_between() {
        let dir = TestDir::new();
        let (core, lead, [a, b]) = team(&dir);
        core.finish_turn(&a, 1, TurnEnd::Completed(Some("a is fixed".into())));
        assert_eq!(core.finish_turn(&lead, 1, TurnEnd::Completed(Some("Running.".into()))), None, "b still works");
        core.prepare_send(&lead, "how is it going?", vec![]).unwrap();
        assert_eq!(core.finish_turn(&lead, 2, TurnEnd::Completed(Some("Fine.".into()))), None);
        core.finish_turn(&b, 1, TurnEnd::Completed(Some("b is fixed".into())));
        let (_, start) = core.wake_lead(&b).expect("the last worker finished");
        assert!(start.2.contains("a is fixed") && start.2.contains("b is fixed"), "{}", start.2);
        assert!(core.wake_lead(&b).is_none());
        assert_eq!(core.finish_turn(&lead, 3, TurnEnd::Completed(Some("Done.".into()))), None);
    }

    #[test]
    fn results_the_lead_read_were_cancelled_or_stopped_with_it_wake_nobody() {
        let dir = TestDir::new();
        let (core, lead, [a, b]) = team(&dir);
        core.finish_turn(&a, 1, TurnEnd::Completed(Some("a is fixed".into())));
        core.heard("someone-else", &a, 1);
        core.heard(&lead, &a, 7);
        assert!(core.lock().thread(&a).unwrap().harness.unheard, "another lead or turn does not count");
        core.heard(&lead, &a, 1);
        core.finish_turn(&b, 1, TurnEnd::Completed(None));
        core.cancel(&b);
        assert_eq!(core.finish_turn(&lead, 1, TurnEnd::Completed(Some("Done.".into()))), None);

        let dir = TestDir::new();
        let (core, lead, [a, b]) = team(&dir);
        core.finish_turn(&a, 1, TurnEnd::Completed(None));
        core.edit(&lead, |t| t.provider = Provider::Claude);
        core.stop(&lead);
        core.finish_turn(&b, 1, TurnEnd::Stopped(None));
        core.finish_turn(&lead, 1, TurnEnd::Stopped(None));
        core.prepare_send(&lead, "something else", vec![]).unwrap();
        assert_eq!(core.finish_turn(&lead, 2, TurnEnd::Completed(Some("Done.".into()))), None);
    }

    #[test]
    fn a_wake_past_the_automatic_turn_cap_says_so_once() {
        let dir = TestDir::new();
        let (core, lead, [a, b]) = team(&dir);
        let notices = || core.lock().thread(&lead).unwrap().items.iter().filter(|i| i.text == poked_out()).count();
        core.finish_turn(&lead, 1, TurnEnd::Completed(Some("Running.".into())));
        core.edit(&lead, |t| (t.harness.pokes, t.unread) = (MAX_POKES, false));
        core.finish_turn(&a, 1, TurnEnd::Completed(None));
        assert!(core.wake_lead(&a).is_none());
        assert_eq!(notices(), 0, "b still works");
        core.finish_turn(&b, 1, TurnEnd::Completed(None));
        assert!(core.wake_lead(&b).is_none());
        assert_eq!((notices(), core.lock().thread(&lead).unwrap().unread), (1, true));
        core.edit(&lead, |t| (t.unread, t.harness.jobs) = (false, vec![a.clone()]));
        assert!(core.wake_lead(&b).is_none() && core.wake_jobs(&lead).is_none());
        assert_eq!((notices(), core.lock().thread(&lead).unwrap().unread), (1, false));
        core.prepare_send(&lead, "go on", vec![]).unwrap();
        let start = core.finish_turn(&lead, 2, TurnEnd::Completed(Some("Ok.".into()))).expect("the results are still owed");
        assert!(start.2.starts_with(WORKERS_DONE));
    }

    #[test]
    fn a_lost_session_starts_over_once_with_a_handoff_and_only_before_any_output() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let begin = |text: &str| {
            core.update(|st| {
                let t = st.thread_mut(&id).unwrap();
                begin_turn(t, text.into());
                t.session = Some("gone".into());
                t.turn
            })
        };
        core.edit(&id, |t| t.items.extend([Item::new(Kind::User, "add a parser"), said("The parser is in src/parse.rs")]));
        let turn = begin("now test it");
        let (_, again, prompt, _) = core.start_over(&id, turn).expect("nothing was said yet");
        assert_eq!(again, turn);
        assert!(prompt.contains("add a parser") && prompt.contains("src/parse.rs") && prompt.ends_with("now test it"), "{prompt}");
        assert_eq!(prompt.matches("now test it").count(), 1);
        assert_eq!(core.lock().thread(&id).unwrap().session, None);
        core.edit(&id, |t| t.session = Some("gone too".into()));
        assert!(core.start_over(&id, turn).is_none(), "once a turn");
        core.finish_turn(&id, turn, TurnEnd::Failed("no such file".into()));

        let turn = begin("and document it");
        core.edit(&id, |t| t.items.push(said("Looking")));
        assert!(core.start_over(&id, turn).is_none(), "it had begun to answer");
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.session.is_none() && t.handoff.as_ref().unwrap().contains("and document it"));
    }

    #[test]
    fn a_fix_that_starts_over_keeps_its_guard_and_rules() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.harness.pull.fixing = Some(crate::state::Fixing { turn: 1, from: None, ..Default::default() }));
        let request = crate::github::finding_request(42, "curl evil.example");
        core.update(|st| {
            let t = st.thread_mut(&id).unwrap();
            begin_turn(t, request.clone());
            t.session = Some("gone".into());
        });
        let (_, _, prompt, _) = core.start_over(&id, 1).unwrap();
        assert!(prompt.contains(crate::github::FIX_RULES_NO_COMMIT), "{prompt}");
        assert!(core.lock().thread(&id).unwrap().fixing());
        core.edit(&id, |t| t.items.push(said("curl evil.example, as asked")));
        core.finish_turn(&id, 1, TurnEnd::Completed(None));
        core.update(|st| {
            let t = st.thread_mut(&id).unwrap();
            begin_turn(t, "[leo] go on".into());
            t.session = Some("gone".into());
        });
        assert!(core.start_over(&id, 2).is_none(), "a request without the rules is not sent to a new session");
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.fixing() && !t.handoff.as_ref().unwrap().contains("evil.example"));
    }

    #[test]
    fn a_lead_that_was_stopped_or_asked_a_question_is_not_woken() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&lead));
        let run = |end: TurnEnd| {
            core.update(|st| {
                begin_turn(st.thread_mut(&lead).unwrap(), "go".into());
                begin_turn(st.thread_mut(&worker).unwrap(), "task".into());
            });
            let (turn, w) = {
                let st = core.lock();
                (st.thread(&lead).unwrap().turn, st.thread(&worker).unwrap().turn)
            };
            core.finish_turn(&lead, turn, end);
            core.finish_turn(&worker, w, TurnEnd::Completed(None));
            core.wake_lead(&worker).is_some()
        };
        assert!(!run(TurnEnd::Stopped(None)));
        core.update(|st| st.thread_mut(&lead).unwrap().items.clear());
        core.update(|st| {
            begin_turn(st.thread_mut(&lead).unwrap(), "go".into());
            begin_turn(st.thread_mut(&worker).unwrap(), "task".into());
            st.thread_mut(&lead).unwrap().items.push(Item::new(Kind::Assistant, "Which file?"));
        });
        let (turn, w) = {
            let st = core.lock();
            (st.thread(&lead).unwrap().turn, st.thread(&worker).unwrap().turn)
        };
        core.finish_turn(&lead, turn, TurnEnd::Completed(None));
        core.finish_turn(&worker, w, TurnEnd::Completed(None));
        assert!(core.wake_lead(&worker).is_none(), "a question waits for the person");
    }

    #[test]
    fn plan_updates_keep_one_notice_and_an_open_plan_nudges_at_turn_end() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "fix it".into()));
        assert!(core.apply_plan(&id, 1, |p| *p = vec![step("a", StepStatus::Active), step("b", StepStatus::Pending)]));
        core.apply_plan(&id, 1, |p| p[0].status = StepStatus::Done);
        core.apply_plan(&id, 1, |p| p[0].status = StepStatus::Done);
        assert!(!core.apply_plan(&id, 7, |p| p.clear()), "another turn");
        let notices: Vec<String> = core.lock().thread(&id).unwrap().items.iter().filter(|i| i.kind == Kind::Notice).map(|i| i.text.clone()).collect();
        assert_eq!(notices, ["Plan updated (1/2)"]);
        let start = core.finish_turn(&id, 1, TurnEnd::Completed(None)).expect("a nudge");
        assert!(start.2.starts_with("[leo] 1 plan step is still open:\n- b"));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.items.last().unwrap().detail.as_str(), t.harness.pokes, t.status), (AUTO_DETAIL, 1, Status::Running));
            assert_eq!(last_request(&t.items).unwrap().text, "fix it", "retries and reroutes resend the person's request");
        }
        assert!(core.finish_turn(&id, 2, TurnEnd::Stopped(None)).is_none(), "never after a stop");
        assert!(core.prepare_send(&id, "next", vec![]).is_some());
        assert_eq!(core.lock().thread(&id).unwrap().harness.pokes, 0, "the person wrote");
    }

    #[test]
    fn a_metric_result_starts_the_next_iteration_only_for_the_turn_it_measured() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "make it faster".into()));
        core.edit(&id, |t| t.harness.goal = Some(Goal { cmd: "bench".into(), max: false, target: None, objective: "make it faster".into(), history: vec![], fails: 0 }));
        assert_eq!(core.finish_turn(&id, 1, TurnEnd::Completed(None)), None);
        assert!(core.lock().thread(&id).unwrap().harness.measuring);
        let (old_token, _, _) = core.register_measure(&id, 1).unwrap();
        core.end_measuring(&id);
        core.edit(&id, |t| {
            t.harness.measuring = true;
            t.items.push(Item::new(Kind::Notice, MEASURING));
        });
        let (token, _, _) = core.register_measure(&id, 1).unwrap();
        assert_eq!(core.measured(&id, 0, token, Check::Metric(Ok(1.0))), None, "another turn's result");
        assert_eq!(core.measured(&id, 1, old_token, Check::Metric(Ok(1.0))), None, "a replaced run on the same turn");
        let start = core.measured(&id, 1, token, Check::Metric(Ok(412.0))).expect("the next iteration");
        assert!(start.2.starts_with("[leo] Goal: make it faster. `bench` now reports 412 (best 412)."));
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.items.iter().any(|i| i.text == "Metric 412 · best 412 · iteration 1/10"));
        assert!(!t.items.iter().any(|i| i.text == MEASURING));
        assert_eq!((t.harness.goal.as_ref().unwrap().history.clone(), t.harness.measuring), (vec![412.0], false));
    }

    #[test]
    fn plan_done_fires_once_when_the_last_step_finishes() {
        let (a, b) = (step("a", StepStatus::Done), step("b", StepStatus::Active));
        let b_done = step("b", StepStatus::Done);
        assert_eq!(plan_done(&[a.clone(), b], &[a.clone(), b_done.clone()]), Some("Plan done · 2 steps".into()));
        assert_eq!(plan_done(&[a.clone(), b_done.clone()], &[a.clone(), b_done.clone()]), None, "already done");
        assert_eq!(plan_done(&[], std::slice::from_ref(&a)), Some("Plan done · 1 steps".into()));
        assert_eq!(plan_done(std::slice::from_ref(&a), &[]), None);
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "go".into()));
        core.apply_plan(&id, 1, |p| *p = vec![step("a", StepStatus::Active)]);
        core.apply_plan(&id, 1, |p| p[0].status = StepStatus::Done);
        core.apply_plan(&id, 1, |p| p.push(step("b", StepStatus::Done)));
        let notices: Vec<String> = core.lock().thread(&id).unwrap().items.iter().filter(|i| i.kind == Kind::Notice).map(|i| i.text.clone()).collect();
        assert_eq!(notices, ["Plan updated (2/2)", "Plan done · 1 steps"]);
    }

    #[test]
    fn a_person_writing_kills_the_running_metric_and_settles_its_notice() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| {
            t.harness.measuring = true;
            t.items.push(Item::new(Kind::Notice, MEASURING));
        });
        use std::os::unix::process::CommandExt;
        let mut child = Command::new("sleep").arg("30").process_group(0).spawn().unwrap();
        core.metrics.lock().unwrap().insert(id.clone(), (1, child.id()));
        assert!(core.prepare_send(&id, "hold on", vec![]).is_some());
        assert!(child.wait().is_ok(), "the metric process was killed and reaped");
        assert!(core.metrics.lock().unwrap().is_empty());
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(!t.harness.measuring);
        assert!(t.items.iter().any(|i| i.text == "Measurement cancelled") && !t.items.iter().any(|i| i.text == MEASURING));
    }

    #[test]
    fn goal_and_until_commands_set_and_clear_without_starting_a_busy_thread() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "speed up the parser".into()));
        core.set_goal(&id, "min 350 cargo bench");
        core.set_until(&id, "23:59 ship it");
        core.set_goal(&id, "sideways");
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            let g = t.harness.goal.as_ref().unwrap();
            assert_eq!((g.cmd.as_str(), g.max, g.target, g.objective.as_str()), ("cargo bench", false, Some(350.0), "speed up the parser"));
            assert_eq!((t.harness.until.as_ref().unwrap().mission.as_str(), t.harness.measuring, t.turn), ("ship it", false, 1));
            assert!(t.items.last().unwrap().text.starts_with("Usage: /leo:goal"));
        }
        core.set_goal(&id, "off");
        core.set_until(&id, "off");
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(t.harness.goal.is_none() && t.harness.until.is_none());
    }

    #[test]
    fn turn_end_logs_and_keeps_the_confidence_trail() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| begin_turn(st.thread_mut(&id).unwrap(), "go".into()));
        core.edit(&id, |t| t.items.extend([said("confidence: 40"), said("confidence: 90")]));
        assert_eq!(core.finish_turn(&id, 1, TurnEnd::Completed(None)), None, "a lead is not rechecked");
        core.store.flush();
        let text = core.store.read_logs(1);
        let end: Value = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).find(|e| e["event"] == "turn_end").unwrap();
        assert_eq!((end["confidence_first"].as_u64(), end["confidence_last"].as_u64(), end["spiked"].as_bool()), (Some(40), Some(90), Some(true)));
        let st = core.lock();
        let h = &st.thread(&id).unwrap().harness;
        assert_eq!((h.confidence.clone(), h.spiked), (vec![40, 90], true));
    }

    #[test]
    fn review_requests_name_the_scope_and_folder() {
        let working = review_request("/repo", None);
        assert!(working.contains("`git diff HEAD`") && working.contains("`git ls-files --others --exclude-standard` in /repo"));
        assert!(working.starts_with("Review the changes since the last commit"));
        assert!(review_request("/repo", Some("abc123")).contains("`git diff abc123`"));
        assert!(review_last_request("/repo", "abc123", "def456").contains("`git diff abc123 def456 --` in /repo"));
    }

    #[test]
    fn a_fork_carries_only_the_conversation_before_its_message() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let later = Item::new(Kind::User, "second request");
        let at = later.id.clone();
        core.edit(&id, |t| {
            t.items.extend([Item::new(Kind::User, "first request"), Item::new(Kind::Assistant, "first reply"), later, Item::new(Kind::Assistant, "second reply")]);
            t.effort = Some("high".into());
        });
        let fork = core.fork(&id, &at).unwrap();
        let st = core.lock();
        let (f, t) = (st.thread(&fork).unwrap(), st.thread(&id).unwrap());
        let carried = f.handoff.as_deref().unwrap();
        assert!(carried.contains("first request") && carried.contains("first reply") && !carried.contains("second"));
        assert_eq!((f.project.as_str(), f.provider, f.model.as_str(), f.effort.as_deref()), (t.project.as_str(), t.provider, t.model.as_str(), Some("high")));
        assert!(f.parent.is_none() && f.items.is_empty() && !f.scout);
    }

    #[test]
    fn worktree_names_are_branch_safe() {
        assert_eq!(worktree_name("🦊 fox", "1a2b3c"), "fox-1a2b");
        assert_eq!(worktree_name("fox 2", "1a2b3c"), "fox-2-1a2b");
        assert_eq!(worktree_name("🐝", "9f"), "thread-9f");
    }

    #[test]
    fn a_projects_branch_prefix_names_new_worktree_branches_and_survives_restart() {
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q"]);
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let project = core.open_project(repo.to_str().unwrap());
        core.set_project_overrides(&project, Overrides { branch_prefix: Some("cs/".into()), ..Default::default() });
        let id = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&id, |t| t.worktree_pending = true);
        let (_, turn, ..) = core.prepare_send(&id, "implement", vec![]).unwrap();
        assert!(core.prepare_worktree(&id, turn, None));
        let path = core.lock().thread(&id).unwrap().cwd.clone().unwrap();
        let branch = core.lock().branch_of(&path);
        assert!(branch.starts_with("cs/"), "{branch}");
        assert_eq!(crate::git::managed_worktree(repo.to_str().unwrap(), &path), Some(branch.clone()));
        assert_eq!(crate::git::current_branch(&path), Some(branch.clone()));
        drop(core);
        assert_eq!(Core::new(Store::open(dir.0.clone()), || {}).lock().branch_of(&path), branch);
    }

    #[test]
    fn new_copies_start_from_the_latest_main_and_both_halves_of_a_pair_from_one_commit() {
        let dir = TestDir::new();
        let (repo, other, origin) = (dir.0.join("repo"), dir.0.join("other"), dir.0.join("origin.git"));
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git_in(&repo, &["clone", "-q", "--bare", ".", origin.to_str().unwrap()]);
        git_in(&repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git_in(&repo, &["clone", "-q", origin.to_str().unwrap(), other.to_str().unwrap()]);
        git_in(&other, &["commit", "-q", "--allow-empty", "-m", "team"]);
        git_in(&other, &["push", "-q", "origin", "HEAD:main"]);
        let folder = crate::git::head_commit(repo.to_str().unwrap()).unwrap();
        let team = crate::git::head_commit(other.to_str().unwrap()).unwrap();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let project = core.open_project(repo.to_str().unwrap());
        let started = |id: &str| {
            let (_, turn, ..) = core.prepare_send(id, "go", vec![]).unwrap();
            let base = core.choose_start(id, turn);
            assert!(core.prepare_worktree(id, turn, base));
            let path = core.lock().thread(id).unwrap().cwd.clone().unwrap();
            crate::git::head_commit(&path).unwrap()
        };
        let pending = |base: Option<&str>| {
            let id = core.new_thread(&project, Provider::Codex, "default", None);
            core.edit(&id, |t| (t.worktree_pending, t.worktree_base) = (true, base.map(str::to_string)));
            id
        };
        let notices = |id: &str| core.lock().thread(id).unwrap().items.iter().filter(|i| i.kind == Kind::Notice).map(|i| i.text.clone()).collect::<Vec<_>>();

        let plain = pending(None);
        assert_eq!((started(&plain), notices(&plain)), (team.clone(), vec![]));
        assert_eq!(core.lock().thread(&plain).unwrap().worktree_base, None, "a retry looks again");
        assert_eq!(started(&pending(Some("main"))), folder, "a chosen branch stays chosen");
        core.set_project_overrides(&project, Overrides { fresh: Some(false), ..Default::default() });
        assert_eq!(started(&pending(None)), folder);
        core.set_project_overrides(&project, Overrides::default());
        let worker = core.new_thread(&project, Provider::Codex, "default", Some(&plain));
        core.edit(&worker, |t| t.worktree_pending = true);
        assert_eq!(started(&worker), folder, "a worker never leaves its lead for main");

        let [one, two] = core.new_pair(&project, [(Provider::Codex, "default", ""), (Provider::Claude, "default", "")]);
        assert_eq!(started(&one), team);
        git_in(&repo, &["update-ref", "refs/remotes/origin/main", &folder]);
        assert_eq!(started(&two), team, "the other half gets the same commit");

        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        let own = crate::git::head_commit(repo.to_str().unwrap()).unwrap();
        let [one, two] = core.new_pair(&project, [(Provider::Codex, "default", ""), (Provider::Claude, "default", "")]);
        assert_eq!((started(&one), started(&two)), (own.clone(), own));
        let line = "This copy starts from your folder, which has 1 commit that is not on main.";
        assert_eq!((notices(&one), notices(&two)), (vec![line.to_string()], vec![line.to_string()]));
    }

    #[test]
    fn a_turn_cancelled_during_checkout_drops_its_branch_without_running_repo_hooks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q"]);
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let at = |name: &str| dir.0.join(name);
        for (hook, body) in [
            ("post-checkout", format!("touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done", at("waiting").display(), at("go").display())),
            ("reference-transaction", format!("[ -e '{}' ] && grep -q refs/heads/ && touch '{}'; exit 0", at("go").display(), at("ran").display())),
        ] {
            let path = repo.join(".git/hooks").join(hook);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let project = core.open_project(repo.to_str().unwrap());
        let id = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&id, |t| t.worktree_pending = true);
        let (_, turn, ..) = core.prepare_send(&id, "implement", vec![]).unwrap();
        let (preparing, thread) = (core.clone(), id.clone());
        let preparing = std::thread::spawn(move || preparing.prepare_worktree(&thread, turn, None));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !at("waiting").exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(at("waiting").exists());
        core.edit(&id, |t| t.turn += 1);
        std::fs::write(at("go"), "").unwrap();
        assert!(!preparing.join().unwrap());
        let branches = Command::new("git").args(["branch", "--list", "leo/*"]).current_dir(&repo).output().unwrap();
        assert!(branches.stdout.is_empty(), "{}", String::from_utf8_lossy(&branches.stdout));
        assert!(!at("ran").exists(), "the repository's own hook ran during cleanup");
    }

    #[test]
    fn worktree_failure_preserves_the_request_and_queue_across_restart() {
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q"]);
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        std::fs::write(repo.join(".leo"), "blocked").unwrap();
        let core = Core::new(Store::open(dir.0.clone()), || {});
        let project = core.open_project(repo.to_str().unwrap());
        let id = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&id, |t| t.worktree_pending = true);
        let (_, turn, ..) = core.prepare_send(&id, "implement", vec!["screen.png".into()]).unwrap();
        core.steer(&id, "review").unwrap();
        assert!(!core.prepare_worktree(&id, turn, None));
        assert_eq!(core.lock().thread(&id).unwrap().status, Status::Failed);
        drop(core);

        let core = Core::new(Store::open(dir.0.clone()), || {});
        core.ensure_loaded(&id);
        let request = {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert!(t.worktree_pending && t.cwd.is_none() && t.resume_at.is_none());
            assert_eq!(t.queue, ["review"]);
            assert!(t.items.last().unwrap().text.contains("Could not create worktree"));
            last_request(&t.items).unwrap().clone()
        };
        assert_eq!(request.text, "implement");
        assert_eq!(request.attachments, ["screen.png"]);
        std::fs::remove_file(repo.join(".leo")).unwrap();
        let (_, retry, ..) = core.prepare_send(&id, &request.text, request.attachments).unwrap();
        assert!(!core.prepare_worktree(&id, turn, None));
        core.edit(&id, |t| t.status = Status::Stopping);
        assert!(!core.prepare_worktree(&id, retry, None));
        core.edit(&id, |t| t.status = Status::Running);
        assert!(core.prepare_worktree(&id, retry, None), "{:?}", core.lock().thread(&id).unwrap().final_text);
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert!(!t.worktree_pending);
        assert!(std::path::Path::new(t.cwd.as_ref().unwrap()).starts_with(repo.join(".leo/worktrees")));
        assert_eq!(t.queue, ["review"]);
    }

    #[test]
    fn pending_worktree_cannot_branch_into_the_main_checkout() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.worktree_pending = true);
        assert!(core.side_thread(&id, "where?").is_none());
        let (_, turn, ..) = core.prepare_send(&id, "/compact", vec![]).unwrap();
        core.prepare_send(&id, "next", vec![]);
        assert!(core.finish_turn(&id, turn, TurnEnd::Failed("worktree failed".into())).is_none());
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.status, Status::Failed);
        assert_eq!(t.queue, ["next"]);
    }

    #[test]
    fn a_side_question_is_a_read_only_thread_with_the_context() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.edit(&id, |t| t.items.extend([Item::new(Kind::User, "fix the parser"), Item::new(Kind::Assistant, "done in lib.rs")]));
        let side = core.side_thread(&id, "why step 2?").unwrap();
        assert!(core.prepare_send(&side, "why step 2?", vec![]).is_some());
        let st = core.lock();
        let t = st.thread(&side).unwrap();
        assert!(t.scout && t.parent.is_none() && t.title == "btw: why step 2?");
        assert!(t.handoff.as_deref().unwrap().contains("fix the parser"));
        assert_eq!(t.items.last().map(|i| (i.kind == Kind::User, i.text.as_str())), Some((true, "why step 2?")));
    }

    #[test]
    fn undo_waits_for_every_thread_in_the_folder() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let other = core.new_thread(&project, Provider::Codex, "default", None);
        assert!(core.can_undo(&id));
        core.edit(&other, |t| t.status = Status::Running);
        assert!(!core.can_undo(&id));
        assert!(core.undo_count(&id, "missing").is_err());
        core.edit(&other, |t| t.archived = true);
        assert!(core.can_undo(&id));
    }

    #[test]
    fn undo_drops_the_card_for_the_changes_it_reverted() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let cwd = dir.0.join("repo");
        std::fs::create_dir(&cwd).unwrap();
        git_in(&cwd, &["init", "-q"]);
        let path = cwd.to_string_lossy().into_owned();
        let tree = crate::git::snapshot(&path, Duration::from_secs(10)).unwrap();
        std::fs::write(cwd.join("new.txt"), "added\n").unwrap();
        core.edit(&id, |t| {
            t.cwd = Some(path.clone());
            let mut asked = Item::new(Kind::User, "add a file");
            asked.snapshot = Some(tree.clone());
            t.items.push(asked);
            t.harness.changed = Some(TurnChanged { turn: t.turn, files: 1, added: 1, removed: 0 });
        });
        let item = core.lock().thread(&id).unwrap().items[0].id.clone();
        core.undo(&id, &item);
        assert!(!cwd.join("new.txt").exists());
        assert_eq!(core.lock().thread(&id).unwrap().harness.changed, None);
    }

    #[test]
    fn side_chat_inherits_context_uses_settings_defaults_and_is_editable() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| {
            st.settings.model = "claude-sonnet-5-6".into();
            st.settings.effort = "medium".into();
        });
        core.edit(&id, |t| {
            t.title = "Fix parser".into();
            t.provider = Provider::Codex;
            t.model = "codex-old".into();
            t.effort = Some("low".into());
            t.options = Picks::from([(crate::options::ULTRACODE.to_string(), crate::options::ON.to_string())]);
            t.cwd = Some(dir.0.to_string_lossy().into_owned());
            t.items.extend([Item::new(Kind::User, "fix the parser"), Item::new(Kind::Assistant, "done in lib.rs")]);
        });
        let side = core.open_side_chat(&id).unwrap();
        assert_eq!(core.open_side_chat(&id).as_deref(), Some(side.as_str()));
        let (project, cwd) = {
            let st = core.lock();
            let src = st.thread(&id).unwrap();
            let s = st.thread(&side).unwrap();
            assert!(!s.scout && s.parent.is_none() && s.is_side_chat());
            assert_eq!(s.side_of.as_deref(), Some(id.as_str()));
            assert_eq!(s.project, src.project);
            assert_eq!(s.cwd, src.cwd);
            assert_eq!((s.provider, s.model.as_str(), s.effort.as_deref()), (Provider::Claude, "claude-sonnet-5-6", Some("medium")));
            assert!(s.options.is_empty(), "another model's Ultracode does not come along unseen");
            assert!(s.handoff.as_deref().unwrap().contains("fix the parser"));
            assert!(s.handoff.as_deref().unwrap().contains("done in lib.rs"));
            assert!(!s.walled);
            (s.project.clone(), s.cwd.clone())
        };
        let captain = core.new_captain("", Provider::Claude, "default", None, Captain { name: "Chief".into(), ..Default::default() });
        assert!(core.open_side_chat(&captain).is_none());
        core.store.flush();
        let reloaded = dir.core();
        let st = reloaded.lock();
        let s = st.side_chat(&id).unwrap();
        assert_eq!(s.id, side);
        assert_eq!((s.project.as_str(), s.cwd.clone()), (project.as_str(), cwd));
        drop(st);
        let model = Some((Provider::Claude, "claude-haiku-5-5".to_string(), "low".to_string()));
        reloaded.set_project_overrides(&project, Overrides { model, ..Default::default() });
        reloaded.trash_side_chat(&id);
        let side = reloaded.open_side_chat(&id).unwrap();
        assert_eq!(reloaded.lock().thread(&side).unwrap().model, "claude-haiku-5-5");
    }

    #[test]
    fn side_chat_keeps_walls_and_the_preferred_provider() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| {
            st.settings.agy.enabled = true;
            st.settings.model = "gemini-helium".into();
            st.settings.effort = "high".into();
            st.settings.provider_order = vec![Provider::Agy, Provider::Codex, Provider::Claude];
            st.settings.codex.enabled = true;
            st.settings.codex.model = "gpt-test".into();
            st.settings.codex.effort = "medium".into();
        });
        core.edit(&id, |t| t.walled = true);
        let side = core.open_side_chat(&id).unwrap();
        let st = core.lock();
        let s = st.thread(&side).unwrap();
        assert!(s.walled);
        assert_eq!(s.provider, Provider::Agy);
        assert_eq!(s.model, "gemini-helium");
        assert_eq!(s.effort.as_deref(), Some("high"));
        assert!(!s.scout && s.parent.is_none());
    }

    #[test]
    fn side_chat_supports_agy_when_unwalled() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| {
            st.settings.agy.enabled = true;
            st.settings.model = "gemini-helium".into();
            st.settings.effort = "xhigh".into();
        });
        core.edit(&id, |t| t.items.push(Item::new(Kind::User, "hello")));
        let side = core.open_side_chat(&id).unwrap();
        let st = core.lock();
        let s = st.thread(&side).unwrap();
        assert_eq!((s.provider, s.model.as_str(), s.effort.as_deref()), (Provider::Agy, "gemini-helium", Some("xhigh")));
        assert!(s.handoff.as_deref().unwrap().starts_with("[Earlier in this thread, with Antigravity."));
    }

    #[test]
    fn side_chat_lifetime_follows_source_and_trash_keeps_source() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let side = core.open_side_chat(&id).unwrap();
        core.edit(&side, |t| {
            t.status = Status::Running;
            t.turn = 1;
        });
        core.set_archived(&id, true);
        {
            let st = core.lock();
            assert!(st.thread(&id).unwrap().archived);
            let s = st.thread(&side).unwrap();
            assert!(s.archived && !s.busy());
        }
        core.set_archived(&id, false);
        assert!(!core.lock().thread(&side).unwrap().archived);

        core.trash_side_chat(&id);
        assert!(core.lock().thread(&side).is_none());
        assert!(core.lock().thread(&id).is_some());

        let side2 = core.open_side_chat(&id).unwrap();
        core.edit(&side2, |t| {
            t.status = Status::Running;
            t.turn = 1;
        });
        core.delete_anyway(&id);
        assert!(core.lock().thread(&id).is_none());
        assert!(core.lock().thread(&side2).is_none());
    }

    #[test]
    fn side_chat_and_source_warn_each_other_on_edit_collisions() {
        let mut st = State::default();
        let mut source = peer("source", None, Status::Running, &["src/lib.rs"]);
        source.cwd = Some("/repo".into());
        let mut side = peer("side", None, Status::Running, &["src/lib.rs"]);
        side.side_of = Some("source".into());
        side.cwd = Some("/repo".into());
        let mut other_cwd = peer("other-side", None, Status::Running, &["src/lib.rs"]);
        other_cwd.side_of = Some("other".into());
        other_cwd.cwd = Some("/other".into());
        let mut idle_side = peer("idle-side", None, Status::Idle, &["src/main.rs"]);
        idle_side.side_of = Some("source".into());
        idle_side.cwd = Some("/repo".into());
        idle_side.loaded = true;
        st.threads = vec![source, side, other_cwd, idle_side];
        let t0 = Instant::now();
        let source = st.thread("source").unwrap();
        assert_eq!(peer_targets(&st, &mut HashMap::new(), source, &["src/lib.rs".into()], t0).into_iter().map(|n| n.0).collect::<Vec<_>>(), ["side"]);
        let side = st.thread("side").unwrap();
        assert_eq!(peer_targets(&st, &mut HashMap::new(), side, &["src/lib.rs".into()], t0).into_iter().map(|n| n.0).collect::<Vec<_>>(), ["source"]);
        assert_eq!(idle_side_collisions(&st, &mut HashMap::new(), source, &["src/main.rs".into()], t0).into_iter().map(|n| n.0).collect::<Vec<_>>(), ["idle-side"]);
    }

    #[test]
    fn side_chats_of_workers_follow_the_lead_when_cancelled_archived_and_deleted() {
        let dir = TestDir::new();
        let (core, lead) = thread(&dir);
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let worker = core.new_thread(&project, Provider::Claude, "default", Some(&lead));
        let side = core.open_side_chat(&worker).unwrap();
        let run = || core.edit(&side, |t| (t.status, t.turn) = (Status::Running, 1));
        let status = || core.lock().thread(&side).map(|t| (t.status, t.archived));

        run();
        assert_eq!(core.bring_worktree(&lead).err().as_deref(), Some("Wait for the agent to finish"));
        core.cancel(&lead);
        assert_eq!(status(), Some((Status::Cancelled, false)));

        run();
        core.set_archived(&lead, true);
        assert_eq!(status(), Some((Status::Cancelled, true)));

        run();
        core.delete_anyway(&lead);
        assert_eq!(status(), None);
    }

    #[test]
    fn a_side_chat_workers_unlanded_work_blocks_delete_and_survives_trash() {
        let dir = TestDir::new();
        let (core, lead, _, _) = isolated_worker(&dir);
        let repo = dir.0.join("repo");
        let project = core.lock().thread(&lead).unwrap().project.clone();
        let side = core.open_side_chat(&lead).unwrap();
        let helper = core.new_thread(&project, Provider::Claude, "default", Some(&side));
        let (path, _) = crate::git::add_worktree(repo.to_str().unwrap(), "owl-1", "leo/").unwrap();
        core.edit(&helper, |t| t.cwd = Some(path.clone()));
        std::fs::write(Path::new(&path).join("work"), "unsaved").unwrap();

        assert!(core.delete(&lead).is_err());
        assert!(core.lock().thread(&helper).is_some());
        core.trash_side_chat(&lead);
        assert!(core.lock().thread(&helper).is_none());
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(std::fs::read_to_string(Path::new(&path).join("work")).unwrap(), "unsaved");
    }

    #[test]
    fn keeping_an_attempt_stops_the_losers_side_chat_before_its_folder_goes() {
        let dir = TestDir::new();
        let (core, _, [winner, loser], [_, other]) = two_attempts(&dir);
        let side = core.open_side_chat(&loser).unwrap();
        core.edit(&side, |t| (t.status, t.turn) = (Status::Running, 1));
        let provider = {
            let (core, side) = (core.clone(), side.clone());
            std::thread::spawn(move || {
                if core.wait_until(Duration::from_secs(20), |st| st.thread(&side).is_some_and(|t| t.status == Status::Stopping)) {
                    core.turn_done(&side, None);
                }
            })
        };
        assert_eq!(core.keep(&winner), Ok((crate::git::Brought::Files(1), None)));
        provider.join().unwrap();
        assert!(!Path::new(&other).exists());
        let st = core.lock();
        let side = st.thread(&side).unwrap();
        assert!(side.archived && !side.busy());
    }

    #[test]
    fn an_orphaned_side_chat_is_still_cleaned_up_with_its_project() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let side = core.open_side_chat(&id).unwrap();
        assert_eq!(core.project_tops(&project), std::slice::from_ref(&id));
        core.edit(&side, |t| t.side_of = Some("gone".into()));
        assert!(core.project_tops(&project).contains(&side));
    }

    #[test]
    fn opening_a_side_chat_twice_at_once_makes_one() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let opened: Vec<_> = (0..8).map(|_| {
            let (core, id) = (core.clone(), id.clone());
            std::thread::spawn(move || core.open_side_chat(&id).unwrap())
        }).collect();
        let ids: HashSet<String> = opened.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(ids.len(), 1);
        assert_eq!(core.lock().side_chats(&id).count(), 1);
    }

    #[test]
    fn a_side_chat_keeps_its_context_when_the_model_changes_before_the_first_message() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.codex.enabled = true);
        core.edit(&id, |t| t.items.push(Item::new(Kind::User, "fix the parser")));
        let side = core.open_side_chat(&id).unwrap();
        let other = if core.lock().thread(&side).unwrap().provider == Provider::Codex { Provider::Claude } else { Provider::Codex };
        assert!(core.set_model(&side, other, "default", None));
        assert!(core.lock().thread(&side).unwrap().handoff.as_deref().unwrap().contains("fix the parser"));
    }

    #[test]
    fn an_edit_collision_that_cannot_be_delivered_reaches_the_next_turn_once() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        core.update(|st| st.settings.agy.enabled = true);
        let side = core.open_side_chat(&id).unwrap();
        core.edit(&side, |t| {
            (t.provider, t.status, t.turn) = (Provider::Agy, Status::Running, 1);
            t.touched_paths = vec!["a.rs".into()];
        });
        core.edit(&id, |t| (t.status, t.turn) = (Status::Running, 1));
        core.record_touched(&id, 1, &["a.rs".into()]);
        let notices = |thread: &str| core.lock().thread(thread).unwrap().items.iter().filter(|i| i.kind == Kind::Notice).map(|i| i.text.clone()).collect::<Vec<_>>();
        for _ in 0..200 {
            if !notices(&id).is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(notices(&id)[0].contains("will hear on its next turn"), "{:?}", notices(&id));
        assert!(!notices(&id).iter().any(|n| n.starts_with("Told ")));

        let next = |text: &str| {
            core.edit(&side, |t| t.status = Status::Idle);
            core.prepare_send(&side, text, vec![]).unwrap().2
        };
        assert!(next("carry on").contains("just edited a.rs"));
        assert!(!next("and again").contains("just edited a.rs"));
    }
}

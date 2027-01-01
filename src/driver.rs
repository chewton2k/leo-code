//! Scripted user for end-to-end runs: `LEO_SCRIPT=steps.txt`. It feeds real egui input events
//! (keys, text, pointer clicks) through `raw_input_hook`, so the same widgets and shortcuts a
//! person uses are exercised, and writes a report with timings, checks and screenshots.
//!
//! Script lines (one step each, `#` comments):
//!   open <dir> | key <cmd+n|cmd+enter|cmd+j|cmd+d|esc|ctrl+`> | type <text>
//!   provider <claude|codex> <model> | click <allow|review|commit> | commit-message <text>
//!   wait idle|settled|approval|busy|stopping <seconds> | wait children <n> <seconds> | sleep <seconds> | shot <name>
//!   type-multiline <text with \n as Enter> | expect-status <idle|running|waiting|stopping|failed|cancelled>
//!   expect <shell command run in the project dir> | expect-threads <n> | expect-children <n> | note <text> | quit
//!   press <label> | menu <label> (right click) | point <label> | drag <label> -> <label>, resting before it lets go (labels as screen readers hear them; `text #2` picks the second match from the top; `@x,y` is a place)
//!   see <text> <seconds> | gone <text> <seconds> | labels <name>
//!   select <text in a thread title, case-insensitive; top-level threads first>

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, Rect};
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Open(String),
    Key(Key, Modifiers),
    Type(String),
    TypeMultiline(String),
    Provider(String, String),
    Click(String),
    CommitMessage(String),
    Wait(String, usize, f64),
    AllowUntilIdle(f64),
    Sleep(f64),
    Shot(String),
    Expect(String),
    ExpectDraft(String),
    ExpectDraftExact(String),
    ExpectThreads(usize),
    ExpectChildren(usize),
    ExpectStatus(String),
    Note(String),
    Select(String),
    Press(String, PointerButton),
    Point(String),
    Drag(String, String),
    See(String, bool, f64),
    Labels(String),
    Quit,
}

pub fn parse(script: &str) -> Result<Vec<Step>, String> {
    let mut out = vec![];
    for (n, raw) in script.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        let bad = || format!("line {}: cannot read `{line}`", n + 1);
        out.push(match cmd {
            "open" => Step::Open(rest.into()),
            "key" => {
                let (k, m) = key(rest).ok_or_else(bad)?;
                Step::Key(k, m)
            }
            "type" => Step::Type(rest.replace("\\n", "\n")),
            "type-multiline" => Step::TypeMultiline(rest.replace("\\n", "\n")),
            "provider" => {
                let (p, m) = rest.split_once(' ').unwrap_or((rest, "default"));
                Step::Provider(p.into(), m.trim().into())
            }
            "click" => Step::Click(rest.into()),
            "commit-message" => Step::CommitMessage(rest.into()),
            "wait" => {
                let parts: Vec<&str> = rest.split_whitespace().collect();
                match parts.as_slice() {
                    ["children", n, s] => Step::Wait("children".into(), n.parse().map_err(|_| bad())?, s.parse().map_err(|_| bad())?),
                    [what @ ("idle" | "settled" | "approval" | "busy" | "stopping" | "results"), s] => Step::Wait((*what).into(), 0, s.parse().map_err(|_| bad())?),
                    _ => return Err(bad()),
                }
            }
            "sleep" => Step::Sleep(rest.parse().map_err(|_| bad())?),
            "allow-until-idle" => Step::AllowUntilIdle(rest.parse().map_err(|_| bad())?),
            "shot" => Step::Shot(rest.into()),
            "expect" => Step::Expect(rest.into()),
            "expect-draft" if !rest.is_empty() => Step::ExpectDraft(rest.into()),
            "expect-draft-exact" => Step::ExpectDraftExact(rest.replace("\\n", "\n")),
            "expect-threads" => Step::ExpectThreads(rest.parse().map_err(|_| bad())?),
            "expect-children" => Step::ExpectChildren(rest.parse().map_err(|_| bad())?),
            "expect-status" => match rest {
                "idle" | "running" | "waiting" | "stopping" | "failed" | "cancelled" => Step::ExpectStatus(rest.into()),
                _ => return Err(bad()),
            },
            "note" => Step::Note(rest.into()),
            "select" if !rest.is_empty() => Step::Select(rest.into()),
            "press" if !rest.is_empty() => Step::Press(rest.into(), PointerButton::Primary),
            "menu" if !rest.is_empty() => Step::Press(rest.into(), PointerButton::Secondary),
            "point" if !rest.is_empty() => Step::Point(rest.into()),
            "drag" => {
                let (from, to) = rest.split_once(" -> ").ok_or_else(bad)?;
                Step::Drag(from.into(), to.into())
            }
            "see" | "gone" => {
                let (text, secs) = rest.rsplit_once(' ').ok_or_else(bad)?;
                Step::See(text.into(), cmd == "see", secs.parse().map_err(|_| bad())?)
            }
            "labels" => Step::Labels(rest.into()),
            "quit" => Step::Quit,
            _ => return Err(bad()),
        });
    }
    Ok(out)
}

fn key(s: &str) -> Option<(Key, Modifiers)> {
    let (mods, name) = match s.rsplit_once('+') {
        Some((m, k)) => (m, k),
        None => ("", s),
    };
    let mut m = Modifiers::NONE;
    for part in mods.split('+').filter(|p| !p.is_empty()) {
        match part {
            "cmd" => m |= Modifiers::COMMAND,
            "ctrl" => m |= Modifiers::CTRL,
            "shift" => m |= Modifiers::SHIFT,
            "alt" => m |= Modifiers::ALT,
            _ => return None,
        }
    }
    let k = match name {
        "enter" => Key::Enter,
        "esc" => Key::Escape,
        "`" => Key::Backtick,
        "n" => Key::N,
        "j" => Key::J,
        "d" => Key::D,
        "o" => Key::O,
        "," => Key::Comma,
        "/" => Key::Slash,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "up" => Key::ArrowUp,
        "down" => Key::ArrowDown,
        // Scripts quit through the `quit` step, never a real ⌘Q.
        "q" => return None,
        // Any other single letter, for shortcuts like cmd+f, cmd+k, cmd+b, ctrl+o.
        other => Key::from_name(&other.to_uppercase())?,
    };
    Some((k, m))
}

/// What the driver needs from the app; implemented by `App`.
pub trait Host {
    fn open_dir(&mut self, dir: &str);
    fn set_provider(&mut self, provider: &str, model: &str) -> bool;
    fn draft(&self) -> &str;
    fn set_commit_message(&mut self, text: &str);
    fn hot(&self) -> &HashMap<&'static str, Rect>;
    /// (selected thread status as text, its live child count, total threads)
    fn observe(&self) -> (String, usize, usize);
    fn project_dir(&self) -> Option<String>;
    /// Focus the first thread whose title contains `text` (case-insensitive), top-level threads before workers.
    fn select_thread(&mut self, text: &str) -> bool;
    fn screenshot(&mut self, path: String);
    fn quit(&mut self);
    fn shot_pending(&self) -> bool;
}

pub struct Driver {
    steps: Vec<Step>,
    next: usize,
    started: Instant,
    step_started: Instant,
    pending_release: Option<Pos2>,
    queue: VecDeque<Event>,
    labels: Arc<Mutex<Vec<(String, Rect)>>>,
    report: String,
    out_dir: String,
    failures: usize,
    allows: usize,
    shot_requested: bool,
    last_tick: Instant,
    pub done: bool,
}

impl Driver {
    pub fn from_env() -> Option<Driver> {
        let path = std::env::var("LEO_SCRIPT").ok()?;
        let out_dir = std::env::var("LEO_REPORT_DIR").unwrap_or_else(|_| ".".into());
        let _ = std::fs::create_dir_all(&out_dir);
        let steps = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| parse(&s)) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("leo: script error: {e}");
                std::process::exit(2);
            }
        };
        Some(Driver {
            steps,
            next: 0,
            started: Instant::now(),
            step_started: Instant::now(),
            pending_release: None,
            queue: Default::default(),
            labels: Default::default(),
            report: String::from("| # | step | result | seconds |\n|---|---|---|---|\n"),
            out_dir,
            failures: 0,
            allows: 0,
            shot_requested: false,
            last_tick: Instant::now(),
            done: false,
        })
    }

    pub fn watch(&mut self, frame: f32) {
        let gap = std::mem::replace(&mut self.last_tick, Instant::now()).elapsed().as_secs_f64();
        let said = match (frame, gap) {
            (0.25.., _) => format!("SLOW frame: {frame:.2}s"),
            (_, 2.0..) => format!("no frames for {gap:.1}s, {frame:.2}s of it drawing"),
            _ => return,
        };
        let _ = writeln!(self.report, "| {} | {said} | | |", self.next + 1);
        eprintln!("leo-driver: {said}");
    }

    fn read_labels(&self, ctx: &egui::Context) {
        if ctx.plugin_opt::<Labels>().is_none() {
            ctx.enable_accesskit();
            ctx.add_plugin(Labels(self.labels.clone()));
        }
    }

    fn spot(&self, want: &str) -> Option<Rect> {
        if let Some((x, y)) = want.strip_prefix('@').and_then(|at| at.split_once(',')) {
            return Some(Rect::from_min_size(egui::pos2(x.parse().ok()?, y.parse().ok()?), egui::Vec2::ZERO));
        }
        let (want, nth) = match want.rsplit_once(" #") {
            Some((text, n)) if n.parse::<usize>().is_ok() => (text, n.parse().unwrap_or(1)),
            _ => (want, 1),
        };
        let all = self.labels.lock().unwrap_or_else(|e| e.into_inner());
        let tests: [&dyn Fn(&str) -> bool; 3] = [&|l| l == want, &|l| l.starts_with(want), &|l| l.contains(want)];
        tests.iter().find_map(|test| all.iter().filter(|(label, _)| test(label)).nth(nth.max(1) - 1)).map(|(_, rect)| *rect)
    }

    fn log(&mut self, step: &Step, result: &str) {
        let secs = self.step_started.elapsed().as_secs_f64();
        let text = format!("{step:?}").replace('|', "\\|");
        let text: String = text.chars().take(140).collect();
        let _ = writeln!(self.report, "| {} | {} | {} | {:.1} |", self.next + 1, text, result.replace('|', "\\|"), secs);
        eprintln!("leo-driver: step {} {result} ({secs:.1}s)", self.next + 1);
        if result.starts_with("FAIL") {
            self.failures += 1;
        }
        self.next += 1;
        self.step_started = Instant::now();
    }

    fn finish(&mut self) {
        let summary =
            format!("\n{} steps, {} failed, {:.0} s total\n", self.steps.len(), self.failures, self.started.elapsed().as_secs_f64());
        self.report.push_str(&summary);
        let _ = std::fs::write(format!("{}/report.md", self.out_dir), &self.report);
        eprintln!("leo-driver: done{summary}");
        self.done = true;
    }

    /// Advance at most one step per frame, injecting input into `raw`.
    pub fn tick(&mut self, host: &mut dyn Host, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.done {
            return;
        }
        raw.events.clear();
        raw.modifiers = Modifiers::NONE;
        raw.focused = true;
        self.read_labels(ctx);
        if let Some(pos) = self.pending_release.take() {
            raw.events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
            return;
        }
        if let Some(event) = self.queue.pop_front() {
            raw.events.push(event);
            ctx.request_repaint();
            return;
        }
        let Some(step) = self.steps.get(self.next).cloned() else {
            self.finish();
            return;
        };
        let waited = self.step_started.elapsed().as_secs_f64();
        match &step {
            Step::Open(dir) => {
                host.open_dir(dir);
                self.log(&step, "ok");
            }
            Step::Key(k, m) => {
                for pressed in [true, false] {
                    raw.events.push(Event::Key { key: *k, physical_key: None, pressed, repeat: false, modifiers: *m });
                }
                raw.modifiers = *m;
                self.log(&step, "ok");
            }
            Step::Type(t) => {
                raw.events.push(Event::Text(t.clone()));
                self.log(&step, "ok");
            }
            Step::TypeMultiline(t) => {
                // egui's text edit drops newlines in Text events, so Enter goes in as a key.
                for (i, line) in t.split('\n').enumerate() {
                    if i > 0 {
                        for pressed in [true, false] {
                            raw.events.push(Event::Key {
                                key: Key::Enter,
                                physical_key: None,
                                pressed,
                                repeat: false,
                                modifiers: Modifiers::NONE,
                            });
                        }
                    }
                    if !line.is_empty() {
                        raw.events.push(Event::Text(line.into()));
                    }
                }
                self.log(&step, "ok");
            }
            Step::Provider(p, m) => {
                let ok = host.set_provider(p, m);
                self.log(&step, if ok { "ok" } else { "FAIL unknown provider" });
            }
            Step::CommitMessage(t) => {
                host.set_commit_message(t);
                self.log(&step, "ok");
            }
            Step::Click(name) => match host.hot().get(name.as_str()).copied() {
                Some(rect) => {
                    let pos = rect.center();
                    raw.events.push(Event::PointerMoved(pos));
                    raw.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    });
                    self.pending_release = Some(pos);
                    self.log(&step, "ok");
                }
                None if waited < 10.0 => {}
                None => self.log(&step, "FAIL button not on screen"),
            },
            Step::Wait(what, n, secs) => {
                let (status, children, _) = host.observe();
                let met = match what.as_str() {
                    "idle" | "settled" => status == "idle" || status == "failed" || status == "cancelled",
                    "approval" => status == "waiting",
                    "busy" => status == "running" || status == "waiting",
                    "stopping" => status == "stopping",
                    "results" => host.hot().contains_key("palette-first"),
                    "children" => children >= *n,
                    _ => true,
                };
                // Give a freshly sent turn a moment to start before "idle" can count.
                if met && (what != "idle" || waited > 2.0) {
                    let result = if what == "idle" && status != "idle" { format!("FAIL ended {status}") } else { format!("ok ({status})") };
                    self.log(&step, &result);
                } else if waited > *secs {
                    self.log(&step, &format!("FAIL timed out ({status})"));
                }
            }
            Step::AllowUntilIdle(secs) => {
                let (status, ..) = host.observe();
                let allow = host.hot().get("allow").copied();
                if status == "waiting" && waited > 1.0 && let Some(rect) = allow && self.pending_release.is_none() {
                    let pos = rect.center();
                    raw.events.push(Event::PointerMoved(pos));
                    raw.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    });
                    self.pending_release = Some(pos);
                    self.allows += 1;
                } else if waited > 3.0 && status == "idle" {
                    let n = self.allows;
                    self.log(&step, &format!("ok ({n} approvals clicked)"));
                    self.allows = 0;
                } else if waited > 3.0 && (status == "failed" || status == "cancelled") {
                    self.log(&step, &format!("FAIL ended {status}"));
                } else if waited > *secs {
                    self.log(&step, &format!("FAIL timed out ({status})"));
                }
            }
            Step::Sleep(secs) => {
                if waited >= *secs {
                    self.log(&step, "ok");
                }
            }
            Step::Shot(name) => {
                if waited < 0.6 {
                    return; // let the last input settle into a frame first
                }
                if !self.shot_requested {
                    host.screenshot(format!("{}/{name}.ppm", self.out_dir));
                    self.shot_requested = true;
                } else if !host.shot_pending() {
                    self.shot_requested = false;
                    self.log(&step, &format!("ok ({name}.ppm)"));
                } else if waited > 15.0 {
                    self.shot_requested = false;
                    self.log(&step, "FAIL screenshot never arrived");
                }
            }
            Step::Expect(cmd) => {
                let dir = host.project_dir().unwrap_or_else(|| ".".into());
                let out = std::process::Command::new("/bin/zsh").args(["-lc", cmd]).current_dir(&dir).output();
                let result = match out {
                    Ok(o) if o.status.success() => "ok".to_string(),
                    Ok(o) => {
                        let err = String::from_utf8_lossy(&o.stderr);
                        let first = err.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").to_string();
                        format!("FAIL exit {}: {first}", o.status.code().unwrap_or(-1))
                    }
                    Err(e) => format!("FAIL {e}"),
                };
                self.log(&step, &result);
            }
            Step::ExpectDraft(text) => {
                self.log(&step, if host.draft().contains(text) { "ok" } else { "FAIL draft missing expected text" });
            }
            Step::ExpectDraftExact(text) => {
                self.log(&step, if host.draft() == text { "ok" } else { "FAIL draft differs" });
            }
            Step::ExpectThreads(n) => {
                let (_, _, total) = host.observe();
                self.log(&step, &if total >= *n { format!("ok ({total})") } else { format!("FAIL {total} threads") });
            }
            Step::ExpectChildren(n) => {
                let (_, children, _) = host.observe();
                self.log(&step, &if children >= *n { format!("ok ({children})") } else { format!("FAIL {children} children") });
            }
            Step::ExpectStatus(want) => {
                let (status, ..) = host.observe();
                self.log(&step, &if status == *want { format!("ok ({status})") } else { format!("FAIL status {status}, want {want}") });
            }
            Step::Press(label, button) => match self.spot(label) {
                Some(rect) => {
                    let (pos, modifiers) = (rect.center(), Modifiers::NONE);
                    raw.events.push(Event::PointerMoved(pos));
                    for pressed in [true, false] {
                        self.queue.push_back(Event::PointerButton { pos, button: *button, pressed, modifiers });
                    }
                    self.log(&step, "ok");
                }
                None if waited < 10.0 => {}
                None => self.log(&step, "FAIL not on screen"),
            },
            Step::Point(label) => match self.spot(label) {
                Some(rect) => {
                    raw.events.push(Event::PointerMoved(rect.center()));
                    self.log(&step, "ok");
                }
                None if waited < 10.0 => {}
                None => self.log(&step, "FAIL not on screen"),
            },
            Step::Drag(from, to) => match (self.spot(from), self.spot(to)) {
                (Some(from), Some(to)) => {
                    let (from, to, modifiers) = (from.center(), to.center(), Modifiers::NONE);
                    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
                    self.queue.extend([Event::PointerMoved(from), button(from, true)]);
                    self.queue.extend((1..=20).map(|at| Event::PointerMoved(from.lerp(to, at as f32 / 20.0))));
                    self.queue.extend((0..60).map(|_| Event::PointerMoved(to)));
                    self.queue.push_back(button(to, false));
                    self.log(&step, "ok");
                }
                _ if waited < 10.0 => {}
                _ => self.log(&step, "FAIL not on screen"),
            },
            Step::See(text, want, secs) => {
                if self.spot(text).is_some() == *want {
                    self.log(&step, "ok");
                } else if waited > *secs {
                    self.log(&step, if *want { "FAIL never shown" } else { "FAIL still shown" });
                }
            }
            Step::Labels(name) => {
                if waited < 0.6 {
                    return;
                }
                let all = self.labels.lock().unwrap_or_else(|e| e.into_inner()).iter().fold(String::new(), |mut out, (label, r)| {
                    let _ = writeln!(out, "{:.0},{:.0} {:.0}x{:.0}\t{}", r.min.x, r.min.y, r.width(), r.height(), label.replace('\n', "\\n"));
                    out
                });
                let written = std::fs::write(format!("{}/{name}.txt", self.out_dir), all);
                self.log(&step, if written.is_ok() { "ok" } else { "FAIL could not write" });
            }
            Step::Note(_) => self.log(&step, "note"),
            Step::Select(text) => {
                let ok = host.select_thread(text);
                self.log(&step, &if ok { "ok".to_string() } else { format!("FAIL no thread matching '{text}'") });
            }
            Step::Quit => {
                self.log(&step, "ok");
                self.finish();
                host.quit();
                ctx.request_repaint();
            }
        }
    }
}

struct Labels(Arc<Mutex<Vec<(String, Rect)>>>);

impl egui::Plugin for Labels {
    fn debug_name(&self) -> &'static str {
        "driver-labels"
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let Some(update) = &output.platform_output.accesskit_update else { return };
        let screen = ctx.content_rect();
        let mut shown: Vec<_> = update
            .nodes
            .iter()
            .filter_map(|(_, node)| {
                let (label, b) = (node.label().or_else(|| node.value())?, node.bounds()?);
                let rect = Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
                (!label.is_empty() && screen.contains(rect.center())).then(|| (label.to_string(), rect))
            })
            .collect();
        shown.sort_by(|(_, a), (_, b)| a.min.y.total_cmp(&b.min.y).then(a.min.x.total_cmp(&b.min.x)));
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = shown;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_script() {
        let s = parse(
            "# c\nopen /tmp/x\nkey cmd+enter\ntype hi\\nthere\nwait idle 60\nwait children 1 30\nclick allow\nexpect test -f a\nquit\n",
        )
        .unwrap();
        assert_eq!(s[0], Step::Open("/tmp/x".into()));
        assert_eq!(s[1], Step::Key(Key::Enter, Modifiers::COMMAND));
        assert_eq!(s[2], Step::Type("hi\nthere".into()));
        assert_eq!(s[4], Step::Wait("children".into(), 1, 30.0));
        assert_eq!(s.last(), Some(&Step::Quit));
        let s = parse("press Commit #2\nmenu leo-code\ndrag a b -> c d\nsee All checks passed 20\ngone Saving 5").unwrap();
        assert_eq!(s[0], Step::Press("Commit #2".into(), PointerButton::Primary));
        assert_eq!(s[1], Step::Press("leo-code".into(), PointerButton::Secondary));
        assert_eq!(s[2], Step::Drag("a b".into(), "c d".into()));
        assert_eq!(s[3], Step::See("All checks passed".into(), true, 20.0));
        assert_eq!(s[4], Step::See("Saving".into(), false, 5.0));
        assert!(parse("drag a b").is_err());
        assert!(parse("key cmd+q").is_err());
        assert!(parse("wait idle soon").is_err());
    }

    #[test]
    fn parses_status_and_multiline_steps() {
        let s = parse("wait stopping 20\nexpect-status failed\nexpect-children 3\ntype-multiline a").unwrap();
        assert_eq!(s[0], Step::Wait("stopping".into(), 0, 20.0));
        assert_eq!(s[1], Step::ExpectStatus("failed".into()));
        assert_eq!(s[2], Step::ExpectChildren(3));
        assert_eq!(s[3], Step::TypeMultiline("a".into()));
        let m = parse("type-multiline one\\ntwo\\n\\nthree").unwrap();
        assert_eq!(m[0], Step::TypeMultiline("one\ntwo\n\nthree".into()));
        assert!(parse("expect-status busy").is_err());
        assert!(parse("wait idel 60").is_err(), "a misspelt wait word must not pass immediately");
        assert!(parse("expect-status").is_err());
        assert!(parse("expect-children many").is_err());
        assert_eq!(parse("select Create a.py").unwrap(), vec![Step::Select("Create a.py".into())]);
        assert!(parse("select").is_err());
        assert!(parse("expect-draft").is_err());
        assert_eq!(parse("expect-draft @src/app.rs").unwrap(), [Step::ExpectDraft("@src/app.rs".into())]);
    }
}

#[cfg(test)]
#[test]
#[ignore]
fn native_checkpoint_round_trip() {
    use crate::core::{Core, tests::TestDir};
    use crate::state::*;
    use crate::store::Store;
    use std::process::Command;
    let temp = TestDir::new();
    let repo = temp.0.join("workspace");
    let data = temp.0.join("data");
    std::fs::create_dir_all(&repo).unwrap();
    let file = repo.join("lib.rs");
    std::fs::write(&file, "before\n").unwrap();
    for args in [&["init", "-q"][..], &["add", "lib.rs"], &["commit", "-qm", "initial"]] {
        assert!(Command::new("git").current_dir(&repo).args(["-c", "user.name=test", "-c", "user.email=test@example.org"]).args(args).status().unwrap().success());
    }
    let root = repo.to_str().unwrap();
    let tree = crate::git::snapshot(root, std::time::Duration::from_secs(10)).unwrap();
    std::fs::write(&file, "after\n").unwrap();
    let core = Core::new(Store::open(data.clone()), || {});
    let project = core.open_project(root);
    for title in ["Audit keyboard navigation", "Check retry behavior", "Update workspace search"] {
        let id = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&id, |t| {
            t.title = title.into();
            t.turn = 1;
            t.final_text = Some("The command palette now keeps the selected result in view as you move through the list with the arrow keys.".into());
            let mut prompt = Item::new(Kind::User, title);
            prompt.snapshot = Some(tree.clone());
            t.items.push(prompt);
            for (name, result) in [
                ("Read src/ui/mod.rs", "Keyboard shortcuts"),
                (
                    "$ cargo test --locked ui::palette -- --test-threads=2",
                    "running 2 tests\ntest palette_search ... ok\ntest keyboard_selection ... ok",
                ),
                ("Read src/ui/palette.rs", "Command palette"),
            ] {
                let mut tool = Item::new(Kind::Tool, name);
                tool.detail = result.into();
                t.items.push(tool);
            }
            t.items.push(Item::new(Kind::Assistant, t.final_text.as_ref().unwrap()));
            t.touched_paths.push("lib.rs".into());
        });
    }
    drop(core);
    let script = temp.file("restore", b"sleep 0.4
key cmd+shift+a
shot dashboard
click agent-first
sleep 0.4
shot chat
type Preserve keyboard focus
expect-draft-exact Preserve keyboard focus
key cmd+t
type retry
key enter
sleep 0.2
expect-draft-exact
type Check backoff
expect-draft-exact Check backoff
key cmd+t
type Audit
shot switcher
key enter
sleep 0.3
expect-draft-exact Preserve keyboard focus
click tool-group-first
click command-closed
sleep 0.3
shot tools
click command-open
click tool-group-first
key ctrl+o
click tool-group-first
click tool-group-first
click command-open
key ctrl+o
key cmd+d
sleep 0.6
click checkpoints
click checkpoint-first
shot checkpoint
click undo
shot confirmation
expect grep -qx after lib.rs
click confirm-undo
sleep 0.6
expect grep -qx before lib.rs
expect-draft-exact Audit keyboard navigation\\n\\nPreserve keyboard focus
key cmd+d
shot restored
click redo
click confirm-redo
sleep 0.6
expect grep -qx after lib.rs
quit
");
    let out = std::env::var_os("LEO_REPORT_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| temp.0.join("report"));
    assert!(!out.join("report.md").exists());
    let status = Command::new("python3").args(["-c", "import subprocess; subprocess.run(['target/debug/leo-code'], check=True, timeout=60)"])
        .env("LEO_NO_UPDATE", "1").env("LEO_DATA_DIR", data).env("LEO_SCRIPT", script).env("LEO_REPORT_DIR", &out).status().unwrap();
    assert!(status.success());
    let report = std::fs::read_to_string(out.join("report.md")).unwrap();
    assert!(report.contains("steps, 0 failed,"), "{report}");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "after\n");
}

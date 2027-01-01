use super::*;
use crate::core::{AUTO_DETAIL, CHECK_FIX, REVIEW_FIX, STEER_DETAIL};
use crate::state::{Checked, ReviewBy, Reviewed};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mark {
    Done,
    Back,
    Running,
    Next,
    Yours,
}

#[derive(Debug, PartialEq)]
pub(super) struct Step {
    mark: Mark,
    name: &'static str,
    note: String,
}

fn step(mark: Mark, name: &'static str, note: impl Into<String>) -> Step {
    Step { mark, name, note: note.into() }
}

fn by_agent(step: &Step) -> bool {
    matches!(step.name, "Build" | "Fix")
}

fn steps(t: &Thread, review: bool, merged: Option<bool>) -> Vec<Step> {
    if !t.loaded || t.harness.changed.is_none() && t.touched_paths.is_empty() {
        return vec![];
    }
    let asked = |i: &Item| {
        i.kind == Kind::User && i.detail != STEER_DETAIL && i.detail != AUTO_DETAIL && !i.text.starts_with(CHECK_FIX) && !i.text.starts_with(REVIEW_FIX)
    };
    let from = t.items.iter().rposition(asked).map_or(0, |n| n + 1);
    let who = t.provider.short_label();
    let mut steps = vec![step(Mark::Done, "Build", who)];
    for item in &t.items[from..] {
        match item.kind {
            Kind::User if item.detail != STEER_DETAIL && steps.last().is_some_and(|s| s.mark == Mark::Back) => steps.push(step(Mark::Done, "Fix", who)),
            Kind::Check { state, .. } => {
                let (mark, note) = match state {
                    Checked::Running => (Mark::Running, "running"),
                    Checked::Passed => (Mark::Done, "passed"),
                    Checked::Failed => (Mark::Back, "failed"),
                    Checked::Stopped => (Mark::Back, "stopped"),
                };
                steps.push(step(mark, "Check", note));
            }
            Kind::Review { by, state } => {
                let by = by.short_label();
                let (mark, note) = match state {
                    Reviewed::Running => (Mark::Running, by.to_string()),
                    Reviewed::Found(0) => (Mark::Done, format!("{by} · no findings")),
                    Reviewed::Found(n) => (Mark::Back, format!("{by} · {n} to fix")),
                    Reviewed::Failed => (Mark::Back, format!("{by} · failed")),
                };
                steps.push(step(mark, "Review", note));
            }
            _ => {}
        }
    }
    let working = t.busy();
    let idle_step = steps.iter().all(|s| s.mark != Mark::Running);
    if let Some(last) = steps.last_mut().filter(|s| by_agent(s) && idle_step) {
        if working {
            last.mark = Mark::Running;
        } else if t.did_not_finish() {
            last.mark = Mark::Back;
            last.note = format!("{who} · did not finish");
        }
    }
    if review && working && steps.last().is_some_and(|s| s.name != "Review") {
        steps.push(step(Mark::Next, "Review", ""));
    }
    if let Some(merged) = merged {
        let ready = !working && steps.last().is_some_and(|s| s.mark == Mark::Done);
        steps.push(match (merged, ready) {
            (true, _) => step(Mark::Done, "Your merge", "merged"),
            (false, true) => step(Mark::Yours, "Your merge", ""),
            (false, false) => step(Mark::Next, "Your merge", ""),
        });
    }
    steps
}

fn current(steps: &[Step]) -> Option<&Step> {
    let first = |mark| steps.iter().find(|s| s.mark == mark);
    first(Mark::Running).or_else(|| first(Mark::Yours)).or_else(|| steps.iter().rev().find(|s| s.mark != Mark::Next))
}

impl App {
    pub(super) fn task_steps(&self) -> Vec<Step> {
        let Some((_, t)) = self.focused.as_ref().filter(|(_, t)| !t.project.is_empty() || t.captain.is_some()) else { return vec![] };
        let (review, worktree) = {
            let st = self.core.lock();
            let review = st.project(&t.project).is_some_and(|p| p.checks.review != ReviewBy::Off);
            (review, st.own_worktree(t).is_some())
        };
        let merged = match self.pr_state() {
            Some(state) => Some(state.eq_ignore_ascii_case("merged")),
            None => worktree.then_some(false),
        };
        steps(t, review, merged)
    }

    pub(super) fn task_rows(&mut self, ui: &mut Ui, steps: &[Step], open: bool) {
        let shown = if open { steps.iter().collect() } else { current(steps).into_iter().collect::<Vec<_>>() };
        for s in shown {
            let (glyph, mark) = match s.mark {
                Mark::Done => (Some(icon::CHECK), p().good),
                Mark::Back => (Some(icon::ARROW_COUNTER_CLOCKWISE), p().muted),
                Mark::Running => (None, p().running),
                Mark::Yours => (None, p().warn),
                Mark::Next => (Some(icon::CIRCLE), p().faint),
            };
            let ink = match s.mark {
                Mark::Running | Mark::Yours => mark,
                Mark::Next => p().faint,
                _ => p().text,
            };
            let note = if s.mark == Mark::Running { mark } else { p().muted };
            let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::hover());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{} {}", s.name, s.note)));
            let at = rect.left_center() + egui::vec2(16.0, 0.0);
            match glyph {
                Some(glyph) => drop(ui.painter().text(at, egui::Align2::CENTER_CENTER, glyph, icon_font(12.0), mark)),
                None => drop(ui.painter().circle_filled(at, 3.5, mark)),
            }
            let name = ui.painter().text(rect.left_center() + egui::vec2(32.0, 0.0), egui::Align2::LEFT_CENTER, s.name, egui::FontId::proportional(13.0), ink);
            let room = (rect.right() - 8.0 - name.right() - 12.0).max(0.0);
            let mut job = egui::text::LayoutJob::simple_singleline(s.note.clone(), egui::FontId::proportional(12.0), note);
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let at = egui::pos2(rect.right() - 8.0 - galley.size().x, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(at, galley, note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(steps: &[Step]) -> Vec<(Mark, &str, &str)> {
        steps.iter().map(|s| (s.mark, s.name, s.note.as_str())).collect()
    }

    #[test]
    fn a_task_reads_from_the_last_request_and_collapses_to_the_step_in_hand() {
        let dir = crate::core::tests::TestDir::new();
        let core = Core::new(crate::store::Store::open(dir.0.clone()), || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let id = core.new_thread(&project, Provider::Claude, "default", None);
        let mut t = core.lock().thread(&id).unwrap().clone();
        t.loaded = true;
        t.items.push(Item::new(Kind::User, "Add it"));
        assert!(steps(&t, true, Some(false)).is_empty());
        t.touched_paths.push("src/a.rs".into());
        t.items.push(Item::new(Kind::Check { state: Checked::Passed, ms: 5, then: None }, ""));
        t.items.push(Item::new(Kind::Review { by: Provider::Codex, state: Reviewed::Found(2) }, ""));
        t.items.push(Item::new(Kind::User, format!("{REVIEW_FIX} in `a.rs:1`")));
        t.status = Status::Running;
        let now = steps(&t, true, Some(false));
        assert_eq!(lines(&now), [
            (Mark::Done, "Build", "Claude"),
            (Mark::Done, "Check", "passed"),
            (Mark::Back, "Review", "Codex · 2 to fix"),
            (Mark::Running, "Fix", "Claude"),
            (Mark::Next, "Review", ""),
            (Mark::Next, "Your merge", ""),
        ]);
        assert_eq!(current(&now).map(|s| s.name), Some("Fix"));
        t.status = Status::Idle;
        t.items.push(Item::new(Kind::Review { by: Provider::Codex, state: Reviewed::Found(0) }, ""));
        let ready = steps(&t, true, Some(false));
        assert_eq!(current(&ready).map(|s| (s.name, s.mark)), Some(("Your merge", Mark::Yours)));
        assert_eq!(current(&steps(&t, true, None)).map(|s| s.name), Some("Review"));
    }
}

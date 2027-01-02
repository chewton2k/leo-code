use super::*;
use crate::core::checks::{self, Row};
use crate::core::{AUTO_DETAIL, REVIEW_FIX, STEER_DETAIL};
use crate::state::Reviewed;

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

fn task(t: &Thread) -> &[Item] {
    let asked = |i: &Item| i.kind == Kind::User && i.detail != STEER_DETAIL && i.detail != AUTO_DETAIL && !i.text.starts_with(REVIEW_FIX);
    &t.items[t.items.iter().rposition(asked).map_or(0, |n| n + 1)..]
}

fn steps(t: &Thread, check: Option<&Row>, checked: bool, merged: Option<bool>) -> Vec<Step> {
    if !t.loaded || t.harness.changed.is_none() && t.touched_paths.is_empty() {
        return vec![];
    }
    let who = t.provider.short_label();
    let mut steps = vec![step(Mark::Done, "Build", who)];
    if let Some(row) = check {
        steps.push(match row.mark {
            checks::Mark::Checking => step(Mark::Running, "Check", "running"),
            checks::Mark::Fixing => step(Mark::Running, "Check", row.title.to_lowercase()),
            checks::Mark::Good => step(Mark::Done, "Check", row.title.to_lowercase()),
            _ => step(Mark::Back, "Check", row.title.to_lowercase()),
        });
    }
    let asked = task(t);
    let in_check = checks::latest(asked).and_then(|c| checks::review_of(asked, &c.id)).map(|r| r.id.as_str());
    if let Some(Kind::Review { by, state }) = asked.iter().rev().find(|i| matches!(i.kind, Kind::Review { .. }) && in_check != Some(i.id.as_str())).map(|i| &i.kind) {
        let by = by.short_label();
        let (mark, note) = match state {
            Reviewed::Running => (Mark::Running, by.to_string()),
            Reviewed::Found(0) => (Mark::Done, format!("{by} · no findings")),
            Reviewed::Found(n) => (Mark::Back, format!("{by} · {n} to fix")),
            Reviewed::Failed => (Mark::Back, format!("{by} · failed")),
        };
        steps.push(step(mark, "Review", note));
    }
    let working = t.busy();
    if steps.iter().all(|s| s.mark != Mark::Running) {
        if working && steps.len() > 1 {
            steps.push(step(Mark::Running, "Fix", who));
        } else if working {
            steps[0].mark = Mark::Running;
        } else if t.did_not_finish() {
            steps[0] = step(Mark::Back, "Build", format!("{who} · did not finish"));
        }
    }
    if checked && working && check.is_none() {
        steps.push(step(Mark::Next, "Check", ""));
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
        let (checked, worktree) = {
            let st = self.core.lock();
            (checks::plan(&st, t).is_some(), st.own_worktree(t).is_some())
        };
        let merged = match self.pr_state() {
            Some(state) => Some(state.eq_ignore_ascii_case("merged")),
            None => worktree.then_some(false),
        };
        let check = checks::latest(task(t)).map(|i| checks::row(t, i, self.core.checking(&i.id)));
        steps(t, check.as_ref(), checked, merged)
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
    use crate::core::CHECK_FIX;
    use crate::state::Checked;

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
        let read = |t: &Thread, merged| steps(t, checks::latest(task(t)).map(|i| checks::row(t, i, None)).as_ref(), true, merged);
        assert!(read(&t, Some(false)).is_empty());
        t.touched_paths.push("src/a.rs".into());
        t.status = Status::Running;
        assert_eq!(lines(&read(&t, Some(false))), [(Mark::Running, "Build", "Claude"), (Mark::Next, "Check", ""), (Mark::Next, "Your merge", "")]);
        t.status = Status::Idle;
        let check = |state| Item::new(Kind::Check { state, ms: 5, then: None, tries: Default::default() }, "cargo test");
        t.items.push(check(Checked::Failed));
        assert_eq!(lines(&read(&t, None)), [(Mark::Done, "Build", "Claude"), (Mark::Back, "Check", "1 thing to fix")]);
        let mut fix = Item::new(Kind::User, CHECK_FIX);
        fix.detail = AUTO_DETAIL.into();
        t.items.push(fix);
        t.status = Status::Running;
        assert_eq!(current(&read(&t, Some(false))).map(|s| s.note.clone()).as_deref(), Some("fixing 1 thing"));
        t.status = Status::Idle;
        t.items.push(check(Checked::Passed));
        let ready = read(&t, Some(false));
        assert_eq!(lines(&ready), [(Mark::Done, "Build", "Claude"), (Mark::Done, "Check", "looks good"), (Mark::Yours, "Your merge", "")]);
        assert_eq!(current(&ready).map(|s| s.name), Some("Your merge"));
        t.items.push(Item::new(Kind::Review { by: Provider::Codex, state: Reviewed::Found(2) }, ""));
        t.items.push(Item::new(Kind::User, format!("{REVIEW_FIX} in `a.rs:1`")));
        t.status = Status::Running;
        assert_eq!(lines(&read(&t, None)).last(), Some(&(Mark::Running, "Fix", "Claude")));
    }
}

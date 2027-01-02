use super::*;
use crate::core::AUTO_DETAIL;

const CHECKS_FAILED: &str = "checks failed";

#[derive(Default)]
pub(super) struct Visit {
    thread: Option<String>,
    pending: bool,
    after: Option<String>,
    sent: Option<String>,
    beside: Option<String>,
}

fn last_sent(t: &Thread) -> Option<&str> {
    t.items.iter().rev().find(|i| i.kind == Kind::User && i.detail != AUTO_DETAIL).map(|i| i.id.as_str())
}

fn marks(t: &Thread) -> bool {
    t.loaded && !t.is_worker() && !t.is_side_chat()
}

pub(super) fn opening_message<'a>(st: &crate::state::State, t: &'a Thread) -> Option<&'a str> {
    if t.busy() || t.is_worker() || t.is_side_chat() {
        return None;
    }
    let asked = crate::core::last_request(&t.items)?;
    let mine = !asked.text.starts_with("[leo]") && !st.schedules.iter().any(|s| s.prompt == asked.text);
    mine.then_some(asked.id.as_str())
}

fn since<'a>(t: &'a Thread, after: &str) -> &'a [Item] {
    t.items.iter().rposition(|i| i.id == after).map_or(&[], |at| &t.items[at + 1..])
}

fn summary(t: &Thread, after: &str) -> (String, bool) {
    if t.busy() {
        return ("New".into(), false);
    }
    let missed = since(t, after);
    let replies = thread::last_replies(missed, false).len();
    if replies > 1 {
        return (format!("New · {replies} replies"), false);
    }
    let files = t.harness.changed.filter(|c| c.turn == t.turn).map(|c| c.files);
    let failed = missed.iter().rev().find_map(|i| match i.kind {
        Kind::Check { state: Checked::Passed, .. } => Some(false),
        Kind::Check { state: Checked::Failed, .. } => Some(true),
        _ => None,
    });
    let mut text = "New".to_string();
    if let Some(n) = files {
        text += &format!(" · {n} file{} changed", if n == 1 { "" } else { "s" });
    }
    if let Some(failed) = failed {
        text += if files.is_some() { ", " } else { " · " };
        text += if failed { CHECKS_FAILED } else { "checks passed" };
    }
    (text, failed == Some(true))
}

pub(super) fn new_line(ui: &mut Ui, t: &Thread, after: &str) {
    let (text, failed) = summary(t, after);
    let font = crate::theme::reading(13.0);
    let mut job = egui::text::LayoutJob::default();
    let plain = if failed { text.strip_suffix(CHECKS_FAILED).unwrap_or(&text) } else { &text };
    job.append(plain, 0.0, egui::TextFormat::simple(font.clone(), p().faint));
    if failed {
        job.append(CHECKS_FAILED, 0.0, egui::TextFormat::simple(font, p().bad));
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width((ui.available_width() - 40.0).max(1.0));
    let galley = ui.painter().layout_job(job);
    ui.add_space(4.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), galley.size().y), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &text));
    let line = (rect.left() + galley.size().x + 14.0)..=rect.right();
    ui.painter().hline(line, rect.center().y, Stroke::new(1.0, p().line));
    ui.painter().galley(rect.min, galley, p().faint);
    ui.add_space(4.0);
}

impl App {
    pub(super) fn watch_visit(&mut self, focused: bool) {
        let beside = self.beside_on_screen().filter(|_| focused);
        if beside != self.visit.beside.as_deref() {
            let beside = beside.map(str::to_owned);
            if let Some(left) = std::mem::replace(&mut self.visit.beside, beside) {
                let read = self.core.lock().thread(&left).filter(|t| marks(t)).and_then(|t| t.items.iter().rev().find(|i| i.done).map(|i| i.id.clone()));
                if read.is_some() {
                    self.core.set_thread(&left, |t| t.read_to = read);
                }
            }
        }
        let here = self.thread.clone().filter(|_| focused && self.thread_view_visible() && !self.remote_open());
        if here != self.visit.thread {
            self.end_visit();
            self.visit = Visit { pending: here.is_some(), thread: here, beside: self.visit.beside.take(), ..Default::default() };
        }
    }

    pub(super) fn end_visit(&mut self) {
        let beside = self.visit.beside.take();
        let Visit { thread: Some(left), pending: false, .. } = std::mem::replace(&mut self.visit, Visit { beside, ..Default::default() }) else { return };
        let Some((_, t)) = self.focused.as_ref().filter(|(_, t)| t.id == left && marks(t)) else { return };
        let Some(read) = t.items.iter().rev().find(|i| i.done).map(|i| i.id.clone()) else { return };
        if t.read_to.as_ref() != Some(&read) {
            self.core.set_thread(&left, |t| t.read_to = Some(read));
        }
    }

    pub(super) fn begin_visit(&mut self) {
        let Some((_, t)) = &self.focused else { return };
        if self.visit.thread.as_ref() != Some(&t.id) || !t.loaded {
            return;
        }
        let sent = last_sent(t);
        if std::mem::take(&mut self.visit.pending) {
            self.visit.after = t.read_to.clone().filter(|after| self.first_new(t, after).is_some());
            self.visit.sent = sent.map(str::to_owned);
        } else if self.visit.after.is_some() && self.visit.sent.as_deref() != sent {
            self.visit.after = None;
        }
    }

    pub(super) fn left_off<'a>(&'a self, t: &'a Thread) -> Option<&'a str> {
        let reading = self.visit.thread.as_ref() == Some(&t.id);
        let after = if reading { self.visit.after.as_deref() } else { t.read_to.as_deref() };
        after.filter(|_| marks(t) && !self.in_side_chat && !self.in_beside)
    }

    pub(super) fn first_new<'a>(&self, t: &'a Thread, after: &str) -> Option<&'a str> {
        let hide = self.tools_hidden && !self.details;
        since(t, after).iter()
            .find(|i| (self.details || i.kind != Kind::Thinking) && !(hide && i.kind == Kind::Tool && !i.failed(t.provider)) && !thread::resume_notice(i))
            .map(|i| i.id.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;

    fn app(dir: &TestDir) -> (App, String, [String; 2]) {
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let ids = [(); 2].map(|_| app.core.new_thread(&project, Provider::Claude, "default", None));
        (app, project, ids)
    }

    fn stage() -> egui::Context {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        ctx
    }

    fn seen(ctx: &egui::Context, app: &mut App) -> Vec<(String, f32)> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 1600.0));
        let mut shapes = vec![];
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            shapes = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, false));
            }).shapes;
        }
        shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if s.clip_rect.intersects(t.visual_bounding_rect()) => Some((t.galley.text().to_string(), t.pos.y)),
            _ => None,
        }).collect()
    }

    fn at(words: &[(String, f32)], text: &str) -> Option<f32> {
        words.iter().find(|(word, _)| word.trim() == text).map(|(_, y)| *y)
    }

    #[test]
    fn a_line_marks_what_came_while_you_were_away() {
        let dir = TestDir::new();
        let (mut app, project, [a, b]) = app(&dir);
        let ctx = stage();
        let say = |app: &App, kind: Kind, text: &str| app.core.edit(&a, |t| t.items.push(Item::new(kind, text)));
        let check = |state| Kind::Check { state, ms: 5, then: None, tries: Default::default() };
        let line = |words: &[(String, f32)]| words.iter().find(|(word, _)| word == "New" || word.starts_with("New ·")).cloned();
        let visit = |app: &mut App, id: &str| {
            app.open_thread(project.clone(), id.to_string());
            seen(&ctx, app)
        };
        say(&app, Kind::User, "Ask one");
        say(&app, Kind::Assistant, "Reply one");
        assert_eq!(line(&visit(&mut app, &a)), None);
        say(&app, Kind::Assistant, "Reply watched");
        assert_eq!(line(&seen(&ctx, &mut app)), None);

        visit(&mut app, &b);
        let left = app.core.lock().thread(&a).unwrap().clone();
        assert_eq!(left.read_to, left.items.last().map(|i| i.id.clone()));
        assert_eq!(line(&visit(&mut app, &a)), None);

        visit(&mut app, &b);
        say(&app, Kind::Assistant, "Reply two");
        say(&app, check(Checked::Failed), "cargo test");
        app.core.edit(&a, |t| t.harness.changed = Some(TurnChanged { turn: t.turn, files: 3, added: 1, removed: 1 }));
        let words = visit(&mut app, &a);
        let (text, y) = line(&words).unwrap();
        assert_eq!(text, "New · 3 files changed, checks failed");
        assert!(at(&words, "Reply watched").unwrap() < y && y < at(&words, "Reply two").unwrap());

        say(&app, Kind::User, "Ask two");
        assert_eq!(line(&seen(&ctx, &mut app)), None);

        visit(&mut app, &b);
        for n in 0..3 {
            say(&app, Kind::User, &format!("Ask again {n}"));
            say(&app, Kind::Assistant, &format!("Answer {n}"));
        }
        assert_eq!(line(&visit(&mut app, &a)).unwrap().0, "New · 3 replies");

        visit(&mut app, &b);
        app.core.edit(&a, |t| t.items.truncate(2));
        say(&app, Kind::Assistant, "After the rewind");
        assert_eq!(line(&visit(&mut app, &a)), None);
    }

    #[test]
    fn a_chat_read_beside_has_no_line_when_it_becomes_the_main_one() {
        let dir = TestDir::new();
        let (mut app, project, [a, b]) = app(&dir);
        let ctx = stage();
        let say = |app: &App, text: &str| app.core.edit(&a, |t| t.items.push(Item::new(Kind::Assistant, text)));
        let step = |app: &mut App| {
            app.watch_visit(true);
            seen(&ctx, app)
        };
        say(&app, "Reply one");
        app.open_thread(project.clone(), a.clone());
        step(&mut app);
        app.open_thread(project.clone(), b);
        step(&mut app);
        app.open_beside(&a);
        step(&mut app);
        say(&app, "Reply two");
        step(&mut app);
        app.open_thread(project, a);
        app.beside = None;
        let words = step(&mut app);
        assert!(at(&words, "Reply two").is_some() && at(&words, "New").is_none(), "{words:?}");
    }

    #[test]
    fn a_reply_left_half_written_sits_below_the_line() {
        let dir = TestDir::new();
        let (mut app, project, [a, b]) = app(&dir);
        let ctx = stage();
        app.core.edit(&a, |t| {
            t.status = Status::Running;
            t.items = vec![Item::new(Kind::User, "Ask"), Item { done: false, ..Item::new(Kind::Assistant, "Half") }];
        });
        app.open_thread(project.clone(), a.clone());
        seen(&ctx, &mut app);
        app.open_thread(project.clone(), b);
        seen(&ctx, &mut app);
        app.open_thread(project, a.clone());
        let words = seen(&ctx, &mut app);
        assert!(at(&words, "New").unwrap() < at(&words, "Half").unwrap());
        app.core.edit(&a, |t| {
            t.status = Status::Idle;
            (t.items[1].text, t.items[1].done) = ("Whole".into(), true);
        });
        assert!(at(&seen(&ctx, &mut app), "New").is_some());
    }

    #[test]
    fn a_finished_chat_can_open_at_your_last_message() {
        let open = |at_last: bool, change: &dyn Fn(&mut Thread)| {
            let dir = TestDir::new();
            let (mut app, project, [a, _]) = app(&dir);
            let mut settings = app.core.lock().settings.clone();
            settings.open_at_last = at_last;
            app.core.save_settings(settings);
            app.core.edit(&a, |t| {
                for n in 0..3 {
                    t.items.push(Item::new(Kind::User, format!("Ask {n}")));
                    t.items.push(Item::new(Kind::Assistant, "A reply line.\n\n".repeat(120)));
                }
                change(t);
            });
            app.open_thread(project, a);
            let asked = app.core.lock().threads.iter().find_map(|t| t.items.get(4).map(|i| i.text.clone())).unwrap();
            at(&seen(&stage(), &mut app), &asked)
        };
        assert_eq!(open(false, &|_| {}), None);
        assert!(open(true, &|_| {}).is_some_and(|y| y < 140.0));
        assert_eq!(open(true, &|t| t.status = Status::Running), None);
        assert_eq!(open(true, &|t| t.items[4].text = "[leo] A job from captain Ada".into()), None);
        let steered = |t: &mut Thread| t.items.push(Item { detail: AUTO_DETAIL.into(), ..Item::new(Kind::User, "[leo] Checks failed") });
        assert!(open(true, &steered).is_some());
    }
}

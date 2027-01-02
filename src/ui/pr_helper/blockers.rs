use super::*;
use crate::core::pr_helper::PullEdit;
use crate::git::Check;
use crate::state::Made;

const WIDE: f32 = 720.0;
const WAIT: Duration = Duration::from_secs(45);
const AGAIN: Duration = Duration::from_secs(5);
const STEPS_AGAIN: Duration = Duration::from_secs(15);
const STEP_INDENT: f32 = 22.0;

type StepsRead = Result<github::CheckSteps, String>;

#[derive(Default)]
pub(super) struct Steps {
    open: HashSet<String>,
    pub read: HashMap<String, (Instant, StepsRead)>,
    jobs: HashMap<String, Job<StepsRead>>,
}

impl Steps {
    pub(super) fn key(check: &Check) -> String {
        format!("{}\n{}\n{:?}", check.name, check.link, check.state)
    }

    fn poll(&mut self, ctx: &egui::Context, cwd: &str, pr: &Pr, check: &Check) {
        let key = Self::key(check);
        if let Some(found) = self.jobs.get(&key).and_then(take) {
            self.jobs.remove(&key);
            match self.read.get_mut(&key) {
                Some((at, Ok(_))) if found.is_err() => *at = Instant::now(),
                _ => {
                    self.read.insert(key.clone(), (Instant::now(), found));
                }
            }
        }
        let pending = check.state == CheckState::Pending;
        let due = match self.read.get(&key) {
            None => true,
            Some((at, Ok(_))) => pending && at.elapsed() >= STEPS_AGAIN,
            Some((_, Err(_))) => false,
        };
        if due && !self.jobs.contains_key(&key) {
            let (cwd, check) = (cwd.to_string(), check.clone());
            let pr = Pr { url: pr.url.clone(), head: pr.head.clone(), ..Default::default() };
            self.jobs.insert(key, spawn_job(ctx, move || github::check_steps(&cwd, &pr, &check)));
        }
        if pending {
            ctx.request_repaint_after(STEPS_AGAIN);
        }
    }

    pub(super) fn forget(&mut self) {
        self.read.clear();
        self.jobs.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum PullAct {
    Open,
    Explain,
    Review,
    Fix,
    Merge,
}

enum Do {
    Fix(Vec<Check>, Vec<u64>),
    Push,
    Log(Sub),
    Change(Made),
    Resolve,
    Merge,
    Verdict(bool),
    Edit(PullEdit),
}

#[derive(Default)]
pub(super) struct Fixes {
    pub thread: Option<Thread>,
    pub running: bool,
    pub busy: bool,
    pub checks: bool,
    pub comments: Vec<u64>,
    pub made: Option<Made>,
    pub pushing: bool,
}

impl Fixes {
    pub(super) fn read(app: &App, pull: &PullInfo) -> Self {
        let Some(t) = branch_thread(app, pull) else { return Self::default() };
        let run = app.core.pull_run(&t.id);
        let busy = app.core.lock().working(&t.id);
        let watch = t.harness.pull.of(pull.pr.number);
        let running = run.preparing || t.harness.pull.number == pull.pr.number && watch.fixing.is_some() && (busy || t.uncommitted());
        let (checks, comments) = match &watch.fixing {
            _ if run.preparing => run.wants,
            Some(f) if running => (f.checks, f.comments.clone()),
            _ => Default::default(),
        };
        let made = watch.made.filter(|_| !pull.pr.fork && watch.committed == pull.pr.head);
        Self { thread: Some(t), running, busy, checks, comments, made, pushing: run.pushing }
    }

    pub(super) fn who(&self) -> &'static str {
        self.thread.as_ref().map_or("The agent", |t| t.provider.short_label())
    }

    pub(super) fn held(&self) -> Option<&'static str> {
        if self.made.is_some() {
            Some("Push the fix that is ready first")
        } else if self.busy || self.running {
            Some("Waiting for the agent to finish")
        } else {
            None
        }
    }

    pub(super) fn fixed(&self, id: u64) -> bool {
        self.made.as_ref().is_some_and(|m| m.comments.contains(&id))
    }
}

pub(super) fn start_fix(ctx: &egui::Context, app: &mut App, pull: &PullInfo, only: &Pr) {
    match branch_thread(app, pull) {
        Some(t) => {
            let dir = thread_dir(&app.core.lock(), &t);
            app.core.fix_pull(&t.id, &dir, only, true);
        }
        None => app.start_asking(ctx, entry(pull), issues::Ask { pull: only.clone(), work: issues::Work::Fix(None) }),
    }
}

pub(super) fn word_button(ui: &mut Ui, label: &str, why_not: Option<&str>) -> bool {
    let ink = if why_not.is_some() { p().faint } else { p().text };
    let button = egui::Button::new(RichText::new(label).size(12.5).color(ink)).frame_when_inactive(false).corner_radius(8).min_size(egui::vec2(0.0, 26.0));
    let response = ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 7.0;
        ui.add_enabled(why_not.is_none(), button)
    }).inner;
    match why_not {
        Some(why) => response.on_disabled_hover_text(why).clicked(),
        None => response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked(),
    }
}

pub(in crate::ui) fn spin(ui: &mut Ui, size: f32, color: Color32) {
    if ui.style().animation_time > 0.0 {
        ui.add(egui::Spinner::new().size(size).color(color));
    } else {
        ui.add_sized([size, size], egui::Label::new(ico(icon::CIRCLE_NOTCH).size(size).color(color)));
    }
}

#[derive(Clone, Copy)]
enum Lead {
    Icon(&'static str, Color32),
    Spin(Color32),
}

impl Lead {
    fn show(self, ui: &mut Ui) {
        match self {
            Self::Icon(glyph, color) => {
                ui.add_sized([16.0, 16.0], egui::Label::new(ico(glyph).size(15.0).color(color)));
            }
            Self::Spin(color) => spin(ui, 14.0, color),
        }
    }
}

struct Press {
    label: String,
    primary: bool,
    why_not: Option<&'static str>,
    tip: &'static str,
    act: Do,
}

impl Press {
    fn new(label: impl Into<String>, act: Do) -> Self {
        Self { label: label.into(), primary: true, why_not: None, tip: "", act }
    }

    fn quiet(self) -> Self {
        Self { primary: false, ..self }
    }

    fn held(self, why_not: Option<&'static str>) -> Self {
        Self { why_not, ..self }
    }

    fn tip(self, tip: &'static str) -> Self {
        Self { tip, ..self }
    }

    fn show(self, ui: &mut Ui, width: f32) -> Option<Do> {
        let button = if self.primary { primary_button(&self.label) } else { secondary_button(&self.label) };
        let mut response = ui.add_enabled(self.why_not.is_none(), button.min_size(egui::vec2(width, 30.0)));
        if let Some(why) = self.why_not {
            response = response.on_disabled_hover_text(why);
        } else if !self.tip.is_empty() {
            response = response.on_hover_text(self.tip);
        }
        response.clicked().then_some(self.act)
    }
}

#[derive(Default)]
struct Step {
    lead: Option<Lead>,
    face: Option<String>,
    words: String,
    buttons: Vec<Press>,
}

impl Step {
    fn say(lead: Lead, words: impl Into<String>) -> Self {
        Self { lead: Some(lead), words: words.into(), ..Self::default() }
    }

    fn press(button: Press) -> Self {
        Self { buttons: vec![button], ..Self::default() }
    }

    fn with(mut self, button: Press) -> Self {
        self.buttons.push(button);
        self
    }

    fn is_empty(&self) -> bool {
        self.words.is_empty() && self.buttons.is_empty()
    }

    fn said(&self, ui: &mut Ui) {
        if self.words.is_empty() {
            return;
        }
        ui.spacing_mut().item_spacing.x = 7.0;
        if let Some(who) = &self.face {
            person(ui, who, login_face(who).as_deref(), 18.0);
        }
        if let Some(lead) = self.lead {
            lead.show(ui);
        }
        ui.add(egui::Label::new(RichText::new(&self.words).size(13.0).color(p().muted)).truncate());
    }

    fn beside(self, ui: &mut Ui) -> Option<Do> {
        let mut act = None;
        let words = ui.painter().layout_no_wrap(self.words.clone(), egui::FontId::proportional(13.0), p().muted).size().x;
        let lead = [self.face.is_some(), self.lead.is_some()].iter().filter(|on| **on).count() as f32 * 26.0;
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let said = Self { buttons: vec![], ..Self { lead: self.lead, face: self.face, words: self.words, buttons: vec![] } };
            for button in self.buttons.into_iter().rev() {
                act = button.show(ui, 0.0).or(act.take());
            }
            if !said.words.is_empty() {
                ui.allocate_ui_with_layout(egui::vec2(words + lead + 2.0, 30.0), Layout::left_to_right(Align::Center), |ui| said.said(ui));
            }
        });
        act
    }

    fn below(self, ui: &mut Ui) -> Option<Do> {
        let mut act = None;
        let width = ui.available_width();
        let one_row = self.buttons.len() < 2;
        if !self.words.is_empty() && !one_row {
            ui.horizontal(|ui| self.said(ui));
            ui.add_space(2.0);
        }
        if self.words.is_empty() || !one_row {
            let each = (width - 8.0 * (self.buttons.len() as f32 - 1.0)) / self.buttons.len().max(1) as f32;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for button in self.buttons {
                    act = button.show(ui, each).or(act.take());
                }
            });
            return act;
        }
        ui.allocate_ui_with_layout(egui::vec2(width, 30.0), Layout::right_to_left(Align::Center), |ui| {
            let mut rest = self;
            for button in std::mem::take(&mut rest.buttons) {
                act = button.show(ui, 0.0);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| rest.said(ui));
        });
        act
    }
}

fn mark(ui: &mut Ui, lead: Lead, word: &str, content: impl FnOnce(&mut Ui)) {
    let galley = ui.painter().layout_no_wrap(word.to_owned(), egui::FontId::proportional(13.0), p().muted);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(galley.size().x + 38.0, 28.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, word));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response)) {
        ui.painter().rect_filled(rect, 8, p().wash);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let at = egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), egui::Vec2::splat(16.0));
    lead.show(&mut ui.new_child(egui::UiBuilder::new().max_rect(at).layout(Layout::centered_and_justified(egui::Direction::TopDown))));
    ui.painter().galley(egui::pos2(rect.left() + 30.0, rect.center().y - galley.size().y / 2.0), galley, p().muted);
    let width = (ui.ctx().content_rect().width() - 40.0).clamp(150.0, 264.0);
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            menu_list(ui);
            ui.set_width(width);
            content(ui);
        });
}

fn heading(ui: &mut Ui, title: &str, detail: &str) {
    Frame::new().inner_margin(Margin::symmetric(8, 0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new(title).font(medium(13.0)).color(p().text));
            if !detail.is_empty() {
                ui.label(RichText::new(detail).size(12.5).color(p().faint));
            }
        });
    });
}

fn choices(ui: &mut Ui, buttons: Vec<Press>) -> Option<Do> {
    let mut act = None;
    if buttons.is_empty() {
        return act;
    }
    Frame::new().inner_margin(Margin { left: 8, right: 8, top: 6, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        for button in buttons {
            let button = if matches!(button.act, Do::Change(_)) { button.quiet() } else { button };
            act = button.show(ui, ui.available_width()).or(act.take());
        }
    });
    if act.is_some() {
        egui::Popup::close_all(ui.ctx());
    }
    act
}

fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

fn names(list: impl IntoIterator<Item = String>) -> String {
    let mut out: Vec<String> = vec![];
    for name in list {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out.join(", ")
}

pub(super) fn reviewing(pull: &PullInfo) -> Option<&str> {
    let viewer = &pull.standing.viewer;
    let given = || pull.reviewers.iter().find(|r| r.login.eq_ignore_ascii_case(viewer)).map_or("", |r| r.state.as_str());
    (!pull.mine && !viewer.is_empty()).then(given)
}

fn push_step(fixes: &Fixes, merge: Option<Press>) -> Option<Step> {
    if fixes.pushing {
        return Some(Step::say(Lead::Spin(p().running), "Pushing…"));
    }
    let n = fixes.made.as_ref()?.fixes();
    let words = format!("{} ready", if n == 1 { "1 fix".to_string() } else { format!("{n} fixes") });
    let step = Step::say(Lead::Icon(icon::CHECK, p().good), words);
    Some(merge.into_iter().fold(step, Step::with).with(Press::new("Push", Do::Push).tip("Sends the fix to this pull request")))
}

const TESTS: egui::Vec2 = egui::vec2(360.0, 560.0);

fn check_rows(ui: &mut Ui, pr: &Pr, cwd: &str, steps: &mut Steps, fix: Option<Option<&'static str>>) -> Option<Do> {
    let mut act = None;
    let tall = (ui.ctx().content_rect().height() * 0.6).clamp(160.0, TESTS.y);
    slim_bar(ui);
    egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (at, check) in pr.checks.iter().enumerate() {
            let (glyph, color) = check_mark(check.state);
            let failed = check.state == CheckState::Failed;
            let name = github::one_line(&check.name, 80);
            let place = format!("{}\n{}", check.name, check.link);
            let mut open = steps.open.contains(&place);
            let fold = ui.id().with(("check-steps", at));
            let openness = disclosure_openness(ui.ctx(), fold, open);
            let row = ui.push_id(at, |ui| row_of(ui, MENU_ROW, &name, false, 0.0, |ui| {
                ui.label(ico(glyph).size(14.0).color(color));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (caret, _) = ui.allocate_exact_size(egui::vec2(12.0, 14.0), Sense::hover());
                    disclosure_caret(ui, caret, openness, p().faint, 12.0);
                    if let Some(held) = fix.filter(|_| failed)
                        && word_button(ui, "Fix", held)
                    {
                        act = Some(Do::Fix(vec![check.clone()], vec![]));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(&name).size(13.0).color(p().text)).truncate().selectable(false)));
                });
            })).inner;
            if row.on_hover_text(if open { "Hide steps" } else { "Show steps" }).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                open = !open;
                if !steps.open.remove(&place) {
                    steps.open.insert(place);
                }
            }
            if open {
                steps.poll(ui.ctx(), cwd, pr, check);
            }
            let key = Steps::key(check);
            let mut again = false;
            disclosure_body(ui, fold, open, |ui| act = step_rows(ui, check, steps.read.get(&key).map(|(_, read)| read), &mut again).or(act.take()));
            if again {
                steps.read.remove(&key);
            }
        }
    });
    if act.is_some() {
        egui::Popup::close_all(ui.ctx());
    }
    act
}

fn step_line(ui: &mut Ui, label: &str, lead: Lead, words: &str, side: &str) -> bool {
    row_of(ui, 28.0, label, false, STEP_INDENT, |ui| {
        lead.show(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !side.is_empty() {
                ui.add(egui::Label::new(RichText::new(side).size(12.0).color(p().faint)).selectable(false));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(words).size(12.5).color(p().muted)).truncate().selectable(false)));
        });
    })
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

fn step_rows(ui: &mut Ui, check: &Check, read: Option<&StepsRead>, again: &mut bool) -> Option<Do> {
    let say = |ui: &mut Ui, words: &str| {
        Frame::new().inner_margin(Margin { left: 8 + STEP_INDENT as i8, right: 8, top: 5, bottom: 5 }).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(words).size(12.5).color(p().muted)).wrap());
        });
    };
    let online = check.link.starts_with("https://");
    match read {
        None => say(ui, "Loading…"),
        Some(Err(why)) => {
            say(ui, why);
            *again = step_line(ui, "Try again", Lead::Icon(icon::ARROW_CLOCKWISE, p().muted), "Try again", "");
        }
        Some(Ok(found)) if !found.summary.is_empty() => say(ui, &found.summary),
        Some(Ok(found)) if found.steps.is_empty() => say(ui, if check.state == CheckState::Pending { "No steps yet" } else { "No details" }),
        Some(Ok(found)) => {
            for (at, step) in found.steps.iter().enumerate() {
                use github::StepState::*;
                let (lead, word) = match step.state {
                    Failed => (Lead::Icon(icon::X_CIRCLE, p().bad), "Failed"),
                    Running => (Lead::Spin(p().orange), "Running"),
                    Passed => (Lead::Icon(icon::CHECK_CIRCLE, p().good), "Passed"),
                    Waiting => (Lead::Icon(icon::CLOCK, p().faint), "Waiting"),
                    Skipped => (Lead::Icon(icon::MINUS_CIRCLE, p().faint), "Skipped"),
                };
                let side = step.seconds.filter(|_| matches!(step.state, Failed | Passed)).map_or_else(|| word.to_string(), views::duration);
                if ui.push_id(at, |ui| step_line(ui, &format!("{}, {word}", step.name), lead, &step.name, &side)).inner {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(&step.link));
                }
            }
        }
    }
    if online {
        let words = if github::on_github(&check.link) { "Open on GitHub" } else { "Open check" };
        if step_line(ui, words, Lead::Icon(icon::ARROW_UP_RIGHT, p().muted), words, "") {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&check.link));
        }
    } else if check.state == CheckState::Failed && step_line(ui, "Read the log", Lead::Icon(icon::FILE_TEXT, p().muted), "Read the log", "") {
        return Some(Do::Log(Sub::Check { name: check.name.clone(), link: check.link.clone() }));
    }
    None
}

pub(super) fn people_menu(ui: &mut Ui, pull: &PullInfo) -> Option<String> {
    menu_list(ui);
    people_list(ui, pull)
}

fn reviewers_mark(ui: &mut Ui, pull: &PullInfo) {
    if pull.reviewers.iter().all(|r| r.login.eq_ignore_ascii_case(&pull.standing.viewer)) {
        return;
    }
    let approved = pull.reviewers.iter().all(|r| r.state == "APPROVED");
    let (lead, word) = if approved { (Lead::Icon(icon::CHECK_CIRCLE, p().good), "Approved") } else { (Lead::Icon(icon::USERS, p().muted), "Reviewers") };
    mark(ui, lead, word, |ui| reviewer_rows(ui, pull));
}

const PERSON: f32 = MENU_ROW;

fn people_rows(ui: &mut Ui, rows: impl FnOnce(&mut Ui)) {
    const SHOWN: f32 = 6.0;
    let tall = SHOWN * (PERSON + ui.spacing().item_spacing.y);
    slim_bar(ui);
    egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).auto_shrink([false, true]).show(ui, rows);
}

fn reviewer_rows(ui: &mut Ui, pull: &PullInfo) {
    people_rows(ui, |ui| {
        for reviewer in &pull.reviewers {
            let (glyph, color, word) = review_word(&reviewer.state);
            let size = egui::vec2(ui.available_width(), PERSON);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(8.0);
                ui.label(ico(glyph).size(14.0).color(color));
                ui.label(RichText::new(word).size(12.0).color(p().faint));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(8.0);
                    person(ui, &reviewer.login, login_face(&reviewer.login).as_deref(), 16.0);
                    ui.add(egui::Label::new(RichText::new(github::one_line(&reviewer.login, 40)).size(13.0).color(p().text)).truncate());
                });
            });
        }
    });
}

fn people_list(ui: &mut Ui, pull: &PullInfo) -> Option<String> {
    let asked = |who: &str| pull.reviewers.iter().any(|r| r.login == who && r.state == "REQUESTED");
    let may = |who: &String| !who.eq_ignore_ascii_case(&pull.author) && !who.eq_ignore_ascii_case(&pull.standing.viewer) && !asked(who);
    let earlier: Vec<&String> = pull.reviewers.iter().map(|r| &r.login).filter(|w| pull.standing.people.contains(w) && may(w)).collect();
    let rest = pull.standing.people.iter().filter(|w| may(w) && !earlier.contains(w));
    let all: Vec<&String> = earlier.iter().copied().chain(rest).collect();
    if all.is_empty() {
        ui.add(egui::Label::new(RichText::new("Nobody else can review this.").size(12.5).color(p().faint)).wrap());
        return None;
    }
    let mut picked = None;
    people_rows(ui, |ui| {
        for who in all {
            let response = row_of(ui, PERSON, who, false, 0.0, |ui| {
                person(ui, who, login_face(who).as_deref(), 16.0);
                ui.add(egui::Label::new(RichText::new(who).size(13.0).color(p().text)).truncate().selectable(false));
            });
            if response.clicked() {
                picked = Some(who.clone());
            }
        }
    });
    if picked.is_some() {
        egui::Popup::close_all(ui.ctx());
    }
    picked
}

fn resolve_block(pull: &PullInfo, fixes: &Fixes) -> Option<&'static str> {
    crate::core::pulls::resolve_by_hand(&pull.pr).or_else(|| fixes.held())
}

impl App {
    pub(in crate::ui) fn act_on_pull(&mut self, url: String, act: PullAct) {
        self.open_pull(url);
        let Some(detail) = &mut self.pull_browser.detail else { return };
        match act {
            PullAct::Open => {}
            PullAct::Explain => detail.command = Some((Action::Explain, String::new())),
            PullAct::Review => detail.command = Some((Action::Review, String::new())),
            PullAct::Fix | PullAct::Merge => detail.pending = Some(act),
        }
    }
}

impl Detail {
    pub(super) fn poll_acts(&mut self, ui: &Ui, app: &mut App, pull: &PullInfo, session: &Mutex<Session>) {
        if self.updating.as_ref().is_some_and(|(head, at)| *head != pull.pr.head || at.elapsed() > WAIT) {
            self.updating = None;
        }
        ui.ctx().request_repaint_after(self.reload_every());
        if let Some(t) = branch_thread(app, pull)
            && let Some(pushed) = app.core.take_pushed(&t.id)
        {
            match pushed {
                Ok(()) => {
                    app.toast_as(Tone::Good, format!("Pushed to {}", github::one_line(&pull.pr.branch, 60)));
                    self.look_again();
                }
                Err(why) => app.toast_as(Tone::Bad, format!("Could not push: {}", github::one_line(&why, 200))),
            }
        }
        let acted = session.lock().unwrap().acted.take();
        let Some((act, result)) = acted else { return };
        if let Err(why) = result {
            app.toast_as(Tone::Bad, github::one_line(&why, 240));
            self.checked = None;
            return;
        }
        let said = match &act {
            PullEdit::Approve(body) | PullEdit::AskChanges(body) => {
                if self.comment == *body {
                    self.comment.clear();
                }
                if matches!(act, PullEdit::Approve(_)) { "Approved on GitHub".to_string() } else { "Asked for changes on GitHub".into() }
            }
            PullEdit::AskReview(who) => format!("Asked {who} for a review"),
            PullEdit::Update => {
                self.updating = Some((pull.pr.head.clone(), Instant::now()));
                String::new()
            }
            PullEdit::Draft(on) => if *on { "Turned into a draft" } else { "Ready for review" }.into(),
            PullEdit::Open(on) => if *on { "Reopened" } else { "Closed the pull request" }.into(),
            PullEdit::Resolve(..) => String::new(),
        };
        if !said.is_empty() {
            app.toast_as(Tone::Good, said);
        }
        app.refresh_side();
        app.relist_pulls();
        self.look_again();
    }

    pub(super) fn look_again(&mut self) {
        (self.loading, self.checked, self.hurry) = (None, None, Some(Instant::now() + WAIT));
    }

    pub(super) fn reload_every(&self) -> Duration {
        if self.hurry.is_some_and(|until| Instant::now() < until) {
            return AGAIN;
        }
        let checking = self.pull.as_ref().is_some_and(|pull| pull.pr.count(CheckState::Pending) > 0);
        Duration::from_secs(if checking { 15 } else { 60 })
    }

    pub(super) fn run_pending(&mut self, ctx: &egui::Context, app: &mut App, pull: &Arc<PullInfo>) {
        let fixes = Fixes::read(app, pull);
        match self.pending.take() {
            Some(PullAct::Fix) => {
                let (checks, comments) = fixable(pull);
                if pull.pr.state != "OPEN" || !checks && comments.is_empty() {
                    app.toast("Nothing to fix here");
                } else if let Some(why) = fixes.held() {
                    app.toast(why);
                } else {
                    start_fix(ctx, app, pull, &pull.pr);
                }
            }
            Some(PullAct::Merge) if pull.pr.mergeable() => self.confirm_merge = Some((pull.pr.number, pull.pr.head.clone())),
            Some(PullAct::Merge) => app.toast_as(Tone::Warn, format!("#{} cannot merge yet", pull.pr.number)),
            _ => {}
        }
    }

    fn next_step(&self, pull: &PullInfo, state: &Session, fixes: &Fixes) -> Step {
        let pr = &pull.pr;
        let base = github::one_line(&pr.base, 40);
        let posting = state.posting.then_some("Waiting for GitHub");
        if self.merge_job.is_some() {
            return Step::say(Lead::Spin(p().running), "Merging…");
        }
        match pr.state.as_str() {
            "MERGED" => return Step::say(Lead::Icon(icon::GIT_MERGE, p().merged), format!("Merged into {base}")),
            "CLOSED" => {
                let step = Step::say(Lead::Icon(icon::X_CIRCLE, p().bad), "Closed without merging");
                return if pull.standing.can_edit { step.with(Press::new("Reopen", Do::Edit(PullEdit::Open(true))).quiet().held(posting)) } else { step };
            }
            _ => {}
        }
        let merge = || Press::new("Merge", Do::Merge);
        let ready = pr.can_merge();
        let may_write = pull.standing.can_write || pull.standing.viewer.is_empty();
        let may_merge = ready && may_write;
        let anyway = (!ready && may_write && pr.mergeable()).then(|| merge().quiet().tip("Merges before the checks have passed. Leo asks first."));
        if let Some(given) = reviewing(pull) {
            let author = github::one_line(&pull.author, 24);
            let change = || Press::new("Request changes", Do::Verdict(false)).quiet().held(posting).tip("Sends what you wrote in the comment box");
            let approve = || Press::new("Approve", Do::Verdict(true)).held(posting).tip("Approves on GitHub, with your comment if you wrote one");
            return match given {
                "APPROVED" if may_merge => Step::say(Lead::Icon(icon::CHECK_CIRCLE, p().good), "Ready to merge").with(change()).with(merge()),
                "APPROVED" => {
                    let step = Step::say(Lead::Icon(icon::CHECK_CIRCLE, p().good), "You approved this").with(change());
                    anyway.into_iter().fold(step, Step::with)
                }
                "CHANGES_REQUESTED" => Step::say(Lead::Icon(icon::WARNING_CIRCLE, p().warn), "You asked for changes").with(approve()),
                _ => {
                    let words = if given == "REQUESTED" { format!("{author} wants your review") } else { format!("{author} wants to merge this") };
                    Step { face: Some(pull.author.clone()), words, ..Step::default() }.with(change()).with(approve())
                }
            };
        }
        if let Some(step) = push_step(fixes, may_merge.then(|| merge().quiet())) {
            return step;
        }
        if fixes.running {
            let committing = !fixes.busy && fixes.thread.as_ref().is_some_and(Thread::uncommitted);
            let words = if committing { "Committing…".to_string() } else { format!("{} is fixing", fixes.who()) };
            let step = Step::say(Lead::Spin(p().running), words);
            return if may_merge { step.with(merge().quiet()) } else { step };
        }
        let comments: Vec<u64> = pr.open_comments(false).iter().map(|c| c.id).collect();
        if ready {
            let step = Step::say(Lead::Icon(icon::CHECK_CIRCLE, p().good), "Ready to merge");
            return if may_merge { step.with(merge()) } else { step };
        }
        if pr.count(CheckState::Failed) > 0 || !pr.draft && !comments.is_empty() {
            let fix = Press::new("Fix all", Do::Fix(pr.checks.clone(), comments)).held(fixes.held()).tip("An agent fixes the tests and answers the comments. You push the result.");
            return anyway.into_iter().fold(Step::default(), Step::with).with(fix);
        }
        if pr.conflicting {
            return Step::press(Press::new("Resolve conflicts", Do::Resolve).held(resolve_block(pull, fixes)));
        }
        if pr.count(CheckState::Pending) > 0 {
            return anyway.into_iter().fold(Step::say(Lead::Spin(p().orange), "Tests running"), Step::with);
        }
        if pr.draft {
            return if pull.standing.can_edit { Step::press(Press::new("Mark as ready", Do::Edit(PullEdit::Draft(false))).held(posting)) } else { Step::default() };
        }
        if self.behind(pull) || pull.review_needed || pr.changes_requested {
            return Step::default();
        }
        let words = if matches!(pull.merge_state.as_str(), "BEHIND" | "BLOCKED") { "A rule on GitHub is not met yet" } else { "GitHub is still checking this" };
        Step::say(Lead::Icon(icon::GITHUB_LOGO, p().muted), words)
    }

    fn behind(&self, pull: &PullInfo) -> bool {
        pull.standing.behind > 0 && matches!(pull.merge_state.as_str(), "BEHIND" | "BLOCKED") || self.updating.is_some()
    }

    fn marks(&mut self, ui: &mut Ui, cwd: &str, pull: &PullInfo, state: &Session, fixes: &Fixes) -> Option<Do> {
        let pr = &pull.pr;
        let mut act = None;
        let base = github::one_line(&pr.base, 40);
        let posting = state.posting.then_some("Waiting for GitHub");
        let held = fixes.held();
        let live = pr.state == "OPEN";
        let see = |made: &Made| Press::new("See change", Do::Change(made.clone()));
        if !pr.checks.is_empty() {
            let (failed, pending) = (pr.count(CheckState::Failed), pr.count(CheckState::Pending));
            let fixing = fixes.checks && failed > 0;
            let (lead, title) = match (failed, pending) {
                _ if fixing => (Lead::Spin(p().running), format!("{} is fixing the tests", fixes.who())),
                (0, 0) => (Lead::Icon(icon::CHECK_CIRCLE, p().good), "Tests passed".into()),
                (0, _) => (Lead::Spin(p().orange), "Tests running".into()),
                _ => (Lead::Icon(icon::X_CIRCLE, p().bad), "Tests failed".into()),
            };
            mark(ui, lead, "Tests", |ui| {
                ui.set_width((ui.ctx().content_rect().width() - 40.0).clamp(150.0, TESTS.x));
                let shown = if failed > 0 { failed } else { pr.checks.len() - pending };
                heading(ui, &title, &format!("{shown} of {}", pr.checks.len()));
                act = check_rows(ui, pr, cwd, &mut self.check_steps, (live && !fixing && fixes.made.is_none() && failed > 1).then_some(held));
                let made = fixes.made.as_ref().filter(|m| m.checks && failed > 0);
                let mut buttons = vec![];
                if let Some(made) = made {
                    heading(ui, "Test fix ready", &count(made.files, "file"));
                    buttons.push(see(made));
                } else if live && failed > 0 && !fixing {
                    buttons.push(Press::new(if failed == 1 { "Fix" } else { "Fix all" }, Do::Fix(pr.checks.clone(), vec![])).held(held).tip("An agent fixes the tests. You push the result."));
                }
                act = choices(ui, buttons).or(act.take());
            });
        }
        if !live {
            reviewers_mark(ui, pull);
            return act;
        }
        let open = pr.open_comments(false);
        if !open.is_empty() {
            let n = open.len();
            let fixing = open.iter().any(|c| fixes.comments.contains(&c.id));
            let made = fixes.made.as_ref().filter(|_| open.iter().all(|c| fixes.fixed(c.id)));
            let lead = if fixing { Lead::Spin(p().running) } else { Lead::Icon(icon::CHAT_CIRCLE, p().muted) };
            mark(ui, lead, &count(n, "comment"), |ui| {
                let who = names(open.iter().filter_map(|c| c.said.first()).map(|(who, _, _)| github::one_line(who, 40)));
                let (title, button) = if fixing {
                    (format!("{} is answering the comments", fixes.who()), None)
                } else if let Some(made) = made {
                    (if n == 1 { "Comment fixed".to_string() } else { "Comments fixed".into() }, Some(see(made)))
                } else {
                    let label = match n {
                        1 => "Fix",
                        2 => "Fix both",
                        _ => "Fix all",
                    };
                    let ids = open.iter().map(|c| c.id).collect();
                    (format!("{} open", count(n, "comment")), Some(Press::new(label, Do::Fix(vec![], ids)).held(held).tip("An agent answers them in code. You push the result.")))
                };
                heading(ui, &title, &who);
                act = choices(ui, button.into_iter().collect()).or(act.take());
            });
        }
        if pr.conflicting {
            mark(ui, Lead::Icon(icon::WARNING, p().warn), "Conflicts", |ui| {
                heading(ui, &format!("Conflicts with {base}"), "");
                act = choices(ui, vec![Press::new("Resolve conflicts", Do::Resolve).held(resolve_block(pull, fixes))]).or(act.take());
            });
        } else if self.updating.is_some() || state.acting == Some(PullEdit::Update) {
            mark(ui, Lead::Spin(p().running), "Updating", |ui| heading(ui, &format!("Updating from {base}"), ""));
        } else if self.behind(pull) {
            let n = pull.standing.behind;
            mark(ui, Lead::Icon(icon::GIT_BRANCH, p().muted), &format!("{n} behind"), |ui| {
                heading(ui, &format!("{} behind {base}", count(n as usize, "commit")), "");
                let update = pull.standing.can_update_branch.then(|| Press::new("Update", Do::Edit(PullEdit::Update)).held(held.or(posting)));
                act = choices(ui, update.into_iter().collect()).or(act.take());
            });
        }
        if reviewing(pull).is_some() {
            reviewers_mark(ui, pull);
            return act;
        }
        let logins = |state: &str| -> Vec<String> { pull.reviewers.iter().filter(|r| r.state == state).map(|r| r.login.clone()).collect() };
        let shown = |who: &[String]| names(who.iter().map(|w| github::one_line(w, 40)));
        let against = logins("CHANGES_REQUESTED");
        if pr.changes_requested && !against.is_empty() {
            mark(ui, Lead::Icon(icon::WARNING_CIRCLE, p().warn), "Changes", |ui| {
                heading(ui, &format!("{} asked for changes", shown(&against)), "");
                if pull.reviewers.len() > 1 {
                    reviewer_rows(ui, pull);
                }
                let again = if let [one] = against.as_slice() && pull.standing.can_write { Some(Press::new("Ask again", Do::Edit(PullEdit::AskReview(one.clone()))).held(posting)) } else { None };
                act = choices(ui, again.into_iter().collect()).or(act.take());
            });
        } else if pull.review_needed {
            let waiting = logins("REQUESTED");
            mark(ui, Lead::Icon(icon::USERS, p().muted), "Approval", |ui| {
                if !waiting.is_empty() {
                    heading(ui, &format!("Waiting for {}", shown(&waiting)), "");
                    if pull.reviewers.len() > 1 {
                        reviewer_rows(ui, pull);
                    }
                    return;
                }
                heading(ui, "No one has approved", if pull.standing.can_write { "Ask for a review" } else { "" });
                if pull.standing.can_write
                    && let Some(who) = ui.add_enabled_ui(posting.is_none(), |ui| people_list(ui, pull)).inner
                {
                    act = Some(Do::Edit(PullEdit::AskReview(who)));
                }
            });
        } else {
            reviewers_mark(ui, pull);
        }
        act
    }

    pub(super) fn head(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session) {
        let fixes = Fixes::read(app, pull);
        let step = self.next_step(pull, state, &fixes);
        let ready = push_step(&fixes, None).filter(|_| pull.pr.state == "OPEN" && reviewing(pull).is_some());
        let wide = ui.available_width() >= WIDE;
        let mut act = None;
        let mut below = None;
        let mut words = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let title = github::clean_text(&pull.pr.title, 256);
            ui.add(egui::Label::new(RichText::new(&title).font(medium(18.0)).color(p().text)).wrap());
            ui.add_space(6.0);
            detail_meta(ui, pull, wide);
            let rect = ui.available_rect_before_wrap();
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect.with_min_x(rect.left() - 8.0)).layout(Layout::left_to_right(Align::Min).with_main_wrap(true)));
            row.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
            let act = self.marks(&mut row, &target.cwd, pull, state, &fixes);
            ui.advance_cursor_after_rect(row.min_rect().with_min_x(rect.left()));
            act
        };
        if wide && !step.is_empty() {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Min), |ui| {
                act = step.beside(ui);
                ui.add_space(16.0);
                ui.vertical(|ui| act = words(ui).or(act.take()));
            });
        } else {
            act = words(ui);
            below = Some(step).filter(|s| !s.is_empty());
        }
        for step in below.into_iter().chain(ready.map(|s| Step { buttons: s.buttons.into_iter().map(Press::quiet).collect(), ..s })) {
            ui.add_space(6.0);
            act = step.below(ui).or(act.take());
        }
        fix_retry(ui, app, pull, target);
        self.run(ui, app, target, pull, &fixes, act);
    }

    fn run(&mut self, ui: &Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, fixes: &Fixes, act: Option<Do>) {
        let pr = &pull.pr;
        match act {
            None => {}
            Some(Do::Fix(checks, comments)) => {
                let only = Pr {
                    checks,
                    comments: pr.comments.iter().filter(|c| comments.contains(&c.id)).cloned().collect(),
                    ..pr.clone()
                };
                start_fix(ui.ctx(), app, pull, &only);
            }
            Some(Do::Push) => {
                if let Some(t) = &fixes.thread
                    && !app.core.push_fix(&t.id, pr)
                {
                    app.toast_as(Tone::Warn, "That fix is no longer waiting to be pushed");
                }
            }
            Some(Do::Log(sub)) => (self.sub, self.scrolled) = (Some(sub), false),
            Some(Do::Change(made)) => {
                let repo = fixes.thread.as_ref().and_then(|t| app.core.lock().project(&t.project).map(|p| p.path.clone())).unwrap_or_default();
                let (from, oid, shown) = (pr.head.clone(), made.commit.clone(), pull.clone());
                let job = spawn_job(ui.ctx(), move || Ok(parsed_diff(&crate::git::fix_patch(&repo, &from, &oid)?, &shown, false, &repo)));
                self.tab = DetailTab::Code;
                self.commit = Some(CommitDiff { oid: made.commit, job: Some(job), diff: None });
                if self.diff_head.as_ref() != Some(&pr.head) {
                    (self.diff_head, self.diff, self.diff_job) = (Some(pr.head.clone()), None, None);
                    self.merged_files.clear();
                }
                self.toggled_files.clear();
            }
            Some(Do::Resolve) => match &fixes.thread {
                Some(t) => {
                    app.core.resolve_conflicts(&t.id, pr);
                    app.toast_as(Tone::Good, "Sent to this branch's thread");
                    if app.thread.as_ref() != Some(&t.id) {
                        app.open_thread(t.project.clone(), t.id.clone());
                    }
                }
                None => app.start_asking(ui.ctx(), entry(pull), issues::Ask { pull: pr.clone(), work: issues::Work::Resolve }),
            },
            Some(Do::Merge) => {
                self.merge_error = None;
                self.confirm_merge = Some((pr.number, pr.head.clone()));
            }
            Some(Do::Verdict(approve)) => self.give_verdict(app, target, pull, approve),
            Some(Do::Edit(edit)) => {
                app.core.act_on_pull(target.clone(), pull.clone(), edit);
            }
        }
    }
}

fn fixable(pull: &PullInfo) -> (bool, Vec<u64>) {
    (pull.pr.count(CheckState::Failed) > 0, pull.pr.open_comments(false).iter().map(|c| c.id).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reviewers_menu_fills_its_width_and_scrolls_past_six_people() {
        let shown = |count: usize| {
            let reviewers = (0..count).map(|n| crate::github::Reviewer { login: format!("person-{n}"), state: "REQUESTED".into(), ..Default::default() }).collect();
            let pull = PullInfo { reviewers, ..Default::default() };
            let (ctx, mut size) = (egui::Context::default(), egui::Vec2::ZERO);
            crate::theme::install(&ctx);
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))), ..Default::default() };
                let _ = ctx.run_ui(input, |ui| {
                    let low = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(264.0, 50.0));
                    size = ui.scope_builder(egui::UiBuilder::new().max_rect(low), |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        reviewer_rows(ui, &pull);
                    }).response.rect.size();
                });
            }
            size
        };
        let (two, six, nine) = (shown(2), shown(6), shown(9));
        assert_eq!((two.x, six.x, nine.x), (264.0, 264.0, 264.0));
        assert!((two.y - 60.0).abs() < 1.0 && six.y > 180.0 && nine.y - six.y < 5.0, "{two} {six} {nine}");
    }

    #[test]
    fn the_tests_menu_grows_when_a_test_opens_and_stops_at_its_limit() {
        let fresh = || {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            ctx
        };
        let ctx = fresh();
        let checks = |count: usize| (0..count).map(|n| Check { name: format!("test {n}"), state: CheckState::Passed, link: format!("https://github.com/a/b/actions/runs/1/job/{n}") }).collect::<Vec<_>>();
        let high = |ctx: &egui::Context, checks: &[Check], steps: &mut Steps| {
            let (pr, mut size) = (Pr { checks: checks.to_vec(), ..Default::default() }, 0.0);
            for frame in 0..12 {
                let input = egui::RawInput { time: Some(ctx.input(|i| i.time) + frame as f64 * 0.1), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 1000.0))), ..Default::default() };
                let _ = ctx.run_ui(input, |ui| {
                    let popup = egui::Popup::new(egui::Id::new("tests"), ui.ctx().clone(), egui::Rect::from_min_size(egui::pos2(40.0, 40.0), egui::vec2(80.0, 24.0)), ui.layer_id()).open(true);
                    size = popup.show(|ui| {
                        ui.set_width(TESTS.x);
                        check_rows(ui, &pr, ".", steps, None)
                    }).unwrap().response.rect.height();
                });
            }
            size
        };
        let two = checks(2);
        let mut steps = Steps::default();
        let shut = high(&ctx, &two, &mut steps);
        let lines = (0..9).map(|n| github::CheckStep { name: format!("step {n}"), state: github::StepState::Passed, seconds: Some(4), link: String::new() }).collect();
        steps.read.insert(Steps::key(&two[0]), (Instant::now(), Ok(github::CheckSteps { steps: lines, ..Default::default() })));
        steps.open.insert(format!("{}\n{}", two[0].name, two[0].link));
        let open = high(&ctx, &two, &mut steps);
        assert!(shut < 110.0 && open > shut + 9.0 * 28.0 - 1.0, "{shut} {open}");
        let many = high(&fresh(), &checks(60), &mut Steps::default());
        assert!(many > 500.0 && many < TESTS.y + 30.0, "{many}");
    }

    #[test]
    fn steps_stay_while_a_check_is_unchanged_and_a_failed_reread_keeps_them() {
        let ctx = egui::Context::default();
        let job = |read: StepsRead| Arc::new(Mutex::new(Some(read)));
        let found = |summary: &str| Ok(github::CheckSteps { summary: summary.into(), ..Default::default() });
        let mut check = Check { name: "test".into(), state: CheckState::Pending, link: "https://github.com/a/b/actions/runs/1/job/2".into() };
        let mut steps = Steps::default();
        for (read, kept) in [(found("one"), "one"), (Err("offline".into()), "one"), (found("two"), "two")] {
            steps.jobs.insert(Steps::key(&check), job(read));
            steps.poll(&ctx, ".", &Pr::default(), &check);
            assert!(steps.jobs.is_empty(), "nothing is read again at once");
            assert_eq!(steps.read[&Steps::key(&check)].1, found(kept));
        }
        check.state = CheckState::Failed;
        assert!(!steps.read.contains_key(&Steps::key(&check)), "a check that ended is read again");
        steps.jobs.insert(Steps::key(&check), job(Err("offline".into())));
        steps.poll(&ctx, ".", &Pr::default(), &check);
        assert!(steps.jobs.is_empty() && steps.read[&Steps::key(&check)].1.is_err());
    }

    #[test]
    fn seeing_a_fix_drops_only_the_diff_of_an_older_commit() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let target = Target { project, cwd: dir.0.to_string_lossy().into_owned(), thread: None };
        let pull = Arc::new(PullInfo { pr: Pr { number: 42, head: "new".into(), ..Default::default() }, ..Default::default() });
        let ctx = egui::Context::default();
        for (head, kept) in [("old", false), ("new", true)] {
            let mut detail = Detail { diff_head: Some(head.into()), diff: Some(Ok(Arc::new((vec![], false)))), ..Default::default() };
            let mut act = Some(Do::Change(Made { commit: "fix".into(), checks: true, comments: vec![], files: 1 }));
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| detail.run(ui, &mut app, &target, &pull, &Fixes::default(), act.take()));
            assert_eq!((detail.diff.is_some(), detail.diff_head.as_deref()), (kept, Some("new")), "{head}");
            assert!(detail.commit.is_some_and(|commit| commit.oid == "fix"));
        }
    }
}

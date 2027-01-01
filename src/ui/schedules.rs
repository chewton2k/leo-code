use super::composer::{Choice, shown_choice};
use super::history::status_pill;
use super::*;
use crate::core::schedule::upcoming;
use crate::state::{Cadence, Schedule, WEEK, WEEKDAYS};
use egui::{Button, Label};

const CARD_GAP: f32 = 12.0;
const CURRENT_BRANCH: &str = "Current branch";
const NO_REPO: &str = "A new worktree needs a Git repository with at least one commit.";
const WIDE: f32 = 680.0;
const FORM_WIDTH: f32 = 580.0;
const TEMPLATE_MIN_WIDTH: f32 = 172.0;
const MOST_HOURS: u32 = 720;
pub(super) const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
pub(super) const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

struct Template {
    glyph: &'static str,
    name: &'static str,
    about: &'static str,
    cadence: Cadence,
    prompt: &'static str,
}

const TEMPLATES: [Template; 3] = [
    Template {
        glyph: icon::GIT_PULL_REQUEST,
        name: "Morning PR check",
        about: "Summarize open PRs that need review or are failing checks.",
        cadence: Cadence::At { days: WEEKDAYS, hour: 9, min: 0 },
        prompt: "Check the open pull requests in this repository with `gh pr list`. Summarize which need review and which are failing checks. Do not edit files.",
    },
    Template {
        glyph: icon::PACKAGE,
        name: "Weekly dependency audit",
        about: "List outdated or vulnerable packages and suggest upgrades.",
        cadence: Cadence::At { days: 1 << 1, hour: 10, min: 0 },
        prompt: "Audit this project's dependencies for outdated or vulnerable versions. List each with a suggested upgrade. Do not edit files.",
    },
    Template {
        glyph: icon::FLASK,
        name: "Watch flaky tests",
        about: "Rerun the test suite and report tests that do not fail every time.",
        cadence: Cadence::Hours(6),
        prompt: "Run this project's test suite twice. Report tests that failed in one run and passed in the other, with their errors. Do not edit files.",
    },
];

#[derive(Clone, Copy, PartialEq)]
enum When {
    Time,
    Once,
    Interval,
}

pub(super) struct Form {
    id: Option<String>,
    name: String,
    project: String,
    prompt: String,
    when: When,
    days: u8,
    time: String,
    date: String,
    hours: String,
    was: Option<Cadence>,
    worktree: bool,
    base: Option<String>,
    only_if: String,
    max_minutes: Option<u32>,
    same_thread: bool,
    target: Option<String>,
    choice: Choice,
    enabled: bool,
    error: Option<&'static str>,
    opened: Instant,
}

const LIMITS: [(Option<u32>, &str); 5] = [(None, "No limit"), (Some(30), "30 minutes"), (Some(60), "1 hour"), (Some(120), "2 hours"), (Some(240), "4 hours")];

struct Lists {
    projects: Vec<(String, String)>,
    threads: Vec<(String, String, Choice)>,
    branches: Option<Option<Vec<String>>>,
}

#[derive(Default)]
pub(super) struct Page {
    pub form: Option<Form>,
    delete: Option<String>,
    rerun: Option<String>,
    fresh: Option<(String, Instant)>,
    branches: Option<(String, Job<Option<Vec<String>>>)>,
}

struct Card {
    s: Schedule,
    project: Option<Project>,
    state: (&'static str, &'static str, Color32),
    last: Option<(String, &'static str)>,
    model: String,
    busy: bool,
}

pub(super) fn parse_time(text: &str) -> Option<(u8, u8)> {
    let text = text.trim().to_lowercase();
    let (body, half) = match (text.strip_suffix("am"), text.strip_suffix("pm")) {
        (Some(body), _) => (body, Some(0)),
        (_, Some(body)) => (body, Some(12)),
        _ => (text.as_str(), None),
    };
    let (hour, min) = body.trim().split_once(':').unwrap_or((body.trim(), "0"));
    let (mut hour, min): (u8, u8) = (hour.parse().ok()?, min.parse().ok()?);
    if let Some(add) = half {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + add;
    }
    (hour < 24 && min < 60).then_some((hour, min))
}

fn tm(at: i64) -> libc::tm {
    let (at, mut tm) = (at as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    unsafe { libc::localtime_r(&at, &mut tm) };
    tm
}

fn once_at(date: &str, (hour, min): (u8, u8)) -> Option<i64> {
    let mut parts = date.trim().split('-');
    let (Some(year), Some(month), Some(day), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return None };
    let (year, month, day): (i32, i32, i32) = (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    if !(2000..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut want = tm(0);
    (want.tm_year, want.tm_mon, want.tm_mday) = (year - 1900, month - 1, day);
    (want.tm_hour, want.tm_min, want.tm_sec, want.tm_isdst) = (hour.into(), min.into(), 0, -1);
    let at = unsafe { libc::mktime(&mut want) } as i64;
    let got = tm(at);
    ((got.tm_year, got.tm_mon, got.tm_mday) == (year - 1900, month - 1, day)).then_some(at)
}

fn date_field(at: i64) -> String {
    let tm = tm(at);
    format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
}

fn time_of_day(hour: i32, min: i32) -> String {
    crate::theme::format_time(hour, min, false)
}

fn date(at: i64) -> String {
    let tm = tm(at);
    format!("{}, {} {}", DAY_NAMES[tm.tm_wday.rem_euclid(7) as usize], MONTHS[tm.tm_mon.rem_euclid(12) as usize], tm.tm_mday)
}

fn stamp(at: i64) -> String {
    let t = tm(at);
    format!("{} · {}", date(at), time_of_day(t.tm_hour, t.tm_min))
}

fn cadence_label(cadence: Cadence) -> String {
    match cadence {
        Cadence::Once { at } => format!("Once · {}", stamp(at)),
        Cadence::Hours(1) => "Every hour".into(),
        Cadence::Hours(hours) => format!("Every {hours} hours"),
        Cadence::At { days, hour, min } => {
            let when = match days {
                WEEK => "Daily".to_string(),
                WEEKDAYS => "Weekdays".to_string(),
                _ => (0..7).map(|i| (i + 1) % 7).filter(|i| days & (1 << i) != 0).map(|i| DAY_NAMES[i]).collect::<Vec<_>>().join(", "),
            };
            format!("{when} · {}", time_of_day(hour.into(), min.into()))
        }
    }
}

fn next_runs(cadence: Cadence, now: i64) -> Vec<i64> {
    std::iter::successors(upcoming(cadence, now, None), |at| upcoming(cadence, *at, Some(*at))).take(3).collect()
}

fn eligible<'a>(st: &'a State, project: &'a str) -> impl Iterator<Item = &'a Thread> {
    st.threads.iter().filter(move |t| t.project == project && t.parent.is_none() && !t.is_side_chat() && t.captain.is_none() && !t.walled && !t.archived)
}

pub(super) fn attention(st: &State) -> (usize, usize) {
    let waiting = |s: &&Schedule| s.last_thread_id.as_ref().and_then(|id| st.thread(id)).is_some_and(|t| t.status == Status::WaitingApproval);
    (st.schedules.iter().filter(waiting).count(), st.schedules.iter().filter(|s| s.missed_at.is_some()).count())
}

pub(super) fn badge(ui: &mut Ui, counts: (usize, usize)) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(badge_text(counts)));
}

pub(super) fn badge_text((approvals, missed): (usize, usize)) -> RichText {
    let (text, color) = match (approvals, missed) {
        (0, 0) => return RichText::default(),
        (0, _) => (missed.to_string(), p().warn),
        _ => (format!("{approvals}!"), p().agent),
    };
    RichText::new(text).font(medium(11.5)).color(color)
}

fn card(st: &State, s: &Schedule) -> Card {
    let thread = s.last_thread_id.as_ref().and_then(|id| st.thread(id));
    let busy = thread.is_some_and(Thread::busy);
    let state = match thread {
        _ if s.checking.is_some() => (icon::CIRCLE_NOTCH, "Checking", p().agent),
        _ if !s.enabled && !s.spent() => (icon::PAUSE, "Paused", p().faint),
        Some(t) if t.status == Status::WaitingApproval => (icon::WARNING, "Needs approval", p().agent),
        Some(t) if t.queue.contains(&s.prompt) => (icon::QUEUE, "Queued", p().agent),
        _ if busy => (icon::CIRCLE_NOTCH, "Running", p().agent),
        _ if s.spent() && !s.note.is_empty() => (icon::WARNING, "Not run", p().warn),
        _ if s.spent() => (icon::CHECK_CIRCLE, "Done", p().muted),
        _ => (icon::CHECK_CIRCLE, "Active", p().good),
    };
    let last = s.last_run_at.zip(thread).map(|(at, t)| {
        let outcome = match t.status {
            _ if t.queue.contains(&s.prompt) => "queued",
            Status::Running | Status::WaitingApproval | Status::Stopping => "running",
            Status::Failed => "failed",
            Status::Cancelled => "stopped",
            Status::Idle if t.last_turn_stopped => "stopped",
            Status::Idle => "finished",
        };
        (date(at), outcome)
    });
    let effort = s.effort.as_deref().map(|e| format!(" · {}", effort_label(e))).unwrap_or_default();
    let model = format!("{}{effort}", model_label(st, &s.model));
    Card { s: s.clone(), project: st.project(&s.project).cloned(), state, last, model, busy }
}

fn notice_card(ui: &mut Ui, color: Color32, glyph: &str, text: &str, actions: impl FnOnce(&mut Ui)) {
    Frame::new().fill(color.gamma_multiply(0.10)).stroke(Stroke::new(1.0, color.gamma_multiply(0.35))).corner_radius(12).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(ico(glyph).color(color));
            ui.vertical(|ui| {
                ui.add(Label::new(RichText::new(text).color(p().text)).wrap());
                actions(ui);
            });
        });
    });
}

fn chip(ui: &mut Ui, lead: impl FnOnce(&mut Ui), text: &str) {
    Frame::new().fill(p().tint).corner_radius(8).inner_margin(Margin::symmetric(9, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            lead(ui);
            ui.scope(|ui| {
                ui.set_max_width(180.0);
                ui.add(Label::new(RichText::new(text).size(12.0).color(p().muted)).truncate());
            });
        });
    });
}

fn action(ui: &mut Ui, glyph: &str, label: &str) -> egui::Response {
    ui.add(Button::new((ico(glyph).size(13.0).color(p().muted), RichText::new(label).font(medium(12.5)).color(p().text)))
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(0.0, 30.0)))
}

fn option(ui: &mut Ui, on: bool, label: &str) -> bool {
    menu_check(ui, label, on).clicked()
}

fn section(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add_space(22.0);
    let response = ui.label(RichText::new(label).font(medium(11.5)).color(p().faint));
    ui.add_space(6.0);
    response
}

fn form_row(ui: &mut Ui, first: bool, name: &str, note: &str, control: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), Sense::hover());
    if !first {
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
    }
    let label = ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), p().muted);
    if !note.is_empty() {
        ui.interact(label, ui.id().with(("form-note", name)), Sense::hover()).on_hover_text(note);
    }
    let room = rect.with_min_x(rect.left() + 110.0);
    control(&mut ui.new_child(egui::UiBuilder::new().max_rect(room).layout(Layout::right_to_left(Align::Center))));
}

fn dropdown(ui: &mut Ui, name: &str, chosen: &str, rows: impl FnOnce(&mut Ui)) {
    let button = Button::new((RichText::new(chosen).color(p().text), ico(icon::CARET_DOWN).size(12.0).color(p().faint)))
        .truncate()
        .frame_when_inactive(false)
        .corner_radius(8);
    let response = ui.add(button);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, format!("{name}: {chosen}")));
    egui::Popup::menu(&response).show(|ui| {
        menu_list(ui);
        egui::ScrollArea::vertical().max_height(240.0).show(ui, rows);
    });
}

fn day_chips(ui: &mut Ui, days: &mut u8) {
    let (track, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::hover());
    let gap = 6.0;
    let width = (track.width() - gap * 6.0) / 7.0;
    for at in 0..7 {
        let day = (at + 1) % 7;
        let on = *days & (1 << day) != 0;
        let rect = egui::Rect::from_min_size(track.min + egui::vec2((width + gap) * at as f32, 0.0), egui::vec2(width, track.height()));
        let hit = ui.interact(rect, ui.id().with(("day", day)), Sense::click());
        hit.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, hit.enabled(), on, DAY_NAMES[day]));
        if on {
            ui.painter().rect_filled(rect, 8, p().tint);
            ui.painter().rect_filled(rect, 8, p().selected());
        } else {
            ui.painter().rect_stroke(rect, 8, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
        }
        if hit.has_focus() {
            ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        let color = if on || hit.hovered() { p().text } else { p().faint };
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, &DAY_NAMES[day][..2], medium(12.5), color);
        if hit.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(DAY_NAMES[day]).clicked() {
            *days ^= 1 << day;
        }
    }
}

fn template_row(ui: &mut Ui, mut content: impl FnMut(&mut Ui, usize)) {
    let gaps = CARD_GAP * (TEMPLATES.len() - 1) as f32;
    let width = ((ui.available_width() - gaps) / TEMPLATES.len() as f32).max(TEMPLATE_MIN_WIDTH);
    let key = ui.make_persistent_id("template-height");
    let known: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(0.0);
    let mut tallest = 0.0f32;
    let mut row = |ui: &mut Ui| ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = CARD_GAP;
        for at in 0..TEMPLATES.len() {
            ui.vertical(|ui| {
                Frame::new().stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(Margin::same(14)).show(ui, |ui| {
                    ui.set_width(width - 30.0);
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.set_min_height(known);
                    tallest = tallest.max(ui.scope(|ui| content(ui, at)).response.rect.height());
                });
            });
        }
    });
    if width * TEMPLATES.len() as f32 + gaps > ui.available_width() + 0.5 {
        egui::ScrollArea::horizontal().id_salt("schedule-templates").show(ui, row);
    } else {
        row(ui);
    }
    if (tallest - known).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(key, tallest));
        ui.ctx().request_discard("schedule card height");
    }
}

impl Form {
    fn blank(project: String, choice: Choice) -> Self {
        Form {
            id: None,
            name: String::new(),
            project,
            prompt: String::new(),
            when: When::Time,
            days: WEEKDAYS,
            time: "9:00".into(),
            date: date_field(crate::core::unix_now() + 86_400),
            hours: "6".into(),
            was: None,
            worktree: false,
            base: None,
            only_if: String::new(),
            max_minutes: None,
            same_thread: false,
            target: None,
            choice,
            enabled: true,
            error: None,
            opened: Instant::now(),
        }
    }

    fn edit(s: &Schedule) -> Self {
        let effort = s.effort.clone().unwrap_or_else(|| "high".into());
        let mut form = Form::blank(s.project.clone(), (s.provider, s.model.clone(), effort));
        (form.id, form.name, form.prompt, form.enabled) = (Some(s.id.clone()), s.name.clone(), s.prompt.clone(), s.enabled);
        (form.same_thread, form.target) = (s.target.is_some(), s.target.clone());
        (form.worktree, form.base, form.only_if) = (s.worktree, s.base.clone(), s.only_if.clone().unwrap_or_default());
        form.max_minutes = s.max_minutes;
        form.set_cadence(s.cadence);
        form.was = Some(s.cadence);
        form
    }

    fn set_cadence(&mut self, cadence: Cadence) {
        match cadence {
            Cadence::Hours(hours) => (self.when, self.hours) = (When::Interval, hours.to_string()),
            Cadence::At { days, hour, min } => (self.when, self.days, self.time) = (When::Time, days, format!("{hour}:{min:02}")),
            Cadence::Once { at } => {
                let t = tm(at);
                (self.when, self.date, self.time) = (When::Once, date_field(at), format!("{}:{:02}", t.tm_hour, t.tm_min));
            }
        }
    }

    fn cadence(&self, now: i64) -> Result<Cadence, &'static str> {
        if self.when == When::Interval {
            let hours = self.hours.trim().parse().ok().filter(|h| (1..=MOST_HOURS).contains(h) || self.was == Some(Cadence::Hours(*h)));
            return hours.map(Cadence::Hours).ok_or("Write a whole number of hours, from 1 to 720.");
        }
        let (hour, min) = parse_time(&self.time).ok_or("Write a time like 9:00, 17:30 or 5:30 pm.")?;
        if self.when == When::Once {
            let cadence = Cadence::Once { at: once_at(&self.date, (hour, min)).ok_or("Write a date like 2027-01-31.")? };
            let ahead = matches!(cadence, Cadence::Once { at } if at > now);
            return if ahead || self.was == Some(cadence) { Ok(cadence) } else { Err("Pick a date and time that are still ahead.") };
        }
        if self.days == 0 {
            return Err("Pick at least one day.");
        }
        Ok(Cadence::At { days: self.days, hour, min })
    }

    fn finish(&self, now: i64) -> Result<Schedule, &'static str> {
        if self.name.trim().is_empty() {
            return Err("Give the task a name.");
        }
        if self.project.is_empty() {
            return Err("Choose a project.");
        }
        if self.prompt.trim().is_empty() {
            return Err("Write a prompt before saving. Tasks can’t run empty messages.");
        }
        let cadence = self.cadence(now)?;
        if self.same_thread && self.target.is_none() {
            return Err("Choose the thread to send to.");
        }
        let (provider, model, effort) = self.choice.clone();
        Ok(Schedule {
            id: self.id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            name: self.name.clone(),
            project: self.project.clone(),
            prompt: self.prompt.clone(),
            enabled: self.enabled,
            cadence,
            provider,
            model,
            effort: (!effort.is_empty()).then_some(effort),
            target: self.target.clone().filter(|_| self.same_thread),
            next_at: None,
            last_slot: None,
            last_run_at: None,
            last_thread_id: None,
            missed_at: None,
            note: String::new(),
            worktree: self.worktree && !self.same_thread,
            base: self.base.clone().filter(|_| self.worktree && !self.same_thread),
            only_if: (!self.only_if.trim().is_empty()).then(|| self.only_if.trim().to_string()),
            checking: None,
            max_minutes: self.max_minutes,
            failures: 0,
        })
    }
}

impl App {
    fn new_schedule(&mut self, template: Option<usize>) {
        let project = {
            let st = self.core.lock();
            let open = |id: &String| st.project(id).is_some_and(|p| !p.archived);
            self.project.clone().filter(open).or_else(|| st.projects.iter().find(|p| !p.archived).map(|p| p.id.clone()))
        };
        let mut form = Form::blank(project.unwrap_or_default(), (self.provider, self.model.clone(), self.effort.clone()));
        if let Some(found) = template.map(|i| &TEMPLATES[i]) {
            (form.name, form.prompt) = (found.name.into(), found.prompt.into());
            form.set_cadence(found.cadence);
        }
        self.schedules_page_state.form = Some(form);
    }

    pub(super) fn schedules_page(&mut self, ui: &mut Ui) {
        let (cards, any_project) = {
            let st = self.core.lock();
            (st.schedules.iter().map(|s| card(&st, s)).collect::<Vec<_>>(), st.projects.iter().any(|p| !p.archived))
        };
        ui.add_space(20.0);
        ui.spacing_mut().item_spacing.y = CARD_GAP;
        for found in cards.iter().filter(|c| c.s.missed_at.is_some()) {
            self.missed_banner(ui, found);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            settings_label(ui, "Your tasks");
            info(ui, "Tasks start at their scheduled time while Leo Code is open. Missed runs start once on next launch.");
            if !cards.is_empty() || !any_project {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let new = ui.add_enabled(any_project, primary_button("New task"));
                    self.hot.insert("new-schedule", new.rect);
                    if new.on_disabled_hover_text("Open a project first").clicked() {
                        self.new_schedule(None);
                    }
                });
            }
        });
        if cards.is_empty() {
            self.schedules_empty(ui, any_project);
        } else {
            settings_rows(ui, |ui| {
                for (at, found) in cards.iter().enumerate() {
                    if at > 0 {
                        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p().line));
                    }
                    self.schedule_card(ui, found);
                }
            });
        }
        ui.add_space(20.0);
        settings_label(ui, "Start from an example");
        ui.add_enabled_ui(any_project, |ui| template_row(ui, |ui, at| self.template_card(ui, at)));
        ui.add_space(24.0);
    }

    pub(super) fn schedule_windows(&mut self, ctx: &egui::Context) {
        self.schedule_form(ctx);
        self.schedule_dialogs(ctx);
    }

    fn missed_banner(&mut self, ui: &mut Ui, found: &Card) {
        let Some(at) = found.s.missed_at else { return };
        let when = stamp(at);
        let text = format!("“{}” missed {when} while Leo Code wasn’t running, so it ran once when it could.", found.s.name);
        notice_card(ui, p().warn, icon::WARNING, &text, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if let Some(thread) = &found.s.last_thread_id
                    && action(ui, icon::ARROW_RIGHT, "Open thread").clicked()
                {
                    self.core.dismiss_missed(&found.s.id);
                    self.open_thread(found.s.project.clone(), thread.clone());
                }
                if action(ui, icon::X, "Dismiss").clicked() {
                    self.core.dismiss_missed(&found.s.id);
                }
            });
        });
    }

    fn schedules_empty(&mut self, ui: &mut Ui, any_project: bool) {
        ui.add_space(42.0);
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(ico(icon::CLOCK).size(26.0).color(p().muted));
            ui.label(RichText::new("No scheduled tasks").font(medium(16.0)).color(p().text));
            quiet(ui, "Run a prompt on a schedule while Leo Code is open.", p().faint);
            ui.add_space(6.0);
            if any_project {
                let new = ui.add(primary_button("New task"));
                self.hot.insert("new-schedule", new.rect);
                if new.clicked() {
                    self.new_schedule(None);
                }
            } else if ui.add(primary_button("Open a project first")).clicked() {
                self.open_project();
            }
        });
        ui.add_space(42.0);
    }

    fn template_card(&mut self, ui: &mut Ui, at: usize) {
        let found = &TEMPLATES[at];
        ui.horizontal(|ui| {
            ui.label(ico(found.glyph).color(p().muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(cadence_label(found.cadence)).font(medium(12.0)).color(p().muted));
            });
        });
        ui.label(RichText::new(found.name).font(medium(14.0)).color(p().text));
        ui.add(Label::new(RichText::new(found.about).size(12.5).color(p().muted)).wrap());
        ui.add_space(4.0);
        let link = ui.add(Button::new((RichText::new("Use template").font(medium(13.0)).color(p().text), ico(icon::ARROW_RIGHT).size(13.0).color(p().muted))).frame(false));
        link.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, link.enabled(), format!("Use template: {}", found.name)));
        if at == 0 {
            self.hot.insert("schedule-template", link.rect);
        }
        if link.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.new_schedule(Some(at));
        }
    }

    fn schedule_card(&mut self, ui: &mut Ui, found: &Card) {
        let s = &found.s;
        let entered = match &self.schedules_page_state.fresh {
            Some((id, at)) if *id == s.id => reveal(ui.ctx(), *at, SLOW),
            _ => 1.0,
        };
        ui.add_space(8.0 * (1.0 - entered));
        ui.scope(|ui| {
            ui.multiply_opacity(entered);
            Frame::new().inner_margin(Margin::symmetric(0, 16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut on = s.enabled;
                        if !s.spent() {
                            self.hot.entry("schedule-switch").or_insert(egui::Rect::from_min_size(ui.cursor().right_top() - egui::vec2(36.0, -2.0), egui::vec2(36.0, 22.0)));
                        }
                        if !s.spent() && switch(ui, &format!("Run {}", s.name), &mut on) {
                            self.core.set_schedule_enabled(&s.id, on);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let room = (ui.available_width() - 130.0).max(80.0);
                            ui.scope(|ui| {
                                ui.set_max_width(room);
                                let color = if s.enabled { p().text } else { p().muted };
                                ui.add(Label::new(RichText::new(&s.name).font(medium(15.0)).color(color)).truncate());
                            });
                            let (glyph, label, mut color) = found.state;
                            if matches!(label, "Running" | "Checking") {
                                color = color.gamma_multiply(breathe(ui.ctx()));
                            }
                            status_pill(ui, glyph, label, color, true);
                        });
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if let Some(project) = &found.project {
                        self.project_icon(ui, project, 14.0);
                        ui.add(Label::new(RichText::new(&project.name).size(12.0).color(p().muted)).truncate());
                        ui.label(RichText::new("·").size(12.0).color(p().faint));
                    }
                    ui.add(provider_logo(s.provider, 13.0));
                    ui.add(Label::new(RichText::new(&found.model).size(12.0).color(p().muted)).truncate());
                    ui.label(RichText::new("·").size(12.0).color(p().faint));
                    let mut words = egui::text::LayoutJob::default();
                    words.append(icon::CLOCK, 0.0, egui::TextFormat { valign: Align::Center, ..egui::TextFormat::simple(icon_font(12.5), p().muted) });
                    words.append(&cadence_label(s.cadence), 6.0, egui::TextFormat { valign: Align::Center, ..egui::TextFormat::simple(egui::FontId::proportional(12.0), p().muted) });
                    ui.add(Label::new(words).truncate());
                    if let Some(next) = s.next_at.filter(|_| s.enabled && !matches!(s.cadence, Cadence::Once { .. })) {
                        ui.label(RichText::new("·").size(12.0).color(p().faint));
                        ui.add(Label::new(RichText::new(format!("Next {}", stamp(next))).size(12.0).color(p().faint)).truncate());
                    }
                    if let Some((when, outcome)) = &found.last {
                        ui.label(RichText::new("·").size(12.0).color(p().faint));
                        let link = ui.add(Label::new(RichText::new(format!("Last {when} ({outcome})")).size(12.0).color(p().link)).sense(Sense::click()));
                        if link.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open thread").clicked()
                            && let Some(thread) = &s.last_thread_id
                        {
                            self.open_thread(s.project.clone(), thread.clone());
                        }
                    }
                });
                let mut preview = egui::text::LayoutJob::simple(s.prompt.clone(), egui::FontId::proportional(13.0), p().muted, ui.available_width());
                preview.wrap.max_rows = 2;
                preview.wrap.overflow_character = Some('…');
                ui.label(preview);
                if !s.note.is_empty() {
                    let color = if s.enabled { p().muted } else { p().warn };
                    ui.add(Label::new(RichText::new(format!("{}  {}", icon::WARNING, s.note)).size(12.0).color(color)).wrap());
                }
                let chips = |ui: &mut Ui| {
                    chip(ui, |_| {}, if s.target.is_some() { "Same thread" } else if s.worktree { "New worktree" } else { "New thread" });
                    if let Some(command) = &s.only_if {
                        chip(ui, |ui| { ui.label(ico(icon::TERMINAL).size(13.0).color(p().muted)); }, command);
                    }
                };
                if ui.available_width() >= WIDE {
                    ui.horizontal(|ui| {
                        chips(ui);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.schedule_actions(ui, found));
                    });
                } else {
                    ui.horizontal_wrapped(chips);
                    let line = egui::vec2(ui.available_width(), 32.0);
                    ui.allocate_ui_with_layout(line, Layout::right_to_left(Align::Center), |ui| self.schedule_actions(ui, found));
                }
            });
        });
    }

    fn schedule_actions(&mut self, ui: &mut Ui, found: &Card) {
        let s = &found.s;
        let more = tip_icon_button(ui, icon::DOTS_THREE, &format!("More for {}", s.name), true);
        self.hot.entry("schedule-more").or_insert(more.rect);
        egui::Popup::menu(&more).show(|ui| {
            menu_list(ui);
            if menu_item(ui, icon::COPY, "Duplicate", "", p().text).clicked() {
                let copy = Schedule { id: uuid::Uuid::new_v4().to_string(), name: format!("{} copy", s.name), enabled: false, last_run_at: None, last_thread_id: None, missed_at: None, last_slot: None, ..s.clone() };
                self.schedules_page_state.fresh = Some((copy.id.clone(), Instant::now()));
                self.core.save_schedule(copy);
                ui.close();
            }
            let (glyph, label) = if s.enabled { (icon::PAUSE, "Pause") } else { (icon::PLAY, "Resume") };
            if !s.spent() && menu_item(ui, glyph, label, "", p().text).clicked() {
                self.core.set_schedule_enabled(&s.id, !s.enabled);
                ui.close();
            }
            let delete = menu_item(ui, icon::TRASH, "Delete", "", p().bad);
            self.hot.insert("schedule-delete", delete.rect);
            if delete.clicked() {
                self.schedules_page_state.delete = Some(s.id.clone());
                ui.close();
            }
        });
        let edit = action(ui, icon::PENCIL_SIMPLE, "Edit");
        self.hot.entry("schedule-edit").or_insert(edit.rect);
        if edit.clicked() {
            self.schedules_page_state.form = Some(Form::edit(s));
        }
        let run = ui.add_enabled_ui(s.enabled && !s.spent(), |ui| action(ui, icon::PLAY, "Run now")).inner;
        self.hot.entry("schedule-run").or_insert(run.rect);
        let run = run.on_disabled_hover_text(if s.spent() { "Edit it and pick a new time to run it again" } else { "Turn it on to run it" });
        let run = match s.cadence {
            Cadence::Once { .. } => run.on_hover_text("Runs it now instead of at its time"),
            _ if s.only_if.is_some() => run.on_hover_text("Runs it now without the “Only run if” command"),
            _ => run,
        };
        if run.clicked() {
            if found.busy {
                self.schedules_page_state.rerun = Some(s.id.clone());
            } else {
                self.core.run_schedule(&s.id);
            }
        }
    }

    fn schedule_dialogs(&mut self, ctx: &egui::Context) {
        let find = |core: &Core, id: &Option<String>| {
            let st = core.lock();
            id.as_ref().and_then(|id| st.schedules.iter().find(|s| &s.id == id)).map(|s| (s.id.clone(), s.name.clone(), s.target.is_some()))
        };
        let delete = find(&self.core, &self.schedules_page_state.delete);
        if let Some((id, name, _)) = delete {
            match confirm(ctx, "schedule-delete", &format!("Delete “{name}”?"), "Stops future runs. Past threads stay in History.", "Delete", p().danger) {
                Some(true) => {
                    self.core.delete_schedule(&id);
                    self.schedules_page_state.delete = None;
                }
                Some(false) => self.schedules_page_state.delete = None,
                None => {}
            }
        }
        let rerun = find(&self.core, &self.schedules_page_state.rerun);
        if let Some((id, name, same)) = rerun {
            let body = if same { "Its thread is busy, so this run waits in that thread’s queue." } else { "The last run has not finished. This starts another agent alongside it." };
            match confirm(ctx, "schedule-rerun", &format!("Run “{name}” again?"), body, "Run now", p().text) {
                Some(true) => {
                    self.core.run_schedule(&id);
                    self.schedules_page_state.rerun = None;
                }
                Some(false) => self.schedules_page_state.rerun = None,
                None => {}
            }
        }
    }

    fn schedule_branches(&mut self, ctx: &egui::Context, project: &str) -> Option<Option<Vec<String>>> {
        let page = &mut self.schedules_page_state;
        if page.branches.as_ref().is_none_or(|(of, _)| of != project) {
            let path = self.core.lock().project(project).map(|p| p.path.clone())?;
            let (job, ctx): (Job<Option<Vec<String>>>, _) = (Job::default(), ctx.clone());
            page.branches = Some((project.to_string(), job.clone()));
            std::thread::spawn(move || {
                let found = crate::git::branches(&path);
                *job.lock().unwrap() = Some(found);
                ctx.request_repaint();
            });
        }
        page.branches.as_ref().and_then(|(_, job)| job.lock().unwrap().clone())
    }

    fn schedule_form(&mut self, ctx: &egui::Context) {
        let Some(mut form) = self.schedules_page_state.form.take() else {
            self.schedules_page_state.branches = None;
            return;
        };
        let branches = self.schedule_branches(ctx, &form.project);
        let (lists, autonomous) = {
            let st = self.core.lock();
            let projects = st.projects.iter().filter(|p| !p.archived).map(|p| (p.id.clone(), p.name.clone())).collect();
            let mut threads: Vec<&Thread> = eligible(&st, &form.project).collect();
            threads.sort_by_key(|t| std::cmp::Reverse(t.last_active));
            let threads = threads.iter().map(|t| (t.id.clone(), t.title.clone(), shown_choice(&st, t))).collect();
            let target = form.target.as_deref().and_then(|id| st.thread(id));
            let autonomous = target.map_or_else(|| !st.asks_first(&form.project), |t| st.autonomous(t));
            (Lists { projects, threads, branches }, autonomous)
        };
        if form.target.as_ref().is_some_and(|id| lists.threads.iter().all(|(t, ..)| t != id)) {
            form.target = None;
        }
        let screen = ctx.content_rect().size();
        let grown = reveal(ctx, form.opened, BASE);
        let now = crate::core::unix_now();
        let (mut save, mut cancel) = (false, false);
        let frame = Frame::popup(&ctx.global_style()).inner_margin(0);
        let modal = egui::Modal::new(egui::Id::new("schedule-form")).frame(frame).show(ctx, |ui| {
            ui.multiply_opacity(grown);
            ui.set_width((screen.x - 64.0).min(FORM_WIDTH));
            ui.spacing_mut().item_spacing.y = 0.0;
            let top = ui.cursor().top();
            Frame::new().inner_margin(Margin { left: 24, right: 16, top: 18, bottom: 12 }).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if form.id.is_some() { "Edit task" } else { "New task" }).font(medium(18.0)).color(p().text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let close = tip_icon_button(ui, icon::X, "Close", true);
                        self.hot.insert("schedule-close", close.rect);
                        cancel |= close.clicked();
                    });
                });
            });
            let key = ui.id().with("footer");
            let footer: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(66.0);
            let room = screen.y - 48.0 - (ui.cursor().top() - top) - footer;
            egui::ScrollArea::vertical().id_salt("schedule-fields").auto_shrink([false, true]).max_height(room.max(80.0)).show(ui, |ui| {
                Frame::new().inner_margin(Margin { left: 24, right: 24, top: 4, bottom: 16 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    save |= self.schedule_fields(ui, &mut form, &lists, now);
                });
            });
            let shown = Frame::new().inner_margin(Margin::symmetric(24, 16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(error) = form.error {
                    ui.add(Label::new(RichText::new(error).color(p().bad)).wrap());
                    ui.add_space(12.0);
                }
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let button = ui.add(primary_button(if form.id.is_some() { "Save" } else { "Create task" }).min_size(egui::vec2(72.0, 34.0)));
                    self.hot.insert("save-schedule", button.rect);
                    save |= button.clicked();
                    cancel |= ui.add(Button::new("Cancel").min_size(egui::vec2(72.0, 34.0))).clicked();
                    if autonomous {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(ico(icon::SHIELD_CHECK).size(14.0).color(p().faint));
                            ui.add(Label::new(RichText::new("Runs without asking").size(12.0).color(p().faint)).truncate())
                                .on_hover_text("Your approval setting is Run freely, so a run will not stop to ask.");
                        });
                    }
                });
            }).response.rect;
            ui.painter().hline(shown.x_range(), shown.top(), Stroke::new(1.0, p().line));
            if (shown.height() - footer).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(key, shown.height()));
                ctx.request_discard("schedule form footer");
            }
        });
        if ctx.global_style().animation_time > 0.0 {
            let center = modal.response.rect.center().to_vec2();
            use egui::emath::TSTransform;
            let around = [TSTransform::from_translation(center), TSTransform::from_scaling(0.96 + 0.04 * grown), TSTransform::from_translation(-center)];
            ctx.set_transform_layer(modal.response.layer_id, around.into_iter().fold(TSTransform::IDENTITY, |all, next| all * next));
        }
        if save {
            let no_repo = form.worktree && !form.same_thread && lists.branches == Some(None);
            match form.finish(now) {
                Ok(_) if no_repo => form.error = Some(NO_REPO),
                Ok(schedule) => {
                    if form.id.is_none() {
                        self.schedules_page_state.fresh = Some((schedule.id.clone(), Instant::now()));
                    }
                    self.core.save_schedule(schedule);
                    return;
                }
                Err(error) => form.error = Some(error),
            }
        }
        if !cancel && !modal.should_close() {
            self.schedules_page_state.form = Some(form);
        }
    }

    fn schedule_fields(&mut self, ui: &mut Ui, form: &mut Form, lists: &Lists, now: i64) -> bool {
        let mut submit = false;
        let mut line = |ui: &mut Ui, text: &mut String, hint: &str, width: f32| {
            let edit = ui.add(text_field(egui::TextEdit::singleline(text)).hint_text(hint).desired_width(width));
            submit |= edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            edit
        };
        let name = line(ui, &mut form.name, "Name, e.g. Morning PR check", f32::INFINITY);
        self.hot.insert("schedule-name", name.rect);
        ui.add_space(10.0);
        let prompt = ui.add(text_field(egui::TextEdit::multiline(&mut form.prompt)).hint_text("What should the agent do each time this runs?").desired_rows(4).desired_width(f32::INFINITY));
        self.hot.insert("schedule-prompt", prompt.rect);

        section(ui, "Runs in");
        form_row(ui, true, "Project", "", |ui| {
            let chosen = lists.projects.iter().find(|(id, _)| *id == form.project).map_or("Choose a project", |(_, name)| name.as_str());
            dropdown(ui, "Project", chosen, |ui| {
                for (id, name) in &lists.projects {
                    if option(ui, *id == form.project, name) && *id != form.project {
                        (form.project, form.target, form.base) = (id.clone(), None, None);
                    }
                }
            });
        });
        if !form.same_thread {
            form_row(ui, false, "Workspace", "", |ui| {
                let chosen = if form.worktree { "Create a new worktree" } else { "Project folder" };
                dropdown(ui, "Workspace", chosen, |ui| {
                    for (worktree, label) in [(false, "Project folder"), (true, "Create a new worktree")] {
                        if option(ui, form.worktree == worktree, label) {
                            form.worktree = worktree;
                        }
                    }
                });
            });
            if form.worktree {
                form_row(ui, false, "Base branch", "", |ui| {
                    if lists.branches.is_none() {
                        let skeleton = Skeleton::new(ui, ui.id().with("schedule-branches-loading"));
                        ui.add_space(ui.spacing().button_padding.x);
                        skeleton.block(ui, 12.0, 9.0, 3.0);
                        let font = egui::TextStyle::Button.resolve(ui.style());
                        let width = ui.fonts_mut(|f| f.layout_no_wrap(CURRENT_BRANCH.into(), font.clone(), p().text).size().x);
                        skeleton.label(ui, width, font);
                        return;
                    }
                    let chosen = form.base.clone().unwrap_or_else(|| CURRENT_BRANCH.into());
                    dropdown(ui, "Base branch", &chosen, |ui| {
                        if option(ui, form.base.is_none(), CURRENT_BRANCH) {
                            form.base = None;
                        }
                        for branch in lists.branches.iter().flatten().flatten() {
                            if option(ui, form.base.as_ref() == Some(branch), branch) {
                                form.base = Some(branch.clone());
                            }
                        }
                    });
                });
            }
        }
        let note = if form.same_thread {
            "Each run is sent to that thread. If it is busy, the run waits in its queue. If it is deleted, a new thread takes its place."
        } else {
            "Each run starts a new thread with the workspace and model here."
        };
        form_row(ui, false, "Thread", note, |ui| {
            let chosen = if form.same_thread {
                lists.threads.iter().find(|(id, ..)| Some(id) == form.target.as_ref()).map_or("Choose a thread", |(_, title, _)| title.as_str())
            } else {
                "New thread each run"
            };
            dropdown(ui, "Thread", chosen, |ui| {
                if option(ui, !form.same_thread, "New thread each run") {
                    (form.same_thread, form.target) = (false, None);
                }
                for (id, title, shown) in &lists.threads {
                    if option(ui, form.same_thread && Some(id) == form.target.as_ref(), title) {
                        (form.same_thread, form.target, form.choice) = (true, Some(id.clone()), shown.clone());
                    }
                }
            });
        });
        let note = if form.same_thread { "If that thread has moved to another provider, it keeps its own model." } else { "" };
        form_row(ui, false, "Model", note, |ui| self.pick_for(ui, &mut form.choice, Approve::Hidden));
        form_row(ui, false, "Stop after", "A run still working after this long is stopped.", |ui| {
            let chosen = LIMITS.iter().find(|(most, _)| *most == form.max_minutes).map_or("Custom", |(_, label)| label);
            dropdown(ui, "Stop after", chosen, |ui| {
                for (most, label) in LIMITS {
                    if option(ui, most == form.max_minutes, label) {
                        form.max_minutes = most;
                    }
                }
            });
        });
        if form.worktree && !form.same_thread && lists.branches == Some(None) {
            ui.add(Label::new(RichText::new(NO_REPO).size(12.0).color(p().warn)).wrap());
        }

        ui.add_space(22.0);
        let preview = match form.cadence(now) {
            Ok(cadence) => format!("Next runs: {}", next_runs(cadence, now).into_iter().map(stamp).collect::<Vec<_>>().join(",  ")),
            Err(why) => why.to_string(),
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("Schedule").font(medium(11.5)).color(p().faint));
            info(ui, &preview);
        });
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_height(34.0);
            let kinds = [(When::Time, "At a time"), (When::Once, "Once"), (When::Interval, "Every interval")];
            let when = ui.scope(|ui| choice(ui, &mut form.when, &kinds)).response;
            self.hot.insert("schedule-when", when.rect);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                match form.when {
                    When::Time => {
                        line(ui, &mut form.time, "9:00", 72.0);
                    }
                    When::Once => {
                        line(ui, &mut form.time, "9:00", 72.0);
                        line(ui, &mut form.date, "2027-01-31", 112.0);
                    }
                    When::Interval => {
                        ui.label(RichText::new("hours").color(p().muted));
                        line(ui, &mut form.hours, "6", 40.0);
                    }
                }
            });
        });
        if form.when == When::Time {
            ui.add_space(10.0);
            day_chips(ui, &mut form.days);
        }

        ui.add_space(22.0);
        let fold = ui.id().with(("schedule-condition", form.opened));
        let mut open = ui.data(|d| d.get_temp(fold)).unwrap_or(!form.only_if.is_empty());
        let (head, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), Sense::click());
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, "Only run if"));
        if response.clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_temp(fold, open));
        }
        let caret = egui::Rect::from_center_size(head.left_center() + egui::vec2(6.0, 0.0), egui::Vec2::splat(13.0));
        disclosure_caret(ui, caret, disclosure_openness(ui.ctx(), fold, open), p().muted, 13.0);
        ui.painter().text(head.left_center() + egui::vec2(20.0, 0.0), egui::Align2::LEFT_CENTER, "Only run if", egui::FontId::proportional(13.0), p().muted);
        ui.painter().text(head.right_center(), egui::Align2::RIGHT_CENTER, "optional", egui::FontId::proportional(12.0), p().faint);
        if response.has_focus() {
            ui.painter().rect_stroke(head, 6, Stroke::new(2.0, p().text), egui::StrokeKind::Outside);
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
        self.hot.insert("schedule-only-if", head);
        if open {
            ui.add_space(8.0);
            let check = line(ui, &mut form.only_if, "test -n \"$(git status --porcelain)\"", f32::INFINITY);
            self.hot.insert("schedule-only-if", check.rect);
            ui.add_space(6.0);
            ui.add(Label::new(RichText::new("A shell command, run as you in the project folder for up to a minute. The task starts only if it exits with 0.").size(12.0).color(p().faint)).wrap());
        }
        submit
    }
}

pub(super) fn confirm(ctx: &egui::Context, id: &str, title: &str, body: &str, verb: &str, ink: Color32) -> Option<bool> {
    let modal = dialog(ctx, egui::Id::new(id)).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.add(Label::new(RichText::new(title).font(medium(16.0)).color(p().text)).wrap());
        ui.add(Label::new(RichText::new(body).color(p().muted)).wrap());
        ui.add_space(10.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
            let go = ui.button(RichText::new(verb).color(ink)).clicked();
            (ui.button("Cancel").clicked(), go)
        })
        .inner
    });
    let (cancel, go) = modal.inner;
    if go { Some(true) } else if cancel || modal.should_close() { Some(false) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_cards_stay_in_one_row_at_narrow_and_wide_widths() {
        for width in [380.0, 760.0] {
            let ctx = egui::Context::default();
            let mut positions = [egui::Pos2::ZERO; TEMPLATES.len()];
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0))),
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                template_row(ui, |ui, at| {
                    positions[at] = ui.label(TEMPLATES[at].name).rect.min;
                });
            });
            assert!(positions.windows(2).all(|pair| pair[0].x < pair[1].x && (pair[0].y - pair[1].y).abs() < 1.0), "{positions:?}");
        }
    }

    #[test]
    fn the_task_form_fits_and_folds_the_condition_away() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.core.open_project(&dir.0.to_string_lossy());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 800.0));
        app.new_schedule(None);
        let shown = |app: &mut App| {
            let mut out = Default::default();
            for step in 0..8 {
                out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(step as f64 * 0.1), ..Default::default() }, |ui| app.schedule_form(ui.ctx()));
                out.textures_delta.clear();
            }
            out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if s.clip_rect.contains(t.visual_bounding_rect().center()) => Some(t.galley.text().to_string()),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let texts = shown(&mut app);
        for text in ["Project", "Workspace", "Thread", "Model", "Schedule", "Mo", "Su", "Only run if", "Create task"] {
            assert!(texts.iter().any(|t| t == text), "{text}: {texts:?}");
        }
        assert!(!texts.iter().any(|t| t.starts_with("A shell command")), "{texts:?}");
        app.schedules_page_state.form.as_mut().unwrap().same_thread = true;
        let texts = shown(&mut app);
        assert!(!texts.iter().any(|t| t == "Workspace"), "{texts:?}");
        assert!(texts.iter().any(|t| t.starts_with("Choose a thread")), "{texts:?}");
    }

    #[test]
    fn times_are_read_on_either_clock() {
        for (text, want) in [("9:00", (9, 0)), ("09:05", (9, 5)), ("17", (17, 0)), ("5:30 pm", (17, 30)), ("12 am", (0, 0)), ("12:15PM", (12, 15))] {
            assert_eq!(parse_time(text), Some(want), "{text}");
        }
        for text in ["", "24:00", "9:60", "13 pm", "0 am", "nine"] {
            assert_eq!(parse_time(text), None, "{text}");
        }
    }

    #[test]
    fn a_form_keeps_a_schedule_as_it_was_and_refuses_an_empty_prompt() {
        let now = crate::core::unix_now();
        let past = once_at("2020-02-29", (9, 5)).unwrap();
        let cadences = [
            Cadence::Hours(3),
            Cadence::Hours(1000),
            Cadence::At { days: WEEK, hour: 9, min: 5 },
            Cadence::At { days: WEEKDAYS, hour: 0, min: 0 },
            Cadence::At { days: 0b100_0001, hour: 23, min: 59 },
            Cadence::Once { at: past },
        ];
        for cadence in cadences {
            let mut form = Form::blank("p".into(), (Provider::Claude, "m".into(), "low".into()));
            (form.name, form.prompt) = ("n".into(), "go".into());
            let mut saved = form.finish(now).unwrap();
            (saved.cadence, saved.worktree, saved.base, saved.only_if) = (cadence, true, Some("main".into()), Some("true".into()));
            saved.max_minutes = Some(60);
            let back = Form::edit(&saved).finish(now).unwrap();
            assert_eq!(back, saved);
            let mut empty = Form::edit(&saved);
            empty.prompt = " \n".into();
            assert!(empty.finish(now).is_err());
        }
        assert_eq!(cadence_label(Cadence::At { days: 0b100_0011, hour: 13, min: 0 }), "Mon, Sat, Sun · 1:00 pm");
    }

    #[test]
    fn a_one_time_task_needs_a_real_date_that_is_still_ahead() {
        let mut form = Form::blank("p".into(), (Provider::Claude, "m".into(), "low".into()));
        (form.when, form.time) = (When::Once, "9:00".into());
        let now = once_at("2026-06-15", (9, 0)).unwrap();
        for (date, fine) in [("2026-06-15", false), ("2026-06-16", true), ("2026-02-30", false), ("2026-13-01", false), ("tomorrow", false), ("2026-06-16-1", false)] {
            form.date = date.into();
            assert_eq!(form.cadence(now).is_ok(), fine, "{date}");
        }
        form.when = When::Interval;
        for (hours, fine) in [("1", true), (" 24 ", true), ("0", false), ("1.5", false), ("", false), ("721", false)] {
            form.hours = hours.into();
            assert_eq!(form.cadence(now).is_ok(), fine, "{hours}");
        }
        assert_eq!(next_runs(Cadence::Once { at: now }, now - 60), [now]);
    }

    #[test]
    fn escape_closes_the_task_form_before_settings() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, key: Option<(Key, egui::Modifiers)>| {
            time += 0.03;
            let events = key.map(|(key, modifiers)| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }).into_iter().collect();
            let input = egui::RawInput { time: Some(time), predicted_dt: 0.03, events, ..Default::default() };
            ctx.run_ui(input, |ui| app.settings_modal(ui.ctx())).textures_delta.clear();
        };
        app.open_schedules();
        app.new_schedule(None);
        for _ in 0..8 {
            frame(&mut app, None);
        }
        frame(&mut app, Some((Key::Comma, egui::Modifiers::COMMAND)));
        assert!(app.show_settings && app.schedules_page_state.form.is_some());
        frame(&mut app, Some((Key::Escape, egui::Modifiers::NONE)));
        assert!(app.show_settings && app.schedules_page_state.form.is_none());
        frame(&mut app, None);
        frame(&mut app, Some((Key::Escape, egui::Modifiers::NONE)));
        assert!(!app.show_settings);
    }
}

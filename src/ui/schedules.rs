use super::composer::{Choice, shown_choice};
use super::history::status_pill;
use super::*;
use crate::core::schedule::upcoming;
use crate::state::{Cadence, Schedule, WEEK, WEEKDAYS};
use egui::{Button, Label};

const CARD_GAP: f32 = 12.0;
const FIELD_GAP: f32 = 18.0;
const CURRENT_BRANCH: &str = "Current branch";
const NO_REPO: &str = "A new worktree needs a Git repository with at least one commit.";
const WIDE: f32 = 680.0;
const FORM_WIDTH: f32 = 580.0;
const THREE_ACROSS: f32 = 620.0;
const SIDE_BY_SIDE: f32 = 440.0;
const MOST_HOURS: u32 = 720;
const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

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
    same_thread: bool,
    target: Option<String>,
    choice: Choice,
    enabled: bool,
    error: Option<&'static str>,
    opened: Instant,
}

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

fn parse_time(text: &str) -> Option<(u8, u8)> {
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

pub(super) fn badge(ui: &mut Ui, (approvals, missed): (usize, usize)) {
    let (text, color) = match (approvals, missed) {
        (0, 0) => return,
        (0, _) => (missed.to_string(), p().warn),
        _ => (format!("{approvals}!"), p().agent),
    };
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(text).font(medium(11.5)).color(color)));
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

fn field(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).font(medium(13.0)).color(p().text));
    ui.add_space(6.0);
}

fn hint(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.add(Label::new(RichText::new(text).size(12.0).color(p().faint)).wrap());
}

fn pair(ui: &mut Ui, mut side: impl FnMut(&mut Ui, usize)) {
    if ui.available_width() < SIDE_BY_SIDE {
        side(ui, 0);
        ui.add_space(FIELD_GAP);
        side(ui, 1);
    } else {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.columns(2, |sides| {
            for (at, ui) in sides.iter_mut().enumerate() {
                side(ui, at);
            }
        });
    }
}

fn select(ui: &mut Ui, id: &str, chosen: &str, rows: impl FnOnce(&mut Ui)) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 34.0;
        let width = ui.available_width();
        egui::ComboBox::from_id_salt(id).selected_text(chosen).width(width).truncate().show_ui(ui, |ui| {
            ui.set_max_width(width);
            menu_rows(ui);
            rows(ui);
        }).response
    }).inner
}

fn option(ui: &mut Ui, on: bool, label: &str) -> bool {
    ui.add(Button::selectable(on, label).truncate()).clicked()
}

fn segments(ui: &mut Ui, role: egui::WidgetType, cells: &[(&str, &str, bool)]) -> Option<usize> {
    let (track, track_resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().rect_filled(track, 10, p().tint);
    let inner = track.shrink(3.0);
    let width = inner.width() / cells.len().max(1) as f32;
    let mut clicked = None;
    let sel = cells.iter().position(|(_, _, on)| *on);
    if let Some(sel) = sel {
        let target_x = inner.left() + width * sel as f32 + 1.5;
        let target_w = (width - 3.0).max(4.0);
        let (mut px, mut pw) = (target_x, target_w);
        if ui.style().animation_time > 0.0 {
            let now = ui.input(|i| i.time);
            let key = track_resp.id.with("seg-pill");
            let state: (usize, f32, f32, f32, f32, f64) = ui.ctx().data_mut(|d| {
                let entry = d.get_temp_mut_or_insert_with(key, || (sel, target_x, target_w, target_x, target_w, now - f64::from(MOTION_SEGMENT)));
                if entry.0 != sel {
                    let progress = egui::emath::easing::cubic_out(((now - entry.5) as f32 / MOTION_SEGMENT).clamp(0.0, 1.0));
                    let cur_x = egui::lerp(entry.1..=entry.3, progress);
                    let cur_w = egui::lerp(entry.2..=entry.4, progress);
                    *entry = (sel, cur_x, cur_w, target_x, target_w, now);
                } else if (entry.3 - target_x).abs() > 1.0 || (entry.4 - target_w).abs() > 1.0 {
                    *entry = (sel, target_x, target_w, target_x, target_w, now - f64::from(MOTION_SEGMENT));
                }
                *entry
            });
            let elapsed = (now - state.5) as f32;
            if elapsed < MOTION_SEGMENT {
                let eased = egui::emath::easing::cubic_out((elapsed / MOTION_SEGMENT).clamp(0.0, 1.0));
                px = egui::lerp(state.1..=state.3, eased);
                pw = egui::lerp(state.2..=state.4, eased);
                ui.ctx().request_repaint();
            }
        }
        ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(px, inner.top()), egui::vec2(pw, inner.height())), 7, p().link);
    }
    for (at, (label, name, on)) in cells.iter().enumerate() {
        let rect = egui::Rect::from_min_size(inner.min + egui::vec2(width * at as f32, 0.0), egui::vec2(width, inner.height()));
        let hit = ui.interact(rect, ui.id().with((cells[0].1, at)), Sense::click());
        hit.widget_info(|| egui::WidgetInfo::selected(role, hit.enabled(), *on, *name));
        let on_t = motion_linear(ui.ctx(), hit.id.with("on"), *on, MOTION_SEGMENT);
        let hov_t = motion_linear(ui.ctx(), hit.id.with("hov"), hit.hovered(), MOTION_HOVER);
        if !*on && hov_t > 0.0 {
            ui.painter().rect_filled(rect.shrink2(egui::vec2(1.5, 0.0)), 7, p().pill().gamma_multiply(hov_t));
        }
        let color = p().muted.lerp_to_gamma(p().text, hov_t).lerp_to_gamma(p().page, on_t);
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, *label, medium(13.0), color);
        if hit.has_focus() {
            ui.painter().rect_stroke(rect, 7, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        if hit.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(*name).clicked() {
            clicked = Some(at);
        }
    }
    clicked
}

fn outline(margin: impl Into<Margin>) -> Frame {
    Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(margin)
}

fn card_row(ui: &mut Ui, id: &str, mut content: impl FnMut(&mut Ui, usize)) {
    let across = if ui.available_width() < THREE_ACROSS { 1 } else { 3 };
    let width = (ui.available_width() - CARD_GAP * (across - 1) as f32) / across as f32;
    let key = ui.make_persistent_id((id, across));
    let known: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(0.0);
    let mut tallest = 0.0f32;
    let mut cell = |ui: &mut Ui, at: usize| {
        outline(Margin::same(14)).show(ui, |ui| {
            ui.set_width(width - 30.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            if across > 1 {
                ui.set_min_height(known);
            }
            tallest = tallest.max(ui.scope(|ui| content(ui, at)).response.rect.height());
        });
    };
    if across == 1 {
        for at in 0..3 {
            cell(ui, at);
        }
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = CARD_GAP;
        for at in 0..3 {
            ui.vertical(|ui| cell(ui, at));
        }
    });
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
            ui.label(RichText::new("Your tasks").font(medium(14.0)).color(p().text));
            info(ui, "Tasks start at their scheduled time while Leo Code is open. Missed runs start once on next launch.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let new = ui.add_enabled_ui(any_project, |ui| action(ui, icon::PLUS, "New task")).inner;
                self.hot.insert("new-schedule", new.rect);
                if new.on_disabled_hover_text("Open a project first").clicked() {
                    self.new_schedule(None);
                }
            });
        });
        if cards.is_empty() {
            self.schedules_empty(ui, any_project);
        } else {
            outline(Margin::ZERO).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                for (at, found) in cards.iter().enumerate() {
                    if at > 0 {
                        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p().line));
                    }
                    self.schedule_card(ui, found);
                }
            });
        }
        ui.add_space(20.0);
        ui.label(RichText::new("Start from an example").font(medium(14.0)).color(p().text));
        ui.add_enabled_ui(any_project, |ui| card_row(ui, "templates", |ui, at| self.template_card(ui, at)));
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
        let action_btn = if any_project {
            Some((icon::PLUS, "New task"))
        } else {
            Some((icon::FOLDER_SIMPLE, "Open a project first"))
        };
        if empty_state(ui, icon::CLOCK, "No scheduled tasks", "Run a prompt on a schedule while Leo Code is open.", action_btn) {
            if any_project {
                self.new_schedule(None);
            } else {
                self.open_project();
            }
        }
    }

    fn template_card(&mut self, ui: &mut Ui, at: usize) {
        let found = &TEMPLATES[at];
        ui.horizontal(|ui| {
            ui.label(ico(found.glyph).color(p().muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                Frame::new().fill(p().tint).corner_radius(6).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
                    ui.label(RichText::new(cadence_label(found.cadence)).font(medium(12.0)).color(p().text));
                });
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
            Some((id, at)) if *id == s.id => reveal(ui.ctx(), *at, 220),
            _ => 1.0,
        };
        ui.add_space(8.0 * (1.0 - entered));
        ui.scope(|ui| {
            ui.multiply_opacity(entered);
            Frame::new().inner_margin(Margin::same(16)).show(ui, |ui| {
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
                    ui.label(ico(icon::CLOCK).size(12.5).color(p().muted));
                    ui.add(Label::new(RichText::new(cadence_label(s.cadence)).size(12.0).color(p().muted)).truncate());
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
            menu_rows(ui);
            ui.set_min_width(140.0);
            if ui.button("Duplicate").clicked() {
                let copy = Schedule { id: uuid::Uuid::new_v4().to_string(), name: format!("{} copy", s.name), enabled: false, last_run_at: None, last_thread_id: None, missed_at: None, last_slot: None, ..s.clone() };
                self.schedules_page_state.fresh = Some((copy.id.clone(), Instant::now()));
                self.core.save_schedule(copy);
                ui.close();
            }
            if !s.spent() && ui.button(if s.enabled { "Pause" } else { "Resume" }).clicked() {
                self.core.set_schedule_enabled(&s.id, !s.enabled);
                ui.close();
            }
            let delete = ui.button(RichText::new("Delete").color(p().danger));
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
            let threads = threads.iter().map(|t| (t.id.clone(), t.title.clone(), shown_choice(t))).collect();
            let autonomous = st.project(&form.project).and_then(|p| p.overrides.autonomous).unwrap_or(st.settings.autonomous);
            (Lists { projects, threads, branches }, autonomous)
        };
        if form.target.as_ref().is_some_and(|id| lists.threads.iter().all(|(t, ..)| t != id)) {
            form.target = None;
        }
        let screen = ctx.content_rect().size();
        let grown = reveal(ctx, form.opened, 180);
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
                Frame::new().inner_margin(Margin { left: 24, right: 24, top: 4, bottom: 20 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    save |= self.schedule_fields(ui, &mut form, &lists, now);
                    ui.add_space(FIELD_GAP);
                    policy_row(ui, autonomous);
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
        field(ui, "Name");
        let name = line(ui, &mut form.name, "e.g. Morning PR check", f32::INFINITY);
        self.hot.insert("schedule-name", name.rect);

        ui.add_space(FIELD_GAP);
        field(ui, "Destination");
        let chosen = if form.same_thread { "An existing thread" } else { "New thread each run" };
        select(ui, "schedule-destination", chosen, |ui| {
            for (same, label) in [(false, "New thread each run"), (true, "An existing thread")] {
                if option(ui, form.same_thread == same, label) {
                    form.same_thread = same;
                }
            }
        });
        hint(ui, if form.same_thread {
            "Each run is sent to that thread. If it is busy, the run waits in its queue. If it is deleted, a new thread takes its place."
        } else {
            "Each run starts a new thread with the workspace and model below."
        });

        ui.add_space(FIELD_GAP);
        pair(ui, |ui, side| {
            if side == 0 {
                field(ui, "Project");
                let chosen = lists.projects.iter().find(|(id, _)| *id == form.project).map_or("Choose a project", |(_, name)| name.as_str());
                select(ui, "schedule-project", chosen, |ui| {
                    for (id, name) in &lists.projects {
                        if option(ui, *id == form.project, name) && *id != form.project {
                            (form.project, form.target, form.base) = (id.clone(), None, None);
                        }
                    }
                });
            } else if form.same_thread {
                field(ui, "Thread");
                let empty = if lists.threads.is_empty() { "No threads in this project yet" } else { "Choose a thread" };
                let chosen = lists.threads.iter().find(|(id, ..)| Some(id) == form.target.as_ref()).map_or(empty, |(_, title, _)| title.as_str());
                select(ui, "schedule-thread", chosen, |ui| {
                    for (id, title, shown) in &lists.threads {
                        if option(ui, Some(id) == form.target.as_ref(), title) {
                            (form.target, form.choice) = (Some(id.clone()), shown.clone());
                        }
                    }
                });
            } else {
                field(ui, "Workspace");
                let chosen = if form.worktree { "Create a new worktree" } else { "Project folder" };
                select(ui, "schedule-workspace", chosen, |ui| {
                    for (worktree, label) in [(false, "Project folder"), (true, "Create a new worktree")] {
                        if option(ui, form.worktree == worktree, label) {
                            form.worktree = worktree;
                        }
                    }
                });
            }
        });

        if form.worktree && !form.same_thread {
            ui.add_space(FIELD_GAP);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(RichText::new("Base branch").font(medium(13.0)).color(p().text));
                if lists.branches.is_none() {
                    skeleton_bar(ui, ui.id().with("schedule-branches-loading"), 96.0, 9.0);
                }
            });
            ui.add_space(6.0);
            let chosen = form.base.clone().unwrap_or_else(|| CURRENT_BRANCH.into());
            select(ui, "schedule-base", &chosen, |ui| {
                if option(ui, form.base.is_none(), CURRENT_BRANCH) {
                    form.base = None;
                }
                for branch in lists.branches.iter().flatten().flatten() {
                    if option(ui, form.base.as_ref() == Some(branch), branch) {
                        form.base = Some(branch.clone());
                    }
                }
            });
            if lists.branches == Some(None) {
                ui.add_space(6.0);
                ui.add(Label::new(RichText::new(NO_REPO).size(12.0).color(p().warn)).wrap());
            }
        }

        ui.add_space(FIELD_GAP);
        field(ui, "Prompt");
        let prompt = ui.add(text_field(egui::TextEdit::multiline(&mut form.prompt)).hint_text("What should the agent do each time this runs?").desired_rows(5).desired_width(f32::INFINITY));
        self.hot.insert("schedule-prompt", prompt.rect);

        ui.add_space(FIELD_GAP);
        field(ui, "Model");
        ui.horizontal(|ui| self.pick_for(ui, &mut form.choice, false));
        if form.same_thread {
            hint(ui, "If that thread has moved to another provider, it keeps its own model.");
        }

        ui.add_space(FIELD_GAP);
        field(ui, "Schedule");
        let kinds = [(When::Time, "At a time"), (When::Once, "Once"), (When::Interval, "Every interval")];
        let when_resp = ui.scope(|ui| choice(ui, &mut form.when, &kinds)).response;
        self.hot.insert("schedule-when", when_resp.rect);
        ui.add_space(12.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_height(34.0);
            ui.spacing_mut().item_spacing.x = 10.0;
            let word = |ui: &mut Ui, text: &str| ui.label(RichText::new(text).color(p().muted));
            match form.when {
                When::Time => {
                    word(ui, "Run at");
                    line(ui, &mut form.time, "9:00", 84.0);
                    word(ui, "on");
                }
                When::Once => {
                    word(ui, "Run on");
                    line(ui, &mut form.date, "2027-01-31", 110.0);
                    word(ui, "at");
                    line(ui, &mut form.time, "9:00", 84.0);
                }
                When::Interval => {
                    word(ui, "Run every");
                    line(ui, &mut form.hours, "6", 56.0);
                    word(ui, "hours");
                }
            }
        });
        if form.when == When::Time {
            ui.add_space(12.0);
            let days: [usize; 7] = std::array::from_fn(|i| (i + 1) % 7);
            if let Some(at) = segments(ui, egui::WidgetType::Checkbox, &days.map(|day| (&DAY_NAMES[day][..2], DAY_NAMES[day], form.days & (1 << day) != 0))) {
                form.days ^= 1 << days[at];
            }
        }

        ui.add_space(FIELD_GAP);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Only run if").font(medium(13.0)).color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new("optional").size(12.0).color(p().faint)));
        });
        ui.add_space(6.0);
        let check = line(ui, &mut form.only_if, "test -n \"$(git status --porcelain)\"", f32::INFINITY);
        self.hot.insert("schedule-only-if", check.rect);
        hint(ui, "A shell command, run as you in the project folder for up to a minute. The task starts only if it exits with 0.");

        ui.add_space(FIELD_GAP);
        let preview = match form.cadence(now) {
            Ok(cadence) => next_runs(cadence, now).into_iter().map(stamp).collect::<Vec<_>>().join(",  "),
            Err(why) => why.to_string(),
        };
        field(ui, "Next runs");
        ui.add(Label::new(RichText::new(preview).size(12.5).color(p().muted)).wrap());
        submit
    }
}

fn policy_row(ui: &mut Ui, autonomous: bool) {
    let policy = if autonomous {
        "Follows your normal approval settings, which are set to Run freely: a run will not stop to ask."
    } else {
        "Follows your normal approval settings and never approves anything by itself."
    };
    Frame::new().fill(p().tint).corner_radius(10).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(ico(icon::SHIELD_CHECK).color(p().muted));
            let text = format!("{policy} If Leo Code is closed at the scheduled time, it runs once on next launch.");
            ui.add(Label::new(RichText::new(text).size(12.0).color(p().muted)).wrap());
        });
    });
}

fn confirm(ctx: &egui::Context, id: &str, title: &str, body: &str, verb: &str, ink: Color32) -> Option<bool> {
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

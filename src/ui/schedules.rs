use super::composer::{Choice, shown_choice};
use super::history::status_pill;
use super::*;
use crate::core::schedule::upcoming;
use crate::state::{Cadence, Schedule, WEEK, WEEKDAYS};
use egui::{Button, Label};

const CARD_GAP: f32 = 12.0;
const WIDE: f32 = 680.0;
const FORM_WIDTH: f32 = 520.0;
const SCROLL_GUTTER: i8 = 12;
const HOURS: [u32; 6] = [1, 2, 4, 6, 12, 24];
const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

const TEMPLATES: [(&str, u8, &str, &str); 2] = [
    ("Morning PR check", WEEKDAYS, "9:00", "Check the open pull requests in this repository with `gh pr list`. Summarize which need review and which are failing checks. Do not edit files."),
    ("Weekly dep audit", 1 << 1, "10:00", "Audit this project's dependencies for outdated or vulnerable versions. List each with a suggested upgrade. Do not edit files."),
];

#[derive(Clone, Copy, PartialEq)]
enum Repeat {
    Daily,
    Weekdays,
    Weekly,
    Hourly,
}

pub(super) struct Form {
    id: Option<String>,
    name: String,
    project: String,
    prompt: String,
    repeat: Repeat,
    days: u8,
    time: String,
    hours: u32,
    same_thread: bool,
    target: Option<String>,
    choice: Choice,
    enabled: bool,
    error: Option<&'static str>,
    opened: Instant,
}

#[derive(Default)]
pub(super) struct Page {
    pub form: Option<Form>,
    delete: Option<String>,
    rerun: Option<String>,
    fresh: Option<(String, Instant)>,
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

fn time_of_day(hour: i32, min: i32) -> String {
    format!("{}:{min:02} {}", if hour % 12 == 0 { 12 } else { hour % 12 }, if hour < 12 { "am" } else { "pm" })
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

fn card(st: &State, s: &Schedule) -> Card {
    let thread = s.last_thread_id.as_ref().and_then(|id| st.thread(id));
    let busy = thread.is_some_and(Thread::busy);
    let state = match thread {
        _ if !s.enabled => (icon::PAUSE, "Paused", p().faint),
        Some(t) if t.status == Status::WaitingApproval => (icon::WARNING, "Needs approval", p().agent),
        Some(t) if t.queue.contains(&s.prompt) => (icon::QUEUE, "Queued", p().agent),
        _ if busy => (icon::CIRCLE_NOTCH, "Running", p().agent),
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
    ui.add_space(14.0);
    ui.label(RichText::new(label).size(12.0).color(p().muted));
    ui.add_space(2.0);
}

impl Form {
    fn blank(project: String, choice: Choice) -> Self {
        Form {
            id: None,
            name: String::new(),
            project,
            prompt: String::new(),
            repeat: Repeat::Daily,
            days: 1 << 1,
            time: "9:00".into(),
            hours: 6,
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
        match s.cadence {
            Cadence::Hours(hours) => (form.repeat, form.hours) = (Repeat::Hourly, hours),
            Cadence::At { days, hour, min } => {
                form.time = format!("{hour}:{min:02}");
                form.repeat = match days {
                    WEEK => Repeat::Daily,
                    WEEKDAYS => Repeat::Weekdays,
                    _ => Repeat::Weekly,
                };
                if form.repeat == Repeat::Weekly {
                    form.days = days;
                }
            }
        }
        form
    }

    fn cadence(&self) -> Result<Cadence, &'static str> {
        let days = match self.repeat {
            Repeat::Hourly => return Ok(Cadence::Hours(self.hours)),
            Repeat::Daily => WEEK,
            Repeat::Weekdays => WEEKDAYS,
            Repeat::Weekly => self.days,
        };
        if days == 0 {
            return Err("Pick at least one day.");
        }
        let (hour, min) = parse_time(&self.time).ok_or("Write a time like 9:00, 17:30 or 5:30 pm.")?;
        Ok(Cadence::At { days, hour, min })
    }

    fn finish(&self) -> Result<Schedule, &'static str> {
        if self.name.trim().is_empty() {
            return Err("Give the schedule a name.");
        }
        if self.project.is_empty() {
            return Err("Choose a project.");
        }
        if self.prompt.trim().is_empty() {
            return Err("Write a prompt before saving. Schedules can’t run empty messages.");
        }
        let cadence = self.cadence()?;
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
        if let Some((name, days, time, prompt)) = template.map(|i| TEMPLATES[i]) {
            (form.name, form.days, form.time, form.prompt) = (name.into(), days, time.into(), prompt.into());
            form.repeat = if days == WEEKDAYS { Repeat::Weekdays } else { Repeat::Weekly };
        }
        self.schedules_page_state.form = Some(form);
    }

    pub(super) fn schedules_page(&mut self, ui: &mut Ui) {
        let (cards, any_project) = {
            let st = self.core.lock();
            (st.schedules.iter().map(|s| card(&st, s)).collect::<Vec<_>>(), st.projects.iter().any(|p| !p.archived))
        };
        let toggle = egui::Rect::from_min_size(egui::pos2(sidebar::toggle_x(ui), ui.cursor().top() + 14.0), egui::vec2(24.0, 24.0));
        let header = ui.interact(ui.available_rect_before_wrap().with_max_y(ui.cursor().top() + 52.0), ui.id().with("schedules-drag"), Sense::click_and_drag());
        window_drag(ui, &header);
        Frame::new().inner_margin(Margin::symmetric(24, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if self.sidebar_hidden {
                    ui.add_space((toggle.right() + 10.0 - ui.cursor().left()).max(0.0));
                }
                ui.label(ico(icon::CALENDAR_BLANK).color(p().muted));
                ui.label(RichText::new("Schedules").font(medium(14.0)).color(p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let new = ui.add_enabled(any_project, primary_button("New schedule").min_size(egui::vec2(0.0, 30.0)));
                    self.hot.insert("new-schedule", new.rect);
                    if new.clicked() {
                        self.new_schedule(None);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new("Runs only while Leo Code is open").size(12.0).color(p().faint)).truncate());
                    });
                });
            });
        });
        let line = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), line, Stroke::new(1.0, p().line));
        if self.sidebar_hidden {
            self.sidebar_toggle(&mut ui.new_child(egui::UiBuilder::new().max_rect(toggle)));
        }
        egui::ScrollArea::vertical().id_salt("schedules").auto_shrink(false).show(ui, |ui| {
            column(ui, |ui| {
                ui.add_space(20.0);
                ui.spacing_mut().item_spacing.y = CARD_GAP;
                for found in cards.iter().filter(|c| c.s.missed_at.is_some()) {
                    self.missed_banner(ui, found);
                }
                if cards.is_empty() {
                    self.schedules_empty(ui, any_project);
                }
                for found in &cards {
                    self.schedule_card(ui, found);
                }
                ui.add_space(24.0);
            });
        });
        self.schedule_form(ui.ctx());
        self.schedule_dialogs(ui.ctx());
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
        ui.add_space((ui.ctx().content_rect().height() * 0.12).max(24.0));
        ui.vertical_centered(|ui| {
            let (medallion, _) = ui.allocate_exact_size(egui::Vec2::splat(56.0), Sense::hover());
            ui.painter().add(lift().as_shape(medallion, 16));
            ui.painter().rect_filled(medallion, 16, p().raised);
            ui.painter().rect_stroke(medallion, 16, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
            ui.painter().text(medallion.center(), egui::Align2::CENTER_CENTER, icon::CALENDAR_BLANK, icon_font(22.0), p().muted);
            ui.add_space(8.0);
            ui.label(RichText::new("No scheduled tasks").font(medium(18.0)).color(p().text));
            ui.label(RichText::new("Run recurring prompts while Leo Code is open.").color(p().muted));
            ui.add_space(8.0);
        });
        if !any_project {
            ui.vertical_centered(|ui| {
                if action(ui, icon::FOLDER_SIMPLE, "Open a project first").clicked() {
                    self.open_project();
                }
            });
            return;
        }
        let id = ui.make_persistent_id("templates");
        let known: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_space(((ui.available_width() - known) / 2.0).max(0.0));
            let mut width = 0.0;
            for (index, (name, ..)) in TEMPLATES.iter().enumerate() {
                let button = action(ui, icon::PLUS, name);
                if index == 0 {
                    self.hot.insert("schedule-template", button.rect);
                }
                width += button.rect.width() + if index > 0 { ui.spacing().item_spacing.x } else { 0.0 };
                if button.clicked() {
                    self.new_schedule(Some(index));
                }
            }
            ui.data_mut(|d| d.insert_temp(id, width));
        });
    }

    fn schedule_card(&mut self, ui: &mut Ui, found: &Card) {
        let s = &found.s;
        let entered = match &self.schedules_page_state.fresh {
            Some((id, at)) if *id == s.id => reveal(ui.ctx(), *at, 220),
            _ => 1.0,
        };
        ui.add_space(8.0 * (1.0 - entered));
        let id = ui.make_persistent_id(("schedule", &s.id));
        let hovered = ui.data(|d| d.get_temp::<egui::Rect>(id)).is_some_and(|r| ui.rect_contains_pointer(r));
        let border = if hovered { p().faint } else { p().line };
        let shown = ui.scope(|ui| {
            ui.multiply_opacity(entered);
            Frame::new().fill(p().raised).stroke(Stroke::new(1.0, border)).corner_radius(14).inner_margin(Margin::same(16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut on = s.enabled;
                        self.hot.entry("schedule-switch").or_insert(egui::Rect::from_min_size(ui.cursor().right_top() - egui::vec2(36.0, -2.0), egui::vec2(36.0, 22.0)));
                        if switch(ui, &format!("Run {}", s.name), &mut on) {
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
                            if label == "Running" {
                                color = color.gamma_multiply(breathe(ui.ctx()));
                            }
                            status_pill(ui, glyph, label, color, true);
                        });
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    chip(ui, |ui| { ui.label(ico(icon::CLOCK).size(13.0).color(p().muted)); }, &cadence_label(s.cadence));
                    if let Some(next) = s.next_at.filter(|_| s.enabled) {
                        ui.label(RichText::new(format!("Next: {}", stamp(next))).size(12.0).color(p().muted));
                    }
                    if let Some((when, outcome)) = &found.last {
                        let link = ui.add(Label::new(RichText::new(format!("Last: {when} ({outcome})")).size(12.0).color(p().link)).sense(Sense::click()));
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
                let chips = |app: &mut Self, ui: &mut Ui| {
                    if let Some(project) = &found.project {
                        chip(ui, |ui| { app.project_icon(ui, project, 14.0); }, &project.name);
                    }
                    chip(ui, |ui| { ui.add(provider_logo(s.provider, 13.0)); }, &found.model);
                    chip(ui, |_| {}, if s.target.is_some() { "Same thread" } else { "New thread" });
                };
                if ui.available_width() >= WIDE {
                    ui.horizontal(|ui| {
                        chips(self, ui);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.schedule_actions(ui, found));
                    });
                } else {
                    ui.horizontal_wrapped(|ui| chips(self, ui));
                    let line = egui::vec2(ui.available_width(), 32.0);
                    ui.allocate_ui_with_layout(line, Layout::right_to_left(Align::Center), |ui| self.schedule_actions(ui, found));
                }
            });
        });
        ui.data_mut(|d| d.insert_temp(id, shown.response.rect));
    }

    fn schedule_actions(&mut self, ui: &mut Ui, found: &Card) {
        let s = &found.s;
        let more = icon_button(ui, icon::DOTS_THREE, &format!("More for {}", s.name), false, true);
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
            if ui.button(if s.enabled { "Pause" } else { "Resume" }).clicked() {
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
        let run = ui.add_enabled_ui(s.enabled, |ui| action(ui, icon::PLAY, "Run now")).inner;
        self.hot.entry("schedule-run").or_insert(run.rect);
        if run.on_disabled_hover_text("Turn it on to run it").clicked() {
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

    fn schedule_form(&mut self, ctx: &egui::Context) {
        let Some(mut form) = self.schedules_page_state.form.take() else { return };
        let (projects, threads, autonomous) = {
            let st = self.core.lock();
            let projects: Vec<(String, String)> = st.projects.iter().filter(|p| !p.archived).map(|p| (p.id.clone(), p.name.clone())).collect();
            let mut threads: Vec<&Thread> = eligible(&st, &form.project).collect();
            threads.sort_by_key(|t| std::cmp::Reverse(t.last_active));
            let threads: Vec<(String, String, Choice)> = threads.iter().map(|t| (t.id.clone(), t.title.clone(), shown_choice(t))).collect();
            let autonomous = st.project(&form.project).and_then(|p| p.overrides.autonomous).unwrap_or(st.settings.autonomous);
            (projects, threads, autonomous)
        };
        if form.target.as_ref().is_some_and(|id| threads.iter().all(|(t, ..)| t != id)) {
            form.target = None;
        }
        let screen = ctx.content_rect().size();
        let grown = reveal(ctx, form.opened, 180);
        let (mut save, mut cancel) = (false, false);
        let modal = dialog(ctx, egui::Id::new("schedule-form")).show(ctx, |ui| {
            ui.multiply_opacity(grown);
            ui.set_width((screen.x - 96.0).min(FORM_WIDTH));
            ui.label(RichText::new(if form.id.is_some() { "Edit schedule" } else { "New schedule" }).font(medium(17.0)).color(p().text));
            // The scroll bar runs in the dialog's own margin, so the fields end where the note below them does.
            Frame::new().outer_margin(Margin { right: -SCROLL_GUTTER, ..Default::default() }).show(ui, |ui| egui::ScrollArea::vertical().id_salt("schedule-fields").max_height((screen.y - 300.0).max(160.0)).show(ui, |ui| {
                Frame::new().inner_margin(Margin { right: SCROLL_GUTTER, bottom: 4, ..Default::default() }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    save |= self.schedule_fields(ui, &mut form, &projects, &threads);
                });
            }));
            ui.add_space(12.0);
            policy_row(ui, autonomous);
            if let Some(error) = form.error {
                ui.add_space(10.0);
                notice_card(ui, p().bad, icon::X_CIRCLE, error, |_| {});
            }
            ui.add_space(16.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                let button = ui.add(primary_button("Save").min_size(egui::vec2(72.0, 32.0)));
                self.hot.insert("save-schedule", button.rect);
                save |= button.clicked();
                cancel = ui.add(Button::new("Cancel").min_size(egui::vec2(72.0, 32.0))).clicked();
            });
        });
        if ctx.global_style().animation_time > 0.0 {
            let center = modal.response.rect.center().to_vec2();
            use egui::emath::TSTransform;
            let around = [TSTransform::from_translation(center), TSTransform::from_scaling(0.96 + 0.04 * grown), TSTransform::from_translation(-center)];
            ctx.set_transform_layer(modal.response.layer_id, around.into_iter().fold(TSTransform::IDENTITY, |all, next| all * next));
        }
        if save {
            match form.finish() {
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

    fn schedule_fields(&mut self, ui: &mut Ui, form: &mut Form, projects: &[(String, String)], threads: &[(String, String, Choice)]) -> bool {
        let mut submit = false;
        let mut line = |ui: &mut Ui, text: &mut String, hint: &str, width: f32| {
            let edit = ui.add(text_field(egui::TextEdit::singleline(text)).hint_text(hint).desired_width(width));
            submit |= edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            edit
        };
        field(ui, "Name");
        let name = line(ui, &mut form.name, "Morning PR check", f32::INFINITY);
        self.hot.insert("schedule-name", name.rect);
        field(ui, "Project");
        let chosen = projects.iter().find(|(id, _)| *id == form.project).map_or("Choose a project", |(_, name)| name.as_str());
        egui::ComboBox::from_id_salt("schedule-project").selected_text(chosen).width(240.0).truncate().show_ui(ui, |ui| {
            for (id, name) in projects {
                if ui.selectable_label(*id == form.project, name).clicked() && *id != form.project {
                    (form.project, form.target) = (id.clone(), None);
                }
            }
        });
        field(ui, "Prompt");
        let prompt = ui.add(text_field(egui::TextEdit::multiline(&mut form.prompt)).hint_text("What should the agent do?").desired_rows(5).desired_width(f32::INFINITY));
        self.hot.insert("schedule-prompt", prompt.rect);
        field(ui, "Repeats");
        choice(ui, &mut form.repeat, &[(Repeat::Daily, "Daily"), (Repeat::Weekdays, "Weekdays"), (Repeat::Weekly, "Weekly"), (Repeat::Hourly, "Every few hours")]);
        if form.repeat == Repeat::Weekly {
            field(ui, "Days");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for day in (0..7).map(|i| (i + 1) % 7) {
                    let on = form.days & (1 << day) != 0;
                    let button = Button::new(RichText::new(DAY_NAMES[day]).color(if on { p().page } else { p().muted }))
                        .fill(if on { p().accent } else { p().tint })
                        .corner_radius(CornerRadius::same(8))
                        .min_size(egui::vec2(48.0, 30.0));
                    let button = ui.add(button);
                    button.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, DAY_NAMES[day]));
                    if button.clicked() {
                        form.days ^= 1 << day;
                    }
                }
            });
        }
        if form.repeat == Repeat::Hourly {
            field(ui, "Hours between runs");
            let mut options: Vec<(u32, String)> = HOURS.iter().map(|h| (*h, h.to_string())).collect();
            if !HOURS.contains(&form.hours) {
                options.push((form.hours, form.hours.to_string()));
            }
            let options: Vec<(u32, &str)> = options.iter().map(|(h, l)| (*h, l.as_str())).collect();
            choice(ui, &mut form.hours, &options);
        } else {
            field(ui, "Time, on this Mac’s clock");
            line(ui, &mut form.time, "9:00", 120.0);
        }
        ui.add_space(6.0);
        let preview = match form.cadence() {
            Ok(cadence) => format!("Next runs: {}", next_runs(cadence, crate::core::unix_now()).into_iter().map(stamp).collect::<Vec<_>>().join(",  ")),
            Err(why) => why.to_string(),
        };
        ui.add(Label::new(RichText::new(preview).size(12.0).color(p().faint)).wrap());
        field(ui, "Model and effort");
        ui.horizontal(|ui| self.pick_for(ui, &mut form.choice, false));
        field(ui, "Send to");
        choice(ui, &mut form.same_thread, &[(false, "New thread"), (true, "Same thread")]);
        if form.same_thread {
            ui.add_space(4.0);
            ui.add(Label::new(RichText::new("If that thread has moved to another provider, it keeps its own model.").size(12.0).color(p().faint)).wrap());
            ui.add_space(8.0);
            if threads.is_empty() {
                ui.label(RichText::new("This project has no thread to send to yet.").size(12.0).color(p().warn));
            } else {
                let chosen = threads.iter().find(|(id, ..)| Some(id) == form.target.as_ref()).map_or("Choose a thread", |(_, title, _)| title.as_str());
                egui::ComboBox::from_id_salt("schedule-thread").selected_text(chosen).width(ui.available_width().min(360.0)).truncate().show_ui(ui, |ui| {
                    ui.set_max_width(360.0);
                    for (id, title, shown) in threads {
                        if ui.add(Button::selectable(Some(id) == form.target.as_ref(), title.as_str()).truncate()).clicked() {
                            (form.target, form.choice) = (Some(id.clone()), shown.clone());
                        }
                    }
                });
                ui.add(Label::new(RichText::new("If that thread is busy, the run waits in its queue. If it is deleted, a new thread takes its place.").size(12.0).color(p().faint)).wrap());
            }
        }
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
        for cadence in [Cadence::Hours(3), Cadence::At { days: WEEK, hour: 9, min: 5 }, Cadence::At { days: WEEKDAYS, hour: 0, min: 0 }, Cadence::At { days: 0b100_0001, hour: 23, min: 59 }] {
            let mut form = Form::blank("p".into(), (Provider::Claude, "m".into(), "low".into()));
            (form.name, form.prompt) = ("n".into(), "go".into());
            let mut saved = form.finish().unwrap();
            saved.cadence = cadence;
            let back = Form::edit(&saved).finish().unwrap();
            assert_eq!(back, saved);
            let mut empty = Form::edit(&saved);
            empty.prompt = " \n".into();
            assert!(empty.finish().is_err());
        }
        assert_eq!(cadence_label(Cadence::At { days: 0b100_0011, hour: 13, min: 0 }), "Mon, Sat, Sun · 1:00 pm");
    }
}

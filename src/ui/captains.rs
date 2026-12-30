use super::composer::{Choice, consume_bare, ime_composing_for, mark_menu_open, shown_choice};
use super::sprites::{HANDS, PICKS, Pose, sprite};
use super::*;
use crate::skills;
use crate::state::Captain;

struct Role {
    name: &'static str,
    captain: &'static str,
    sprite: &'static str,
    job: &'static str,
    skills: &'static str,
}

const CHIEF: &str = "Chief";

const ROLES: [Role; 5] = [
    Role { name: CHIEF, captain: "Leo", sprite: "leo", job: "Take what the user asks, give each part to the captain who owns it, or run it in a project yourself. Check the results and report back.", skills: "" },
    Role { name: "Bug fixer", captain: "Pinch", sprite: "pinch", job: "Reproduce each bug first, then fix it with a test that fails without the fix.", skills: "diagnosing-bugs, tdd" },
    Role { name: "Reviewer", captain: "Iris", sprite: "iris", job: "Review open pull requests for real bugs.", skills: "deep-review" },
    Role { name: "Release notes", captain: "Quill", sprite: "quill", job: "Write what changed each week, for the people who use the app.", skills: "humanizer" },
    Role { name: "Helper", captain: "Mochi", sprite: "mochi", job: "", skills: "" },
];

const BLOCK_MIN: f32 = 92.0;
const BLOCK_HEIGHT: f32 = 38.0;
const GAP: f32 = 4.0;
const ART: f32 = 24.0;

fn push_skill(skills: &mut Vec<String>, raw: &str) {
    let name = raw.trim();
    if !name.is_empty() && !skills.iter().any(|s| s == name) {
        skills.push(name.to_owned());
    }
}

fn push_skills(skills: &mut Vec<String>, raw: &str) {
    for part in raw.split(',') {
        push_skill(skills, part);
    }
}

fn skill_suggestions<'a>(list: &'a [skills::Skill], chosen: &[String], q: &str) -> Vec<&'a skills::Skill> {
    if q.is_empty() {
        return Vec::new();
    }
    let mut v: Vec<(u8, &skills::Skill)> = list
        .iter()
        .filter(|s| skills::is_installed(s) && !chosen.iter().any(|c| c == &s.name))
        .filter_map(|s| {
            let r = skills::rank(&s.name, q)?;
            (r <= 1).then_some((r, s))
        })
        .collect();
    v.sort_by_key(|(r, s)| (*r, s.name.len(), s.name.as_str()));
    v.into_iter().take(4).map(|(_, s)| s).collect()
}

pub(super) struct Form {
    editing: Option<String>,
    captain: Captain,
    skills: Vec<String>,
    skill_input: String,
    notes: String,
    proposal: Option<(String, String)>,
    choice: Choice,
    step: u8,
    step_dir: f32,
    step_started: Instant,
}

impl Form {
    fn new(has_chief: bool) -> Self {
        let mut form = Form {
            editing: None,
            captain: Captain { crew_limit: 4, resume: true, ..Default::default() },
            skills: Vec::new(),
            skill_input: String::new(),
            notes: String::new(),
            proposal: None,
            choice: (Provider::Claude, String::new(), String::new()),
            step: 0,
            step_dir: 1.0,
            step_started: Instant::now(),
        };
        form.apply(&ROLES[usize::from(has_chief)]);
        form
    }

    fn go_step(&mut self, next: u8) {
        if next != self.step {
            self.step_dir = if next > self.step { 1.0 } else { -1.0 };
            self.step = next;
            self.step_started = Instant::now();
        }
    }

    fn apply(&mut self, role: &Role) {
        self.captain.role = role.name.into();
        self.captain.chief = role.name == CHIEF;
        self.captain.name = role.captain.into();
        self.captain.sprite = role.sprite.into();
        self.captain.job = role.job.into();
        self.skills.clear();
        push_skills(&mut self.skills, role.skills);
        self.skill_input.clear();
    }

    fn finished(&self) -> Captain {
        let mut skills = self.skills.clone();
        push_skills(&mut skills, &self.skill_input);
        let notes = self.notes.split('\n').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
        Captain { name: self.captain.name.trim().into(), skills, notes, ..self.captain.clone() }
    }
}

fn crew<'a>(captain: &'a str, all: &'a [Thread]) -> impl Iterator<Item = &'a Thread> {
    all.iter().filter(move |t| t.parent.as_deref() == Some(captain) || t.captain.as_ref().is_some_and(|c| c.home.as_deref() == Some(captain)))
}

fn status(captain: &Thread, all: &[Thread]) -> (&'static str, Color32, Pose) {
    let crew = || crew(&captain.id, all);
    if captain.status == Status::WaitingApproval || crew().any(|t| t.status == Status::WaitingApproval) {
        ("Needs you", p().warn, Pose::Still)
    } else if captain.busy() || crew().any(Thread::busy) {
        ("Working", p().agent, Pose::Working)
    } else if captain.status == Status::Failed {
        ("Failed", p().bad, Pose::Still)
    } else {
        ("Idle", p().faint, Pose::Asleep)
    }
}

fn hop(time: f64) -> f32 {
    let beat = time as f32;
    if beat < 0.6 { (beat / 0.3 * std::f32::consts::PI).sin().abs() * 6.0 } else { 0.0 }
}

fn field(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui)) {
    ui.add_space(8.0);
    ui.label(RichText::new(label).font(medium(12.5)).color(p().muted));
    content(ui);
}

impl App {
    fn has_chief(&self) -> bool {
        self.core.lock().threads.iter().any(|t| !t.archived && t.captain.as_ref().is_some_and(|c| c.chief))
    }

    pub(super) fn new_captain_form(&mut self) {
        let form = Form::new(self.has_chief());
        self.show_captain_form(form);
    }

    fn edit_captain(&mut self, thread: &Thread) {
        let Some(captain) = thread.captain.clone() else { return };
        let (skills, notes) = (captain.skills.clone(), captain.notes.join("\n"));
        self.show_captain_form(Form {
            editing: Some(thread.id.clone()),
            captain,
            skills,
            skill_input: String::new(),
            notes,
            proposal: None,
            choice: shown_choice(thread),
            step: 0,
            step_dir: 1.0,
            step_started: Instant::now(),
        });
    }

    fn show_captain_form(&mut self, mut form: Form) {
        if form.editing.is_none() {
            form.choice = (self.provider, self.model.clone(), self.effort.clone());
        }
        self.clear_remote();
        self.show_agents = false;
        self.show_settings = false;
        self.compare = None;
        self.opening = None;
        self.thread = None;
        self.composing = false;
        self.captain_form = Some(form);
    }

    fn skills_field(&mut self, ui: &mut Ui, form: &mut Form) {
        let ctx = ui.ctx().clone();
        let (list, loaded) = skills::known_status("", form.choice.0, move || ctx.request_repaint());
        let installed: HashSet<&str> = list.iter().filter(|s| skills::is_installed(s)).map(|s| s.name.as_str()).collect();
        let input_id = ui.make_persistent_id("captain-skill-input");
        let dismissed_id = ui.make_persistent_id("captain-skill-dismissed");
        let sel_id = ui.make_persistent_id("captain-skill-sel");
        let composing = ime_composing_for(ui, input_id);
        let focused = ui.memory(|m| m.has_focus(input_id));
        let had_text_escape = self.escape_text_edit == Some(input_id);
        let q = form.skill_input.trim().to_lowercase();
        let dismissed = ui.data(|d| d.get_temp::<String>(dismissed_id));
        let rows = if loaded && !q.is_empty() && dismissed.as_deref() != Some(q.as_str()) {
            skill_suggestions(&list, &form.skills, &q)
        } else {
            Vec::new()
        };
        let mut sel = ui.data(|d| d.get_temp::<(String, usize)>(sel_id)).filter(|s| s.0 == q).map_or(0, |s| s.1);
        if !rows.is_empty() {
            sel = sel.min(rows.len() - 1);
            if focused || had_text_escape {
                mark_menu_open(ui.ctx());
            }
            if (focused || had_text_escape) && !composing {
                let (up, down, pick, esc) = ui.input_mut(|i| {
                    (
                        consume_bare(i, Key::ArrowUp),
                        consume_bare(i, Key::ArrowDown),
                        consume_bare(i, Key::Enter) | consume_bare(i, Key::Tab),
                        consume_bare(i, Key::Escape),
                    )
                });
                let next_sel = if down { (sel + 1).min(rows.len() - 1) } else if up { sel.saturating_sub(1) } else { sel };
                if next_sel != sel {
                    sel = next_sel;
                    ui.data_mut(|d| d.insert_temp(sel_id, (q.clone(), sel)));
                }
                if esc {
                    ui.data_mut(|d| d.insert_temp(dismissed_id, q.clone()));
                    ui.memory_mut(|m| m.request_focus(input_id));
                } else if pick {
                    push_skill(&mut form.skills, &rows[sel].name);
                    form.skill_input.clear();
                    ui.data_mut(|d| {
                        d.remove_temp::<String>(dismissed_id);
                        d.remove_temp::<(String, usize)>(sel_id);
                    });
                    ui.memory_mut(|m| m.request_focus(input_id));
                }
            }
        } else if focused && !composing {
            if !form.skill_input.trim().is_empty() && ui.input_mut(|i| consume_bare(i, Key::Enter)) {
                let raw = std::mem::take(&mut form.skill_input);
                push_skills(&mut form.skills, &raw);
                ui.data_mut(|d| d.remove_temp::<String>(dismissed_id));
                ui.memory_mut(|m| m.request_focus(input_id));
            } else if form.skill_input.is_empty()
                && !form.skills.is_empty()
                && ui.input_mut(|i| consume_bare(i, Key::Backspace))
            {
                form.skills.pop();
            }
        }
        let pasted_comma = focused && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(s) if s.contains(','))));
        let stroke = if focused { Stroke::new(1.0, p().muted.gamma_multiply(0.6)) } else { Stroke::NONE };
        let mut remove_idx = None;
        let mut edit_rect = egui::Rect::NOTHING;
        let mut edit_changed = false;
        let box_frame = Frame::new()
            .fill(p().tint)
            .stroke(stroke)
            .corner_radius(12)
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                    for (i, name) in form.skills.iter().enumerate() {
                        let unknown = loaded && !installed.contains(name.as_str());
                        let chip_stroke = if unknown { Stroke::new(1.0, p().warn.gamma_multiply(0.5)) } else { Stroke::new(1.0, p().line) };
                        let chip_color = if unknown { p().warn } else { p().text };
                        Frame::new()
                            .fill(p().raised)
                            .stroke(chip_stroke)
                            .corner_radius(9)
                            .inner_margin(Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(RichText::new(name).size(13.0).color(chip_color));
                                    if close_button(ui, &format!("Remove {name}"), true, 22.0).clicked() {
                                        remove_idx = Some(i);
                                    }
                                });
                            });
                    }
                    let remaining = (ui.max_rect().right() - ui.cursor().left() - 4.0).max(0.0);
                    let edit_width = if remaining >= 140.0 { remaining } else { (ui.max_rect().width() - 4.0).max(140.0) };
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut form.skill_input)
                            .id(input_id)
                            .frame(egui::Frame::NONE)
                            .margin(Margin::symmetric(4, 6))
                            .hint_text(RichText::new("Add a skill").color(p().faint))
                            .desired_width(edit_width),
                    );
                    edit_rect = edit.rect;
                    edit_changed = edit.changed();
                });
            });
        self.hot.insert("captain-skill-input", edit_rect);
        self.hot.insert("captain-skills-box", box_frame.response.rect);
        if edit_changed {
            ui.data_mut(|d| {
                d.remove_temp::<String>(dismissed_id);
                d.remove_temp::<(String, usize)>(sel_id);
            });
        }
        if form.skill_input.contains(',') {
            if pasted_comma {
                let raw = std::mem::take(&mut form.skill_input);
                push_skills(&mut form.skills, &raw);
            } else {
                let mut parts = form.skill_input.split(',');
                if let Some(last) = parts.next_back() {
                    let last = last.trim_start().to_owned();
                    for part in parts {
                        push_skill(&mut form.skills, part);
                    }
                    form.skill_input = last;
                }
            }
            ui.data_mut(|d| {
                d.remove_temp::<String>(dismissed_id);
                d.remove_temp::<(String, usize)>(sel_id);
            });
        }
        if let Some(i) = remove_idx {
            form.skills.remove(i);
            ui.memory_mut(|m| m.request_focus(input_id));
        }
        let bad = loaded.then(|| form.skills.iter().find(|n| !installed.contains(n.as_str())).cloned()).flatten();
        if let Some(bad) = bad {
            let memo = ui.make_persistent_id("captain-skill-fix-memo");
            let key = (bad.clone(), form.choice.0.name().to_owned(), Arc::as_ptr(&list) as usize);
            let fix = match ui.data(|d| d.get_temp::<((String, String, usize), Option<String>)>(memo)).filter(|m| m.0 == key) {
                Some(m) => m.1,
                None => {
                    let found = skills::closest(&list, &bad, true).filter(|fix| skills::distance(&bad, fix) <= 1).map(str::to_owned);
                    ui.data_mut(|d| d.insert_temp(memo, (key, found.clone())));
                    found
                }
            };
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 6.0);
                ui.spacing_mut().button_padding = egui::vec2(11.0, 5.0);
                ui.label(RichText::new(format!("\"{bad}\" is not one of your global skills.")).size(13.0).color(p().warn));
                if let Some(fix) = fix {
                    let btn = egui::Button::new(RichText::new(format!("Use {fix}")).size(13.0).color(p().text))
                        .fill(p().tint)
                        .corner_radius(8)
                        .min_size(egui::vec2(0.0, 28.0));
                    let resp = ui.add(btn);
                    self.hot.insert("captain-skill-fix", resp.rect);
                    if resp.clicked() {
                        if let Some(idx) = form.skills.iter().position(|n| n == &bad) {
                            if form.skills.iter().any(|n| n == &fix) {
                                form.skills.remove(idx);
                            } else {
                                form.skills[idx] = fix;
                            }
                        }
                        ui.memory_mut(|m| m.request_focus(input_id));
                    }
                }
            });
        }
        let q_now = form.skill_input.trim().to_lowercase();
        let dismissed_now = ui.data(|d| d.get_temp::<String>(dismissed_id));
        let shown = if loaded && focused && !q_now.is_empty() && dismissed_now.as_deref() != Some(q_now.as_str()) {
            skill_suggestions(&list, &form.skills, &q_now)
        } else {
            Vec::new()
        };
        if !shown.is_empty() {
            let keep_tab = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(input_id, keep_tab));
            ui.add_space(6.0);
            let sel_now = ui.data(|d| d.get_temp::<(String, usize)>(sel_id)).filter(|s| s.0 == q_now).map_or(0, |s| s.1).min(shown.len() - 1);
            let mut picked = None;
            Frame::new()
                .fill(p().raised)
                .stroke(Stroke::new(1.0, p().line))
                .shadow(pop())
                .corner_radius(10)
                .inner_margin(4)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, s) in shown.iter().enumerate() {
                        let resp = row_of(ui, 34.0, &s.name, i == sel_now, 0.0, |ui| {
                            ui.add(egui::Label::new(RichText::new(&s.name).color(p().text)).truncate());
                            ui.add(egui::Label::new(RichText::new(&s.description).size(12.0).color(p().muted)).truncate());
                        });
                        if i == 0 {
                            self.hot.insert("captain-skill-option", resp.rect);
                        }
                        if resp.clicked() || resp.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
                            picked = Some(s.name.clone());
                        }
                    }
                });
            if let Some(name) = picked {
                push_skill(&mut form.skills, &name);
                form.skill_input.clear();
                ui.data_mut(|d| {
                    d.remove_temp::<String>(dismissed_id);
                    d.remove_temp::<(String, usize)>(sel_id);
                });
                ui.memory_mut(|m| m.request_focus(input_id));
            }
        }
    }

    fn step_timeline(ui: &mut Ui, step: u8, name_ok: bool) -> Option<u8> {
        let mut jump = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let draw_node = |ui: &mut Ui, idx: u8, label: &str, enabled: bool| -> egui::Response {
                let active = step == idx;
                let done = step > idx;
                let circle_fill = if done { p().good } else if active { p().link } else { p().tint };
                let circle_stroke = if done || active { Stroke::NONE } else { Stroke::new(1.0, p().line) };
                let text_color = if active { p().text } else if done { p().muted } else { p().faint };
                let resp = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (cr, _) = ui.allocate_exact_size(egui::Vec2::splat(24.0), Sense::hover());
                    ui.painter().circle(cr.center(), 12.0, circle_fill, circle_stroke);
                    if done {
                        let g = ui.painter().layout_no_wrap(icon::CHECK.into(), icon_font(12.5), p().page);
                        ui.painter().galley(egui::pos2(cr.center().x - g.size().x / 2.0, cr.center().y - g.mesh_bounds.center().y), g, p().page);
                    } else {
                        let num = (idx + 1).to_string();
                        let ink = if active { p().page } else { p().muted };
                        let g = ui.painter().layout_no_wrap(num, medium(12.0), ink);
                        ui.painter().galley(egui::pos2(cr.center().x - g.size().x / 2.0, cr.center().y - g.mesh_bounds.center().y), g, ink);
                    }
                    ui.label(RichText::new(label).font(medium(13.0)).color(text_color));
                }).response;
                if enabled {
                    ui.interact(resp.rect, ui.id().with(("captain-step", idx)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand)
                } else {
                    resp
                }
            };
            if draw_node(ui, 0, "Who", true).clicked() {
                jump = Some(0);
            }
            let conn_w = (ui.available_width() * 0.25).clamp(28.0, 96.0);
            let (conn, _) = ui.allocate_exact_size(egui::vec2(conn_w, 24.0), Sense::hover());
            let conn_color = if step > 0 { p().good } else { p().line };
            ui.painter().hline(conn.x_range(), conn.center().y, Stroke::new(2.0, conn_color));
            if draw_node(ui, 1, "What to do", name_ok).clicked() {
                jump = Some(1);
            }
        });
        jump
    }

    pub(super) fn captain_page(&mut self, ui: &mut Ui) {
        let Some(mut form) = self.captain_form.take() else { return };
        let (mut save, mut cancel) = (false, false);
        let has_chief = self.has_chief();
        let cannot_lead = form.choice.0 == Provider::Agy;
        let editing = form.editing.is_some();
        let busy = form.editing.as_ref().is_some_and(|id| self.core.lock().thread(id).is_some_and(Thread::busy));
        if editing {
            egui::ScrollArea::vertical().id_salt("captain-form").auto_shrink(false).show(ui, |ui| {
                column(ui, |ui| {
                    ui.add_space(48.0);
                    ui.horizontal(|ui| {
                        sprite(ui, &form.captain.sprite, 48.0, Pose::Still);
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Captain settings").font(medium(18.0)).color(p().text));
                            let about = if form.captain.chief {
                                "Your lead agent can delegate to captains or work directly in a project."
                            } else {
                                "Each task runs in its own copy of a project."
                            };
                            ui.label(RichText::new(about).color(p().muted));
                        });
                    });
                    let width = ui.available_width();
                    ui.horizontal_wrapped(|ui| {
                        let name_width = if width >= 480.0 { width * 0.4 } else { width };
                        ui.vertical(|ui| {
                            ui.set_width(name_width);
                            field(ui, "Name", |ui| {
                                let name = ui.add(text_field(egui::TextEdit::singleline(&mut form.captain.name)).desired_width(f32::INFINITY));
                                self.hot.insert("captain-name", name.rect);
                            });
                        });
                        let model_width = if width >= 480.0 { ui.available_width() } else { width };
                        ui.allocate_ui_with_layout(egui::vec2(model_width, 0.0), Layout::top_down(Align::Min), |ui| {
                            field(ui, "Model for captain and jobs", |ui| {
                                ui.add_enabled_ui(!busy, |ui| self.pick_for(ui, &mut form.choice, true)).response.on_disabled_hover_text("Change the model after this turn");
                            });
                        });
                    });
                    field(ui, "Character", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for name in PICKS {
                                let chosen = form.captain.sprite == name;
                                let (rect, cell) = ui.allocate_exact_size(egui::Vec2::splat(40.0), Sense::click());
                                ui.painter().rect_filled(rect, 8, row_fill(ui, &cell, chosen));
                                if cell.has_focus() {
                                    ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                                }
                                sprites::paint(ui, rect.shrink(4.0), name, Pose::Still);
                                cell.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, name));
                                if cell.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    form.captain.sprite = name.into();
                                }
                            }
                        });
                    });
                    field(ui, "Job", |ui| {
                        ui.add(text_field(egui::TextEdit::multiline(&mut form.captain.job)).desired_rows(2).desired_width(f32::INFINITY).hint_text("What this captain is for"));
                    });
                    field(ui, "Skills", |ui| {
                        self.skills_field(ui, &mut form);
                    });
                    field(ui, "Standing notes, one per line", |ui| {
                        ui.add(text_field(egui::TextEdit::multiline(&mut form.notes)).desired_rows(3).desired_width(f32::INFINITY).hint_text("Run only the tests for the files you changed."));
                    });
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Crew limit per task").color(p().text));
                        choice(ui, &mut form.captain.crew_limit, &[(0, "No crew"), (2, "2"), (4, "4"), (6, "6")]);
                    });
                    field(ui, "Without asking you", |ui| {
                        for (label, on) in [
                            ("Push and open or merge pull requests", &mut form.captain.push),
                            ("Switch provider at a usage limit", &mut form.captain.switch),
                            ("Resume by itself when a limit resets", &mut form.captain.resume),
                        ] {
                            switch_row(ui, label, "", on);
                        }
                    });
                    ui.add_space(8.0);
                    ui.label(RichText::new("Changes to the job, skills and notes apply from its next new session.").size(12.0).color(p().faint));
                    ui.add_space(16.0);
                    if cannot_lead {
                        ui.label(RichText::new("A captain needs a Claude or Codex model.").color(p().warn));
                    }
                    ui.horizontal_wrapped(|ui| {
                        let missing = form.captain.name.trim().is_empty().then_some("Give the captain a name");
                        let ready = !cannot_lead && missing.is_none();
                        let create = ui.add_enabled(ready, primary_button("Save"));
                        self.hot.insert("create-captain", create.rect);
                        save = create.clicked();
                        cancel = ui.button("Cancel").clicked();
                        if let Some(missing) = missing {
                            ui.label(RichText::new(missing).size(12.0).color(p().warn));
                        }
                    });
                    ui.add_space(24.0);
                });
            });
        } else {
            let name_ok = !form.captain.name.trim().is_empty();
            let anim = if ui.style().animation_time == 0.0 { 1.0 } else { reveal(ui.ctx(), form.step_started, 180) };
            let slide = if ui.style().animation_time == 0.0 { 0.0 } else { (1.0 - anim) * 14.0 * form.step_dir };
            egui::ScrollArea::vertical().id_salt(("captain-wizard", form.step)).auto_shrink(false).show(ui, |ui| {
                column(ui, |ui| {
                    ui.add_space(48.0);
                    let card_max = ui.available_width().min(520.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(card_max);
                        ui.spacing_mut().item_spacing.y = 14.0;
                        ui.label(RichText::new("New captain").font(medium(18.0)).color(p().text));
                        if let Some(next) = Self::step_timeline(ui, form.step, name_ok) {
                            form.go_step(next);
                        }
                        ui.scope(|ui| {
                            ui.set_opacity(anim);
                            let shift = (slide.abs() * 0.5).round() as i8;
                            let outer = Margin { top: shift, ..Margin::ZERO };
                            Frame::new()
                                .fill(p().raised)
                                .stroke(Stroke::new(1.0, p().line))
                                .corner_radius(14)
                                .outer_margin(outer)
                                .inner_margin(Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 12.0;
                                    if form.step == 0 {
                                        ui.vertical_centered(|ui| {
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                                for name in PICKS {
                                                    let chosen = form.captain.sprite == name;
                                                    let (rect, cell) = ui.allocate_exact_size(egui::Vec2::splat(40.0), Sense::click());
                                                    if chosen {
                                                        ui.painter().rect_filled(rect, 9, p().link.gamma_multiply(0.14));
                                                        ui.painter().rect_stroke(rect, 9, Stroke::new(2.0, p().link), egui::StrokeKind::Inside);
                                                    } else if cell.hovered() {
                                                        ui.painter().rect_filled(rect, 9, p().wash);
                                                    }
                                                    if cell.has_focus() {
                                                        ui.painter().rect_stroke(rect, 9, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                                                    }
                                                    sprites::paint(ui, rect.shrink(5.0), name, Pose::Still);
                                                    cell.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, name));
                                                    if cell.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                                        form.captain.sprite = name.into();
                                                    }
                                                }
                                            });
                                        });
                                        let name = ui.add(
                                            text_field(egui::TextEdit::singleline(&mut form.captain.name))
                                                .hint_text("Captain name")
                                                .desired_width(f32::INFINITY),
                                        );
                                        self.hot.insert("captain-name", name.rect);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                            for role in ROLES.iter().filter(|role| role.name != CHIEF || !has_chief) {
                                                let selected = form.captain.role == role.name;
                                                let (fill, ink) = if selected { (p().link.gamma_multiply(0.18), p().link) } else { (p().tint, p().muted) };
                                                let chip = egui::Button::new(RichText::new(role.name).size(12.5).color(ink))
                                                    .fill(fill)
                                                    .corner_radius(CornerRadius::same(7))
                                                    .min_size(egui::vec2(0.0, 28.0));
                                                if ui.add(chip).clicked() {
                                                    form.apply(role);
                                                }
                                            }
                                        });
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            let cancel_btn = ui.add(egui::Button::new(RichText::new("Cancel").color(p().muted)).frame_when_inactive(false).min_size(egui::vec2(0.0, 32.0)));
                                            cancel = cancel_btn.clicked();
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                let next_btn = ui.add_enabled(name_ok, primary_button("Next").min_size(egui::vec2(72.0, 32.0)));
                                                self.hot.insert("captain-next", next_btn.rect);
                                                if next_btn.clicked() {
                                                    form.go_step(1);
                                                }
                                                if !name_ok {
                                                    ui.label(RichText::new("Give the captain a name").size(12.0).color(p().warn));
                                                }
                                            });
                                        });
                                    } else {
                                        ui.add(
                                            text_field(egui::TextEdit::multiline(&mut form.captain.job))
                                                .desired_rows(3)
                                                .desired_width(f32::INFINITY)
                                                .hint_text("What this captain should do"),
                                        );
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(RichText::new("Model").color(p().muted));
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                self.pick_for(ui, &mut form.choice, true);
                                            });
                                        });
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(RichText::new("Workers at once").color(p().muted));
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                choice(ui, &mut form.captain.crew_limit, &[(0, "None"), (2, "2"), (4, "4"), (6, "6")]);
                                            });
                                        });
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 4.0;
                                            ui.label(RichText::new("Skills").font(medium(12.5)).color(p().muted));
                                            self.skills_field(ui, &mut form);
                                        });
                                        let more_id = ui.id().with("captain-more-options");
                                        let more_open = ui.ctx().data(|d| d.get_temp::<bool>(more_id)).unwrap_or(false);
                                        let more_t = disclosure_openness(ui.ctx(), more_id, more_open);
                                        let more_resp = row_of(ui, 28.0, "Notes and permissions", false, 0.0, |ui| {
                                            let (caret_rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                                            disclosure_caret(ui, caret_rect, more_t, p().faint, 12.0);
                                            ui.label(RichText::new("Notes and permissions").size(12.5).color(p().muted));
                                        });
                                        let next_more = if more_resp.clicked() { !more_open } else { more_open };
                                        if next_more != more_open {
                                            ui.ctx().data_mut(|d| d.insert_temp(more_id, next_more));
                                        }
                                        disclosure_body(ui, more_id, next_more, |ui| {
                                            ui.spacing_mut().item_spacing.y = 8.0;
                                            ui.label(RichText::new("Standing notes, one per line").font(medium(12.5)).color(p().muted));
                                            ui.add(
                                                text_field(egui::TextEdit::multiline(&mut form.notes))
                                                    .desired_rows(3)
                                                    .desired_width(f32::INFINITY)
                                                    .hint_text("Run only the tests for the files you changed."),
                                            );
                                            ui.label(RichText::new("Without asking you").font(medium(12.5)).color(p().muted));
                                            for (label, on) in [
                                                ("Push and open or merge pull requests", &mut form.captain.push),
                                                ("Switch provider at a usage limit", &mut form.captain.switch),
                                                ("Resume by itself when a limit resets", &mut form.captain.resume),
                                            ] {
                                                switch_row(ui, label, "", on);
                                            }
                                            });
                                        if cannot_lead {
                                            ui.label(RichText::new("A captain needs a Claude or Codex model.").size(12.5).color(p().warn));
                                        }
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            let back = ui.add(
                                                egui::Button::new((ico(icon::CARET_LEFT).size(13.0).color(p().muted), RichText::new("Back").color(p().muted)))
                                                    .frame_when_inactive(false)
                                                    .min_size(egui::vec2(0.0, 32.0)),
                                            );
                                            self.hot.insert("captain-back", back.rect);
                                            if back.clicked() {
                                                form.go_step(0);
                                            }
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                let trimmed = form.captain.name.trim();
                                                let label = if trimmed.is_empty() { "Create captain".into() } else { format!("Create {trimmed}") };
                                                let ready = !cannot_lead && name_ok;
                                                let create = ui.add_enabled(ready, primary_button(&label).min_size(egui::vec2(0.0, 32.0)));
                                                self.hot.insert("create-captain", create.rect);
                                                save = create.clicked();
                                            });
                                        });
                                    }
                                });
                        });
                    });
                    ui.add_space(24.0);
                });
            });
        }
        if save {
            let captain = form.finished();
            let (project, id) = match form.editing {
                Some(id) => {
                    self.core.set_captain(&id, captain);
                    let thread = self.core.lock().thread(&id).map(Thread::list_entry);
                    if let Some(thread) = &thread {
                        self.apply_choice(thread, &form.choice);
                    }
                    let project = thread.map(|t| t.project).unwrap_or_default();
                    (project, id)
                }
                None => {
                    let (provider, model, effort) = form.choice;
                    let effort = (!effort.is_empty()).then_some(effort);
                    if let Some((project, name)) = &form.proposal {
                        self.core.update(|st| st.proposals.retain(|(p, c)| !(p == project && c.name == *name)));
                    }
                    (String::new(), self.core.new_captain("", provider, &model, effort, captain))
                }
            };
            self.open_thread(project, id);
        } else if !cancel {
            self.captain_form = Some(form);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn block(&mut self, ui: &mut Ui, width: f32, name: &str, art: &str, word: &str, color: Color32, pose: Pose, selected: bool) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, BLOCK_HEIGHT), Sense::click());
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, name));
        ui.painter().rect_filled(rect, 10, row_fill(ui, &response, selected));
        if response.has_focus() {
            ui.painter().rect_stroke(rect, 10, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        self.hot.insert("captain-block", response.rect);
        let hovered = response.hovered() || response.has_focus();
        let moving = ui.style().animation_time > 0.0;
        let amount = if moving { ui.ctx().animate_bool_with_time(response.id.with("hop"), hovered, 0.15) } else { 0.0 };
        let start = response.id.with("since");
        let mut jump = 0.0;
        if amount > 0.0 {
            let now = ui.input(|i| i.time);
            let elapsed = now - ui.data_mut(|d| *d.get_temp_mut_or_insert_with(start, || now));
            if elapsed < 0.6 {
                ui.ctx().request_repaint();
                jump = hop(elapsed) * amount;
            }
        } else {
            ui.data_mut(|d| d.remove::<f64>(start));
        }
        let pose = if hovered && pose == Pose::Asleep { Pose::Still } else { pose };
        let at = egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0, rect.center().y - jump), egui::Vec2::splat(ART));
        sprite(&mut ui.new_child(egui::UiBuilder::new().max_rect(at)), art, ART, pose);
        let area = rect.with_min_x(rect.left() + 38.0).with_min_y(rect.top() + 4.0).with_max_x(rect.right() - 12.0);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Min)));
        inner.spacing_mut().item_spacing.y = 0.0;
        inner.style_mut().interaction.selectable_labels = false;
        inner.add(egui::Label::new(RichText::new(name).font(medium(12.0)).color(p().text)).truncate());
        inner.add(egui::Label::new(RichText::new(word).size(11.0).color(color)).truncate());
        response.on_hover_text(name)
    }

    fn captain_block(&mut self, ui: &mut Ui, width: f32, thread: &Thread, all: &[Thread]) {
        let Some(captain) = &thread.captain else { return };
        let (word, color, pose) = status(thread, all);
        let selected = self.thread.as_deref() == Some(thread.id.as_str()) && !self.show_agents;
        let response = self.block(ui, width, &captain.name, &captain.sprite, word, color, pose, selected);
        if thread.muted {
            let at = response.rect.left_top() + egui::vec2(6.0, 6.0);
            ui.painter().text(at, egui::Align2::CENTER_CENTER, icon::BELL_SLASH, crate::theme::icon_font(10.0), p().faint);
        }
        for (i, _) in crew(&thread.id, all).filter(|t| t.busy()).enumerate().take(3) {
            let min = egui::pos2(response.rect.right() - 13.0, response.rect.top() + 3.0 + i as f32 * 11.0);
            let at = egui::Rect::from_min_size(min, egui::Vec2::splat(10.0));
            sprite(&mut ui.new_child(egui::UiBuilder::new().max_rect(at)), HANDS[i % HANDS.len()], 10.0, Pose::Working);
        }
        if response.clicked() {
            self.open_thread(thread.project.clone(), thread.id.clone());
        }
        response.context_menu(|ui| {
            menu_rows(ui);
            ui.set_width(204.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            if menu_item(ui, icon::GEAR_SIX, "Captain settings", "", p().text).clicked() {
                self.edit_captain(thread);
                ui.close();
            }
            let (bell_icon, mute_label) = if thread.muted { (icon::BELL, "Unmute notifications") } else { (icon::BELL_SLASH, "Mute notifications") };
            if menu_item(ui, bell_icon, mute_label, "", p().text).clicked() {
                self.core.set_thread(&thread.id, |t| t.muted = !t.muted);
                ui.close();
            }
            ui.separator();
            if menu_item(ui, icon::TRASH, "Delete captain", "", p().danger).clicked() {
                ui.data_mut(|data| data.insert_temp(egui::Id::new(sidebar::DELETE), thread.id.clone()));
                ui.close();
            }
        });
    }

    fn proposal_block(&mut self, ui: &mut Ui, width: f32, project: &str, captain: &Captain) {
        let response = self.block(ui, width, &captain.name, &captain.sprite, "suggested", p().link, Pose::Still, false);
        if response.clicked() {
            let (skills, notes) = (captain.skills.clone(), String::new());
            let proposal = Some((project.to_string(), captain.name.clone()));
            self.show_captain_form(Form {
            editing: None,
            captain: captain.clone(),
            skills,
            skill_input: String::new(),
            notes,
            proposal,
            choice: (Provider::Claude, String::new(), String::new()),
            step: 0,
            step_dir: 1.0,
            step_started: Instant::now(),
        });
        }
        response.context_menu(|ui| {
            menu_rows(ui);
            ui.set_width(204.0);
            if menu_item(ui, icon::X, "Dismiss", "", p().text).clicked() {
                self.core.update(|st| st.proposals.retain(|(p, c)| !(p == project && c.name == captain.name)));
                ui.close();
            }
        });
    }

    pub(super) fn captain_rows(&mut self, ui: &mut Ui, captains: &[&Thread], all: &[Thread]) {
        let proposals = self.core.lock().proposals.clone();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new("Captains").size(12.0).color(p().faint));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let response = toggle_button(ui, icon::PLUS, "New captain", "", false);
                self.hot.insert("new-captain", response.rect);
                if response.clicked() {
                    self.new_captain_form();
                }
            });
        });
        let columns = (((ui.available_width() + GAP) / (BLOCK_MIN + GAP)) as usize).max(1);
        let width = (ui.available_width() - GAP * (columns - 1) as f32) / columns as f32;
        let mut ordered = captains.to_vec();
        ordered.sort_by_key(|t| !t.captain.as_ref().is_some_and(|c| c.chief));
        let used: Vec<&str> = captains.iter().filter_map(|t| t.captain.as_ref()).map(|c| c.sprite.as_str()).collect();
        let mut free = PICKS.iter().skip(1).filter(|art| !used.contains(*art)).cycle();
        let mut blocks: Vec<Result<&Thread, Box<(String, Captain)>>> = ordered.into_iter().map(Ok).collect();
        blocks.extend(proposals.into_iter().map(|(project, captain)| {
            let sprite = free.next().copied().unwrap_or(PICKS[1]).to_string();
            Err(Box::new((project, Captain { sprite, ..captain })))
        }));
        for line in blocks.chunks(columns) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for block in line {
                    match block {
                        Ok(thread) => self.captain_block(ui, width, thread, all),
                        Err(suggested) => self.proposal_block(ui, width, &suggested.0, &suggested.1),
                    }
                }
            });
            ui.add_space(GAP);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hovered_captain_hops_twice_then_rests_without_leaving_its_block() {
        let heights: Vec<f32> = (0..120).map(|i| hop(f64::from(i) * 0.01)).collect();
        assert!(heights.iter().all(|h| (0.0..=6.0).contains(h)), "{heights:?}");
        assert!(heights[15] > 5.9 && heights[45] > 5.9 && heights[30] < 0.1, "{heights:?}");
        assert!(heights[60..].iter().all(|h| *h == 0.0), "{heights:?}");
    }

    #[test]
    fn form_keeps_uncommitted_and_comma_separated_skills_on_save() {
        let mut form = Form::new(false);
        form.skills = vec!["tdd".into()];
        form.skill_input = "deep-review, humanizer, tdd".into();
        let saved = form.finished();
        assert_eq!(saved.skills, vec!["tdd", "deep-review", "humanizer"]);
    }

    #[test]
    fn skill_suggestions_exclude_chosen_and_non_installed_entries() {
        let list = vec![
            skills::Skill { name: "compact".into(), description: "".into(), source: "built-in" },
            skills::Skill { name: "leo:review".into(), description: "".into(), source: "leo" },
            skills::Skill { name: "deep-review".into(), description: "".into(), source: "user" },
            skills::Skill { name: "deep-research".into(), description: "".into(), source: "user" },
        ];
        let chosen = vec!["deep-review".to_owned()];
        let names: Vec<&str> = skill_suggestions(&list, &chosen, "deep").into_iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["deep-research"]);
        assert!(skill_suggestions(&list, &[], "comp").is_empty());
        assert!(skill_suggestions(&list, &[], "leo:").is_empty());
        assert!(skill_suggestions(&list, &[], "").is_empty());
    }

    fn skill_form(run: impl FnOnce(&mut App, &mut dyn FnMut(&mut App, Vec<egui::Event>))) {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        skills::seed("", Provider::Claude, &["zzprobe-alpha", "zzprobe-betas"]);
        app.new_captain_form();
        app.captain_form.as_mut().unwrap().skills.clear();
        app.captain_form.as_mut().unwrap().step = 1;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut frame = move |app: &mut App, events: Vec<egui::Event>| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 2000.0));
            let mut input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            eframe::App::raw_input_hook(app, &ctx, &mut input);
            let _ = ctx.run_ui(input, |ui| {
                app.shortcuts(ui);
                app.captain_page(ui);
            });
        };
        frame(&mut app, vec![]);
        let pos = app.hot["captain-skill-input"].center();
        for pressed in [true, false] {
            let click = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            frame(&mut app, vec![egui::Event::PointerMoved(pos), click]);
        }
        frame(&mut app, vec![]);
        run(&mut app, &mut frame);
    }

    fn press(key: Key) -> Vec<egui::Event> {
        vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]
    }

    fn text(text: &str) -> Vec<egui::Event> {
        vec![egui::Event::Text(text.into())]
    }

    fn chosen(app: &App) -> (Vec<String>, String) {
        let form = app.captain_form.as_ref().unwrap();
        (form.skills.clone(), form.skill_input.clone())
    }

    #[test]
    fn tab_accepts_a_captain_skill_and_keeps_the_box_focused() {
        skill_form(|app, frame| {
            frame(app, text("zzpr"));
            frame(app, press(Key::Tab));
            frame(app, text("zzpr"));
            frame(app, press(Key::ArrowDown));
            frame(app, press(Key::Enter));
            assert_eq!(chosen(app), (vec!["zzprobe-alpha".into(), "zzprobe-betas".into()], String::new()));
        });
    }

    #[test]
    fn escape_hides_captain_suggestions_and_enter_adds_what_was_typed() {
        skill_form(|app, frame| {
            frame(app, text("zzpr"));
            frame(app, press(Key::Escape));
            frame(app, press(Key::Enter));
            assert_eq!(chosen(app), (vec!["zzpr".into()], String::new()));
        });
    }

    #[test]
    fn an_input_method_keeps_enter_in_the_captain_skill_box() {
        skill_form(|app, frame| {
            frame(app, vec![egui::Event::Ime(egui::ImeEvent::Preedit { text: "zzpr".into(), active_range_chars: None })]);
            frame(app, press(Key::Enter));
            assert!(chosen(app).0.is_empty(), "{:?}", chosen(app));
        });
    }

    #[test]
    fn wizard_keeps_typed_fields_when_moving_back_and_forward() {
        let mut form = Form::new(false);
        form.captain.name = "Nova".into();
        form.captain.job = "Keep uploads fast.".into();
        form.go_step(1);
        assert_eq!(form.step, 1);
        assert_eq!(form.step_dir, 1.0);
        form.go_step(0);
        assert_eq!(form.step, 0);
        assert_eq!(form.step_dir, -1.0);
        assert_eq!(form.captain.name, "Nova");
        assert_eq!(form.captain.job, "Keep uploads fast.");
    }
}

use super::composer::{Choice, shown_choice};
use super::sprites::{HANDS, PICKS, Pose, sprite};
use super::*;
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

const BLOCK_MIN: f32 = 68.0;
const BLOCK_HEIGHT: f32 = 70.0;
const GAP: f32 = 4.0;
const ART: f32 = 28.0;

pub(super) struct Form {
    editing: Option<String>,
    captain: Captain,
    skills: String,
    notes: String,
    proposal: Option<(String, String)>,
    choice: Choice,
}

impl Form {
    fn new(has_chief: bool) -> Self {
        let mut form = Form { editing: None, captain: Captain { crew_limit: 4, resume: true, ..Default::default() }, skills: String::new(), notes: String::new(), proposal: None, choice: (Provider::Claude, String::new(), String::new()) };
        form.apply(&ROLES[usize::from(has_chief)]);
        form
    }

    fn apply(&mut self, role: &Role) {
        self.captain.role = role.name.into();
        self.captain.chief = role.name == CHIEF;
        self.captain.name = role.captain.into();
        self.captain.sprite = role.sprite.into();
        self.captain.job = role.job.into();
        self.skills = role.skills.into();
    }

    fn finished(&self) -> Captain {
        let list = |text: &str, sep: char| text.split(sep).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
        Captain { name: self.captain.name.trim().into(), skills: list(&self.skills, ','), notes: list(&self.notes, '\n'), ..self.captain.clone() }
    }
}

fn crew<'a>(captain: &'a str, all: &'a [Thread]) -> impl Iterator<Item = &'a Thread> {
    all.iter().filter(move |t| t.parent.as_deref() == Some(captain) || t.captain.as_ref().is_some_and(|c| c.home.as_deref() == Some(captain)))
}

fn status(captain: &Thread, all: &[Thread]) -> (&'static str, Color32, Pose) {
    let crew = || crew(&captain.id, all);
    if captain.status == Status::WaitingApproval || crew().any(|t| t.status == Status::WaitingApproval) {
        ("needs you", p().warn, Pose::Still)
    } else if captain.busy() || crew().any(Thread::busy) {
        ("working", p().agent, Pose::Working)
    } else if captain.status == Status::Failed {
        ("failed", p().bad, Pose::Still)
    } else {
        ("idle", p().faint, Pose::Asleep)
    }
}

fn hop(time: f64) -> f32 {
    let beat = (time % 1.2) as f32;
    if beat < 0.6 { (beat / 0.3 * std::f32::consts::PI).sin().abs() * 6.0 } else { 0.0 }
}

fn field(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui)) {
    ui.add_space(12.0);
    ui.label(RichText::new(label).size(12.0).color(p().muted));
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
        let (skills, notes) = (captain.skills.join(", "), captain.notes.join("\n"));
        self.show_captain_form(Form { editing: Some(thread.id.clone()), captain, skills, notes, proposal: None, choice: shown_choice(thread) });
    }

    fn show_captain_form(&mut self, mut form: Form) {
        if form.editing.is_none() {
            form.choice = (self.provider, self.model.clone(), self.effort.clone());
        }
        self.show_agents = false;
        self.show_settings = false;
        self.compare = None;
        self.opening = None;
        self.thread = None;
        self.composing = false;
        self.captain_form = Some(form);
    }

    pub(super) fn captain_page(&mut self, ui: &mut Ui) {
        let Some(mut form) = self.captain_form.take() else { return };
        let (mut save, mut cancel) = (false, false);
        let has_chief = self.has_chief();
        let cannot_lead = form.choice.0 == Provider::Agy;
        let busy = form.editing.as_ref().is_some_and(|id| self.core.lock().thread(id).is_some_and(Thread::busy));
        egui::ScrollArea::vertical().id_salt("captain-form").auto_shrink(false).show(ui, |ui| {
            column(ui, |ui| {
                ui.add_space(64.0);
                ui.horizontal(|ui| {
                    sprite(ui, &form.captain.sprite, 48.0, Pose::Still);
                    ui.vertical(|ui| {
                        let title = if form.editing.is_some() { "Captain settings" } else { "New captain" };
                        ui.label(RichText::new(title).font(medium(18.0)).color(p().text));
                        let about = if form.captain.chief {
                            "Your main agent. You talk to it, and it hands work to your captains or runs it in a project."
                        } else {
                            "A standing helper for one job across your projects. Each task runs in its own copy of one project."
                        };
                        ui.label(RichText::new(about).color(p().muted));
                    });
                });
                if form.editing.is_none() {
                    field(ui, "Job type", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for role in ROLES.iter().filter(|role| role.name != CHIEF || !has_chief) {
                                if ui.selectable_label(form.captain.role == role.name, role.name).clicked() {
                                    form.apply(role);
                                }
                            }
                        });
                    });
                }
                field(ui, "Name", |ui| {
                    let name = ui.add(text_field(egui::TextEdit::singleline(&mut form.captain.name)).desired_width(240.0));
                    self.hot.insert("captain-name", name.rect);
                });
                field(ui, "Model, for this captain and its jobs", |ui| {
                    ui.add_enabled_ui(!busy, |ui| self.pick_for(ui, &mut form.choice, true)).response.on_disabled_hover_text("Change the model after this turn");
                });
                field(ui, "Character", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for name in PICKS {
                            let chosen = form.captain.sprite == name;
                            let frame = Frame::new().fill(if chosen { p().tint } else { Color32::TRANSPARENT }).corner_radius(8).inner_margin(Margin::same(4));
                            let cell = frame.show(ui, |ui| sprite(ui, name, 32.0, Pose::Still)).response.interact(Sense::click());
                            cell.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, name));
                            if cell.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                form.captain.sprite = name.into();
                            }
                        }
                    });
                });
                field(ui, "Job", |ui| {
                    ui.add(text_field(egui::TextEdit::multiline(&mut form.captain.job)).desired_rows(2).desired_width(f32::INFINITY).hint_text("What this captain is for"));
                });
                field(ui, "Skills, separated by commas", |ui| {
                    ui.add(text_field(egui::TextEdit::singleline(&mut form.skills)).desired_width(f32::INFINITY).hint_text("tdd, deep-review"));
                });
                field(ui, "Standing notes, one per line", |ui| {
                    ui.add(text_field(egui::TextEdit::multiline(&mut form.notes)).desired_rows(3).desired_width(f32::INFINITY).hint_text("Run only the tests for the files you changed."));
                });
                field(ui, "Largest crew per task", |ui| {
                    choice(ui, &mut form.captain.crew_limit, &[(0, "No crew"), (2, "2"), (4, "4"), (6, "6")]);
                });
                field(ui, "Without asking you", |ui| {
                    for (label, on) in [
                        ("Push and open or merge pull requests", &mut form.captain.push),
                        ("Switch provider at a usage limit", &mut form.captain.switch),
                        ("Resume by itself when a limit resets", &mut form.captain.resume),
                    ] {
                        ui.horizontal(|ui| {
                            switch(ui, label, on);
                            ui.label(RichText::new(label).color(p().text));
                        });
                    }
                });
                if form.editing.is_some() {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Changes to the job, skills and notes apply from its next new session.").size(12.0).color(p().faint));
                }
                ui.add_space(16.0);
                if cannot_lead {
                    ui.label(RichText::new("A captain needs a Claude or Codex model.").color(p().warn));
                }
                ui.horizontal(|ui| {
                    let missing = form.captain.name.trim().is_empty().then_some("Give the captain a name");
                    let ready = !cannot_lead && missing.is_none();
                    let label = if form.editing.is_some() { "Save" } else { "Create captain" };
                    let create = ui.add_enabled(ready, primary_button(label));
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
            ui.ctx().request_repaint();
            let now = ui.input(|i| i.time);
            jump = hop(now - ui.data_mut(|d| *d.get_temp_mut_or_insert_with(start, || now))) * amount;
        } else {
            ui.data_mut(|d| d.remove::<f64>(start));
        }
        let pose = if hovered && pose == Pose::Asleep { Pose::Still } else { pose };
        let at = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 21.0 - jump), egui::Vec2::splat(ART));
        sprite(&mut ui.new_child(egui::UiBuilder::new().max_rect(at)), art, ART, pose);
        let area = rect.shrink2(egui::vec2(4.0, 0.0)).with_min_y(rect.top() + 39.0);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Center)));
        inner.spacing_mut().item_spacing.y = 0.0;
        inner.style_mut().interaction.selectable_labels = false;
        inner.add(egui::Label::new(RichText::new(name).font(medium(12.0)).color(p().text)).truncate());
        inner.label(RichText::new(word).size(11.0).color(color));
        response.on_hover_text(name)
    }

    fn captain_block(&mut self, ui: &mut Ui, width: f32, thread: &Thread, all: &[Thread]) {
        let Some(captain) = &thread.captain else { return };
        let (word, color, pose) = status(thread, all);
        let selected = self.thread.as_deref() == Some(thread.id.as_str()) && !self.show_agents;
        let response = self.block(ui, width, &captain.name, &captain.sprite, word, color, pose, selected);
        if thread.muted {
            let at = response.rect.left_top() + egui::vec2(10.0, 10.0);
            ui.painter().text(at, egui::Align2::CENTER_CENTER, icon::BELL_SLASH, crate::theme::icon_font(10.0), p().faint);
        }
        for (i, _) in crew(&thread.id, all).filter(|t| t.busy()).enumerate().take(3) {
            let min = egui::pos2(response.rect.right() - 13.0, response.rect.top() + 6.0 + i as f32 * 12.0);
            let at = egui::Rect::from_min_size(min, egui::Vec2::splat(10.0));
            sprite(&mut ui.new_child(egui::UiBuilder::new().max_rect(at)), HANDS[i % HANDS.len()], 10.0, Pose::Working);
        }
        if response.clicked() {
            self.open_thread(thread.project.clone(), thread.id.clone());
        }
        response.context_menu(|ui| {
            menu_rows(ui);
            if ui.button("Captain settings").clicked() {
                self.edit_captain(thread);
                ui.close();
            }
            if ui.button(if thread.muted { "Unmute notifications" } else { "Mute notifications" }).clicked() {
                self.core.set_thread(&thread.id, |t| t.muted = !t.muted);
                ui.close();
            }
            if ui.button("Delete captain").clicked() {
                ui.data_mut(|data| data.insert_temp(egui::Id::new(sidebar::DELETE), thread.id.clone()));
                ui.close();
            }
        });
    }

    fn proposal_block(&mut self, ui: &mut Ui, width: f32, project: &str, captain: &Captain) {
        let response = self.block(ui, width, &captain.name, &captain.sprite, "suggested", p().link, Pose::Still, false);
        if response.clicked() {
            let (skills, notes) = (captain.skills.join(", "), String::new());
            let proposal = Some((project.to_string(), captain.name.clone()));
            self.show_captain_form(Form { editing: None, captain: captain.clone(), skills, notes, proposal, choice: (Provider::Claude, String::new(), String::new()) });
        }
        response.context_menu(|ui| {
            menu_rows(ui);
            if ui.button("Dismiss").clicked() {
                self.core.update(|st| st.proposals.retain(|(p, c)| !(p == project && c.name == captain.name)));
                ui.close();
            }
        });
    }

    pub(super) fn captain_rows(&mut self, ui: &mut Ui, captains: &[&Thread], all: &[Thread]) {
        let proposals = self.core.lock().proposals.clone();
        let empty = captains.is_empty() && proposals.is_empty();
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new("Captains").size(12.0).color(p().faint));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !empty && ui.add(egui::Button::new(ico(icon::PLUS).color(p().muted)).frame(false)).on_hover_text("New captain").clicked() {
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
        if empty {
            let response = row(ui, "New captain", false, 0.0, |ui| {
                ui.add_sized([20.0, 16.0], egui::Label::new(ico(icon::PLUS).color(p().faint)));
                ui.label(RichText::new("New captain").color(p().muted));
            });
            self.hot.insert("new-captain", response.rect);
            if response.clicked() {
                self.new_captain_form();
            }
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
}

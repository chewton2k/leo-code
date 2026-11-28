use super::*;
use egui::Modifiers as M;

enum Cmd {
    Thread(String, String),
    NewThread,
    OpenProject,
    Settings,
    Changes,
    Terminal,
    Waiting,
}

fn subsequence(hay: &str, needle: &str) -> bool {
    let mut hay = hay.chars().flat_map(char::to_lowercase);
    needle.chars().flat_map(char::to_lowercase).all(|c| hay.any(|h| h == c))
}

impl App {
    /// Actions first, then live threads (newest first, project name faint), filtered by `query`.
    fn palette_items(&self, query: &str) -> Vec<(Cmd, String, String)> {
        let actions = [
            (Cmd::NewThread, "New thread"),
            (Cmd::OpenProject, "Open project"),
            (Cmd::Settings, "Settings"),
            (Cmd::Changes, "Toggle Changes"),
            (Cmd::Terminal, "Toggle Terminal"),
            (Cmd::Waiting, "Jump to thread that needs you"),
        ];
        let st = self.core.lock();
        let out: Vec<_> = actions
            .into_iter()
            .map(|(cmd, label)| (cmd, label.to_string(), String::new()))
            .chain(st.threads.iter().rev().filter(|t| !t.archived).map(|t| {
                let project = st.project(&t.project).map(|p| p.name.clone()).unwrap_or_default();
                (Cmd::Thread(t.project.clone(), t.id.clone()), t.title.clone(), project)
            }))
            .filter(|(_, label, _)| subsequence(label, query))
            .collect();
        out
    }

    fn run_palette(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Thread(project, id) => {
                self.show_settings = false;
                self.project = Some(project);
                self.thread = Some(id);
                self.focus_composer = true;
            }
            Cmd::NewThread => self.new_thread(),
            Cmd::OpenProject => self.open_project(),
            Cmd::Settings => self.toggle_settings(),
            Cmd::Changes => self.toggle_changes(),
            Cmd::Terminal => self.show_terminal = !self.show_terminal,
            Cmd::Waiting => self.jump_waiting(),
        }
    }

    pub(super) fn palette_ui(&mut self, ctx: &egui::Context) {
        let Some((mut query, mut sel)) = self.palette.take() else { return };
        let input_id = egui::Id::new("palette-query");
        let mut run = None;
        let area = egui::Area::new(egui::Id::new("palette"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 96.0))
            .show(ctx, |ui| {
                Frame::new().fill(p().raised).shadow(lift()).corner_radius(14).inner_margin(12).show(ui, |ui| {
                    ui.set_width(440.0);
                    // Taken before the text field sees them: it would otherwise move its cursor or drop focus.
                    let (down, up, enter) = ui.ctx().input_mut(|i| {
                        (i.consume_key(M::NONE, Key::ArrowDown), i.consume_key(M::NONE, Key::ArrowUp), i.consume_key(M::NONE, Key::Enter))
                    });
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut query).id(input_id).hint_text("Search threads and actions").desired_width(f32::INFINITY),
                    );
                    ui.memory_mut(|m| m.request_focus(input_id));
                    if edit.changed() {
                        sel = 0;
                    }
                    let items = self.palette_items(&query);
                    if down {
                        sel += 1;
                    }
                    if up {
                        sel = sel.saturating_sub(1);
                    }
                    sel = sel.min(items.len().saturating_sub(1));
                    ui.add_space(8.0);
                    if items.is_empty() {
                        ui.label(RichText::new("No matches").color(p().faint));
                    }
                    let mut pick = enter.then_some(sel);
                    egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                        for (i, (_, label, project)) in items.iter().enumerate() {
                            let r = row(ui, i == sel, 0.0, |ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.add(egui::Label::new(RichText::new(project).size(12.0).color(p().faint)).truncate());
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(egui::Label::new(RichText::new(label).color(p().text)).truncate());
                                    });
                                });
                            });
                            if i == sel && (down || up) {
                                r.scroll_to_me(None);
                            }
                            if r.clicked() {
                                pick = Some(i);
                            }
                        }
                    });
                    run = pick.and_then(|i| items.into_iter().nth(i)).map(|(cmd, ..)| cmd);
                });
            });
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|pos| !area.response.rect.contains(pos)));
        if let Some(cmd) = run {
            self.run_palette(cmd);
        } else if !outside {
            self.palette = Some((query, sel));
        }
    }
}

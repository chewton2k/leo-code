use super::*;

impl App {
    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        egui::Panel::left("sidebar")
            .show_separator_line(false)
            .exact_size(248.0)
            .resizable(false)
            .frame(Frame::new().fill(p().ground).inner_margin(Margin { left: 8, right: 8, top: 0, bottom: 12 }))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                // The leo mark is the one living mark: it breathes (opacity only) while any agent works.
                let working = self.core.lock().threads.iter().any(|t| t.busy());
                let ink = if working {
                    let t = ui.input(|i| i.time) as f32;
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                    p().text.gamma_multiply(0.55 + 0.45 * (0.5 + 0.5 * (t * std::f32::consts::TAU / 2.4).sin()))
                } else {
                    p().text
                };
                // The head shares the 52px top bar with the traffic lights, which leave in full screen.
                let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
                let (head, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click_and_drag());
                window_drag(ui, &resp);
                let mut head_ui = ui.new_child(egui::UiBuilder::new().max_rect(head).layout(Layout::left_to_right(Align::Center)));
                head_ui.add_space(if full || !cfg!(target_os = "macos") { 8.0 } else { 76.0 });
                head_ui.spacing_mut().item_spacing.x = 6.0;
                blot(&mut head_ui, 18.0, ink);
                head_ui.label(RichText::new("leo").font(medium(15.0)).color(p().text));
                head_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(8.0);
                    keycap(ui, "⌘N");
                });
                ui.add_space(4.0);
                if self.show_settings {
                    // Settings take over the sidebar, as in T3 and leo notes.
                    if row(ui, false, 0.0, |ui| {
                        ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::ARROW_LEFT).color(p().faint)));
                        ui.label(RichText::new("Back to threads").color(p().muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "esc"));
                    })
                    .clicked()
                    {
                        self.show_settings = false;
                    }
                    ui.add_space(12.0);
                    for (i, (glyph, name, _)) in SETTINGS_TABS.iter().enumerate() {
                        let on = self.settings_tab == i;
                        let r = row(ui, on, 0.0, |ui| {
                            ui.add_sized([16.0, 16.0], egui::Label::new(ico(glyph).color(if on { p().text } else { p().faint })));
                            ui.label(RichText::new(*name).color(if on { p().text } else { p().muted }));
                        });
                        self.hot.insert(["tab-general", "tab-providers", "tab-agents", "tab-shortcuts", "tab-about"][i], r.rect);
                        if r.clicked() {
                            self.settings_tab = i;
                        }
                    }
                    return;
                }
                if row(ui, false, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::PLUS).color(p().faint)));
                    ui.label(RichText::new("New thread").color(p().muted));
                })
                .clicked()
                {
                    self.new_thread();
                }
                if row(ui, false, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::FOLDER_SIMPLE).color(p().faint)));
                    ui.label(RichText::new("Open project").color(p().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "⌘O"));
                })
                .clicked()
                {
                    self.open_project();
                }
                let (projects, threads): (Vec<Project>, Vec<Thread>) = {
                    let st = self.core.lock();
                    (st.projects.clone(), st.threads.iter().map(Thread::summary).collect())
                };
                let limits = self.core.lock().codex_limits.clone();
                let footer = if limits.is_some() { 28.0 } else { 0.0 } + 40.0;
                egui::ScrollArea::vertical().max_height(ui.available_height() - footer).auto_shrink(false).show(ui, |ui| {
                    for (i, proj) in projects.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(8.0);
                        }
                        let selected_project = self.project.as_deref() == Some(&proj.id);
                        let label = ui
                            .horizontal(|ui| {
                                ui.spacing_mut().interact_size.y = 16.0;
                                ui.add_space(8.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&proj.name).size(12.0).color(if selected_project {
                                        p().muted
                                    } else {
                                        p().faint
                                    }))
                                    .truncate()
                                    .sense(Sense::click()),
                                )
                            })
                            .inner;
                        if label.clicked() {
                            self.select_project(proj.id.clone());
                        }
                        for t in threads.iter().rev().filter(|t| t.project == proj.id && t.parent.is_none()) {
                            self.thread_row(ui, t, &threads, 0);
                        }
                    }
                });
                if let Some(l) = limits {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(8.0);
                        let faint = |s: String| RichText::new(s).size(12.0).color(p().faint);
                        let win = match l.window_mins {
                            Some(300) => "5h".to_string(),
                            Some(10080) => "7d".to_string(),
                            Some(n) => format!("{n}m"),
                            None => "plan".to_string(),
                        };
                        ui.label(faint(format!("Codex {win} · ")));
                        let pct = RichText::new(format!("{:.0}%", l.used_percent)).size(12.0);
                        ui.label(pct.color(if l.used_percent >= 90.0 { p().bad } else { p().faint }));
                        let reset = l.resets_at.map(|r| format!(" · resets {}", clock(r))).unwrap_or_default();
                        ui.add(egui::Label::new(faint(format!(" used{reset}"))).truncate());
                    });
                }
                ui.add_space(4.0);
                if row(ui, self.show_settings, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::GEAR_SIX).color(p().faint)));
                    ui.label(RichText::new("Settings").color(p().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "⌘,"));
                })
                .clicked()
                {
                    self.toggle_settings();
                }
            });
    }

    pub(super) fn thread_row(&mut self, ui: &mut Ui, t: &Thread, all: &[Thread], level: usize) {
        let selected = self.thread.as_deref() == Some(&t.id);
        let indent = level as f32 * 16.0;
        let resp = row(ui, selected, indent, |ui| {
            if t.busy() {
                blot(ui, 10.0, p().agent);
            } else {
                dot(ui, status_color(t));
            }
            let emoji = t.name.split(' ').next().unwrap_or("");
            ui.label(RichText::new(emoji).color(if selected { p().text } else { p().muted })).on_hover_text(&t.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(provider_logo(t.provider, 13.0).tint(if t.provider == Provider::Codex {
                    if selected { p().muted } else { p().faint }
                } else {
                    Color32::WHITE
                }))
                .on_hover_text(t.provider.name());
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&t.title).color(if selected { p().text } else { p().muted })).truncate());
                });
            });
        });
        if level > 0 {
            let x = resp.rect.min.x + indent;
            ui.painter().vline(x, resp.rect.y_range().expand(1.0), Stroke::new(1.0, p().line));
        }
        if resp.clicked() {
            self.project = Some(t.project.clone());
            self.thread = Some(t.id.clone());
        }
        for c in all.iter().filter(|c| c.parent.as_deref() == Some(&t.id)) {
            self.thread_row(ui, c, all, level + 1);
        }
    }

}

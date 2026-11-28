use super::*;

impl App {
    pub(super) fn composer(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        let busy = t.is_some_and(|t| t.busy());
        Frame::new()
            .fill(p().raised)
            .shadow(lift())
            .corner_radius(14)
            .inner_margin(Margin::same(12))
            .outer_margin(Margin { bottom: 16, ..Default::default() })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let edit = egui::TextEdit::multiline(&mut self.draft)
                    .hint_text(RichText::new("Describe the task").font(writing(15.0)).color(p().faint))
                    .font(writing(15.0))
                    .desired_rows(2)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                let footer_height = 32.0;
                let edit_height = (ui.available_height() - footer_height - ui.spacing().item_spacing.y).clamp(0.0, 168.0);
                let resp = egui::ScrollArea::vertical().max_height(edit_height).min_scrolled_height(0.0).show(ui, |ui| ui.add(edit)).inner;
                // Typing should land in the composer whenever nothing else holds focus.
                if self.focus_composer || ui.memory(|m| m.focused().is_none()) {
                    resp.request_focus();
                    self.focus_composer = false;
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(footer_height);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if busy {
                            if ui
                                .add(egui::Button::new((ico(icon::STOP).color(p().muted), "Stop")).min_size(egui::vec2(0.0, 28.0)))
                                .clicked()
                                && let Some(t) = t
                            {
                                self.core.stop(&t.id);
                            }
                            keycap(ui, "esc");
                        } else {
                            if self.draft.trim().is_empty() {
                                ui.add(egui::Button::new(RichText::new("Send").color(p().muted)).fill(p().tint).sense(Sense::hover()));
                            } else if ui.add(primary_button("Send")).clicked() {
                                self.send();
                            }
                            keycap(ui, "⌘↵");
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            if let Some(t) = t {
                                let st = self.core.lock();
                                let label =
                                    format!("{} · {}", model_label(&st, &t.model), effort_label(t.effort.as_deref().unwrap_or("default")));
                                drop(st);
                                ui.add(provider_logo(t.provider, 14.0));
                                ui.add(egui::Label::new(tag(&label)).truncate())
                                    .on_hover_text("Model and effort stay fixed for a thread, so its prompt cache keeps working");
                            } else {
                                self.model_picker(ui);
                            }
                        });
                    });
                });
            });
    }

    /// Model and effort chips, like T3's composer: real versions, grouped by provider.
    pub(super) fn model_picker(&mut self, ui: &mut Ui) {
        let width = (ui.available_width() - 100.0).max(0.0);
        ui.allocate_ui(egui::vec2(width, ui.spacing().interact_size.y), |ui| self.model_chip(ui));
        self.effort_chip(ui);
    }

    fn model_chip(&mut self, ui: &mut Ui) {
        let (label, codex) = {
            let st = self.core.lock();
            (model_label(&st, &self.model), st.codex_models.clone())
        };
        let button = egui::Button::new((
            provider_logo(self.provider, 14.0),
            RichText::new(label).color(p().text),
            ico(icon::CARET_DOWN).color(p().muted),
        ))
        .truncate();
        let menu = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
            ui.set_min_width(200.0);
            ui.label(RichText::new("Claude").size(12.0).color(p().faint));
            for (id, name) in CLAUDE_MODELS {
                if ui.add(egui::Button::selectable(self.model == *id, (provider_logo(Provider::Claude, 14.0), *name))).clicked() {
                    self.provider = Provider::Claude;
                    self.model = id.to_string();
                }
            }
            ui.separator();
            ui.label(RichText::new("Codex").size(12.0).color(p().faint));
            if codex.is_empty() {
                ui.label(RichText::new("Loading models").color(p().faint));
            }
            for (id, name) in &codex {
                if ui.add(egui::Button::selectable(self.model == *id, (provider_logo(Provider::Codex, 14.0), name.as_str()))).clicked() {
                    self.provider = Provider::Codex;
                    self.model = id.clone();
                }
            }
        });
        if menu.0.clicked() && codex.is_empty() && !self.models_requested {
            self.models_requested = true;
            crate::codex::load_models(&self.core);
        }
    }

    fn effort_chip(&mut self, ui: &mut Ui) {
        if !self.provider.efforts().contains(&self.effort.as_str()) {
            self.effort = "high".into();
        }
        let button = egui::Button::new((RichText::new(effort_label(&self.effort)).color(p().text), ico(icon::CARET_DOWN).color(p().muted)))
            .truncate();
        egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
            for e in self.provider.efforts() {
                if ui.selectable_label(self.effort == *e, effort_label(e)).clicked() {
                    self.effort = e.to_string();
                }
            }
        });
    }
}

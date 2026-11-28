use super::*;

impl App {
    pub(super) fn composer(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        let busy = t.is_some_and(|t| t.busy());
        if let Some(t) = t {
            let rows_height = (ui.available_height() * 0.25).clamp(0.0, 108.0);
            self.failure_banner(ui, t, rows_height);
            if !t.queue.is_empty() {
                self.queued_messages(ui, t, rows_height);
            }
        }
        if let Some(t) = t {
            self.continue_chip(ui, t);
        }
        Frame::new()
            .fill(p().raised)
            .shadow(lift())
            .corner_radius(14)
            .inner_margin(Margin::same(12))
            .outer_margin(Margin { bottom: 16, ..Default::default() })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let edit_id = ui.make_persistent_id("composer-draft");
                // Typing should land in the composer whenever nothing else holds focus.
                if self.focus_composer || ui.memory(|m| m.focused().is_none()) {
                    ui.memory_mut(|m| m.request_focus(edit_id));
                    self.focus_composer = false;
                }
                let queue_on_enter = busy
                    && ui.memory(|m| m.has_focus(edit_id))
                    && ui.input_mut(|input| {
                        let mut enter = false;
                        input.events.retain(|event| {
                            let plain_enter = matches!(event, egui::Event::Key {
                                key: Key::Enter, pressed: true, modifiers, ..
                            } if *modifiers == egui::Modifiers::NONE);
                            enter |= plain_enter;
                            !plain_enter
                        });
                        enter
                    });
                if let Some(t) = t.filter(|_| ui.memory(|m| m.has_focus(edit_id))) {
                    self.prompt_history(ui, t, edit_id);
                }
                let edit = egui::TextEdit::multiline(&mut self.draft)
                    .id(edit_id)
                    .hint_text(RichText::new("Describe the task").font(writing(15.0)).color(p().faint))
                    .font(writing(15.0))
                    .desired_rows(2)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                let footer_height = 32.0;
                let edit_height = (ui.available_height() - footer_height - ui.spacing().item_spacing.y).clamp(0.0, 168.0);
                egui::ScrollArea::vertical().max_height(edit_height).min_scrolled_height(0.0).show(ui, |ui| ui.add(edit));
                if queue_on_enter {
                    self.send();
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(footer_height);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(t) = t.filter(|t| t.busy()) {
                            let stopping = t.status == Status::Stopping;
                            let label = if stopping { "Stopping…" } else { "Stop" };
                            let stop = ui.add_enabled(
                                !stopping,
                                egui::Button::new((ico(icon::STOP).color(p().muted), label)).min_size(egui::vec2(0.0, 28.0)),
                            );
                            self.stop_prompt(ui, t, &stop);
                            keycap(ui, "esc");
                            if self.draft.trim().is_empty() {
                                ui.add(egui::Button::new(RichText::new("Queue").color(p().muted)).fill(p().tint).sense(Sense::hover()));
                            } else {
                                if ui.button("Send now").on_hover_text("Delivered after the agent's current step").clicked() {
                                    self.steer();
                                }
                                if ui.add(primary_button("Queue")).clicked() {
                                    self.send();
                                }
                            }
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

    /// Stop on a lead with busy workers asks first: stop everything, or only this thread.
    fn stop_prompt(&self, _ui: &mut Ui, t: &Thread, stop: &egui::Response) {
        let workers = |core: &Core| {
            let st = core.lock();
            st.descendants(&t.id).iter().filter(|id| st.thread(id).is_some_and(|w| w.busy())).count()
        };
        let open = stop.clicked().then(|| workers(&self.core) > 0);
        if open == Some(false) {
            self.core.stop(&t.id);
        }
        let popup = egui::Popup::from_response(stop)
            .open_memory(open.filter(|open| *open).map(egui::SetOpenCommand::Bool))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let id = popup.get_id();
        popup.show(|ui| {
            ui.label(format!("Stop {} workers too?", workers(&self.core)));
            ui.horizontal(|ui| {
                let all = ui.add(primary_button("Stop all"));
                all.request_focus();
                if all.clicked() {
                    self.core.stop(&t.id);
                    egui::Popup::close_id(ui.ctx(), id);
                }
                if ui.button("Only this thread").clicked() {
                    self.core.stop_only(&t.id);
                    egui::Popup::close_id(ui.ctx(), id);
                }
                if ui.button("Cancel").clicked() {
                    egui::Popup::close_id(ui.ctx(), id);
                }
            });
        });
    }

    /// An idle lead whose workers all finished after its last word offers to carry on.
    fn continue_chip(&self, ui: &mut Ui, t: &Thread) {
        let dismissed = ui.make_persistent_id(("dismissed-continue", &t.id));
        let settled = self.core.workers_settled(&t.id).is_some_and(|(done, total)| total > 0 && done == total);
        // shortcut: item order cannot say if a worker finished after the lead's last item, so a trailing Child or Tool row stands in.
        let waiting = matches!(t.items.last().map(|i| &i.kind), Some(Kind::Child { .. } | Kind::Tool));
        if t.status != Status::Idle || !settled || !waiting || ui.data(|d| d.get_temp::<u64>(dismissed)) == Some(t.turn) {
            return;
        }
        card(p().tint).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Workers finished ·").color(p().muted));
                if ui.add(egui::Button::new(RichText::new("Continue").color(p().text)).frame(false)).clicked() {
                    self.core.send(&t.id, "Your workers have finished. Check their results with leo.status, then continue the task.");
                }
                if ui.small_button("×").on_hover_text("Dismiss").clicked() {
                    ui.data_mut(|d| d.insert_temp(dismissed, t.turn));
                }
            });
        });
    }

    /// Up in an empty composer recalls earlier prompts of this thread, Down goes forward.
    fn prompt_history(&mut self, ui: &mut Ui, t: &Thread, edit_id: egui::Id) {
        let at = ui.make_persistent_id(("prompt-history", &t.id));
        let prompt = |back: usize| t.items.iter().rev().filter(|i| i.kind == Kind::User).nth(back - 1).map(|i| i.text.clone());
        let stored = ui.data(|d| d.get_temp::<usize>(at)).unwrap_or(0);
        let back = if stored > 0 && prompt(stored).is_some_and(|text| text == self.draft) { stored } else { 0 };
        let press = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        let next = if (back > 0 || self.draft.is_empty()) && press(Key::ArrowUp) {
            back + 1
        } else if back > 0 && press(Key::ArrowDown) {
            back - 1
        } else {
            return;
        };
        let text = if next == 0 { Some(String::new()) } else { prompt(next) };
        let Some(text) = text else { return };
        let end = egui::text::CCursor::new(text.chars().count());
        self.draft = text;
        ui.data_mut(|d| d.insert_temp(at, next));
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), edit_id);
        }
    }

    fn queued_messages(&self, ui: &mut Ui, t: &Thread, height: f32) {
        egui::ScrollArea::vertical().id_salt(("queued", &t.id)).max_height(height).min_scrolled_height(0.0).show(ui, |ui| {
            for (index, text) in t.queue.iter().enumerate() {
                ui.push_id(index, |ui| {
                    card(p().tint).show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(300.0));
                        ui.spacing_mut().interact_size.y = 20.0;
                        ui.horizontal(|ui| {
                            let line: String = text.chars().take_while(|c| !matches!(c, '\n' | '\r')).take(48).collect();
                            let suffix = if line.len() < text.len() { "…" } else { "" };
                            ui.scope(|ui| {
                                ui.set_max_width((ui.available_width() - 28.0).max(0.0));
                                ui.add(egui::Label::new(RichText::new(format!("Queued: {line}{suffix}")).color(p().muted)).truncate());
                            });
                            if ui.small_button("×").on_hover_text("Remove queued message").clicked()
                                && self
                                    .core
                                    .lock()
                                    .thread(&t.id)
                                    .is_some_and(|current| current.turn == t.turn && current.queue.get(index) == Some(text))
                            {
                                self.core.unqueue(&t.id, index);
                            }
                        });
                    });
                });
            }
        });
    }

    fn failure_banner(&self, ui: &mut Ui, t: &Thread, height: f32) {
        if t.status != Status::Failed {
            return;
        }
        let dismiss = ui.make_persistent_id(("dismissed-failure", &t.id));
        if ui.data(|d| d.get_temp::<u64>(dismiss)) == Some(t.turn) {
            return;
        }
        let Some(notice) = t.items.iter().rev().find(|item| item.kind == Kind::Notice) else { return };
        card(p().raised).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(ico(icon::WARNING_CIRCLE).color(p().bad));
                egui::ScrollArea::vertical().id_salt(("failure-text", &t.id, t.turn)).max_height(height).min_scrolled_height(0.0).show(
                    ui,
                    |ui| {
                        ui.add(egui::Label::new(RichText::new(&notice.text).color(p().text)).wrap());
                    },
                );
            });
            let (claude, codex) = {
                let st = self.core.lock();
                (st.settings.claude.clone(), st.settings.codex.clone())
            };
            let lower = notice.text.to_lowercase();
            let spent = lower.contains("usage limit") || lower.contains("hit your limit");
            let other = match t.provider {
                Provider::Claude if codex.enabled => Some((Provider::Codex, "Codex", codex.model, codex.effort, "default", None)),
                Provider::Codex if claude.enabled => Some((Provider::Claude, "Claude", claude.model, claude.effort, "claude-sonnet-5-5", Some("medium"))),
                _ => None,
            };
            ui.horizontal(|ui| {
                if let Some((provider, name, model, effort, fallback_model, fallback_effort)) = other.filter(|_| spent)
                    && ui.add(primary_button(&format!("Continue with {name}"))).clicked()
                {
                    let model = if model.is_empty() { fallback_model } else { model.as_str() };
                    let effort = if effort.is_empty() { fallback_effort } else { Some(effort.as_str()) };
                    self.core.switch_provider(&t.id, provider, model, effort);
                }
                if let Some(last) = t.items.iter().rev().find(|item| item.kind == Kind::User && item.detail != "steer")
                    && ui.button("Retry").clicked()
                {
                    self.core.send(&t.id, &last.text);
                }
                if t.resume_at.is_some() && ui.button("Cancel resume").on_hover_text("Do not send again after the reset").clicked() {
                    self.core.cancel_resume(&t.id);
                }
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(notice.text.clone());
                }
                if ui.small_button("Dismiss").clicked() {
                    ui.data_mut(|d| d.insert_temp(dismiss, t.turn));
                    ui.ctx().request_repaint();
                }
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
        let (label, claude_enabled, codex_enabled, codex) = {
            let st = self.core.lock();
            (model_label(&st, &self.model), st.settings.claude.enabled, st.settings.codex.enabled, st.codex_models.clone())
        };
        let button = egui::Button::new((
            provider_logo(self.provider, 14.0),
            RichText::new(label).color(p().text),
            ico(icon::CARET_DOWN).color(p().muted),
        ))
        .truncate();
        let menu = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
            menu_rows(ui);
            ui.set_min_width(200.0);
            if claude_enabled {
                ui.label(RichText::new("Claude").size(12.0).color(p().faint));
                for (id, name) in CLAUDE_MODELS {
                    if ui.add(egui::Button::selectable(self.model == *id, (provider_logo(Provider::Claude, 14.0), *name))).clicked() {
                        self.provider = Provider::Claude;
                        self.model = id.to_string();
                    }
                }
            }
            if claude_enabled && codex_enabled {
                ui.separator();
            }
            if codex_enabled {
                ui.label(RichText::new("Codex").size(12.0).color(p().faint));
                if codex.is_empty() {
                    ui.label(RichText::new("Loading models").color(p().faint));
                }
                for (id, name) in &codex {
                    if ui.add(egui::Button::selectable(self.model == *id, (provider_logo(Provider::Codex, 14.0), name.as_str()))).clicked()
                    {
                        self.provider = Provider::Codex;
                        self.model = id.clone();
                    }
                }
            }
            if !claude_enabled && !codex_enabled {
                ui.label(RichText::new("No providers enabled").color(p().muted));
            }
        });
        if menu.0.clicked() && codex_enabled && codex.is_empty() && !self.models_requested {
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
            menu_rows(ui);
            for e in self.provider.efforts() {
                if ui.selectable_label(self.effort == *e, effort_label(e)).clicked() {
                    self.effort = e.to_string();
                }
            }
        });
    }
}

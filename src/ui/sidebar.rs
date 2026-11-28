use super::*;

const FILTER: &str = "sidebar-filter";
const RENAME: &str = "sidebar-rename";
const DELETE: &str = "sidebar-delete";
const COLLAPSED: &str = "sidebar-collapsed";

fn matching_threads<'a>(threads: &'a [Thread], query: &str) -> HashSet<&'a str> {
    let query = query.to_lowercase();
    let mut visible = HashSet::new();
    for t in threads.iter().filter(|t| query.is_empty() || t.title.to_lowercase().contains(&query)) {
        let mut ancestor = Some(t);
        while let Some(thread) = ancestor.filter(|thread| visible.insert(thread.id.as_str())) {
            ancestor = thread.parent.as_deref().and_then(|id| threads.iter().find(|parent| parent.id == id));
        }
    }
    visible
}

impl App {
    pub(super) fn sidebar_wants_escape(&self, ctx: &egui::Context) -> bool {
        ctx.data(|data| {
            data.get_temp::<String>(egui::Id::new(DELETE)).is_some()
                || data.get_temp::<(String, String)>(egui::Id::new(RENAME)).is_some()
                || data.get_temp::<String>(egui::Id::new(FILTER)).is_some_and(|filter| !filter.is_empty())
        })
    }

    /// Viewing a thread marks its latest turn as seen; a new thread starts seen unless it is mid-turn.
    pub(super) fn track_seen(&mut self) {
        let st = self.core.lock();
        for t in &st.threads {
            let viewing = !self.show_settings && self.thread.as_deref() == Some(t.id.as_str());
            match self.seen_turn.get_mut(&t.id) {
                Some(seen) if viewing => *seen = t.turn,
                Some(_) => {}
                None => {
                    self.seen_turn.insert(t.id.clone(), if t.busy() { t.turn.saturating_sub(1) } else { t.turn });
                }
            }
        }
    }

    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        // Settings borrow the sidebar for their tabs, so they show it even when hidden.
        if self.sidebar_hidden && !self.show_settings {
            return;
        }
        egui::Panel::left("sidebar")
            .show_separator_line(false)
            .exact_size(248.0)
            .resizable(false)
            .frame(Frame::new().fill(p().ground).inner_margin(Margin { left: 8, right: 8, top: 0, bottom: 12 }))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                // The leo mark is the one living mark: it breathes (opacity only) while any agent works.
                let working = self.core.lock().threads.iter().any(|t| t.busy());
                let ink = if working { p().text.gamma_multiply(breathe(ui.ctx())) } else { p().text };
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
                let filter_id = egui::Id::new(FILTER);
                let rename_id = egui::Id::new(RENAME);
                let delete_id = egui::Id::new(DELETE);
                let mut filter = ui.data(|data| data.get_temp::<String>(filter_id)).unwrap_or_default();
                // The app shortcut can consume Escape before the sidebar draws.
                let escape = ui.input(|input| {
                    input.raw.events.iter().any(|event| match event {
                        egui::Event::Key { key: Key::Escape, pressed: true, repeat: false, modifiers, .. } => !modifiers.any(),
                        _ => false,
                    })
                });
                if escape && self.sidebar_wants_escape(ui.ctx()) {
                    ui.ctx().input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape));
                    if ui.data_mut(|data| data.remove_temp::<String>(delete_id)).is_none()
                        && ui.data_mut(|data| data.remove_temp::<(String, String)>(rename_id)).is_none()
                    {
                        filter.clear();
                    }
                }
                let edit = ui.add(egui::TextEdit::singleline(&mut filter)
                        .hint_text("Filter threads")
                        .background_color(p().tint)
                        .margin(Margin::symmetric(8, 4))
                        .desired_width(f32::INFINITY));
                if edit.changed() {
                    ui.data_mut(|data| data.remove::<(String, String)>(rename_id));
                }
                let (projects, threads): (Vec<Project>, Vec<Thread>) = {
                    let st = self.core.lock();
                    (st.projects.clone(), st.threads.iter().map(Thread::summary).collect())
                };
                let filtering = !filter.is_empty();
                let visible = matching_threads(&threads, &filter);
                ui.data_mut(|data| data.insert_temp(filter_id, filter));
                let collapsed_id = egui::Id::new(COLLAPSED);
                let mut collapsed = ui.data(|data| data.get_temp::<HashSet<String>>(collapsed_id)).unwrap_or_default();
                let limits = self.core.lock().codex_limits.clone();
                let footer = if limits.is_some() { 28.0 } else { 0.0 } + 46.0;
                egui::ScrollArea::vertical().max_height(ui.available_height() - footer).auto_shrink(false).show(ui, |ui| {
                    for (i, proj) in projects.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(8.0);
                        }
                        let selected_project = self.project.as_deref() == Some(&proj.id);
                        let folded = !filtering && collapsed.contains(&proj.id);
                        let (caret, label) = ui
                            .horizontal(|ui| {
                                ui.spacing_mut().interact_size.y = 16.0;
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.add_space(4.0);
                                let caret = ui.add(
                                    egui::Label::new(
                                        ico(if folded { icon::CARET_RIGHT } else { icon::CARET_DOWN }).size(12.0).color(p().faint),
                                    )
                                    .sense(Sense::click()),
                                );
                                let label = ui.add(
                                    egui::Label::new(RichText::new(&proj.name).size(12.0).color(if selected_project {
                                        p().muted
                                    } else {
                                        p().faint
                                    }))
                                    .truncate()
                                    .sense(Sense::click()),
                                );
                                (caret, label)
                            })
                            .inner;
                        if caret.clicked() && !collapsed.remove(&proj.id) {
                            collapsed.insert(proj.id.clone());
                        }
                        if label.clicked() {
                            self.select_project(proj.id.clone());
                        }
                        if folded {
                            continue;
                        }
                        let project_threads: Vec<_> = threads.iter().filter(|t| t.project == proj.id).collect();
                        if project_threads.is_empty() {
                            row(ui, false, 0.0, |ui| {
                                ui.label(RichText::new("No threads yet").color(p().faint));
                            });
                        }
                        let (archived, active): (Vec<_>, Vec<_>) =
                            project_threads.into_iter().filter(|t| visible.contains(t.id.as_str())).partition(|t| t.archived);
                        self.thread_group(ui, &active);
                        if !archived.is_empty() {
                            egui::CollapsingHeader::new(RichText::new(format!("Archived ({})", archived.len())).color(p().faint))
                                .id_salt((&proj.id, "archived", filtering))
                                .default_open(filtering)
                                .show(ui, |ui| self.thread_group(ui, &archived));
                        }
                    }
                });
                ui.data_mut(|data| data.insert_temp(collapsed_id, collapsed));
                if let Some(id) = ui.data(|data| data.get_temp::<String>(delete_id)) {
                    if let Some(t) = threads.iter().find(|t| t.id == id) {
                        let modal = egui::Modal::new(delete_id).show(ui.ctx(), |ui| {
                            ui.label(format!("Delete “{}”? This permanently clears its history and its workers.", t.title));
                            ui.horizontal(|ui| {
                                let cancel = ui.button("Cancel").clicked();
                                let delete = ui.button(RichText::new("Delete").color(p().danger)).clicked();
                                (cancel, delete)
                            })
                            .inner
                        });
                        let (cancel, delete) = modal.inner;
                        if delete {
                            self.core.delete(&id);
                            if self.thread.as_ref().is_some_and(|selected| self.core.lock().thread(selected).is_none()) {
                                self.thread = None;
                            }
                        }
                        if cancel || delete || modal.should_close() {
                            ui.data_mut(|data| data.remove::<String>(delete_id));
                        }
                    } else {
                        ui.data_mut(|data| data.remove::<String>(delete_id));
                    }
                }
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
                let (divider, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.0), Sense::hover());
                ui.painter().hline(divider.x_range(), divider.center().y, Stroke::new(1.0, p().line));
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

    fn thread_group(&mut self, ui: &mut Ui, threads: &[&Thread]) {
        for t in threads.iter().rev().filter(|t| t.parent.as_deref().is_none_or(|id| !threads.iter().any(|parent| parent.id == id))) {
            self.thread_row(ui, t, threads, 0);
        }
    }

    fn thread_row(&mut self, ui: &mut Ui, t: &Thread, all: &[&Thread], level: usize) {
        let selected = self.thread.as_deref() == Some(t.id.as_str());
        let indent = level as f32 * 16.0;
        let rename_id = egui::Id::new(RENAME);
        let edit_id = rename_id.with(&t.id);
        let mut draft = ui.data(|data| data.get_temp::<(String, String)>(rename_id)).filter(|(id, _)| id == &t.id).map(|(_, title)| title);
        let mut title_rect = None;
        let mut edit = None;
        let unread = !t.busy()
            && t.status != Status::Cancelled
            && !selected
            && t.turn > self.seen_turn.get(&t.id).copied().unwrap_or(t.turn);
        let word = match t.status {
            _ if t.archived => None,
            Status::Running => Some(("Working", p().agent)),
            Status::WaitingApproval => Some(("Needs you", p().agent)),
            Status::Failed => Some(("Failed", p().bad)),
            _ => None,
        };
        let color = if t.archived {
            p().faint
        } else if selected || unread {
            p().text
        } else {
            p().muted
        };
        let resp = row(ui, selected, indent, |ui| {
            if t.busy() {
                blot(ui, 10.0, if t.archived { p().faint } else { p().agent });
            } else {
                dot(ui, if t.archived { p().faint } else { status_color(t) });
            }
            if let Some((word, color)) = word {
                ui.label(RichText::new(word).size(12.0).color(color));
            }
            let emoji = t.name.split(' ').next().unwrap_or("");
            ui.label(RichText::new(emoji).size(16.0).color(if t.archived { p().faint } else { p().muted })).on_hover_text(&t.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(provider_logo(t.provider, 13.0).tint(if t.archived {
                    p().faint
                } else if t.provider == Provider::Codex {
                    if selected { p().muted } else { p().faint }
                } else {
                    Color32::WHITE
                }))
                .on_hover_text(t.provider.name());
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if let Some(title) = &mut draft {
                        edit = Some(ui.add(egui::TextEdit::singleline(title).id(edit_id).desired_width(f32::INFINITY).text_color(color)));
                    } else {
                        let title = RichText::new(&t.title).color(color);
                        let title = if unread { title.font(medium(egui::TextStyle::Body.resolve(ui.style()).size)) } else { title };
                        title_rect = Some(ui.add(egui::Label::new(title).truncate()).rect);
                    }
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
        if let Some((edit, title)) = edit.zip(draft) {
            if edit.lost_focus() {
                if ui.input(|input| input.key_pressed(Key::Enter)) {
                    self.core.rename(&t.id, &title);
                }
                ui.data_mut(|data| data.remove::<(String, String)>(rename_id));
            } else if edit.changed() {
                ui.data_mut(|data| data.insert_temp(rename_id, (t.id.clone(), title)));
            }
        }
        let mut rename =
            resp.double_clicked() && resp.interact_pointer_pos().is_some_and(|pos| title_rect.is_some_and(|rect| rect.contains(pos)));
        resp.context_menu(|ui| {
            menu_rows(ui);
            if ui.button("Rename").clicked() {
                rename = true;
                ui.close();
            }
            if ui.button(if t.archived { "Unarchive" } else { "Archive" }).clicked() {
                self.core.set_archived(&t.id, !t.archived);
                ui.close();
            }
            if ui.button("Delete").clicked() {
                ui.data_mut(|data| data.insert_temp(egui::Id::new(DELETE), t.id.clone()));
                ui.close();
            }
        });
        if rename {
            ui.data_mut(|data| data.insert_temp(rename_id, (t.id.clone(), t.title.clone())));
            ui.memory_mut(|memory| memory.request_focus(edit_id));
        }
        for c in all.iter().filter(|c| c.parent.as_deref() == Some(&t.id)) {
            self.thread_row(ui, c, all, level + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_keeps_ancestors_of_case_insensitive_worker_match() {
        let thread = |id: &str, parent: Option<&str>, title: &str| -> Thread {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "p", "parent": parent, "title": title,
                "provider": "codex", "model": "default", "status": "Idle"
            }))
            .unwrap()
        };
        let threads = [
            thread("root", None, "Parent"),
            thread("worker", Some("root"), "Worker"),
            thread("nested", Some("worker"), "Build API"),
            thread("sibling", Some("root"), "Research"),
        ];
        assert_eq!(matching_threads(&threads, "bUiLd"), HashSet::from(["root", "worker", "nested"]));
    }
}

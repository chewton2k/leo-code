use super::*;

fn side_draft_key(source: &str) -> String {
    format!("side:{source}")
}

fn side_edit_id(source: &str) -> egui::Id {
    composer::draft_id().with(side_draft_key(source))
}

fn side_default_choice(core: &Core) -> composer::Choice {
    crate::core::side_chat_defaults(&core.lock().settings)
}

impl App {
    pub(super) fn ask_in_side_chat(&mut self, ctx: &egui::Context, text: &str) {
        let Some(source) = self.thread.clone() else { return };
        if self.core.open_side_chat(&source).is_none() {
            self.toast_as(Tone::Warn, "Side chat needs a ready project folder and is unavailable during a PR fix.");
            return;
        }
        self.sync_side_draft();
        self.editor.tab = changes::RightTab::SideChat;
        self.set_panel(true);
        self.side_opened_at = Some(Instant::now());
        self.quote_in_side_chat(ctx, text);
    }

    pub(super) fn quote_in_side_chat(&mut self, ctx: &egui::Context, text: &str) {
        let Some(source) = self.thread.clone() else { return };
        composer::insert_cite(&mut self.side_draft, &mut self.side_pastes, text);
        self.side_focus_composer = true;
        composer::cursor_to_end(ctx, side_edit_id(&source), &self.side_draft);
        ctx.request_repaint();
    }

    pub(super) fn side_box_last(&self, ctx: &egui::Context) -> bool {
        self.show_changes && self.editor.tab == changes::RightTab::SideChat
            && self.thread.as_deref().is_some_and(|source| ctx.data(|d| d.get_temp::<String>(composer::draft_id())) == Some(side_draft_key(source)))
    }

    pub(super) fn add_to_side_chat(&mut self, ctx: &egui::Context, label: &str, full: String) {
        let Some(source) = self.thread.clone() else { return };
        let edit_id = side_edit_id(&source);
        let at = composer::cursor_in(ctx, edit_id, &self.side_draft);
        let at = composer::place_chip(&mut self.side_draft, &mut self.side_pastes, at, label, full);
        composer::cursor_to(ctx, edit_id, at);
        self.side_focus_composer = true;
    }

    pub(super) fn sync_side_draft(&mut self) {
        if self.side_draft_owner == self.thread {
            return;
        }
        let text = std::mem::take(&mut self.side_draft);
        let pastes = std::mem::take(&mut self.side_pastes);
        if let Some(old) = self.side_draft_owner.take()
            && !text.is_empty()
        {
            self.side_drafts.insert(old, (text, pastes));
        }
        if let Some(owner) = self.thread.clone() {
            (self.side_draft, self.side_pastes) = self.side_drafts.remove(&owner).unwrap_or_default();
            self.side_draft_owner = Some(owner);
        }
        self.side_choice = None;
        self.side_focused = None;
        self.side_md = Default::default();
    }

    pub(super) fn side_chat_send(&mut self) {
        self.sync_side_draft();
        if self.side_draft_held() {
            return;
        }
        self.settle_effort();
        if composer::PASTING.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return;
        }
        let Some(source) = self.thread.clone() else { return };
        composer::command_first(&mut self.side_draft, &self.side_pastes);
        let text = composer::expand_pastes(self.side_draft.trim(), &self.side_pastes);
        let owner = side_draft_key(&source);
        if text.is_empty() && !composer::has_images(Some(&owner)) {
            return;
        }
        let Some(side_id) = self.core.open_side_chat(&source) else {
            self.toast_as(Tone::Warn, "Side chat needs a ready project folder and is unavailable during a PR fix.");
            return;
        };
        if let Some(choice) = self.side_choice.take() {
            let st_thread = self.core.lock().thread(&side_id).map(|t| t.list_entry());
            if let Some(t) = st_thread
                && !self.apply_choice(&t, &choice)
            {
                self.toast_as(Tone::Warn, "That model cannot be used here. Pick another, then send.");
                return;
            }
        }
        let enabled = {
            let st = self.core.lock();
            st.thread(&side_id).is_some_and(|t| st.settings.prefs(t.provider).enabled)
        };
        if !enabled {
            self.toast_as(Tone::Warn, "Enable the provider in Settings before sending.");
            return;
        }
        if self.transcript_unloaded(&side_id) {
            return;
        }
        let images = composer::take_images(Some(&owner));
        self.core.send_with(&side_id, &text, images);
        self.desk.forget(&owner);
        self.side_draft.clear();
        self.side_pastes.clear();
        self.side_focus_composer = true;
    }

    fn side_draft_held(&mut self) -> bool {
        let Some(source) = &self.thread else { return false };
        self.desk.holds(&side_draft_key(source), &self.side_draft, &self.side_pastes)
    }

    pub(super) fn side_chat_steer(&mut self) {
        self.sync_side_draft();
        if self.side_draft_held() {
            return;
        }
        let Some(source) = self.thread.clone() else { return };
        let owner = side_draft_key(&source);
        if composer::has_images(Some(&owner)) || composer::PASTING.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            self.side_chat_send();
            return;
        }
        let text = composer::expand_pastes(self.side_draft.trim(), &self.side_pastes);
        if text.is_empty() {
            return;
        }
        let Some(side_id) = self.core.lock().side_chat(&source).map(|t| t.id.clone()) else {
            self.side_chat_send();
            return;
        };
        let enabled = {
            let st = self.core.lock();
            st.thread(&side_id).is_some_and(|t| st.settings.prefs(t.provider).enabled)
        };
        if !enabled {
            self.toast_as(Tone::Warn, "Enable the provider in Settings before sending.");
            return;
        }
        match self.core.steer(&side_id, &text) {
            Ok(()) => {
                self.desk.forget(&owner);
                self.side_draft.clear();
                self.side_pastes.clear();
                self.side_focus_composer = true;
            }
            Err(e) => self.toast_as(Tone::Bad, e),
        }
    }

    pub(super) fn side_chat_content(&mut self, ui: &mut Ui) {
        self.sync_side_draft();
        let ctx = ui.ctx().clone();
        let opened = *self.side_opened_at.get_or_insert_with(Instant::now);
        let progress = reveal(&ctx, opened, BASE);
        ui.set_opacity(progress);

        let Some(source_id) = self.thread.clone() else {
            Frame::new().inner_margin(Margin::symmetric(20, 24)).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(32.0);
                    ui.label(ico(icon::CHAT_CIRCLE_TEXT).size(24.0).color(p().faint));
                    ui.add_space(8.0);
                    ui.label(RichText::new("Side chat").font(medium(14.0)).color(p().text));
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new("Open a project thread to start a side chat.").color(p().muted)).wrap());
                });
            });
            return;
        };

        let source_info = {
            let st = self.core.lock();
            st.thread(&source_id).map(|t| {
                let side_id = st.side_chat(&source_id).map(|s| s.id.clone());
                (t.title.clone(), t.project.clone(), t.worktree_pending, side_id)
            })
        };
        let Some((source_title, project, worktree_pending, side_id)) = source_info else { return };

        if let Some(id) = side_id.as_deref() {
            self.load_transcript(&ctx, id);
        }
        {
            let mut st = self.core.lock();
            match side_id.as_deref().and_then(|id| st.threads.iter_mut().find(|t| t.id == id)) {
                Some(t) if !matches!(&self.side_focused, Some((rev, f)) if f.id == t.id && *rev == t.rev && f.loaded == t.loaded) => {
                    match &mut self.side_focused {
                        Some((rev, f)) => {
                            t.copy_into(f);
                            *rev = t.rev;
                        }
                        None => self.side_focused = Some((t.rev, t.clone())),
                    }
                }
                None => self.side_focused = None,
                _ => {}
            }
        }

        let last_answer = self.side_focused.as_ref().and_then(|(_, t)| {
            t.items.iter().rev().find(|i| i.kind == Kind::Assistant && !i.text.trim().is_empty()).map(|i| i.text.clone())
        });
        let has_side = side_id.is_some();
        let mut add_to_chat = false;
        let mut trash = false;

        Frame::new().inner_margin(Margin { left: 16, right: 16, top: 4, bottom: 8 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.set_min_height(28.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let trash_btn = ui
                        .add_enabled(has_side, egui::Button::new(ico(icon::TRASH).size(14.0).color(p().muted)).frame_when_inactive(false).min_size(egui::vec2(26.0, 26.0)))
                        .on_hover_text("Delete side chat")
                        .on_disabled_hover_text("Nothing to delete yet");
                    trash_btn.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, has_side, "Delete side chat"));
                    self.hot.insert("side-chat-trash", trash_btn.rect);
                    trash = trash_btn.clicked();

                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let title = format!("About: {source_title}");
                        ui.add(egui::Label::new(RichText::new(&title).size(12.0).color(p().faint)).truncate())
                            .on_hover_text(title);
                    });
                });
            });
        });
        ui.separator();

        if trash {
            self.core.trash_side_chat(&source_id);
            let owner = side_draft_key(&source_id);
            composer::take_images(Some(&owner));
            self.desk.forget(&owner);
            self.side_draft.clear();
            self.side_pastes.clear();
            self.side_focused = None;
            self.side_md = Default::default();
            self.side_choice = None;
            ctx.request_repaint();
            return;
        }
        if project.is_empty() || worktree_pending {
            Frame::new().inner_margin(Margin::symmetric(20, 24)).show(ui, |ui| {
                let msg = if project.is_empty() {
                    "Side chat is not available for captain threads without a project."
                } else {
                    "Waiting for the thread's worktree to finish preparing."
                };
                ui.add(egui::Label::new(RichText::new(msg).color(p().muted)).wrap());
            });
            return;
        }

        let side_focused = self.side_focused.take();
        let side_thread = side_focused.as_ref().map(|(_, t)| t);

        egui::Panel::bottom("side-chat-composer")
            .frame(Frame::new().inner_margin(Margin { left: 14, right: 14, top: 8, bottom: 16 }))
            .show_separator_line(false)
            .show(ui, |ui| {
                self.side_chat_composer(ui, &source_id, side_thread);
            });

        let scroll_salt = ("side-transcript", side_id.as_deref().unwrap_or(source_id.as_str()));
        let (scroll, _) = super::thread::page_scroll(ui, scroll_salt, true, |ui| {
            Frame::new().inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match side_thread {
                    Some(t) if !t.loaded => {
                        thread::transcript_loading(ui, ui.id().with(("side-transcript-loading", &t.id)), false);
                    }
                    Some(t) if !t.items.is_empty() || t.busy() => {
                        std::mem::swap(&mut self.md, &mut self.side_md);
                        let saved_step = self.prompt_step.take();
                        self.in_side_chat = true;
                        self.transcript(ui, t);
                        self.in_side_chat = false;
                        self.prompt_step = saved_step;
                        std::mem::swap(&mut self.md, &mut self.side_md);
                        if let Some(answer) = last_answer.as_deref().filter(|_| !t.busy()) {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                let add = ui.button((ico(icon::ARROW_BEND_UP_LEFT), "Add to thread")).on_hover_text("Cite the last answer in the main composer");
                                self.hot.insert("side-chat-add", add.rect);
                                add_to_chat = add.clicked();
                                if ui.button((ico(icon::COPY), "Copy")).clicked() {
                                    ui.ctx().copy_text(answer.to_owned());
                                }
                            });
                        }
                    }
                    _ => {
                        ui.add_space(20.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new("Ask about this thread without adding to it.")
                                    .font(writing(14.0))
                                    .color(p().muted),
                            )
                            .wrap(),
                        );
                    }
                }
                ui.add_space(8.0);
            });
        });

        if add_to_chat && let Some(answer) = last_answer {
            self.quote(&ctx, &answer);
        }

        if let Some(t) = side_thread {
            if let Some((shift, shifted)) = ui.data_mut(|d| d.remove_temp::<(f32, bool)>(egui::Id::new(("transcript-scroll-shift", &t.id)))) {
                let mut state = scroll.state;
                state.offset.y += shift;
                state.store(&ctx, scroll.id);
                if shifted {
                    ctx.request_discard("side chat rows above the view changed height");
                }
                ctx.request_repaint();
            }
            let viewport = scroll.inner_rect;
            let stuck = scroll.content_size.y - viewport.height() - scroll.state.offset.y <= 0.5;
            ui.data_mut(|d| d.insert_temp(egui::Id::new(("transcript-stuck-to-end", &t.id)), stuck));
        }

        self.side_focused = side_focused;
    }

    fn side_chat_composer(&mut self, ui: &mut Ui, source_id: &str, t: Option<&Thread>) {
        if let Some(t) = t.filter(|t| t.status == Status::WaitingApproval)
            && let Some((item, asked)) = composer::pending_question(t)
        {
            self.question_composer(ui, t, t, item, &asked, false);
            return;
        }
        let busy = t.is_some_and(|t| t.busy());
        if let Some(t) = t {
            self.side_failure_banner(ui, t);
        }
        let owner = side_draft_key(source_id);
        let edit_id = side_edit_id(source_id);
        let (root, provider) = {
            let st = self.core.lock();
            match t.or_else(|| st.thread(source_id)) {
                Some(th) => (thread_dir(&st, th), th.provider),
                None => (String::new(), self.provider),
            }
        };
        let skills = self.side_draft.contains('/').then(|| {
            let ctx = ui.ctx().clone();
            crate::skills::known(&root, provider, move || ctx.request_repaint())
        });
        let names = skills.iter().flat_map(|list| list.iter()).map(|skill| skill.name.as_str()).collect();
        let (enter_sends, steer_mid_turn) = {
            let st = self.core.lock();
            self.spell.on = st.settings.check_spelling;
            (st.settings.send_on_enter, st.settings.steer_mid_turn)
        };
        let mut choice = t.map(|t| self.thread_choice(t)).unwrap_or_else(|| {
            self.side_choice.clone().unwrap_or_else(|| side_default_choice(&self.core))
        });
        let shown_choice = choice.clone();

        Frame::new()
            .fill(p().raised)
            .stroke(Stroke::new(1.0, p().line))
            .shadow(lift())
            .corner_radius(14)
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                if self.side_focus_composer && !ui.memory(|m| m.top_modal_layer().is_some()) {
                    ui.memory_mut(|m| m.request_focus(edit_id));
                    self.side_focus_composer = false;
                }
                let focused = ui.memory(|m| m.has_focus(edit_id));
                if focused {
                    ui.data_mut(|d| d.insert_temp(composer::draft_id(), owner.clone()));
                }
                let composing = composer::ime_composing_for(ui, edit_id);
                let ultracode = t.is_some_and(|t| crate::options::ultracode(&self.core.lock().picks_for(t)));
                if focused && !composing && self.side_draft.is_empty()
                    && let Some(next) = self.think(ui.ctx(), edit_id, busy, ultracode, &choice)
                {
                    self.pick_effort(t, next, &mut choice);
                }
                let plain_enter_sends = (busy || enter_sends)
                    && !composing
                    && focused
                    && ui.input_mut(|input| composer::consume_bare(input, Key::Enter));
                let cmd_enter_sends = focused
                    && ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::Enter)));

                let secret = self.desk.secret_row(ui, &owner, edit_id, &mut self.side_draft, &mut self.side_pastes, self.escape_text_edit);
                if !secret {
                    self.desk.opened(ui, &owner, &self.side_draft, &self.side_pastes);
                }
                let files = composer::take_pasted(&owner);
                if !files.is_empty() {
                    self.attach_to_side(ui.ctx(), &owner, &root, edit_id, files);
                }
                self.draft_images_for(ui, &owner, edit_id);

                if focused {
                    ui.input_mut(|i| {
                        for event in &mut i.events {
                            if let egui::Event::Paste(text) = event
                                && (text.chars().count() > 2000 || text.lines().count() > 40)
                            {
                                let chip = composer::paste_chip(text, &self.side_pastes);
                                self.side_pastes.insert(chip.clone(), std::mem::replace(text, chip));
                            }
                        }
                    });
                }

                composer::handle_chip_keys(ui, edit_id, &mut self.side_draft, &mut self.side_pastes, composing);
                let (pastes, spell) = (&self.side_pastes, &self.spell);
                let after_cursor = focused.then(|| super::spelling::after_cursor(ui.ctx(), edit_id, &self.side_draft));
                let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, width: f32| {
                    let mut job = composer::draft_layout(buf.as_str(), pastes, &names, false, p().text, width);
                    spell.underline(&mut job, pastes, after_cursor);
                    job.keep_trailing_whitespace = true;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let edit = egui::TextEdit::multiline(&mut self.side_draft)
                    .id(edit_id)
                    .hint_text(RichText::new("Ask a follow-up…").font(writing(15.0)).color(p().faint))
                    .font(writing(15.0))
                    .layouter(&mut layouter)
                    .desired_rows(2)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                let edited = egui::ScrollArea::vertical().id_salt(("side-draft", source_id)).max_height(132.0).min_scrolled_height(0.0).show(ui, |ui| edit.show(ui)).inner;
                self.hot.insert("side-chat-input", edited.response.response.rect);
                if self.spell.menu(ui, edit_id, &edited, &mut self.side_draft, &self.side_pastes) {
                    self.side_focus_composer = true;
                }
                self.spell.check(ui.ctx(), edit_id, &self.side_draft, &self.side_pastes, composing);

                let has_images = composer::has_images(Some(&owner));
                let has_draft = !secret && (!self.side_draft.trim().is_empty() || has_images);
                let why = if secret { super::drafts::CHOOSE_FIRST } else { "Write a message to send" };
                let narrow = ui.available_width() < 250.0;
                let approve = t.map_or(Approve::Everywhere, |t| Approve::Thread(&t.id));
                if narrow {
                    ui.horizontal(|ui| {
                        self.pick_for(ui, &mut choice, approve);
                        self.effort_note_ui(ui, edit_id);
                    });
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(28.0);
                    let attach = ui
                        .add(egui::Button::new(ico(icon::PAPERCLIP).color(p().muted)).frame_when_inactive(false).min_size(egui::vec2(28.0, 28.0)))
                        .on_hover_text("Attach files or images");
                    attach.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Attach files or images"));
                    if attach.clicked()
                        && let Some(paths) = rfd::FileDialog::new().set_title("Attach files or images").pick_files()
                    {
                        self.attach_to_side(ui.ctx(), &owner, &root, edit_id, paths);
                        self.side_focus_composer = true;
                        ui.ctx().request_repaint();
                    }
                    if !narrow {
                        self.pick_for(ui, &mut choice, approve);
                        self.effort_note_ui(ui, edit_id);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if let Some(t) = t.filter(|t| t.busy()) {
                            let stopping = t.status == Status::Stopping;
                            let label = if stopping { "Stopping…" } else { "Stop" };
                            let stop = icon_button(ui, icon::STOP, label, false, !stopping).on_hover_text(label);
                            if stop.clicked() {
                                self.core.stop_only(&t.id);
                            }
                            let send = icon_button(ui, icon::ARROW_UP, "Queue", true, has_draft)
                                .on_hover_text("Queue for after this turn")
                                .on_disabled_hover_text(why);
                            self.hot.insert("side-chat-send", send.rect);
                            if send.clicked() {
                                self.side_chat_send();
                            }
                        } else {
                            let blocked = t.is_some_and(|t| !t.loaded);
                            let send = icon_button(ui, icon::ARROW_UP, "Send", true, has_draft && !blocked)
                                .on_hover_text("Send")
                                .on_disabled_hover_text(if blocked { "Loading this thread…" } else { why });
                            self.hot.insert("side-chat-send", send.rect);
                            if send.clicked() {
                                self.side_chat_send();
                            }
                        }
                    });
                });

                if plain_enter_sends || cmd_enter_sends {
                    if busy && steer_mid_turn && !self.side_draft.trim_start().starts_with('/') {
                        self.side_chat_steer();
                    } else {
                        self.side_chat_send();
                    }
                }
            });

        if let Some(t) = t {
            self.keep_choice(t, &shown_choice, &choice);
        } else {
            self.side_choice = Some(choice);
        }
    }

    fn side_failure_banner(&self, ui: &mut Ui, t: &Thread) {
        if t.status != Status::Failed {
            return;
        }
        let Some(notice) = t.items.iter().rev().find(|item| item.kind == Kind::Notice) else { return };
        card(p().raised).outer_margin(Margin { bottom: 8, ..Default::default() }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(ico(icon::WARNING_CIRCLE).color(p().bad));
                ui.add(egui::Label::new(RichText::new(&notice.text).size(12.5).color(p().text)).wrap());
            });
            if let Some((text, attached)) = crate::core::unfinished_request(t)
                && ui.small_button("Retry").clicked()
            {
                self.core.send_with(&t.id, &text, attached.iter().map(PathBuf::from).collect());
            }
        });
    }
}

use super::*;

impl App {
    /// The focused thread's own directory (an isolated worker's worktree), else the project path.
    pub(super) fn git_dir(&self) -> Option<String> {
        let st = self.core.lock();
        if let Some(id) = &self.thread {
            let t = st.thread(id)?;
            return (!t.worktree_pending).then(|| thread_dir(&st, t)).filter(|dir| !dir.is_empty());
        }
        self.project.as_ref().and_then(|id| st.project(id)).map(|p| p.path.clone())
    }

    pub(super) fn update_git(&mut self, ctx: &egui::Context) {
        let path = self.git_dir();
        if path != self.git_project || self.thread != self.git_thread {
            let previous = notes_id(&self.git_project, &self.git_thread).with("commit");
            let next = notes_id(&path, &self.thread).with("commit");
            ctx.data_mut(|data| {
                if !self.commit_msg.is_empty() {
                    data.insert_temp(previous, std::mem::take(&mut self.commit_msg));
                }
                self.commit_msg = data.remove_temp::<String>(next).unwrap_or_default();
            });
            self.git_project = path;
            self.git_thread = self.thread.clone();
            self.changes = None;
            self.changes_at = None;
            self.changes_job = None;
        }
        if let Some((path, result)) =
            self.changes_job.as_ref().and_then(|(path, slot)| slot.lock().unwrap().take().map(|result| (path, result)))
        {
            if self.git_project.as_ref() == Some(path) && self.changes_at.is_some() {
                self.changes = Some(result);
            }
            self.changes_job = None;
        }
        if let Some((path, owner, message, mut result)) =
            self.git_job.as_ref().and_then(|(path, owner, msg, slot)| slot.lock().unwrap().take().map(|result| (path, *owner, msg, result)))
        {
            if let (Err(error), Some(message)) = (&mut result, message) {
                let mut restore = |draft: &mut String| {
                    if draft.is_empty() {
                        draft.clone_from(message);
                    } else {
                        error.push_str(&format!("\nUncommitted message: {message}"));
                    }
                };
                if owner == notes_id(&self.git_project, &self.git_thread) {
                    restore(&mut self.commit_msg);
                } else {
                    ctx.data_mut(|d| restore(d.get_temp_mut_or_default::<String>(owner.with("commit"))));
                }
            }
            if self.git_project.as_ref() == Some(path) {
                self.changes_at = None;
            }
            self.git_note = Some((owner, result));
            self.git_job = None;
        }

        // Polling git spawns several processes; skip it while the window is in the background. A refresh is
        // already due when focus returns.
        let focused = ctx.input(|i| i.viewport().focused != Some(false));
        if focused && self.show_changes && !self.show_settings && self.git_project.is_some() && self.changes_job.is_none() && self.git_job.is_none() {
            let interval = Duration::from_secs(2);
            let delay = self.changes_at.map_or(Duration::ZERO, |at| interval.saturating_sub(at.elapsed()));
            if delay.is_zero() {
                self.refresh_changes(ctx);
            } else {
                ctx.request_repaint_after(delay);
            }
        }
    }

    fn refresh_changes(&mut self, ctx: &egui::Context) {
        if self.changes_job.is_none()
            && self.git_job.is_none()
            && let Some(path) = self.git_project.clone()
        {
            self.changes_at = Some(Instant::now());
            let (cwd, thread, core) = (path.clone(), self.git_thread.clone(), self.core.clone());
            self.changes_job = Some((path, spawn_job(ctx, move || {
                if let Some(id) = thread {
                    core.ensure_loaded(&id);
                    let (trees, base, paths) = {
                        let st = core.lock();
                        let t = st.thread(&id).ok_or("The thread is gone")?;
                        let base = t.items.iter().find_map(|i| i.snapshot.clone());
                        (t.change_trees.clone(), base, t.touched_paths.clone())
                    };
                    return crate::git::thread_changes(&cwd, &trees, base.as_deref(), &paths);
                }
                let files = crate::git::changes(&cwd)?;
                let committable = files.iter().flat_map(|f| std::iter::once(f.path.clone()).chain(f.renamed_from.clone())).collect();
                Ok(crate::git::ChangeView { files, committable })
            })));
        }
    }

    fn start_git_action(&mut self, ctx: &egui::Context, message: Option<String>, paths: Vec<String>) {
        if self.git_job.is_none()
            && let Some(path) = self.git_project.clone()
        {
            let cwd = path.clone();
            if message.is_some() {
                self.commit_msg.clear();
            }
            self.git_note = None;
            let commit = message.clone();
            // Discard a refresh that started before this Git action.
            self.changes_at = None;
            self.git_job = Some((
                path,
                notes_id(&self.git_project, &self.git_thread),
                message,
                spawn_job(ctx, move || match commit {
                    Some(message) => crate::git::commit(&cwd, &message, &paths),
                    None => crate::git::create_pr(&cwd),
                }),
            ));
        }
    }

    pub(super) fn changes_panel(&mut self, ui: &mut Ui) {
        ResizePanel::Changes.show(ui, self.core.clone(), Frame::new().fill(p().ground), |ui| self.changes_content(ui));
    }

    pub(super) fn changes_overlay(&mut self, ctx: &egui::Context, bottom: f32) {
        let mut bounds = ctx.content_rect();
        bounds.min.y += 52.0;
        bounds.max.y = bottom;
        let size = egui::vec2(340.0, bounds.height().max(0.0));
        egui::Area::new(egui::Id::new("changes-overlay"))
            .order(egui::Order::Foreground)
            .constrain_to(bounds)
            .anchor(egui::Align2::RIGHT_TOP, egui::Vec2::ZERO)
            .default_size(size)
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                Frame::new().fill(p().raised).shadow(lift()).show(ui, |ui| self.changes_content(ui));
            });
    }

    fn changes_content(&mut self, ui: &mut Ui) {
        let changes = self.changes.take();
        let (files, committable) = match &changes {
            Some(Ok(view)) => (view.files.as_slice(), view.committable.as_slice()),
            _ => (&[][..], &[][..]),
        };
        let store = notes_id(&self.git_project, &self.git_thread);
        if matches!(changes, Some(Ok(_))) {
            ui.data_mut(|d| d.get_temp_mut_or_default::<Vec<DiffNote>>(store).retain(|c| c.still_in(files)));
        }
        let mut groups: Vec<(&str, Vec<&FileChange>)> = vec![];
        for f in files {
            let dir = f.path.rfind('/').map_or("", |i| &f.path[..i]);
            match groups.iter_mut().find(|g| g.0 == dir) {
                Some(g) => g.1.push(f),
                None => groups.push((dir, vec![f])),
            }
        }
        Frame::new().inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let refresh = egui::Button::new(ico(icon::ARROW_CLOCKWISE).color(p().muted)).frame(false);
                let refresh = ui.add_enabled(self.changes_job.is_none() && self.git_job.is_none(), refresh);
                refresh.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, refresh.enabled(), "Refresh changes"));
                if refresh.on_hover_text("Refresh changes").on_disabled_hover_text("Waiting for Git").clicked() {
                    self.refresh_changes(ui.ctx());
                }
                let folders = || groups.iter().map(|g| g.0).filter(|dir| !dir.is_empty());
                if folders().next().is_some() {
                    let all = folders().all(|dir| folded(ui, store, dir));
                    let (glyph, tip) = if all { (icon::ARROWS_OUT_LINE_VERTICAL, "Expand all") } else { (icon::ARROWS_IN_LINE_VERTICAL, "Collapse all") };
                    let toggle = ui.add(egui::Button::new(ico(glyph).color(p().muted)).frame(false));
                    toggle.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
                    if toggle.on_hover_text(tip).clicked() {
                        folders().for_each(|dir| {
                            ui.data_mut(|d| d.insert_temp(store.with(("folder", dir)), !all));
                        });
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(RichText::new("Changes").font(medium(14.0)).color(p().text));
                    let branch = self.focused.as_ref().and_then(|(_, t)| t.cwd.as_deref()).and_then(|c| std::path::Path::new(c).file_name());
                    let counts = matches!(changes, Some(Ok(_))).then(|| {
                        let (added, removed) = (files.iter().map(|f| f.added).sum::<usize>(), files.iter().map(|f| f.removed).sum::<usize>());
                        let count = files.len();
                        (format!("{count} file{} · +{added} −{removed}", if count == 1 { "" } else { "s" }), format!("+{added} −{removed}"))
                    });
                    // The counts outrank the branch, and a short form replaces them before they could elide.
                    let (gap, room) = (ui.spacing().item_spacing.x, ui.available_width());
                    let wide = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), mono(12.0), p().faint).size().x + gap;
                    let branch = branch.map(|name| format!("leo/{}", name.to_string_lossy()));
                    let full = counts.as_ref().map_or(0.0, |c| wide(&c.0));
                    let branch = branch.filter(|b| wide(b) + full <= room);
                    if let Some(name) = &branch {
                        ui.add(egui::Label::new(tag(name)).truncate());
                    }
                    if let Some((full_text, short)) = &counts {
                        ui.add(egui::Label::new(tag(if branch.is_none() && full > room { short } else { full_text })).truncate());
                    }
                });
            });
        });
        if self.git_project.is_some() && self.git_thread == self.thread {
            let focused = self.focused.take();
            let thread = focused.as_ref().map(|(_, t)| t).filter(|t| {
                Some(&t.id) == self.thread.as_ref() && t.loaded && !t.archived && !t.is_worker() && !t.worktree_pending
            });
            let history = thread.is_some_and(|t| self.review_tools(ui, t, store));
            self.focused = focused;
            if history {
                self.changes = changes;
                return;
            }
        }
        self.changes_footer(ui, files, committable);

        egui::ScrollArea::vertical().min_scrolled_height(0.0).auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if files.is_empty() {
                let (text, color) = match &changes {
                    Some(Err(e)) => (e.as_str(), p().muted),
                    None if self.git_project.is_none() && self.git_thread.is_some() => ("Worktree unavailable", p().muted),
                    None if self.changes_job.is_some() => ("Checking for changes…", p().faint),
                    _ if self.git_thread.is_some() => ("No changes in this thread", p().faint),
                    _ => ("No changes", p().faint),
                };
                Frame::new().inner_margin(16).show(ui, |ui| ui.add(egui::Label::new(RichText::new(text).color(color)).wrap()));
            }
            for (dir, group) in &groups {
                let open = dir.is_empty() || !folded(ui, store, dir);
                if !dir.is_empty() {
                    let resp = row(ui, dir, false, 8.0, |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(tag(&group.len().to_string()));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.label(ico(if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }).color(p().faint));
                                ui.add(egui::Label::new(RichText::new(*dir).color(p().muted)).truncate().show_tooltip_when_elided(false))
                                    .on_hover_text(*dir);
                            });
                        });
                    });
                    if resp.clicked() {
                        ui.data_mut(|d| d.insert_temp(store.with(("folder", *dir)), open));
                    }
                }
                if !open {
                    continue;
                }
                for f in group {
                    let key = format!("diff:{store:?}:{}", f.path);
                    let resp = row(ui, &f.path, false, if dir.is_empty() { 8.0 } else { 24.0 }, |ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if f.removed > 0 {
                                ui.label(tag(&format!("−{}", f.removed)));
                            }
                            if f.added > 0 {
                                ui.label(tag(&format!("+{}", f.added)));
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let color = match f.status {
                                    'A' => p().good,
                                    'D' => p().bad,
                                    _ => p().muted,
                                };
                                ui.label(RichText::new(f.status.to_string()).font(mono(12.0)).color(color));
                                let filename = &f.path[f.path.rfind('/').map_or(0, |i| i + 1)..];
                                ui.add(egui::Label::new(RichText::new(filename).color(p().text)).truncate().show_tooltip_when_elided(false))
                                    .on_hover_text(&f.path);
                            });
                        });
                    });
                    let root = self.git_dir();
                    resp.context_menu(|ui| {
                        menu_rows(ui);
                        if ui.button("Copy path").clicked() {
                            ui.ctx().copy_text(f.path.clone());
                            ui.close();
                        }
                        if let Some(root) = &root
                            && ui.button("Show in Finder").clicked()
                        {
                            let path = format!("{root}/{}", f.path);
                            std::thread::spawn(move || {
                                let _ = std::process::Command::new("open").arg("-R").arg(path).status();
                            });
                            ui.close();
                        }
                    });
                    if resp.clicked() && !self.expanded.remove(&key) {
                        self.expanded.insert(key.clone());
                    }
                    if self.expanded.contains(&key) {
                        file_diff(ui, f, store);
                    }
                }
            }
        });
        self.changes = changes;
    }

    fn review_tools(&mut self, ui: &mut Ui, t: &Thread, store: egui::Id) -> bool {
        let open = store.with("checkpoints");
        let mut expanded = ui.data(|d| d.get_temp::<bool>(open)).unwrap_or(false);
        let (enabled, available) = {
            let st = self.core.lock();
            let Some(current) = st.thread(&t.id).filter(|t| !t.archived && !t.worktree_pending) else { return false };
            (st.settings.prefs(current.provider).enabled, self.git_job.is_none() && !current.busy())
        };
        Frame::new().inner_margin(Margin::symmetric(16, 4)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut expanded, false, "Files");
                let checkpoints = ui.selectable_value(&mut expanded, true, "Checkpoints");
                self.hot.insert("checkpoints", checkpoints.rect);
                ui.data_mut(|d| d.insert_temp(open, expanded));
                let review = ui.add_enabled(available && enabled, egui::Button::new(("Review", ico(icon::CARET_DOWN).color(p().faint))).frame(false))
                    .on_disabled_hover_text(if enabled { "Wait for the current operation to finish" } else { "Enable this provider in Settings" });
                egui::Popup::menu(&review).show(|ui| {
                    let last = crate::core::last_request(&t.items).is_some_and(|i| i.snapshot.is_some());
                    for (label, scope) in [("Uncommitted changes", ""), ("Last turn", "last"), ("Current branch", "branch")] {
                        if ui.add_enabled(enabled && available && (scope != "last" || last), egui::Button::new(label))
                            .on_disabled_hover_text("No checkpoint for the last turn").clicked()
                        {
                            self.core.review(&t.id, scope);
                            ui.close();
                        }
                    }
                });
            });
            if !expanded {
                return;
            }
            ui.add_space(10.0);
            let snapshots = checkpoints(&t.items);
            if snapshots.is_empty() {
                ui.label(tag("No saved checkpoints in this thread"));
                return;
            }
            let can_restore = available && self.core.can_undo(&t.id);
            let hint = if can_restore {
                "Undo affects all files in this folder, including edits made outside this thread."
            } else {
                "Wait for work in this folder to finish before restoring files."
            };
            ui.add(egui::Label::new(RichText::new(hint).size(12.0).color(p().muted)).wrap());
            let selection = open.with("selection");
            let mut selected = ui.data(|d| d.get_temp::<String>(selection));
            egui::ScrollArea::vertical().id_salt(open).max_height(128.0).show_rows(ui, 32.0, snapshots.len(), |ui, range| {
                for index in range {
                    let item = snapshots[index];
                    let title = item.text.trim().lines().next().unwrap_or("Image attachment");
                    let label = format!("{}  {}", snapshots.len() - index, title.chars().take(120).collect::<String>());
                    let current = selected.as_ref() == Some(&item.id);
                    let response = row(ui, &label, current, 0.0, |ui| {
                        ui.add(egui::Label::new(label.as_str()).truncate());
                    }).on_hover_text(label.as_str());
                    if index == 0 {
                        self.hot.insert("checkpoint-first", response.rect);
                    }
                    if response.clicked() {
                        selected = Some(item.id.clone());
                        ui.data_mut(|d| d.insert_temp(selection, item.id.clone()));
                    }
                }
            });
            if let Some(index) = snapshots.iter().position(|i| Some(&i.id) == selected.as_ref()) {
                let item = snapshots[index];
                ui.add_space(8.0);
                ui.label(tag(&format!("Before prompt {}", snapshots.len() - index)));
                ui.add_enabled_ui(can_restore, |ui| {
                    ui.horizontal_wrapped(|ui| self.user_actions(ui, t, item, true));
                });
            }
        });
        expanded
    }

    fn changes_footer(&mut self, ui: &mut Ui, files: &[FileChange], committable: &[String]) {
        let available = ui.available_rect_before_wrap();
        let margin = Margin::symmetric(16, 12);
        #[allow(deprecated)]
        let footer = egui::Panel::bottom("changes-footer").show_separator_line(false).frame(Frame::new().inner_margin(margin)).show_inside(
            ui,
            |ui| {
                ui.set_max_height((available.height() - margin.sum().y - ui.spacing().interact_size.y).max(0.0));
                let r = ui.max_rect();
                ui.painter().hline(available.x_range(), r.top() - f32::from(margin.top), Stroke::new(1.0, p().line));
                ui.add(
                    egui::TextEdit::singleline(&mut self.commit_msg)
                        .id(notes_id(&self.git_project, &self.git_thread).with("commit-edit"))
                        .hint_text(RichText::new("Commit message").color(p().muted))
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(12, 8)),
                );
                let store = notes_id(&self.git_project, &self.git_thread);
                let notes = ui.data(|d| d.get_temp::<Vec<DiffNote>>(store)).unwrap_or_default();
                let (other, enabled) = {
                    let st = self.core.lock();
                    let other = self.thread.as_ref().and_then(|id| st.thread(id)).map_or_else(|| st.settings.provider(), |t| t.provider);
                    (other, st.settings.prefs(other).enabled)
                };
                if !notes.is_empty() {
                    let label = format!("Send {} comment{}", notes.len(), if notes.len() == 1 { "" } else { "s" });
                    let send = ui.add(primary_button(&label).min_size(egui::vec2(ui.available_width(), 28.0)));
                    self.hot.insert("send-comments", send.rect);
                    if send.clicked() {
                        let list: Vec<String> =
                            notes.iter().map(|c| format!("- {}:{} `{}`: {}", c.path, c.line, c.text, c.note)).collect();
                        let text = format!(
                            "Review comments on the current diff:\n\n{}\n\nAddress each one, then summarize what you changed.",
                            list.join("\n")
                        );
                        if self.send_to_focused_or_new(&text, other, true) {
                            ui.data_mut(|d| d.remove::<Vec<DiffNote>>(store));
                        }
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    let idle = self.git_job.is_none() && self.git_project.is_some();
                    let pending = self.git_job.as_ref().filter(|(_, owner, ..)| *owner == store).map(|(_, _, msg, _)| msg.is_some());
                    let committing = pending == Some(true);
                    let label = if committing {
                        "Committing…".into()
                    } else {
                        format!("Commit {} file{}", committable.len(), if committable.len() == 1 { "" } else { "s" })
                    };
                    let commit = ui.add_enabled(idle && !committable.is_empty() && !self.commit_msg.trim().is_empty(), primary_button(&label))
                        .on_disabled_hover_text(if !idle {
                            "Waiting for Git"
                        } else if committable.is_empty() {
                            "No changes to commit"
                        } else {
                            "Write a commit message first"
                        });
                    self.hot.insert("commit", commit.rect);
                    if commit.clicked() {
                        self.start_git_action(ui.ctx(), Some(self.commit_msg.clone()), committable.to_vec());
                    }
                    let label = if pending == Some(false) { "Creating PR…" } else { "Create PR" };
                    let pr = egui::Button::new((ico(icon::GIT_PULL_REQUEST).color(p().muted), label));
                    if ui.add_enabled(idle, pr).clicked() {
                        self.start_git_action(ui.ctx(), None, vec![]);
                    }
                });
                let label = format!("Review with {}", if other == Provider::Codex { "Codex" } else { "Claude" });
                let review = ui.add_enabled(
                    !files.is_empty() && enabled,
                    egui::Button::new((provider_logo(other, 14.0), label)).min_size(egui::vec2(ui.available_width(), 28.0)),
                ).on_disabled_hover_text(if enabled { "No changes to review" } else { "Enable this provider in Settings" });
                self.hot.insert("review", review.rect);
                if review.clicked() {
                    let prompt = {
                        let st = self.core.lock();
                        if let Some(t) = self.git_thread.as_ref().and_then(|id| st.thread(id)) {
                            let base = t.items.iter().find_map(|i| i.snapshot.as_deref()).unwrap_or("HEAD");
                            let base = base.split('@').next().unwrap_or("HEAD");
                            let mut by_tree = std::collections::BTreeMap::new();
                            for f in files {
                                let trees = t.change_trees.get(&f.path).map_or((base, ""), |(a, b)| (a.as_str(), b.as_str()));
                                by_tree.entry(trees).or_insert_with(Vec::new).push(&f.path);
                            }
                            let paths = by_tree.into_iter().map(|((before, after), paths)| {
                                format!("- Compare {before} {after} with `git diff --no-renames`, limited to these literal paths: {paths:?}")
                            }).collect::<Vec<_>>().join("\n");
                            format!("Review the following changes for this thread. List concrete bugs, risky changes and missing tests, most severe first, with file:line. Do not edit files.\n{paths}")
                        } else {
                            REVIEW_PROMPT.to_owned()
                        }
                    };
                    self.send_to_focused_or_new(&prompt, other, false);
                }
                if let Some((owner, note)) = &self.git_note
                    && *owner == store
                {
                    let (text, color) = match note {
                        Ok(t) => (t.as_str(), p().muted),
                        Err(e) => (e.as_str(), p().danger),
                    };
                    egui::ScrollArea::vertical().max_height(88.0).min_scrolled_height(0.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).selectable(true).wrap());
                    });
                }
            },
        );
        if (footer.response.rect.bottom() - available.bottom()).abs() > 0.5 {
            ui.ctx().request_discard("Changes footer height changed");
        }
    }

    /// Sends to the focused thread when `reuse`, otherwise (or with no focus) starts a new one on `provider`.
    fn send_to_focused_or_new(&mut self, text: &str, provider: Provider, reuse: bool) -> bool {
        if reuse && let Some(id) = self.thread.clone() {
            if !self.provider_enabled() {
                return false;
            }
            if self.transcript_unloaded(&id) {
                self.toast("Wait for the transcript to finish loading");
                return false;
            }
            self.core.send(&id, text);
            return true;
        }
        let Some(project) = self.project.clone() else { return false };
        if !self.core.lock().settings.prefs(provider).enabled {
            self.toast("Enable the review provider in Settings first.");
            return false;
        }
        let (model, effort) = {
            let st = self.core.lock();
            if let Some(t) = self.thread.as_ref().and_then(|id| st.thread(id)).filter(|t| t.provider == provider) {
                (t.model.clone(), t.effort.clone())
            } else {
                (st.settings.model.clone(), Some(st.settings.effort.clone()))
            }
        };
        let id = self.core.new_thread(&project, provider, &model, None);
        self.core.edit(&id, |t| t.effort = effort);
        // An explicit cwd makes the thread own the worktree and delete it with the thread.
        let project_path = self.project_path();
        let prompt = match self.git_project.as_deref().filter(|path| Some(*path) != project_path.as_deref()) {
            Some(path) => format!("The Changes panel shows the worktree at {path:?}. Use this directory for every file read and run git with `-C` set to that exact path.\n\n{text}"),
            None => text.to_owned(),
        };
        self.core.send(&id, &prompt);
        self.thread = Some(id);
        true
    }

    pub(super) fn cancel_diff_draft(&self, ctx: &egui::Context) -> bool {
        if self.show_changes && !self.show_settings && ctx.input(|i| i.events.iter().any(first_escape))
            && ctx.data_mut(|d| d.remove_temp::<DiffDraft>(notes_id(&self.git_project, &self.git_thread).with("draft"))).is_some()
        {
            return ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        }
        false
    }

    pub(super) fn toggle_terminal(&mut self) {
        let was_hidden = self.show_agents && !self.show_settings;
        self.show_agents = false;
        self.show_terminal = was_hidden || !self.show_terminal;
        if self.show_terminal {
            self.terminal_wants_focus = true;
            if self.terminal.as_ref().is_some_and(|terminal| terminal.failed_to_start()) {
                self.terminal = None;
            }
        }
    }

    pub(super) fn reap_terminal(&mut self) -> bool {
        if !self.parked_terminals.is_empty() {
            let st = self.core.lock();
            self.parked_terminals.retain(|path, shell| {
                !shell.exited() && (st.projects.iter().any(|p| p.path == *path) || st.threads.iter().any(|t| t.cwd.as_ref() == Some(path)))
            });
        }
        let Some(terminal) = self.terminal.as_mut() else {
            return false;
        };
        if !terminal.exited() {
            return false;
        }
        let terminal = self.terminal.take().unwrap();
        let close = self.show_terminal && self.terminal_path().as_ref() == Some(&terminal.cwd);
        if close {
            let pending_command = self.terminal_cmd.take().is_some();
            if let Some(error) = terminal.startup_error() {
                self.toast(error);
            } else if pending_command {
                self.toast("The shell exited before running the command. Try again.");
            }
            self.show_terminal = false;
            self.focus_composer = true;
        }
        close
    }

    fn terminal_path(&self) -> Option<String> {
        if self.project.is_some() || self.thread.is_some() {
            return self.git_dir();
        }
        Some(std::env::var("HOME").ok().filter(|home| !home.is_empty()).unwrap_or_else(|| "/".into()))
    }

    pub(super) fn terminal_drawer(&mut self, ui: &mut Ui) {
        let path = self.terminal_path();
        if self.terminal.as_ref().is_some_and(|shell| Some(&shell.cwd) != path.as_ref())
            && let Some(shell) = self.terminal.take()
            && !shell.failed_to_start()
        {
            self.parked_terminals.insert(shell.cwd.clone(), shell);
        }
        let Some(path) = path else {
            if self.terminal_cmd.take().is_some() {
                self.toast("Select an available project before signing in or out.");
            }
            egui::Panel::bottom("terminal").show(ui, |ui| {
                ui.label(RichText::new("Terminal unavailable until the worktree is ready.").color(p().faint));
            });
            return;
        };
        if self.terminal.is_none() {
            self.terminal = self.parked_terminals.remove(&path);
        }
        if self.terminal.is_none() {
            if self.terminal_job.as_ref().is_none_or(|(cwd, _)| cwd != &path) {
                let ctx = ui.ctx().clone();
                let cwd = path.clone();
                self.terminal_job = Some((path.clone(), spawn_job(ui.ctx(), move || crate::terminal::Terminal::new(&ctx, &cwd))));
            }
            let terminal = self.terminal_job.as_ref().and_then(|(_, slot)| slot.lock().unwrap().take());
            if let Some(terminal) = terminal {
                self.terminal = Some(terminal);
                self.terminal_job = None;
                if self.reap_terminal() {
                    return;
                }
            }
        } else {
            self.terminal_job = None;
        }
        let frame = Frame::new().fill(p().ground).stroke(Stroke::new(1.0, p().line)).inner_margin(Margin::symmetric(16, 8));
        ResizePanel::Terminal
            .show(ui, self.core.clone(), frame, |ui| {
                if ui.input(|i| i.pointer.any_pressed()) {
                    let rect = ui.max_rect() + frame.total_margin();
                    self.terminal_wants_focus = ui.ctx().rect_contains_pointer(ui.layer_id(), rect);
                }
                let short_path = tilde(&path, &std::env::var("HOME").unwrap_or_default());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        keycap(ui, "⌃`");
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(ico(icon::TERMINAL_WINDOW).color(p().faint));
                            ui.add(
                                egui::Label::new(RichText::new(short_path).size(12.0).color(p().faint))
                                    .truncate()
                                    .show_tooltip_when_elided(false),
                            )
                            .on_hover_text(&path);
                        });
                    });
                });
                if let Some(t) = self.terminal.as_mut().filter(|t| t.cwd == path) {
                    t.focused = self.terminal_wants_focus;
                    let mut command_failed = false;
                    if let Some(cmd) = self.terminal_cmd.take() {
                        if t.failed_to_start() {
                            command_failed = true;
                        } else {
                            t.run(&cmd);
                        }
                    }
                    t.show(ui, self.palette.is_none() && !self.show_shortcuts);
                    if command_failed {
                        self.toast("The shell could not start. Try the command again after reopening Terminal.");
                    }
                } else {
                    ui.label(RichText::new("Starting shell…").color(p().faint));
                }
            });
    }
}

/// A review comment on one diff line; `line` is the new-side number, or the old-side one when `new_side` is false.
#[derive(Clone)]
struct DiffNote {
    path: String,
    line: usize,
    new_side: bool,
    text: String,
    note: String,
}

impl DiffNote {
    fn still_in(&self, files: &[FileChange]) -> bool {
        files.iter().filter(|f| f.path == self.path).any(|f| {
            f.lines.iter().zip(&f.nums).any(|(l, &(old, new))| {
                self.line == if self.new_side { new } else { old } && l.get(1..).is_some_and(|t| t.trim() == self.text)
            })
        })
    }
}

#[derive(Clone, Default)]
struct DiffDraft {
    path: String,
    idx: usize,
    note: String,
    fresh: bool,
}

fn checkpoints(items: &[Item]) -> Vec<&Item> {
    items.iter().rev().filter(|item| {
        item.kind == Kind::User && item.snapshot.is_some() && item.detail != crate::core::STEER_DETAIL && item.detail != crate::core::AUTO_DETAIL
    }).collect()
}

fn folded(ui: &Ui, store: egui::Id, dir: &str) -> bool {
    ui.data(|d| d.get_temp(store.with(("folder", dir)))).unwrap_or(false)
}

fn notes_id(project: &Option<String>, thread: &Option<String>) -> egui::Id {
    egui::Id::new(("diff-notes", project, thread))
}

/// Text and background colours of a unified-diff line.
pub(super) fn diff_colors(line: &str) -> (Color32, Color32) {
    match line.as_bytes().first() {
        Some(b'+') => (p().text, p().good.gamma_multiply(0.16)),
        Some(b'-') => (p().text, p().bad.gamma_multiply(0.16)),
        Some(b'@') => (p().faint, Color32::TRANSPARENT),
        _ => (p().muted, Color32::TRANSPARENT),
    }
}

fn file_diff(ui: &mut Ui, file: &FileChange, store: egui::Id) {
    const LINE_LIMIT: usize = 600;
    let draft_id = store.with("draft");
    let mut notes = ui.data(|d| d.get_temp::<Vec<DiffNote>>(store)).unwrap_or_default();
    let mut draft = ui.data(|d| d.get_temp::<DiffDraft>(draft_id));
    let width = ui.available_width();
    Frame::new().fill(p().page).inner_margin(Margin::symmetric(0, 8)).show(ui, |ui| {
        egui::ScrollArea::horizontal().id_salt(&file.path).auto_shrink([false, true]).show(ui, |ui| {
            for (idx, line) in file.lines.iter().enumerate().take(LINE_LIMIT) {
                let (fg, bg) = diff_colors(line);
                let rect = Frame::new()
                    .fill(bg)
                    .inner_margin(Margin { left: 24, right: 16, top: 2, bottom: 2 })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(line).font(mono(12.0)).color(fg)).extend());
                    })
                    .response
                    .rect;
                let (old, new) = file.nums.get(idx).copied().unwrap_or((0, 0));
                let (number, new_side) = if new > 0 { (new, true) } else { (old, false) };
                let text = line.get(1..).unwrap_or("").trim();
                if number > 0 && ui.is_rect_visible(rect) {
                    let plus = rect.with_max_x(rect.left() + 22.0);
                    let hit = ui.interact(plus, ui.id().with(("add-note", idx)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if hit.hovered() || hit.has_focus() || ui.rect_contains_pointer(rect) {
                        let color = if hit.hovered() || hit.has_focus() { p().text } else { p().muted };
                        ui.painter().text(plus.center(), egui::Align2::CENTER_CENTER, icon::PLUS, icon_font(12.0), color);
                    }
                    hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Add comment on line {number}")));
                    if hit.on_hover_text("Add comment").clicked() {
                        draft = Some(DiffDraft { path: file.path.clone(), idx, note: String::new(), fresh: true });
                    }
                }
                let mut remove = None;
                for (i, c) in notes.iter().enumerate() {
                    if c.path != file.path || c.line != number || c.new_side != new_side || c.text != text {
                        continue;
                    }
                    Frame::new().fill(p().raised).inner_margin(Margin::symmetric(16, 4)).show(ui, |ui| {
                        ui.set_width(width - 32.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let delete = ui.add(egui::Button::new(ico(icon::X).color(p().muted)).frame(false).min_size(egui::vec2(24.0, 24.0)));
                            delete.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Remove comment"));
                            if delete.on_hover_text("Remove comment").clicked() {
                                remove = Some(i);
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(&c.note).size(12.0).color(p().text)).wrap());
                            });
                        });
                    });
                }
                if let Some(i) = remove {
                    notes.remove(i);
                }
                if let Some(d) = draft.as_mut().filter(|d| d.idx == idx && d.path == file.path) {
                    let mut done = None;
                    Frame::new().fill(p().raised).inner_margin(Margin::symmetric(16, 6)).show(ui, |ui| {
                        ui.set_width(width - 32.0);
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut d.note)
                                .hint_text(RichText::new("Comment · Enter adds, Esc cancels").color(p().muted))
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(8, 4)),
                        );
                        if std::mem::take(&mut d.fresh) {
                            edit.request_focus();
                        }
                        if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            done = Some(true);
                        }
                    });
                    if let Some(add) = done {
                        let note = d.note.trim().to_string();
                        if add && !note.is_empty() {
                            notes.push(DiffNote { path: file.path.clone(), line: number, new_side, text: text.to_string(), note });
                        }
                        draft = None;
                    }
                }
            }
        });
        let shown = file.lines.len().min(LINE_LIMIT);
        let total = if file.status == 'A' { file.lines.len().max(file.added) } else { file.lines.len() };
        let more = total - shown;
        if more > 0 {
            Frame::new().inner_margin(Margin::symmetric(16, 4)).show(ui, |ui| {
                ui.label(tag(&format!("{more} more line{}", if more == 1 { "" } else { "s" })))
            });
        }
    });
    ui.data_mut(|d| {
        d.insert_temp(store, notes);
        match draft {
            Some(draft) => {
                d.insert_temp(draft_id, draft);
            }
            None => {
                d.remove::<DiffDraft>(draft_id);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_drafts_follow_the_selected_thread() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let a = app.core.new_thread(&project, Provider::Codex, "default", None);
        let b = app.core.new_thread(&project, Provider::Codex, "default", None);
        let ctx = egui::Context::default();
        app.open_thread(project.clone(), a.clone());
        app.update_git(&ctx);
        app.commit_msg = "Only for A".into();
        app.open_thread(project.clone(), b);
        app.update_git(&ctx);
        assert!(app.commit_msg.is_empty());
        app.open_thread(project, a);
        app.update_git(&ctx);
        assert_eq!(app.commit_msg, "Only for A");
    }

    #[test]
    fn failed_commit_restores_only_its_own_draft_and_preserves_new_typing() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let a = app.core.new_thread(&project, Provider::Codex, "default", None);
        let b = app.core.new_thread(&project, Provider::Codex, "default", None);
        let ctx = egui::Context::default();
        for next in ["", "New message"] {
            app.open_thread(project.clone(), a.clone());
            app.update_git(&ctx);
            app.commit_msg = "Keep me".into();
            app.start_git_action(&ctx, Some(app.commit_msg.clone()), vec![]);
            assert!(app.commit_msg.is_empty());
            app.commit_msg = next.into();
            app.open_thread(project.clone(), b.clone());
            let until = Instant::now() + Duration::from_secs(3);
            while app.git_job.is_some() && Instant::now() < until {
                app.update_git(&ctx);
                std::thread::yield_now();
            }
            assert!(app.git_job.is_none());
            assert!(app.commit_msg.is_empty());
            app.open_thread(project.clone(), a.clone());
            app.update_git(&ctx);
            assert_eq!(app.commit_msg, if next.is_empty() { "Keep me" } else { next });
            if !next.is_empty() {
                assert!(app.git_note.as_ref().unwrap().1.as_ref().unwrap_err().contains("Keep me"));
            }
        }
    }

    #[test]
    fn disabled_provider_does_not_consume_review_comments() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project, id);
        app.core.update(|st| st.settings.codex.enabled = false);
        assert!(!app.send_to_focused_or_new("comment", Provider::Claude, true));
        assert!(!app.send_to_focused_or_new("review", Provider::Codex, false));
        assert_eq!(app.core.lock().threads.len(), 1);
    }

    #[test]
    fn opening_an_agent_reveals_its_saved_checkpoints() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.core.edit(&id, |t| {
            t.status = Status::Running;
            let mut prompt = Item::new(Kind::User, "inspect the workspace");
            prompt.snapshot = Some("tree@123".into());
            t.items.push(prompt);
        });
        app.toggle_agents();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let frame = |app: &mut App, events| {
            app.hot.clear();
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                if app.show_agents {
                    app.agents_page(ui);
                } else {
                    let thread = app.core.lock().thread(app.thread.as_ref().unwrap()).unwrap().clone();
                    app.review_tools(ui, &thread, ui.id());
                }
            });
        };
        for target in ["agent-first", "checkpoints", "checkpoint-first"] {
            frame(&mut app, vec![]);
            let pos = app.hot[target].center();
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                frame(&mut app, vec![egui::Event::PointerMoved(pos), button]);
            }
        }
        assert_eq!(app.thread, Some(id));
        assert!(!app.show_agents && app.draft.is_empty());
    }

    #[test]
    fn checkpoints_only_offer_saved_user_turns_newest_first() {
        let mut first = Item::new(Kind::User, "first");
        first.snapshot = Some("tree@123".into());
        let mut steer = first.clone();
        steer.detail = crate::core::STEER_DETAIL.into();
        let mut automatic = first.clone();
        automatic.detail = crate::core::AUTO_DETAIL.into();
        let mut notice = first.clone();
        notice.kind = Kind::Notice;
        let mut last = Item::new(Kind::User, "last");
        last.snapshot = Some("tree@456".into());
        let items = [first, steer, automatic, notice, Item::new(Kind::User, "unsaved"), last];
        assert_eq!(checkpoints(&items).iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["last", "first"]);
        assert!(checkpoints(&[]).is_empty());
    }

    #[test]
    fn terminal_and_changes_follow_the_selected_worktree() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project, id.clone());
        app.core.edit(&id, |t| t.cwd = Some("/repo/.leo/worktrees/fox".into()));
        assert_eq!(app.terminal_path().as_deref(), Some("/repo/.leo/worktrees/fox"));
        assert_eq!(app.git_dir(), app.terminal_path());
        app.core.edit(&id, |t| {
            t.cwd = None;
            t.worktree_pending = true;
        });
        assert!(app.git_dir().is_none() && app.terminal_path().is_none());
    }

    #[test]
    fn worker_publishes_before_repainting() {
        let ctx = egui::Context::default();
        let (signal, repaint) = std::sync::mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = signal.send(());
        });
        let slot = spawn_job(&ctx, || std::thread::current().id());
        repaint.recv_timeout(Duration::from_secs(2)).unwrap();
        let worker = slot.lock().unwrap().take().unwrap();
        assert_ne!(worker, std::thread::current().id());
    }
}

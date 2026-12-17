use super::*;

pub(super) const FILTER: &str = "sidebar-filter";
const RENAME: &str = "sidebar-rename";
const DELETE: &str = "sidebar-delete";
const COLLAPSED: &str = "sidebar-collapsed";
const PROJECT_RENAME: &str = "sidebar-project-rename";
const REMOVE: &str = "sidebar-remove-project";
pub(super) const FILTER_EDIT: &str = "sidebar-filter-edit";
const WORKER_GRACE_SECS: i64 = 120;

type Slot = Arc<Mutex<Option<Result<(), String>>>>;
type Run = Arc<dyn Fn(bool) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
enum Phase {
    Ask,
    Working(Slot, bool),
    Refused(String),
}

fn dismiss_guarded_modal(ctx: &egui::Context, id: egui::Id) -> bool {
    ctx.data_mut(|data| {
        if data.get_temp::<String>(id).is_none() {
            return false;
        }
        let phase = id.with("phase");
        if !matches!(data.get_temp::<Phase>(phase), Some(Phase::Working(..))) {
            data.remove::<Phase>(phase);
            data.remove::<String>(id);
        }
        true
    })
}

/// Confirm, run the git-backed check off the UI thread, and offer "Delete anyway" if it refuses.
/// None while open, Some(true) once done, Some(false) when cancelled.
fn guarded_modal(ctx: &egui::Context, id: egui::Id, text: &str, verb: &str, run: Run) -> Option<bool> {
    let key = id.with("phase");
    let mut phase = ctx.data(|data| data.get_temp::<Phase>(key)).unwrap_or(Phase::Ask);
    let landed = match &phase {
        Phase::Working(slot, anyway) => slot.lock().unwrap().take().map(|res| (res, *anyway)),
        _ => None,
    };
    let mut outcome = None;
    match landed {
        Some((Err(reason), false)) => phase = Phase::Refused(reason),
        Some(_) => outcome = Some(true),
        None => {}
    }
    if outcome.is_none() {
        let working = matches!(phase, Phase::Working(..));
        let modal = egui::Modal::new(id).show(ctx, |ui| {
            match &phase {
                Phase::Ask => ui.label(text),
                Phase::Working(_, anyway) => ui.label(if *anyway { "Deleting…" } else { "Checking…" }),
                Phase::Refused(reason) => ui.label(format!("{reason}. Delete anyway? This removes the worktree and its uncommitted work.")),
            };
            if working {
                return (false, false);
            }
            ui.horizontal(|ui| {
                let cancel = ui.button("Cancel").clicked();
                let label = if matches!(phase, Phase::Refused(_)) { "Delete anyway" } else { verb };
                (cancel, ui.button(RichText::new(label).color(p().danger)).clicked())
            })
            .inner
        });
        let (cancel, go) = modal.inner;
        if go {
            let (slot, anyway) = (Slot::default(), matches!(phase, Phase::Refused(_)));
            let (s, ctx) = (slot.clone(), ctx.clone());
            std::thread::spawn(move || {
                *s.lock().unwrap() = Some(run(anyway));
                ctx.request_repaint();
            });
            phase = Phase::Working(slot, anyway);
        } else if cancel || (!working && modal.should_close()) {
            outcome = Some(false);
        }
    }
    ctx.data_mut(|data| match outcome {
        Some(_) => {
            data.remove::<Phase>(key);
        }
        None => {
            data.insert_temp(key, phase);
        }
    });
    outcome
}

impl App {
    /// Drop a selection that a delete just removed.
    fn forget(&mut self, project: Option<&str>) {
        if self.thread.as_ref().is_some_and(|selected| self.core.lock().thread(selected).is_none()) {
            self.thread = None;
        }
        if project.is_some() && self.project.as_deref() == project {
            self.project = None;
        }
    }
}

pub(super) fn matching_threads<'a>(threads: &[&'a Thread], projects: &[Project], query: &str) -> HashSet<&'a str> {
    let query = query.to_lowercase();
    let named: HashSet<&str> = projects.iter().filter(|p| p.name.to_lowercase().contains(&query)).map(|p| p.id.as_str()).collect();
    let mut visible = HashSet::new();
    for t in threads.iter().copied().filter(|t| query.is_empty() || named.contains(t.project.as_str()) || t.title.to_lowercase().contains(&query)) {
        let mut ancestor = Some(t);
        while let Some(thread) = ancestor.filter(|thread| visible.insert(thread.id.as_str())) {
            ancestor = thread.parent.as_deref().and_then(|id| threads.iter().copied().find(|parent| parent.id == id));
        }
    }
    visible
}

fn worker_settles_at(t: &Thread) -> Option<i64> {
    (t.is_worker() && (t.status == Status::Cancelled || (t.status == Status::Idle && (t.final_text.is_some() || t.last_turn_stopped))))
        .then(|| if t.last_active > 0 { t.last_active.saturating_add(WORKER_GRACE_SECS) } else { 0 })
}

fn worker_grace_remaining(t: &Thread, now: i64) -> Option<Duration> {
    let seconds = worker_settles_at(t)?.saturating_sub(now);
    (seconds > 0).then(|| Duration::from_secs(seconds.min(WORKER_GRACE_SECS) as u64))
}

fn show_in_thread_group(t: &Thread, selected: bool, filtering: bool, now: i64) -> bool {
    selected || filtering || worker_settles_at(t).is_none_or(|at| now < at)
}

impl App {
    pub(super) fn sidebar_wants_escape(&self, ctx: &egui::Context) -> bool {
        ctx.data(|data| {
            data.get_temp::<String>(egui::Id::new(DELETE)).is_some()
                || data.get_temp::<String>(egui::Id::new(REMOVE)).is_some()
                || data.get_temp::<(String, String)>(egui::Id::new(RENAME)).is_some()
                || data.get_temp::<(String, String)>(egui::Id::new(PROJECT_RENAME)).is_some()
                || data.get_temp::<String>(egui::Id::new(FILTER)).is_some_and(|filter| !filter.is_empty())
        }) || ctx.memory(|memory| memory.has_focus(egui::Id::new(FILTER_EDIT)))
    }

    pub(super) fn sidebar_toggle(&mut self, ui: &mut Ui) {
        let (rect, r) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::click());
        let color = if r.hovered() { p().text } else { p().muted };
        ui.put(rect, egui::Label::new(ico(icon::SIDEBAR_SIMPLE).color(color)).selectable(false));
        self.hot.insert("sidebar-toggle", rect);
        if r.on_hover_text(if self.sidebar_hidden { "Show sidebar ⌘B" } else { "Hide sidebar ⌘B" }).clicked() {
            self.sidebar_hidden = !self.sidebar_hidden;
        }
    }

    fn thread_unread(&self, t: &Thread) -> bool {
        !t.busy() && t.status != Status::Cancelled && t.turn > self.seen_turn.get(&t.id).copied().unwrap_or_default()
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
                ui.spacing_mut().item_spacing.y = 4.0;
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
                // The toggle leads the row, right after the traffic lights, as in macOS sidebar apps.
                if !self.show_settings {
                    self.sidebar_toggle(&mut head_ui);
                    head_ui.add_space(2.0);
                }
                blot(&mut head_ui, 18.0, ink);
                head_ui.label(RichText::new("Leo Code").font(medium(15.0)).color(p().text));
                ui.add_space(4.0);
                if self.show_settings {
                    // Settings take over the sidebar, as in T3 and leo notes.
                    if row(ui, "Back to threads", false, 0.0, |ui| {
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
                        let r = row(ui, name, on, 0.0, |ui| {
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
                if row(ui, "New thread", false, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::PLUS).color(p().faint)));
                    ui.label(RichText::new("New thread").color(p().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "⌘N"));
                })
                .clicked()
                {
                    self.new_thread();
                }
                if row(ui, "Open project", false, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::FOLDER_SIMPLE).color(p().faint)));
                    ui.label(RichText::new("Open project").color(p().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "⌘O"));
                })
                .clicked()
                {
                    self.open_project();
                }
                let agents = row(ui, "Agents", self.show_agents, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::USERS_THREE).color(p().faint)));
                    ui.label(RichText::new("Agents").color(if self.show_agents { p().text } else { p().muted }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "⇧⌘A"));
                });
                self.hot.insert("agents", agents.rect);
                if agents.clicked() {
                    self.toggle_agents();
                }
                let filter_id = egui::Id::new(FILTER);
                let rename_id = egui::Id::new(RENAME);
                let delete_id = egui::Id::new(DELETE);
                let mut filter = ui.data(|data| data.get_temp::<String>(filter_id)).unwrap_or_default();
                let escape = ui.input(|input| input.events.iter().any(first_escape));
                if escape && !egui::Popup::is_any_open(ui.ctx()) && self.sidebar_wants_escape(ui.ctx()) {
                    ui.ctx().input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape));
                    let handled = dismiss_guarded_modal(ui.ctx(), delete_id)
                        || dismiss_guarded_modal(ui.ctx(), egui::Id::new(REMOVE))
                        || ui.data_mut(|data| {
                            data.remove_temp::<(String, String)>(rename_id).is_some()
                                || data.remove_temp::<(String, String)>(egui::Id::new(PROJECT_RENAME)).is_some()
                        });
                    if !handled {
                        filter.clear();
                        ui.memory_mut(|memory| memory.surrender_focus(egui::Id::new(FILTER_EDIT)));
                    }
                }
                let edit_id = egui::Id::new(FILTER_EDIT);
                // Leave room on the right for the match count.
                let pad = ((32.0 - ui.text_style_height(&egui::TextStyle::Body)) / 2.0).round() as i8;
                let margin = Margin { left: 8, right: if filter.is_empty() { 8 } else { 76 }, top: pad, bottom: pad };
                let edit = ui.add(egui::TextEdit::singleline(&mut filter)
                        .id(edit_id)
                        .hint_text(if self.show_archive { "Filter archive" } else { "Filter threads and projects" })
                        .background_color(p().tint)
                        .margin(margin)
                        .desired_width(f32::INFINITY));
                if edit.changed() {
                    ui.data_mut(|data| data.remove::<(String, String)>(rename_id));
                }
                let (projects, threads): (Vec<Project>, Vec<Thread>) = {
                    let st = self.core.lock();
                    let threads = st.threads.iter().map(|t| {
                        let mut summary = t.list_entry();
                        // The sidebar needs to know whether an answer exists without copying its text.
                        summary.final_text = t.final_text.as_ref().map(|_| String::new());
                        summary
                    }).collect();
                    (st.projects.clone(), threads)
                };
                let closed: HashSet<&str> = projects.iter().filter(|p| p.archived).map(|p| p.id.as_str()).collect();
                let archive_count = closed.len() + threads.iter().filter(|t| t.archived && !closed.contains(t.project.as_str())).count();
                let scope: Vec<_> = threads.iter().filter(|t| (closed.contains(t.project.as_str()) || t.archived) == self.show_archive).collect();
                let shown_projects: Vec<_> = projects.iter().filter(|proj| {
                    if self.show_archive { proj.archived || scope.iter().any(|t| t.project == proj.id) } else { !proj.archived }
                }).collect();
                let filtering = !filter.is_empty();
                let visible = matching_threads(&scope, &projects, &filter);
                let query = filter.to_lowercase();
                if filtering {
                    let hit = !visible.is_empty() || shown_projects.iter().any(|proj| proj.name.to_lowercase().contains(&query));
                    let text = match visible.len() {
                        _ if !hit => "No matches".to_string(),
                        1 => "1 match".to_string(),
                        n => format!("{n} matches"),
                    };
                    let font = egui::FontId { size: 12.0, ..egui::TextStyle::Body.resolve(ui.style()) };
                    ui.painter().text(
                        egui::pos2(edit.rect.right() - 8.0, edit.rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        text,
                        font,
                        p().faint,
                    );
                }
                ui.data_mut(|data| data.insert_temp(filter_id, filter));
                let collapsed_id = egui::Id::new((COLLAPSED, self.show_archive));
                let mut collapsed = ui.data(|data| data.get_temp::<HashSet<String>>(collapsed_id)).unwrap_or_default();
                let limits: Vec<_> = {
                    let st = self.core.lock();
                    [Provider::Claude, Provider::Codex].into_iter().flat_map(|pr| plan_limits(&st, pr).into_iter().map(move |l| (pr, l))).collect()
                };
                let footer = limits.len() as f32 * 24.0 + if limits.is_empty() { 0.0 } else { 4.0 } + 84.0;
                egui::ScrollArea::vertical().id_salt(("projects", self.show_archive)).max_height((ui.available_height() - footer).max(0.0))
                    .auto_shrink(false).show(ui, |ui| {
                        if self.show_archive && shown_projects.is_empty() {
                            ui.label(RichText::new("No archived threads or closed projects").color(p().faint));
                        }
                        for proj in shown_projects {
                            if !filtering || proj.name.to_lowercase().contains(&query)
                                || scope.iter().any(|t| t.project == proj.id && visible.contains(t.id.as_str()))
                            {
                                self.project_section(ui, proj, &scope, &visible, filtering, &mut collapsed);
                            }
                        }
                    });
                ui.data_mut(|data| data.insert_temp(collapsed_id, collapsed));
                if let Some(id) = ui.data(|data| data.get_temp::<String>(delete_id)) {
                    if let Some(t) = threads.iter().find(|t| t.id == id) {
                        let (core, tid) = (self.core.clone(), id.clone());
                        let run: Run = Arc::new(move |anyway| if anyway { core.delete_anyway(&tid); Ok(()) } else { core.delete(&tid) });
                        let text = format!("Delete “{}”? This permanently clears its history and its workers.", t.title);
                        if let Some(done) = guarded_modal(ui.ctx(), delete_id, &text, "Delete", run) {
                            ui.data_mut(|data| data.remove::<String>(delete_id));
                            if done {
                                self.forget(None);
                            }
                        }
                    } else {
                        ui.data_mut(|data| data.remove::<String>(delete_id));
                        ui.data_mut(|data| data.remove::<Phase>(delete_id.with("phase")));
                        self.forget(None);
                    }
                }
                let remove_id = egui::Id::new(REMOVE);
                if let Some(id) = ui.data(|data| data.get_temp::<String>(remove_id)) {
                    if let Some(proj) = projects.iter().find(|proj| proj.id == id) {
                        let count = threads.iter().filter(|t| t.project == id).count();
                        let (core, pid) = (self.core.clone(), id.clone());
                        let run: Run = Arc::new(move |anyway| if anyway { core.remove_project_anyway(&pid); Ok(()) } else { core.remove_project(&pid) });
                        let history = if count == 1 { "Its thread and history".into() } else { format!("Its {count} threads and their history") };
                        let text = format!("Remove “{}” from leo? {history} will be deleted from leo. The folder on disk is not touched.", proj.name);
                        if let Some(done) = guarded_modal(ui.ctx(), remove_id, &text, "Remove", run) {
                            ui.data_mut(|data| data.remove::<String>(remove_id));
                            if done {
                                self.forget(Some(&id));
                            }
                        }
                    } else {
                        ui.data_mut(|data| data.remove::<String>(remove_id));
                        ui.data_mut(|data| data.remove::<Phase>(remove_id.with("phase")));
                        self.forget(Some(&id));
                    }
                }
                // What is left of each plan, always in view, so a spent window is never a surprise.
                if !limits.is_empty() {
                    ui.add_space(4.0);
                }
                for (provider, (window, remaining, reset)) in &limits {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::hover());
                    let y = rect.center().y;
                    provider_logo(*provider, 12.0).paint_at(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0, y), egui::vec2(12.0, 12.0)));
                    ui.painter().text(egui::pos2(rect.left() + 26.0, y), egui::Align2::LEFT_CENTER, window, mono(11.0), p().faint);
                    let pct = format!("{remaining:.0}% left");
                    ui.painter().text(egui::pos2(rect.right() - 8.0, y), egui::Align2::RIGHT_CENTER, &pct, mono(11.0), if *remaining <= LOW_PLAN_PERCENT { p().bad } else { p().faint });
                    plan_bar(ui, egui::Rect::from_min_max(egui::pos2(rect.left() + 64.0, y - 2.0), egui::pos2(rect.right() - 76.0, y + 2.0)), *remaining);
                    let reset = reset.map(|at| format!(", resets {}", clock(at))).unwrap_or_default();
                    resp.on_hover_text(format!("{} {window}: {pct}{reset}", provider.name()));
                }
                ui.add_space(4.0);
                let (divider, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.0), Sense::hover());
                ui.painter().hline(divider.x_range(), divider.center().y, Stroke::new(1.0, p().line));
                let archive = row(ui, "Archive", self.show_archive, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::ARCHIVE).color(p().faint)));
                    ui.label(RichText::new("Archive").color(if self.show_archive { p().text } else { p().muted }));
                    if archive_count > 0 {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(tag(&archive_count.to_string())));
                    }
                });
                if archive.clicked() {
                    self.show_archive = !self.show_archive;
                }
                if row(ui, "Settings", self.show_settings, 0.0, |ui| {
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

    fn project_section(
        &mut self,
        ui: &mut Ui,
        proj: &Project,
        threads: &[&Thread],
        visible: &HashSet<&str>,
        filtering: bool,
        collapsed: &mut HashSet<String>,
    ) {
        let project_threads: Vec<_> = threads.iter().copied().filter(|t| t.project == proj.id).collect();
        // 8 above the header (4 of it is the row gap), 4 below.
        ui.add_space(4.0);
        let selected_project = self.project.as_deref() == Some(&proj.id);
        let folded = !filtering && collapsed.contains(&proj.id);
        let project_rename_id = egui::Id::new(PROJECT_RENAME);
        let project_edit_id = project_rename_id.with(&proj.id);
        let mut draft = ui
            .data(|data| data.get_temp::<(String, String)>(project_rename_id))
            .filter(|(id, _)| id == &proj.id)
            .map(|(_, name)| name);
        let (caret, label, more) = ui
            .scope(|ui| {
                ui.spacing_mut().interact_size.y = 20.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add_space(4.0);
                    let caret = ui.add(
                        egui::Label::new(
                            ico(if folded { icon::CARET_RIGHT } else { icon::CARET_DOWN }).size(12.0).color(p().faint),
                        )
                        .sense(Sense::click()),
                    );
                    let label = if let Some(name) = &mut draft {
                        ui.add(
                            egui::TextEdit::singleline(name)
                                .id(project_edit_id)
                                .font(egui::TextStyle::Small)
                                .desired_width(f32::INFINITY),
                        )
                    } else {
                        let size = egui::vec2((ui.available_width() - 27.0).max(0.0), 20.0);
                        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                            ui.set_min_size(size);
                            ui.add(egui::Label::new(RichText::new(&proj.name).size(12.0).color(if selected_project { p().text } else { p().muted }))
                                .truncate().sense(Sense::click()))
                        }).inner
                    };
                    let more = draft.is_none().then(|| {
                        let button = ui.add_sized([23.0, 20.0], egui::Button::new(ico(icon::DOTS_THREE).color(p().muted)).frame(false));
                        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Project actions"));
                        button.on_hover_text("Project actions")
                    });
                    (caret, label, more)
                })
                .inner
            })
            .inner;
        if (caret.clicked() || self.show_archive && label.clicked()) && !collapsed.remove(&proj.id) {
            collapsed.insert(proj.id.clone());
        }
        let mut rename = false;
        if let Some(name) = draft {
            if label.lost_focus() {
                if ui.input(|input| input.key_pressed(Key::Enter)) {
                    self.core.rename_project(&proj.id, &name);
                }
                ui.data_mut(|data| data.remove::<(String, String)>(project_rename_id));
            } else if label.changed() {
                ui.data_mut(|data| data.insert_temp(project_rename_id, (proj.id.clone(), name)));
            }
        } else if let Some(more) = &more {
            if label.clicked() && !self.show_archive {
                self.select_project(proj.id.clone());
            }
            rename = label.double_clicked();
            let open = if label.secondary_clicked() {
                Some(egui::SetOpenCommand::Bool(true))
            } else {
                more.clicked().then_some(egui::SetOpenCommand::Toggle)
            };
            egui::Popup::menu(more).open_memory(open).show(|ui| {
                menu_rows(ui);
                if ui.button("Rename").clicked() {
                    rename = true;
                    ui.close();
                }
                if ui.button(if proj.archived { "Reopen project" } else { "Close project" }).clicked() {
                    self.core.set_project_archived(&proj.id, !proj.archived);
                    if proj.archived {
                        self.show_archive = false;
                        self.select_project(proj.id.clone());
                    } else if self.project.as_deref() == Some(&proj.id) {
                        self.project = self.core.lock().projects.iter().find(|p| !p.archived).map(|p| p.id.clone());
                        self.thread = None;
                        self.terminal = None;
                    }
                    ui.close();
                }
                if ui.button("Remove from leo…").clicked() {
                    ui.data_mut(|data| data.insert_temp(egui::Id::new(REMOVE), proj.id.clone()));
                    ui.close();
                }
                if ui.button("Show in Finder").clicked() {
                    let path = proj.path.clone();
                    std::thread::spawn(move || {
                        let _ = std::process::Command::new("open").arg(path).status();
                    });
                    ui.close();
                }
            });
        }
        if rename {
            ui.data_mut(|data| data.insert_temp(project_rename_id, (proj.id.clone(), proj.name.clone())));
            ui.memory_mut(|memory| memory.request_focus(project_edit_id));
        }
        if folded {
            return;
        }
        if self.show_archive {
            self.thread_group(ui, &project_threads.into_iter().filter(|t| visible.contains(t.id.as_str())).collect::<Vec<_>>());
            return;
        }
        if project_threads.is_empty() {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("No threads yet").color(p().faint));
            });
        }
        let now = crate::core::unix_now();
        let (mut active, mut finished) = (Vec::new(), Vec::new());
        for t in project_threads.into_iter().filter(|t| visible.contains(t.id.as_str())) {
            let selected = self.thread.as_deref() == Some(t.id.as_str());
            if !show_in_thread_group(t, selected, filtering, now) {
                finished.push(t);
                continue;
            }
            if !selected && !filtering
                && let Some(delay) = worker_grace_remaining(t, now)
            {
                ui.ctx().request_repaint_after(delay);
            }
            active.push(t);
        }
        self.thread_group(ui, &active);
        if !finished.is_empty() {
            let unread = finished.iter().filter(|t| self.thread_unread(t)).count();
            let mut label = format!("Finished agents ({})", finished.len());
            if unread > 0 {
                label.push_str(&format!(" · {unread} unread"));
            }
            egui::CollapsingHeader::new(RichText::new(label).size(12.0).color(if unread > 0 { p().text } else { p().muted }))
                .id_salt((&proj.id, "finished-workers"))
                .icon(|ui, openness, response| {
                    let glyph = if openness > 0.5 { icon::CARET_DOWN } else { icon::CARET_RIGHT };
                    ui.painter().text(response.rect.center(), egui::Align2::CENTER_CENTER, glyph, crate::theme::icon_font(12.0), p().faint);
                })
                .show(ui, |ui| {
                    finished.sort_by_key(|t| std::cmp::Reverse(t.last_active));
                    for t in finished {
                        self.thread_row(ui, t, &[], 0, true);
                    }
                });
        }
    }

    fn thread_group(&mut self, ui: &mut Ui, threads: &[&Thread]) {
        let children = if threads.iter().any(|t| t.parent.is_some()) { threads } else { &[] };
        for t in threads.iter().rev().filter(|t| t.parent.as_deref().is_none_or(|id| !threads.iter().any(|parent| parent.id == id))) {
            self.thread_row(ui, t, children, 0, false);
        }
    }

    fn thread_row(&mut self, ui: &mut Ui, t: &Thread, all: &[&Thread], level: usize, finished: bool) {
        let selected = !self.show_agents && self.thread.as_deref() == Some(t.id.as_str());
        let indent = level as f32 * 16.0;
        let rename_id = egui::Id::new(RENAME);
        let edit_id = rename_id.with(&t.id);
        let mut draft = ui.data(|data| data.get_temp::<(String, String)>(rename_id)).filter(|(id, _)| id == &t.id).map(|(_, title)| title);
        let slot = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), 32.0));
        if draft.is_none()
            && !ui.is_rect_visible(slot)
            && !ui.memory(|m| m.has_focus(ui.next_auto_id()))
            && !egui::Popup::is_any_open(ui.ctx())
        {
            // Scrolled out of view: hold the row's place and both auto ids `row` takes (row and content), so the rows
            // after it keep their ids, and skip the rest. Laying out hundreds of hidden rows cost most of a frame.
            ui.allocate_space(slot.size());
            ui.skip_ahead_auto_ids(1);
            for c in all.iter().filter(|c| c.parent.as_deref() == Some(&t.id)) {
                self.thread_row(ui, c, all, level + 1, false);
            }
            return;
        }
        let mut title_rect = None;
        let mut edit = None;
        let unread = !t.archived && !selected && self.thread_unread(t);
        let worker_result = (!t.archived && worker_settles_at(t).is_some()).then(|| {
            if t.status == Status::Cancelled || t.last_turn_stopped { (icon::MINUS, "Stopped") } else { (icon::FILE_TEXT, "Result ready") }
        });
        let word = match t.status {
            _ if t.archived => None,
            Status::Running => Some(("Working", p().muted)),
            Status::WaitingApproval => Some(("Needs you", p().agent)),
            Status::Failed => Some(("Failed", p().muted)),
            _ => None,
        };
        let color = if t.archived {
            p().faint
        } else if selected || unread {
            p().text
        } else {
            p().muted
        };
        // The word is for wide rows only; narrower rows keep the dot and a tooltip.
        let wide = ui.available_width() - indent >= 240.0;
        let row_label = match worker_result {
            Some((_, status)) if unread => format!("{}, {status}, unread", t.title),
            Some((_, status)) => format!("{}, {status}", t.title),
            None => t.title.clone(),
        };
        let resp = row(ui, &row_label, selected, indent, |ui| {
            if draft.is_none() && !ui.is_rect_visible(ui.max_rect()) {
                return;
            }
            let mark = if let Some((glyph, status)) = worker_result {
                ui.label(ico(glyph).size(12.0).color(if unread { p().text } else { p().muted }))
                    .on_hover_text(format!("{status} · {}", t.name))
            } else if t.busy() {
                blot(ui, 10.0, if t.archived { p().faint } else { p().agent })
            } else {
                dot(ui, if t.archived && !finished { p().faint } else { status_color(t) })
            };
            if let Some((word, color)) = word {
                // "Needs you" is the one status that asks for action, so it always pairs colour with text.
                if wide || t.status == Status::WaitingApproval {
                    ui.label(RichText::new(word).size(12.0).color(color));
                } else {
                    mark.on_hover_text(word);
                }
            }
            if !finished {
                let name = t.name.split(' ').next().unwrap_or("");
                ui.label(RichText::new(name).size(16.0).color(if t.archived { p().faint } else { p().muted })).on_hover_text(&t.name);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let logo = provider_logo(t.provider, 13.0);
                let logo = if t.archived {
                    logo.tint(p().faint)
                } else if t.provider == Provider::Codex {
                    logo.tint(if selected { p().muted } else { p().faint })
                } else {
                    logo
                };
                ui.add(logo).on_hover_text(t.provider.name());
                if let Some((done, total)) = t.harness.progress().filter(|(done, total)| t.busy() || done < total) {
                    ui.label(RichText::new(format!("{done}/{total}")).size(12.0).color(p().faint)).on_hover_text("Plan steps done");
                }
                if finished {
                    let time = if t.last_active > 0 { clock(t.last_active) } else { "—".into() };
                    ui.label(RichText::new(time).size(12.0).color(p().faint)).on_hover_text("Finished time");
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if let Some(title) = &mut draft {
                        edit = Some(ui.add(egui::TextEdit::singleline(title).id(edit_id).desired_width(f32::INFINITY).text_color(color)));
                    } else {
                        let title = RichText::new(&t.title).color(color);
                        let title = if unread { title.font(medium(egui::TextStyle::Body.resolve(ui.style()).size)) } else { title };
                        let label = ui.add(egui::Label::new(title).truncate());
                        title_rect = Some(if finished { label.on_hover_text(&t.title) } else { label }.rect);
                    }
                });
            });
        });
        if level > 0 {
            let x = resp.rect.min.x + indent;
            ui.painter().vline(x, resp.rect.y_range().expand(2.0), Stroke::new(1.0, p().line));
        }
        if resp.clicked() {
            self.open_thread(t.project.clone(), t.id.clone());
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
            self.thread_row(ui, c, all, level + 1, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_draws_only_rows_in_view_and_keeps_their_place() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(crate::core::Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        for i in 0..200 {
            let id = app.core.new_thread(&project, Provider::Claude, "default", None);
            app.core.edit(&id, |t| t.title = format!("Row {i:03}"));
        }
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let titles = |height: f32, app: &mut App| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(260.0, height))), ..Default::default() };
            let mut rows: Vec<(String, f32)> = Vec::new();
            for _ in 0..3 {
                let output = ctx.run_ui(input.clone(), |ui| app.sidebar(ui));
                rows = output.shapes.iter().filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().starts_with("Row ") => Some((t.galley.text().to_string(), t.pos.y)),
                    _ => None,
                }).collect();
            }
            rows
        };
        let short = titles(600.0, &mut app);
        let tall = titles(8000.0, &mut app);
        assert!(!short.is_empty() && short.len() < 30, "only rows in view are drawn: {}", short.len());
        assert_eq!(tall.len(), 200);
        for (title, y) in &short {
            let full = tall.iter().find(|(t, _)| t == title).unwrap();
            assert!((full.1 - y).abs() < 0.5, "{title} moved from {} to {y}", full.1);
        }
    }

    #[test]
    fn working_modal_survives_escape() {
        let ctx = egui::Context::default();
        let id = egui::Id::new(DELETE);
        let phase = id.with("phase");
        ctx.data_mut(|d| {
            d.insert_temp(id, "thread".to_owned());
            d.insert_temp(phase, Phase::Working(Slot::default(), false));
        });
        assert!(dismiss_guarded_modal(&ctx, id));
        assert!(ctx.data(|d| d.get_temp::<String>(id)).is_some());
        assert!(matches!(ctx.data(|d| d.get_temp::<Phase>(phase)), Some(Phase::Working(..))));
        ctx.data_mut(|d| d.insert_temp(phase, Phase::Ask));
        assert!(dismiss_guarded_modal(&ctx, id));
        assert!(ctx.data(|d| d.get_temp::<String>(id)).is_none());
    }

    #[test]
    fn finished_workers_settle_after_grace_but_stay_visible_when_selected_or_matched() {
        let mut worker: Thread = serde_json::from_value(serde_json::json!({
            "id": "worker", "project": "p", "parent": "lead", "title": "Build API",
            "provider": "codex", "model": "default", "status": "Idle", "final_text": "Done"
        })).unwrap();
        let now = 1_000;
        assert_eq!(worker.last_active, 0);
        assert!(!show_in_thread_group(&worker, false, false, now));
        assert!(show_in_thread_group(&worker, true, false, now));
        assert!(show_in_thread_group(&worker, false, true, now));

        worker.last_active = now - WORKER_GRACE_SECS + 1;
        assert!(show_in_thread_group(&worker, false, false, now));
        assert!(!show_in_thread_group(&worker, false, false, now + 1));
        worker.archived = true;
        assert_eq!(worker_grace_remaining(&worker, now), Some(Duration::from_secs(1)));
        assert_eq!(worker_grace_remaining(&worker, now + 1), None);
        assert_eq!(worker_grace_remaining(&worker, now + 2), None);
        worker.last_active = i64::MAX;
        assert_eq!(worker_grace_remaining(&worker, now), Some(Duration::from_secs(WORKER_GRACE_SECS as u64)));
        worker.last_active = now - WORKER_GRACE_SECS + 1;
        worker.archived = false;
        for status in [Status::Running, Status::Stopping, Status::WaitingApproval, Status::Failed] {
            worker.status = status;
            assert!(show_in_thread_group(&worker, false, false, now + 1));
        }

        worker.final_text = None;
        worker.status = Status::Idle;
        assert!(show_in_thread_group(&worker, false, false, now + 1));
        worker.status = Status::Cancelled;
        assert!(show_in_thread_group(&worker, false, false, now));
        assert!(!show_in_thread_group(&worker, false, false, now + 1));
        worker.parent = None;
        assert!(show_in_thread_group(&worker, false, false, now + 1));
    }

    #[test]
    fn filter_keeps_ancestors_of_case_insensitive_worker_match() {
        let thread = |id: &str, parent: Option<&str>, title: &str| -> Thread {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "p", "parent": parent, "title": title,
                "provider": "codex", "model": "default", "status": "Idle"
            }))
            .unwrap()
        };
        let mut threads = [
            thread("root", None, "Parent"),
            thread("worker", Some("root"), "Worker"),
            thread("nested", Some("worker"), "Build API"),
            thread("sibling", Some("root"), "Research"),
        ];
        threads[2].final_text = Some("Done".into());
        assert!(!show_in_thread_group(&threads[2], false, false, 1_000));
        let threads = threads.each_ref();
        assert_eq!(matching_threads(&threads, &[], "bUiLd"), HashSet::from(["root", "worker", "nested"]));
        let project = Project { id: "p".into(), name: "Acme".into(), path: "/tmp".into(), archived: false };
        assert_eq!(matching_threads(&threads, &[project], "acm").len(), 4);
    }
}

use super::*;

pub(super) const FILTER: &str = "sidebar-filter";
const RENAME: &str = "sidebar-rename";
pub(super) const DELETE: &str = "sidebar-delete";
const COLLAPSED: &str = "sidebar-collapsed";
const PROJECT_RENAME: &str = "sidebar-project-rename";
pub(super) const REMOVE: &str = "sidebar-remove-project";
pub(super) const SETUP: &str = "sidebar-project-setup";
pub(super) const FILTER_EDIT: &str = "sidebar-filter-edit";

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
fn guarded_modal(ctx: &egui::Context, id: egui::Id, title: &str, body: &str, verb: &str, run: Run) -> Option<bool> {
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
        let modal = dialog(ctx, id).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.add(egui::Label::new(RichText::new(title).font(medium(16.0)).color(p().text)).wrap());
            let body = match &phase {
                Phase::Ask => body.to_string(),
                Phase::Working(_, anyway) => if *anyway { "Deleting…" } else { "Checking…" }.to_string(),
                Phase::Refused(reason) => format!("{reason}. Delete anyway? This removes the worktree and its uncommitted work."),
            };
            ui.add(egui::Label::new(RichText::new(body).color(p().muted)).wrap());
            if working {
                return (false, false);
            }
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                let label = if matches!(phase, Phase::Refused(_)) { "Delete anyway" } else { verb };
                let go = ui.button(RichText::new(label).color(p().danger)).clicked();
                (ui.button("Cancel").clicked(), go)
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
    pub(super) fn setup_modal(&mut self, ctx: &egui::Context) {
        let id = egui::Id::new(SETUP);
        let Some((project, mut command)) = ctx.data(|data| data.get_temp::<(String, String)>(id)) else { return };
        let modal = dialog(ctx, id).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label("New worktrees get your .env files, then run this command:");
            let edit = ui.add(text_field(egui::TextEdit::singleline(&mut command)).font(mono(12.5)).hint_text("npm ci").desired_width(f32::INFINITY));
            let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.memory(|memory| memory.focused().is_none()) {
                edit.request_focus();
            }
            ui.horizontal(|ui| (ui.button("Cancel").clicked(), ui.add(primary_button("Save")).clicked() || entered)).inner
        });
        let (cancel, save) = modal.inner;
        if save {
            self.core.set_project_setup(&project, &command);
        }
        if save || cancel || modal.should_close() {
            ctx.data_mut(|data| data.remove::<(String, String)>(id));
        } else {
            ctx.data_mut(|data| data.insert_temp(id, (project, command)));
        }
    }

    pub(super) fn removal_modal(&mut self, ctx: &egui::Context) {
        let id = egui::Id::new(REMOVE);
        let Some(project) = ctx.data(|data| data.get_temp::<String>(id)) else { return };
        let found = {
            let st = self.core.lock();
            st.project(&project).map(|p| (p.name.clone(), st.threads.iter().filter(|t| t.project == project).count()))
        };
        let Some((name, count)) = found else {
            ctx.data_mut(|data| data.remove::<String>(id));
            ctx.data_mut(|data| data.remove::<Phase>(id.with("phase")));
            return self.forget(Some(&project));
        };
        let (core, pid) = (self.core.clone(), project.clone());
        let run: Run = Arc::new(move |anyway| if anyway { core.remove_project_anyway(&pid); Ok(()) } else { core.remove_project(&pid) });
        let history = if count == 1 { "Its thread and history".into() } else { format!("Its {count} threads and their history") };
        let title = format!("Remove “{name}” from leo?");
        let body = format!("{history} will be deleted from leo. The folder on disk is not touched.");
        if let Some(done) = guarded_modal(ctx, id, &title, &body, "Remove", run) {
            ctx.data_mut(|data| data.remove::<String>(id));
            if done {
                self.forget(Some(&project));
            }
        }
    }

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

const OLDER_SECS: i64 = 7 * 86_400;

/// (working, waiting for the person) among every agent below `lead`.
fn agent_counts(lead: &str, threads: &[Thread]) -> (usize, usize) {
    threads.iter().filter(|t| t.parent.as_deref() == Some(lead)).fold((0, 0), |(running, waiting), t| {
        let (below_running, below_waiting) = agent_counts(&t.id, threads);
        let needs = t.status == Status::WaitingApproval;
        (running + below_running + usize::from(t.busy() && !needs), waiting + below_waiting + usize::from(needs))
    })
}

fn is_older(t: &Thread, now: i64) -> bool {
    !t.busy() && t.last_active > 0 && t.last_active <= now.saturating_sub(OLDER_SECS)
}

impl App {
    pub(super) fn sidebar_wants_escape(&self, ctx: &egui::Context) -> bool {
        ctx.data(|data| {
            data.get_temp::<String>(egui::Id::new(DELETE)).is_some()
                || data.get_temp::<String>(egui::Id::new(REMOVE)).is_some()
                || data.get_temp::<(String, String)>(egui::Id::new(RENAME)).is_some()
                || data.get_temp::<(String, String)>(egui::Id::new(PROJECT_RENAME)).is_some()
                || data.get_temp::<(String, String)>(egui::Id::new(SETUP)).is_some()
                || data.get_temp::<String>(egui::Id::new(FILTER)).is_some_and(|filter| !filter.is_empty())
        }) || ctx.memory(|memory| memory.has_focus(egui::Id::new(FILTER_EDIT)))
    }

    pub(super) fn sidebar_toggle(&mut self, ui: &mut Ui) {
        let (rect, r) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::click());
        let color = if r.hovered() { p().text } else { p().muted };
        ui.put(rect, egui::Label::new(ico(icon::SIDEBAR_SIMPLE).color(color)).selectable(false));
        self.hot.insert("sidebar-toggle", rect);
        let verb = if self.sidebar_hidden { "Show" } else { "Hide" };
        if r.on_hover_text(format!("{verb} sidebar {}", self.keys.label(Action::Sidebar))).clicked() {
            self.sidebar_hidden = !self.sidebar_hidden;
        }
    }

    fn thread_unread(&self, t: &Thread) -> bool {
        !t.busy() && t.status != Status::Cancelled && t.turn > self.seen_turn.get(&t.id).copied().unwrap_or_default()
    }

    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        let open = !self.sidebar_hidden;
        let frame = Frame::new().fill(p().ground).inner_margin(Margin { left: 8, right: 8, top: 0, bottom: 12 });
        ResizePanel::Sidebar
            .show(ui, open, self.core.clone(), frame, |ui| {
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
                self.sidebar_toggle(&mut head_ui);
                head_ui.add_space(2.0);
                blot(&mut head_ui, 18.0, ink);
                head_ui.label(RichText::new("Leo Code").font(medium(15.0)).color(p().text));
                ui.add_space(4.0);
                if row(ui, "New thread", false, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::PLUS).color(p().faint)));
                    ui.label(RichText::new("New thread").color(p().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, &self.keys.label(Action::NewThread)));
                })
                .clicked()
                {
                    self.new_thread();
                }
                let setting_up = self.cloning.as_ref().map(|cloning| cloning.summary());
                if row(ui, "Open project", false, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::FOLDER_SIMPLE).color(p().faint)));
                    match &setting_up {
                        Some((status, failed)) => {
                            let ink = if *failed { p().bad } else { p().agent };
                            ui.add(egui::Label::new(RichText::new(status).color(ink)).truncate().selectable(false));
                        }
                        None => {
                            ui.label(RichText::new("Open project").color(p().muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, &self.keys.label(Action::OpenProject)));
                        }
                    }
                })
                .clicked()
                {
                    self.open_project();
                }
                let (live_agents, waiting_agents) = {
                    let st = self.core.lock();
                    st.threads.iter().filter(|t| !t.archived && t.busy()).fold((0usize, 0usize), |(b, w), t| {
                        (b + 1, w + usize::from(t.status == Status::WaitingApproval))
                    })
                };
                let on_agents = self.show_agents && !self.history;
                let agents = row(ui, "Agents", on_agents, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::USERS_THREE).color(if live_agents > 0 { p().agent } else { p().faint })));
                    ui.label(RichText::new("Agents").color(if on_agents { p().text } else { p().muted }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        keycap(ui, &self.keys.label(Action::Agents));
                        if live_agents > 0 {
                            let badge = if waiting_agents > 0 { format!("{waiting_agents}!") } else { live_agents.to_string() };
                            ui.label(RichText::new(badge).font(medium(11.5)).color(p().agent));
                        }
                    });
                });
                self.hot.insert("agents", agents.rect);
                if agents.clicked() {
                    self.toggle_agents();
                }
                let on_history = self.show_agents && self.history;
                let history = row(ui, "History", on_history, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::CLOCK_COUNTER_CLOCKWISE).color(p().faint)));
                    ui.label(RichText::new("History").color(if on_history { p().text } else { p().muted }));
                });
                self.hot.insert("history", history.rect);
                if history.clicked() {
                    self.toggle_overview(true);
                }
                ui.add_space(4.0);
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
                                || data.remove_temp::<(String, String)>(egui::Id::new(SETUP)).is_some()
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
                        .hint_text("Filter threads and projects")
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
                let filtering = !filter.is_empty();
                let scope: Vec<_> = threads.iter().filter(|t| filtering || !(t.archived || closed.contains(t.project.as_str()))).collect();
                let shown_projects: Vec<_> = projects.iter().filter(|proj| filtering || !proj.archived).collect();
                let standing = |t: &Thread| t.captain.as_ref().is_some_and(|c| c.home.is_none());
                let is_captain: HashSet<&str> = threads.iter().filter(|t| standing(t)).map(|t| t.id.as_str()).collect();
                let captains: Vec<&Thread> = scope.iter().copied().filter(|t| standing(t)).collect();
                let scope: Vec<&Thread> = scope.into_iter().filter(|t| !is_captain.contains(t.id.as_str()) && !t.parent.as_deref().is_some_and(|p| is_captain.contains(p))).collect();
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
                let collapsed_id = egui::Id::new(COLLAPSED);
                let mut collapsed = ui.data(|data| data.get_temp::<HashSet<String>>(collapsed_id)).unwrap_or_default();
                let signed_in = self.signed_in();
                let limits: Vec<_> = {
                    let st = self.core.lock();
                    Provider::ALL.into_iter().zip(signed_in).filter(|(pr, _)| st.settings.prefs(*pr).enabled).flat_map(|(pr, signed_in)| {
                        let mut rows: Vec<_> = plan_limits(&st, pr).into_iter().map(|l| (pr, Some(l))).collect();
                        if rows.is_empty() && signed_in {
                            rows.push((pr, None));
                        }
                        rows
                    }).collect()
                };
                let footer = limits.len() as f32 * 24.0 + if limits.is_empty() { 0.0 } else { 4.0 } + 52.0;
                egui::ScrollArea::vertical().id_salt("projects").max_height((ui.available_height() - footer).max(0.0))
                    .auto_shrink(false).show(ui, |ui| {
                        if !filtering {
                            self.captain_rows(ui, &captains, &threads);
                        }
                        for proj in shown_projects {
                            if !filtering || proj.name.to_lowercase().contains(&query)
                                || scope.iter().any(|t| t.project == proj.id && visible.contains(t.id.as_str()))
                            {
                                self.project_section(ui, proj, &scope, &threads, &visible, filtering, &mut collapsed);
                            }
                        }
                    });
                ui.data_mut(|data| data.insert_temp(collapsed_id, collapsed));
                if let Some(id) = ui.data(|data| data.get_temp::<String>(delete_id)) {
                    if let Some(t) = threads.iter().find(|t| t.id == id) {
                        let (core, tid) = (self.core.clone(), id.clone());
                        let run: Run = Arc::new(move |anyway| if anyway { core.delete_anyway(&tid); Ok(()) } else { core.delete(&tid) });
                        let title = format!("Delete “{}”?", t.title);
                        if let Some(done) = guarded_modal(ui.ctx(), delete_id, &title, "This permanently clears its history and its workers.", "Delete", run) {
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
                // What is left of each plan, always in view, so a spent window is never a surprise.
                if !limits.is_empty() {
                    ui.add_space(4.0);
                }
                for (provider, limit) in &limits {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::hover());
                    let y = rect.center().y;
                    provider_logo(*provider, 12.0).paint_at(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0, y), egui::vec2(12.0, 12.0)));
                    let Some((window, remaining, reset)) = limit else {
                        ui.painter().text(egui::pos2(rect.left() + 26.0, y), egui::Align2::LEFT_CENTER, "no usage yet", mono(11.0), p().faint);
                        resp.on_hover_text(format!("{} is signed in; its limits show after it has run", provider.name()));
                        continue;
                    };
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
                if row(ui, "Settings", self.show_settings, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::GEAR_SIX).color(p().faint)));
                    ui.label(RichText::new("Settings").color(p().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, &self.keys.label(Action::Settings)));
                })
                .clicked()
                {
                    self.toggle_settings();
                }
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn project_section(
        &mut self,
        ui: &mut Ui,
        proj: &Project,
        threads: &[&Thread],
        all: &[Thread],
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
        let (caret, badge, label, more) = ui
            .scope(|ui| {
                ui.spacing_mut().interact_size.y = 20.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add_space(4.0);
                    let caret = ui.add_sized(
                        [24.0, 24.0],
                        egui::Label::new(
                            ico(if folded { icon::CARET_RIGHT } else { icon::CARET_DOWN }).size(12.0).color(p().faint),
                        )
                        .sense(Sense::click()),
                    );
                    caret.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if folded { "Expand project" } else { "Collapse project" }));
                    let badge = self.project_icon(ui, proj, 18.0);
                    ui.add_space(4.0);
                    let label = if let Some(name) = &mut draft {
                        ui.add(
                            egui::TextEdit::singleline(name)
                                .id(project_edit_id)
                                .font(egui::TextStyle::Small)
                                .desired_width(f32::INFINITY),
                        )
                    } else {
                        let size = egui::vec2((ui.available_width() - 27.0).max(0.0), 24.0);
                        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                            ui.set_min_size(size);
                            ui.add(egui::Label::new(RichText::new(&proj.name).size(14.0).color(if selected_project { p().text } else { p().muted }))
                                .truncate().sense(Sense::click()))
                        }).inner
                    };
                    let more = draft.is_none().then(|| {
                        let button = ui.add_sized([23.0, 20.0], egui::Button::new(ico(icon::DOTS_THREE).color(p().muted)).frame(false));
                        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Project actions"));
                        button.on_hover_text("Project actions")
                    });
                    (caret, badge, label, more)
                })
                .inner
            })
            .inner;
        if badge.clicked() && !proj.archived {
            self.select_project(proj.id.clone());
        }
        if caret.clicked() && !collapsed.remove(&proj.id) {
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
            if label.clicked() && !proj.archived {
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
                if ui.button("Worktree setup…").clicked() {
                    ui.data_mut(|data| data.insert_temp(egui::Id::new(SETUP), (proj.id.clone(), proj.setup.clone())));
                    ui.close();
                }
                if ui.button(if proj.archived { "Reopen project" } else { "Close project" }).clicked() {
                    self.core.set_project_archived(&proj.id, !proj.archived);
                    if proj.archived {
                        self.select_project(proj.id.clone());
                    } else if self.project.as_deref() == Some(&proj.id) {
                        self.project = self.core.lock().projects.iter().find(|p| !p.archived).map(|p| p.id.clone());
                        self.thread = None;
                        self.compare = None;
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
                        let _ = std::process::Command::new("open").arg("-R").arg(path).status();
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
        let archived_leads = all.iter().filter(|t| t.project == proj.id && t.parent.is_none() && t.archived).count();
        let mut leads: Vec<_> = project_threads.into_iter().filter(|t| t.parent.is_none() && visible.contains(t.id.as_str())).rev().collect();
        for i in 1..leads.len() {
            if leads[i].pair.is_some() && leads[i].pair == leads[i - 1].pair {
                leads.swap(i - 1, i);
            }
        }
        if leads.is_empty() {
            let empty_msg = if archived_leads > 0 && !filtering {
                format!("No active threads · {archived_leads} in History")
            } else {
                "No threads yet".to_string()
            };
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(empty_msg).color(p().faint)).truncate());
            });
        }
        let now = crate::core::unix_now();
        let stale = |t: &Thread| {
            !filtering && is_older(t, now) && self.thread.as_deref() != Some(t.id.as_str()) && !self.thread_unread(t) && agent_counts(&t.id, all) == (0, 0)
        };
        let (older, recent): (Vec<_>, Vec<_>) = leads.into_iter().partition(|t| {
            stale(t) && all.iter().filter(|x| x.id != t.id && t.pair.is_some() && x.pair == t.pair).all(&stale)
        });
        self.thread_rows(ui, &recent, all);
        if !older.is_empty() {
            egui::CollapsingHeader::new(RichText::new(format!("Show {} older", older.len())).size(12.0).color(p().muted))
                .id_salt((&proj.id, "older-threads"))
                .icon(|ui, openness, response| {
                    let glyph = if openness > 0.5 { icon::CARET_DOWN } else { icon::CARET_RIGHT };
                    ui.painter().text(response.rect.center(), egui::Align2::CENTER_CENTER, glyph, crate::theme::icon_font(12.0), p().faint);
                })
                .show(ui, |ui| self.thread_rows(ui, &older, all));
        }
    }

    fn thread_rows(&mut self, ui: &mut Ui, list: &[&Thread], all: &[Thread]) {
        for (i, t) in list.iter().enumerate() {
            let paired = t.pair.is_some() && list.iter().any(|x| x.id != t.id && x.pair == t.pair);
            if paired && (i == 0 || list[i - 1].pair != t.pair) {
                self.pair_row(ui, t);
            }
            self.thread_row(ui, t, all, paired);
        }
    }

    fn pair_row(&mut self, ui: &mut Ui, t: &Thread) {
        let Some(pair) = t.pair.clone() else { return };
        let selected = !self.show_agents && self.compare.as_ref().is_some_and(|c| c.pair == pair);
        let color = if selected { p().text } else { p().muted };
        let resp = row(ui, &format!("Compare: {}", t.title), selected, 0.0, |ui| {
            ui.add_sized([10.0, 16.0], egui::Label::new(ico(icon::GIT_FORK).size(13.0).color(p().faint)));
            ui.add(egui::Label::new(RichText::new(&t.title).color(color)).truncate());
        });
        self.hot.insert("pair", resp.rect);
        if resp.on_hover_text("Compare the two attempts").clicked() {
            self.open_compare(t.project.clone(), pair);
        }
    }

    fn thread_row(&mut self, ui: &mut Ui, t: &Thread, all: &[Thread], paired: bool) {
        let open = self.thread.as_deref().filter(|_| !self.show_agents);
        let selected = open.is_some_and(|open| {
            std::iter::successors(all.iter().find(|x| x.id == open), |x| all.iter().find(|p| Some(&p.id) == x.parent.as_ref()))
                .any(|x| x.id == t.id)
        });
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
            return;
        }
        let model = paired.then(|| model_label(&self.core.lock(), &t.model));
        let mut title_rect = None;
        let mut edit = None;
        let mut archive = false;
        let unread = !t.archived && !selected && self.thread_unread(t);
        let (working, waiting) = agent_counts(&t.id, all);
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
        let wide = ui.available_width() >= 240.0;
        let resp = row(ui, &t.title, selected, if paired { 16.0 } else { 0.0 }, |ui| {
            if draft.is_none() && !ui.is_rect_visible(ui.max_rect()) {
                return;
            }
            let hovered = ui.rect_contains_pointer(ui.max_rect());
            let mark = if t.busy() {
                blot(ui, 10.0, if t.archived { p().faint } else { p().agent })
            } else {
                dot(ui, if t.archived { p().faint } else { status_color(t) })
            };
            if let Some((word, color)) = word {
                // "Needs you" is the one status that asks for action, so it always pairs colour with text.
                if wide || t.status == Status::WaitingApproval {
                    ui.label(RichText::new(word).size(12.0).color(color));
                } else {
                    mark.on_hover_text(word);
                }
            }
            if let Some(c) = &t.captain {
                super::sprites::sprite(ui, &c.sprite, 16.0, super::sprites::Pose::Still);
            } else {
                let name = t.name.split(' ').next().unwrap_or("");
                ui.label(RichText::new(name).size(16.0).color(if t.archived { p().faint } else { p().muted })).on_hover_text(&t.name);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if hovered && draft.is_none() {
                    let label = if t.archived { "Unarchive" } else { "Archive" };
                    let button = ui.add_sized([20.0, 20.0], egui::Button::new(ico(icon::ARCHIVE).color(p().muted)).frame(false));
                    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                    archive = button.on_hover_text(label).clicked();
                } else {
                    let logo = provider_logo(t.provider, 13.0);
                    let logo = if t.archived {
                        logo.tint(p().faint)
                    } else if t.provider == Provider::Codex {
                        logo.tint(if selected { p().muted } else { p().faint })
                    } else {
                        logo
                    };
                    ui.add(logo).on_hover_text(t.provider.name());
                }
                if t.archived {
                    ui.label(RichText::new("archived").size(12.0).color(p().faint));
                }
                for (count, glyph, color, what) in [(waiting, icon::WARNING, p().agent, "need you"), (working, icon::CIRCLE_NOTCH, p().muted, "working")] {
                    if count > 0 {
                        ui.label(RichText::new(count.to_string()).size(12.0).color(color)).on_hover_text(format!("Agents {what}: {count}"));
                        ui.label(ico(glyph).size(12.0).color(color));
                    }
                }
                if let Some((done, total)) = t.harness.progress().filter(|(done, total)| t.busy() || done < total) {
                    ui.label(RichText::new(format!("{done}/{total}")).size(12.0).color(p().faint)).on_hover_text("Plan steps done");
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if let Some(title) = &mut draft {
                        edit = Some(ui.add(egui::TextEdit::singleline(title).id(edit_id).desired_width(f32::INFINITY).text_color(color)));
                    } else {
                        let title = RichText::new(model.as_deref().unwrap_or(&t.title)).color(color);
                        let title = if unread { title.font(medium(egui::TextStyle::Body.resolve(ui.style()).size)) } else { title };
                        title_rect = Some(ui.add(egui::Label::new(title).truncate()).rect);
                    }
                });
            });
        });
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
            if ui.button("Copy title").clicked() {
                ui.ctx().copy_text(t.title.clone());
                ui.close();
            }
            if ui.button("Rename").clicked() {
                rename = true;
                ui.close();
            }
            if ui.button(if t.archived { "Unarchive" } else { "Archive" }).clicked() {
                archive = true;
                ui.close();
            }
            if ui.button("Delete").clicked() {
                ui.data_mut(|data| data.insert_temp(egui::Id::new(DELETE), t.id.clone()));
                ui.close();
            }
        });
        if archive {
            self.core.set_archived(&t.id, !t.archived);
            if !t.archived {
                self.toast_with_action(format!("Archived “{}”", t.title), "Undo", ToastAction::Unarchive(t.id.clone()));
            }
        } else if resp.clicked() {
            self.open_thread(t.project.clone(), t.id.clone());
        }
        if rename {
            ui.data_mut(|data| data.insert_temp(rename_id, (t.id.clone(), t.title.clone())));
            ui.memory_mut(|memory| memory.request_focus(edit_id));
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
    fn agent_counts_cover_nested_workers_and_idle_leads_age_out() {
        let thread = |id: &str, parent: Option<&str>, status: &str| -> Thread {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "p", "parent": parent, "title": id,
                "provider": "codex", "model": "default", "status": status
            }))
            .unwrap()
        };
        let mut threads = vec![
            thread("lead", None, "Idle"),
            thread("worker", Some("lead"), "Running"),
            thread("nested", Some("worker"), "WaitingApproval"),
            thread("done", Some("lead"), "Idle"),
        ];
        assert_eq!(agent_counts("lead", &threads), (1, 1));
        assert!(!is_older(&threads[0], OLDER_SECS * 2));
        threads[0].last_active = 1;
        assert!(is_older(&threads[0], OLDER_SECS + 1));
        assert!(!is_older(&threads[0], OLDER_SECS));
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
        let threads = [
            thread("root", None, "Parent"),
            thread("worker", Some("root"), "Worker"),
            thread("nested", Some("worker"), "Build API"),
            thread("sibling", Some("root"), "Research"),
        ];
        let threads = threads.each_ref();
        assert_eq!(matching_threads(&threads, &[], "bUiLd"), HashSet::from(["root", "worker", "nested"]));
        let project = Project { id: "p".into(), name: "Acme".into(), path: "/tmp".into(), archived: false, setup: String::new(), scripts: vec![] };
        assert_eq!(matching_threads(&threads, &[project], "acm").len(), 4);
    }
}

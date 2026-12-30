use super::*;

pub(super) const FILTER: &str = "sidebar-filter";
const RENAME: &str = "sidebar-rename";
pub(super) const DELETE: &str = "sidebar-delete";
const COLLAPSED: &str = "sidebar-collapsed";
const PROJECT_RENAME: &str = "sidebar-project-rename";
pub(super) const REMOVE: &str = "sidebar-remove-project";
pub(super) const FILTER_EDIT: &str = "sidebar-filter-edit";
/// Below this height the menu scrolls with the threads and usage takes one line, or no thread would fit.
const SHORT_WINDOW: f32 = 640.0;

pub(super) struct SidebarList {
    revision: u64,
    projects: Vec<Project>,
    threads: Vec<Thread>,
    index: HashMap<String, usize>,
    questions: HashSet<String>,
    agents: HashMap<String, (usize, usize)>,
}

impl SidebarList {
    fn get(&self, id: &str) -> Option<&Thread> {
        self.index.get(id).map(|&at| &self.threads[at])
    }

    fn agents(&self, lead: &str) -> (usize, usize) {
        self.agents.get(lead).copied().unwrap_or_default()
    }
}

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
        let shown = id.with("shown");
        let frame = ctx.cumulative_frame_nr();
        let was_open = ctx.data(|data| data.get_temp::<u64>(shown)).is_some_and(|last| last + 1 == frame);
        ctx.data_mut(|data| data.insert_temp(shown, frame));
        if !was_open && let Some(focused) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(focused));
        }
        let modal = dialog(ctx, id).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(220.0, 380.0));
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(ico(icon::TRASH).size(16.0).color(p().bad));
                ui.add(egui::Label::new(RichText::new(title).font(medium(16.0)).color(p().text)).wrap());
            });
            let body = match &phase {
                Phase::Ask => body.to_string(),
                Phase::Working(_, anyway) => if *anyway { "Deleting…" } else { "Checking…" }.to_string(),
                Phase::Refused(reason) => format!("{reason}. Delete anyway? This removes the worktree and its uncommitted or unmerged work. The project folder stays."),
            };
            ui.add(egui::Label::new(RichText::new(body).color(p().muted)).wrap());
            if working {
                return (false, false);
            }
            let asking = matches!(phase, Phase::Ask);
            let enter = asking && was_open && ctx.memory(|m| m.focused()).is_none() && ctx.input_mut(|i| {
                let fresh = i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, .. }));
                fresh && i.consume_key(egui::Modifiers::NONE, Key::Enter)
            });
            ui.add_space(6.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (label, key) = if asking { (verb, "↵") } else { ("Delete anyway", "") };
                let go = dialog_button(ui, label, key, true).clicked() || enter;
                let cancel = dialog_button(ui, "Cancel", "esc", false).clicked();
                (cancel, go)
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

pub(super) fn toggle_x(ui: &Ui) -> f32 {
    let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
    if full || !cfg!(target_os = "macos") { 20.0 } else { 84.0 / ui.ctx().zoom_factor().min(1.0) }
}

impl App {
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
        let history = match count {
            0 => "Its schedules and saved memory".into(),
            1 => "Its thread, schedules, and saved memory".into(),
            n => format!("Its {n} threads, schedules, and saved memory"),
        };
        let title = format!("Remove “{name}” from leo?");
        let body = format!("{history} are removed from leo. The folder on disk stays.");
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
    if query.is_empty() {
        return threads.iter().map(|t| t.id.as_str()).collect();
    }
    let by_id: HashMap<&str, &Thread> = threads.iter().map(|t| (t.id.as_str(), *t)).collect();
    let named: HashSet<&str> = projects.iter().filter(|p| p.name.to_lowercase().contains(&query)).map(|p| p.id.as_str()).collect();
    let mut visible = HashSet::new();
    for t in threads.iter().copied().filter(|t| named.contains(t.project.as_str()) || t.title.to_lowercase().contains(&query)) {
        let mut ancestor = Some(t);
        while let Some(thread) = ancestor.filter(|thread| visible.insert(thread.id.as_str())) {
            ancestor = thread.parent.as_deref().and_then(|id| by_id.get(id).copied());
        }
    }
    visible
}

/// (working, waiting for the person) among every agent below each lead; leads with neither are left out.
pub(super) fn agent_counts(threads: &[Thread]) -> HashMap<&str, (usize, usize)> {
    let parents: HashMap<&str, Option<&str>> = threads.iter().map(|t| (t.id.as_str(), t.parent.as_deref())).collect();
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for t in threads.iter().filter(|t| t.busy()) {
        let needs = t.status == Status::WaitingApproval;
        let mut lead = t.parent.as_deref();
        for _ in 0..threads.len() {
            let Some(id) = lead else { break };
            let (running, waiting) = counts.entry(id).or_default();
            *running += usize::from(!needs);
            *waiting += usize::from(needs);
            lead = parents.get(id).copied().flatten();
        }
    }
    counts
}

fn pair_ids(t: &Thread, all: &[Thread]) -> Vec<String> {
    all.iter().filter(|other| other.id == t.id || (t.pair.is_some() && other.pair == t.pair)).map(|other| other.id.clone()).collect()
}

pub(super) fn arrange(leads: Vec<&Thread>, sort: SidebarSort, needs_you: impl Fn(&Thread) -> bool, unread: impl Fn(&Thread) -> bool) -> Vec<&Thread> {
    let mut sorted = leads.clone();
    match sort {
        SidebarSort::Created => {}
        SidebarSort::Recent => sorted.sort_by_key(|t| std::cmp::Reverse(if t.busy() { i64::MAX } else { t.last_active })),
        SidebarSort::Alphabetical => sorted.sort_by_cached_key(|t| t.title.to_lowercase()),
        SidebarSort::Status => sorted.sort_by_key(|t| match t.status {
            Status::WaitingApproval => 0,
            _ if needs_you(t) => 0,
            Status::Failed => 1,
            Status::Running | Status::Stopping => 2,
            _ if unread(t) => 3,
            _ => 4,
        }),
    }
    sorted.sort_by_key(|t| !t.pinned);
    let mut out: Vec<&Thread> = Vec::with_capacity(sorted.len());
    for t in sorted {
        if t.pair.is_none() {
            out.push(t);
        } else if !out.iter().any(|seen| seen.id == t.id) {
            out.extend(leads.iter().rev().copied().filter(|other| other.pair == t.pair && other.pinned == t.pinned));
        }
    }
    out
}

fn worktree_branch(st: &State, t: &Thread) -> Option<String> {
    t.cwd.as_deref().filter(|cwd| cwd.contains("/.leo/worktrees/")).map(|cwd| st.branch_of(cwd))
}

fn menu_heading(ui: &mut Ui, text: &str) {
    Frame::new().inner_margin(Margin { left: 10, right: 10, top: 4, bottom: 0 }).show(ui, |ui| ui.label(tag(text)));
}

fn menu_check(ui: &mut Ui, label: &str, on: bool) -> egui::Response {
    let response = ui.add(egui::Button::new(label).right_text(ico(if on { icon::CHECK } else { "" }).color(p().text)));
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, label));
    response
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
        let verb = if self.sidebar_hidden { "Show" } else { "Hide" };
        if r.on_hover_text(format!("{verb} sidebar")).clicked() {
            self.sidebar_hidden = !self.sidebar_hidden;
        }
    }

    fn sidebar_list(&mut self) -> Arc<SidebarList> {
        if let Some(list) = self.listed.as_ref().filter(|list| list.revision == self.core.revision()) {
            return list.clone();
        }
        let list = {
            let st = self.core.lock();
            let questions = st.threads.iter().filter(|t| t.status == Status::WaitingApproval && t.items.iter().rev().any(|i| {
                matches!(i.kind, Kind::Approval { answer: None, .. }) && i.text == crate::state::QUESTION
            })).map(|t| t.id.clone()).collect();
            let threads: Vec<Thread> = st.threads.iter().map(|t| {
                let mut summary = t.list_entry();
                // The sidebar needs to know whether an answer exists without copying its text.
                summary.final_text = t.final_text.as_ref().map(|_| String::new());
                summary
            }).collect();
            let index = threads.iter().enumerate().map(|(at, t)| (t.id.clone(), at)).collect();
            let agents = agent_counts(&threads).into_iter().map(|(id, counts)| (id.to_string(), counts)).collect();
            Arc::new(SidebarList { revision: self.core.revision(), projects: st.projects.clone(), threads, index, agents, questions })
        };
        self.listed = Some(list.clone());
        list
    }

    pub(super) fn thread_unread(&self, t: &Thread) -> bool {
        t.unread || (!t.busy() && t.status != Status::Cancelled && t.turn > self.seen_turn.get(&t.id).copied().unwrap_or_default())
    }

    fn needs_you(&self, t: &Thread, waiting: usize) -> bool {
        t.parent.is_none() && !t.archived && !t.settled && !t.worktree_pending
            && (waiting > 0 || t.status == Status::WaitingApproval || (t.status == Status::Idle && self.thread_unread(t) && (t.unread || t.final_text.is_some())))
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        let button = ui.add(egui::Button::new(ico(icon::SLIDERS_HORIZONTAL).color(p().muted)).frame_when_inactive(false).min_size(egui::vec2(28.0, 32.0)));
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Sort and display"));
        let button = button.on_hover_text("Sort and display");
        self.hot.insert("sidebar-view", button.rect);
        egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            menu_rows(ui);
            ui.set_min_width(220.0);
            let saved = self.core.lock().settings.clone();
            let mut next = saved.clone();
            menu_heading(ui, "Sort threads by");
            for (sort, label) in [
                (SidebarSort::Recent, "Recent activity"),
                (SidebarSort::Created, "Newest created"),
                (SidebarSort::Alphabetical, "Alphabetical"),
                (SidebarSort::Status, "Status (needs you first)"),
            ] {
                if menu_check(ui, label, next.sidebar_sort == sort).clicked() {
                    next.sidebar_sort = sort;
                }
            }
            ui.separator();
            menu_heading(ui, "Show on each row");
            for (label, on) in [("Status word", &mut next.row_status), ("Plan progress", &mut next.row_plan), ("Worktree branch", &mut next.row_branch)] {
                if menu_check(ui, label, *on).clicked() {
                    *on = !*on;
                }
            }
            if next != saved {
                self.core.save_settings(next);
            }
        });
    }

    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        if let Some(ids) = self.settle_job.as_ref().and_then(details::take) {
            self.settle_job = None;
            if ids.is_empty() {
                self.toast_as(Tone::Good, "No finished threads to settle");
            } else {
                let threads = if ids.len() == 1 { "thread" } else { "threads" };
                self.toast_with_action(format!("Settled {} {threads}", ids.len()), "Undo", ToastAction::Unsettle(ids));
            }
        }
        let open = !self.sidebar_hidden;
        let frame = Frame::new().fill(p().ground).inner_margin(Margin { left: 8, right: 8, top: 0, bottom: 12 });
        ResizePanel::Sidebar
            .show(ui, open, self.core.clone(), frame, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                // The leo mark is the one living mark: it breathes (opacity only) while any agent works.
                let working = self.core.lock().threads.iter().any(|t| t.busy());
                let ink = if working { p().text.gamma_multiply(breathe(ui.ctx())) } else { p().text };
                // The head shares the 52px top bar with the traffic lights, which leave in full screen.
                let lead = (ui.available_width() - 139.0).max(toggle_x(ui) - 8.0);
                let (head, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), Sense::click_and_drag());
                window_drag(ui, &resp);
                let sidebar_shown = ui.ctx().animate_bool_responsive(egui::Id::new("sidebar").with("animation"), !self.sidebar_hidden);
                let head_fade = ((sidebar_shown - 0.3) / 0.7).clamp(0.0, 1.0);
                let mut head_ui = ui.new_child(egui::UiBuilder::new().max_rect(head).layout(Layout::left_to_right(Align::Center)));
                head_ui.multiply_opacity(head_fade);
                head_ui.add_space(lead);
                head_ui.spacing_mut().item_spacing.x = 6.0;
                // The toggle leads the row, right after the traffic lights, as in macOS sidebar apps.
                self.sidebar_toggle(&mut head_ui);
                head_ui.add_space(2.0);
                if head.width() > 222.0 {
                    blot(&mut head_ui, 18.0, ink);
                }
                head_ui.label(RichText::new("Leo Code").font(medium(15.0)).color(p().text));
                let short = ui.max_rect().height() < SHORT_WINDOW;
                let room = (ui.available_height() - 52.0).max(0.0);
                if short {
                    egui::ScrollArea::vertical().id_salt("sidebar-short").max_height(room).auto_shrink(false).show(ui, |ui| self.sidebar_body(ui, None));
                } else {
                    let end = ui.cursor().top() + room;
                    self.sidebar_body(ui, Some(end));
                }
                ui.add_space(4.0);
                let (divider, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.0), Sense::hover());
                ui.painter().hline(divider.x_range(), divider.center().y, Stroke::new(1.0, p().line));
                let attention = schedules::attention(&self.core.lock());
                let usage = self.core.lock().settings.sidebar_usage;
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if usage {
                        self.usage_button(ui);
                    }
                    if icon_button(ui, icon::GIT_PULL_REQUEST, "Pull requests", false, self.project.is_some()).on_hover_text("Pull requests").clicked() {
                        self.sidebar_pulls(None);
                    }
                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::top_down(Align::Min), |ui| {
                        if row(ui, "Settings", self.show_settings, 0.0, |ui| {
                            ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::GEAR_SIX).color(p().faint)));
                            ui.label(RichText::new("Settings").color(p().muted));
                            schedules::badge(ui, attention);
                        })
                        .clicked()
                        {
                            self.toggle_settings();
                        }
                    });
                });
            });
    }

    fn sidebar_menu(&mut self, ui: &mut Ui) {
        if let Some((status, failed)) = self.cloning.as_ref().map(|cloning| cloning.summary()) {
            let ink = if failed { p().bad } else { p().agent };
            if ui.add(egui::Label::new(RichText::new(status).color(ink)).truncate().sense(Sense::click())).clicked() {
                self.open_project();
            }
        }
        let (live_agents, waiting_agents) = {
            let st = self.core.lock();
            st.threads.iter().filter(|t| !t.archived && !t.is_side_chat() && t.busy()).fold((0usize, 0usize), |(b, w), t| {
                (b + 1, w + usize::from(t.status == Status::WaitingApproval))
            })
        };
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            for (key, label, glyph, history) in [("agents", "Agents", icon::USERS_THREE, false), ("history", "History", icon::CLOCK_COUNTER_CLOCKWISE, true)] {
                let on = self.show_agents && self.history == history;
                let mut text = egui::text::LayoutJob::default();
                text.append(glyph, 0.0, egui::TextFormat { font_id: icon_font(14.0), color: if !history && live_agents > 0 { p().agent } else { p().muted }, ..Default::default() });
                text.append(label, 5.0, egui::TextFormat { font_id: medium(13.0), color: p().text, ..Default::default() });
                if !history && live_agents > 0 && width > 102.0 {
                    let badge = if waiting_agents > 0 { format!("{waiting_agents}!") } else { live_agents.to_string() };
                    text.append(&badge, 5.0, egui::TextFormat { font_id: medium(11.5), color: p().agent, ..Default::default() });
                }
                let button = ui.add_sized([width, 29.0], egui::Button::new(text).fill(if on { p().soft() } else { p().raised }));
                button.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, label));
                self.hot.insert(key, button.rect);
                if button.clicked() {
                    if history { self.toggle_overview(true); } else { self.toggle_agents(); }
                }
            }
        });
    }

    /// The menu, the filter and the list. The list scrolls by itself down to `end`; with no `end` a short window
    /// scrolls all three together and the filter stops at the top.
    fn sidebar_body(&mut self, ui: &mut Ui, end: Option<f32>) {
        let whole = ui.clip_rect();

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
        let count = !filter.is_empty() && ui.available_width() > 265.0;
        let search_icon = ui.available_width() > 236.0;
        let margin = Margin { left: if search_icon { 30 } else { 8 }, right: if count { 76 } else { 6 }, top: pad, bottom: pad };
        let (place, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::hover());
        let bar = place.translate(egui::vec2(0.0, (whole.top() - place.top()).max(0.0)));
        let edit = {
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(Layout::right_to_left(Align::Center)));
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_button(ui, icon::NOTE_PENCIL, "New thread", false, true).on_hover_text("New thread").clicked() {
                self.new_thread();
            }
            if icon_button(ui, icon::FOLDER_SIMPLE, "Open project", false, true).on_hover_text("Open project").clicked() {
                self.open_project();
            }
            self.view_menu(ui);
            ui.add(egui::TextEdit::singleline(&mut filter)
                .id(edit_id)
                .hint_text(if ui.available_width() < 120.0 { "Search" } else { "Search threads" })
                .background_color(p().tint)
                .margin(margin)
                .desired_width(f32::INFINITY))
        };
        if search_icon {
            ui.painter().text(edit.rect.left_center() + egui::vec2(9.0, 0.0), egui::Align2::LEFT_CENTER, icon::MAGNIFYING_GLASS, icon_font(14.0), p().faint);
        }
        ui.scope(|ui| {
            ui.set_clip_rect(whole.with_min_y(bar.bottom()));
            self.sidebar_menu(ui);
        });
        if edit.changed() {
            ui.data_mut(|data| data.remove::<(String, String)>(rename_id));
        }
        let listed = self.sidebar_list();
        let (projects, threads) = (&listed.projects, &listed.threads);
        let closed: HashSet<&str> = projects.iter().filter(|p| p.archived).map(|p| p.id.as_str()).collect();
        let filtering = !filter.is_empty();
        let scope: Vec<_> = threads.iter().filter(|t| filtering || !(t.archived || closed.contains(t.project.as_str()))).collect();
        let shown_projects: Vec<_> = projects.iter().filter(|proj| filtering || !proj.archived).collect();
        let standing = |t: &Thread| t.captain.as_ref().is_some_and(|c| c.home.is_none());
        let is_captain: HashSet<&str> = threads.iter().filter(|t| standing(t)).map(|t| t.id.as_str()).collect();
        let captains: Vec<&Thread> = scope.iter().copied().filter(|t| standing(t)).collect();
        let scope: Vec<&Thread> = scope.into_iter().filter(|t| !t.is_side_chat() && !is_captain.contains(t.id.as_str()) && !t.parent.as_deref().is_some_and(|p| is_captain.contains(p))).collect();
        let visible = matching_threads(&scope, projects, &filter);
        let query = filter.to_lowercase();
        if filtering {
            let remote_hits = if self.has_linked_macs() { self.remote_palette_threads(&filter).len() } else { 0 };
            let total = visible.len() + remote_hits;
            let hit = total > 0 || shown_projects.iter().any(|proj| proj.name.to_lowercase().contains(&query));
            let text = match total {
                _ if !hit => "No matches".to_string(),
                1 => "1 match".to_string(),
                n => format!("{n} matches"),
            };
            if count {
                ui.painter().text(edit.rect.right_center() - egui::vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, text, medium(12.0), p().faint);
            } else {
                ui.label(RichText::new(text).size(11.5).color(p().faint));
            }
        }
        ui.data_mut(|data| data.insert_temp(filter_id, filter.clone()));
        {
            let st = self.core.lock();
            self.row_fields = (st.settings.row_status, st.settings.row_plan, st.settings.row_branch);
        }
        let collapsed_id = egui::Id::new(COLLAPSED);
        let mut collapsed = ui.data(|data| data.get_temp::<HashSet<String>>(collapsed_id)).unwrap_or_default();
        let has_remote_macs = self.has_linked_macs();
        let (needs, rest): (Vec<_>, Vec<_>) = scope.into_iter().partition(|t| !filtering && self.needs_you(t, listed.agents(&t.id).1));
        let list = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let show_local = if has_remote_macs { self.this_mac_header(ui) } else { true };
            if show_local {
                if !filtering {
                    self.captain_rows(ui, &captains, threads);
                    ui.separator();
                    if !needs.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            ui.label(RichText::new("Needs you").size(12.0).color(p().faint));
                        });
                        let sort = self.core.lock().settings.sidebar_sort;
                        let needs = arrange(needs.into_iter().rev().collect(), sort, |_| false, |t| self.thread_unread(t));
                        ui.push_id("needs", |ui| self.thread_rows(ui, &needs, &listed));
                        ui.separator();
                    }
                }
                for proj in shown_projects {
                    if !filtering || proj.name.to_lowercase().contains(&query)
                        || rest.iter().any(|t| t.project == proj.id && visible.contains(t.id.as_str()))
                    {
                        self.project_section(ui, proj, &rest, &listed, &visible, filtering, &mut collapsed);
                    }
                }
            }
            if has_remote_macs {
                self.remote_mac_sections(ui, &filter);
            }
        };
        match end {
            Some(end) => {
                egui::ScrollArea::vertical().id_salt("projects").max_height((end - ui.cursor().top()).max(0.0)).auto_shrink(false).show(ui, list);
            }
            None => {
                ui.scope(|ui| {
                    ui.set_clip_rect(whole.with_min_y(bar.bottom() + 4.0));
                    list(ui);
                });
            }
        }
        ui.data_mut(|data| data.insert_temp(collapsed_id, collapsed));
        if let Some(id) = ui.data(|data| data.get_temp::<String>(delete_id)) {
            if let Some(t) = threads.iter().find(|t| t.id == id) {
                let body = {
                    let st = self.core.lock();
                    let family = st.family_ids(&id);
                    let workers = family.iter().filter(|fid| st.thread(fid).is_some_and(|x| x.id != id && !x.is_side_chat())).count();
                    let has_worktree = family.iter().any(|fid| st.thread(fid).is_some_and(|x| x.cwd.is_some()));
                    let is_captain = st.thread(&id).is_some_and(State::is_captain_lead);
                    let removed = match (is_captain, workers) {
                        (true, 0) => "Its chat and notes are removed.".into(),
                        (true, 1) => "Its chat, notes, and 1 worker are removed.".into(),
                        (true, n) => format!("Its chat, notes, and {n} workers are removed."),
                        (false, 0) => "The chat is removed.".into(),
                        (false, 1) => "The chat and its worker are removed.".into(),
                        (false, n) => format!("The chat and its {n} workers are removed."),
                    };
                    let kept = if has_worktree { "The project folder and merged commits stay." } else { "The files it changed stay." };
                    format!("{removed} {kept}")
                };
                let (core, tid) = (self.core.clone(), id.clone());
                let run: Run = Arc::new(move |anyway| if anyway { core.delete_anyway(&tid); Ok(()) } else { core.delete(&tid) });
                let title = format!("Delete “{}”?", t.title);
                if let Some(done) = guarded_modal(ui.ctx(), delete_id, &title, &body, "Delete", run) {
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
    }

    #[allow(clippy::too_many_arguments)]
    fn project_section(
        &mut self,
        ui: &mut Ui,
        proj: &Project,
        threads: &[&Thread],
        list: &SidebarList,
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
        let here = selected_project && self.thread.is_none() && !self.page_open() && !self.show_settings;
        let mut header = None;
        let mut settle = false;
        let can_settle = !proj.archived && list.threads.iter().any(|t| t.project == proj.id && !t.settled && !t.kept && t.can_fold() && !self.thread_unread(t));
        let fold_id = egui::Id::new(("project-fold", &proj.id));
        let openness = disclosure_openness(ui.ctx(), fold_id, !folded);
        let running = project_threads.iter().filter(|t| t.parent.is_none() && (t.status == Status::Running || t.worktree_pending)).count();
        let show_running = folded && running > 0;
        let stacked = show_running && ui.available_width() < 242.0;
        let height = if stacked { 42.0 } else if self.compact_sidebar { 26.0 } else { 30.0 };
        let row = row_of(ui, height, &proj.name, here, 0.0, |ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            ui.spacing_mut().item_spacing.x = 4.0;
            let (space, caret) = ui.allocate_exact_size(egui::vec2(20.0, 26.0), Sense::click());
            disclosure_caret(ui, space, openness, p().faint, 12.0);
            self.hot.entry("project-fold").or_insert(space);
            caret.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if folded { "Expand project" } else { "Collapse project" }));
            let badge = self.project_icon(ui, proj, 18.0);
            ui.add_space(4.0);
            let hovered = ui.rect_contains_pointer(ui.max_rect());
            let label = if let Some(name) = &mut draft {
                Some(ui.add(
                    egui::TextEdit::singleline(name)
                        .id(project_edit_id)
                        .font(egui::TextStyle::Small)
                        .desired_width(f32::INFINITY),
                ))
            } else {
                let full = ui.available_width() >= 250.0;
                let can_settle = can_settle && hovered && !show_running;
                let reserve = if show_running && !stacked { 115.0 } else if !can_settle { 59.0 } else if full { 145.0 } else { 84.0 };
                let size = egui::vec2((ui.available_width() - reserve).max(0.0), if stacked { 36.0 } else { 24.0 });
                ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_size(size);
                    let name = egui::Label::new(RichText::new(&proj.name).font(medium(14.0)).color(p().text)).truncate().selectable(false);
                    if stacked {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.add(name);
                            ui.add(egui::Label::new(RichText::new(format!("{running} running")).size(11.0).color(p().agent)).truncate());
                        });
                    } else if proj.muted {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(ico(icon::BELL_SLASH).size(12.0).color(p().faint)).on_hover_text("Notifications muted");
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(name));
                        });
                    } else {
                        ui.add(name);
                    }
                });
                if show_running && !stacked {
                    ui.label(RichText::new(format!("{running} running")).size(11.5).color(p().agent));
                }
                if can_settle {
                    let text = if full { RichText::new("Settle finished").size(12.0) } else { ico(icon::CHECK) };
                    settle = ui.add_enabled(self.settle_job.is_none(), egui::Button::new(text.color(p().link)).small().frame(false)).on_hover_text("Settle finished").clicked();
                }
                None
            };
            let more = draft.is_none().then(|| {
                let button = ui.add_sized([23.0, 20.0], egui::Button::new(ico(icon::DOTS_THREE).color(p().muted)).frame(false));
                if !proj.archived && icon_button(ui, icon::PLUS, "New thread in project", false, true).on_hover_text(format!("New thread in {}", proj.name)).clicked() {
                    self.select_project(proj.id.clone());
                    self.new_thread();
                }
                button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Project actions"));
                button.on_hover_text("Project actions")
            });
            header = Some((caret, badge, label, more));
        });
        let Some((caret, badge, label, more)) = header else { return };
        if badge.clicked() && !proj.archived {
            self.select_project(proj.id.clone());
        }
        if caret.clicked() && !collapsed.remove(&proj.id) {
            collapsed.insert(proj.id.clone());
        }
        let mut rename = false;
        if let Some(name) = draft
            && let Some(label) = label
        {
            if label.lost_focus() {
                if ui.input(|input| input.key_pressed(Key::Enter)) {
                    self.core.rename_project(&proj.id, &name);
                }
                ui.data_mut(|data| data.remove::<(String, String)>(project_rename_id));
            } else if label.changed() {
                ui.data_mut(|data| data.insert_temp(project_rename_id, (proj.id.clone(), name)));
            }
        } else if let Some(more) = &more {
            if row.clicked() && !proj.archived {
                self.select_project(proj.id.clone());
            }
            rename = row.double_clicked();
            let open = if row.secondary_clicked() {
                Some(egui::SetOpenCommand::Bool(true))
            } else {
                more.clicked().then_some(egui::SetOpenCommand::Toggle)
            };
            egui::Popup::menu(more).open_memory(open).show(|ui| {
                menu_rows(ui);
                ui.set_width(204.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                if menu_item(ui, icon::PENCIL_SIMPLE, "Rename", "", p().text).clicked() {
                    rename = true;
                    ui.close();
                }
                if can_settle && self.settle_job.is_none() && menu_item(ui, icon::CHECK, "Settle finished", "", p().text).clicked() {
                    settle = true;
                    ui.close();
                }
                let (bell, mute_label) = if proj.muted { (icon::BELL, "Unmute notifications") } else { (icon::BELL_SLASH, "Mute notifications") };
                if menu_item(ui, bell, mute_label, "", p().text).clicked() {
                    self.core.set_project_muted(&proj.id, !proj.muted);
                    ui.close();
                }
                if menu_item(ui, icon::GEAR_SIX, "Project settings…", "", p().text).clicked() {
                    self.open_project_settings(ui.ctx(), &proj.id);
                    ui.close();
                }
                if menu_item(ui, icon::FOLDER_OPEN, "Show in Finder", "", p().text).clicked() {
                    let path = proj.path.clone();
                    std::thread::spawn(move || {
                        let _ = std::process::Command::new("open").arg("-R").arg(path).status();
                    });
                    ui.close();
                }
                ui.separator();
                let (close_icon, close_label) = if proj.archived { (icon::ARROW_COUNTER_CLOCKWISE, "Reopen project") } else { (icon::X, "Close project") };
                if menu_item(ui, close_icon, close_label, "", p().text).clicked() {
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
                if menu_item(ui, icon::TRASH, "Remove from leo…", "", p().danger).clicked() {
                    ui.data_mut(|data| data.insert_temp(egui::Id::new(REMOVE), proj.id.clone()));
                    ui.close();
                }
            });
        }
        if settle {
            let (core, project) = (self.core.clone(), proj.id.clone());
            self.settle_job = Some(spawn_job(ui.ctx(), move || core.settle_finished(Some(&project))));
        }
        if rename {
            ui.data_mut(|data| data.insert_temp(project_rename_id, (proj.id.clone(), proj.name.clone())));
            ui.memory_mut(|memory| memory.request_focus(project_edit_id));
        }
        let proj_open = filtering || !collapsed.contains(&proj.id);
        disclosure_body(ui, fold_id, proj_open, |ui| {
            let archived_leads = list.threads.iter().filter(|t| t.project == proj.id && t.parent.is_none() && !t.is_side_chat() && t.archived).count();
            let leads = project_threads.into_iter().filter(|t| t.parent.is_none() && !t.is_side_chat() && visible.contains(t.id.as_str())).rev().collect();
            let sort = self.core.lock().settings.sidebar_sort;
            let leads = arrange(leads, sort, |t| list.agents(&t.id).1 > 0, |t| self.thread_unread(t));
            if leads.is_empty() && !list.threads.iter().any(|t| t.project == proj.id && self.needs_you(t, list.agents(&t.id).1)) {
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
            let (settled, leads): (Vec<_>, Vec<_>) = leads.into_iter().partition(|t| !filtering && t.settled);
            let (pinned, recent): (Vec<_>, Vec<_>) = leads.into_iter().partition(|t| t.pinned);
            if !pinned.is_empty() {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 22.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(8.0);
                    ui.label(ico(icon::PUSH_PIN).size(12.0).color(p().faint));
                    ui.label(RichText::new("Pinned").size(11.5).color(p().faint));
                });
                self.thread_rows(ui, &pinned, list);
                if !recent.is_empty() {
                    let (gap, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), Sense::hover());
                    ui.painter().hline(gap.shrink2(egui::vec2(8.0, 0.0)).x_range(), gap.center().y, Stroke::new(1.0, p().line));
                }
            }
            self.thread_rows(ui, &recent, list);
            if !settled.is_empty() {
                let settled_id = ui.id().with((&proj.id, "settled-threads"));
                let settled_open = ui.ctx().data(|d| d.get_temp::<bool>(settled_id)).unwrap_or(false);
                let settled_t = disclosure_openness(ui.ctx(), settled_id, settled_open);
                let settled_resp = row_of(ui, 26.0, &format!("Settled {}", settled.len()), false, 16.0, |ui| {
                    let (space, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                    disclosure_caret(ui, space, settled_t, p().faint, 11.0);
                    ui.label(RichText::new(format!("Settled {}", settled.len())).size(12.0).color(p().muted));
                });
                let next_settled = if settled_resp.clicked() { !settled_open } else { settled_open };
                if next_settled != settled_open {
                    ui.ctx().data_mut(|d| d.insert_temp(settled_id, next_settled));
                }
                disclosure_body(ui, settled_id, next_settled, |ui| self.thread_rows(ui, &settled, list));
            }
        });
    }

    fn thread_rows(&mut self, ui: &mut Ui, rows: &[&Thread], list: &SidebarList) {
        let leave_scope = ui.id().with("thread-leaving");
        for (i, t) in rows.iter().enumerate() {
            draw_leaving::<String>(ui, leave_scope, i, |ui, title| {
                row_of(ui, self.thread_row_height(), title, false, 0.0, |ui| {
                    ui.add(egui::Label::new(RichText::new(title).color(p().muted)).truncate());
                });
            });
            let paired = t.pair.is_some() && list.threads.iter().any(|x| x.id != t.id && !x.archived && x.pair == t.pair);
            if paired && (i == 0 || rows[i - 1].pair != t.pair) {
                self.pair_row(ui, t);
            }
            self.thread_row(ui, t, list, paired, leave_scope, i);
        }
        draw_leaving_after::<String>(ui, leave_scope, rows.len(), |ui, title| {
            row_of(ui, self.thread_row_height(), title, false, 0.0, |ui| {
                ui.add(egui::Label::new(RichText::new(title).color(p().muted)).truncate());
            });
        });
    }

    fn thread_row_height(&self) -> f32 {
        if self.compact_sidebar { 24.0 } else { 29.0 }
    }

    fn pair_row(&mut self, ui: &mut Ui, t: &Thread) {
        let Some(pair) = t.pair.clone() else { return };
        let selected = !self.show_agents && self.compare.as_ref().is_some_and(|c| c.pair == pair);
        let color = if selected { p().text } else { p().muted };
        let resp = row_of(ui, self.thread_row_height(), &format!("Compare: {}", t.title), selected, 0.0, |ui| {
            ui.add_sized([10.0, 16.0], egui::Label::new(ico(icon::GIT_FORK).size(13.0).color(p().faint)));
            ui.add(egui::Label::new(RichText::new(&t.title).color(color)).truncate());
        });
        self.hot.insert("pair", resp.rect);
        if resp.on_hover_text("Compare the two attempts").clicked() {
            self.open_compare(t.project.clone(), pair);
        }
    }

    fn thread_row(&mut self, ui: &mut Ui, t: &Thread, list: &SidebarList, paired: bool, leave_scope: egui::Id, row_idx: usize) {
        let rename_id = egui::Id::new(RENAME);
        let edit_id = rename_id.with(&t.id);
        let mut draft = ui.data(|data| data.get_temp::<(String, String)>(rename_id)).filter(|(id, _)| id == &t.id).map(|(_, title)| title);
        // "Needs you" gets a line of its own, so asking never costs the title its room.
        let asks = self.needs_you(t, list.agents(&t.id).1) && draft.is_none();
        let card = !t.archived && !asks && (t.busy() || t.worktree_pending) && draft.is_none() && !self.compact_sidebar;
        let height = if asks { 39.0 } else if card { 75.0 } else if t.settled { 25.0 } else { self.thread_row_height() };
        let slot = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), height));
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
        let selected = self.picked_thread().is_some_and(|open| {
            std::iter::successors(list.get(open), |x| list.get(x.parent.as_deref()?)).any(|x| x.id == t.id)
        });
        let model = paired.then(|| model_label(&self.core.lock(), &t.model));
        let mut title_rect = None;
        let mut edit = None;
        let mut archive = false;
        let mut fold = false;
        let unread = !t.archived && (t.unread || (!selected && self.thread_unread(t)));
        let (show_status, show_plan, show_branch) = self.row_fields;
        let branch = (show_branch || card).then(|| worktree_branch(&self.core.lock(), t)).flatten();
        let active = self.thread.as_ref() == Some(&t.id) && !t.worktree_pending && !t.walled && !t.fixing() && !self.remote_open();
        let branch = if active && card && !self.first_frame && ui.input(|i| i.viewport().focused != Some(false)) {
            self.poll_side(ui.ctx());
            self.poll_branch(ui.ctx()).map(str::to_owned).or(branch)
        } else {
            branch
        };
        let project = list.projects.iter().find(|project| project.id == t.project);
        let dir = t.cwd.as_deref().or_else(|| project.map(|p| p.path.as_str()));
        let current = active && dir.is_some() && dir == self.side.dir.as_deref();
        let seen_id = egui::Id::new(("thread-pull", &t.id));
        let own = current && project.is_some_and(|project| dir != Some(project.path.as_str()));
        if own && let Some(pr) = self.branch_pr() {
            ui.data_mut(|data| data.insert_temp(seen_id, (pr.number, pr.state == "MERGED")));
        }
        let seen: (u64, bool) = ui.data(|data| data.get_temp(seen_id)).unwrap_or_default();
        let pull = [t.harness.pull.number, t.harness.from.as_ref().and_then(|from| from.pull).unwrap_or_default(), t.settled_pull, seen.0]
            .into_iter().find(|&n| n > 0);
        let merged = pull.is_some_and(|n| (t.merged && n == t.settled_pull) || (seen.1 && n == seen.0));
        let mut open_pull = None;
        let now = crate::core::unix_now();
        let since = if t.busy() || t.worktree_pending { t.asked_at } else { t.last_active };
        let age = if card && since > 0 && now - since < 60 { format!("{}s", (now - since).max(0)) } else { compact_age(now, since) };
        let (working, waiting) = list.agents(&t.id);
        let word = match t.status {
            _ if t.archived => None,
            _ if t.worktree_pending => Some(("Setting up", p().agent)),
            Status::Running => Some(("Working", p().agent)),
            Status::Stopping => Some(("Stopping", p().agent)),
            Status::Failed => Some(("Failed", p().muted)),
            _ => None,
        };
        let color = if t.archived {
            p().faint
        } else if selected || unread || card || asks {
            p().text
        } else {
            p().muted
        };
        // The word is for wide rows only; narrower rows keep the dot and a tooltip.
        let wide = ui.available_width() >= 240.0;
        let opacity = ui.opacity();
        if let Some((_, at)) = self.pinned_at.as_ref().filter(|(id, _)| id == &t.id) {
            ui.multiply_opacity(0.25 + 0.75 * reveal(ui.ctx(), *at, 150));
        }
        let indent = if paired || t.settled { if wide { 26.0 } else { 8.0 } } else if !wide { 0.0 } else if card || asks { 8.0 } else { 18.0 };
        if card {
            ui.painter().rect_filled(slot, 10, p().raised);
        }
        let resp = row_of(ui, height, &t.title, selected, indent, |ui| {
            let hovered = ui.rect_contains_pointer(ui.max_rect());
            let area = ui.max_rect();
            let top = if card { area.with_min_y(area.top() + 6.0).with_max_y(area.top() + 26.0) } else { area };
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(top).layout(Layout::left_to_right(Align::Center)));
            ui.spacing_mut().item_spacing.x = if wide { 6.0 } else { 3.0 };
            ui.spacing_mut().interact_size.y = 18.0;
            if asks && wide {
                if t.status == Status::WaitingApproval || waiting > 0 {
                    ui.label(ico(icon::CHAT_TEXT).size(15.0).color(p().agent));
                } else {
                    dot(ui, p().agent).on_hover_text("Unread");
                }
            } else if !asks && !card && let Some((word, color)) = word {
                if show_status && wide {
                    ui.label(RichText::new(word).size(12.0).color(color));
                } else {
                    dot(ui, status_color(t)).on_hover_text(word);
                }
            }
            let (art, who) = face(t);
            sprites::sprite(ui, &art, 18.0, sprites::Pose::Still).on_hover_ui(|ui| {
                ui.label(who);
                if t.muted { ui.label("Notifications muted"); }
                if t.pinned { ui.label("Pinned"); }
                if working + waiting > 0 { ui.label(format!("{working} working · {waiting} need you")); }
                if show_plan && let Some((done, total)) = t.harness.progress() {
                    ui.label(format!("Plan steps done: {done}/{total}"));
                }
            });
            if card {
                let x = ui.cursor().left();
                let line = |y| egui::Rect::from_min_max(egui::pos2(x, area.top() + y), egui::pos2(area.right(), area.top() + y + 19.0));
                let mut state = ui.new_child(egui::UiBuilder::new().max_rect(line(28.0)).layout(Layout::left_to_right(Align::Center)));
                blot(&mut state, 12.0, p().agent);
                let label = word.map_or("Working", |w| w.0);
                let status = if !show_status { age.clone() } else if age.is_empty() { label.into() } else { format!("{label} · {age}") };
                state.add(egui::Label::new(RichText::new(status).size(12.0).color(p().agent)).truncate()).on_hover_text(label);
                let mut meta = ui.new_child(egui::UiBuilder::new().max_rect(line(49.0)).layout(Layout::right_to_left(Align::Center)));
                if current && let Some((added, removed)) = self.side_totals() {
                    meta.add(egui::Label::new(line_counts(added, removed)).truncate());
                }
                if let Some(name) = branch.as_deref() {
                    meta.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(ico(icon::GIT_BRANCH).size(13.0).color(p().faint));
                        ui.add(egui::Label::new(RichText::new(name).font(mono(11.5)).color(p().faint)).truncate()).on_hover_text(name);
                    });
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if draft.is_none() {
                    let age_text = if t.archived { "archived" } else { &age };
                    let pr_number = pull.filter(|_| !asks && !card && !t.archived && !t.busy());
                    if let Some(n) = pr_number {
                        let button = ui.add(egui::Button::new(RichText::new(format!("PR #{n}")).size(12.0).color(if merged { p().merged } else { p().good })).frame(false).small());
                        if button.on_hover_text(if merged { "Open merged pull request" } else { "Open pull request" }).clicked() {
                            open_pull = Some(n);
                        }
                    }
                    let slot_w = if asks { (ui.available_width() * 0.35).min(85.0) } else if t.archived || t.settled { 50.0 } else { 25.0 };
                    let can_fold = t.can_fold() && working + waiting == 0;
                    let slot_id = ui.id().with(("thread-end", &t.id));
                    row_end_slot(
                        ui,
                        slot_id,
                        hovered,
                        slot_w,
                        20.0,
                        |ui| {
                            if card {
                                ui.add(provider_logo(t.provider, 14.0));
                            } else if asks && let Some(project) = project {
                                Frame::new().fill(p().raised).corner_radius(5).inner_margin(Margin::symmetric(5, 3)).show(ui, |ui| {
                                    ui.add(egui::Label::new(RichText::new(&project.name).size(11.5).color(p().muted)).truncate()).on_hover_text(&project.name);
                                });
                            } else if pr_number.is_none() && !age_text.is_empty() {
                                ui.label(RichText::new(age_text).size(11.5).color(p().faint));
                            }
                        },
                        |ui| {
                            // small() skips Button's interact_size.y (28pt) clamp that shifted the icon 4pt below center.
                            let action = |ui: &mut Ui, glyph, label| {
                                let button = ui.add(egui::Button::new(ico(glyph).color(p().muted)).frame(false).small().min_size(egui::vec2(20.0, 20.0)));
                                button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                                button.on_hover_text(label).clicked()
                            };
                            if t.archived || t.settled || !can_fold {
                                archive = action(ui, icon::ARCHIVE, if t.archived { "Unarchive" } else { "Archive" });
                            }
                            if t.settled {
                                fold = action(ui, icon::ARROW_COUNTER_CLOCKWISE, "Unsettle");
                            } else if can_fold {
                                fold = action(ui, icon::CHECK, "Settle now");
                            }
                        },
                    );
                }
                if unread && !asks {
                    dot(ui, p().agent).on_hover_text("Unread");
                }
                if t.muted && ui.available_width() > 54.0 {
                    ui.label(ico(icon::BELL_SLASH).size(12.0).color(p().faint)).on_hover_text("Notifications muted");
                }
                if t.pinned && ui.available_width() > 54.0 {
                    ui.label(ico(icon::PUSH_PIN).size(12.0).color(p().faint)).on_hover_text("Pinned");
                }
                let badge_waiting = if asks && !wide { 0 } else { waiting };
                for (count, glyph, color, what) in [(badge_waiting, icon::WARNING, p().agent, "need you"), (working, icon::CIRCLE_NOTCH, p().muted, "working")] {
                    if count > 0 && ui.available_width() > 68.0 {
                        ui.label(RichText::new(count.to_string()).size(12.0).color(color)).on_hover_text(format!("Agents {what}: {count}"));
                        ui.label(ico(glyph).size(12.0).color(color));
                    }
                }
                if let Some((done, total)) = t.harness.progress().filter(|(done, total)| show_plan && ui.available_width() > 72.0 && (t.busy() || done < total)) {
                    ui.label(RichText::new(format!("{done}/{total}")).size(12.0).color(p().faint)).on_hover_text("Plan steps done");
                }
                if let Some(branch) = branch.as_ref().filter(|_| !card && !asks && ui.available_width() >= 140.0) {
                    let size = egui::vec2((ui.available_width() * 0.4).min(96.0), 20.0);
                    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(branch).font(mono(11.0)).color(p().faint)).truncate()).on_hover_text(branch);
                    });
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if let Some(title) = &mut draft {
                        edit = Some(ui.add(egui::TextEdit::singleline(title).id(edit_id).desired_width(f32::INFINITY).text_color(color)));
                    } else {
                        let title = RichText::new(model.as_deref().unwrap_or(&t.title)).size(13.0).color(color);
                        let title = if unread || asks || card || selected { title.font(medium(13.0)) } else { title };
                        let title = egui::Label::new(title).truncate();
                        if asks {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                let lines = ui.text_style_height(&egui::TextStyle::Body) + ui.text_style_height(&egui::TextStyle::Small);
                                ui.add_space((height - lines) / 2.0);
                                title_rect = Some(ui.add(title).rect);
                                let reason = if list.questions.contains(&t.id) {
                                    "Question"
                                } else if t.status == Status::WaitingApproval {
                                    "Approval"
                                } else if waiting > 0 {
                                    "Agent needs you"
                                } else if wide {
                                    "Unread reply"
                                } else {
                                    "Unread"
                                };
                                let mut detail = if !wide && waiting > 0 && t.status != Status::WaitingApproval {
                                    format!("{waiting} waiting")
                                } else {
                                    reason.to_string()
                                };
                                if !age.is_empty() {
                                    detail.push_str(&format!(" · {age}"));
                                }
                                ui.add(egui::Label::new(RichText::new(detail).size(11.0).color(p().faint)).truncate()).on_hover_text(reason);
                            });
                        } else {
                            title_rect = Some(ui.add(title).rect);
                        }
                    }
                });
            });
        });
        if selected {
            ui.painter().rect_stroke(resp.rect, 8, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
            ui.painter().rect_filled(resp.rect.shrink2(egui::vec2(0.0, 3.0)).with_max_x(resp.rect.left() + 3.0), 2, p().agent);
        }
        ui.set_opacity(opacity);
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
            ui.set_width(204.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            if menu_item(ui, icon::PENCIL_SIMPLE, "Rename", "", p().text).clicked() {
                rename = true;
                ui.close();
            }
            if menu_item(ui, icon::COPY, "Copy title", "", p().text).clicked() {
                ui.ctx().copy_text(t.title.clone());
                ui.close();
            }
            if menu_item(ui, icon::PUSH_PIN, if t.pinned { "Unpin" } else { "Pin to top" }, "", p().text).clicked() {
                self.pinned_at = Some((t.id.clone(), Instant::now()));
                let pinned = !t.pinned;
                for id in pair_ids(t, &list.threads) {
                    self.core.set_thread(&id, |t| t.pinned = pinned);
                }
                ui.close();
            }
            let (eye_icon, unread_label) = if unread { (icon::EYE_SLASH, "Mark as read") } else { (icon::EYE, "Mark as unread") };
            if menu_item(ui, eye_icon, unread_label, "", p().text).clicked() {
                if unread {
                    self.seen_turn.insert(t.id.clone(), t.turn);
                } else {
                    self.seen_turn.remove(&t.id);
                }
                self.core.set_thread(&t.id, |t| if unread { t.mark_read() } else { t.unread = true });
                ui.close();
            }
            let (bell_icon, mute_label) = if t.muted { (icon::BELL, "Unmute notifications") } else { (icon::BELL_SLASH, "Mute notifications") };
            if menu_item(ui, bell_icon, mute_label, "", p().text).clicked() {
                self.core.set_thread(&t.id, |t| t.muted = !t.muted);
                ui.close();
            }
            ui.separator();
            if (t.settled || t.can_fold() && working + waiting == 0)
                && menu_item(ui, if t.settled { icon::ARROW_COUNTER_CLOCKWISE } else { icon::CHECK }, if t.settled { "Unsettle" } else { "Settle" }, "", p().text).clicked() {
                fold = true;
                ui.close();
            }
            if menu_item(ui, icon::ARCHIVE, if t.archived { "Unarchive" } else { "Archive" }, "", p().text).clicked() {
                archive = true;
                ui.close();
            }
            if menu_item(ui, icon::TRASH, "Delete", "", p().danger).clicked() {
                ui.data_mut(|data| data.insert_temp(egui::Id::new(DELETE), t.id.clone()));
                ui.close();
            }
        });
        if fold {
            if self.core.set_settled(&t.id, !t.settled) && !t.settled {
                mark_leaving(ui.ctx(), leave_scope, row_idx, t.title.clone(), height);
                self.toast_with_action(format!("Settled “{}”", t.title), "Undo", ToastAction::Unsettle(vec![t.id.clone()]));
            }
        } else if archive {
            if !t.archived {
                mark_leaving(ui.ctx(), leave_scope, row_idx, t.title.clone(), height);
            }
            self.core.set_archived(&t.id, !t.archived);
            if !t.archived {
                self.toast_with_action(format!("Archived “{}”", t.title), "Undo", ToastAction::Unarchive(t.id.clone()));
            }
        } else if let Some(n) = open_pull {
            self.open_thread(t.project.clone(), t.id.clone());
            self.sidebar_pulls(Some(n));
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

    fn all_of<'a>(a: &'a Thread, b: &'a Thread, c: &'a Thread) -> Vec<&'a Thread> {
        vec![a, b, c]
    }

    #[test]
    fn rows_sort_with_pinned_first_and_pairs_together() {
        let thread = |title: &str, last_active: i64| {
            let value = serde_json::json!({
                "id": title, "name": title, "project": "p", "parent": null, "title": title, "provider": "claude", "model": "default",
                "effort": "high", "cwd": null, "tier": null, "status": "Idle", "session": null, "depth": 0, "final_text": null,
                "last_active": last_active,
            });
            serde_json::from_value::<Thread>(value).unwrap()
        };
        let (mut newest, mut middle, oldest) = (thread("b", 1), thread("c", 3), thread("a", 2));
        assert!(!oldest.pinned && !oldest.muted && !oldest.unread);
        middle.status = Status::WaitingApproval;
        let titles = |list: Vec<&Thread>| list.iter().map(|t| t.title.clone()).collect::<String>();
        let order = |all: &[&Thread], sort| titles(arrange(all.to_vec(), sort, |_| false, |_| false));
        let all = [&newest, &middle, &oldest];
        assert_eq!(order(&all, SidebarSort::Created), "bca");
        assert_eq!(order(&all, SidebarSort::Recent), "cab");
        assert_eq!(order(&all, SidebarSort::Alphabetical), "abc");
        assert_eq!(order(&all, SidebarSort::Status), "cba");
        let mut pinned = oldest.clone();
        pinned.pinned = true;
        assert_eq!(order(&[&newest, &middle, &pinned], SidebarSort::Created), "abc");
        newest.pair = Some("x".into());
        let mut partner = oldest.clone();
        partner.pair = Some("x".into());
        assert_eq!(order(&[&newest, &middle, &partner], SidebarSort::Created), "abc");
        let waiting = titles(arrange(all_of(&middle, &oldest, &newest), SidebarSort::Status, |t| t.title == "a", |_| false));
        assert_eq!(waiting, "cab");
        assert_eq!(pair_ids(&newest, &[newest.clone(), middle.clone(), partner.clone()]), ["b", "a"]);
        assert_eq!(pair_ids(&middle, &[newest.clone(), middle.clone(), partner.clone()]), ["c"]);
    }

    #[test]
    fn needs_you_separates_unread_replies_and_requests_from_project_rows() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(crate::core::Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        let mut t = app.core.lock().thread(&id).unwrap().list_entry();
        for (status, unread, needs) in [(Status::Idle, false, false), (Status::WaitingApproval, false, true), (Status::Running, true, false), (Status::Failed, true, false), (Status::Idle, true, true)] {
            t.status = status;
            t.unread = unread;
            assert_eq!(app.needs_you(&t, 0), needs);
        }
        t.status = Status::Running;
        t.unread = false;
        assert!(app.needs_you(&t, 1));
        t.settled = true;
        assert!(!app.needs_you(&t, 1));
        t.settled = false;
        t.parent = Some("lead".into());
        assert!(!app.needs_you(&t, 1));
        app.core.edit(&id, |t| {
            t.title = "Reply".into();
            t.unread = true;
        });
        let other = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.rename(&other, "Quiet");
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for unread in [true, false] {
            app.core.edit(&id, |t| t.unread = unread);
            let frame = ctx.run_ui(Default::default(), |ui| app.sidebar(ui));
            let labels: Vec<_> = frame.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            }).collect();
            assert_eq!(labels.contains(&"Needs you"), unread);
            assert_eq!(labels.iter().filter(|&&label| label == "Reply").count(), 1);
            assert!(labels.contains(&"Quiet"));
        }
    }

    #[test]
    fn old_settings_keep_todays_behavior() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Settings::default());
        assert!(!s.send_on_enter && !s.steer_mid_turn && !s.notify_sound && s.notify_finished && s.notify_approval && s.notify_failed);
        assert_eq!((s.ui_zoom, s.transcript_font.as_str(), s.transcript_size, s.chat_width), (1.0, "inter", 14.0, 760.0));
        assert_eq!((s.sidebar_sort, s.row_status, s.row_plan, s.row_branch), (SidebarSort::Created, true, true, false));
        assert_eq!(s.background_strength.as_str(), "normal");
        assert_eq!(s.accent.as_str(), "default");
        assert_eq!(s.code_size.as_str(), "medium");
        assert!(!s.compact_sidebar && !s.tools_open && s.sidebar_usage && !s.clock_24h && !s.agents_board);
        let bad: Settings = serde_json::from_str(r#"{"background":"mars","background_strength":"max","accent":"neon","code_size":"xl"}"#).unwrap();
        assert_eq!(super::sky::scene(&bad.background), "constellation");
        assert_eq!(super::sky::strength(&bad.background_strength), "normal");
        assert_eq!(crate::theme::accent_id(&bad.accent), "default");
        assert_eq!(crate::theme::code_size_id(&bad.code_size), "medium");
    }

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
    fn settled_rows_fold_at_narrow_and_wide_widths() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(crate::core::Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Agy, "default", None);
        app.core.rename(&id, "Folded reply");
        assert!(app.core.set_settled(&id, true));
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in [200.0, 320.0] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 700.0))), ..Default::default() };
            let output = ctx.run_ui(input, |ui| app.sidebar(ui));
            let labels: Vec<_> = output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            }).collect();
            assert!(labels.contains(&"Settled 1"), "{labels:?}");
            assert!(!labels.contains(&"Folded reply"));
        }
    }

    #[test]
    fn the_kept_list_follows_every_state_change() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(crate::core::Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let lead = app.core.new_thread(&project, Provider::Claude, "default", None);
        let first = app.sidebar_list();
        assert!(Arc::ptr_eq(&first, &app.sidebar_list()), "unchanged state is not copied again");
        app.core.rename(&lead, "Renamed");
        assert_eq!(app.sidebar_list().get(&lead).unwrap().title, "Renamed");
        let worker = app.core.new_thread(&project, Provider::Claude, "default", Some(&lead));
        app.core.edit(&worker, |t| t.status = Status::Running);
        assert_eq!(app.sidebar_list().agents(&lead), (1, 0));
        app.core.edit(&worker, |t| t.status = Status::Idle);
        assert_eq!(app.sidebar_list().agents(&lead), (0, 0));
        app.core.rename_project(&project, "Other");
        assert_eq!(app.sidebar_list().projects[0].name, "Other");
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
    fn agent_counts_cover_nested_workers() {
        let thread = |id: &str, parent: Option<&str>, status: &str| -> Thread {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "p", "parent": parent, "title": id,
                "provider": "codex", "model": "default", "status": status
            }))
            .unwrap()
        };
        let threads = vec![
            thread("lead", None, "Idle"),
            thread("worker", Some("lead"), "Running"),
            thread("nested", Some("worker"), "WaitingApproval"),
            thread("done", Some("lead"), "Idle"),
        ];
        assert_eq!(agent_counts(&threads).get("lead"), Some(&(1, 1)));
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
        let project = Project { id: "p".into(), name: "Acme".into(), path: "/tmp".into(), archived: false, setup: String::new(), scripts: vec![], checks: Default::default(), muted: false, overrides: Default::default() };
        assert_eq!(matching_threads(&threads, &[project], "acm").len(), 4);
    }



    #[test]
    fn enter_confirms_a_delete_only_after_the_dialog_is_up_and_never_forces_it() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let ran = Arc::new(Mutex::new(Vec::new()));
        let log = ran.clone();
        let run: Run = Arc::new(move |anyway| {
            log.lock().unwrap().push(anyway);
            Err("2 uncommitted changes".into())
        });
        let enter = |pressed| egui::Event::Key { key: Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        let frame = |events: Vec<egui::Event>| {
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                guarded_modal(ui.ctx(), egui::Id::new("confirm"), "Delete?", "Body", "Delete", run.clone());
            });
        };
        frame(vec![enter(true)]);
        frame(vec![enter(true)]);
        assert!(ran.lock().unwrap().is_empty(), "the Enter that opened it, or its repeat, confirmed");
        frame(vec![enter(false)]);
        frame(vec![enter(true)]);
        for _ in 0..200 {
            if !ran.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        frame(vec![enter(false)]);
        frame(vec![]);
        frame(vec![enter(true)]);
        frame(vec![]);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(*ran.lock().unwrap(), [false], "Enter must not delete unsaved work");
    }
}

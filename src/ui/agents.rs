use super::*;

/// Where a row's title starts, past the portrait, so the line under it lines up.
const TITLE_INSET: f32 = 36.0;
const ROW_HEIGHT: f32 = 52.0;
const ANSWER_WIDTH: f32 = 132.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentGroup {
    NeedsAttention,
    Working,
    Failed,
    Stopping,
    Finished,
    Cancelled,
    Idle,
    Captains,
}

impl AgentGroup {
    const ALL: [AgentGroup; 8] = [
        AgentGroup::NeedsAttention,
        AgentGroup::Working,
        AgentGroup::Failed,
        AgentGroup::Stopping,
        AgentGroup::Finished,
        AgentGroup::Cancelled,
        AgentGroup::Idle,
        AgentGroup::Captains,
    ];

    fn index(self) -> usize {
        self as usize
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            AgentGroup::NeedsAttention => "needs",
            AgentGroup::Working => "working",
            AgentGroup::Failed => "failed",
            AgentGroup::Stopping => "stopping",
            AgentGroup::Finished => "finished",
            AgentGroup::Cancelled => "cancelled",
            AgentGroup::Idle => "idle",
            AgentGroup::Captains => "captains",
        }
    }

    pub(crate) fn heading(self) -> &'static str {
        match self {
            AgentGroup::NeedsAttention => "Needs you",
            AgentGroup::Working => "Working",
            AgentGroup::Failed => "Failed",
            AgentGroup::Stopping => "Stopping",
            AgentGroup::Finished => "Finished",
            AgentGroup::Cancelled => "Cancelled",
            AgentGroup::Idle => "Idle",
            AgentGroup::Captains => "Captains",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            AgentGroup::NeedsAttention => icon::WARNING,
            AgentGroup::Working => icon::CIRCLE_NOTCH,
            AgentGroup::Failed => icon::X_CIRCLE,
            AgentGroup::Stopping => icon::STOP_CIRCLE,
            AgentGroup::Finished => icon::CHECK_CIRCLE,
            AgentGroup::Cancelled => icon::STOP,
            AgentGroup::Idle => icon::CIRCLE,
            AgentGroup::Captains => icon::ANCHOR,
        }
    }

    fn color(self) -> Color32 {
        match self {
            AgentGroup::NeedsAttention => p().warn,
            AgentGroup::Working => p().running,
            AgentGroup::Failed => p().bad,
            AgentGroup::Stopping | AgentGroup::Cancelled => p().warn,
            AgentGroup::Finished => p().good,
            AgentGroup::Idle | AgentGroup::Captains => p().faint,
        }
    }

    fn muted_title(self) -> bool {
        matches!(self, AgentGroup::Finished | AgentGroup::Cancelled | AgentGroup::Idle)
    }
}

pub(crate) fn classify(st: &State, t: &Thread) -> (AgentGroup, &'static str) {
    match t.status {
        Status::Running if st.quiet_minutes(t).is_some() => (AgentGroup::Working, "Quiet"),
        Status::WaitingApproval => (AgentGroup::NeedsAttention, "Approval needed"),
        Status::Running => (AgentGroup::Working, "Working"),
        Status::Idle if t.harness.measuring => (AgentGroup::Working, "Checking goal"),
        Status::Failed => (AgentGroup::Failed, "Failed"),
        Status::Stopping => (AgentGroup::Stopping, "Stopping"),
        Status::Idle if t.last_turn_stopped => (AgentGroup::Cancelled, "Stopped"),
        Status::Idle if t.final_text.is_some() => (AgentGroup::Finished, "Result ready"),
        Status::Cancelled => (AgentGroup::Cancelled, "Cancelled"),
        Status::Idle => (AgentGroup::Idle, "Idle"),
    }
}

struct PendingApproval {
    thread: String,
    item_id: String,
    command: String,
    reason: Option<String>,
    is_question: bool,
}

/// Allow is offered only while this galley is not elided: the person approves what they can read.
fn command_galley(ui: &Ui, command: &str, width: f32, rows: usize) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(command.to_string(), mono(12.0), p().muted, width.max(1.0));
    job.wrap.max_rows = rows;
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

fn readable(command: &str, galley: &egui::Galley) -> bool {
    !command.trim().is_empty() && !galley.elided
}

struct AgentRow {
    id: String,
    title: String,
    project: String,
    origin: String,
    detail: String,
    activity: String,
    face: (String, String),
    provider: Provider,
    status: AgentGroup,
    color: Color32,
    label: &'static str,
    last_active: i64,
    unread: bool,
    running: bool,
    approval: Option<PendingApproval>,
}

pub(super) fn short_age(now: i64, then: i64) -> String {
    if then <= 0 {
        return String::new();
    }
    let s = (now - then).max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h", s / 3600)
    } else {
        format!("{}d", s / 86_400)
    }
}

enum AgentAction {
    Open(String, String),
    Allow(String, String),
    Deny(String, String),
    Stop(String),
}

fn quiet_line(t: &Thread, minutes: u64) -> String {
    let silent = format!("No response for {minutes} min");
    let last = t.items.iter().rev().find(|i| i.kind == Kind::Tool).and_then(|i| i.text.lines().next());
    last.map_or_else(|| silent.clone(), |step| format!("{silent} · last: {step}").chars().take(160).collect())
}

pub(crate) fn activity(t: &Thread) -> String {
    if t.worktree_pending {
        return if t.busy() { "Preparing worktree" } else { "Worktree unavailable" }.into();
    }
    let step = t.harness.plan.iter().find(|s| s.status == StepStatus::Active);
    let summary = match t.status {
        Status::Failed => t.last_own_item().filter(|i| i.kind == Kind::Notice).map(|i| &i.text),
        Status::WaitingApproval => t.items.iter().rev().find(|i| matches!(i.kind, Kind::Approval { answer: None, .. })).map(|i| &i.text),
        Status::Running => step.map(|s| &s.text).or_else(|| t.last_own_item().filter(|i| i.kind == Kind::Tool && !i.done).map(|i| &i.text)),
        Status::Idle if !t.last_turn_stopped && !t.harness.measuring => t.final_text.as_ref(),
        _ => None,
    };
    summary.unwrap_or(&t.harness.task).chars().take(160).take_while(|&c| !matches!(c, '\n' | '\r')).filter(|&c| c != '`').collect()
}

fn agent_sections(st: &State, seen_turn: &HashMap<String, u64>) -> [Vec<AgentRow>; AgentGroup::ALL.len()] {
    let mut sections: [Vec<AgentRow>; AgentGroup::ALL.len()] = std::array::from_fn(|_| Vec::new());
    let workers = st.workers_by_lead();
    for t in st.threads.iter().filter(|t| !t.archived && !t.settled && !t.is_side_chat() && !t.is_worker()) {
        let Some((project_name, false)) = st.place(t) else { continue };
        let crew = workers.get(t.id.as_str()).map(Vec::as_slice).unwrap_or_default();
        let asking = crew.iter().copied().find(|w| w.status == Status::WaitingApproval).filter(|_| t.status != Status::WaitingApproval);
        let (group, label) = match classify(st, t) {
            _ if asking.is_some() => (AgentGroup::NeedsAttention, "Approval needed"),
            (AgentGroup::Finished | AgentGroup::Idle, _) if crew.iter().any(|w| w.busy()) => (AgentGroup::Working, "Working"),
            own => own,
        };
        let quiet = st.quiet_minutes(t);
        let provider = if t.provider == Provider::Agy { t.provider.label() } else { t.provider.short_label() };
        let captain = t.captain.as_ref().filter(|_| State::is_captain_lead(t));
        let caption = captain.map(|c| c.role.as_str()).filter(|role| !role.is_empty()).unwrap_or(project_name);
        let origin = format!("{caption} · {provider}");
        let mut detail = origin.clone();
        if let Some((done, total)) = t.harness.progress() {
            detail.push_str(&format!(" · {done}/{total} steps"));
        }
        if !t.queue.is_empty() {
            detail.push_str(&format!(" · {} queued", t.queue.len()));
        }
        if t.context_tokens > 0 {
            detail.push_str(&format!(" · {}% context", t.context_percent()));
        }
        let unread = t.unread || (group == AgentGroup::Finished && t.final_text.is_some() && t.turn > seen_turn.get(&t.id).copied().unwrap_or_default().max(t.read_turn));
        let from = asking.unwrap_or(t);
        let approval = (from.status == Status::WaitingApproval).then(|| {
            from.items.iter().rev().find(|i| matches!(i.kind, Kind::Approval { answer: None, .. })).map(|i| {
                let (reason, command) = super::thread::split_reason(&i.detail);
                PendingApproval {
                    thread: from.id.clone(),
                    item_id: i.id.clone(),
                    command: command.to_string(),
                    reason: reason.map(str::to_string),
                    is_question: i.text == crate::state::QUESTION,
                }
            })
        }).flatten();
        let label = if approval.as_ref().is_some_and(|a| a.is_question) { "Question" } else { label };
        let section = if captain.is_some() { AgentGroup::Captains } else { group };
        sections[section.index()].push(AgentRow {
            id: t.id.clone(),
            title: t.title.clone(),
            project: t.project.clone(),
            origin,
            detail,
            activity: quiet.map_or_else(|| activity(t), |minutes| quiet_line(t, minutes)),
            face: face(t),
            provider: t.provider,
            status: group,
            color: if quiet.is_some() { p().warn } else { group.color() },
            label,
            last_active: t.last_active,
            unread,
            running: t.status == Status::Running,
            approval,
        });
    }
    for rows in &mut sections {
        rows.sort_by_key(|r| (std::cmp::Reverse(r.unread), std::cmp::Reverse(r.last_active)));
    }
    sections
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Overview {
    #[default]
    Agents,
    History,
    Pulls,
    Issues,
}

impl App {
    pub(super) fn toggle_agents(&mut self) {
        self.toggle_overview(Overview::Agents);
    }

    pub(super) fn toggle_overview(&mut self, page: Overview) {
        self.show_agents = !self.show_agents || self.show_settings || self.overview != page;
        if self.overview != page {
            self.lists.opened = None;
        }
        self.overview = page;
        self.show_settings = false;
        if self.show_agents {
            self.clear_remote();
            self.core.set_focus(None);
            self.shown = None;
        }
    }

    pub(super) fn agents_page(&mut self, ui: &mut Ui) {
        match self.overview {
            Overview::Agents => {}
            Overview::History => return self.history_page(ui),
            Overview::Pulls | Overview::Issues => return self.list_page(ui, self.overview == Overview::Pulls),
        }
        let sections = agent_sections(&self.core.lock(), &self.seen_turn);
        let board = self.core.lock().settings.agents_board;
        let mut next_board = board;
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(sidebar::under_toggle(ui));
                ui.label(RichText::new("Agents").font(medium(14.0)).color(p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    icon_segmented(ui, &mut next_board, &[(false, icon::LIST_BULLETS), (true, icon::KANBAN)], &["List", "Board"]);
                });
            });
        });
        if next_board != board {
            let mut settings = self.core.lock().settings.clone();
            settings.agents_board = next_board;
            self.core.save_settings(settings);
        }
        if sections.iter().all(Vec::is_empty) {
            Frame::new().inner_margin(Margin::symmetric(24, 8)).show(ui, |ui| {
                ui.add_space((ui.available_height() * 0.24).max(24.0));
                empty_state(ui, icon::ROBOT, "No agents yet", "Start a thread to see its activity here.", None);
            });
            return;
        }
        let now = crate::core::unix_now();
        let action = if next_board {
            self.agents_board(ui, sections, now)
        } else {
            self.agents_list(ui, sections, now)
        };
        if let Some(action) = action {
            match action {
                AgentAction::Open(project, id) => self.open_thread(project, id),
                AgentAction::Allow(id, item_id) => self.core.answer(&id, &item_id, true),
                AgentAction::Deny(id, item_id) => self.core.answer(&id, &item_id, false),
                AgentAction::Stop(id) => self.core.stop(&id),
            }
        }
    }

    fn agents_list(&mut self, ui: &mut Ui, sections: [Vec<AgentRow>; AgentGroup::ALL.len()], now: i64) -> Option<AgentAction> {
        let key = ui.make_persistent_id("agent-section");
        let mut filter = ui.data(|d| d.get_temp::<usize>(key)).unwrap_or_default();
        let mut counts = [0; AgentGroup::ALL.len()];
        for agent in sections.iter().flatten() {
            counts[agent.status.index()] += 1;
        }
        if filter > counts.len() || (filter > 0 && counts[filter - 1] == 0) {
            filter = 0;
        }
        let non_empty = counts.iter().filter(|&&count| count > 0).count();
        if non_empty > 1 {
            column(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut filter, 0, "All");
                    for group in AgentGroup::ALL {
                        let count = counts[group.index()];
                        if count > 0 {
                            ui.selectable_value(&mut filter, group.index() + 1, format!("{}  {count}", group.heading()));
                        }
                    }
                });
                ui.add_space(8.0);
            });
        } else {
            filter = 0;
        }
        ui.data_mut(|d| d.insert_temp(key, filter));
        let mut pending_action = None;
        super::thread::page_scroll(ui, ("agents-overview", filter), false, |ui| {
            column(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(4.0);
                let mut first_group = true;
                for (group, mut rows) in AgentGroup::ALL.into_iter().zip(sections) {
                    if filter > 0 {
                        rows.retain(|agent| agent.status.index() + 1 == filter);
                    }
                    if rows.is_empty() {
                        continue;
                    }
                    if filter == 0 || group == AgentGroup::Captains {
                        if !first_group {
                            ui.add_space(12.0);
                        }
                        first_group = false;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(ico(group.icon()).size(13.0).color(group.color()));
                            ui.label(RichText::new(group.heading()).font(medium(13.0)).color(group.color()));
                            ui.label(RichText::new(rows.len().to_string()).size(12.0).color(p().faint));
                        });
                        ui.add_space(4.0);
                    }
                    let small = egui::TextStyle::Small.resolve(ui.style());
                    for agent in rows {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        let age = short_age(now, agent.last_active);
                        let state = (agent.label != group.heading() && rect.width() >= 420.0).then_some(agent.label);
                        let width_of = |text: &str, font: egui::FontId| ui.painter().layout_no_wrap(text.to_string(), font, p().faint).size().x + 10.0;
                        let meta_width = width_of(&age, egui::FontId::proportional(11.5)) + state.map_or(0.0, |label| width_of(label, medium(12.0)));
                        let mut origin = None;
                        let command = agent.approval.as_ref().filter(|a| !a.is_question).map(|a| {
                            let budget = rect.width() - ANSWER_WIDTH - 24.0 - TITLE_INSET - meta_width - 10.0;
                            let from = ui.painter().layout_no_wrap(format!("{} · ", agent.origin), small.clone(), p().faint);
                            let mut galley = command_galley(ui, &a.command, budget - from.size().x, 1);
                            let alone = command_galley(ui, &a.command, budget, 1);
                            if !readable(&a.command, &galley) && readable(&a.command, &alone) {
                                galley = alone;
                            } else {
                                origin = Some(from);
                            }
                            (readable(&a.command, &galley), galley)
                        });
                        let review = command.as_ref().is_some_and(|(whole, _)| !whole);
                        let right_reserve = match (&agent.approval, agent.running) {
                            (Some(a), _) if a.is_question || review => 76.0,
                            (Some(_), _) => ANSWER_WIDTH,
                            (None, true) => 38.0,
                            _ => 0.0,
                        };
                        let open_rect = rect.with_max_x((rect.right() - right_reserve).max(rect.left() + 40.0));
                        let response = ui.interact(open_rect, ui.id().with(("open-agent", &agent.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        let label = if agent.activity.is_empty() {
                            format!("{}{}, {}, {}", agent.title, if agent.unread { ", unread" } else { "" }, agent.label, agent.detail)
                        } else {
                            format!("{}{}, {}, {}, {}", agent.title, if agent.unread { ", unread" } else { "" }, agent.label, agent.detail, agent.activity)
                        };
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.as_str()));
                        let hovered_any = rect.contains(ui.input(|i| i.pointer.hover_pos().unwrap_or(egui::Pos2::new(-1.0, -1.0))));
                        let bg = if response.is_pointer_button_down_on() {
                            p().soft()
                        } else if hovered_any || response.has_focus() {
                            p().wash
                        } else {
                            Color32::TRANSPARENT
                        };
                        if agent.approval.is_some() {
                            let lit = if bg == Color32::TRANSPARENT { 0.08 } else { 0.12 };
                            ui.painter().rect(rect, 12, p().warn.gamma_multiply(lit), Stroke::new(1.0, p().warn.gamma_multiply(0.45)), egui::StrokeKind::Inside);
                        } else {
                            ui.painter().rect_filled(rect, 8, bg);
                            ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
                        }
                        if response.has_focus() {
                            ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                        }
                        let content_rect = open_rect.shrink2(egui::vec2(12.0, 7.0));
                        let portrait = content_rect.with_max_x(content_rect.left() + TITLE_INSET);
                        let mut portrait_ui = ui.new_child(egui::UiBuilder::new().id_salt(("portrait", &agent.id))
                            .max_rect(portrait).layout(Layout::left_to_right(Align::Center)));
                        agent_mark(&mut portrait_ui, &agent.face, agent.provider, Some(agent.color));
                        let content_rect = content_rect.with_min_x(portrait.right());
                        let mut meta = ui.new_child(egui::UiBuilder::new().id_salt(("meta", &agent.id)).max_rect(content_rect).layout(Layout::right_to_left(Align::Center)));
                        meta.spacing_mut().item_spacing.x = 10.0;
                        if !age.is_empty() {
                            meta.label(RichText::new(age).size(11.5).color(p().faint));
                        }
                        if let Some(label) = state {
                            meta.label(RichText::new(label).font(medium(12.0)).color(agent.color));
                        }
                        let content_rect = content_rect.with_max_x(meta.min_rect().left() - 10.0);
                        let mut content = ui.new_child(egui::UiBuilder::new().id_salt(&agent.id).max_rect(content_rect));
                        content.spacing_mut().item_spacing.y = 2.0;
                        content.spacing_mut().interact_size.y = 20.0;
                        content.allocate_ui_with_layout(egui::vec2(content_rect.width(), 20.0), Layout::left_to_right(Align::Center), |ui| {
                            let title = RichText::new(&agent.title)
                                .font(medium(13.5))
                                .color(if group.muted_title() && !agent.unread { p().muted } else { p().text });
                            ui.add(egui::Label::new(title).truncate());
                        });
                        if let Some((_, galley)) = &command {
                            content.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                if let Some(from) = origin {
                                    ui.add(egui::Label::new(from));
                                }
                                ui.add(egui::Label::new(galley.clone()));
                            });
                        } else {
                            let mut line = egui::text::LayoutJob::default();
                            line.append(&agent.detail, 0.0, egui::TextFormat::simple(small.clone(), p().faint));
                            if !agent.activity.is_empty() {
                                line.append(&format!(" · {}", agent.activity), 0.0, egui::TextFormat::simple(small.clone(), p().muted));
                            }
                            content.add(egui::Label::new(line).truncate());
                        }
                        if right_reserve > 0.0 {
                            let act_rect = rect.with_min_x(open_rect.right()).shrink2(egui::vec2(8.0, 0.0));
                            let mut act_ui = ui.new_child(egui::UiBuilder::new().id_salt(("agent-act", &agent.id)).max_rect(act_rect).layout(Layout::right_to_left(Align::Center)));
                            act_ui.spacing_mut().item_spacing.x = 6.0;
                            if let Some(approval) = &agent.approval {
                                if approval.is_question || review {
                                    let word = if review { "Review" } else { "Answer" };
                                    if act_ui.add(egui::Button::new(RichText::new(word).size(12.0).color(p().text)).fill(p().tint).corner_radius(CornerRadius::same(7)).min_size(egui::vec2(0.0, 26.0))).clicked() {
                                        pending_action = Some(AgentAction::Open(agent.project.clone(), agent.id.clone()));
                                    }
                                } else {
                                    let allow = act_ui.add(primary_button("Allow").min_size(egui::vec2(0.0, 26.0)));
                                    let allow = match &approval.reason {
                                        Some(reason) => allow.on_hover_text(reason),
                                        None => allow,
                                    };
                                    if allow.clicked() {
                                        pending_action = Some(AgentAction::Allow(approval.thread.clone(), approval.item_id.clone()));
                                    }
                                    if act_ui.add(egui::Button::new(RichText::new("Deny").size(12.0).color(p().text)).fill(p().tint).corner_radius(CornerRadius::same(7)).min_size(egui::vec2(0.0, 26.0))).clicked() {
                                        pending_action = Some(AgentAction::Deny(approval.thread.clone(), approval.item_id.clone()));
                                    }
                                }
                            } else if agent.running {
                                let stop = act_ui.add(egui::Button::new(ico(icon::STOP).size(13.0).color(p().muted)).frame_when_inactive(false).corner_radius(CornerRadius::same(7)).min_size(egui::Vec2::splat(26.0)));
                                stop.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Stop"));
                                if stop.on_hover_text("Stop").clicked() {
                                    pending_action = Some(AgentAction::Stop(agent.id.clone()));
                                }
                            }
                        }
                        self.hot.entry("agent-first").or_insert(response.rect);
                        if response.on_hover_text(label).clicked() {
                            pending_action = Some(AgentAction::Open(agent.project, agent.id));
                        }
                    }
                }
                ui.add_space(16.0);
            });
        });
        pending_action
    }

    fn agents_board(&mut self, ui: &mut Ui, sections: [Vec<AgentRow>; AgentGroup::ALL.len()], now: i64) -> Option<AgentAction> {
        let active: Vec<(AgentGroup, Vec<AgentRow>)> = AgentGroup::ALL.into_iter().zip(sections).filter(|(_, rows)| !rows.is_empty()).collect();
        let avail_w = (ui.available_width() - 40.0).max(200.0);
        let gap = 12.0;
        let col_count = active.len().max(1);
        let equal_w = (avail_w - gap * (col_count - 1) as f32) / col_count as f32;
        let col_w = equal_w.clamp(220.0, 340.0);
        let mut pending_action = None;
        egui::ScrollArea::both().id_salt("agents-board").auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin { left: 20, right: 20, top: 6, bottom: 20 }).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (group, rows) in active {
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            ui.spacing_mut().item_spacing.y = 8.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(ico(group.icon()).size(12.5).color(group.color()));
                                ui.label(RichText::new(group.heading()).font(medium(12.5)).color(group.color()));
                                ui.label(RichText::new(rows.len().to_string()).size(12.0).color(p().faint));
                            });
                            for agent in rows {
                                let (fill, edge) = if agent.approval.is_some() {
                                    (p().raised.blend(p().warn.gamma_multiply(0.08)), p().warn.gamma_multiply(0.45))
                                } else {
                                    (p().raised, p().line)
                                };
                                let card_frame = Frame::new()
                                    .fill(fill)
                                    .stroke(Stroke::new(1.0, edge))
                                    .corner_radius(12)
                                    .inner_margin(Margin::symmetric(10, 10))
                                    .show(ui, |ui| {
                                        ui.set_width(col_w - 22.0);
                                        ui.spacing_mut().item_spacing.y = 6.0;
                                        let command = agent.approval.as_ref().filter(|a| !a.is_question).map(|a| {
                                            let galley = command_galley(ui, &a.command, col_w - 22.0, 4);
                                            (readable(&a.command, &galley), galley)
                                        });
                                        let review = command.as_ref().is_some_and(|(whole, _)| !whole);
                                        let open_resp = ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 4.0;
                                            ui.horizontal(|ui| {
                                                agent_mark(ui, &agent.face, agent.provider, Some(agent.color));
                                                let age = short_age(now, agent.last_active);
                                                if !age.is_empty() {
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        ui.label(RichText::new(age).size(11.5).color(p().faint));
                                                    });
                                                }
                                            });
                                            let title_color = if group.muted_title() && !agent.unread { p().muted } else { p().text };
                                            ui.add(egui::Label::new(RichText::new(&agent.title).font(medium(13.0)).color(title_color)).truncate());
                                            ui.add(egui::Label::new(RichText::new(&agent.detail).size(12.0).color(p().faint)).truncate());
                                            if command.is_none() && !agent.activity.is_empty() {
                                                ui.add(egui::Label::new(RichText::new(&agent.activity).size(12.0).color(p().faint)).truncate());
                                            }
                                        }).response;
                                        let click = ui.interact(open_resp.rect, ui.id().with(("board-open", &agent.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                                        self.hot.entry("agent-first").or_insert(click.rect);
                                        if click.clicked() {
                                            pending_action = Some(AgentAction::Open(agent.project.clone(), agent.id.clone()));
                                        }
                                        if let Some((_, galley)) = command {
                                            ui.add(egui::Label::new(galley));
                                        }
                                        if let Some(approval) = &agent.approval {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                if approval.is_question || review {
                                                    let word = if review { "Review" } else { "Answer" };
                                                    if ui.add(egui::Button::new(RichText::new(word).size(12.0).color(p().text)).fill(p().tint).corner_radius(CornerRadius::same(7)).min_size(egui::vec2(0.0, 26.0))).clicked() {
                                                        pending_action = Some(AgentAction::Open(agent.project.clone(), agent.id.clone()));
                                                    }
                                                } else {
                                                    if ui.add(egui::Button::new(RichText::new("Deny").size(12.0).color(p().text)).fill(p().tint).corner_radius(CornerRadius::same(7)).min_size(egui::vec2(0.0, 26.0))).clicked() {
                                                        pending_action = Some(AgentAction::Deny(approval.thread.clone(), approval.item_id.clone()));
                                                    }
                                                    let allow = ui.add(primary_button("Allow").min_size(egui::vec2(0.0, 26.0)));
                                                    let allow = match &approval.reason {
                                                        Some(reason) => allow.on_hover_text(reason),
                                                        None => allow,
                                                    };
                                                    if allow.clicked() {
                                                        pending_action = Some(AgentAction::Allow(approval.thread.clone(), approval.item_id.clone()));
                                                    }
                                                }
                                            });
                                        } else if agent.running {
                                            ui.horizontal(|ui| {
                                                let stop = ui.add(
                                                    egui::Button::new((ico(icon::STOP).size(12.0).color(p().muted), RichText::new("Stop").size(12.0).color(p().muted)))
                                                        .fill(p().tint)
                                                        .corner_radius(CornerRadius::same(7))
                                                        .min_size(egui::vec2(0.0, 24.0)),
                                                );
                                                if stop.clicked() {
                                                    pending_action = Some(AgentAction::Stop(agent.id.clone()));
                                                }
                                            });
                                        }
                                    });
                                if card_frame.response.hovered() {
                                    ui.painter().rect_stroke(card_frame.response.rect, 12, Stroke::new(1.0, p().muted.gamma_multiply(0.4)), egui::StrokeKind::Inside);
                                }
                            }
                        });
                    }
                });
            });
        });
        pending_action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_overview_groups_every_status_with_attention_first_then_working() {
        let thread = |id: &str, project: &str, status: &str, final_text: Option<&str>| {
            serde_json::from_value::<Thread>(serde_json::json!({
                "id": id, "project": project, "title": id, "provider": "codex", "model": "default", "status": status,
                "turn": 1, "final_text": final_text,
            })).unwrap()
        };
        let projects = [("one", false), ("two", false), ("archive", true)].into_iter().map(|(name, archived)| Project {
            id: name.into(), name: name.into(), path: "/tmp".into(), archived, setup: String::new(), cleanup: String::new(), muted: false, overrides: Default::default(), scripts: vec![], checks: Default::default(), parent: None, holds_repos: false, closed_with_main: false, icon: Default::default(), stack: None,
        }).collect();
        let mut st = State {
            projects,
            threads: vec![
                thread("approval", "two", "WaitingApproval", Some("result")),
                thread("running", "one", "Running", Some("result")),
                thread("measuring", "one", "Idle", None),
                thread("failed", "two", "Failed", None),
                thread("stopping", "one", "Stopping", None),
                thread("done", "one", "Idle", Some("result")),
                thread("stopped", "two", "Idle", Some("result")),
                thread("cancelled", "one", "Cancelled", None),
                thread("idle", "one", "Idle", None),
                thread("hidden project", "archive", "Failed", None),
                thread("hidden thread", "one", "Running", None),
                thread("chief", "", "Running", None),
                thread("settled", "one", "Idle", Some("result")),
            ],
            ..State::default()
        };
        st.threads[1].harness.plan = vec![
            Step { text: "Read".into(), status: StepStatus::Done },
            Step { text: "Build".into(), status: StepStatus::Active },
        ];
        st.threads[1].queue.push("Follow up".into());
        st.threads[1].context_window = 100;
        st.threads[1].context_tokens = 65;
        st.threads[2].harness.measuring = true;
        st.threads[6].last_turn_stopped = true;
        st.threads[10].archived = true;
        st.threads[12].settled = true;
        st.threads[8].provider = Provider::Agy;
        st.threads[11].captain = Some(Captain { role: "Chief".into(), ..Default::default() });
        let sections = agent_sections(&st, &HashMap::from([("stopped".into(), 1)]));
        let [needs, working, failed, stopping, finished, cancelled, idle, captains] = sections;
        assert_eq!(AgentGroup::ALL[..2], [AgentGroup::NeedsAttention, AgentGroup::Working]);
        assert_eq!(needs.iter().map(|r| (r.id.as_str(), r.label, r.project.as_str())).collect::<Vec<_>>(), [("approval", "Approval needed", "two")]);
        assert_eq!(working.iter().map(|r| (r.id.as_str(), r.label)).collect::<Vec<_>>(), [("running", "Working"), ("measuring", "Checking goal")]);
        assert_eq!(working[0].activity, "Build");
        assert_eq!(working[0].detail, "one · Codex · 1/2 steps · 1 queued · 65% context");
        assert_eq!(failed.iter().map(|r| (r.id.as_str(), r.label)).collect::<Vec<_>>(), [("failed", "Failed")]);
        assert_eq!(stopping.iter().map(|r| (r.id.as_str(), r.label)).collect::<Vec<_>>(), [("stopping", "Stopping")]);
        assert_eq!(finished.iter().map(|r| (r.id.as_str(), r.label, r.unread)).collect::<Vec<_>>(), [("done", "Result ready", true)]);
        assert_eq!(finished[0].activity, "result");
        assert_eq!(cancelled.iter().map(|r| (r.id.as_str(), r.label, r.unread)).collect::<Vec<_>>(), [("stopped", "Stopped", false), ("cancelled", "Cancelled", false)]);
        assert_eq!(idle.iter().map(|r| (r.id.as_str(), r.label)).collect::<Vec<_>>(), [("idle", "Idle")]);
        assert_eq!(idle[0].detail, "one · Antigravity");
        assert_eq!(captains.len(), 1);
        assert_eq!(captains[0].detail, "Chief · Codex");
        assert_eq!(captains[0].status, AgentGroup::Working);
        assert!(captains[0].running);
        assert_eq!(needs[0].color, p().warn);
        assert_eq!(working[0].color, p().running);
        assert_eq!(failed[0].color, p().bad);
        assert_eq!(stopping[0].color, p().warn);
        assert_eq!(finished[0].color, p().good);
        assert_eq!(cancelled[0].color, p().warn);
        assert_eq!(idle[0].color, p().faint);
        st.threads[1].worktree_pending = true;
        assert_eq!(activity(&st.threads[1]), "Preparing worktree");
        st.threads[1].status = Status::Failed;
        assert_eq!(activity(&st.threads[1]), "Worktree unavailable");
    }

    #[test]
    fn agents_approval_entries_distinguish_permissions_from_questions_and_board_persists() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let perm = app.core.new_thread(&project, Provider::Codex, "default", None);
        let ask = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.core.edit(&perm, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(Item::new(Kind::Approval { request: "r1".into(), answer: None }, "Run cargo test?"));
        });
        app.core.edit(&ask, |t| {
            t.status = Status::WaitingApproval;
            t.items.push(Item::new(Kind::Approval { request: "r2".into(), answer: None }, crate::state::QUESTION));
        });
        let sections = agent_sections(&app.core.lock(), &app.seen_turn);
        let needs = &sections[AgentGroup::NeedsAttention.index()];
        let p_row = needs.iter().find(|r| r.id == perm).unwrap();
        let a_row = needs.iter().find(|r| r.id == ask).unwrap();
        assert!(!p_row.approval.as_ref().unwrap().is_question);
        assert!(a_row.approval.as_ref().unwrap().is_question);
        let lead = app.core.new_thread(&project, Provider::Codex, "default", None);
        let worker = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.core.edit(&worker, |t| {
            t.parent = Some(lead.clone());
            t.status = Status::WaitingApproval;
            t.items.push(Item::new(Kind::Approval { request: "r3".into(), answer: None }, "Run cargo build?"));
        });
        let rows: Vec<AgentRow> = agent_sections(&app.core.lock(), &app.seen_turn).into_iter().flatten().collect();
        assert!(rows.iter().all(|r| r.id != worker));
        let led = rows.iter().find(|r| r.id == lead).unwrap();
        assert_eq!((led.status, led.approval.as_ref().unwrap().thread.as_str()), (AgentGroup::NeedsAttention, worker.as_str()));
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for board in [false, true] {
            let mut s = app.core.lock().settings.clone();
            s.agents_board = board;
            app.core.save_settings(s);
            let _ = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
                ..Default::default()
            }, |ui| app.agents_page(ui));
            assert_eq!(app.core.lock().settings.agents_board, board);
        }
    }

    #[test]
    fn the_agents_title_and_toggle_stay_put_between_list_and_board() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        app.core.new_thread(&project, Provider::Codex, "default", None);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut header = |board: bool| {
            let mut s = app.core.lock().settings.clone();
            s.agents_board = board;
            app.core.save_settings(s);
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 800.0))), ..Default::default() };
            let out = ctx.run_ui(input, |ui| app.agents_page(ui));
            let place = |wanted: &str| {
                out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == wanted => Some(t.visual_bounding_rect()),
                    _ => None,
                })
            };
            [place("Agents"), place(icon::LIST_BULLETS), place(icon::KANBAN)].map(|at| at.expect("drawn"))
        };
        header(false);
        assert_eq!(header(false), header(true));
    }

    #[test]
    fn allow_is_offered_only_when_the_whole_command_is_on_screen() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let _ = ctx.run_ui(Default::default(), |ui| {
            let whole = |command: &str, rows| readable(command, &command_galley(ui, command, 400.0, rows));
            assert!(whole("cargo test --locked", 1));
            assert!(!whole("echo ok\nrm -rf build", 1));
            assert!(whole("echo ok\nrm -rf build", 4));
            assert!(!whole(&"git status && ".repeat(40), 1));
            assert!(!whole(&"git status && ".repeat(40), 4));
            assert!(!whole("", 1));
        });
    }
}

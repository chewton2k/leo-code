use super::*;

/// Where a row's title starts, past the portrait, so the line under it lines up.
const TITLE_INSET: f32 = 36.0;
const ROW_HEIGHT: f32 = 52.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentGroup {
    NeedsAttention,
    Working,
    Failed,
    Stopping,
    Finished,
    Cancelled,
    Idle,
}

impl AgentGroup {
    const ALL: [AgentGroup; 7] = [
        AgentGroup::NeedsAttention,
        AgentGroup::Working,
        AgentGroup::Failed,
        AgentGroup::Stopping,
        AgentGroup::Finished,
        AgentGroup::Cancelled,
        AgentGroup::Idle,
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
        }
    }

    pub(crate) fn heading(self) -> &'static str {
        match self {
            AgentGroup::NeedsAttention => "Needs your attention",
            AgentGroup::Working => "Working",
            AgentGroup::Failed => "Failed",
            AgentGroup::Stopping => "Stopping",
            AgentGroup::Finished => "Finished",
            AgentGroup::Cancelled => "Cancelled",
            AgentGroup::Idle => "Idle",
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
        }
    }

    fn color(self) -> Color32 {
        match self {
            AgentGroup::NeedsAttention | AgentGroup::Working => p().agent,
            AgentGroup::Failed => p().bad,
            AgentGroup::Stopping | AgentGroup::Cancelled => p().warn,
            AgentGroup::Finished => p().good,
            AgentGroup::Idle => p().faint,
        }
    }

    fn muted_title(self) -> bool {
        matches!(self, AgentGroup::Finished | AgentGroup::Cancelled | AgentGroup::Idle)
    }
}

pub(crate) fn classify(t: &Thread) -> (AgentGroup, &'static str) {
    match t.status {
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

struct AgentRow {
    id: String,
    title: String,
    project: String,
    detail: String,
    activity: String,
    face: (String, String),
    provider: Provider,
    color: Color32,
    label: &'static str,
    last_active: i64,
    unread: bool,
}

pub(crate) fn activity(t: &Thread) -> String {
    if t.worktree_pending {
        return if t.busy() { "Preparing worktree" } else { "Worktree unavailable" }.into();
    }
    let step = t.harness.plan.iter().find(|s| s.status == StepStatus::Active);
    let summary = match t.status {
        Status::Failed => t.items.last().filter(|i| i.kind == Kind::Notice).map(|i| &i.text),
        Status::WaitingApproval => t.items.iter().rev().find(|i| matches!(i.kind, Kind::Approval { answer: None, .. })).map(|i| &i.text),
        Status::Running => step.map(|s| &s.text).or_else(|| t.items.last().filter(|i| i.kind == Kind::Tool && !i.done).map(|i| &i.text)),
        Status::Idle if !t.last_turn_stopped && !t.harness.measuring => t.final_text.as_ref(),
        _ => None,
    };
    summary.unwrap_or(&t.harness.task).chars().take(160).take_while(|&c| !matches!(c, '\n' | '\r')).collect()
}

fn agent_sections(st: &State, seen_turn: &HashMap<String, u64>) -> [Vec<AgentRow>; AgentGroup::ALL.len()] {
    let mut sections: [Vec<AgentRow>; AgentGroup::ALL.len()] = std::array::from_fn(|_| Vec::new());
    for t in st.threads.iter().filter(|t| !t.archived && !t.is_side_chat()) {
        let Some((project_name, false)) = st.place(t) else { continue };
        let (group, label) = classify(t);
        let provider = match t.provider {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
            Provider::Agy => "AGY",
        };
        let mut detail = format!("{project_name} · {provider}");
        if t.is_worker() {
            detail.push_str(" worker");
        }
        if let Some((done, total)) = t.harness.progress() {
            detail.push_str(&format!(" · {done}/{total} steps"));
        }
        if !t.queue.is_empty() {
            detail.push_str(&format!(" · {} queued", t.queue.len()));
        }
        if t.context_tokens > 0 {
            detail.push_str(&format!(" · {}% context", t.context_percent()));
        }
        let unread = t.unread || (group == AgentGroup::Finished && t.final_text.is_some() && t.turn > seen_turn.get(&t.id).copied().unwrap_or_default());
        sections[group.index()].push(AgentRow {
            id: t.id.clone(),
            title: t.title.clone(),
            project: t.project.clone(),
            detail,
            activity: activity(t),
            face: face(t),
            provider: t.provider,
            color: group.color(),
            label,
            last_active: t.last_active,
            unread,
        });
    }
    for rows in &mut sections {
        rows.sort_by_key(|r| (std::cmp::Reverse(r.unread), std::cmp::Reverse(r.last_active)));
    }
    sections
}

impl App {
    pub(super) fn toggle_agents(&mut self) {
        self.toggle_overview(false);
    }

    pub(super) fn toggle_overview(&mut self, history: bool) {
        self.show_agents = !self.show_agents || self.show_settings || self.history != history || self.schedules;
        (self.history, self.schedules) = (history, false);
        self.show_settings = false;
        if self.show_agents {
            self.core.set_focus(None);
            self.shown = None;
        }
    }

    pub(super) fn toggle_schedules(&mut self) {
        self.show_agents = !self.show_agents || self.show_settings || !self.schedules;
        (self.history, self.schedules) = (false, true);
        self.show_settings = false;
        if self.show_agents {
            self.core.set_focus(None);
            self.shown = None;
        }
    }

    pub(super) fn agents_page(&mut self, ui: &mut Ui) {
        if self.schedules {
            self.schedules_page(ui);
            return;
        }
        if self.history {
            self.history_page(ui);
            return;
        }
        let sections = agent_sections(&self.core.lock(), &self.seen_turn);
        let toggle = egui::Rect::from_min_size(egui::pos2(sidebar::toggle_x(ui), ui.cursor().top() + 14.0), egui::vec2(24.0, 24.0));
        column(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if self.sidebar_hidden {
                    ui.add_space((toggle.right() + 10.0 - ui.cursor().left()).max(0.0));
                }
                ui.label(RichText::new("Agents").font(medium(14.0)).color(p().text));
            });
        });
        if self.sidebar_hidden {
            self.sidebar_toggle(&mut ui.new_child(egui::UiBuilder::new().max_rect(toggle)));
        }
        if sections.iter().all(Vec::is_empty) {
            Frame::new().inner_margin(Margin::symmetric(24, 8)).show(ui, |ui| {
                ui.add_space((ui.available_height() * 0.28).max(32.0));
                ui.vertical_centered(|ui| {
                    blot(ui, 36.0, p().muted);
                    ui.add_space(12.0);
                    ui.label(RichText::new("Quiet desk right now").font(medium(18.0)).color(p().text));
                    ui.add_space(4.0);
                    ui.label(RichText::new("Agent activity across your projects will appear here.").color(p().muted));
                });
            });
            return;
        }
        let key = ui.make_persistent_id("agent-section");
        let mut filter = ui.data(|d| d.get_temp::<usize>(key)).unwrap_or_default();
        if filter > AgentGroup::ALL.len() || (filter > 0 && sections[filter - 1].is_empty()) {
            filter = 0;
        }
        let non_empty = sections.iter().filter(|rows| !rows.is_empty()).count();
        if non_empty > 1 {
            column(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut filter, 0, "All");
                    for group in AgentGroup::ALL {
                        let count = sections[group.index()].len();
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
        egui::ScrollArea::vertical().id_salt(("agents-overview", filter)).auto_shrink(false).show(ui, |ui| {
            column(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(4.0);
                let mut first_group = true;
                for (group, rows) in AgentGroup::ALL.into_iter().zip(sections) {
                    if rows.is_empty() || (filter > 0 && filter != group.index() + 1) {
                        continue;
                    }
                    if filter == 0 {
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
                    let color = group.color();
                    let small = egui::TextStyle::Small.resolve(ui.style());
                    Frame::new().fill(p().ground).stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(4).show(ui, |ui| {
                        for agent in rows {
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
                            if !ui.is_rect_visible(rect) {
                                continue;
                            }
                            let response = ui.interact(rect, ui.id().with(("open-agent", &agent.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                            let label = if agent.activity.is_empty() {
                                format!("{}{}, {}, {}", agent.title, if agent.unread { ", unread" } else { "" }, agent.label, agent.detail)
                            } else {
                                format!("{}{}, {}, {}, {}", agent.title, if agent.unread { ", unread" } else { "" }, agent.label, agent.detail, agent.activity)
                            };
                            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.as_str()));
                            ui.painter().rect_filled(rect, 8, row_fill(ui, &response, false));
                            if response.has_focus() {
                                ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                            }
                            let mut content = ui.new_child(egui::UiBuilder::new().id_salt(&agent.id).max_rect(rect.shrink2(egui::vec2(12.0, 7.0))));
                            content.spacing_mut().item_spacing.y = 2.0;
                            // Match interact_size.y to agent_mark height so horizontal() doesn't push line 2 past the row.
                            content.spacing_mut().interact_size.y = 20.0;
                            content.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                agent_mark(ui, &agent.face, agent.provider, Some(agent.color));
                                ui.add_space(2.0);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let status = RichText::new(agent.label).color(color);
                                    ui.label(if agent.unread || !group.muted_title() { status.font(medium(12.0)) } else { status.size(12.0) });
                                    ui.label(ico(group.icon()).size(12.0).color(color));
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        let title = RichText::new(&agent.title)
                                            .font(medium(13.5))
                                            .color(if group.muted_title() && !agent.unread { p().muted } else { p().text });
                                        ui.add(egui::Label::new(title).truncate());
                                    });
                                });
                            });
                            let mut line = egui::text::LayoutJob::default();
                            line.append(&agent.detail, TITLE_INSET, egui::TextFormat::simple(small.clone(), p().faint));
                            if !agent.activity.is_empty() {
                                line.append(&format!(" · {}", agent.activity), 0.0, egui::TextFormat::simple(small.clone(), p().muted));
                            }
                            content.add(egui::Label::new(line).truncate());
                            self.hot.entry("agent-first").or_insert(response.rect);
                            if response.on_hover_text(label).clicked() {
                                self.open_thread(agent.project, agent.id);
                            }
                        }
                    });
                }
                ui.add_space(16.0);
            });
        });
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
            id: name.into(), name: name.into(), path: "/tmp".into(), archived, setup: String::new(), muted: false, overrides: Default::default(), scripts: vec![],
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
        let sections = agent_sections(&st, &HashMap::from([("stopped".into(), 1)]));
        let [needs, working, failed, stopping, finished, cancelled, idle] = sections;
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
        assert_eq!(needs[0].color, p().agent);
        assert_eq!(working[0].color, p().agent);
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
}

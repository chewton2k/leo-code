use super::*;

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

pub(super) fn activity(t: &Thread) -> String {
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

fn agent_sections(st: &State, seen_turn: &HashMap<String, u64>) -> [Vec<AgentRow>; 3] {
    let mut sections = [vec![], vec![], vec![]];
    for t in st.threads.iter().filter(|t| !t.archived) {
        let Some((project_name, false)) = st.place(t) else { continue };
        let (section, label) = match t.status {
            Status::WaitingApproval => (0, "Approval needed"),
            Status::Failed => (0, "Failed"),
            Status::Running => (1, "Working"),
            Status::Stopping => (1, "Stopping"),
            Status::Idle if t.harness.measuring => (1, "Checking goal"),
            Status::Cancelled => (2, "Cancelled"),
            Status::Idle if t.last_turn_stopped => (2, "Stopped"),
            Status::Idle if t.final_text.is_some() => (2, "Result ready"),
            Status::Idle => continue,
        };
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
        let unread = section == 2 && t.final_text.is_some() && t.turn > seen_turn.get(&t.id).copied().unwrap_or_default();
        sections[section].push(AgentRow {
            id: t.id.clone(),
            title: t.title.clone(),
            project: t.project.clone(),
            detail,
            activity: activity(t),
            face: face(t),
            provider: t.provider,
            color: status_color(t),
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
        self.show_agents = !self.show_agents || self.show_settings || self.history != history;
        self.history = history;
        self.show_settings = false;
        if self.show_agents {
            self.core.set_focus(None);
            self.shown = None;
        }
    }

    pub(super) fn agents_page(&mut self, ui: &mut Ui) {
        if self.history {
            self.history_page(ui);
            return;
        }
        let sections = agent_sections(&self.core.lock(), &self.seen_turn);
        Frame::new().inner_margin(Margin::symmetric(24, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new("Agents").font(medium(14.0)).color(p().text));
            });
        });
        Frame::new().inner_margin(Margin::symmetric(24, 8)).show(ui, |ui| {
            if sections.iter().all(Vec::is_empty) {
                ui.add_space((ui.available_height() * 0.28).max(32.0));
                ui.vertical_centered(|ui| {
                    blot(ui, 36.0, p().muted);
                    ui.add_space(12.0);
                    ui.label(RichText::new("Quiet desk right now").font(medium(18.0)).color(p().text));
                    ui.add_space(4.0);
                    ui.label(RichText::new("Agent activity across your projects will appear here.").color(p().muted));
                });
                return;
            }
            let key = ui.make_persistent_id("agent-section");
            let mut filter = ui.data(|d| d.get_temp::<usize>(key)).unwrap_or_default();
            let names = ["Needs you", "Working", "Finished"];
            if filter > 0 && sections[filter - 1].is_empty() {
                filter = 0;
            }
            if sections.iter().filter(|rows| !rows.is_empty()).count() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut filter, 0, "All");
                    for (i, rows) in sections.iter().enumerate().filter(|(_, rows)| !rows.is_empty()) {
                        ui.selectable_value(&mut filter, i + 1, format!("{}  {}", names[i], rows.len()));
                    }
                });
                ui.add_space(8.0);
            } else {
                filter = 0;
            }
            ui.data_mut(|d| d.insert_temp(key, filter));
            egui::ScrollArea::vertical().id_salt(("agents-overview", filter)).auto_shrink(false).show(ui, |ui| {
                for (i, rows) in sections.into_iter().enumerate() {
                    if rows.is_empty() || (filter > 0 && filter != i + 1) {
                        continue;
                    }
                    if filter == 0 {
                        ui.add_space(8.0);
                        ui.label(RichText::new(names[i]).font(medium(14.0)).color(p().text));
                    }
                    for agent in rows {
                        let height = if agent.activity.is_empty() { 52.0 } else { 72.0 };
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        let response = ui.interact(rect, ui.id().with(("open-agent", &agent.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        let label = format!("{}{}, {}, {}, {}", agent.title, if agent.unread { ", unread" } else { "" }, agent.label, agent.detail, agent.activity);
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.as_str()));
                        ui.painter().rect_filled(rect, 8, row_fill(ui, &response, false));
                        if response.has_focus() {
                            ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                        }
                        let mut content = ui.new_child(egui::UiBuilder::new().id_salt(&agent.id).max_rect(rect.shrink2(egui::vec2(8.0, 5.0))));
                        content.spacing_mut().item_spacing.y = 2.0;
                        content.horizontal(|ui| {
                            agent_mark(ui, &agent.face, agent.provider, Some(agent.color));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let status = RichText::new(agent.label);
                                ui.label(if agent.unread { status.font(medium(12.0)).color(p().text) } else { status.size(12.0).color(p().muted) });
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let title = RichText::new(&agent.title).color(if i == 2 && !agent.unread { p().muted } else { p().text });
                                    let title = if agent.unread { title.font(medium(14.0)) } else { title };
                                    ui.add(egui::Label::new(title).truncate());
                                });
                            });
                        });
                        if !agent.activity.is_empty() {
                            content.add(egui::Label::new(RichText::new(&agent.activity).size(13.0).color(p().text)).truncate());
                        }
                        content.add(egui::Label::new(RichText::new(&agent.detail).size(12.0).color(p().muted)).truncate());
                        self.hot.entry("agent-first").or_insert(response.rect);
                        if response.on_hover_text(label).clicked() {
                            self.open_thread(agent.project, agent.id);
                        }
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_overview_groups_projects_status_and_unread_results() {
        let thread = |id: &str, project: &str, status: &str| {
            serde_json::from_value::<Thread>(serde_json::json!({
                "id": id, "project": project, "title": id, "provider": "codex", "model": "default", "status": status,
                "turn": 1, "final_text": "result",
            })).unwrap()
        };
        let projects = [("one", false), ("two", false), ("archive", true)].into_iter().map(|(name, archived)| Project {
            id: name.into(), name: name.into(), path: "/tmp".into(), archived, setup: String::new(), scripts: vec![],
        }).collect();
        let mut st = State {
            projects,
            threads: vec![
                thread("approval", "two", "WaitingApproval"),
                thread("running", "one", "Running"),
                thread("stopped", "two", "Idle"),
                thread("done", "one", "Idle"),
                thread("hidden project", "archive", "Failed"),
                thread("hidden thread", "one", "Running"),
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
        st.threads[2].last_turn_stopped = true;
        st.threads[5].archived = true;
        let [needs, working, finished] = agent_sections(&st, &HashMap::from([("stopped".into(), 1)]));
        assert_eq!(needs.iter().map(|r| (r.id.as_str(), r.project.as_str())).collect::<Vec<_>>(), [("approval", "two")]);
        assert_eq!(working.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["running"]);
        assert_eq!(working[0].activity, "Build");
        assert_eq!(working[0].detail, "one · Codex · 1/2 steps · 1 queued · 65% context");
        assert_eq!(finished[0].activity, "result");
        st.threads[1].worktree_pending = true;
        assert_eq!(activity(&st.threads[1]), "Preparing worktree");
        st.threads[1].status = Status::Failed;
        assert_eq!(activity(&st.threads[1]), "Worktree unavailable");
        assert_eq!(finished.iter().map(|r| (r.label, r.unread)).collect::<Vec<_>>(), [("Result ready", true), ("Stopped", false)]);
    }
}

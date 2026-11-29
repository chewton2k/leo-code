use super::*;

struct AgentRow {
    id: String,
    title: String,
    project: String,
    project_name: String,
    label: &'static str,
    last_active: i64,
    unread: bool,
}

fn agent_sections(st: &State, seen_turn: &HashMap<String, u64>) -> [Vec<AgentRow>; 3] {
    let mut sections = [vec![], vec![], vec![]];
    let projects: HashMap<_, _> = st.projects.iter().filter(|p| !p.archived).map(|p| (p.id.as_str(), p.name.as_str())).collect();
    for t in st.threads.iter().filter(|t| !t.archived) {
        let Some(project_name) = projects.get(t.project.as_str()) else { continue };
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
        sections[section].push(AgentRow {
            id: t.id.clone(),
            title: t.title.clone(),
            project: t.project.clone(),
            project_name: (*project_name).into(),
            label,
            last_active: t.last_active,
            unread: section == 2 && t.final_text.is_some() && t.turn > seen_turn.get(&t.id).copied().unwrap_or_default(),
        });
    }
    for rows in &mut sections {
        rows.sort_by_key(|r| (std::cmp::Reverse(r.unread), std::cmp::Reverse(r.last_active)));
    }
    sections
}

impl App {
    pub(super) fn toggle_agents(&mut self) {
        self.show_agents = !self.show_agents || self.show_settings;
        self.show_settings = false;
        if self.show_agents {
            self.core.set_focus(None);
            self.shown = None;
        }
    }

    pub(super) fn agents_page(&mut self, ui: &mut Ui) {
        let sections = agent_sections(&self.core.lock(), &self.seen_turn);
        Frame::new().inner_margin(Margin::symmetric(24, 16)).show(ui, |ui| {
            ui.heading("Agents");
            ui.add_space(8.0);
            if sections.iter().all(Vec::is_empty) {
                ui.label(RichText::new("Agent activity across your projects will appear here.").color(p().muted));
                return;
            }
            egui::ScrollArea::vertical().id_salt("agents-overview").auto_shrink(false).show(ui, |ui| {
                for (name, rows) in ["Needs you", "Working", "Finished"].into_iter().zip(sections) {
                    if rows.is_empty() {
                        continue;
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("{name} ({})", rows.len())).font(medium(14.0)).color(p().text));
                    for agent in rows {
                        let detail = format!("{} · {}", agent.project_name, agent.label);
                        let label = if agent.unread {
                            format!("{}, {detail}, unread", agent.title)
                        } else {
                            format!("{}, {detail}", agent.title)
                        };
                        let response = ui.push_id(&agent.id, |ui| row(ui, &label, false, 0.0, |ui| {
                            let detail_width = ui.available_width() * 0.45;
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_sized([detail_width, 16.0], egui::Label::new(RichText::new(detail).size(12.0).color(p().muted)).truncate());
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let title = RichText::new(&agent.title).color(p().text);
                                    let title = if agent.unread { title.font(medium(14.0)) } else { title };
                                    ui.add(egui::Label::new(title).truncate());
                                });
                            });
                        })).inner;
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
            id: name.into(), name: name.into(), path: "/tmp".into(), archived,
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
        st.threads[2].last_turn_stopped = true;
        st.threads[5].archived = true;
        let [needs, working, finished] = agent_sections(&st, &HashMap::from([("stopped".into(), 1)]));
        assert_eq!(needs.iter().map(|r| (r.id.as_str(), r.project.as_str())).collect::<Vec<_>>(), [("approval", "two")]);
        assert_eq!(working.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["running"]);
        assert_eq!(finished.iter().map(|r| (r.label, r.unread)).collect::<Vec<_>>(), [("Result ready", true), ("Stopped", false)]);
    }
}

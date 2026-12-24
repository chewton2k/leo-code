use super::*;

const ROW: f32 = 84.0;
const UNARCHIVE: f32 = 104.0;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Shelf {
    #[default]
    All,
    Settled,
    Archived,
}

#[derive(Debug)]
struct Past {
    id: String,
    project: String,
    title: String,
    preview: String,
    detail: String,
    archived: bool,
    last_active: i64,
}

fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default().chars().take(200).collect()
}

fn age(now: i64, then: i64) -> String {
    let seconds = (now - then).max(0);
    match seconds {
        _ if then <= 0 => String::new(),
        0..60 => "Just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} h ago", seconds / 3600),
        86_400..172_800 => "Yesterday".into(),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

fn past_threads(st: &State, query: &str) -> Vec<Past> {
    let query = query.trim().to_lowercase();
    let mut past: Vec<Past> = st
        .threads
        .iter()
        .filter(|t| t.parent.is_none() && (t.archived || !(t.busy() || t.status == Status::WaitingApproval)))
        .filter_map(|t| {
            let project = st.project(&t.project)?;
            let reply = t.final_text.as_deref().unwrap_or_default();
            let found = query.is_empty()
                || [t.title.as_str(), t.harness.task.as_str(), reply, project.name.as_str()].iter().any(|text| text.to_lowercase().contains(&query));
            if !found {
                return None;
            }
            let mut detail = format!("{} · {}", project.name, t.provider.short_label());
            if project.archived {
                detail.push_str(" · Closed project");
            }
            if t.archived {
                detail.push_str(" · Archived");
            }
            Some(Past {
                id: t.id.clone(),
                project: t.project.clone(),
                title: t.title.clone(),
                preview: first_line(if reply.is_empty() { &t.harness.task } else { reply }),
                detail,
                archived: t.archived,
                last_active: t.last_active,
            })
        })
        .collect();
    past.sort_by_key(|p| std::cmp::Reverse(p.last_active));
    past
}

impl App {
    pub(super) fn history_page(&mut self, ui: &mut Ui) {
        let id = ui.make_persistent_id("history");
        let (mut query, mut shelf) = ui.data(|d| d.get_temp::<(String, Shelf)>(id)).unwrap_or_default();
        Frame::new().inner_margin(Margin::symmetric(24, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new("History").font(medium(14.0)).color(p().text));
            });
        });
        Frame::new().inner_margin(Margin::symmetric(24, 8)).show(ui, |ui| {
            ui.add(text_field(egui::TextEdit::singleline(&mut query)).hint_text("Search titles, requests and replies").desired_width(f32::INFINITY));
            ui.add_space(8.0);
            let mut past = past_threads(&self.core.lock(), &query);
            let archived = past.iter().filter(|p| p.archived).count();
            ui.horizontal(|ui| {
                ui.selectable_value(&mut shelf, Shelf::All, format!("All  {}", past.len()));
                ui.selectable_value(&mut shelf, Shelf::Settled, format!("Settled  {}", past.len() - archived));
                let tab = ui.selectable_value(&mut shelf, Shelf::Archived, format!("Archived  {archived}"));
                self.hot.insert("history-archived", tab.rect);
            });
            ui.add_space(8.0);
            past.retain(|p| shelf == Shelf::All || p.archived == (shelf == Shelf::Archived));
            if past.is_empty() {
                let why = if !query.trim().is_empty() {
                    "Nothing matches"
                } else if shelf == Shelf::Archived {
                    "No archived threads"
                } else {
                    "Finished threads will appear here"
                };
                ui.label(RichText::new(why).color(p().muted));
                return;
            }
            let now = crate::core::unix_now();
            egui::ScrollArea::vertical().id_salt(("history-list", shelf == Shelf::Archived)).auto_shrink(false).show_rows(
                ui,
                ROW,
                past.len(),
                |ui, range| {
                    for index in range {
                        self.history_row(ui, &past[index], now, index == 0);
                    }
                },
            );
        });
        ui.data_mut(|d| d.insert_temp(id, (query, shelf)));
    }

    fn history_row(&mut self, ui: &mut Ui, past: &Past, now: i64, first: bool) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::hover());
        let body = rect.with_max_x(rect.max.x - if past.archived { UNARCHIVE } else { 0.0 });
        let response = ui.interact(body, ui.id().with(("open-past", &past.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let label = format!("{}, {}, {}", past.title, past.detail, past.preview);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.as_str()));
        ui.painter().rect_filled(body, 8, row_fill(ui, &response, false));
        if response.has_focus() {
            ui.painter().rect_stroke(body, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        let mut content = ui.new_child(egui::UiBuilder::new().id_salt(&past.id).max_rect(body.shrink2(egui::vec2(12.0, 10.0))));
        content.spacing_mut().item_spacing.y = 4.0;
        content.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(age(now, past.last_active)).size(12.0).color(p().faint)).selectable(false));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&past.title).font(medium(14.0)).color(p().text)).truncate().selectable(false));
                });
            });
        });
        content.add(egui::Label::new(RichText::new(&past.preview).size(13.0).color(p().muted)).truncate().selectable(false));
        content.add(egui::Label::new(RichText::new(&past.detail).size(12.0).color(p().faint)).truncate().selectable(false));
        if first {
            self.hot.insert("history-first", response.rect);
        }
        if past.archived {
            let area = egui::Rect::from_min_max(egui::pos2(body.max.x + 8.0, rect.min.y), rect.max);
            let mut side = ui.new_child(egui::UiBuilder::new().id_salt(("unarchive", &past.id)).max_rect(area).layout(Layout::right_to_left(Align::Center)));
            if side.button("Unarchive").clicked() {
                self.core.set_archived(&past.id, false);
            }
        }
        if response.clicked() {
            self.open_thread(past.project.clone(), past.id.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_lists_finished_leads_newest_first_and_searches_what_was_said() {
        let thread = |id: &str, status: &str, at: i64, extra: serde_json::Value| {
            let mut value = serde_json::json!({
                "id": id, "project": "p", "title": id, "provider": "claude", "model": "default", "status": status, "last_active": at,
            });
            value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<Thread>(value).unwrap()
        };
        let st = State {
            projects: vec![Project { id: "p".into(), name: "leo".into(), path: "/tmp".into(), archived: false, setup: String::new(), scripts: vec![] }],
            threads: vec![
                thread("old", "Idle", 10, serde_json::json!({ "final_text": "\n  Fixed the Login bug\nmore" })),
                thread("shelved", "Idle", 30, serde_json::json!({ "archived": true })),
                thread("busy", "Running", 40, serde_json::json!({})),
                thread("worker", "Idle", 50, serde_json::json!({ "parent": "old" })),
            ],
            ..State::default()
        };
        let ids = |query: &str| past_threads(&st, query).into_iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids(""), ["shelved", "old"]);
        assert_eq!(ids("login"), ["old"]);
        assert_eq!(ids("absent"), Vec::<String>::new());
        assert_eq!(past_threads(&st, "old")[0].preview, "Fixed the Login bug");
        assert_eq!(past_threads(&st, "shelved")[0].detail, "leo · Claude · Archived");
        assert_eq!(age(100_000, 99_999), "Just now");
        assert_eq!(age(200_000, 100_000), "Yesterday");
        assert_eq!(age(100, 0), "");
    }
}

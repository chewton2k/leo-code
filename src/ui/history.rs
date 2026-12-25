use super::*;

const ROW: f32 = 52.0;
const ASKED_CAP: usize = 4_000;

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
    detail: String,
    face: (String, String),
    provider: Provider,
    color: Color32,
    archived: bool,
    last_active: i64,
}

fn local_day(secs: i64) -> i64 {
    let (at, mut tm) = (secs as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    // SAFETY: localtime_r only writes the zeroed struct it is given.
    unsafe { libc::localtime_r(&at, &mut tm) };
    (secs + tm.tm_gmtoff).div_euclid(86_400)
}

fn day_group(days_ago: i64) -> &'static str {
    match days_ago {
        ..=0 => "Today",
        1 => "Yesterday",
        2..7 => "This week",
        _ => "Earlier",
    }
}

enum Entry {
    Day(&'static str),
    Thread(usize),
}

fn by_day(past: &[Past], today: i64) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut last = "";
    for (index, thread) in past.iter().enumerate() {
        let group = day_group(today - local_day(thread.last_active));
        if group != last {
            entries.push(Entry::Day(group));
            last = group;
        }
        entries.push(Entry::Thread(index));
    }
    entries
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
            let (place, closed) = st.place(t)?;
            let reply = t.final_text.as_deref().unwrap_or_default();
            let found = query.is_empty()
                || [t.title.as_str(), t.harness.task.as_str(), reply, place].iter().any(|text| text.to_lowercase().contains(&query));
            if !found {
                return None;
            }
            let mut detail = format!("{place} · {}", t.provider.short_label());
            if closed {
                detail.push_str(" · Closed project");
            }
            if t.archived {
                detail.push_str(" · Archived");
            }
            Some(Past {
                id: t.id.clone(),
                project: t.project.clone(),
                title: t.title.clone(),
                detail,
                face: face(t),
                provider: t.provider,
                color: status_color(t),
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
        let (mut query, mut shelf, mut selected) = ui.data(|d| d.get_temp::<(String, Shelf, String)>(id)).unwrap_or_default();
        Frame::new().inner_margin(Margin::symmetric(24, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new("History").font(medium(14.0)).color(p().text));
            });
        });
        let mut past = past_threads(&self.core.lock(), &query);
        let archived = past.iter().filter(|p| p.archived).count();
        Frame::new().inner_margin(Margin::symmetric(24, 8)).show(ui, |ui| {
            ui.add(text_field(egui::TextEdit::singleline(&mut query)).hint_text("Search titles, requests and replies").desired_width(f32::INFINITY));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut shelf, Shelf::All, format!("All  {}", past.len()));
                ui.selectable_value(&mut shelf, Shelf::Settled, format!("Settled  {}", past.len() - archived));
                let tab = ui.selectable_value(&mut shelf, Shelf::Archived, format!("Archived  {archived}"));
                self.hot.insert("history-archived", tab.rect);
            });
        });
        past.retain(|p| shelf == Shelf::All || p.archived == (shelf == Shelf::Archived));
        if past.is_empty() {
            let why = if !query.trim().is_empty() {
                "Nothing matches"
            } else if shelf == Shelf::Archived {
                "No archived threads"
            } else {
                "Finished threads will appear here"
            };
            Frame::new().inner_margin(Margin::symmetric(24, 8)).show(ui, |ui| ui.label(RichText::new(why).color(p().muted)));
        } else {
            if !past.iter().any(|p| p.id == selected) {
                selected = past[0].id.clone();
            }
            let area = ui.available_rect_before_wrap();
            let split = area.left() + (area.width() * 0.4).clamp(220.0, 340.0);
            ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, p().line));
            ui.painter().vline(split, area.y_range(), Stroke::new(1.0, p().line));
            let now = crate::core::unix_now();
            let left = area.with_max_x(split).shrink2(egui::vec2(12.0, 8.0));
            let mut list = ui.new_child(egui::UiBuilder::new().id_salt("history-left").max_rect(left));
            list.spacing_mut().item_spacing.y = 0.0;
            let entries = by_day(&past, local_day(now));
            egui::ScrollArea::vertical().id_salt(("history-list", shelf == Shelf::Archived)).auto_shrink(false).show_rows(
                &mut list,
                ROW,
                entries.len(),
                |ui, range| {
                    for entry in &entries[range] {
                        match *entry {
                            Entry::Day(name) => {
                                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::hover());
                                ui.painter().text(rect.left_bottom() + egui::vec2(12.0, -8.0), egui::Align2::LEFT_BOTTOM, name, medium(12.5), p().muted);
                            }
                            Entry::Thread(index) => self.history_row(ui, &past[index], now, &mut selected, index == 0),
                        }
                    }
                },
            );
            if let Some(shown) = past.iter().find(|p| p.id == selected) {
                let right = area.with_min_x(split + 1.0).with_min_y(area.top() + 1.0);
                let mut pane = ui.new_child(egui::UiBuilder::new().id_salt("history-right").max_rect(right));
                self.history_reading(&mut pane, shown, now);
            }
            ui.advance_cursor_after_rect(area);
        }
        ui.data_mut(|d| d.insert_temp(id, (query, shelf, selected)));
    }

    fn history_row(&mut self, ui: &mut Ui, past: &Past, now: i64, selected: &mut String, first: bool) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::hover());
        let body = rect.shrink2(egui::vec2(0.0, 2.0));
        let response = ui.interact(body, ui.id().with(("open-past", &past.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let detail = format!("{} · {}", age(now, past.last_active), past.detail);
        let label = format!("{}, {detail}", past.title);
        let on = *selected == past.id;
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, label.as_str()));
        ui.painter().rect_filled(body, 8, row_fill(ui, &response, on));
        if response.has_focus() {
            ui.painter().rect_stroke(body, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        let mut content = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(&past.id)
                .max_rect(body.shrink2(egui::vec2(12.0, 6.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        content.spacing_mut().item_spacing.x = 8.0;
        content.scope(|ui| {
            if past.archived {
                ui.multiply_opacity(0.5);
            }
            agent_mark(ui, &past.face, past.provider, Some(past.color));
        });
        content.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(egui::Label::new(RichText::new(&past.title).font(medium(13.5)).color(p().text)).truncate().selectable(false));
            ui.add(egui::Label::new(RichText::new(&detail).size(12.0).color(p().faint)).truncate().selectable(false));
        });
        if first {
            self.hot.insert("history-first", response.rect);
        }
        if response.clicked() {
            selected.clone_from(&past.id);
        }
        if response.double_clicked() {
            self.open_thread(past.project.clone(), past.id.clone());
        }
    }

    fn history_reading(&mut self, ui: &mut Ui, past: &Past, now: i64) {
        self.core.ensure_loaded(&past.id);
        let (asked, reply) = {
            let st = self.core.lock();
            let thread = st.thread(&past.id);
            let asked = thread.and_then(|t| t.items.iter().find(|i| i.kind == Kind::User)).map(|i| i.text.chars().take(ASKED_CAP).collect::<String>());
            (asked, thread.and_then(|t| t.final_text.clone()))
        };
        egui::ScrollArea::vertical().id_salt(("history-reading", &past.id)).auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(32, 20)).show(ui, |ui| {
                ui.set_width(ui.available_width().min(760.0));
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.add(egui::Label::new(RichText::new(&past.title).font(medium(18.0)).color(p().text)).wrap());
                ui.label(RichText::new(format!("{} · {}", past.detail, age(now, past.last_active))).size(12.0).color(p().faint));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let open = ui.add(primary_button("Open thread"));
                    self.hot.insert("history-open", open.rect);
                    if open.clicked() {
                        self.open_thread(past.project.clone(), past.id.clone());
                    }
                    if past.archived && ui.button("Unarchive").clicked() {
                        self.core.set_archived(&past.id, false);
                    }
                });
                if let Some(asked) = asked {
                    ui.add_space(12.0);
                    ui.label(tag("You asked"));
                    crate::theme::card(p().tint).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(asked).color(p().text)).wrap());
                    });
                }
                ui.add_space(12.0);
                ui.label(tag("Last reply"));
                match reply.filter(|r| !r.trim().is_empty()) {
                    Some(reply) => super::thread::markdown(ui, &mut self.md, &format!("history-{}", past.id), &reply, p().text, false),
                    None => {
                        ui.label(RichText::new("No reply was saved for this thread").color(p().muted));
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
        assert_eq!([day_group(0), day_group(1), day_group(6), day_group(7)], ["Today", "Yesterday", "This week", "Earlier"]);
        assert_eq!(past_threads(&st, "shelved")[0].detail, "leo · Claude · Archived");
        assert_eq!(age(100_000, 99_999), "Just now");
        assert_eq!(age(200_000, 100_000), "Yesterday");
        assert_eq!(age(100, 0), "");
    }
}

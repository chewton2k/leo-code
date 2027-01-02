use super::*;
use super::filters::{self, Name, Piece};

const ROW: f32 = 62.0;
const ROW_PORTRAIT_W: f32 = 38.0;
const PILL_H_COMPACT: f32 = 18.0;
const PILL_H: f32 = 22.0;
const ASKED_CAP: usize = 4_000;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Shelf {
    #[default]
    All,
    Settled,
    Archived,
}

impl Shelf {
    const EACH: [(Shelf, &'static str, &'static str); 3] =
        [(Shelf::All, "All", icon::CLOCK_COUNTER_CLOCKWISE), (Shelf::Settled, "Settled", icon::CHECK), (Shelf::Archived, "Archived", icon::ARCHIVE)];

    fn holds(self, past: &Past) -> bool {
        match self {
            Shelf::All => true,
            Shelf::Settled => past.settled,
            Shelf::Archived => past.archived,
        }
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
struct Look {
    query: String,
    shelf: Shelf,
    project: Option<String>,
    provider: Option<Provider>,
    selected: String,
}

impl Look {
    fn shows(&self, past: &Past) -> bool {
        self.shelf.holds(past) && self.picks(past)
    }

    fn picks(&self, past: &Past) -> bool {
        self.project.as_ref().is_none_or(|id| *id == past.project) && self.provider.is_none_or(|provider| provider == past.provider)
    }
}

#[derive(Debug)]
struct Past {
    id: String,
    project: String,
    project_name: String,
    project_data: Option<Project>,
    closed: bool,
    title: String,
    detail: String,
    face: (String, String),
    provider: Provider,
    model_label: String,
    group: agents::AgentGroup,
    status_label: &'static str,
    archived: bool,
    settled: bool,
    last_active: i64,
}

pub(super) fn local_day(secs: i64) -> i64 {
    let (at, mut tm) = (secs as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    // SAFETY: localtime_r only writes the zeroed struct it is given.
    unsafe { libc::localtime_r(&at, &mut tm) };
    (secs + tm.tm_gmtoff).div_euclid(86_400)
}

pub(super) fn full_timestamp(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    let (at, mut tm) = (secs as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    // SAFETY: localtime_r only writes the zeroed struct it is given.
    unsafe { libc::localtime_r(&at, &mut tm) };
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = MONTHS.get(tm.tm_mon.clamp(0, 11) as usize).copied().unwrap_or("");
    format!(
        "{month} {}, {} at {}",
        tm.tm_mday,
        tm.tm_year + 1900,
        crate::theme::format_time(tm.tm_hour, tm.tm_min, false)
    )
}

fn day_group(days_ago: i64) -> &'static str {
    match days_ago {
        ..=0 => "Today",
        1 => "Yesterday",
        2..7 => "This week",
        _ => "Earlier",
    }
}

fn day_icon(group: &'static str) -> &'static str {
    match group {
        "Today" => icon::CLOCK,
        "Yesterday" => icon::CLOCK_COUNTER_CLOCKWISE,
        "This week" => icon::CALENDAR,
        _ => icon::CALENDAR_BLANK,
    }
}

enum Entry {
    Day(&'static str, usize),
    Thread(usize),
}

fn by_day(past: &[Past], today: i64) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut i = 0;
    while i < past.len() {
        let group = day_group(today - local_day(past[i].last_active));
        let start = i;
        while i < past.len() && day_group(today - local_day(past[i].last_active)) == group {
            i += 1;
        }
        entries.push(Entry::Day(group, i - start));
        for index in start..i {
            entries.push(Entry::Thread(index));
        }
    }
    entries
}

pub(super) fn age(now: i64, then: i64) -> String {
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

fn group_style(group: agents::AgentGroup) -> (&'static str, Color32) {
    match group {
        agents::AgentGroup::NeedsAttention => (icon::WARNING, p().agent),
        agents::AgentGroup::Working => (icon::CIRCLE_NOTCH, p().agent),
        agents::AgentGroup::Failed => (icon::X_CIRCLE, p().bad),
        agents::AgentGroup::Stopping => (icon::STOP_CIRCLE, p().warn),
        agents::AgentGroup::Finished => (icon::CHECK_CIRCLE, p().good),
        agents::AgentGroup::Cancelled => (icon::STOP, p().warn),
        agents::AgentGroup::Idle => (icon::CIRCLE, p().faint),
        agents::AgentGroup::Captains => (icon::ANCHOR, p().faint),
    }
}

fn outcome_badge(past: &Past) -> (&'static str, &'static str, Color32) {
    let (glyph, color) = group_style(past.group);
    let label = match past.group {
        agents::AgentGroup::Finished => "Finished",
        _ => past.status_label,
    };
    (glyph, label, color)
}

fn status_badge(past: &Past) -> (&'static str, &'static str, Color32) {
    if past.archived {
        (icon::ARCHIVE, "Archived", p().faint)
    } else {
        outcome_badge(past)
    }
}

struct PillLayout {
    width: f32,
    height: f32,
    pad_x: f32,
    gap: f32,
    corner: u8,
    icon: std::sync::Arc<egui::Galley>,
    text: std::sync::Arc<egui::Galley>,
    color: Color32,
    text_color: Color32,
}

fn layout_status_pill(ui: &Ui, glyph: &str, label: &str, color: Color32, compact: bool) -> PillLayout {
    let muted = color == p().faint;
    let text_color = if muted { p().muted } else { color };
    let pad_x = if compact { 6.0 } else { 8.0 };
    let gap = 4.0;
    let font_size = if compact { 11.0 } else { 11.5 };
    let height = if compact { PILL_H_COMPACT } else { PILL_H };
    let corner = if compact { 5 } else { 6 };
    let icon = ui.painter().layout_no_wrap(glyph.into(), icon_font(font_size), color);
    let text = ui.painter().layout_no_wrap(label.into(), medium(font_size), text_color);
    let width = pad_x * 2.0 + icon.size().x + gap + text.size().x;
    PillLayout { width, height, pad_x, gap, corner, icon, text, color, text_color }
}

fn paint_status_pill(ui: &Ui, rect: egui::Rect, pill: PillLayout) {
    let muted = pill.color == p().faint;
    let fill = if muted { p().tint } else { pill.color.gamma_multiply(0.14) };
    let border = if muted { p().line } else { pill.color.gamma_multiply(0.28) };
    ui.painter().rect_filled(rect, pill.corner, fill);
    ui.painter().rect_stroke(rect, pill.corner, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    let icon_x = rect.left() + pill.pad_x;
    let icon_w = pill.icon.size().x;
    let icon_y = rect.center().y - pill.icon.mesh_bounds.center().y;
    ui.painter().galley(egui::pos2(icon_x, icon_y), pill.icon, pill.color);
    let text_x = icon_x + icon_w + pill.gap;
    let text_y = rect.center().y - pill.text.mesh_bounds.center().y;
    ui.painter().galley(egui::pos2(text_x, text_y), pill.text, pill.text_color);
}

pub(super) fn status_pill(ui: &mut Ui, glyph: &str, label: &str, color: Color32, compact: bool) -> egui::Response {
    let pill = layout_status_pill(ui, glyph, label, color, compact);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(pill.width, pill.height), Sense::hover());
    paint_status_pill(ui, rect, pill);
    resp
}

#[derive(Clone, Copy)]
enum PortraitSize {
    Row,
    Hero,
}

fn portrait_tile(ui: &mut Ui, (art, who): &(String, String), provider: Provider, dimmed: bool, size: PortraitSize) -> egui::Response {
    let (tile_size, sprite_size, badge_radius, corner, elevated) = match size {
        PortraitSize::Row => (34.0, 24.0, 6.5, 9_u8, false),
        PortraitSize::Hero => (60.0, 48.0, 10.0, 14_u8, true),
    };
    let overhang = badge_radius * 0.6;
    let (alloc, resp) = ui.allocate_exact_size(egui::vec2(tile_size + overhang, tile_size + overhang), Sense::hover());
    let tile = egui::Rect::from_min_size(alloc.min, egui::Vec2::splat(tile_size));
    if elevated {
        ui.painter().add(lift().as_shape(tile, corner));
    }
    if elevated {
        ui.painter().rect(tile, corner, p().raised, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
    }
    let portrait = sprites::has(art);
    if portrait {
        let art_rect = egui::Rect::from_center_size(tile.center(), egui::Vec2::splat(sprite_size));
        // new_child avoids allocating a phantom slot (and extra item_spacing) only on sprite rows.
        let mut art_ui = ui.new_child(egui::UiBuilder::new().max_rect(art_rect));
        if dimmed {
            art_ui.multiply_opacity(0.6);
        }
        sprites::paint(&art_ui, art_rect, art, sprites::Pose::Still);
        let badge_center = tile.right_bottom() - egui::vec2(badge_radius * 0.4, badge_radius * 0.4);
        let logo_size = (badge_radius * 1.2).round();
        ui.painter().circle(badge_center, badge_radius, p().raised, Stroke::new(1.0, p().line));
        provider_logo(provider, logo_size).paint_at(ui, egui::Rect::from_center_size(badge_center, egui::Vec2::splat(logo_size)));
    } else {
        let logo_size = (sprite_size * 0.68).round();
        provider_logo(provider, logo_size).paint_at(ui, egui::Rect::from_center_size(tile.center(), egui::Vec2::splat(logo_size)));
    }
    resp.on_hover_text(if portrait { format!("{who} · {}", provider.label()) } else { provider.label().to_string() })
}

pub(crate) fn past_matches<'a>(st: &'a State, query: &str) -> Vec<(&'a Thread, &'a str, bool)> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<_> = st
        .threads
        .iter()
        .filter(|t| t.parent.is_none() && !t.is_side_chat() && (t.archived || !(t.busy() || t.status == Status::WaitingApproval)))
        .filter_map(|t| {
            let (place, closed) = st.place(t)?;
            let reply = t.final_text.as_deref().unwrap_or_default();
            let matches = query.is_empty()
                || [t.title.as_str(), t.harness.task.as_str(), reply, place].iter().any(|text| text.to_lowercase().contains(&query));
            matches.then_some((t, place, closed))
        })
        .collect();
    found.sort_by_key(|(t, ..)| std::cmp::Reverse(t.last_active));
    found
}

fn past_threads(st: &State, query: &str) -> Vec<Past> {
    past_matches(st, query)
        .into_iter()
        .map(|(t, place, closed)| {
            let mut detail = format!("{place} · {}", t.provider.short_label());
            if closed {
                detail.push_str(" · Closed project");
            }
            if t.archived {
                detail.push_str(" · Archived");
            } else if t.settled {
                detail.push_str(" · Settled");
            } else if let Some(snooze) = t.snooze {
                detail.push_str(&format!(" · Snoozed until {}", crate::core::snooze::long_label(crate::core::unix_now(), snooze.until)));
            }
            let (group, status_label) = agent_classify(st, t);
            let model_label = if t.model.is_empty() || t.model == "default" { String::new() } else { model_label(st, &t.model) };
            Past {
                id: t.id.clone(),
                project: t.project.clone(),
                project_name: place.to_string(),
                project_data: st.project(&t.project).cloned().or_else(|| (t.project.is_empty() && t.captain.is_none()).then(Project::none)),
                closed,
                title: t.title.clone(),
                detail,
                face: face(t),
                provider: t.provider,
                model_label,
                group,
                status_label,
                archived: t.archived,
                settled: t.settled,
                last_active: t.last_active,
            }
        })
        .collect()
}

impl App {
    fn history_filters(&mut self, ui: &mut Ui, past: &[Past], look: &mut Look, roomy: bool) {
        let worded = |piece: Piece, words: &str| {
            let mut pieces = vec![piece];
            if roomy {
                pieces.push(Piece::Words(words.to_owned()));
            }
            pieces
        };
        let mut seen = HashSet::new();
        let mut projects: Vec<(&str, &Project)> =
            past.iter().filter_map(|p| Some((p.project_name.as_str(), p.project_data.as_ref()?))).filter(|(_, project)| seen.insert(&project.id)).collect();
        projects.sort_by_cached_key(|(name, project)| (name.to_lowercase(), project.id.clone()));
        let any = |glyph: &'static str| Some(ico(glyph).size(15.0).color(p().muted).into());

        let pieces = match look.provider {
            Some(provider) => worded(Piece::Agent(provider), provider.label()),
            None => worded(Piece::Icon(icon::ROBOT, p().muted), "Agent"),
        };
        let button = self.filter_button(ui, Name { label: "Agent", hint: "Filter by agent", drops: true }, &pieces);
        self.hot.insert("history-agent", button.rect);
        egui::Popup::menu(&button).show(|ui| {
            menu_list(ui);
            if menu_choice(ui, any(icon::ROBOT), "All agents", "", look.provider.is_none()).clicked() {
                look.provider = None;
            }
            for provider in Provider::ALL {
                if menu_choice(ui, Some(provider_logo(provider, 15.0).into()), provider.label(), "", look.provider == Some(provider)).clicked() {
                    look.provider = Some(provider);
                }
            }
        });

        let picked = look.project.as_ref().and_then(|id| projects.iter().find(|(_, project)| project.id == *id));
        let pieces = match picked {
            Some((name, project)) => worded(Piece::Project(Box::new((*project).clone())), name),
            None => worded(Piece::Icon(icon::STACK, if look.project.is_some() { p().text } else { p().muted }), "Project"),
        };
        let button = self.filter_button(ui, Name { label: "Project", hint: "Filter by project", drops: true }, &pieces);
        self.hot.insert("history-project", button.rect);
        egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            menu_list(ui);
            filters::names(ui, button.id.with("find"), "Search projects", button.clicked(), |ui, query| {
                if query.is_empty() && menu_choice(ui, any(icon::STACK), "All projects", "", look.project.is_none()).clicked() {
                    look.project = None;
                    ui.close();
                }
                for (name, project) in projects.iter().filter(|(name, _)| name.to_lowercase().contains(query)) {
                    let row = menu_row(ui, name, look.project.as_ref() == Some(&project.id), |ui| {
                        self.project_badge(ui, project, 16.0, Sense::hover());
                        filters::words(ui, name);
                    });
                    if row.clicked() {
                        look.project = Some(project.id.clone());
                        ui.close();
                    }
                }
            });
        });

        let (_, name, glyph) = Shelf::EACH.into_iter().find(|(shelf, ..)| *shelf == look.shelf).unwrap_or(Shelf::EACH[0]);
        let ink = if look.shelf == Shelf::All { p().muted } else { p().text };
        let button = self.filter_button(ui, Name { label: "Status", hint: "Filter by status", drops: true }, &worded(Piece::Icon(glyph, ink), name));
        self.hot.insert("history-status", button.rect);
        egui::Popup::menu(&button).show(|ui| {
            menu_list(ui);
            for (shelf, name, glyph) in Shelf::EACH {
                let count = past.iter().filter(|p| shelf.holds(p) && look.picks(p)).count().to_string();
                if menu_choice(ui, any(glyph), name, &count, look.shelf == shelf).clicked() {
                    look.shelf = shelf;
                }
            }
        });
    }

    pub(super) fn history_page(&mut self, ui: &mut Ui) {
        let id = ui.make_persistent_id("history");
        let search_id = ui.make_persistent_id("history-search");
        let mut look = ui.data(|d| d.get_temp::<Look>(id)).unwrap_or_default();
        let mut past = past_threads(&self.core.lock(), &look.query);
        let total = past.len();
        let roomy = ui.available_width() >= 760.0;
        let stacked_tools = ui.available_width() < 460.0;
        Frame::new().inner_margin(Margin::symmetric(24, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(sidebar::under_toggle(ui));
                ui.label(RichText::new("History").font(medium(14.0)).color(p().text));
            });
        });
        Frame::new().inner_margin(Margin { left: 24, right: 24, top: 2, bottom: 12 }).show(ui, |ui| {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), filters::HEIGHT), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                self.history_filters(ui, &past, &mut look, roomy);
                if !stacked_tools {
                    search_bar(ui, search_id, &mut look.query, "Search titles, requests and replies");
                }
            });
            if stacked_tools {
                ui.add_space(6.0);
                search_bar(ui, search_id, &mut look.query, "Search history");
            }
        });
        past.retain(|p| look.shows(p));
        if past.is_empty() {
            let area = ui.available_rect_before_wrap();
            ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, p().line));
            Frame::new().inner_margin(Margin::symmetric(24, 12)).show(ui, |ui| {
                ui.add_space((ui.available_height() * 0.22).max(24.0));
                let searching = !look.query.trim().is_empty() && total == 0;
                let others = total > 0 && (look.project.is_some() || look.provider.is_some() || !look.query.trim().is_empty());
                let (glyph, heading, body, action) = if searching {
                    (
                        icon::MAGNIFYING_GLASS,
                        "No matching threads",
                        format!("Nothing matched “{}”. Try a different title, request, or reply.", look.query.trim()),
                        Some((icon::X, "Clear search")),
                    )
                } else if others {
                    (
                        icon::STACK,
                        "No matching threads",
                        "No thread fits these filters.".to_string(),
                        Some((icon::X, "Clear filters")),
                    )
                } else if look.shelf == Shelf::Archived {
                    (
                        icon::ARCHIVE,
                        "No archived threads",
                        "Threads you archive from the sidebar will be kept here for later.".to_string(),
                        (total > 0).then_some((icon::STACK, "View all threads")),
                    )
                } else if look.shelf == Shelf::Settled {
                    (
                        icon::CHECK,
                        "No settled threads",
                        "Threads folded under Settled in the sidebar will appear here.".to_string(),
                        (total > 0).then_some((icon::STACK, "View all threads")),
                    )
                } else {
                    (
                        icon::CLOCK_COUNTER_CLOCKWISE,
                        "No history yet",
                        "Finished, stopped, and archived threads will appear here.".to_string(),
                        None,
                    )
                };
                let max_w = ui.available_width().min(420.0);
                ui.vertical_centered(|ui| {
                    ui.set_max_width(max_w);
                    if empty_state(ui, glyph, heading, &body, action) {
                        if searching {
                            look.query.clear();
                        } else {
                            look = Look { query: std::mem::take(&mut look.query), ..Default::default() };
                        }
                    }
                });
            });
        } else {
            if !past.iter().any(|p| p.id == look.selected) {
                look.selected = past[0].id.clone();
            }
            let area = ui.available_rect_before_wrap();
            let stacked = area.width() < 620.0;
            let split = if stacked { area.top() + area.height() * 0.42 } else { area.left() + (area.width() * 0.38).clamp(280.0, 390.0) };
            ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, p().line));
            let (left, right) = if stacked {
                ui.painter().hline(area.x_range(), split, Stroke::new(1.0, p().line));
                area.split_top_bottom_at_y(split)
            } else {
                ui.painter().vline(split, area.y_range(), Stroke::new(1.0, p().line));
                area.split_left_right_at_x(split)
            };
            let now = crate::core::unix_now();
            let left = left.shrink2(egui::vec2(10.0, 8.0));
            let mut list = ui.new_child(egui::UiBuilder::new().id_salt("history-left").max_rect(left));
            list.spacing_mut().item_spacing.y = 0.0;
            let entries = by_day(&past, local_day(now));
            egui::ScrollArea::vertical().id_salt(("history-list", look.shelf == Shelf::Archived)).auto_shrink(false).show_rows(
                &mut list,
                ROW,
                entries.len(),
                |ui, range| {
                    for entry in &entries[range] {
                        match *entry {
                            Entry::Day(name, count) => {
                                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::hover());
                                let mut head = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(rect.with_min_y(rect.bottom() - 28.0).shrink2(egui::vec2(10.0, 0.0)))
                                        .layout(Layout::left_to_right(Align::Center)),
                                );
                                head.spacing_mut().item_spacing.x = 6.0;
                                head.label(ico(day_icon(name)).size(12.5).color(p().faint));
                                head.label(RichText::new(name).font(medium(12.0)).color(p().muted));
                                head.label(RichText::new(count.to_string()).size(11.5).color(p().faint));
                                let line_left = head.min_rect().right() + 10.0;
                                let line_right = rect.right() - 10.0;
                                if line_right > line_left {
                                    ui.painter().hline(line_left..=line_right, rect.bottom() - 14.0, Stroke::new(1.0, p().line.gamma_multiply(0.75)));
                                }
                            }
                            Entry::Thread(index) => self.history_row(ui, &past[index], now, &mut look.selected, index == 0),
                        }
                    }
                },
            );
            if let Some(shown) = past.iter().find(|p| p.id == look.selected) {
                let mut pane = ui.new_child(egui::UiBuilder::new().id_salt("history-right").max_rect(right));
                self.history_reading(&mut pane, shown, now);
            }
            ui.advance_cursor_after_rect(area);
        }
        ui.data_mut(|d| d.insert_temp(id, look));
    }

    fn history_row(&mut self, ui: &mut Ui, past: &Past, now: i64, selected: &mut String, first: bool) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let body = rect.shrink2(egui::vec2(2.0, 2.5));
        let response = ui.interact(body, ui.id().with(("open-past", &past.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let when = age(now, past.last_active);
        let (_, badge_label, badge_color) = status_badge(past);
        let detail = if when.is_empty() { past.detail.clone() } else { format!("{when} · {}", past.detail) };
        let label = format!("{}, {badge_label}, {detail}", past.title);
        let on = *selected == past.id;
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, label.as_str()));
        ui.painter().rect_filled(body, 10, row_fill(ui, &response, on));
        if on {
            ui.painter().rect_stroke(body, 10, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
            let bar = egui::Rect::from_center_size(egui::pos2(body.left() + 4.5, body.center().y), egui::vec2(3.0, 24.0));
            ui.painter().rect_filled(bar, 2, p().accent);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(body, 10, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        let inner = body.shrink2(egui::vec2(10.0, 8.0)).with_min_x(body.left() + 13.0);
        let portrait_rect = egui::Rect::from_min_size(
            egui::pos2(inner.left(), inner.center().y - ROW_PORTRAIT_W / 2.0),
            egui::Vec2::splat(ROW_PORTRAIT_W),
        );
        let mut portrait_ui = ui.new_child(egui::UiBuilder::new().id_salt((&past.id, "portrait")).max_rect(portrait_rect));
        portrait_tile(&mut portrait_ui, &past.face, past.provider, past.archived, PortraitSize::Row);
        let text_left = inner.left() + ROW_PORTRAIT_W + 10.0;
        let line1 = egui::Rect::from_min_max(egui::pos2(text_left, inner.top()), egui::pos2(inner.right(), inner.top() + 19.0));
        let line2 = egui::Rect::from_min_max(egui::pos2(text_left, inner.top() + 22.0), egui::pos2(inner.right(), inner.top() + 41.0));
        let mut title_max_x = line1.right();
        if !when.is_empty() {
            let age_galley = ui.painter().layout_no_wrap(compact_age(now, past.last_active), egui::FontId::proportional(11.5), p().faint);
            let age_x = line1.right() - age_galley.size().x;
            let age_y = line1.center().y - age_galley.mesh_bounds.center().y;
            ui.painter().galley(egui::pos2(age_x, age_y), age_galley, p().faint);
            title_max_x = (age_x - 8.0).max(line1.left());
        }
        let mut title_ui = ui.new_child(egui::UiBuilder::new().id_salt((&past.id, "title")).max_rect(line1.with_max_x(title_max_x)).layout(Layout::left_to_right(Align::Center)));
        let title_color = if on || !past.archived { p().text } else { p().muted };
        title_ui.add(egui::Label::new(RichText::new(&past.title).font(medium(13.0)).color(title_color)).truncate().selectable(false));
        let mut left_max_x = line2.right();
        if !matches!(badge_label, "Finished" | "Idle") {
            let color = if badge_color == p().faint { p().muted } else { badge_color };
            let state = ui.painter().text(line2.right_center(), egui::Align2::RIGHT_CENTER, badge_label, medium(12.0), color);
            left_max_x = (state.left() - 8.0).max(line2.left());
        }
        let icon_rect = egui::Rect::from_center_size(egui::pos2(line2.left() + 6.5, line2.center().y), egui::Vec2::splat(13.0));
        let mut icon_clicked = false;
        let mut icon_double_clicked = false;
        if let Some(project) = &past.project_data {
            let mut icon_ui = ui.new_child(egui::UiBuilder::new().id_salt((&past.id, "proj")).max_rect(icon_rect));
            let icon_resp = self.project_icon(&mut icon_ui, project, 13.0);
            icon_clicked = icon_resp.clicked();
            icon_double_clicked = icon_resp.double_clicked();
        } else {
            let user = ui.painter().layout_no_wrap(icon::USER_CIRCLE.into(), icon_font(13.0), p().faint);
            ui.painter().galley(
                egui::pos2(icon_rect.center().x - user.size().x / 2.0, icon_rect.center().y - user.mesh_bounds.center().y),
                user,
                p().faint,
            );
        }
        let proj_rect = egui::Rect::from_min_max(egui::pos2((icon_rect.right() + 5.0).min(left_max_x), line2.top()), egui::pos2(left_max_x, line2.bottom()));
        let mut proj_ui = ui.new_child(egui::UiBuilder::new().id_salt((&past.id, "proj-name")).max_rect(proj_rect).layout(Layout::left_to_right(Align::Center)));
        proj_ui.add(egui::Label::new(RichText::new(&past.project_name).size(12.0).color(p().faint)).truncate().selectable(false));
        if first {
            self.hot.insert("history-first", response.rect);
        }
        if response.clicked() || icon_clicked {
            selected.clone_from(&past.id);
        }
        if response.double_clicked() || icon_double_clicked {
            self.open_thread(past.project.clone(), past.id.clone());
        }
    }

    fn history_reading(&mut self, ui: &mut Ui, past: &Past, now: i64) {
        self.core.ensure_loaded(&past.id);
        let (asked, reply) = {
            let st = self.core.lock();
            let thread = st.thread(&past.id);
            let asked = thread.and_then(|t| t.items.iter().find(|i| i.kind == Kind::User)).map(|i| crate::github::shown(&i.text).chars().take(ASKED_CAP).collect::<String>());
            (asked, thread.and_then(|t| t.final_text.clone().or_else(|| t.items.iter().rev().find(|i| i.kind == Kind::Assistant).map(|i| i.text.clone()))))
        };
        let when = age(now, past.last_active);
        let exact_time = full_timestamp(past.last_active);
        let (badge_icon, badge_label, badge_color) = status_badge(past);
        super::thread::page_scroll(ui, ("history-reading", &past.id), false, |ui| {
            Frame::new().inner_margin(Margin::symmetric(20, 18)).show(ui, |ui| {
                ui.set_width(ui.available_width().min(780.0));
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    portrait_tile(ui, &past.face, past.provider, past.archived, PortraitSize::Hero);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.spacing_mut().interact_size.y = PILL_H;
                            status_pill(ui, badge_icon, badge_label, badge_color, false);
                            if past.archived
                                && matches!(
                                    past.group,
                                    agents::AgentGroup::Failed
                                        | agents::AgentGroup::Finished
                                        | agents::AgentGroup::Cancelled
                                        | agents::AgentGroup::Stopping
                                )
                            {
                                let (out_icon, out_label, out_color) = outcome_badge(past);
                                status_pill(ui, out_icon, out_label, out_color, false);
                            }
                            if past.closed {
                                status_pill(ui, icon::FOLDER_SIMPLE, "Closed project", p().faint, false);
                            }
                            if !past.face.1.is_empty() {
                                let name = ui.painter().layout_no_wrap(past.face.1.clone(), egui::FontId::proportional(12.0), p().faint);
                                let (name_rect, _) = ui.allocate_exact_size(egui::vec2(name.size().x + 4.0, PILL_H), Sense::hover());
                                ui.painter().galley(
                                    egui::pos2(name_rect.left() + 2.0, name_rect.center().y - name.mesh_bounds.center().y),
                                    name,
                                    p().faint,
                                );
                            }
                        });
                        ui.add(egui::Label::new(RichText::new(&past.title).font(medium(20.0)).color(p().text)).wrap());
                    });
                });
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                    if let Some(project) = &past.project_data {
                        self.project_icon(ui, project, 14.0);
                    } else {
                        ui.label(ico(icon::USER_CIRCLE).size(14.0).color(p().faint));
                    }
                    ui.label(tag(&past.project_name));
                    ui.label(tag("·"));
                    ui.add(provider_logo(past.provider, 14.0));
                    let model = if past.model_label.is_empty() {
                        past.provider.label().to_string()
                    } else {
                        format!("{} · {}", past.provider.short_label(), past.model_label)
                    };
                    ui.label(tag(&model));
                    if !when.is_empty() {
                        ui.label(tag("·"));
                        ui.label(tag(&when)).on_hover_text(exact_time);
                    }
                });
                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let open = ui.add(
                        egui::Button::new((
                            RichText::new("Open thread").font(medium(13.0)).color(p().on_accent),
                            ico(icon::ARROW_UP_RIGHT).size(13.0).color(p().on_accent),
                        ))
                        .fill(p().accent)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(egui::vec2(0.0, 32.0)),
                    );
                    open.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Open thread"));
                    self.hot.insert("history-open", open.rect);
                    if open.clicked() {
                        self.open_thread(past.project.clone(), past.id.clone());
                    }
                    if past.archived || past.settled {
                        let label = if past.archived { "Unarchive" } else { "Unsettle" };
                        let restore = ui.add(
                            egui::Button::new((
                                ico(icon::ARROW_COUNTER_CLOCKWISE).size(13.0).color(p().muted),
                                RichText::new(label).font(medium(13.0)).color(p().text),
                            ))
                            .stroke(Stroke::new(1.0, p().line))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(egui::vec2(0.0, 32.0)),
                        );
                        restore.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                        if restore.clicked() {
                            if past.archived {
                                self.core.set_archived(&past.id, false);
                            } else {
                                self.core.set_settled(&past.id, false);
                            }
                        }
                    }
                });
                ui.add_space(20.0);
                let (divider, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().hline(divider.x_range(), divider.center().y, Stroke::new(1.0, p().line));
                if let Some(asked) = asked {
                    ui.add_space(16.0);
                    ui.label(RichText::new("You asked").font(medium(12.5)).color(p().faint));
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(asked).font(writing(14.0)).color(p().text)).wrap().selectable(true));
                    ui.add_space(20.0);
                    let (divider, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().hline(divider.x_range(), divider.center().y, Stroke::new(1.0, p().line));
                }
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Last reply").font(medium(12.5)).color(p().faint));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(past.provider.short_label()).size(12.0).color(p().faint)).truncate());
                    });
                });
                ui.add_space(8.0);
                match reply.filter(|r| !r.trim().is_empty()) {
                    Some(reply) => {
                        ui.scope(|ui| {
                            super::thread::markdown(ui, &mut self.md, &format!("history-{}", past.id), &reply, p().text, false);
                        });
                    }
                    None => {
                        ui.label(RichText::new("No reply was saved for this thread").color(p().muted));
                    }
                }
                ui.add_space(24.0);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_keeps_the_archive_filter_and_open_action_in_reach() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.set_archived(&id, true);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in [360.0, 900.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0));
            app.hot.clear();
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| app.history_page(ui));
            for key in ["history-status", "history-project", "history-agent", "history-first", "history-open"] {
                assert!(screen.contains_rect(app.hot[key]), "{key} {:?}", app.hot[key]);
            }
            assert!(!app.hot["history-first"].intersects(app.hot["history-open"]));
        }
    }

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
            projects: vec![Project { id: "p".into(), name: "leo".into(), path: "/tmp".into(), archived: false, setup: String::new(), cleanup: String::new(), scripts: vec![], checks: Default::default(), muted: false, overrides: Default::default(), parent: None, holds_repos: false, closed_with_main: false, icon: Default::default(), stack: None }],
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
        let past = past_threads(&st, "");
        let shown = |look: Look| past.iter().filter(|p| look.shows(p)).map(|p| p.id.as_str()).collect::<Vec<_>>();
        assert_eq!(shown(Look { provider: Some(Provider::Claude), ..Default::default() }), ["shelved", "old"]);
        assert!(shown(Look { provider: Some(Provider::Codex), ..Default::default() }).is_empty());
        assert!(shown(Look { project: Some("other".into()), ..Default::default() }).is_empty());
        assert_eq!(shown(Look { project: Some("p".into()), shelf: Shelf::Archived, ..Default::default() }), ["shelved"]);
        assert_eq!(past_threads(&st, "shelved")[0].detail, "leo · Claude · Archived");
        assert_eq!(age(100_000, 99_999), "Just now");
        assert_eq!(age(200_000, 100_000), "Yesterday");
        assert_eq!(age(100, 0), "");
    }
}

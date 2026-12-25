use super::*;

const ROW: f32 = 62.0;
const ROW_PORTRAIT_W: f32 = 38.0;
const PILL_H_COMPACT: f32 = 18.0;
const PILL_H: f32 = 22.0;
const CHIP_H: f32 = 26.0;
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
    last_active: i64,
}

fn local_day(secs: i64) -> i64 {
    let (at, mut tm) = (secs as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    // SAFETY: localtime_r only writes the zeroed struct it is given.
    unsafe { libc::localtime_r(&at, &mut tm) };
    (secs + tm.tm_gmtoff).div_euclid(86_400)
}

fn full_timestamp(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    let (at, mut tm) = (secs as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    // SAFETY: localtime_r only writes the zeroed struct it is given.
    unsafe { libc::localtime_r(&at, &mut tm) };
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = MONTHS.get(tm.tm_mon.clamp(0, 11) as usize).copied().unwrap_or("");
    let hour = tm.tm_hour;
    format!(
        "{month} {}, {} at {}:{:02} {}",
        tm.tm_mday,
        tm.tm_year + 1900,
        if hour % 12 == 0 { 12 } else { hour % 12 },
        tm.tm_min,
        if hour < 12 { "am" } else { "pm" }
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

fn group_style(group: agents::AgentGroup) -> (&'static str, Color32) {
    match group {
        agents::AgentGroup::NeedsAttention => (icon::WARNING, p().agent),
        agents::AgentGroup::Working => (icon::CIRCLE_NOTCH, p().agent),
        agents::AgentGroup::Failed => (icon::X_CIRCLE, p().bad),
        agents::AgentGroup::Stopping => (icon::STOP_CIRCLE, p().warn),
        agents::AgentGroup::Finished => (icon::CHECK_CIRCLE, p().good),
        agents::AgentGroup::Cancelled => (icon::STOP, p().warn),
        agents::AgentGroup::Idle => (icon::CIRCLE, p().faint),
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

fn chip_frame(ui: &mut Ui, width: f32) -> (egui::Rect, egui::Response) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, CHIP_H), Sense::hover());
    ui.painter().rect_filled(rect, 7, p().raised);
    ui.painter().rect_stroke(rect, 7, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
    (rect, resp)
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
    ui.painter().rect_filled(tile, corner, if elevated { p().raised } else { p().tint });
    ui.painter().rect_stroke(tile, corner, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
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

fn shelf_tab(ui: &mut Ui, current: &mut Shelf, target: Shelf, glyph: &str, label: &str, count: usize) -> egui::Response {
    let on = *current == target;
    let btn = egui::Button::new((
        ico(glyph).size(13.0).color(if on { p().text } else { p().faint }),
        RichText::new(label).font(medium(12.5)).color(if on { p().text } else { p().muted }),
        RichText::new(count.to_string()).size(11.5).color(if on { p().muted } else { p().faint }),
    ))
    .corner_radius(CornerRadius::same(7))
    .min_size(egui::vec2(0.0, 28.0))
    .frame_when_inactive(on);
    let btn = if on { btn.fill(p().raised).stroke(Stroke::new(1.0, p().line)) } else { btn.stroke(Stroke::NONE) };
    let resp = ui.add(btn);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, format!("{label} {count}")));
    if resp.has_focus() {
        ui.painter().rect_stroke(resp.rect, 7, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    if resp.clicked() {
        *current = target;
    }
    resp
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
            }
            let (group, status_label) = agent_classify(t);
            let model_label = if t.model.is_empty() || t.model == "default" { String::new() } else { model_label(st, &t.model) };
            Past {
                id: t.id.clone(),
                project: t.project.clone(),
                project_name: place.to_string(),
                project_data: st.project(&t.project).cloned(),
                closed,
                title: t.title.clone(),
                detail,
                face: face(t),
                provider: t.provider,
                model_label,
                group,
                status_label,
                archived: t.archived,
                last_active: t.last_active,
            }
        })
        .collect()
}

impl App {
    pub(super) fn history_page(&mut self, ui: &mut Ui) {
        let id = ui.make_persistent_id("history");
        let search_id = ui.make_persistent_id("history-search");
        let (mut query, mut shelf, mut selected) = ui.data(|d| d.get_temp::<(String, Shelf, String)>(id)).unwrap_or_default();
        let mut past = past_threads(&self.core.lock(), &query);
        let total = past.len();
        let archived = past.iter().filter(|p| p.archived).count();
        let settled = total - archived;
        Frame::new().inner_margin(Margin::symmetric(24, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(ico(icon::CLOCK_COUNTER_CLOCKWISE).size(15.0).color(p().muted));
                ui.label(RichText::new("History").font(medium(14.0)).color(p().text));
                if total > 0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let summary = if total == 1 { "1 thread".to_string() } else { format!("{total} threads") };
                        ui.label(RichText::new(summary).size(12.0).color(p().faint));
                    });
                }
            });
        });
        let search_focused = ui.memory(|m| m.has_focus(search_id));
        Frame::new().inner_margin(Margin { left: 24, right: 24, top: 2, bottom: 12 }).show(ui, |ui| {
            let border = if search_focused { Stroke::new(1.5, p().text) } else { Stroke::new(1.0, p().line) };
            let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), Sense::hover());
            let bar_resp = ui.interact(bar, search_id.with("bg"), Sense::click());
            ui.painter().rect_filled(bar, 10, p().tint);
            ui.painter().rect_stroke(bar, 10, border, egui::StrokeKind::Inside);
            let mag_color = if search_focused { p().text } else { p().faint };
            let mag = ui.painter().layout_no_wrap(icon::MAGNIFYING_GLASS.into(), icon_font(14.0), mag_color);
            ui.painter().galley(
                egui::pos2(bar.left() + 19.0 - mag.size().x / 2.0, bar.center().y - mag.mesh_bounds.center().y),
                mag,
                mag_color,
            );
            let mut text_right = bar.right() - 12.0;
            if !query.is_empty() {
                let clear_rect = egui::Rect::from_center_size(egui::pos2(bar.right() - 18.0, bar.center().y), egui::Vec2::splat(24.0));
                let clear = ui.interact(clear_rect, search_id.with("clear"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                clear.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Clear search"));
                if clear.hovered() {
                    ui.painter().circle_filled(clear_rect.center(), 11.0, p().wash);
                }
                let x_color = if clear.hovered() { p().text } else { p().faint };
                let x_galley = ui.painter().layout_no_wrap(icon::X.into(), icon_font(13.0), x_color);
                ui.painter().galley(
                    egui::pos2(clear_rect.center().x - x_galley.size().x / 2.0, clear_rect.center().y - x_galley.mesh_bounds.center().y),
                    x_galley,
                    x_color,
                );
                if clear.on_hover_text("Clear search").clicked() {
                    query.clear();
                }
                text_right = clear_rect.left() - 6.0;
            }
            let edit_rect = egui::Rect::from_min_max(egui::pos2(bar.left() + 34.0, bar.top()), egui::pos2(text_right.max(bar.left() + 34.0), bar.bottom()));
            let mut edit_ui = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect).layout(Layout::left_to_right(Align::Center)));
            edit_ui.add(
                egui::TextEdit::singleline(&mut query)
                    .id(search_id)
                    .frame(Frame::NONE)
                    .hint_text("Search titles, requests and replies")
                    .vertical_align(Align::Center)
                    .desired_width(edit_rect.width()),
            );
            if bar_resp.clicked() {
                ui.memory_mut(|m| m.request_focus(search_id));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                Frame::new().fill(p().tint).corner_radius(10).inner_margin(Margin::same(3)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        shelf_tab(ui, &mut shelf, Shelf::All, icon::STACK, "All", total);
                        shelf_tab(ui, &mut shelf, Shelf::Settled, icon::CHECK_CIRCLE, "Settled", settled);
                        let tab = shelf_tab(ui, &mut shelf, Shelf::Archived, icon::ARCHIVE, "Archived", archived);
                        self.hot.insert("history-archived", tab.rect);
                    });
                });
                if !query.trim().is_empty() {
                    let shown_count = past.iter().filter(|p| shelf == Shelf::All || p.archived == (shelf == Shelf::Archived)).count();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let word = if shown_count == 1 { "match" } else { "matches" };
                        ui.label(RichText::new(format!("{shown_count} {word}")).size(12.0).color(p().faint));
                    });
                }
            });
        });
        past.retain(|p| shelf == Shelf::All || p.archived == (shelf == Shelf::Archived));
        if past.is_empty() {
            let area = ui.available_rect_before_wrap();
            ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, p().line));
            Frame::new().inner_margin(Margin::symmetric(24, 12)).show(ui, |ui| {
                ui.add_space((ui.available_height() * 0.24).max(36.0));
                let searching = !query.trim().is_empty();
                ui.vertical_centered(|ui| {
                    let (medallion, _) = ui.allocate_exact_size(egui::Vec2::splat(56.0), Sense::hover());
                    ui.painter().add(lift().as_shape(medallion, 16));
                    ui.painter().rect_filled(medallion, 16, p().raised);
                    ui.painter().rect_stroke(medallion, 16, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
                    if searching {
                        ui.painter().text(medallion.center(), egui::Align2::CENTER_CENTER, icon::MAGNIFYING_GLASS, icon_font(22.0), p().muted);
                    } else if shelf == Shelf::Archived {
                        ui.painter().text(medallion.center(), egui::Align2::CENTER_CENTER, icon::ARCHIVE, icon_font(22.0), p().muted);
                    } else {
                        let mut icon_ui = ui.new_child(
                            egui::UiBuilder::new().max_rect(medallion).layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
                        );
                        blot(&mut icon_ui, 30.0, p().muted);
                    }
                    ui.add_space(16.0);
                    let (heading, body) = if searching {
                        ("No matching threads", format!("Nothing matched “{}”. Try a different title, request, or reply.", query.trim()))
                    } else if shelf == Shelf::Archived {
                        ("No archived threads", "Threads you archive from the sidebar will be kept here for later.".to_string())
                    } else {
                        ("No history yet", "Finished, stopped, and archived threads will appear here.".to_string())
                    };
                    ui.label(RichText::new(heading).font(medium(18.0)).color(p().text));
                    ui.add_space(6.0);
                    ui.allocate_ui(egui::vec2(ui.available_width().min(360.0), 0.0), |ui| {
                        ui.add(egui::Label::new(RichText::new(body).color(p().muted)).wrap());
                    });
                    if searching {
                        ui.add_space(14.0);
                        let clear = ui.add(
                            egui::Button::new((ico(icon::X).size(13.0).color(p().muted), RichText::new("Clear search").font(medium(13.0)).color(p().text)))
                                .stroke(Stroke::new(1.0, p().line))
                                .corner_radius(CornerRadius::same(8))
                                .min_size(egui::vec2(0.0, 32.0)),
                        );
                        if clear.clicked() {
                            query.clear();
                        }
                    } else if shelf == Shelf::Archived && settled > 0 {
                        ui.add_space(14.0);
                        let all = ui.add(
                            egui::Button::new((ico(icon::STACK).size(13.0).color(p().muted), RichText::new("View all threads").font(medium(13.0)).color(p().text)))
                                .stroke(Stroke::new(1.0, p().line))
                                .corner_radius(CornerRadius::same(8))
                                .min_size(egui::vec2(0.0, 32.0)),
                        );
                        if all.clicked() {
                            shelf = Shelf::All;
                        }
                    }
                });
            });
        } else {
            if !past.iter().any(|p| p.id == selected) {
                selected = past[0].id.clone();
            }
            let area = ui.available_rect_before_wrap();
            let split = area.left() + (area.width() * 0.38).clamp(280.0, 390.0);
            ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, p().line));
            ui.painter().vline(split, area.y_range(), Stroke::new(1.0, p().line));
            let now = crate::core::unix_now();
            let left = area.with_max_x(split).shrink2(egui::vec2(10.0, 8.0));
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
        if !ui.is_rect_visible(rect) {
            return;
        }
        let body = rect.shrink2(egui::vec2(2.0, 2.5));
        let response = ui.interact(body, ui.id().with(("open-past", &past.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let when = age(now, past.last_active);
        let (badge_icon, badge_label, badge_color) = status_badge(past);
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
            let age_galley = ui.painter().layout_no_wrap(when.clone(), egui::FontId::proportional(11.5), p().faint);
            let age_x = line1.right() - age_galley.size().x;
            let age_y = line1.center().y - age_galley.mesh_bounds.center().y;
            ui.painter().galley(egui::pos2(age_x, age_y), age_galley, p().faint);
            title_max_x = (age_x - 8.0).max(line1.left());
        }
        let mut title_ui = ui.new_child(egui::UiBuilder::new().id_salt((&past.id, "title")).max_rect(line1.with_max_x(title_max_x)).layout(Layout::left_to_right(Align::Center)));
        let title_color = if on || !past.archived { p().text } else { p().muted };
        title_ui.add(egui::Label::new(RichText::new(&past.title).font(medium(13.0)).color(title_color)).truncate().selectable(false));
        let pill = layout_status_pill(ui, badge_icon, badge_label, badge_color, true);
        let pill_rect = egui::Rect::from_min_size(
            egui::pos2(line2.right() - pill.width, line2.center().y - pill.height / 2.0),
            egui::vec2(pill.width, pill.height),
        );
        paint_status_pill(ui, pill_rect, pill);
        let left_max_x = (pill_rect.left() - 8.0).max(line2.left());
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
            (asked, thread.and_then(|t| t.final_text.clone()))
        };
        let when = age(now, past.last_active);
        let exact_time = full_timestamp(past.last_active);
        let (badge_icon, badge_label, badge_color) = status_badge(past);
        egui::ScrollArea::vertical().id_salt(("history-reading", &past.id)).auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(36, 28)).show(ui, |ui| {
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
                ui.add_space(16.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                    ui.spacing_mut().interact_size.y = CHIP_H;
                    let proj_text = ui.painter().layout_no_wrap(past.project_name.clone(), medium(12.0), p().text);
                    let (proj_rect, _) = chip_frame(ui, 9.0 + 14.0 + 6.0 + proj_text.size().x + 9.0);
                    let proj_icon_rect = egui::Rect::from_center_size(egui::pos2(proj_rect.left() + 16.0, proj_rect.center().y), egui::Vec2::splat(14.0));
                    if let Some(project) = &past.project_data {
                        let mut icon_ui = ui.new_child(egui::UiBuilder::new().id_salt((&past.id, "head-proj")).max_rect(proj_icon_rect));
                        self.project_icon(&mut icon_ui, project, 14.0);
                    } else {
                        let user = ui.painter().layout_no_wrap(icon::USER_CIRCLE.into(), icon_font(13.5), p().faint);
                        ui.painter().galley(
                            egui::pos2(proj_icon_rect.center().x - user.size().x / 2.0, proj_icon_rect.center().y - user.mesh_bounds.center().y),
                            user,
                            p().faint,
                        );
                    }
                    ui.painter().galley(
                        egui::pos2(proj_rect.left() + 29.0, proj_rect.center().y - proj_text.mesh_bounds.center().y),
                        proj_text,
                        p().text,
                    );
                    let model_str = if past.model_label.is_empty() {
                        past.provider.label().to_string()
                    } else {
                        format!("{} · {}", past.provider.short_label(), past.model_label)
                    };
                    let model_text = ui.painter().layout_no_wrap(model_str, medium(12.0), p().text);
                    let (model_rect, _) = chip_frame(ui, 9.0 + 13.0 + 6.0 + model_text.size().x + 9.0);
                    let logo_rect = egui::Rect::from_center_size(egui::pos2(model_rect.left() + 15.5, model_rect.center().y), egui::Vec2::splat(13.0));
                    provider_logo(past.provider, 13.0).paint_at(ui, logo_rect);
                    ui.painter().galley(
                        egui::pos2(model_rect.left() + 28.0, model_rect.center().y - model_text.mesh_bounds.center().y),
                        model_text,
                        p().text,
                    );
                    if !when.is_empty() {
                        let clock_galley = ui.painter().layout_no_wrap(icon::CLOCK.into(), icon_font(12.5), p().faint);
                        let when_text = ui.painter().layout_no_wrap(when.clone(), egui::FontId::proportional(12.0), p().muted);
                        let clock_w = clock_galley.size().x;
                        let (when_rect, when_resp) = chip_frame(ui, 9.0 + clock_w + 6.0 + when_text.size().x + 9.0);
                        ui.painter().galley(
                            egui::pos2(when_rect.left() + 9.0, when_rect.center().y - clock_galley.mesh_bounds.center().y),
                            clock_galley,
                            p().faint,
                        );
                        ui.painter().galley(
                            egui::pos2(when_rect.left() + 9.0 + clock_w + 6.0, when_rect.center().y - when_text.mesh_bounds.center().y),
                            when_text,
                            p().muted,
                        );
                        if !exact_time.is_empty() {
                            when_resp.on_hover_text(exact_time);
                        }
                    }
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let open = ui.add(
                        egui::Button::new((
                            RichText::new("Open thread").font(medium(13.0)).color(p().page),
                            ico(icon::ARROW_UP_RIGHT).size(13.0).color(p().page),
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
                    if past.archived {
                        let unarchive = ui.add(
                            egui::Button::new((
                                ico(icon::ARROW_COUNTER_CLOCKWISE).size(13.0).color(p().muted),
                                RichText::new("Unarchive").font(medium(13.0)).color(p().text),
                            ))
                            .stroke(Stroke::new(1.0, p().line))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(egui::vec2(0.0, 32.0)),
                        );
                        unarchive.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Unarchive"));
                        if unarchive.clicked() {
                            self.core.set_archived(&past.id, false);
                        }
                    }
                });
                ui.add_space(20.0);
                let (divider, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().hline(divider.x_range(), divider.center().y, Stroke::new(1.0, p().line));
                if let Some(asked) = asked {
                    ui.add_space(20.0);
                    Frame::new()
                        .fill(p().prompt)
                        .stroke(Stroke::new(1.0, p().line))
                        .corner_radius(14)
                        .inner_margin(Margin::symmetric(18, 16))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 10.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let (slot, _) = ui.allocate_exact_size(egui::Vec2::splat(24.0), Sense::hover());
                                ui.painter().circle(slot.center(), 12.0, p().raised, Stroke::new(1.0, p().line));
                                ui.painter().text(slot.center(), egui::Align2::CENTER_CENTER, icon::USER, icon_font(12.5), p().muted);
                                ui.label(RichText::new("You asked").font(medium(12.5)).color(p().muted));
                            });
                            ui.add(egui::Label::new(RichText::new(asked).font(writing(14.0)).color(p().text)).wrap().selectable(true));
                        });
                }
                ui.add_space(16.0);
                Frame::new()
                    .fill(p().raised)
                    .stroke(Stroke::new(1.0, p().line))
                    .shadow(lift())
                    .corner_radius(14)
                    .inner_margin(Margin::symmetric(18, 16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 12.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (slot, _) = ui.allocate_exact_size(egui::Vec2::splat(24.0), Sense::hover());
                            ui.painter().rect_filled(slot, 7, p().tint);
                            ui.painter().rect_stroke(slot, 7, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
                            if sprites::has(&past.face.0) {
                                let art_rect = slot.shrink(4.0);
                                let mut art_ui = ui.new_child(egui::UiBuilder::new().max_rect(art_rect));
                                if past.archived {
                                    art_ui.multiply_opacity(0.65);
                                }
                                sprites::paint(&art_ui, art_rect, &past.face.0, sprites::Pose::Still);
                            } else {
                                provider_logo(past.provider, 13.0).paint_at(ui, slot.shrink(5.5));
                            }
                            ui.label(RichText::new("Last reply").font(medium(12.5)).color(p().muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let attribution = if past.face.1.is_empty() {
                                    past.provider.short_label().to_string()
                                } else {
                                    format!("{} · {}", past.face.1, past.provider.short_label())
                                };
                                ui.label(RichText::new(attribution).size(11.5).color(p().faint));
                                let (logo_rect, _) = ui.allocate_exact_size(egui::Vec2::splat(12.0), Sense::hover());
                                provider_logo(past.provider, 12.0).paint_at(ui, logo_rect);
                            });
                        });
                        match reply.filter(|r| !r.trim().is_empty()) {
                            Some(reply) => {
                                ui.scope(|ui| {
                                    super::thread::markdown(ui, &mut self.md, &format!("history-{}", past.id), &reply, p().text, false);
                                });
                            }
                            None => {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(ico(icon::CHAT_CIRCLE_TEXT).size(14.5).color(p().faint));
                                    ui.label(RichText::new("No reply was saved for this thread").color(p().muted));
                                });
                            }
                        }
                    });
                ui.add_space(24.0);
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
            projects: vec![Project { id: "p".into(), name: "leo".into(), path: "/tmp".into(), archived: false, setup: String::new(), scripts: vec![], muted: false, overrides: Default::default() }],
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

use super::*;

/// Opacity/motion progress (0..=1) for a short entrance animation; respects `reduce_motion` and stops repainting once settled.
pub fn reveal(ctx: &egui::Context, started: Instant, duration_ms: u64) -> f32 {
    if ctx.global_style().animation_time == 0.0 || duration_ms == 0 {
        return 1.0;
    }
    let t = (started.elapsed().as_secs_f32() / (duration_ms as f32 / 1000.0)).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    egui::emath::easing::cubic_out(t)
}

/// How far an overlay has faded in: 140 ms to open, 120 ms to leave, then 0. Call it every frame, open or not.
pub(super) fn presence(ctx: &egui::Context, id: egui::Id, open: bool) -> f32 {
    let duration = if ctx.global_style().animation_time == 0.0 { 0.0 } else if open { 0.14 } else { 0.12 };
    let shown = ctx.animate_bool_with_time(id.with("presence"), open, duration);
    if !open
        && shown > 0.0
        && let Some(field) = ctx.memory(|m| m.focused())
        && ctx.read_response(field).is_some_and(|r| r.layer_id.id == id)
    {
        ctx.memory_mut(|m| m.surrender_focus(field));
    }
    egui::emath::easing::cubic_out(shown)
}

/// A modal that keeps drawing while it leaves, when it no longer blocks what is under it and answers `None`.
pub(super) fn fading_modal(ctx: &egui::Context, id: egui::Id, frame: Frame, shown: f32, open: bool, content: impl FnOnce(&mut Ui)) -> Option<egui::ModalResponse<()>> {
    let area = egui::Modal::default_area(id).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, (1.0 - shown) * 8.0)).fade_in(false);
    let backdrop = Color32::from_black_alpha((100.0 * shown).round() as u8);
    let frame = frame.multiply_with_opacity(shown);
    let content = |ui: &mut Ui| {
        ui.set_opacity(shown);
        content(ui);
    };
    if open {
        return Some(egui::Modal::new(id).area(area).backdrop_color(backdrop).frame(frame).show(ctx, content));
    }
    area.interactable(false).show(ctx, |ui| {
        ui.painter().rect_filled(ctx.content_rect(), 0, backdrop);
        // Takes the id egui's own modal gives its backdrop, so the content keeps its ids, and with them its scroll position.
        ui.skip_ahead_auto_ids(1);
        ui.scope(|ui| frame.show(ui, content));
    });
    None
}

/// Fades out a modal that stopped drawing, by repainting what it drew last. Call it after the modal, every frame.
pub(super) fn linger(ctx: &egui::Context, id: egui::Id) {
    let layer = egui::LayerId::new(egui::Order::Foreground, id);
    let drawn: Vec<_> = ctx.graphics(|g| g.get(layer).map(|list| list.all_entries().cloned().collect()).unwrap_or_default());
    let shown = presence(ctx, id, !drawn.is_empty());
    let key = id.with("last-drawn");
    if !drawn.is_empty() {
        ctx.data_mut(|d| d.insert_temp(key, Arc::new(drawn)));
    } else if shown == 0.0 {
        ctx.data_mut(|d| d.remove::<Arc<Vec<egui::epaint::ClippedShape>>>(key));
    } else if let Some(last) = ctx.data(|d| d.get_temp::<Arc<Vec<egui::epaint::ClippedShape>>>(key)) {
        let mut painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, id.with("ghost")));
        painter.set_opacity(shown);
        for clipped in last.iter() {
            painter.with_clip_rect(clipped.clip_rect).add(clipped.shape.clone());
        }
    }
}

/// The dimmed backdrop of an overlay; true when it was clicked.
pub(super) fn scrim(ctx: &egui::Context, id: &str, shown: f32, open: bool) -> bool {
    let rect = ctx.content_rect();
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .fade_in(false)
        .interactable(open)
        .show(ctx, |ui| {
            let (_, resp) = ui.allocate_exact_size(rect.size(), Sense::click());
            ui.painter().rect_filled(rect, 0, Color32::from_black_alpha((54.0 * shown).round() as u8));
            resp.clicked()
        })
        .inner
}

/// Opacity of a breathing mark: 0.45 to 1 and back, 1.6 s each way. Asks for repaints, so call it only while something is busy.
pub fn breathe(ctx: &egui::Context) -> f32 {
    if ctx.global_style().animation_time == 0.0 {
        return 1.0;
    }
    // A 3.2 s fade reads smooth at 10 fps; 20 fps doubled the full-frame cost of every busy minute.
    ctx.request_repaint_after(std::time::Duration::from_millis(100));
    let ph = (ctx.input(|i| i.time) as f32 % 3.2) / 1.6;
    0.45 + 0.55 * egui::emath::easing::sin_in_out(if ph < 1.0 { ph } else { 2.0 - ph })
}

/// leo's ink-blot mark (from leo-cli's `leo-mark`), drawn in a square of `size`.
/// It breathes in agent blue, the busy colour; any other colour stays still so idle screens never repaint.
pub fn blot(ui: &mut Ui, size: f32, color: Color32) -> egui::Response {
    let color = if color == p().agent { color.gamma_multiply(breathe(ui.ctx())) } else { color };
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(size.max(16.0)), Sense::hover());
    let p = |x: f32, y: f32| rect.center() + egui::vec2(x - 50.0, y - 50.0) * (size / 100.0);
    const C: [[f32; 8]; 12] = [
        [50.0, 17.4, 55.4, 17.3, 61.1, 21.3, 66.6, 24.2],
        [66.6, 24.2, 72.1, 27.1, 80.7, 30.0, 82.9, 35.0],
        [82.9, 35.0, 85.0, 40.0, 80.6, 47.9, 79.5, 54.2],
        [79.5, 54.2, 78.4, 60.6, 79.7, 68.3, 76.4, 72.9],
        [76.4, 72.9, 73.0, 77.4, 65.1, 80.8, 59.3, 81.7],
        [59.3, 81.7, 53.5, 82.6, 47.6, 79.9, 41.7, 78.4],
        [41.7, 78.4, 35.7, 76.9, 27.3, 76.7, 23.9, 72.6],
        [23.9, 72.6, 20.4, 68.6, 21.7, 60.3, 20.9, 54.2],
        [20.9, 54.2, 20.1, 48.1, 17.1, 40.8, 19.3, 36.0],
        [19.3, 36.0, 21.5, 31.1, 28.8, 28.0, 33.9, 25.0],
        [33.9, 25.0, 39.0, 21.9, 44.6, 17.6, 50.0, 17.4],
        [50.0, 17.4, 50.0, 17.4, 50.0, 17.4, 50.0, 17.4],
    ];
    let mut pts = vec![];
    for c in &C[..11] {
        for k in 0..6 {
            let t = k as f32 / 6.0;
            let u = 1.0 - t;
            let x = u * u * u * c[0] + 3.0 * u * u * t * c[2] + 3.0 * u * t * t * c[4] + t * t * t * c[6];
            let y = u * u * u * c[1] + 3.0 * u * u * t * c[3] + 3.0 * u * t * t * c[5] + t * t * t * c[7];
            pts.push(p(x, y));
        }
    }
    let painter = ui.painter();
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    painter.circle_filled(p(80.0, 84.0), 4.0 * size / 100.0, color);
    painter.circle_filled(p(88.0, 74.0), 2.4 * size / 100.0, color);
    resp
}

/// The top bar moves the window like a title bar; double-click zooms, as macOS does.
pub(super) fn window_drag(ui: &Ui, resp: &egui::Response) {
    if resp.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if resp.double_clicked() {
        let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
    }
}

/// One line icon per kind of tool call, from its summary line ("Bash cargo test", "$ ls", "leo.leo_run").
pub(super) fn tool_icon(summary: &str) -> &'static str {
    let mut words = summary.split_whitespace();
    let mut first = words.next().unwrap_or("");
    if first == "Preparing" {
        first = words.next().unwrap_or("").trim_end_matches('…');
    }
    match first {
        "$" | "Bash" | "BashOutput" | "TaskOutput" => icon::TERMINAL,
        "Task" | "Agent" => icon::ROBOT,
        "Skill" => icon::BOOK_OPEN,
        "Monitor" => icon::PULSE,
        "KillShell" | "TaskStop" => icon::STOP_CIRCLE,
        "Read" | "NotebookRead" => icon::FILE_TEXT,
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => icon::PENCIL_SIMPLE,
        "Grep" | "Glob" | "ToolSearch" | "Search" => icon::MAGNIFYING_GLASS,
        "WebFetch" | "WebSearch" => icon::GLOBE,
        f if f.contains("leo_run") || f.starts_with("leo.") => icon::GIT_FORK,
        f if f.starts_with("mcp__") || f.contains('.') => icon::PLUG,
        _ => icon::FILE_TEXT,
    }
}

pub(super) fn tool_label(summary: &str, root: Option<&str>) -> (String, String) {
    let (tool, argument) = summary.split_once(' ').unwrap_or((summary, ""));
    if tool == "Preparing" {
        return (tool_label(argument.trim_end_matches('…'), root).0, "…".into());
    }
    let verb = match tool {
        "$" | "Bash" => "Run",
        "Edit" | "MultiEdit" | "NotebookEdit" => "Edit",
        "NotebookRead" => "Read",
        "Grep" | "Glob" => "Search",
        "Search" | "WebSearch" => "Search web",
        "WebFetch" => "Fetch",
        "ToolSearch" => "Find tools",
        "Task" | "Agent" => "Agent",
        "BashOutput" | "TaskOutput" => "Read output",
        "KillShell" | "TaskStop" => "Stop task",
        t if t.contains("leo_run") => "Leo tools",
        t => t,
    };
    let verb = match verb.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) {
        Some((server, name)) => format!("{server} · {name}"),
        None => verb.to_string(),
    };
    let inside = root.filter(|r| !r.is_empty()).and_then(|r| argument.strip_prefix(r)?.strip_prefix('/'));
    (verb, inside.unwrap_or(argument).to_string())
}

pub(super) fn dot(ui: &mut Ui, color: Color32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, color);
    resp
}

/// A thread's portrait and what to call it: its captain's, else its animal.
pub(super) fn face(t: &Thread) -> (String, String) {
    t.captain.as_ref().map_or_else(|| (t.name.clone(), call_sign(&t.name)), |c| (c.sprite.clone(), c.name.clone()))
}

/// A thread's portrait with its provider in a small badge, or the provider's logo when there is none.
/// The status dot takes the top corner under a badge, else the bottom one.
pub(super) fn agent_mark(ui: &mut Ui, (art, who): &(String, String), provider: Provider, status: Option<Color32>) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(28.0, 20.0), Sense::hover());
    let main = egui::Rect::from_min_size(r.left_top() + egui::vec2(0.0, 1.0), egui::Vec2::splat(18.0));
    let portrait = sprites::has(art);
    let corner = if portrait {
        sprites::paint(ui, main, art, sprites::Pose::Still);
        let badge = main.right_bottom() + egui::vec2(3.0, -4.0);
        ui.painter().circle(badge, 5.5, p().raised, Stroke::new(1.0, p().line));
        provider_logo(provider, 8.0).paint_at(ui, egui::Rect::from_center_size(badge, egui::Vec2::splat(8.0)));
        main.right_top() + egui::vec2(3.0, 3.0)
    } else {
        let logo = main.shrink(2.0);
        provider_logo(provider, 14.0).paint_at(ui, logo);
        logo.right_bottom() - egui::vec2(1.0, 2.0)
    };
    if let Some(status) = status {
        ui.painter().circle_filled(corner, 4.0, p().raised);
        ui.painter().circle_filled(corner, 2.8, status);
    }
    resp.on_hover_text(if portrait { format!("{who} · {}", provider.name()) } else { provider.name().to_string() })
}

pub(super) fn status_color(t: &Thread) -> Color32 {
    match t.status {
        Status::Running | Status::WaitingApproval => p().agent,
        Status::Failed => p().bad,
        Status::Idle if t.is_worker() && t.final_text.is_some() && !t.last_turn_stopped => p().good,
        _ => p().faint,
    }
}

pub(super) fn keycap(ui: &mut Ui, s: &str) {
    let galley = ui.painter().layout_no_wrap(s.to_string(), medium(12.0), p().faint);
    let (rect, _) = ui.allocate_exact_size(galley.size() + egui::vec2(12.0, 4.0), Sense::hover());
    ui.painter().rect_stroke(rect, 5, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
    // Centre the ink, not the line box: symbols from fallback fonts sit high or low in it.
    let pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.mesh_bounds.center().y);
    ui.painter().galley(pos, galley, p().faint);
}

pub(super) fn kbd(ui: &mut Ui, s: &str) {
    kbd_styled(ui, s, p().tint, p().line, p().muted);
}

pub(super) fn kbd_styled(ui: &mut Ui, s: &str, fill: Color32, stroke: Color32, ink: Color32) {
    let galley = ui.painter().layout_no_wrap(s.to_string(), mono(11.0), ink);
    let (rect, _) = ui.allocate_exact_size(galley.size() + egui::vec2(10.0, 4.0), Sense::hover());
    ui.painter().rect_filled(rect, 5, fill);
    ui.painter().rect_stroke(rect, 5, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.mesh_bounds.center().y);
    ui.painter().galley(pos, galley, ink);
}

pub(super) fn menu_item(ui: &mut Ui, glyph: &str, label: &str, shortcut: &str, color: Color32) -> egui::Response {
    let width = ui.available_width().max(188.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 32.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let bg = if resp.is_pointer_button_down_on() {
        p().soft()
    } else if resp.hovered() || resp.has_focus() {
        p().wash
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 8, bg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let inner = rect.shrink2(egui::vec2(9.0, 0.0));
    let icon_galley = ui.painter().layout_no_wrap(glyph.to_string(), icon_font(14.0), color);
    let icon_pos = egui::pos2(inner.left() + 8.0 - icon_galley.size().x / 2.0, inner.center().y - icon_galley.mesh_bounds.center().y);
    ui.painter().galley(icon_pos, icon_galley, color);
    let mut text_right = inner.right();
    if !shortcut.is_empty() {
        let key_galley = ui.painter().layout_no_wrap(shortcut.to_string(), mono(11.0), p().faint);
        let key_x = inner.right() - key_galley.size().x;
        let key_y = inner.center().y - key_galley.mesh_bounds.center().y;
        ui.painter().galley(egui::pos2(key_x, key_y), key_galley, p().faint);
        text_right = key_x - 10.0;
    }
    let text_rect = egui::Rect::from_min_max(egui::pos2(inner.left() + 24.0, inner.top()), egui::pos2(text_right.max(inner.left() + 24.0), inner.bottom()));
    let mut text_ui = ui.new_child(egui::UiBuilder::new().max_rect(text_rect).layout(Layout::left_to_right(Align::Center)));
    text_ui.add(egui::Label::new(RichText::new(label).color(color)).truncate().selectable(false));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn dialog_button(ui: &mut Ui, label: &str, key: &str, danger: bool) -> egui::Response {
    let (fill, ink, k_fill, k_stroke, k_ink) = if danger {
        (p().bad, p().page, p().page.gamma_multiply(0.16), p().page.gamma_multiply(0.28), p().page)
    } else {
        (p().tint, p().text, p().raised, p().line, p().muted)
    };
    let text_galley = ui.painter().layout_no_wrap(label.to_string(), medium(13.0), ink);
    let key_galley = (!key.is_empty()).then(|| ui.painter().layout_no_wrap(key.to_string(), mono(11.0), k_ink));
    let key_w = key_galley.as_ref().map_or(0.0, |g| g.size().x + 10.0);
    let gap = if key_galley.is_some() { 8.0 } else { 0.0 };
    let width = 12.0 + text_galley.size().x + gap + key_w + 12.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 32.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let bg = if resp.is_pointer_button_down_on() {
        fill.gamma_multiply(0.84)
    } else if resp.hovered() {
        if danger { fill.gamma_multiply(0.92) } else { p().wash.lerp_to_gamma(p().tint, 0.5) }
    } else {
        fill
    };
    ui.painter().rect_filled(rect, 8, bg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let text_pos = egui::pos2(rect.left() + 12.0, rect.center().y - text_galley.mesh_bounds.center().y);
    let text_end = text_pos.x + text_galley.size().x;
    ui.painter().galley(text_pos, text_galley, ink);
    if let Some(key_galley) = key_galley {
        let krect = egui::Rect::from_min_size(
            egui::pos2(text_end + gap, rect.center().y - (key_galley.size().y + 4.0) / 2.0),
            egui::vec2(key_w, key_galley.size().y + 4.0),
        );
        ui.painter().rect_filled(krect, 5, k_fill);
        ui.painter().rect_stroke(krect, 5, Stroke::new(1.0, k_stroke), egui::StrokeKind::Inside);
        let kpos = egui::pos2(krect.center().x - key_galley.size().x / 2.0, krect.center().y - key_galley.mesh_bounds.center().y);
        ui.painter().galley(kpos, key_galley, k_ink);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 12400 -> "12.4k", 310000 -> "310k", 1_500_000 -> "1.5M".
pub(super) fn compact(n: u64) -> String {
    let (v, u) = if n < 1000 {
        return n.to_string();
    } else if n < 999_500 {
        (n as f64 / 1e3, "k")
    } else {
        (n as f64 / 1e6, "M")
    };
    if (v * 10.0).round() >= 1000.0 { format!("{v:.0}{u}") } else { format!("{v:.1}{u}") }
}

pub(crate) fn tilde(path: &str, home: &str) -> String {
    path.strip_prefix(home.trim_end_matches('/'))
        .filter(|rest| !home.is_empty() && (rest.is_empty() || rest.starts_with('/')))
        .map_or_else(|| path.to_owned(), |rest| format!("~{rest}"))
}

pub(super) fn compact_age(now: i64, then: i64) -> String {
    if then <= 0 {
        return String::new();
    }
    let seconds = (now - then).max(0);
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

pub(super) fn chip(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), medium(11.5), fg);
    let (rect, response) = ui.allocate_exact_size(galley.size() + egui::vec2(14.0, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 6, bg);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
}

/// Local clock time of a unix timestamp, e.g. "3:10 pm", with a weekday when it is over 18 hours away.
pub(super) fn clock(secs: i64) -> String {
    let (t, mut tm) = (secs as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    unsafe { libc::localtime_r(&t, &mut tm) };
    let h = tm.tm_hour;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let day = if secs - now > 18 * 3600 {
        format!("{} ", ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][tm.tm_wday.rem_euclid(7) as usize])
    } else {
        String::new()
    };
    format!("{day}{}", crate::theme::format_time(h, tm.tm_min, false))
}


pub(super) fn dialog(ctx: &egui::Context, id: egui::Id) -> egui::Modal {
    egui::Modal::new(id).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(24))
}

pub(super) fn line_counts(added: usize, removed: usize) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(&format!("+{added}"), 0.0, egui::TextFormat::simple(medium(12.5), p().good));
    job.append(&format!("−{removed}"), 6.0, egui::TextFormat::simple(medium(12.5), p().bad));
    job
}

pub(super) fn tag(s: &str) -> RichText {
    RichText::new(s).font(medium(12.5)).color(p().muted)
}

pub(super) fn row_fill(ui: &Ui, resp: &egui::Response, selected: bool) -> Color32 {
    let active = selected || resp.is_pointer_button_down_on();
    let hover = resp.hovered() || resp.has_focus();
    if ui.style().animation_time == 0.0 {
        return if active { p().soft() } else if hover { p().wash } else { Color32::TRANSPARENT };
    }
    let wash = ui.ctx().animate_bool_responsive(resp.id.with("hover"), hover);
    let selection = ui.ctx().animate_bool_responsive(resp.id.with("selection"), active);
    p().wash.gamma_multiply(wash).lerp_to_gamma(p().soft(), selection)
}

/// A full-width 32px row; returns the click response.
pub(super) fn row(ui: &mut Ui, label: &str, selected: bool, indent: f32, content: impl FnOnce(&mut Ui)) -> egui::Response {
    row_of(ui, 32.0, label, selected, indent, content)
}

pub(super) fn row_of(ui: &mut Ui, height: f32, label: &str, selected: bool, indent: f32, content: impl FnOnce(&mut Ui)) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, height), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, resp.enabled(), selected, label));
    let bg = row_fill(ui, &resp, selected);
    ui.painter().rect_filled(rect, 8, bg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let inner = rect.shrink2(egui::vec2(8.0, 0.0)).with_min_x(rect.min.x + 8.0 + indent);
    let mut row_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    row_ui.spacing_mut().item_spacing.x = 8.0;
    content(&mut row_ui);
    resp
}

/// An on/off switch: green when on, so it reads as state at a glance.
pub(super) fn switch(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(36.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, resp.enabled(), *on, label));
    let t = if ui.style().animation_time == 0.0 { u8::from(*on) as f32 } else { ui.ctx().animate_bool(resp.id, *on) };
    let hover = if resp.hovered() { 1.12 } else { 1.0 };
    let track = p().faint.gamma_multiply(0.55).lerp_to_gamma(p().good, t).gamma_multiply(hover);
    ui.painter().rect_filled(rect, 11, track);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 8.0, p().knob());
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), 13, Stroke::new(2.0, p().text), egui::StrokeKind::Outside);
    }
    resp.clicked()
}

/// A segmented control as wide as its labels, with a pill that slides to the chosen option; true when the value changed.
pub(super) fn choice<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    segmented(ui, value, options, None)
}

pub(super) fn segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], tooltip: Option<&str>) -> bool {
    segments(ui, value, options, &[], tooltip)
}

pub(super) fn icon_segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], names: &[&str]) -> bool {
    segments(ui, value, options, names, None)
}

fn segments<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], names: &[&str], tooltip: Option<&str>) -> bool {
    if options.is_empty() {
        return false;
    }
    let compact = tooltip.is_some() || !names.is_empty();
    let height = if compact { ui.spacing().interact_size.y } else { 32.0 };
    let padding = if !names.is_empty() { 20.0 } else if compact { 16.0 } else { 24.0 };
    let mut widths: Vec<f32> = options.iter().map(|(_, l)| ui.painter().layout_no_wrap(l.to_string(), medium(13.0), p().muted).size().x + padding).collect();
    let mut total = widths.iter().sum::<f32>() + 6.0;
    let mut columns = options.len();
    let available = if ui.layout().main_wrap() { ui.max_rect().width() } else { ui.available_width() };
    if !compact && total > available {
        let widest = widths.iter().copied().fold(1.0, f32::max);
        let fit = (((available - 6.0) / widest) as usize).clamp(1, options.len());
        columns = options.len().div_ceil(options.len().div_ceil(fit));
        total = available;
        widths.fill((total - 6.0).max(1.0) / columns as f32);
    } else if compact && total > ui.available_width() {
        let mut changed = false;
        egui::ComboBox::from_id_salt(ui.next_auto_id())
            .selected_text(options.iter().find(|(v, _)| v == value).map_or("Choose", |(_, label)| *label))
            .show_ui(ui, |ui| {
                for (v, label) in options {
                    changed |= ui.selectable_value(value, v.clone(), *label).changed();
                }
            });
        return changed;
    }
    let rows = options.len().div_ceil(columns);
    let line = height - 6.0;
    let (track, resp) = ui.allocate_exact_size(egui::vec2(total, rows as f32 * line + 6.0), Sense::hover());
    if let Some(tooltip) = tooltip {
        resp.clone().on_hover_text(tooltip).on_disabled_hover_text(tooltip);
    }
    ui.painter().rect_filled(track, 10, p().tint);
    let mut changed = false;
    let mut at = track.min + egui::vec2(3.0, 3.0);
    let mut segs = vec![];
    let mut hits = vec![];
    for (i, w) in widths.iter().enumerate() {
        if i > 0 && i % columns == 0 {
            at = egui::pos2(track.left() + 3.0, at.y + line);
        }
        segs.push(egui::Rect::from_min_size(at, egui::vec2(*w, line)));
        at.x += w;
        let hit = segs[i].expand2(egui::vec2(0.0, if rows == 1 { 3.0 } else { 0.0 }));
        hits.push(ui.interact(hit, resp.id.with(i), Sense::click()));
        if hits[i].clicked() && *value != options[i].0 {
            *value = options[i].0.clone();
            changed = true;
        }
    }
    if let Some(sel) = options.iter().position(|(v, _)| *v == *value) {
        let (mut px, mut pw) = (segs[sel].left(), widths[sel]);
        let duration = ui.style().animation_time;
        if duration > 0.0 {
            px = ui.ctx().animate_value_with_time(resp.id, px, duration);
            pw = ui.ctx().animate_value_with_time(resp.id.with("w"), pw, duration);
        }
        ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(px, segs[sel].top()), egui::vec2(pw, line)), 8, p().link);
    }
    for (i, (v, label)) in options.iter().enumerate() {
        let name = names.get(i).copied();
        hits[i].widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, hits[i].enabled(), *v == *value, name.unwrap_or(label)));
        if let Some(name) = name {
            hits[i].clone().on_hover_text(name);
        }
        let color = if *v == *value { p().page } else if hits[i].hovered() { p().text } else { p().muted };
        ui.painter().text(segs[i].center(), egui::Align2::CENTER_CENTER, *label, medium(13.0), color);
        if hits[i].has_focus() {
            ui.painter().rect_stroke(segs[i], 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
    }
    changed
}

/// A titled group of settings: one lifted panel, rows split by hairlines.
pub(super) fn section(ui: &mut Ui, title: &str, rows: impl FnOnce(&mut Ui)) {
    ui.add_space(24.0);
    if !title.is_empty() {
        ui.label(RichText::new(title).font(medium(14.0)).color(p().text));
        ui.add_space(8.0);
    }
    settings_card(ui, rows);
}

pub(super) fn settings_card(ui: &mut Ui, rows: impl FnOnce(&mut Ui)) {
    Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(Margin::symmetric(16, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        rows(ui);
    });
}

/// One settings row: label (and an optional quiet line under it) left, controls right.
pub(super) fn text_field(edit: egui::TextEdit<'_>) -> egui::TextEdit<'_> {
    edit.margin(egui::Margin::symmetric(12, 8)).background_color(p().tint)
}

pub(super) fn setting(ui: &mut Ui, first: bool, lead: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    if !first {
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
    }
    let width = ui.available_width();
    let controls_width = (width * 0.46).clamp(248.0, 336.0);
    let controls_layout = Layout::right_to_left(Align::Center).with_main_wrap(true);
    if width < 440.0 {
        ui.add_space(10.0);
        ui.vertical(lead);
        ui.add_space(10.0);
        ui.horizontal_wrapped(right);
        ui.add_space(10.0);
    } else {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let lead_width = width - controls_width - ui.spacing().item_spacing.x;
            centred(ui, lead_width, Layout::top_down(Align::Min), |ui| {
                ui.horizontal(lead);
            });
            let rest = ui.available_width();
            centred(ui, rest, Layout::top_down(Align::Max), |ui| {
                // One control high: given more, the layout would centre a combo box in the space below too.
                let size = egui::vec2(rest, ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(size, controls_layout, right);
            });
        });
        ui.add_space(12.0);
    }
}

/// Lay `f` out in a `width` x 56 slot, centred vertically using last frame's measured height.
fn centred(ui: &mut Ui, width: f32, layout: Layout, f: impl FnOnce(&mut Ui)) {
    let id = ui.id().with(("centred", ui.next_auto_id()));
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    ui.allocate_ui_with_layout(egui::vec2(width, 56.0), layout, |ui| {
        ui.set_width(width);
        ui.add_space(((56.0 - known.unwrap_or(56.0)) / 2.0).max(0.0));
        let h = ui.scope(f).response.rect.height();
        if known.is_none_or(|k| (k - h).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(id, h));
            ui.ctx().request_discard("setting row height");
        }
    });
}

pub(super) fn label_with_note(ui: &mut Ui, label: &str, note: &str) {
    if note.is_empty() {
        // Added straight to the row: a nested column would start at the row's top, above the control's middle.
        ui.add(egui::Label::new(RichText::new(label).color(p().text)).wrap());
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(egui::Label::new(RichText::new(label).color(p().text)).wrap());
        info(ui, note);
    });
}

/// A quiet ⓘ that holds the explanation until it is wanted.
pub(super) fn info(ui: &mut Ui, note: &str) {
    let resp = ui.add(egui::Label::new(ico(icon::INFO).size(14.0).color(p().faint)).sense(Sense::hover()));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, note));
    resp.on_hover_text(note);
}

/// A label, its note and a switch on one row.
pub(super) fn switch_row(ui: &mut Ui, label: &str, note: &str, on: &mut bool) -> egui::Response {
    let row = ui.horizontal(|ui| {
        let width = (ui.available_width() - 48.0).max(0.0);
        ui.allocate_ui_with_layout(egui::vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            label_with_note(ui, label, note);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| switch(ui, label, on))
    });
    row.inner.response
}

/// Something went wrong here, and what the person can do about it.
pub(super) fn error_card(ui: &mut Ui, text: &str, actions: impl FnOnce(&mut Ui)) {
    let frame = Frame::new().fill(p().bad.gamma_multiply(0.12)).stroke(Stroke::new(1.0, p().bad.gamma_multiply(0.45)));
    frame.corner_radius(10).inner_margin(egui::Margin::symmetric(12, 11)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.add(egui::Label::new(RichText::new(text).size(12.5).color(p().text)).wrap());
        ui.horizontal_wrapped(actions);
    });
}

/// Centered page column, max 760 wide with 20px gutters.
pub(super) fn column(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    column_in(ui, 0.0, crate::theme::DEFAULT_CHAT_WIDTH, f);
}

/// The column centered in the whole chat, moving left only as far as `covered` points on its right need.
pub(super) fn column_beside(ui: &mut Ui, covered: f32, f: impl FnOnce(&mut Ui)) {
    column_in(ui, covered, crate::theme::chat_width(), f);
}

fn column_in(ui: &mut Ui, covered: f32, max: f32, f: impl FnOnce(&mut Ui)) {
    let rect = ui.available_rect_before_wrap();
    let clip = ui.clip_rect();
    let left = rect.left().max(clip.left());
    let rect = rect.with_min_x(left).with_max_x(rect.right().min(clip.right()).max(left));
    let (min, max) = span(rect.x_range(), covered, max);
    let rect = rect.with_min_x(min).with_max_x(max);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_width(rect.width());
        ui.set_clip_rect(rect.with_min_y(clip.top()).with_max_y(clip.bottom()).intersect(clip));
        f(ui);
    });
}

pub(super) fn column_span(free: egui::Rangef, covered: f32) -> (f32, f32) {
    span(free, covered, crate::theme::chat_width())
}

fn span(free: egui::Rangef, covered: f32, max: f32) -> (f32, f32) {
    let width = (free.span() - 40.0).clamp(0.0, max);
    let centered = (free.min + free.max + covered - width) / 2.0;
    let left = centered.min(free.max - 20.0 - width).max(free.min);
    (left, left + width)
}

/// A 4px meter: hairline track, muted fill, the bad colour from 90%.
pub(super) fn usage_bar(ui: &Ui, rect: egui::Rect, percent: f64) {
    meter(ui, rect, percent, usage_color(percent, p().muted));
}

pub(super) fn usage_color(percent: f64, normal: Color32) -> Color32 {
    if percent >= 90.0 { p().bad } else if percent >= 70.0 { p().warn } else { normal }
}


pub(super) fn area_menu(ui: &mut Ui, id: egui::Id, area: egui::Rect, contents: impl FnOnce(&mut Ui)) {
    let response = ui.interact(area, id, Sense::hover());
    let open = (ui.rect_contains_pointer(area) && ui.input(|i| i.pointer.secondary_clicked())).then_some(egui::SetOpenCommand::Bool(true));
    egui::Popup::menu(&response).at_pointer_fixed().open_memory(open).show(|ui| {
        menu_rows(ui);
        contents(ui);
    });
}
pub(super) const LOW_PLAN_PERCENT: f64 = 10.0;

pub(super) fn plan_bar(ui: &Ui, rect: egui::Rect, remaining: f64) {
    meter(ui, rect, remaining, if remaining <= LOW_PLAN_PERCENT { p().bad } else { p().muted });
}

fn meter(ui: &Ui, rect: egui::Rect, percent: f64, color: Color32) {
    ui.painter().rect_filled(rect, 2, p().line);
    if percent > 0.0 {
        let fill = rect.with_max_x(rect.left() + rect.width() * (percent.min(100.0) / 100.0) as f32);
        ui.painter().rect_filled(fill, 2, color);
    }
}

/// The plan windows a provider last reported: (short label, percent remaining, reset time).
pub(crate) fn plan_window(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().replace(['_', ' '], "").as_str() {
        "5h" | "fivehour" | "session" | "currentsession" => Some("5h"),
        "7d" | "sevenday" | "week" | "weekly" | "currentweek" => Some("7d"),
        _ => None,
    }
}

pub(crate) fn plan_label(window: &str) -> &str {
    match window { "5h" => "Session", "7d" => "Weekly", other => other }
}

pub(crate) fn plan_limits(st: &State, provider: Provider) -> Vec<(String, Option<f64>, Option<i64>)> {
    let now = crate::core::unix_now();
    let remaining = |used, reset: Option<i64>| if reset.is_some_and(|at| at <= now) { 100.0 } else { remaining_percent(used) };
    let reported: Vec<(String, f64, Option<i64>)> = match provider {
        Provider::Claude => st.claude_limits.clone(),
        Provider::Agy => st.agy_limits.clone(),
        Provider::Codex => {
            let windows = if st.codex_windows.is_empty() { st.codex_limits.iter().collect::<Vec<_>>() } else { st.codex_windows.iter().collect() };
            windows.into_iter().map(|l| (match l.window_mins { Some(300) => "5h".into(), Some(10080) => "7d".into(), Some(n) => format!("{n}m"), None => "plan".into() }, l.used_percent, l.resets_at)).collect()
        }
    };
    let mut rows: Vec<_> = ["5h", "7d"].into_iter().map(|window| {
        let found = reported.iter().find(|(name, _, _)| plan_window(name) == Some(window));
        (window.to_string(), found.map(|(_, used, reset)| remaining(*used, *reset)), found.and_then(|(_, _, reset)| *reset))
    }).collect();
    rows.extend(reported.into_iter().filter(|(name, _, _)| plan_window(name).is_none()).map(|(name, used, reset)| (name.replace('_', " "), Some(remaining(used, reset)), reset)));
    rows
}

pub(super) fn search_bar(ui: &mut Ui, search_id: egui::Id, query: &mut String, hint: &'static str) {
    let search_focused = ui.memory(|m| m.has_focus(search_id));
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
        ui.painter().circle_filled(clear_rect.center(), 11.0, row_fill(ui, &clear, false));
        if clear.has_focus() {
            ui.painter().circle_stroke(clear_rect.center(), 11.0, Stroke::new(2.0, p().text));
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
        egui::TextEdit::singleline(query)
            .id(search_id)
            .frame(Frame::NONE)
            .hint_text(hint)
            .vertical_align(Align::Center)
            .desired_width(edit_rect.width()),
    );
    if bar_resp.clicked() {
        ui.memory_mut(|m| m.request_focus(search_id));
    }
}

pub(super) fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(p().on_accent))
        .fill(p().accent)
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(0.0, 28.0))
}

pub(super) fn secondary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(p().text))
        .fill(p().tint)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(0.0, 28.0))
}

pub(super) fn icon_pill_button(ui: &mut Ui, glyph: &str, label: &str, accessible: &str) -> egui::Response {
    let icon_atom = egui::Atom::from(ico(glyph).color(p().muted));
    let text_atom = egui::Atom::from(RichText::new(label).color(p().text));
    let layout = egui::Button::new((icon_atom, text_atom))
        .fill(p().tint)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(0.0, 30.0))
        .atom_ui(ui);
    layout.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, layout.response.enabled(), accessible));
    if layout.response.has_focus() {
        ui.painter().rect_stroke(layout.response.rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    layout.response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn toggle_button(ui: &mut Ui, glyph: &str, text: &str, badge: impl Into<egui::WidgetText>, on: bool) -> egui::Response {
    toggle(ui, ico(glyph).color(p().muted).into(), text, badge.into(), on).response
}

pub(super) fn helpers_button(ui: &mut Ui, text: &str, badge: String, on: bool) -> egui::Response {
    let id = egui::Id::new("helpers-chick");
    let button = toggle(ui, egui::Atom::custom(id, egui::Vec2::splat(18.0)), text, badge.into(), on);
    if let Some(rect) = button.rect(id) {
        super::sprites::paint(ui, rect, "chick", super::sprites::Pose::Still);
    }
    button.response
}

fn toggle(ui: &mut Ui, icon: egui::Atom<'static>, text: &str, badge: egui::WidgetText, on: bool) -> egui::AtomLayoutResponse {
    let b = if badge.is_empty() { egui::Button::new(icon) } else { egui::Button::new((icon, badge)) };
    let b = b
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(28.0, 28.0))
        .frame_when_inactive(on);
    // A fill override would also hide hover and press, so only the on state sets one.
    let mut button = if on { b.fill(p().soft()) } else { b }.atom_ui(ui);
    button.response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, button.response.enabled(), on, text));
    if button.response.has_focus() {
        ui.painter().rect_stroke(button.response.rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    button.response = button.response.on_hover_text(text);
    button
}

pub(super) fn icon_button(ui: &mut Ui, glyph: &str, label: &str, primary: bool, enabled: bool) -> egui::Response {
    let button = egui::Button::new(ico(glyph).color(if primary { p().on_accent } else { p().muted }));
    let button = if primary { button.fill(p().accent) } else { button };
    let response = ui.add_enabled(enabled, button.corner_radius(CornerRadius::same(8)).min_size(egui::vec2(28.0, 28.0)));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_column_centers_in_the_whole_chat_until_the_card_is_in_the_way() {
        let free = |right: f32| egui::Rangef::new(0.0, right);
        assert_eq!(column_span(free(1000.0), 0.0), (120.0, 880.0));
        assert_eq!(column_span(free(1400.0), 300.0), (470.0, 1230.0));
        assert_eq!(column_span(free(900.0), 300.0), (120.0, 880.0));
        assert_eq!(column_span(free(500.0), 300.0), (20.0, 480.0));
        assert_eq!(super::span(free(1000.0), 0.0, 640.0), (180.0, 820.0));
        assert_eq!(super::span(free(1000.0), 0.0, 4000.0), (20.0, 980.0));
    }

    #[test]
    fn choices_are_as_wide_as_their_labels_and_wrap_when_narrow() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in [160.0, 340.0, 540.0, 760.0] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 500.0))),
                ..Default::default()
            };
            let mut control = egui::Rect::NOTHING;
            let _ = ctx.run_ui(input, |ui| {
                control = ui
                    .scope(|ui| {
                        choice(ui, &mut 1, &[(0, "Automatic"), (1, "Medium"), (2, "High"), (3, "Extra high"), (4, "Maximum")]);
                    })
                    .response
                    .rect;
            });
            assert!(control.is_positive() && control.width() >= width.min(300.0) - 1.0, "{width} {control:?}");
            if width >= 760.0 {
                assert!(control.width() < width - 100.0, "should not stretch: {control:?}");
            }
            assert!(control.right() <= width + 1.0, "{width} {control:?}");
            if width <= 200.0 {
                assert!(control.height() > 32.0, "expected wrapping at {width}: {control:?}");
            }
        }
    }

    #[test]
    fn reduced_motion_disables_pulses_and_switches_back() {
        let ctx = egui::Context::default();
        crate::theme::follow_system(&ctx, "system", true);
        assert_eq!(ctx.global_style().animation_time, 0.0);
        assert_eq!(breathe(&ctx), 1.0);
        crate::theme::follow_system(&ctx, "system", false);
        assert!(ctx.global_style().animation_time > 0.0);
        let p0 = reveal(&ctx, Instant::now(), 150);
        assert!((0.0..=1.0).contains(&p0));
        crate::theme::follow_system(&ctx, "system", true);
        assert_eq!(reveal(&ctx, Instant::now(), 150), 1.0);
    }

    #[test]
    fn compact_switches_precision_at_the_rounded_boundary() {
        assert_eq!(compact(99_949), "99.9k");
        assert_eq!(compact(99_950), "100k");
        assert_eq!(compact(99_950_000), "100M");
        assert_eq!(compact(100_500), "100k");
    }

    #[test]
    fn tilde_requires_a_home_directory_boundary() {
        assert_eq!(tilde("/Users/bob", "/Users/bob"), "~");
        assert_eq!(tilde("/Users/bob/src", "/Users/bob/"), "~/src");
        assert_eq!(tilde("/Users/bob2/src", "/Users/bob"), "/Users/bob2/src");
        assert_eq!(tilde("/Users/bob/src", ""), "/Users/bob/src");
    }

    #[test]
    fn compact_age_formats_elapsed_units() {
        let now = 1_000_000;
        assert_eq!(compact_age(now, 0), "");
        assert_eq!(compact_age(now, now), "now");
        assert_eq!(compact_age(now, now + 50), "now");
        assert_eq!(compact_age(now, now - 40 * 60), "40m");
        assert_eq!(compact_age(now, now - 3 * 3600), "3h");
        assert_eq!(compact_age(now, now - 2 * 86_400), "2d");
    }

    #[test]
    fn plan_limits_show_remaining_allowance_for_both_providers() {
        let now = crate::core::unix_now();
        let future = Some(now + 3600);
        let past = Some(now - 1);
        let mut st = State {
            claude_limits: vec![("five_hour".into(), 75.0, future), ("seven_day".into(), 99.0, past)],
            codex_limits: Some(Limits { used_percent: 92.0, window_mins: Some(300), resets_at: future }),
            ..State::default()
        };
        assert_eq!(plan_limits(&st, Provider::Claude), [("5h".into(), Some(25.0), future), ("7d".into(), Some(100.0), past)]);
        assert_eq!(plan_limits(&st, Provider::Codex), [("5h".into(), Some(8.0), future), ("7d".into(), None, None)]);
        st.agy_limits = vec![("Weekly".into(), 60.0, future), ("Session".into(), 20.0, future)];
        assert_eq!(plan_limits(&st, Provider::Agy), [("5h".into(), Some(80.0), future), ("7d".into(), Some(40.0), future)]);
        st.claude_limits.reverse();
        assert_eq!(plan_limits(&st, Provider::Claude), [("5h".into(), Some(25.0), future), ("7d".into(), Some(100.0), past)]);
        st.codex_limits.as_mut().unwrap().used_percent = 102.0;
        assert_eq!(plan_limits(&st, Provider::Codex), [("5h".into(), Some(0.0), future), ("7d".into(), None, None)]);
    }
}

#[cfg(test)]
mod label_tests {
    use super::*;

    #[test]
    fn a_closed_dialog_fades_instead_of_vanishing() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("dialog");
        let ghost = egui::LayerId::new(egui::Order::Foreground, id.with("ghost"));
        let mut time = 0.0;
        let mut frame = |open: bool| {
            time += 1.0 / 60.0;
            let input = egui::RawInput { time: Some(time), ..Default::default() };
            let mut painted = 0;
            ctx.run_ui(input, |ui| {
                if open {
                    egui::Modal::new(id).show(ui.ctx(), |ui| ui.label("Hello"));
                }
                linger(ui.ctx(), id);
                painted = ui.ctx().graphics(|g| g.get(ghost).map_or(0, |list| list.all_entries().len()));
            })
            .textures_delta
            .clear();
            painted
        };
        assert_eq!(frame(true), 0);
        frame(true);
        assert!(frame(false) > 0);
        for _ in 0..30 {
            frame(false);
        }
        assert_eq!(frame(false), 0);
    }

    #[test]
    fn tool_rows_name_the_action_and_shorten_paths_inside_the_folder() {
        let label = |summary: &str| tool_label(summary, Some("/p"));
        assert_eq!(label("Read /p/src/a.rs"), ("Read".into(), "src/a.rs".into()));
        assert_eq!(label("Read /other/a.rs").1, "/other/a.rs");
        assert_eq!(label("$ cargo test"), ("Run".into(), "cargo test".into()));
        assert_eq!(label("mcp__docs__search tokio"), ("docs · search".into(), "tokio".into()));
        assert_eq!(label("mcp__leo__leo_run").0, "Leo tools");
        assert_eq!(label("Preparing Bash…"), ("Run".into(), "…".into()));
        assert_eq!(tool_icon("Preparing Bash…"), tool_icon("Bash ls"));
    }

    #[test]
    fn an_overlay_fades_out_and_is_instant_with_reduced_motion() {
        let fade = |motion: f32| {
            let ctx = egui::Context::default();
            ctx.all_styles_mut(|style| style.animation_time = motion);
            let mut time = 0.0;
            [true, true, true, true, true, true, false, false, false, false, false, false].map(|open| {
                time += 0.04;
                let mut shown = 0.0;
                let input = egui::RawInput { time: Some(time), predicted_dt: 0.04, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| shown = presence(ui.ctx(), egui::Id::new("overlay"), open));
                out.textures_delta.clear();
                shown
            })
        };
        let moving = fade(0.1);
        assert_eq!((moving[5], moving[11]), (1.0, 0.0), "{moving:?}");
        assert!(moving[6..].iter().any(|&shown| shown > 0.0 && shown < 1.0), "{moving:?}");
        assert!(fade(0.0).iter().all(|&shown| shown == 0.0 || shown == 1.0));
    }

    #[test]
    fn a_setting_centres_its_label_and_its_control() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for height in [22.0, 28.0, 32.0] {
            let (mut label, mut control) = (egui::Rect::NOTHING, egui::Rect::NOTHING);
            for _ in 0..3 {
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    ui.set_width(700.0);
                    ui.push_id(height as i32, |ui| {
                        setting(ui, true, |ui| label = ui.label("Label").rect, |ui| {
                            control = ui.allocate_exact_size(egui::vec2(60.0, height), Sense::hover()).0;
                        });
                    });
                });
                out.textures_delta.clear();
            }
            assert!((label.center().y - control.center().y).abs() <= 0.5, "{height}: {label:?} {control:?}");
        }
    }
}

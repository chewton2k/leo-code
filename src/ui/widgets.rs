use super::*;

const SKELETON_DELAY: f64 = 0.20;
const SKELETON_PERIOD: f64 = 1.2;

pub(super) fn motion_t(ctx: &egui::Context, id: egui::Id, target: bool, duration: f32) -> f32 {
    if ctx.global_style().animation_time == 0.0 || duration <= 0.0 {
        return f32::from(u8::from(target));
    }
    let raw = ctx.animate_bool_with_time(id, target, duration);
    egui::emath::easing::cubic_out(raw)
}

pub(super) fn motion_linear(ctx: &egui::Context, id: egui::Id, target: bool, duration: f32) -> f32 {
    if ctx.global_style().animation_time == 0.0 || duration <= 0.0 {
        return f32::from(u8::from(target));
    }
    ctx.animate_bool_with_time(id, target, duration)
}

pub(super) fn motion_to(ctx: &egui::Context, id: egui::Id, target: f32, speed: f32) -> f32 {
    let from = ctx.data(|d| d.get_temp::<f32>(id)).unwrap_or(target);
    let step = 1.0 - (-speed * ctx.input(|i| i.stable_dt).min(0.05)).exp();
    let still = ctx.global_style().animation_time == 0.0 || (target - from).abs() < 0.5;
    let now = if still { target } else { egui::lerp(from..=target, step) };
    if !still {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(id, now));
    now
}

/// Opacity/motion progress (0..=1) for a short entrance animation; respects `reduce_motion` and stops repainting once settled.
pub fn reveal(ctx: &egui::Context, started: Instant, duration: f32) -> f32 {
    if ctx.global_style().animation_time == 0.0 || duration <= 0.0 {
        return 1.0;
    }
    let t = (started.elapsed().as_secs_f32() / duration).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    egui::emath::easing::cubic_out(t)
}

/// How far an overlay has faded in: `BASE` to open, `FAST` to leave, then 0. Call it every frame, open or not.
pub(super) fn presence(ctx: &egui::Context, id: egui::Id, open: bool) -> f32 {
    let duration = if ctx.global_style().animation_time == 0.0 { 0.0 } else if open { BASE } else { FAST };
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

pub fn repaint_in(ctx: &egui::Context, after: Duration) {
    const EGUI_TAKES_OFF: Duration = Duration::from_nanos(16_666_667);
    ctx.request_repaint_after(after + EGUI_TAKES_OFF);
}

pub fn wake(ctx: &egui::Context) {
    let away = ctx.input_for(egui::ViewportId::ROOT, |i| i.viewport().focused == Some(false));
    repaint_in(ctx, Duration::from_millis(if away { 100 } else { 33 }));
}

/// Opacity of a breathing mark: 0.45 to 1 and back, 1.6 s each way. Asks for repaints, so call it only while something is busy.
pub fn breathe(ctx: &egui::Context) -> f32 {
    if ctx.global_style().animation_time == 0.0 {
        return 1.0;
    }
    // A 3.2 s fade reads smooth at 10 fps; 20 fps doubled the full-frame cost of every busy minute.
    repaint_in(ctx, Duration::from_millis(100));
    let ph = (ctx.input(|i| i.time) as f32 % 3.2) / 1.6;
    0.45 + 0.55 * egui::emath::easing::sin_in_out(if ph < 1.0 { ph } else { 2.0 - ph })
}

/// leo's ink-blot mark (from leo-cli's `leo-mark`), drawn in a square of `size`.
/// It breathes in the busy colours; any other colour stays still so idle screens never repaint.
pub fn blot(ui: &mut Ui, size: f32, color: Color32) -> egui::Response {
    let color = if color == p().agent || color == p().running || color == p().orange { color.gamma_multiply(breathe(ui.ctx())) } else { color };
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
        "View" | "Create" | "generate_image" => icon::IMAGE,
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
        "generate_image" => "Create picture",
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

pub(super) fn face(t: &Thread) -> (String, String) {
    State::persona(t).map_or_else(|| (t.name.clone(), call_sign(&t.name)), |c| (c.sprite.clone(), c.name.clone()))
}

/// A thread's portrait with its provider in a small badge, or the provider's logo when there is none.
/// The status dot takes the top corner under a badge, else the bottom one.
pub(super) fn agent_mark(ui: &mut Ui, face: &(String, String), provider: Provider, status: Option<Color32>) -> egui::Response {
    agent_mark_sized(ui, face, provider, status, 18.0)
}

pub(super) fn agent_mark_sized(ui: &mut Ui, (art, who): &(String, String), provider: Provider, status: Option<Color32>, size: f32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(size + 10.0, size + 2.0), Sense::hover());
    let main = egui::Rect::from_min_size(r.left_top() + egui::vec2(0.0, 1.0), egui::Vec2::splat(size));
    let portrait = sprites::has(art);
    let corner = if portrait {
        sprites::paint(ui, main, art, sprites::Pose::Still);
        let badge = main.right_bottom() + egui::vec2(3.0, -4.0);
        let logo = if size > 20.0 { 10.0 } else { 8.0 };
        ui.painter().circle(badge, logo / 2.0 + 1.5, p().raised, Stroke::new(1.0, p().line));
        provider_logo(provider, logo).paint_at(ui, egui::Rect::from_center_size(badge, egui::Vec2::splat(logo)));
        main.right_top() + egui::vec2(3.0, 3.0)
    } else {
        let logo = main.shrink(2.0);
        provider_logo(provider, size - 4.0).paint_at(ui, logo);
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
        Status::Running => p().running,
        Status::WaitingApproval => p().warn,
        Status::Failed => p().bad,
        Status::Idle if t.is_worker() && t.final_text.is_some() && !t.last_turn_stopped => p().good,
        _ => p().faint,
    }
}

pub(super) fn pull_mark(state: &str, draft: bool) -> (&'static str, Color32) {
    match state {
        "MERGED" => (icon::GIT_MERGE, p().merged),
        "CLOSED" => (crate::theme::PULL_CLOSED, p().bad),
        _ if draft => (crate::theme::PULL_DRAFT, p().faint),
        _ => (icon::GIT_PULL_REQUEST, p().good),
    }
}

pub(super) fn keycap(ui: &mut Ui, s: &str) {
    let keys = key_parts(ui, s, medium(12.0), p().faint);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(keys_width(&keys) + 12.0, 20.0), Sense::hover());
    ui.painter().rect_stroke(rect, 5, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
    paint_keys(ui, rect, keys, p().faint);
}

const KEY_GAP: f32 = 2.0;

// Centre each symbol's ink, not its line box: symbols from fallback fonts sit high or low in it.
fn key_parts(ui: &Ui, s: &str, font: egui::FontId, ink: Color32) -> Vec<(Arc<egui::Galley>, egui::Rect)> {
    let split = s.find(|c| !"⌘⌥⌃⇧↵⏎⌫⎋⇥".contains(c)).unwrap_or(s.len());
    let lay = |text: &str| ui.painter().layout_no_wrap(text.to_string(), font.clone(), ink);
    let mut parts: Vec<_> = s[..split].chars().map(|c| lay(&c.to_string())).map(|galley| (galley.mesh_bounds, galley)).map(|(ink, galley)| (galley, ink)).collect();
    if split < s.len() {
        let galley = lay(&s[split..]);
        let capital = lay("H").mesh_bounds;
        let ink = egui::Rect::from_x_y_ranges(galley.mesh_bounds.x_range(), capital.y_range());
        parts.push((galley, ink));
    }
    parts
}

fn keys_width(parts: &[(Arc<egui::Galley>, egui::Rect)]) -> f32 {
    parts.iter().map(|(_, ink)| ink.width()).sum::<f32>() + KEY_GAP * parts.len().saturating_sub(1) as f32
}

fn paint_keys(ui: &Ui, rect: egui::Rect, parts: Vec<(Arc<egui::Galley>, egui::Rect)>, color: Color32) {
    let mut x = rect.center().x - keys_width(&parts) / 2.0;
    for (galley, ink) in parts {
        ui.painter().galley(egui::pos2(x - ink.left(), rect.center().y - ink.center().y), galley, color);
        x += ink.width() + KEY_GAP;
    }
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
    let width = ui.available_width().max(168.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, MENU_ROW), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
    let bg = if !ui.is_enabled() {
        Color32::TRANSPARENT
    } else if resp.is_pointer_button_down_on() {
        p().soft()
    } else if resp.hovered() || resp.has_focus() {
        p().wash
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 6, bg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 6, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let inner = rect.shrink2(egui::vec2(8.0, 0.0));
    let icon_ink = if color == p().text { p().muted } else { color };
    let icon_galley = ui.painter().layout_no_wrap(glyph.to_string(), icon_font(15.0), icon_ink);
    let icon_pos = egui::pos2(inner.left() + 7.5 - icon_galley.size().x / 2.0, inner.center().y - icon_galley.mesh_bounds.center().y);
    ui.painter().galley(icon_pos, icon_galley, icon_ink);
    let mut text_right = inner.right();
    if !shortcut.is_empty() {
        let key_galley = ui.painter().layout_no_wrap(shortcut.to_string(), egui::FontId::proportional(12.0), p().faint);
        let key_x = inner.right() - key_galley.size().x;
        let key_y = inner.center().y - key_galley.mesh_bounds.center().y;
        ui.painter().galley(egui::pos2(key_x, key_y), key_galley, p().faint);
        text_right = key_x - 10.0;
    }
    let text_rect = egui::Rect::from_min_max(egui::pos2(inner.left() + 24.0, inner.top()), egui::pos2(text_right.max(inner.left() + 24.0), inner.bottom()));
    let mut text_ui = ui.new_child(egui::UiBuilder::new().max_rect(text_rect).layout(Layout::left_to_right(Align::Center)));
    text_ui.add(egui::Label::new(RichText::new(label).size(13.0).color(color)).truncate().selectable(false));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn menu_heading(ui: &mut Ui, text: &str) {
    Frame::new().inner_margin(Margin { left: 8, right: 8, top: 5, bottom: 4 }).show(ui, |ui| ui.label(RichText::new(text).font(medium(11.5)).color(p().faint)));
}

pub(super) fn menu_check(ui: &mut Ui, label: &str, on: bool) -> egui::Response {
    menu_choice(ui, None, label, "", on)
}

pub(super) fn submenu_button<'a>(glyph: &'a str, label: &'a str) -> egui::containers::menu::SubMenuButton<'a> {
    egui::containers::menu::SubMenuButton::from_button(egui::Button::new((ico(glyph).size(15.0).color(p().muted), label)).gap(9.0).right_text(ico(icon::CARET_RIGHT).size(12.0).color(p().faint)))
}

pub(super) fn menu_choice(ui: &mut Ui, lead: Option<egui::Atom<'_>>, label: &str, note: &str, on: bool) -> egui::Response {
    let full = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(13.0), p().text).size().x;
    let mut atoms = egui::Atoms::new(egui::AtomExt::atom_shrink(RichText::new(label).size(13.0), true));
    let taken = if lead.is_some() { 64.0 } else { 44.0 };
    if let Some(lead) = lead {
        atoms.push_left(lead);
    }
    let trail = if on { ico(icon::CHECK).size(13.0).color(p().text) } else { RichText::new(note).size(12.0).color(p().faint) };
    let response = ui.add(egui::Button::new(atoms).gap(9.0).right_text(trail).truncate());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), on, label));
    if full > response.rect.width() - taken { response.on_hover_text(label) } else { response }
}

pub(super) fn menu_pick<T: PartialEq>(ui: &mut Ui, value: &mut T, option: T, label: &str) -> bool {
    let on = *value == option;
    let changed = menu_check(ui, label, on).clicked() && !on;
    if changed {
        *value = option;
    }
    changed
}

pub(super) fn menu_list(ui: &mut Ui) {
    egui::containers::menu::menu_style(ui.style_mut());
    menu_rows(ui);
    ui.set_width(196.0);
}

pub(super) fn menu_row(ui: &mut Ui, label: &str, on: bool, content: impl FnOnce(&mut Ui)) -> egui::Response {
    let row = row_of(ui, MENU_ROW, label, false, 0.0, |ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if on {
                ui.label(ico(icon::CHECK).size(13.0).color(p().text));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), content);
        });
    });
    row.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, row.enabled(), on, label));
    row
}

pub(super) fn menu_search(ui: &mut Ui, query: &mut String, hint: &str) -> egui::Response {
    let field = ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), MENU_ROW), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 9.0;
        ui.add_space(8.0);
        ui.label(ico(icon::MAGNIFYING_GLASS).size(15.0).color(p().faint));
        ui.add(egui::TextEdit::singleline(query).frame(Frame::NONE).font(egui::FontId::proportional(13.0)).hint_text(hint).desired_width(f32::INFINITY))
    });
    ui.separator();
    field.inner
}

pub(super) fn drop_button<'a>(ui: &mut Ui, name: &str, parts: impl egui::IntoAtoms<'a>) -> egui::Response {
    let mut atoms = egui::Atoms::new(parts);
    atoms.push_right(ico(icon::CARET_DOWN).size(11.0).color(p().faint));
    outlined(ui, name, atoms)
}

pub(super) fn outlined<'a>(ui: &mut Ui, name: &str, parts: impl egui::IntoAtoms<'a>) -> egui::Response {
    let parts = parts.into_atoms();
    let grows = parts.iter().any(|part| part.grow);
    let said = parts.text().map(|text| text.chars().filter(|c| !matches!(c, '\u{e000}'..='\u{f8ff}')).collect::<String>().trim().to_string()).filter(|said| !said.is_empty() && said != name);
    let width = if grows { ui.spacing().interact_size.x } else { 30.0 };
    let response = ui.scope(|ui| {
        let style = ui.style_mut();
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        let widgets = &mut style.visuals.widgets;
        widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
            state.bg_stroke = Stroke::new(1.0, p().edge());
        }
        ui.add(egui::Button::new(parts).gap(7.0).truncate().corner_radius(8).min_size(egui::vec2(width, 30.0)))
    });
    let response = response.inner;
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, response.enabled(), name);
        info.current_text_value = said.clone();
        info
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn drop_list<'a, R>(ui: &mut Ui, name: &str, parts: impl egui::IntoAtoms<'a>, rows: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<Option<R>> {
    let side = if ui.layout().prefer_right_to_left() { egui::RectAlign::BOTTOM_END } else { egui::RectAlign::BOTTOM_START };
    let response = drop_button(ui, name, parts);
    let shown = egui::Popup::menu(&response).align(side).show(|ui| {
        menu_list(ui);
        menu_scroll(ui, rows)
    });
    egui::InnerResponse::new(shown.map(|shown| shown.inner), response)
}

pub(super) fn menu_scroll<R>(ui: &mut Ui, rows: impl FnOnce(&mut Ui) -> R) -> R {
    let most = 8.0 * MENU_ROW;
    slim_bar(ui);
    egui::ScrollArea::vertical().max_height(most).min_scrolled_height(most).auto_shrink([false, true]).show(ui, rows).inner
}

pub(super) fn slim_bar(ui: &mut Ui) {
    let scroll = &mut ui.spacing_mut().scroll;
    scroll.floating_allocated_width = 8.0;
    scroll.bar_width = 5.0;
}

pub(super) fn menu_switch(ui: &mut Ui, label: &str, on: &mut bool) -> egui::InnerResponse<(bool, egui::Rect)> {
    let size = egui::vec2(ui.available_width(), MENU_ROW);
    let row = ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.add_space(8.0);
        let toggled = switch(ui, label, on);
        let at = ui.min_rect();
        let text = ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(label).size(13.0).color(p().text)).truncate().selectable(false))
        });
        egui::InnerResponse::new((toggled, at), text.inner)
    });
    row.inner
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
    let (bg, scale) = press_fx(ui, &resp, fill);
    let painted = egui::Rect::from_center_size(rect.center(), rect.size() * scale);
    ui.painter().rect_filled(painted, 8, bg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let text_pos = egui::pos2(painted.left() + 12.0 * scale, painted.center().y - text_galley.mesh_bounds.center().y);
    let text_end = text_pos.x + text_galley.size().x;
    ui.painter().galley(text_pos, text_galley, ink);
    if let Some(key_galley) = key_galley {
        let krect = egui::Rect::from_min_size(
            egui::pos2(text_end + gap, painted.center().y - (key_galley.size().y + 4.0) / 2.0),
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
    } else if n < 999_500_000 {
        (n as f64 / 1e6, "M")
    } else {
        (n as f64 / 1e9, "B")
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

/// The bar over a view opened inside the side panel: back, what it is, and its page on GitHub. Returns the back button.
pub(super) fn sub_header(ui: &mut Ui, kind: &str, url: Option<&str>) -> egui::Response {
    ui.horizontal(|ui| {
        let back = icon_button(ui, icon::CARET_LEFT, "Back", false, true).on_hover_text("Back");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(url) = url.filter(|url| url.starts_with("https://"))
                && icon_button(ui, icon::ARROW_UP_RIGHT, "Open on GitHub", false, true).on_hover_text("Open on GitHub").clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(kind).size(12.5).color(p().muted)).truncate());
            });
        });
        back
    })
    .inner
}

fn code_box_frame() -> Frame {
    Frame::new().fill(p().code_bg).stroke(Stroke::new(1.0, p().line)).corner_radius(10).inner_margin(Margin::symmetric(0, 10))
}

/// Monospace lines, each with its own ink and an optional full-width wash. Returns the first washed line.
pub(super) fn code_box(ui: &mut Ui, id: egui::Id, lines: &[(&str, Color32, Option<Color32>)]) -> Option<egui::Rect> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for (n, (text, ink, _)) in lines.iter().enumerate() {
        let end = if n + 1 < lines.len() { "\n" } else { "" };
        job.append(&format!("{text}{end}"), 0.0, egui::TextFormat::simple(code_mono(11.5), *ink));
    }
    let mut first = None;
    code_box_frame().show(ui, |ui| {
        let width = ui.available_width();
        ui.set_min_width(width);
        egui::ScrollArea::horizontal().id_salt(id).auto_shrink([false, true]).show(ui, |ui| {
            let galley = ui.painter().layout_job(job);
            // A scrollbar floats over the bottom edge when the lines run past the side.
            let bar = if galley.size().x + 24.0 > width { 8.0 } else { 0.0 };
            let (rect, _) = ui.allocate_exact_size(egui::vec2((galley.size().x + 24.0).max(width), galley.size().y + bar), Sense::hover());
            for (row, (_, _, wash)) in galley.rows.iter().zip(lines) {
                if let Some(wash) = wash {
                    let at = row.rect().translate(rect.min.to_vec2());
                    let band = egui::Rect::from_x_y_ranges(rect.x_range(), at.y_range());
                    ui.painter().rect_filled(band, 0, *wash);
                    first.get_or_insert(band);
                }
            }
            let text = egui::Rect::from_min_size(rect.min + egui::vec2(12.0, 0.0), galley.size());
            ui.put(text, egui::Label::new(galley).selectable(true));
        });
    });
    first
}

pub(super) fn code_box_loading(ui: &mut Ui, skeleton: Skeleton) {
    code_box_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        Frame::new().inner_margin(Margin::symmetric(12, 0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let width = ui.available_width();
            for fraction in [0.88, 0.54, 0.69, 0.77, 0.48, 0.62] {
                skeleton.label(ui, width * fraction, code_mono(11.5));
            }
        });
    });
}

/// A person's initial on their own color.
pub(super) fn initial(ui: &Ui, rect: egui::Rect, name: &str) {
    let ink = crate::theme::author_color(name);
    ui.painter().circle_filled(rect.center(), rect.width() / 2.0, ink.gamma_multiply(0.22));
    let initial: String = name.chars().next().map_or("?".into(), |c| c.to_uppercase().collect());
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, initial, medium(rect.width() * 0.55), ink);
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
    job.append(&format!("+{added}"), 0.0, egui::TextFormat::simple(medium(12.5), p().added()));
    job.append(&format!("−{removed}"), 6.0, egui::TextFormat::simple(medium(12.5), p().removed()));
    job
}

fn short_path(path: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(path) {
        return path.to_string();
    }
    let whole = path.trim_end_matches('/');
    let shorter = whole.match_indices('/').map(|(at, _)| format!("…{}", &path[at..])).find(|short| fits(short));
    shorter.unwrap_or_else(|| whole.rsplit('/').next().unwrap_or(path).to_string())
}

pub(super) fn path_label(ui: &mut Ui, path: &str, font: egui::FontId, ink: Color32) -> egui::Response {
    let room = ui.available_width();
    let fits = |text: &str| ui.painter().layout_no_wrap(text.to_string(), font.clone(), ink).size().x <= room;
    let (shown, whole) = (short_path(path, fits), fits(path));
    let label = ui.add(egui::Label::new(RichText::new(shown).font(font).color(ink)).truncate().show_tooltip_when_elided(false));
    if whole { label } else { label.on_hover_text(path) }
}

pub(super) fn tag(s: &str) -> RichText {
    RichText::new(s).font(medium(12.5)).color(p().muted)
}

pub(super) fn row_fill(ui: &Ui, resp: &egui::Response, selected: bool) -> Color32 {
    let active = selected || resp.is_pointer_button_down_on();
    let hover = resp.hovered() || resp.has_focus();
    let wash = motion_linear(ui.ctx(), resp.id.with("hover"), hover, FAST);
    let selection = motion_linear(ui.ctx(), resp.id.with("selection"), active, FAST);
    p().wash.gamma_multiply(wash).lerp_to_gamma(p().soft(), selection)
}

pub(super) fn row_end_slot(
    ui: &mut Ui,
    id: egui::Id,
    hovered: bool,
    width: f32,
    height: f32,
    when: impl FnOnce(&mut Ui),
    actions: impl FnOnce(&mut Ui),
) {
    let t = motion_linear(ui.ctx(), id.with("end-slot"), hovered, FAST);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
    if t < 0.99 {
        let mut when_ui = ui.new_child(egui::UiBuilder::new().id_salt(id.with("when")).max_rect(rect).layout(Layout::right_to_left(Align::Center)));
        when_ui.multiply_opacity(1.0 - t);
        when(&mut when_ui);
    }
    if t > 0.01 {
        let mut act_ui = ui.new_child(egui::UiBuilder::new().id_salt(id.with("act")).max_rect(rect).layout(Layout::right_to_left(Align::Center)));
        act_ui.multiply_opacity(t);
        if !hovered {
            act_ui.disable();
        }
        actions(&mut act_ui);
    }
}

pub(super) fn close_button(ui: &mut Ui, label: &str, destructive: bool, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, resp.enabled(), label));
    let hov = motion_linear(ui.ctx(), resp.id.with("hov"), resp.hovered() || resp.has_focus(), FAST);
    let prs = motion_t(ui.ctx(), resp.id.with("prs"), resp.is_pointer_button_down_on(), FAST);
    let scale = 1.0 - 0.04 * prs;
    let painted = egui::Rect::from_center_size(rect.center(), rect.size() * scale);
    let (bg, ink) = if destructive {
        (p().danger_wash().gamma_multiply(hov), p().faint.lerp_to_gamma(p().bad, hov))
    } else {
        (p().wash.gamma_multiply(hov), p().faint.lerp_to_gamma(p().text, hov))
    };
    if hov > 0.0 {
        ui.painter().rect_filled(painted, 7, bg);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 7, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let glyph_size = (size * 0.5).clamp(11.0, 14.0);
    let galley = ui.painter().layout_no_wrap(icon::X.into(), icon_font(glyph_size), ink);
    let pos = egui::pos2(painted.center().x - galley.size().x / 2.0, painted.center().y - galley.mesh_bounds.center().y);
    ui.painter().galley(pos, galley, ink);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label)
}

pub(super) fn disclosure_openness(ctx: &egui::Context, id: egui::Id, open: bool) -> f32 {
    motion_t(ctx, id.with("disclosure"), open, SLOW)
}

pub(super) fn disclosure_caret(ui: &mut Ui, rect: egui::Rect, openness: f32, color: Color32, size: f32) {
    let glyph = ui.painter().layout_no_wrap(icon::CARET_RIGHT.to_string(), icon_font(size), color);
    let turned = egui::epaint::TextShape::new(rect.center() - glyph.size() / 2.0, glyph, color)
        .with_angle_and_anchor(openness * std::f32::consts::FRAC_PI_2, egui::Align2::CENTER_CENTER);
    ui.painter().add(turned);
}

pub(super) fn disclosure_body(ui: &mut Ui, id: egui::Id, open: bool, content: impl FnOnce(&mut Ui)) {
    let openness = disclosure_openness(ui.ctx(), id, open);
    if openness <= 0.0 {
        return;
    }
    let h_key = id.with("disclosure-h");
    let known: f32 = ui.ctx().data(|d| d.get_temp(h_key)).unwrap_or(0.0);
    let mut body = ui.new_child(egui::UiBuilder::new().id_salt(id.with("disclosure-body")));
    if openness < 1.0 {
        let mut clip = body.clip_rect();
        clip.max.y = clip.max.y.min(body.cursor().min.y + known * openness);
        body.set_clip_rect(clip);
        body.multiply_opacity((openness * 1.15).min(1.0));
    }
    content(&mut body);
    let full = body.min_rect();
    ui.ctx().data_mut(|d| d.insert_temp(h_key, full.height()));
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(full.min, egui::vec2(full.width(), full.height() * openness)));
}

#[derive(Clone)]
struct LeavingEntry<T: Clone + Send + Sync + 'static> {
    index: usize,
    value: T,
    height: f32,
    started: f64,
}

pub(super) fn mark_leaving<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, scope: egui::Id, index: usize, value: T, height: f32) {
    if ctx.global_style().animation_time == 0.0 || height <= 0.0 {
        return;
    }
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        let entries = d.get_temp_mut_or_default::<Vec<LeavingEntry<T>>>(scope.with("leaving"));
        entries.push(LeavingEntry { index, value, height, started: now });
    });
    ctx.request_repaint();
}

pub(super) fn draw_leaving_after<T: Clone + Send + Sync + 'static>(
    ui: &mut Ui,
    scope: egui::Id,
    from_index: usize,
    draw: impl FnMut(&mut Ui, &T),
) {
    draw_leaving_matching(ui, scope, |idx| idx >= from_index, draw);
}

pub(super) fn draw_leaving<T: Clone + Send + Sync + 'static>(
    ui: &mut Ui,
    scope: egui::Id,
    slot: usize,
    draw: impl FnMut(&mut Ui, &T),
) {
    draw_leaving_matching(ui, scope, |idx| idx == slot, draw);
}

fn draw_leaving_matching<T: Clone + Send + Sync + 'static>(
    ui: &mut Ui,
    scope: egui::Id,
    mut predicate: impl FnMut(usize) -> bool,
    mut draw: impl FnMut(&mut Ui, &T),
) {
    let key = scope.with("leaving");
    let entries: Option<Vec<LeavingEntry<T>>> = ui.ctx().data(|d| d.get_temp(key));
    let Some(entries) = entries else { return };
    if entries.is_empty() {
        return;
    }
    let now = ui.input(|i| i.time);
    let reduce = ui.style().animation_time == 0.0;
    let mut keep = Vec::new();
    let mut need_repaint = false;
    for entry in entries {
        let elapsed = (now - entry.started).max(0.0) as f32;
        if reduce || elapsed >= SLOW {
            continue;
        }
        keep.push(entry.clone());
        need_repaint = true;
        if !predicate(entry.index) {
            continue;
        }
        let h_t = egui::emath::easing::cubic_out((elapsed / SLOW).clamp(0.0, 1.0));
        let o_t = (elapsed / BASE).clamp(0.0, 1.0);
        let cur_h = (entry.height * (1.0 - h_t)).max(0.0);
        let start = ui.cursor().min;
        let width = ui.available_width();
        let clip = ui.clip_rect().intersect(egui::Rect::from_min_size(start, egui::vec2(width, cur_h)));
        let mut ghost = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(start, egui::vec2(width, entry.height))));
        ghost.set_clip_rect(clip);
        ghost.multiply_opacity(1.0 - o_t);
        ghost.disable();
        draw(&mut ghost, &entry.value);
        ui.advance_cursor_after_rect(egui::Rect::from_min_size(start, egui::vec2(width, cur_h)));
    }
    ui.ctx().data_mut(|d| {
        if keep.is_empty() {
            d.remove::<Vec<LeavingEntry<T>>>(key);
        } else {
            d.insert_temp(key, keep);
        }
    });
    if need_repaint {
        ui.ctx().request_repaint();
    }
}

/// A full-width 32px row; returns the click response.
pub(super) fn row(ui: &mut Ui, label: &str, selected: bool, indent: f32, content: impl FnOnce(&mut Ui)) -> egui::Response {
    row_of(ui, ROW_HEIGHT, label, selected, indent, content)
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
    row_content(ui, rect, indent, content);
    resp
}

fn row_content(ui: &mut Ui, rect: egui::Rect, indent: f32, content: impl FnOnce(&mut Ui)) {
    let inner = rect.shrink2(egui::vec2(8.0, 0.0)).with_min_x(rect.min.x + 8.0 + indent);
    let mut row_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    row_ui.spacing_mut().item_spacing.x = 8.0;
    content(&mut row_ui);
}

pub(super) fn viewed_box(ui: &mut Ui, viewed: bool, name: &str, tip: &str) -> egui::Response {
    let mut on = viewed;
    let mark = ui.checkbox(&mut on, "");
    mark.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, format!("Viewed {name}")));
    mark.on_hover_text(tip)
}

pub(super) fn viewed_count(seen: usize, files: usize) -> RichText {
    let text = if seen == files { "All viewed".into() } else { format!("{seen} of {files} viewed") };
    RichText::new(text).size(12.0).color(p().faint)
}

/// An on/off switch: green when on, so it reads as state at a glance.
pub(super) fn switch(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(36.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, resp.enabled(), *on, label));
    let t = motion_t(ui.ctx(), resp.id, *on, BASE);
    let hover = motion_linear(ui.ctx(), resp.id.with("hov"), resp.hovered(), FAST);
    let base_track = p().faint.gamma_multiply(0.55).lerp_to_gamma(p().good, t);
    let track = p().brighten(base_track, hover * 0.6);
    ui.painter().rect_filled(rect, 11, track);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 8.0, p().knob());
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), 13, Stroke::new(2.0, p().text), egui::StrokeKind::Outside);
    }
    resp.clicked()
}

pub(super) fn choice<T: PartialEq + Clone>(ui: &mut Ui, name: &str, value: &mut T, options: &[(T, &str)]) -> bool {
    choice_of(ui, name, value, options, |_| None)
}

pub(super) fn choice_of<T: PartialEq + Clone>(ui: &mut Ui, name: &str, value: &mut T, options: &[(T, &str)], lead: impl Fn(&T) -> Option<egui::Atom<'static>>) -> bool {
    let chosen = options.iter().find(|(v, _)| v == value).map_or("Choose", |(_, label)| *label);
    let widest = options.iter().map(|(_, label)| ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(13.0), p().text).size().x).fold(0.0, f32::max);
    let led = options.iter().any(|(v, _)| lead(v).is_some());
    let width = (widest + if led { 62.0 } else { 40.0 }).clamp(112.0, 240.0).min(ui.available_width().max(64.0));
    let mut parts = egui::Atoms::default();
    if let Some(lead) = lead(value) {
        parts.push_right(lead);
    }
    parts.push_right(egui::AtomExt::atom_shrink(RichText::new(chosen).size(13.0).color(p().text), true));
    parts.push_right(egui::Atom::grow());
    let mut changed = false;
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.x = width;
        drop_list(ui, name, parts, |ui| {
            for (v, label) in options {
                let on = v == value;
                if menu_choice(ui, lead(v), label, "", on).clicked() && !on {
                    *value = v.clone();
                    changed = true;
                }
            }
        });
    });
    changed
}

pub(super) fn segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], tooltip: Option<&str>) -> bool {
    segments(ui, value, options, &[], tooltip, None)
}

pub(super) fn icon_segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], names: &[&str]) -> bool {
    segments(ui, value, options, names, None, None)
}

pub(super) fn tabs<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    segments(ui, value, options, &[], None, None)
}

pub(super) fn segmented_without<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], tooltip: &str, off: Option<(T, &str)>) -> bool {
    segments(ui, value, options, &[], Some(tooltip), off)
}

fn segments<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], names: &[&str], tooltip: Option<&str>, off: Option<(T, &str)>) -> bool {
    if options.is_empty() {
        return false;
    }
    let why_off = |v: &T| off.as_ref().filter(|(o, _)| o == v).map(|(_, why)| *why);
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
        let chosen = options.iter().find(|(v, _)| v == value).map_or("Choose", |(_, label)| *label);
        drop_list(ui, chosen, RichText::new(chosen).color(p().text), |ui| {
            for (v, label) in options {
                let why = why_off(v);
                let pick = ui.add_enabled_ui(why.is_none(), |ui| menu_pick(ui, value, v.clone(), label));
                changed |= pick.inner;
                pick.response.on_disabled_hover_text(why.unwrap_or_default());
            }
        });
        return changed;
    }
    let rows = options.len().div_ceil(columns);
    let line = height - 6.0;
    let (track, resp) = ui.allocate_exact_size(egui::vec2(total, rows as f32 * line + 6.0), Sense::hover());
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
        hits.push(ui.interact(hit, resp.id.with(i), if why_off(&options[i].0).is_some() { Sense::hover() } else { Sense::click() }));
        if hits[i].clicked() && *value != options[i].0 {
            *value = options[i].0.clone();
            changed = true;
        }
    }
    let refused = options.iter().zip(&hits).find_map(|((v, _), hit)| why_off(v).filter(|_| hit.contains_pointer()));
    if let Some(tooltip) = refused.or(tooltip) {
        resp.clone().on_hover_text(tooltip).on_disabled_hover_text(tooltip);
    }
    if let Some(sel) = options.iter().position(|(v, _)| *v == *value) {
        let pill = glide(ui, resp.id.with("seg-pill"), sel, segs[sel]);
        ui.painter().rect_filled(pill, 8, p().selected());
    }
    for (i, (v, label)) in options.iter().enumerate() {
        let name = names.get(i).copied();
        let active = *v == *value;
        let refused = why_off(v).is_some();
        hits[i].widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, hits[i].enabled() && !refused, active, name.unwrap_or(label)));
        if let Some(name) = name {
            hits[i].clone().on_hover_text(name);
        }
        let on_t = motion_linear(ui.ctx(), hits[i].id.with("on"), active, BASE);
        let hov_t = motion_linear(ui.ctx(), hits[i].id.with("hov"), hits[i].hovered() && !refused, FAST);
        let color = if refused { p().faint } else { p().muted.lerp_to_gamma(p().text, (hov_t * 0.55).max(on_t)) };
        ui.painter().text(segs[i].center(), egui::Align2::CENTER_CENTER, *label, medium(13.0), color);
        if hits[i].has_focus() {
            ui.painter().rect_stroke(segs[i], 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
    }
    changed
}

/// Where a segmented control's highlight is now, on its way to the chosen option at `to`.
pub(super) fn glide(ui: &Ui, id: egui::Id, sel: usize, to: egui::Rect) -> egui::Rect {
    if ui.style().animation_time == 0.0 {
        return to;
    }
    let now = ui.input(|i| i.time);
    let rest = (sel, to, to, now - f64::from(BASE));
    let eased = |since: f64| egui::emath::easing::cubic_out(((now - since) as f32 / BASE).clamp(0.0, 1.0));
    let between = |from: egui::Rect, to: egui::Rect, t: f32| egui::Rect::from_min_max(from.min.lerp(to.min, t), from.max.lerp(to.max, t));
    let (_, from, to, since) = ui.ctx().data_mut(|d| {
        let entry: &mut (usize, egui::Rect, egui::Rect, f64) = d.get_temp_mut_or_insert_with(id, || rest);
        if entry.0 != sel {
            *entry = (sel, between(entry.1, entry.2, eased(entry.3)), to, now);
        } else if (entry.2.min - to.min).length() > 1.0 || (entry.2.max - to.max).length() > 1.0 {
            *entry = rest;
        }
        *entry
    });
    if now - since < f64::from(BASE) {
        ui.ctx().request_repaint();
    }
    between(from, to, eased(since))
}

pub(super) fn settings_label(ui: &mut Ui, title: &str) {
    found(ui, title, |ui| ui.label(RichText::new(title).font(medium(12.0)).color(p().muted)));
}

pub(super) fn section(ui: &mut Ui, title: &str, rows: impl FnOnce(&mut Ui)) {
    ui.add_space(24.0);
    if !title.is_empty() {
        settings_label(ui, title);
        ui.add_space(8.0);
    }
    settings_rows(ui, rows);
}

pub(super) fn settings_rows(ui: &mut Ui, rows: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        rows(ui);
    });
}

/// One settings row: label (and an optional quiet line under it) left, controls right.
pub(super) fn text_field(edit: egui::TextEdit<'_>) -> Outlined<'_> {
    Outlined(edit.margin(egui::Margin::symmetric(12, 8)))
}

pub(super) struct Outlined<'t>(pub(super) egui::TextEdit<'t>);

impl egui::Widget for Outlined<'_> {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        let style = ui.style().clone();
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [&mut widgets.noninteractive, &mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
            state.bg_stroke = Stroke::new(1.0, p().edge());
        }
        let response = ui.add(self.0.background_color(Color32::TRANSPARENT));
        ui.set_style(style);
        response
    }
}

pub(super) fn tall_field(ui: &mut Ui, edit: impl FnOnce(&mut Ui) -> egui::Response) -> egui::Response {
    let around = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, edit).inner);
    let field = around.inner;
    if around.response.clicked() {
        field.request_focus();
    }
    let edge = if field.has_focus() { p().text } else { p().edge() };
    ui.painter().rect_stroke(around.response.rect, 8, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    field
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
        ui.add_space(8.0);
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
        ui.add_space(8.0);
    }
}

fn centred(ui: &mut Ui, width: f32, layout: Layout, f: impl FnOnce(&mut Ui)) {
    let height = 32.0;
    let id = ui.id().with(("centred", ui.next_auto_id()));
    let known: Option<f32> = ui.data(|d| d.get_temp(id));
    ui.allocate_ui_with_layout(egui::vec2(width, height), layout, |ui| {
        ui.set_width(width);
        ui.add_space(((height - known.unwrap_or(height)) / 2.0).max(0.0));
        let h = ui.scope(f).response.rect.height();
        if known.is_none_or(|k| (k - h).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(id, h));
            ui.ctx().request_discard("setting row height");
        }
    });
}

#[derive(Clone)]
struct Goal {
    label: &'static str,
    asked: Instant,
    since: Option<Instant>,
}

fn goal_id() -> egui::Id {
    egui::Id::new("settings-goal")
}

fn goal(ctx: &egui::Context) -> Option<Goal> {
    ctx.data(|d| d.get_temp::<Goal>(goal_id())).filter(|goal| goal.asked.elapsed() < Duration::from_secs(2))
}

pub(super) fn leaves<T>(modal: &egui::ModalResponse<T>) -> bool {
    modal.should_close() && !(modal.any_popup_open && modal.backdrop_response.clicked())
}

pub(super) fn aim_at(ctx: &egui::Context, label: &'static str) {
    ctx.data_mut(|d| d.insert_temp(goal_id(), Goal { label, asked: Instant::now(), since: None }));
}

pub(super) fn aimed_at(ctx: &egui::Context, labels: &[&str]) -> bool {
    goal(ctx).is_some_and(|goal| labels.contains(&goal.label))
}

pub(super) fn setting_name(ui: &mut Ui, label: &str) -> egui::Response {
    found(ui, label, |ui| ui.add(egui::Label::new(RichText::new(label).color(p().text)).wrap()))
}

pub(super) fn found(ui: &mut Ui, label: &str, draw: impl FnOnce(&mut Ui) -> egui::Response) -> egui::Response {
    let drawn = draw(ui);
    let Some(goal) = goal(ui.ctx()).filter(|goal| goal.label == label) else { return drawn };
    let since = goal.since.unwrap_or_else(Instant::now);
    if since.elapsed().as_secs_f32() >= 0.25 {
        ui.data_mut(|d| d.remove::<Goal>(goal_id()));
        return drawn;
    }
    ui.scroll_to_rect_animation(drawn.rect, Some(Align::Center), egui::style::ScrollAnimation::none());
    ui.data_mut(|d| d.insert_temp(goal_id(), Goal { since: Some(since), ..goal }));
    ui.ctx().request_repaint();
    drawn
}

pub(super) fn label_with_note(ui: &mut Ui, label: &str, note: &str) {
    if note.is_empty() {
        // Added straight to the row: a nested column would start at the row's top, above the control's middle.
        setting_name(ui, label);
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        setting_name(ui, label);
        info(ui, note);
    });
}

pub(super) fn info(ui: &mut Ui, note: &str) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::click());
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("More: {note}")));
    let ink = if open || resp.hovered() || resp.has_focus() { p().text } else { p().faint };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon::INFO, icon_font(14.0), ink);
    let words = |ui: &mut Ui| {
        ui.set_max_width(280.0);
        ui.add(egui::Label::new(RichText::new(note).size(13.0).color(p().text)).wrap());
    };
    egui::Popup::from_toggle_button_response(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClick).frame(egui::Frame::popup(ui.style()).inner_margin(12)).show(words);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !open {
        resp.on_hover_ui(words);
    }
}

/// A label, its note and a switch on one row.
pub(super) fn switch_row(ui: &mut Ui, label: &str, note: &str, on: &mut bool) -> egui::Response {
    let row = ui.horizontal(|ui| {
        let width = (ui.available_width() - 48.0).max(0.0);
        ui.allocate_ui_with_layout(egui::vec2(width, ui.spacing().interact_size.y), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(width);
            label_with_note(ui, label, note);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| switch(ui, label, on))
    });
    row.inner.response
}

fn skeleton_phase(ctx: &egui::Context, id: egui::Id) -> Option<Option<f32>> {
    if ctx.global_style().animation_time == 0.0 {
        return Some(None);
    }
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let key = id.with("skeleton-wait");
    let first_seen = ctx.data_mut(|d| {
        let entry = d.get_temp_mut_or_insert_with(key, || (pass, now));
        if pass > entry.0.saturating_add(4) || now < entry.1 {
            *entry = (pass, now);
        } else {
            entry.0 = pass;
        }
        entry.1
    });
    let elapsed = (now - first_seen).max(0.0);
    if elapsed < SKELETON_DELAY {
        ctx.request_repaint_after(Duration::from_secs_f64((SKELETON_DELAY - elapsed).max(0.016)));
        return None;
    }
    ctx.request_repaint_after(Duration::from_millis(33));
    Some(Some(((elapsed - SKELETON_DELAY) % SKELETON_PERIOD / SKELETON_PERIOD) as f32))
}

fn paint_skeleton_rect(painter: &egui::Painter, rect: egui::Rect, radius: f32, phase: Option<f32>) {
    let base = p().tint;
    let radius = radius.min(rect.height() * 0.5).min(rect.width() * 0.5);
    painter.rect_filled(rect, radius, base);
    let Some(phase) = phase else { return };
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let hi = p().shimmer();
    let span = rect.width() * 2.0;
    let offset = (1.0 - phase) * span - rect.width();
    let band_center = rect.left() + offset;
    let half_band = rect.width() * 0.35;
    let left = (band_center - half_band).max(rect.left());
    let right = (band_center + half_band).min(rect.right());
    if right <= left {
        return;
    }
    let steps = 16usize;
    let step_w = (right - left) / steps as f32;
    for i in 0..steps {
        let x0 = left + i as f32 * step_w;
        let x1 = x0 + step_w + 0.5;
        let mid = (x0 + x1) * 0.5;
        let d = ((mid - band_center) / half_band).abs();
        let strength = (1.0 - d).max(0.0);
        let strength = strength * strength * (3.0 - 2.0 * strength);
        if strength <= 0.01 {
            continue;
        }
        let color = base.lerp_to_gamma(hi, strength);
        let inset = if radius > 0.0 {
            let from_edge = (mid - rect.left()).min(rect.right() - mid);
            if from_edge < radius {
                let dx = radius - from_edge;
                (radius - (radius * radius - dx * dx).max(0.0).sqrt()).max(0.0)
            } else {
                0.0
            }
        } else {
            0.0
        };
        let slice = egui::Rect::from_min_max(
            egui::pos2(x0, rect.top() + inset),
            egui::pos2(x1.min(rect.right()), rect.bottom() - inset),
        );
        if slice.height() > 0.0 {
            painter.rect_filled(slice, 0.0, color);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Skeleton(Option<Option<f32>>);

impl Skeleton {
    pub(super) fn new(ui: &Ui, id: egui::Id) -> Self {
        Self(skeleton_phase(ui.ctx(), id))
    }

    pub(super) fn visible(self) -> bool {
        self.0.is_some()
    }

    pub(super) fn paint(self, ui: &Ui, rect: egui::Rect, radius: f32) {
        if let Some(phase) = self.0
            && rect.is_positive()
            && ui.is_rect_visible(rect)
        {
            paint_skeleton_rect(ui.painter(), rect, radius, phase);
        }
    }

    pub(super) fn block(self, ui: &mut Ui, width: f32, height: f32, radius: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width.min(ui.available_width()).max(0.0), height), Sense::hover());
        self.paint(ui, rect, radius);
    }

    pub(super) fn label(self, ui: &mut Ui, width: f32, font: egui::FontId) {
        let height = ui.fonts_mut(|f| f.row_height(&font));
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width.min(ui.available_width()).max(0.0), height), Sense::hover());
        self.paint(ui, rect.shrink2(egui::vec2(0.0, height * 0.22)), 4.0);
    }

    pub(super) fn row(self, ui: &mut Ui, height: f32, indent: f32, content: impl FnOnce(&mut Ui)) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
        row_content(ui, rect, indent, content);
    }
}

pub(super) const ROW_HEIGHT: f32 = 32.0;

pub(super) fn skeleton_bar(ui: &mut Ui, id: egui::Id, width: f32, height: f32) {
    Skeleton::new(ui, id).block(ui, width, height, (height * 0.5).min(6.0));
}

pub(super) fn empty_state(
    ui: &mut Ui,
    glyph: &str,
    title: &str,
    why: &str,
    action: Option<(&str, &str)>,
) -> bool {
    let mut clicked = false;
    state_card(ui, glyph, p().muted, title, why, |ui| {
        if let Some((act_glyph, act_label)) = action {
            clicked = icon_pill_button(ui, act_glyph, act_label, act_label).clicked();
        }
    });
    clicked
}

pub(super) fn error_state(ui: &mut Ui, title: &str, why: &str, retry: Option<&str>) -> bool {
    let mut clicked = false;
    error_state_with(ui, title, why, |ui| {
        if let Some(label) = retry {
            clicked = icon_pill_button(ui, icon::ARROWS_CLOCKWISE, label, label).clicked();
        }
    });
    clicked
}

pub(super) fn error_state_with(ui: &mut Ui, title: &str, why: &str, actions: impl FnOnce(&mut Ui)) {
    state_card(ui, icon::WARNING, p().bad, title, why, actions);
}

fn state_card(ui: &mut Ui, glyph: &str, icon_color: Color32, title: &str, why: &str, actions: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    Frame::new()
        .inner_margin(Margin::same(22))
        .show(ui, |ui| {
            ui.set_width((width - 46.0).max(0.0));
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.label(ico(glyph).size(20.0).color(icon_color));
                ui.label(RichText::new(title).font(medium(14.0)).color(p().text));
                if !why.is_empty() {
                    egui::ScrollArea::vertical().id_salt(("state-why", title)).max_height(96.0).min_scrolled_height(0.0).show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add(egui::Label::new(RichText::new(why).size(12.0).color(p().faint)).selectable(true).wrap());
                        });
                    });
                }
                centered_row(ui, ui.id().with(("state-actions", title)), actions);
            });
        });
}

fn centered_row(ui: &mut Ui, id: egui::Id, content: impl FnOnce(&mut Ui)) {
    let last: f32 = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(0.0);
    ui.horizontal(|ui| {
        ui.add_space(((ui.available_width() - last) * 0.5).max(0.0));
        let width = ui.horizontal(content).response.rect.width();
        if (width - last).abs() > 0.5 {
            ui.ctx().data_mut(|d| d.insert_temp(id, width));
            ui.ctx().request_discard("centering a row");
        }
    });
}

/// Something went wrong here, and what the person can do about it.
pub(super) fn error_card(ui: &mut Ui, text: &str, actions: impl FnOnce(&mut Ui)) {
    let (title, why) = text.split_once(". ").map_or((text, ""), |(t, w)| (t, w));
    error_state_with(ui, title, why, actions);
}

/// Centered page column, max 760 wide with 20px gutters.
pub(super) fn column(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    column_in(ui, 0.0, crate::theme::DEFAULT_CHAT_WIDTH, f);
}

/// The column centered in the whole chat, moving left only as far as `covered` points on its right need.
pub(super) fn column_beside(ui: &mut Ui, covered: f32, f: impl FnOnce(&mut Ui)) {
    column_in(ui, covered, crate::theme::chat_width(), f);
}

pub(super) fn column_in(ui: &mut Ui, covered: f32, max: f32, f: impl FnOnce(&mut Ui)) {
    let rect = ui.available_rect_before_wrap();
    let clip = ui.clip_rect();
    let left = rect.left().max(clip.left());
    let rect = rect.with_min_x(left).with_max_x(rect.right().min(clip.right()).max(left));
    let (min, max) = span(rect.x_range(), covered, max);
    let rect = rect.with_min_x(min).with_max_x(max);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_width(rect.width());
        ui.set_clip_rect(rect.expand2(egui::vec2(10.0, 0.0)).with_min_y(clip.top()).with_max_y(clip.bottom()).intersect(clip));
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
        menu_list(ui);
        contents(ui);
    });
}
pub(super) const LOW_PLAN_PERCENT: f64 = 10.0;

pub(super) fn plan_bar(ui: &Ui, rect: egui::Rect, remaining: f64, used: bool) {
    meter(ui, rect, limit_fill(remaining, used), if remaining <= LOW_PLAN_PERCENT { p().bad } else { p().muted });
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

pub(super) fn app_mark(ui: &mut Ui, size: f32) {
    ui.add(egui::Image::new(egui::include_image!("../../assets/icon-mark.svg")).fit_to_exact_size(egui::Vec2::splat(size)));
}

pub(crate) fn plan_limits(st: &State, provider: Provider) -> Vec<(String, Option<f64>, Option<i64>)> {
    let now = crate::core::unix_now();
    reported_plan_limits(st, provider).into_iter().map(|(window, left, reset)| {
        let left = left.map(|left| if reset.is_some_and(|at| at <= now) { 100.0 } else { left });
        (window, left, reset)
    }).collect()
}

pub(super) fn reported_plan_limits(st: &State, provider: Provider) -> Vec<(String, Option<f64>, Option<i64>)> {
    let reported: Vec<(String, f64, Option<i64>)> = match provider {
        Provider::Claude => st.claude_limits.clone(),
        Provider::Agy => st.agy_limits.clone(),
        Provider::Copilot => {
            let Some(q) = &st.copilot else { return vec![("Monthly allowance".into(), None, None)] };
            let name = if q.credits { "Monthly credits" } else { "Monthly premium requests" };
            return vec![(name.into(), q.fresh(crate::core::unix_now()).then_some(q.left), (q.reset > 0).then_some(q.reset))];
        }
        Provider::Codex => {
            let windows = if st.codex_windows.is_empty() { st.codex_limits.iter().collect::<Vec<_>>() } else { st.codex_windows.iter().collect() };
            windows.into_iter().map(|l| (match l.window_mins { Some(300) => "5h".into(), Some(10080) => "7d".into(), Some(1440) => "24h".into(), Some(n) => format!("{n}m"), None => "plan".into() }, l.used_percent, l.resets_at)).collect()
        }
    };
    let mut rows: Vec<_> = ["5h", "7d"].into_iter().map(|window| {
        let found = reported.iter().find(|(name, _, _)| plan_window(name) == Some(window));
        (window.to_string(), found.map(|(_, used, _)| remaining_percent(*used)), found.and_then(|(_, _, reset)| *reset))
    }).collect();
    rows.extend(reported.into_iter().filter(|(name, _, _)| plan_window(name).is_none()).map(|(name, used, reset)| (name.replace('_', " "), Some(remaining_percent(used)), reset)));
    rows
}

pub(super) fn search_bar(ui: &mut Ui, search_id: egui::Id, query: &mut String, hint: &'static str) {
    let search_focused = ui.memory(|m| m.has_focus(search_id));
    let border = if search_focused { Stroke::new(1.5, p().text) } else { Stroke::new(1.0, p().edge()) };
    let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::hover());
    let bar_resp = ui.interact(bar, search_id.with("bg"), Sense::click());
    ui.painter().rect_stroke(bar, 8, border, egui::StrokeKind::Inside);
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

pub(super) fn press_fx(ui: &Ui, resp: &egui::Response, base_fill: Color32) -> (Color32, f32) {
    let enabled = resp.enabled();
    let hov = motion_linear(ui.ctx(), resp.id.with("hov"), enabled && resp.hovered(), FAST);
    let prs = motion_t(ui.ctx(), resp.id.with("prs"), enabled && resp.is_pointer_button_down_on(), FAST);
    let scale = if ui.style().animation_time == 0.0 { 1.0 } else { 1.0 - 0.04 * prs };
    (p().brighten(base_fill, hov), scale)
}

pub(super) struct PressButton {
    text: String,
    fill: Color32,
    ink: Color32,
    min_size: egui::Vec2,
    wrap: bool,
    medium_weight: bool,
    logo: Option<crate::state::Provider>,
    glyph: bool,
}

impl PressButton {
    pub(super) fn glyph(mut self) -> Self {
        self.glyph = true;
        self
    }

    pub(super) fn logo(mut self, provider: crate::state::Provider) -> Self {
        self.logo = Some(provider);
        self
    }

    pub(super) fn min_size(mut self, size: egui::Vec2) -> Self {
        self.min_size = size;
        self
    }

    pub(super) fn wrap(mut self) -> Self {
        self.wrap = true;
        self
    }
}

impl egui::Widget for PressButton {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        let pad = ui.spacing().button_padding;
        let font = match (self.glyph, self.medium_weight) {
            (true, _) => icon_font(14.0),
            (false, true) => medium(13.0),
            (false, false) => egui::TextStyle::Button.resolve(ui.style()),
        };
        let enabled = ui.is_enabled();
        let (ink, fill) = if enabled { (self.ink, self.fill) } else { (p().muted, p().tint) };
        let lead = if self.logo.is_some() { 20.0 } else { 0.0 };
        let max_text_w = if self.wrap {
            (ui.max_rect().width() - pad.x * 2.0 - lead).max(16.0)
        } else {
            f32::INFINITY
        };
        let mut job = egui::text::LayoutJob::simple(self.text.clone(), font, ink, max_text_w);
        if !self.wrap {
            job.wrap.max_rows = 1;
        }
        let galley = ui.painter().layout_job(job);
        let desired = (galley.size() + pad * 2.0 + egui::vec2(lead, 0.0)).max(self.min_size);
        let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &self.text));
        let (bg, scale) = press_fx(ui, &resp, fill);
        let painted = egui::Rect::from_center_size(rect.center(), rect.size() * scale);
        ui.painter().rect_filled(painted, 8, bg);
        if resp.has_focus() {
            ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        let middle = if self.glyph { galley.mesh_bounds.center().y } else { galley.size().y / 2.0 };
        let text_pos = egui::pos2(painted.center().x - (galley.size().x - lead) / 2.0, painted.center().y - middle);
        if let Some(provider) = self.logo {
            let at = egui::pos2(text_pos.x - 13.0, painted.center().y);
            let logo = crate::theme::provider_logo(provider, 14.0);
            let logo = if matches!(provider, crate::state::Provider::Claude | crate::state::Provider::Agy) { logo } else { logo.tint(ink) };
            logo.paint_at(ui, egui::Rect::from_center_size(at, egui::Vec2::splat(14.0)));
        }
        ui.painter().galley(text_pos, galley, ink);
        if enabled {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            resp
        }
    }
}

pub(super) fn primary_button(text: &str) -> PressButton {
    PressButton {
        text: text.to_string(),
        fill: p().accent,
        ink: p().on_accent,
        min_size: egui::vec2(0.0, 28.0),
        wrap: false,
        medium_weight: true,
        logo: None,
        glyph: false,
    }
}

pub(super) fn secondary_button(text: &str) -> PressButton {
    PressButton {
        text: text.to_string(),
        fill: p().tint,
        ink: p().text,
        min_size: egui::vec2(0.0, 28.0),
        wrap: false,
        medium_weight: false,
        logo: None,
        glyph: false,
    }
}

pub(super) fn icon_pill_button(ui: &mut Ui, glyph: &str, label: &str, accessible: &str) -> egui::Response {
    let icon_galley = ui.painter().layout_no_wrap(glyph.to_string(), icon_font(14.0), p().muted);
    let text_galley = ui.painter().layout_no_wrap(label.to_string(), medium(13.0), p().text);
    let gap = 6.0;
    let width = 12.0 + icon_galley.size().x + gap + text_galley.size().x + 12.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 30.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, resp.enabled(), accessible));
    let (bg, scale) = press_fx(ui, &resp, p().tint);
    let painted = egui::Rect::from_center_size(rect.center(), rect.size() * scale);
    ui.painter().rect_filled(painted, 8, bg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let content_w = icon_galley.size().x + gap + text_galley.size().x;
    let start_x = painted.center().x - content_w * 0.5;
    let icon_pos = egui::pos2(start_x, painted.center().y - icon_galley.mesh_bounds.center().y);
    let text_pos = egui::pos2(start_x + icon_galley.size().x + gap, painted.center().y - text_galley.size().y / 2.0);
    ui.painter().galley(icon_pos, icon_galley, p().muted);
    ui.painter().galley(text_pos, text_galley, p().text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn toggle_button(ui: &mut Ui, glyph: &str, text: &str, badge: impl Into<egui::WidgetText>, on: bool) -> egui::Response {
    toggle(ui, ico(glyph).color(p().muted).into(), text, badge.into(), on).response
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

const TURN: f64 = 0.8;

pub(super) fn reloading(ui: &mut Ui, glyph: &str, busy: bool, add: impl FnOnce(&mut Ui) -> egui::Response) -> egui::Response {
    turning(ui, glyph, false, busy, add)
}

pub(super) fn turning(ui: &mut Ui, glyph: &str, unasked: bool, busy: bool, add: impl FnOnce(&mut Ui) -> egui::Response) -> egui::Response {
    let (ctx, layer) = (ui.ctx().clone(), ui.layer_id());
    let drawn = || ctx.graphics_mut(|g| g.entry(layer).next_idx().0);
    let first = drawn();
    let response = add(ui);
    let last = drawn();
    if ctx.global_style().animation_time == 0.0 {
        return response;
    }
    let (key, now) = (response.id.with("turning"), ctx.input(|i| i.time));
    let Some((from, mut until)) = ctx.data(|d| d.get_temp::<(f64, f64)>(key)).or_else(|| (response.clicked() || unasked && busy).then_some((now, now + TURN))) else {
        return response;
    };
    if busy {
        until = from + (((now - from) / TURN).floor() + 1.0) * TURN;
    }
    if now >= until {
        ctx.data_mut(|d| d.remove_temp::<(f64, f64)>(key));
        return response;
    }
    ctx.data_mut(|d| d.insert_temp(key, (from, until)));
    ctx.request_repaint();
    let way = if glyph == icon::ARROW_COUNTER_CLOCKWISE { -1.0 } else { 1.0 };
    let turn = egui::emath::Rot2::from_angle(((now - from) / TURN).fract() as f32 * std::f32::consts::TAU * way);
    ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        for at in first..last {
            list.mutate_shape(egui::layers::ShapeIdx(at), |shape| {
                if let egui::Shape::Text(text) = &mut shape.shape
                    && text.galley.text() == glyph
                {
                    let middle = egui::vec2(text.galley.rect.center().x, text.galley.mesh_bounds.center().y);
                    text.pos += middle - turn * middle;
                    text.angle = turn.angle();
                }
            });
        }
    });
    response
}

pub(super) fn icon_button(ui: &mut Ui, glyph: &str, label: &str, primary: bool, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let base_fill = if primary { p().accent } else { p().tint };
    let base_ink = if primary { p().on_accent } else { p().muted };
    let (fill, ink) = if enabled { (base_fill, base_ink) } else { (base_fill.gamma_multiply(0.5), base_ink.gamma_multiply(0.5)) };
    let hov = motion_linear(ui.ctx(), resp.id.with("hov"), enabled && resp.hovered(), FAST);
    let prs = motion_t(ui.ctx(), resp.id.with("prs"), enabled && resp.is_pointer_button_down_on(), FAST);
    let scale = if ui.style().animation_time == 0.0 { 1.0 } else { 1.0 - 0.04 * prs };
    let painted = egui::Rect::from_center_size(rect.center(), rect.size() * scale);
    let bg = if primary || !enabled {
        p().brighten(fill, hov)
    } else if hov > 0.0 {
        p().tint.gamma_multiply(hov)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(painted, 8, bg);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let ink = if primary || !enabled { ink } else { ink.lerp_to_gamma(p().text, hov) };
    let galley = ui.painter().layout_no_wrap(glyph.to_string(), icon_font(15.0), ink);
    let pos = egui::pos2(painted.center().x - galley.size().x / 2.0, painted.center().y - galley.mesh_bounds.center().y);
    ui.painter().galley(pos, galley, ink);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_path_gives_up_its_folders_before_its_file_name() {
        let shown = |path: &str, room: usize| short_path(path, |text| text.chars().count() <= room);
        let path = "src/ui/checkout/orders.rs";
        assert_eq!(shown(path, 25), path);
        assert_eq!(shown(path, 24), "…/ui/checkout/orders.rs");
        assert_eq!(shown(path, 20), "…/checkout/orders.rs");
        assert_eq!(shown(path, 19), "…/orders.rs");
        assert_eq!(shown(path, 9), "orders.rs");
        assert_eq!(shown(path, 4), "orders.rs", "the label cuts a name that does not fit by itself");
        assert_eq!(shown("vendor/library/", 10), "…/library/");
        assert_eq!(shown("vendor/library/", 9), "library");
    }

    #[test]
    fn a_narrow_path_label_draws_the_whole_file_name() {
        let drawn = |width: f32| {
            let out = egui::Context::default().run_ui(Default::default(), |ui| {
                ui.set_width(width);
                path_label(ui, "src/orders/checkout/orders.rs", egui::FontId::monospace(12.0), Color32::WHITE);
            });
            out.shapes.iter().find_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).unwrap()
        };
        assert_eq!(drawn(1000.0), "src/orders/checkout/orders.rs");
        assert_eq!(drawn(100.0), "…/orders.rs");
    }

    #[test]
    fn a_delayed_repaint_waits_the_whole_delay_and_draws_once() {
        for after in [1, 33, 100].map(Duration::from_millis) {
            let ctx = egui::Context::default();
            let frame = |draw: &mut dyn FnMut(&egui::Context)| ctx.run_ui(Default::default(), |ui| draw(ui.ctx())).viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            for _ in 0..3 {
                frame(&mut |_| {});
            }
            let waits = frame(&mut |ctx| repaint_in(ctx, after));
            assert!(waits.abs_diff(after) < Duration::from_micros(1), "{waits:?}");
            assert_eq!(frame(&mut |_| {}), Duration::MAX);
        }
    }

    #[test]
    fn work_redraws_less_often_while_another_app_is_in_front() {
        for (focused, wait) in [(Some(true), 33), (None, 33), (Some(false), 100)] {
            let ctx = egui::Context::default();
            let frame = |draw: &mut dyn FnMut(&egui::Context)| {
                let mut input = egui::RawInput::default();
                input.viewports.entry(egui::ViewportId::ROOT).or_default().focused = focused;
                ctx.run_ui(input, |ui| draw(ui.ctx())).viewport_output[&egui::ViewportId::ROOT].repaint_delay
            };
            for _ in 0..3 {
                frame(&mut |_| {});
            }
            let waits = frame(&mut |ctx| wake(ctx));
            assert!(waits.abs_diff(Duration::from_millis(wait)) < Duration::from_micros(1), "{focused:?} {waits:?}");
        }
    }

    #[test]
    fn a_reload_button_turns_until_the_work_is_done_and_ends_upright() {
        let angle = |ctx: &egui::Context, time: f64, press: Option<bool>, busy: bool| {
            let at = egui::pos2(20.0, 20.0);
            let events = press.map(|pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            let input = egui::RawInput { time: Some(time), events: [egui::Event::PointerMoved(at)].into_iter().chain(events).collect(), ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(egui::pos2(6.0, 6.0), egui::Vec2::splat(28.0))), |ui| {
                    reloading(ui, icon::ARROWS_CLOCKWISE, busy, |ui| icon_button(ui, icon::ARROWS_CLOCKWISE, "Refresh", false, !busy));
                });
            });
            let text = out.shapes.iter().find_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.clone()) } else { None }).unwrap();
            let turn = egui::emath::Rot2::from_angle(text.angle);
            let middle = egui::vec2(text.galley.rect.center().x, text.galley.mesh_bounds.center().y);
            (text.angle, text.pos + turn * middle)
        };
        for still in [false, true] {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            crate::theme::follow_system(&ctx, "dark", still);
            angle(&ctx, 0.0, None, true);
            assert_eq!(angle(&ctx, 0.2, None, true).0, 0.0, "a refresh nobody asked for stays still");
            angle(&ctx, 0.5, None, false);
            angle(&ctx, 1.0, Some(true), false);
            angle(&ctx, 1.01, Some(false), false);
            let (quarter, middle) = angle(&ctx, 1.21, None, true);
            let (later, same) = angle(&ctx, 2.01, None, true);
            let (finishing, _) = angle(&ctx, 2.21, None, false);
            let rest = angle(&ctx, 2.7, None, false).0;
            assert_eq!(rest, 0.0);
            if still {
                assert_eq!((quarter, later, finishing), (0.0, 0.0, 0.0));
            } else {
                assert!((quarter - std::f32::consts::FRAC_PI_2).abs() < 0.01, "{quarter}");
                assert!(later.abs() > 0.1 && finishing.abs() > 0.1, "{later} {finishing}");
                assert!(middle.distance(same) < 0.6, "{middle:?} {same:?}");
            }
        }
    }

    #[test]
    fn a_fold_mid_animation_takes_only_the_height_it_shows() {
        let ctx = egui::Context::default();
        let height = |time: f64, open: bool| {
            let mut height = 0.0;
            let input = egui::RawInput { time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                disclosure_body(ui, egui::Id::new("fold"), open, |ui| {
                    ui.allocate_exact_size(egui::vec2(100.0, 200.0), Sense::hover());
                });
                height = ui.min_rect().height();
            });
            out.textures_delta.clear();
            height
        };
        height(0.0, false);
        height(0.02, true);
        let mid = height(0.08, true);
        assert!(mid > 0.0 && mid < 199.0, "{mid}");
        assert!(height(1.0, true) >= 200.0);
    }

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
    fn tabs_are_as_wide_as_their_labels_and_wrap_when_narrow() {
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
                        tabs(ui, &mut 1, &[(0, "Automatic"), (1, "Medium"), (2, "High"), (3, "Extra high"), (4, "Maximum")]);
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
        let p0 = reveal(&ctx, Instant::now(), BASE);
        assert!((0.0..=1.0).contains(&p0));
        crate::theme::follow_system(&ctx, "system", true);
        assert_eq!(reveal(&ctx, Instant::now(), BASE), 1.0);
    }

    #[test]
    fn compact_switches_precision_at_the_rounded_boundary() {
        assert_eq!(compact(99_949), "99.9k");
        assert_eq!(compact(99_950), "100k");
        assert_eq!(compact(99_950_000), "100M");
        assert_eq!(compact(100_500), "100k");
        assert_eq!(compact(28_300_000_000), "28.3B");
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

    #[test]
    fn a_menu_row_is_picked_from_the_keyboard() {
        for next in [egui::Key::Tab, egui::Key::ArrowDown] {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let mut value = 0;
            let mut changes = 0;
            for key in [None, Some(egui::Key::Tab), None, Some(next), None, Some(egui::Key::Enter), None, Some(egui::Key::Enter), None] {
                let events = key.map(|key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
                let mut out = ctx.run_ui(egui::RawInput { events: events.into_iter().collect(), ..Default::default() }, |ui| {
                    menu_list(ui);
                    changes += usize::from(menu_pick(ui, &mut value, 0, "First"));
                    changes += usize::from(menu_pick(ui, &mut value, 1, "Second"));
                });
                out.textures_delta.clear();
            }
            assert_eq!((value, changes), (1, 1), "{next:?}");
        }
    }
}

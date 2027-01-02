use super::*;
use crate::core::programs::Stage;
use crate::draft::WRITE_RULES_CAP;
use crate::state::{BRANCH_PREFIX, Overrides, branch_prefix};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SETTINGS_TABS: [(&str, &str, &str, &str); 12] = [
    (icon::SLIDERS_HORIZONTAL, "General", "tab-general", ""),
    (icon::PLUG, "Providers", "tab-providers", "claude codex antigravity copilot sign in out cli path turn on off priority order default model effort hidden models unattended use account version update"),
    (icon::TREE_STRUCTURE, "Agents", "tab-agents", ""),
    (icon::KEYBOARD, "Shortcuts", "tab-shortcuts", "keyboard keybindings keys every app anywhere message picture window screen"),
    (icon::INFO, "About", "tab-about", "version diagnostics cpu memory"),
    (icon::PALETTE, "Appearance", "tab-appearance", "look"),
    (icon::FOLDERS, "Projects", "tab-projects", "folder repository add clone remove override"),
    (icon::DEVICES, "Environments", "tab-environments", "tailscale remote access mac phone tablet device pair pairing link connect built-in sign in remove level look send approve"),
    (icon::CALENDAR_BLANK, "Scheduled tasks", "tab-schedules", "schedules recurring automation cron repeat daily weekly hourly interval once later missed"),
    (icon::SHIELD_CHECK, "Rules", "tab-rules", "permissions blocked block ask allow allowed needs my ok commands push main merge open pull request deploy install packages app actions safety hard"),
    (icon::PLUGS_CONNECTED, "Connectors", "tab-connectors", "tickets linear jira tracker api key token tools mcp server web address secret apps figma notion sentry"),
    (icon::CHATS, "Threads", "tab-threads", "chats"),
];

const SETTINGS_NAV: [(&str, &[usize]); 5] = [("", &[0, 5, THREADS_TAB]), ("Agents", &[1, 2, RULES_TAB, SCHEDULES_TAB]), ("Connections", &[CONNECTORS_TAB, ENVIRONMENTS_TAB]), ("Code", &[6]), ("Leo Code", &[3, 4])];

const FOUND: [(usize, &str, &str); 69] = [
    (0, "Send message with", "enter return key shortcut"),
    (0, "While agent is working", "queue steer interrupt busy"),
    (0, "Check spelling", "typo spellcheck"),
    (0, "Suggest my next message", "autocomplete suggestion"),
    (0, "Notify me", "notifications alerts banners"),
    (0, "Notify when", "notifications finishes approval fails"),
    (0, "Play sound", "notifications tone alert"),
    (0, "Sound", "notifications tone file"),
    (0, "Volume", "notifications loud quiet"),
    (0, "Quiet my phone while I use Leo here", "notifications alerts"),
    (0, "Times", "clock 12 24 hour format"),
    (0, "Swipe to go back", "trackpad gesture"),
    (0, "Keep Mac awake while agents work", "sleep battery"),
    (0, "Merge with", "squash rebase pull request github"),
    (0, "Follow the project's pull request template", "description pr"),
    (0, "How to write them", "commit message pull request writing rules style"),
    (THREADS_TAB, "Default model & effort", "claude codex gemini reasoning thinking new"),
    (THREADS_TAB, "New threads start in", "worktree separate copy folder"),
    (THREADS_TAB, "New copies start from", "worktree latest main branch"),
    (THREADS_TAB, "Reply style", "short standard terse length"),
    (THREADS_TAB, "Continue open plans", "auto-continue nudge stop early"),
    (THREADS_TAB, "Open chats at", "last message end scroll"),
    (THREADS_TAB, "Tool activity", "commands edits folded open hidden"),
    (THREADS_TAB, "Settle after", "finished archive clean up days"),
    (1, "Auto-switch on limit", "fallback usage plan"),
    (1, "Change provider", "limit fallback ask"),
    (1, "When overloaded", "backup model wait retry"),
    (1, "Plan usage warning", "limit allowance left"),
    (1, "Plan limits show", "usage used left"),
    (1, "Sidebar usage button", "plan limits"),
    (AGENTS_TAB, "Command approvals", "permissions ask first run freely"),
    (AGENTS_TAB, "Let agents use this Mac", "computer use screen click type permissions"),
    (AGENTS_TAB, "Close idle agents after", "memory minutes"),
    (AGENTS_TAB, "Agents running at once", "parallel limit workers"),
    (AGENTS_TAB, "Choose models by task", "routing small medium large cheap"),
    (AGENTS_TAB, "Worker profiles", "preset subagent instructions read only"),
    (AGENTS_TAB, "Lead cache duration", "prompt cache cost advanced"),
    (AGENTS_TAB, "Let agents manage context", "summarize compact advanced"),
    (AGENTS_TAB, "Auto-clear idle build files", "storage disk target node_modules advanced"),
    (AGENTS_TAB, "Worktree build files", "storage disk clear finished copies advanced"),
    (AGENTS_TAB, "Project memory", "shared routing inspect clear advanced"),
    (AGENTS_TAB, "Recent worker runs", "history log advanced"),
    (5, "Theme", "dark light system"),
    (5, "Accent color", "blue green violet amber rose"),
    (5, "Background", "scene sky bamboo mountain lake planet lighthouse deep sea none"),
    (5, "Background strength", "subtle bright scene"),
    (5, "Interface font", "typography typeface sf pro inter helvetica avenir"),
    (5, "Chat text", "typography font size reading transcript"),
    (5, "Code and terminal", "typography font size monospace menlo sf mono jetbrains"),
    (5, "Word wrap", "long lines diff file editor"),
    (5, "Everything", "size zoom scale bigger smaller"),
    (5, "Sidebar rows", "compact comfortable density"),
    (5, "Chat width", "compact comfortable wide transcript column"),
    (5, "Code change colors", "diff green red blue orange color blind"),
    (5, "Reduce motion", "animation transitions"),
    (6, "Model and effort", "override default"),
    (6, "Approval mode", "override ask first run freely"),
    (6, "Where new threads start", "worktree separate copy folder"),
    (6, "New copies of this project", "worktree latest main"),
    (6, "Branch prefix", "git name"),
    (6, "Worktree setup command", "install npm copy"),
    (6, "Before removing a copy", "clean-up command worktree"),
    (6, "How to write commits and pull requests", "message rules style"),
    (6, "Check the work", "tests review verify"),
    (6, "Test command", "check run tests"),
    (6, "Reviewer", "check second opinion"),
    (6, "Fix problems by itself", "check auto fix"),
    (ABOUT_TAB, "Install updates automatically", "version upgrade check"),
    (ABOUT_TAB, "Data folder", "files storage location"),
];

const ADVANCED: [&str; 6] = ["Lead cache duration", "Let agents manage context", "Auto-clear idle build files", "Worktree build files", "Project memory", "Recent worker runs"];
const CHECK_DETAILS: [&str; 3] = ["Test command", "Reviewer", "Fix problems by itself"];

const AGENTS_TAB: usize = 2;
const THREADS_TAB: usize = 11;
pub(super) const ENVIRONMENTS_TAB: usize = 7;
pub(super) const SHORTCUTS_TAB: usize = 3;
const ABOUT_TAB: usize = 4;
const PROJECTS_TAB: usize = 6;
pub(super) const SCHEDULES_TAB: usize = 8;
const RULES_TAB: usize = 9;
const CONNECTORS_TAB: usize = 10;
const PROFILE_FORM: &str = "worker-profile-form";
const SELECTED_PROJECT: &str = "settings-project";
const SETUP_DRAFT: &str = "settings-project-setup";
const CLEANUP_DRAFT: &str = "settings-project-cleanup";
const CHECK_DRAFT: &str = "settings-project-check";
const RULES_DRAFT: &str = "settings-write-rules";
type FolderSize = (String, Option<u64>);

#[derive(Clone, Default)]
struct Storage {
    scanned: Option<Instant>,
    pending: bool,
    removing: bool,
    usage: Option<(Option<u64>, Vec<FolderSize>)>,
    finished: Vec<crate::core::copies::FinishedCopy>,
}

const RESET_CONFIRM: &str = "settings-project-reset";
const SAVED_AT: &str = "settings-project-saved";
const PROVIDER_ROW_HEIGHT: f32 = 56.0;
const SHORTCUT_GROUPS: [&str; 3] = ["Threads", "In a thread", "Window"];

fn provider_handle(provider: Provider) -> egui::Id {
    egui::Id::new(("prov-drag", provider.name()))
}

fn shortcut_group(bound: &Bound) -> usize {
    match bound {
        Bound::Set(Action::NewThread | Action::Threads | Action::Waiting | Action::Agents | Action::Filter, ..)
        | Bound::Fixed("Ctrl+Tab" | "Ctrl+Shift+Tab" | "⌘1–9") => 0,
        Bound::Set(Action::SendQueued | Action::ThinkMore | Action::ThinkLess | Action::Files | Action::Symbols | Action::Find | Action::PrevPrompt | Action::NextPrompt | Action::Details, ..)
        | Bound::Fixed("⌘↵" | "esc") => 1,
        Bound::Set(Action::OpenProject | Action::Pulls | Action::Issues | Action::Changes | Action::Terminal | Action::Settings | Action::Palette | Action::Sidebar | Action::Shortcuts, ..)
        | Bound::Fixed(_) => 2,
    }
}

struct ShortcutRow {
    action: Option<Action>,
    keys: String,
    label: &'static str,
}

fn shortcut_rows(keys: &Keys, send_on_enter: bool, query: &str) -> [Vec<ShortcutRow>; 3] {
    let mut groups = std::array::from_fn(|_| Vec::new());
    for (bound, label) in SHORTCUTS {
        let row = match bound {
            Bound::Fixed(keys) => {
                let (keys, label) = super::keys::shown(keys, label, send_on_enter);
                ShortcutRow { action: None, keys: keys.into(), label }
            }
            Bound::Set(action, ..) => ShortcutRow { action: Some(*action), keys: keys.label(*action), label },
        };
        if row.label.to_lowercase().contains(query) || row.keys.to_lowercase().contains(query) {
            groups[shortcut_group(bound)].push(row);
        }
    }
    groups
}

pub(super) fn quiet(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
}

pub(super) fn loading_spinner(ui: &mut Ui, size: f32) {
    if ui.style().animation_time > 0.0 {
        ui.add(egui::Spinner::new().size(size).color(p().muted));
    } else {
        ui.add_sized([size, size], egui::Label::new(ico(icon::CIRCLE_NOTCH).size(size).color(p().muted)));
    }
}

pub(super) fn tip_icon_button(ui: &mut Ui, glyph: &str, label: &str, enabled: bool) -> egui::Response {
    if glyph == icon::X && enabled {
        return close_button(ui, label, false, 28.0);
    }
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), if enabled { Sense::click() } else { Sense::hover() });
    let hover = enabled && (resp.hovered() || resp.has_focus());
    let down = enabled && resp.is_pointer_button_down_on();
    let t = motion_linear(ui.ctx(), resp.id.with("hover"), hover, FAST);
    let prs = motion_t(ui.ctx(), resp.id.with("prs"), down, FAST);
    let scale = if ui.style().animation_time == 0.0 { 1.0 } else { 1.0 - 0.04 * prs };
    let painted = egui::Rect::from_center_size(rect.center(), rect.size() * scale);
    let bg = if down {
        p().soft()
    } else if t > 0.0 {
        p().tint.gamma_multiply(t)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(painted, 8, bg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let ink = if !enabled {
        p().faint.gamma_multiply(0.5)
    } else {
        p().muted.lerp_to_gamma(p().text, t)
    };
    let galley = ui.painter().layout_no_wrap(glyph.to_string(), crate::theme::icon_font(15.0), ink);
    let pos = egui::pos2(painted.center().x - galley.size().x / 2.0, painted.center().y - galley.mesh_bounds.center().y);
    ui.painter().galley(pos, galley, ink);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label)
    } else {
        resp.on_disabled_hover_text(label)
    }
}

fn pill_toggle(ui: &mut Ui, label: &str, on: &mut bool, tooltip: &str) -> bool {
    let text = ui.painter().layout_no_wrap(label.to_string(), medium(12.5), p().text);
    let size = egui::vec2(text.size().x + 20.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let clicked = resp.clicked();
    if clicked {
        *on = !*on;
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, resp.enabled(), *on, label));
    let on_t = motion_t(ui.ctx(), resp.id.with("on"), *on, BASE);
    let hov_t = motion_linear(ui.ctx(), resp.id.with("hov"), resp.hovered(), FAST);
    let prs = motion_t(ui.ctx(), resp.id.with("prs"), resp.is_pointer_button_down_on(), FAST);
    let scale = if ui.style().animation_time == 0.0 { 1.0 } else { 1.0 - 0.04 * prs };
    let painted = egui::Rect::from_center_size(rect.center(), rect.size() * scale);
    let bg = p().raised.lerp_to_gamma(p().tint, on_t);
    let bg = p().brighten(bg, hov_t * 0.7);
    ui.painter().rect_filled(painted, 8, bg);
    if !*on {
        ui.painter().rect_stroke(painted, 8, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let ink = p().muted.lerp_to_gamma(p().text, on_t.max(hov_t));
    ui.painter().text(painted.center(), egui::Align2::CENTER_CENTER, label, medium(12.5), ink);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip);
    }
    clicked
}

fn override_lead(ui: &mut Ui, title: &str, on: bool, notes: impl FnOnce(&mut Ui)) -> bool {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.spacing_mut().interact_size.y = 18.0;
        ui.add_space(4.0);
        let reset = ui
            .horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                setting_name(ui, title);
                reset_arrow(ui, title, on)
            })
            .inner;
        notes(ui);
        ui.add_space(4.0);
        reset
    })
    .inner
}

fn stacked(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let r = ui.cursor();
    ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
    ui.add_space(12.0);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        contents(ui);
    });
    ui.add_space(12.0);
}

pub(super) static DEFAULTS: std::sync::LazyLock<crate::state::Settings> = std::sync::LazyLock::new(Default::default);

pub(super) fn reset_arrow(ui: &mut Ui, label: &str, changed: bool) -> bool {
    let shown = motion_t(ui.ctx(), ui.id().with(("reset", label)), changed, BASE);
    if shown == 0.0 {
        return false;
    }
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), if changed { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, changed, format!("Reset {label} to default")));
    let color = if resp.hovered() || resp.has_focus() { p().text } else { p().muted };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon::ARROW_COUNTER_CLOCKWISE, icon_font(13.0), color.gamma_multiply(shown));
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 5, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Reset to default").clicked()
}

fn reset_label(ui: &mut Ui, label: &str, note: &str, changed: bool) -> bool {
    if note.is_empty() && !changed {
        label_with_note(ui, label, note);
        return false;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        setting_name(ui, label);
        if !note.is_empty() {
            info(ui, note);
        }
        reset_arrow(ui, label, changed)
    })
    .inner
}

pub(super) fn switch_setting(ui: &mut Ui, first: bool, label: &str, note: &str, value: &mut bool, default: bool) {
    let (changed, mut reset) = (*value != default, false);
    setting(ui, first, |ui| reset = reset_label(ui, label, note, changed), |ui| {
        switch(ui, label, value);
    });
    if reset {
        *value = default;
    }
}

fn choice_setting<T: PartialEq + Clone>(ui: &mut Ui, first: bool, label: &str, note: &str, value: &mut T, default: &T, options: &[(T, &str)]) {
    let (changed, mut reset) = (value != default, false);
    setting_choice(ui, first, |ui| reset = reset_label(ui, label, note, changed), |ui| {
        choice(ui, label, value, options);
    });
    if reset {
        *value = default.clone();
    }
}

fn shortened(name: &str) -> String {
    if name.chars().count() <= 20 { name.to_string() } else { name.chars().take(19).chain(['…']).collect() }
}


fn sample(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    Frame::new().stroke(Stroke::new(1.0, p().line)).corner_radius(10).inner_margin(Margin::symmetric(16, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        contents(ui);
    });
    ui.add_space(16.0);
}

const ZOOM: std::ops::RangeInclusive<f32> = 80.0..=150.0;
const KNOB: f32 = 8.0;

#[derive(Clone, Copy)]
struct ZoomDrag {
    middle: f32,
    offset: f32,
    track: f32,
    grab: f32,
    pointer: f32,
    scale: f32,
}

impl ZoomDrag {
    fn percent(&self) -> f32 {
        let missed = |percent: f32| {
            let knob = self.offset + self.track * slider_fraction(percent, &ZOOM);
            (self.middle + knob * percent / 100.0 + self.grab - self.pointer).abs()
        };
        (16..=30).map(|step| 5.0 * step as f32).min_by(|a, b| missed(*a).total_cmp(&missed(*b))).unwrap_or(100.0)
    }
}

fn zoom_slider(ui: &mut Ui, zoom: &mut f32) {
    ui.spacing_mut().item_spacing.x = 10.0;
    let before = (*zoom * 100.0).round();
    let mut percent = before;
    let resp = slider_input(ui, "Everything", &mut percent, ZOOM);
    let id = resp.id.with("zoom-drag");
    if !resp.changed() || resp.drag_stopped() {
        percent = before;
    }
    if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
        let scale = ui.ctx().zoom_factor();
        let moved = ui.input(|i| i.events.iter().rev().find_map(|e| if let egui::Event::PointerMoved(at) = e { Some(at.x) } else { None }));
        let held = if resp.drag_started() { None } else { ui.data(|d| d.get_temp::<ZoomDrag>(id)) };
        let mut drag = held.unwrap_or_else(|| {
            let track = slider_track(&resp);
            let middle = ui.ctx().content_rect().center().x;
            let off = at.x - egui::lerp(track, slider_fraction(before, &ZOOM));
            let grab = if off.abs() <= KNOB + 2.0 { off } else { 0.0 };
            ZoomDrag { middle: middle * scale, offset: track.min - middle, track: track.span(), grab: grab * scale, pointer: at.x * scale, scale }
        });
        if let Some(x) = moved {
            drag.pointer = x * drag.scale;
        }
        drag.scale = scale;
        percent = drag.percent();
        ui.data_mut(|d| d.insert_temp(id, drag));
    }
    paint_slider(ui, &resp, slider_fraction(percent, &ZOOM));
    if percent != before {
        *zoom = percent / 100.0;
    }
    ui.add_sized([44.0, 20.0], egui::Label::new(RichText::new(format!("{percent:.0}%")).color(p().muted)));
}

fn volume_slider(ui: &mut Ui, volume: &mut f32) -> bool {
    let range = 0.0..=100.0;
    let before = (*volume * 100.0).round();
    let mut percent = before;
    let resp = slider_input(ui, "Volume", &mut percent, range.clone());
    if !resp.changed() {
        percent = before;
    }
    paint_slider(ui, &resp, slider_fraction(percent, &range));
    if percent != before {
        *volume = percent / 100.0;
    }
    resp.drag_stopped() || resp.changed() && !resp.dragged()
}

fn slider_fraction(percent: f32, range: &std::ops::RangeInclusive<f32>) -> f32 {
    ((percent - range.start()) / (range.end() - range.start())).clamp(0.0, 1.0)
}

fn slider_track(resp: &egui::Response) -> egui::Rangef {
    resp.rect.x_range().shrink(resp.rect.height() / 2.5)
}

fn slider_input(ui: &mut Ui, name: &str, percent: &mut f32, range: std::ops::RangeInclusive<f32>) -> egui::Response {
    let resp = ui
        .scope(|ui| {
            ui.set_opacity(0.0);
            ui.spacing_mut().slider_width = 180.0;
            ui.add(egui::Slider::new(percent, range).step_by(5.0).show_value(false).handle_shape(egui::style::HandleShape::Circle))
        })
        .inner;
    resp.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), f64::from(*percent), name));
    resp
}

fn paint_slider(ui: &Ui, resp: &egui::Response, fraction: f32) {
    let (track, y) = (slider_track(resp), resp.rect.center().y);
    let knob = egui::pos2(egui::lerp(track, fraction), y);
    let rail = egui::Rect::from_x_y_ranges(track, y - 2.0..=y + 2.0);
    ui.painter().rect_filled(rail, 2, p().tint);
    ui.painter().rect_filled(rail.with_max_x(knob.x), 2, p().muted);
    ui.painter().circle_filled(knob, KNOB, p().text);
    let by_mouse = resp.id.with("by-mouse");
    if resp.dragged() {
        ui.data_mut(|d| d.insert_temp(by_mouse, true));
    } else if !resp.has_focus() || resp.changed() && !resp.drag_stopped() {
        ui.data_mut(|d| d.remove::<bool>(by_mouse));
    }
    if resp.has_focus() && ui.data(|d| d.get_temp::<bool>(by_mouse)).is_none() {
        ui.painter().circle_stroke(knob, KNOB + 3.0, Stroke::new(2.0, p().text));
    }
}

const LEAD_MIN: f32 = 220.0;

pub(super) fn setting_choice(ui: &mut Ui, first: bool, lead: impl FnOnce(&mut Ui), control: impl FnOnce(&mut Ui)) {
    if !first {
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
    }
    let width = ui.available_width();
    let id = ui.next_auto_id().with("setting_choice");
    let (known, known_lead): (egui::Vec2, f32) = ui.data(|d| d.get_temp(id)).unwrap_or((egui::vec2(0.0, 32.0), 20.0));
    let lead_width = width - known.x - 16.0;
    let unwrapped = |ui: &mut Ui, min: egui::Pos2| ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(min, egui::vec2(width, known.y))).layout(Layout::left_to_right(Align::Center)));
    let mut size = known;
    let lead_height;
    ui.add_space(8.0);
    if lead_width >= LEAD_MIN {
        let height = known.y.max(known_lead);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
        let lead_rect = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - known_lead / 2.0), egui::vec2(lead_width, known_lead));
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(lead_rect).layout(Layout::top_down(Align::Min)));
        lead(&mut left);
        lead_height = left.min_rect().height();
        let mut right = unwrapped(ui, egui::pos2(rect.right() - known.x, rect.center().y - known.y / 2.0));
        control(&mut right);
        size = right.min_rect().size();
    } else {
        lead_height = ui.scope(lead).response.rect.height();
        ui.add_space(8.0);
        if known.x <= width {
            let mut child = unwrapped(ui, ui.cursor().min);
            control(&mut child);
            size = child.min_rect().size();
            ui.allocate_rect(child.min_rect(), Sense::hover());
        } else {
            ui.horizontal_wrapped(control);
        }
    }
    ui.add_space(8.0);
    if (size - known).length() > 0.5 || (lead_height - known_lead).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, (size, lead_height)));
        ui.ctx().request_discard("setting_choice size");
    }
}

fn outlined_field(ui: &mut Ui, edit: impl FnOnce(&mut Ui) -> egui::Response) -> egui::Response {
    let around = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| Frame::new().inner_margin(Margin::symmetric(12, 9)).show(ui, edit).inner);
    let field = around.inner;
    if around.response.clicked() {
        field.request_focus();
    }
    let edge = if field.has_focus() { p().text } else { p().edge() };
    ui.painter().rect_stroke(around.response.rect, 8, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    field
}

fn rules_field(ui: &mut Ui, owner: &str, saved: &str, (title, hint): (&str, &str)) -> Option<String> {
    let pending = egui::Id::new(RULES_DRAFT);
    let draft = ui.data(|d| d.get_temp::<(String, String)>(pending)).filter(|(of, _)| of == owner);
    let mut text = draft.map_or_else(|| saved.to_string(), |(_, text)| text);
    let mut done = false;
    stacked(ui, |ui| {
        let label = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let label = setting_name(ui, title).id;
            if reset_arrow(ui, title, !text.is_empty()) {
                text.clear();
                done = true;
            }
            let used = text.chars().count();
            if used > WRITE_RULES_CAP * 9 / 10 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| quiet(ui, &format!("{used} of 1,000"), p().faint));
            }
            label
        }).inner;
        ui.add_space(5.0);
        let edit = egui::TextEdit::multiline(&mut text).id(pending.with(owner)).hint_text(hint.to_string()).char_limit(WRITE_RULES_CAP).desired_rows(3);
        let response = outlined_field(ui, |ui| {
            egui::ScrollArea::vertical().id_salt((RULES_DRAFT, owner)).max_height(140.0).show(ui, |ui| ui.add(edit.frame(Frame::NONE).desired_width(f32::INFINITY))).inner
        })
        .labelled_by(label);
        if response.changed() {
            ui.data_mut(|d| d.insert_temp(pending, (owner.to_string(), text.clone())));
        }
        done |= response.lost_focus();
    });
    done.then(|| {
        ui.data_mut(|d| d.remove::<(String, String)>(pending));
        text.trim().to_string()
    })
}

fn accent_swatches(ui: &mut Ui, current: &str) -> Option<&'static str> {
    let light = crate::theme::is_light();
    let selected = crate::theme::accent_id(current);
    let mut picked = None;
    let width = crate::theme::ACCENTS.len() as f32 * 36.0 - 10.0;
    ui.allocate_ui_with_layout(egui::vec2(width, 28.0), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        for accent in &crate::theme::ACCENTS {
            let on = selected == accent.id;
            let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(26.0), Sense::click());
            let radius = 11.0;
            ui.painter().circle_filled(rect.center(), radius, accent.color(light));
            if on || response.has_focus() {
                ui.painter().circle_stroke(rect.center(), radius + 2.5, Stroke::new(2.0, p().text));
            } else if response.hovered() {
                ui.painter().circle_stroke(rect.center(), radius + 1.5, Stroke::new(1.0, p().faint));
            }
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, accent.label));
            if response.on_hover_text(accent.label).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                picked = Some(accent.id);
            }
        }
    });
    picked
}

const PROFILE_DRAFT: &str = "profile-draft";

#[derive(Clone, Default)]
struct ProfileForm {
    at: Option<usize>,
    profile: crate::state::Profile,
    error: &'static str,
    shown: bool,
    open: bool,
}

impl ProfileForm {
    fn new(ctx: &egui::Context, at: Option<usize>, profile: crate::state::Profile) -> Self {
        for field in ["name", "instructions"] {
            egui::TextEdit::store_state(ctx, Self::field(at, field), Default::default());
        }
        Self { at, profile, open: true, ..Default::default() }
    }

    fn field(at: Option<usize>, name: &str) -> egui::Id {
        egui::Id::new(if at.is_some() { PROFILE_FORM } else { PROFILE_DRAFT }).with(name)
    }

    fn place(&self, profiles: &mut Vec<crate::state::Profile>) -> Result<(), &'static str> {
        let name = self.profile.name.trim();
        let taken = profiles.iter().enumerate().any(|(at, other)| Some(at) != self.at && other.name == name);
        let allowed = if name.is_empty() {
            Err("Give the profile a name.")
        } else if taken {
            Err("Another profile has this name.")
        } else {
            Ok(())
        };
        match self.at.and_then(|at| profiles.get_mut(at)) {
            Some(old) => {
                let name = if allowed.is_ok() { name.to_string() } else { old.name.clone() };
                *old = crate::state::Profile { name, ..self.profile.clone() };
            }
            None if allowed.is_ok() => profiles.push(crate::state::Profile { name: name.to_string(), ..self.profile.clone() }),
            None => {}
        }
        allowed
    }
}

fn open_profile(ctx: &egui::Context) -> Option<(egui::Id, ProfileForm)> {
    [PROFILE_FORM, PROFILE_DRAFT].map(egui::Id::new).into_iter().find_map(|id| {
        let form = ctx.data(|d| d.get_temp::<ProfileForm>(id))?;
        let unsaved = form.at.is_none() && form.profile != Default::default();
        (form.open && !unsaved).then_some((id, form))
    })
}

fn disclosure(ui: &mut Ui, title: &str, note: &str, force: bool) -> (egui::Rect, bool) {
    let id = egui::Id::new(("settings-disclosure", title));
    let mut fold = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    if force {
        fold.set_open(true);
        fold.store(ui.ctx());
    }
    let open = fold.is_open();
    let openness = disclosure_openness(ui.ctx(), id, open);
    ui.add_space(24.0);
    let response = row_of(ui, 34.0, title, false, 0.0, |ui| {
        let (caret_rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
        disclosure_caret(ui, caret_rect, openness, p().muted, 13.0);
        ui.label(RichText::new(title).font(medium(14.0)).color(p().text));
        ui.add(egui::Label::new(RichText::new(note).size(12.0).color(p().faint)).truncate());
    });
    if response.clicked() && !force {
        fold.set_open(!open);
        fold.store(ui.ctx());
    }
    (response.rect, open || force)
}

fn tab_matches(tab: usize, query: &str) -> bool {
    let query = query.to_lowercase();
    let (_, name, _, keywords) = SETTINGS_TABS[tab];
    let about = format!("{} {keywords}", name.to_lowercase());
    query.split_whitespace().all(|word| about.contains(word)) || FOUND.iter().any(|&entry| entry.0 == tab && setting_matches(entry, &query))
}

fn setting_matches((tab, label, words): (usize, &str, &str), query: &str) -> bool {
    let query = query.to_lowercase();
    let (own, tab) = (format!("{} {words}", label.to_lowercase()), SETTINGS_TABS[tab].1.to_lowercase());
    query.split_whitespace().any(|word| own.contains(word)) && query.split_whitespace().all(|word| own.contains(word) || tab.contains(word))
}

fn keycaps(keys: &str) -> Vec<&str> {
    if keys.contains('+') {
        return keys.split('+').collect();
    }
    let rest = keys.trim_start_matches(['⌘', '⇧', '⌃', '⌥']);
    let (modifiers, key) = keys.split_at(keys.len() - rest.len());
    let mut caps: Vec<&str> = modifiers.char_indices().map(|(at, c)| &modifiers[at..at + c.len_utf8()]).collect();
    if !key.is_empty() {
        caps.push(key);
    }
    caps
}

fn pick_card(ui: &mut Ui, label: &str, on: bool, size: egui::Vec2, paint: impl FnOnce(&mut Ui, egui::Rect)) -> egui::Response {
    let (area, response) = ui.allocate_exact_size(size + egui::vec2(0.0, 24.0), Sense::click());
    let rect = egui::Rect::from_min_size(area.min, size);
    paint(ui, rect);
    let hover_t = if ui.style().animation_time == 0.0 {
        f32::from(u8::from(response.hovered()))
    } else {
        ui.ctx().animate_bool_responsive(response.id.with("hover"), response.hovered())
    };
    let stroke = if response.has_focus() {
        Stroke::new(2.0, p().text)
    } else if on {
        Stroke::new(2.0, p().accent)
    } else {
        Stroke::new(1.0, p().line.lerp_to_gamma(p().faint, hover_t))
    };
    ui.painter().rect_stroke(rect, 8, stroke, egui::StrokeKind::Outside);
    let ink = if on { p().text } else { p().muted.lerp_to_gamma(p().text, hover_t * 0.5) };
    ui.painter().text(egui::pos2(rect.center().x, rect.bottom() + 8.0), egui::Align2::CENTER_TOP, label, medium(12.5), ink);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, response.enabled(), on, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn scheme_preview(painter: &egui::Painter, rect: egui::Rect, palette: &crate::theme::Palette) {
    let block = |x: f32, y: f32, w: f32, h: f32| egui::Rect::from_min_size(rect.min + egui::vec2(x, y), egui::vec2(w, h));
    let (w, h) = (rect.width(), rect.height());
    let side = (w * 0.28).round();
    painter.rect_filled(rect, 8, palette.page);
    painter.rect_filled(block(0.0, 0.0, side, h), egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, palette.ground);
    for i in 0..4 {
        painter.rect_filled(block(8.0, 12.0 + 11.0 * i as f32, side - 18.0, 4.0), 2, palette.line);
    }
    let body = w - side;
    painter.rect_filled(block(side + body * 0.45, 12.0, body * 0.45, 12.0), 4, palette.tint);
    for (i, width) in [0.78, 0.66, 0.42].into_iter().enumerate() {
        painter.rect_filled(block(side + 10.0, 34.0 + 10.0 * i as f32, (body - 20.0) * width, 4.0), 2, palette.muted);
    }
    let composer = block(side + 10.0, h - 28.0, body - 20.0, 18.0);
    painter.rect(composer, 6, palette.raised, Stroke::new(1.0, palette.line), egui::StrokeKind::Inside);
    painter.circle_filled(composer.right_center() - egui::vec2(9.0, 0.0), 4.0, palette.accent);
}

/// What each provider CLI reports about itself, read off the UI thread.
#[derive(Clone, Default)]
pub struct ProviderInfo {
    pub installed: bool,
    pub version: String,
    pub signed_in: bool,
    pub how: String,
    pub(super) path: String,
    path_hint: String,
    pub(super) binary: Option<PathBuf>,
    off_path: bool,
}

/// Numbers shown in About > Diagnostics; the process size is read off the UI thread.
#[derive(Default)]
pub(super) struct Diag {
    rss_kb: Arc<Mutex<Option<u64>>>,
    at: Option<Instant>,
    dts: std::collections::VecDeque<f32>,
    ui_times: std::collections::VecDeque<Duration>,
    copy: Option<Job<String>>,
}

static MACOS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
const CLI_TIMEOUT: Duration = Duration::from_secs(5);

fn run_text(program: &str, args: &[&str]) -> String {
    let out = crate::env::run_capped(Command::new(program).args(args), CLI_TIMEOUT, 1 << 16).ok();
    out.map(|(_, stdout, _)| String::from_utf8_lossy(&stdout).trim().to_string()).unwrap_or_default()
}

impl Diag {
    pub(super) fn take_copy(&mut self) -> Option<String> {
        let result = self.copy.as_ref()?.lock().unwrap().take()?;
        self.copy = None;
        Some(result)
    }

    pub(super) fn frame(&mut self, dt: f32) {
        // A long gap is the app idling between repaints, not a slow frame.
        if dt < 0.25 {
            if self.dts.len() == 120 {
                self.dts.pop_front();
            }
            self.dts.push_back(dt);
        }
    }

    pub(super) fn record_ui(&mut self, elapsed: Duration) {
        if self.ui_times.len() == 120 {
            self.ui_times.pop_front();
        }
        self.ui_times.push_back(elapsed);
    }

    fn ui_p95(&self) -> Option<Duration> {
        let mut samples = self.ui_times.iter().copied().collect::<Vec<_>>();
        samples.sort_unstable();
        samples.get((samples.len() * 95).div_ceil(100).checked_sub(1)?).copied()
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let every = Duration::from_secs(5);
        let left = self.at.map_or(Duration::ZERO, |at| every.saturating_sub(at.elapsed()));
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        self.at = Some(Instant::now());
        let (slot, ctx) = (self.rss_kb.clone(), ctx.clone());
        std::thread::spawn(move || {
            MACOS.get_or_init(|| run_text("sw_vers", &["-productVersion"]));
            #[cfg(target_os = "macos")]
            let rss = crate::mac::process_info(std::process::id()).map(|info| info.ptinfo.pti_resident_size / 1024);
            #[cfg(not(target_os = "macos"))]
            let rss = run_text("ps", &["-o", "rss=", "-p", &std::process::id().to_string()]).parse().ok();
            *slot.lock().unwrap() = rss;
            ctx.request_repaint();
        });
    }
}

fn log_tail(dir: &Path) -> Option<(String, String)> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
    unsafe { libc::gmtime_r(&now, &mut tm) };
    let name = format!("leo-{:04}{:02}{:02}.jsonl", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday);
    let text = std::fs::read_to_string(dir.join("logs").join(&name)).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    Some((name, lines[lines.len().saturating_sub(30)..].join("\n")))
}

fn cli(program: &Path, args: &[&str], timeout: Duration) -> Option<(bool, String)> {
    let child = Command::new(program)
        .args(args)
        .env("PATH", crate::env::login_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .ok()?;
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = match rx.recv_timeout(timeout) {
        Ok(out) => out.ok()?,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
            let _ = rx.recv_timeout(Duration::from_millis(200));
            return None;
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
    };
    let text = String::from_utf8_lossy(if out.stdout.is_empty() { &out.stderr } else { &out.stdout }).trim().to_string();
    Some((out.status.success(), text))
}

pub(super) type ProviderChecks = Arc<Mutex<Option<[ProviderInfo; Provider::ALL.len()]>>>;

const MODEL_ROW: f32 = 34.0;

const PROVIDERS: [(Provider, &str); Provider::ALL.len()] = [
    (Provider::Claude, "Claude Code"),
    (Provider::Codex, "Codex"),
    (Provider::Agy, "Antigravity"),
    (Provider::Copilot, "GitHub Copilot"),
];

fn override_binary(path: &str) -> Option<PathBuf> {
    // An invalid override must never pass validation through the provider's PATH fallback.
    let binary = std::path::absolute(crate::env::resolve("", path)?).ok()?;
    binary.to_str().filter(|path| !path.chars().any(char::is_control))?;
    Some(binary)
}

#[cfg(not(test))]
pub(crate) fn check_signed_in([claude, codex, agy, copilot]: [String; Provider::ALL.len()], copilot_on: bool) -> [bool; Provider::ALL.len()] {
    [
        provider_info(Provider::Claude, claude, true).signed_in,
        provider_info(Provider::Codex, codex, true).signed_in,
        provider_info(Provider::Agy, agy, true).signed_in,
        provider_info(Provider::Copilot, copilot, copilot_on).signed_in,
    ]
}

fn check_provider_paths(slot: &ProviderChecks, ctx: &egui::Context, [claude, codex, agy, copilot]: [String; Provider::ALL.len()], copilot_on: bool) {
    let slot = slot.clone();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let info = [
            provider_info(Provider::Claude, claude, true),
            provider_info(Provider::Codex, codex, true),
            provider_info(Provider::Agy, agy, true),
            provider_info(Provider::Copilot, copilot, copilot_on),
        ];
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
        ctx.request_repaint();
    });
}

fn checks_copilot(st: &crate::state::State) -> bool {
    st.settings.copilot.enabled || (st.projects.is_empty() && st.threads.is_empty())
}

fn provider_info(provider: Provider, path: String, check_sign_in: bool) -> ProviderInfo {
    if cfg!(test) && provider == Provider::Copilot && path.is_empty() { return ProviderInfo::default(); }
    let on_path = crate::env::resolve(provider.name(), "");
    let off_path = on_path.is_none() && path.is_empty();
    let found = on_path.or_else(|| crate::env::resolve(provider.name(), &format!("~/.local/bin/{}", provider.name())));
    let path_hint = found.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "Use PATH".into());
    let binary = if path.is_empty() { found.and_then(|p| std::path::absolute(p).ok()) } else { override_binary(&path) };
    let mut info = ProviderInfo { path, path_hint, ..Default::default() };
    let Some(binary) = binary else { return info };
    let Some((true, version)) = cli(&binary, &["--version"], CLI_TIMEOUT) else { return info };
    info.installed = true;
    match provider {
        Provider::Claude => {
            info.version = version.split_whitespace().next().unwrap_or("").into();
            if let Some((_, json)) = cli(&binary, &["auth", "status"], CLI_TIMEOUT) {
                let v: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
                info.signed_in = v["loggedIn"] == true;
                info.how = match v["authMethod"].as_str() {
                    Some("claude.ai") => "with your Claude plan".into(),
                    Some(m) => format!("with {m}"),
                    None => String::new(),
                };
            }
        }
        Provider::Codex => {
            info.version = version.split_whitespace().last().unwrap_or("").into();
            if let Some((ok, status)) = cli(&binary, &["login", "status"], CLI_TIMEOUT) {
                info.signed_in = ok && status.to_lowercase().contains("logged in");
                if info.signed_in {
                    info.how = if status.contains("ChatGPT") { "with ChatGPT" } else { "with an API key" }.into();
                }
            }
        }
        Provider::Copilot if !check_sign_in => {
            info.version = version;
            info.how = "Turn on Copilot to check sign-in".into();
        }
        Provider::Copilot => {
            info.version = version;
            match crate::copilot::check(&binary) {
                Ok(login) => {
                    info.signed_in = true;
                    info.how = format!("as {login}");
                }
                Err(error) => info.how = error,
            }
        }
        Provider::Agy => {
            info.version = version.split_whitespace().last().unwrap_or("").into();
            if let Some((ok, out)) = cli(&binary, &["models"], CLI_TIMEOUT) {
                let lower = out.to_lowercase();
                info.signed_in = ok && !lower.contains("please sign in");
                if info.signed_in {
                    info.how = "with your Antigravity account".into();
                }
            }
        }
    }
    info.binary = Some(binary);
    info.off_path = off_path;
    info
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum GitHubCli {
    Missing,
    SignedOut,
    Unknown,
    Ready,
}

pub(super) fn check_github() -> GitHubCli {
    let Some(gh) = crate::env::resolve("gh", "") else { return GitHubCli::Missing };
    match cli(&gh, &["auth", "status", "--hostname", "github.com"], CLI_TIMEOUT) {
        Some((true, _)) => GitHubCli::Ready,
        _ if cli(&gh, &["auth", "token", "--hostname", "github.com"], CLI_TIMEOUT).is_some_and(|(kept, _)| kept) => GitHubCli::Unknown,
        _ => GitHubCli::SignedOut,
    }
}

pub(super) fn install_command(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "curl -fsSL https://claude.ai/install.sh | bash",
        Provider::Codex => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        Provider::Agy => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        Provider::Copilot => "curl -fsSL https://gh.io/copilot-install | bash",
    }
}

#[derive(Clone)]
enum PathCheck {
    Editing,
    Checking(Arc<Mutex<Option<bool>>>),
    Invalid,
}

#[derive(Clone)]
struct PathEdit {
    draft: String,
    last_drawn: u64,
    check: PathCheck,
}

fn cli_path_id(provider: Provider) -> egui::Id {
    egui::Id::new(("provider-cli-path", provider.name()))
}

fn finish_cli_path_edits(ctx: &egui::Context, core: &Core) {
    let mut next: Option<Settings> = None;
    for (provider, _) in PROVIDERS {
        let id = cli_path_id(provider);
        let Some(mut edit) = ctx.data(|d| d.get_temp::<PathEdit>(id)) else { continue };
        let lost_focus = edit.last_drawn != ctx.cumulative_pass_nr() || !ctx.memory(|m| m.has_focus(id));
        match &edit.check {
            PathCheck::Editing if lost_focus => {
                let result = Arc::new(Mutex::new(None));
                edit.check = PathCheck::Checking(result.clone());
                let path = edit.draft.clone();
                ctx.request_repaint();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let binary = if path.is_empty() { crate::env::resolve(provider.name(), "") } else { override_binary(&path) };
                    let ok = binary.is_some_and(|p| cli(&p, &["--version"], CLI_TIMEOUT).is_some_and(|(ok, _)| ok));
                    *result.lock().unwrap() = Some(ok);
                    ctx.request_repaint();
                });
            }
            PathCheck::Checking(result) => {
                let Some(ok) = result.lock().unwrap().take() else { continue };
                if ok {
                    let next = next.get_or_insert_with(|| core.lock().settings.clone());
                    let prefs = next.prefs_mut(provider);
                    prefs.path = edit.draft;
                    ctx.data_mut(|d| d.remove::<PathEdit>(id));
                    continue;
                }
                edit.check = PathCheck::Invalid;
                ctx.request_repaint();
            }
            _ => continue,
        }
        ctx.data_mut(|d| d.insert_temp(id, edit));
    }
    if let Some(next) = next {
        core.save_settings(next);
        ctx.request_repaint();
    }
}

fn cli_path_field(ui: &mut Ui, provider: Provider, saved: &str, hint: &str) {
    ui.with_layout(Layout::top_down(Align::Max), |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        let id = cli_path_id(provider);
        let mut edit = ui.ctx().data(|d| d.get_temp::<PathEdit>(id)).unwrap_or_else(|| PathEdit {
            draft: saved.to_string(),
            last_drawn: 0,
            check: PathCheck::Editing,
        });
        let response = ui.add(text_field(egui::TextEdit::singleline(&mut edit.draft)).id(id).hint_text(hint.to_string()).desired_width(width));
        let response = response.on_hover_text(if edit.draft.is_empty() { hint } else { &edit.draft });
        if response.changed() || response.lost_focus() && matches!(edit.check, PathCheck::Invalid) {
            edit.check = PathCheck::Editing;
        }
        if edit.draft == saved {
            ui.ctx().data_mut(|d| d.remove::<PathEdit>(id));
            return;
        }
        let note = match edit.check {
            PathCheck::Editing => None,
            PathCheck::Checking(_) => Some(("Checking…", p().muted)),
            PathCheck::Invalid => Some(("Could not run the CLI with --version", p().bad)),
        };
        if let Some((note, color)) = note {
            ui.add(egui::Label::new(RichText::new(note).color(color)).wrap());
        }
        edit.last_drawn = ui.ctx().cumulative_pass_nr();
        ui.ctx().data_mut(|d| d.insert_temp(id, edit));
    });
}

fn provider_default(ui: &mut Ui, provider: Provider, what: &str, value: &mut String, usual: (String, String), options: &[(String, String)]) {
    let chosen = if value.is_empty() { usual.0 } else { value.clone() };
    let shown = options.iter().find(|(id, _)| *id == chosen).map_or(if value.is_empty() { usual.1 } else { chosen.clone() }, |(_, label)| label.clone());
    let name = format!("Default {what} for {}: {shown}", provider.short_label());
    drop_list(ui, &name, RichText::new(&shown).color(p().text), |ui| {
        for (id, label) in options {
            if menu_check(ui, label, *id == chosen).clicked() {
                *value = id.clone();
            }
        }
    });
}

fn hidden_models_row(ui: &mut Ui, next: &mut Settings, provider: Provider, models: &[(String, String)]) {
    let r = ui.cursor();
    ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
    let hidden = models.iter().filter(|(id, _)| next.hidden(provider, id)).count();
    let note = if hidden == 0 { String::new() } else { format!("{hidden} hidden") };
    let id = egui::Id::new(("provider-models", provider.name()));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let openness = disclosure_openness(ui.ctx(), id, open);
    ui.add_space(6.0);
    let (rect, row) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), Sense::click());
    row.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, format!("Models {note}")));
    ui.painter().rect_filled(rect.expand2(egui::vec2(8.0, 0.0)), 8, row_fill(ui, &row, false));
    if row.has_focus() {
        ui.painter().rect_stroke(rect.expand2(egui::vec2(8.0, 0.0)), 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let mut lead = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
    lead.spacing_mut().item_spacing.x = 6.0;
    lead.add(egui::Label::new(RichText::new("Models").color(p().text)).selectable(false));
    info(&mut lead, "Hides them from the model list only");
    lead.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let (caret, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
        disclosure_caret(ui, caret, openness, p().muted, 13.0);
        ui.add(egui::Label::new(RichText::new(&note).size(12.5).color(p().faint)).selectable(false));
    });
    ui.add_space(6.0);
    if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    disclosure_body(ui, id, open, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if models.is_empty() {
            quiet(ui, "No models yet", p().faint);
        }
        let list = egui::ScrollArea::vertical().id_salt(id.with("list")).max_height(MODEL_ROW * 7.5).auto_shrink([false, true]);
        list.show(ui, |ui| {
            for (model, name) in models {
                let off = next.hidden(provider, model);
                let last = !off && models.len() - hidden <= 1;
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), MODEL_ROW), Sense::hover());
                let mut line = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
                line.spacing_mut().item_spacing.x = 10.0;
                let tip = if last { "Keep at least one".to_string() } else { format!("{} {name}", if off { "Show" } else { "Hide" }) };
                if tip_icon_button(&mut line, if off { icon::EYE_SLASH } else { icon::EYE }, &tip, !last).clicked() {
                    next.hide_model(provider, model, !off);
                }
                line.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let ink = if off { p().faint } else { p().text };
                    let default = next.prefs(provider).model == *model;
                    ui.add(egui::Label::new(RichText::new(name).color(ink)).truncate().selectable(false));
                    if default {
                        ui.add(egui::Label::new(RichText::new("Default").size(12.5).color(p().faint)).selectable(false));
                    }
                });
            }
        });
        ui.add_space(8.0);
    });
}

pub(super) fn provider_index(provider: Provider) -> usize {
    PROVIDERS.iter().position(|(p, _)| *p == provider).unwrap_or(0)
}

fn auth_command(binary: &Path, args: &str) -> String {
    format!("'{}' {args}", binary.to_string_lossy().replace('\'', "'\\''"))
}

impl App {
    /// Also run once at launch, so the sidebar knows who is signed in.
    pub fn check_providers(&mut self, ctx: &egui::Context) {
        self.provider_checks(ctx);
    }

    /// Who was signed in at the last finished check; a running recheck keeps the previous answer.
    pub(super) fn signed_in(&mut self) -> [bool; Provider::ALL.len()] {
        let mut off_path = vec![];
        if let Some(slot) = &self.providers
            && let Some(all) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
        {
            for (provider, info) in Provider::ALL.into_iter().zip(all.iter_mut()) {
                if std::mem::take(&mut info.off_path)
                    && let Some(path) = info.binary.as_ref().and_then(|binary| binary.to_str())
                {
                    info.path = path.to_owned();
                    off_path.push((provider, path.to_owned()));
                }
            }
            self.signed_in = all.each_ref().map(|info| info.signed_in);
            self.core.set_signed_in(self.signed_in);
        }
        if !off_path.is_empty() {
            let mut settings = self.core.lock().settings.clone();
            for (provider, path) in off_path {
                let prefs = settings.prefs_mut(provider);
                if prefs.path.is_empty() {
                    prefs.path = path;
                }
            }
            self.core.save_settings(settings);
        }
        self.signed_in
    }

    pub(super) fn provider_found(&self, provider: Provider) -> Option<ProviderInfo> {
        let all = self.providers.as_ref()?.lock().unwrap_or_else(|e| e.into_inner());
        all.as_ref().map(|all| all[provider_index(provider)].clone())
    }

    pub(super) fn recheck_provider(&self, ctx: &egui::Context, provider: Provider) -> Option<Job<()>> {
        let slot = self.providers.clone()?;
        let (path, copilot) = {
            let st = self.core.lock();
            (st.settings.prefs(provider).path.clone(), checks_copilot(&st))
        };
        Some(spawn_job(ctx, move || {
            let found = provider_info(provider, path, copilot);
            if let Some(all) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                all[provider_index(provider)] = found;
            }
        }))
    }

    pub(super) fn recheck_providers(&mut self, ctx: &egui::Context) {
        let providers = self.provider_checks(ctx);
        let (paths, copilot) = {
            let st = self.core.lock();
            (Provider::ALL.map(|p| st.settings.prefs(p).path.clone()), checks_copilot(&st))
        };
        *providers.lock().unwrap_or_else(|e| e.into_inner()) = None;
        check_provider_paths(&providers, ctx, paths, copilot);
        if self.core.lock().settings.copilot.enabled { self.core.load_usage(Provider::ALL.map(|p| p == Provider::Copilot)); }
    }

    pub(super) fn launch_terminal_command(&mut self, command: String) {
        self.terminal_cmd = Some(command);
        self.show_settings = false;
        self.show_agents = false;
        (self.compare, self.captain_form) = (None, None);
        if self.show_terminal {
            self.open_terminal_drawer();
        } else {
            self.toggle_terminal();
        }
    }

    pub(super) fn start_provider_sign_in(&mut self, provider: Provider, binary: Option<&Path>, configured_path: &str) {
        let binary = binary.filter(|_| !configured_path.is_empty()).unwrap_or_else(|| Path::new(provider.name()));
        let args = match provider {
            Provider::Claude => "auth login",
            Provider::Codex | Provider::Agy | Provider::Copilot => "login",
        };
        self.recheck_on_terminal_exit = true;
        self.launch_terminal_command(auth_command(binary, args));
    }

    pub(super) fn start_provider_install(&mut self, provider: Provider) {
        self.recheck_on_terminal_exit = true;
        self.launch_terminal_command(install_command(provider).into());
    }

    pub(super) fn turn_on_found(&mut self, info: &[ProviderInfo; Provider::ALL.len()]) {
        let mut settings = {
            let st = self.core.lock();
            if !st.projects.is_empty() || !st.threads.is_empty() {
                return;
            }
            st.settings.clone()
        };
        let mut found = [false; Provider::ALL.len()];
        for (at, provider) in Provider::ALL.into_iter().enumerate() {
            if info[at].signed_in && !std::mem::replace(&mut self.turned_on[at], true) {
                found[at] = !std::mem::replace(&mut settings.prefs_mut(provider).enabled, true);
            }
        }
        if found.contains(&true) {
            self.core.save_settings(settings);
            self.core.load_usage(found);
        }
    }

    pub(super) fn open_providers(&mut self) {
        self.settings_search.clear();
        self.settings_tab = 1;
        self.show_settings = true;
    }

    fn provider_checks(&mut self, ctx: &egui::Context) -> ProviderChecks {
        self.providers.get_or_insert_with(|| {
            let slot = Arc::default();
            let (paths, copilot) = {
                let st = self.core.lock();
                (Provider::ALL.map(|p| st.settings.prefs(p).path.clone()), checks_copilot(&st))
            };
            check_provider_paths(&slot, ctx, paths, copilot);
            slot
        }).clone()
    }

    fn providers_page(&mut self, ui: &mut Ui) {
        let providers = self.provider_checks(ui.ctx());
        let ctx = ui.ctx();
        let hook = egui::Id::new("provider-cli-path-hook");
        if !ctx.data(|d| d.get_temp::<bool>(hook).unwrap_or(false)) {
            ctx.data_mut(|d| d.insert_temp(hook, true));
            let core = Arc::downgrade(&self.core);
            ctx.on_end_pass(
                "save provider CLI paths",
                Arc::new(move |ui| {
                    if let Some(core) = core.upgrade() {
                        finish_cli_path_edits(ui.ctx(), &core);
                    }
                }),
            );
        }

        let (saved, codex_models, agy_models) = {
            let st = self.core.lock();
            (st.settings.clone(), st.codex_models.clone(), st.agy_models.clone())
        };
        let mut next = saved.clone();
        section(ui, "Limits and fallback", |ui| {
            switch_setting(ui, true, "Auto-switch on limit", "Move to the next enabled provider in order when a limit hits. Honors pinned profiles and task routing.", &mut next.auto_switch, DEFAULTS.auto_switch);
            choice_setting(ui, false, "Change provider", "Auto only moves between your messages.", &mut next.auto_move, &DEFAULTS.auto_move, &[(AutoMove::Early, "Just before a limit"), (AutoMove::AtLimit, "Only once it's hit"), (AutoMove::Ask, "Ask me first")]);
            let overload_note = if next.overload_backup {
                "The next model down answers that turn, then your model returns."
            } else {
                "Waits and retries the same model for up to 5 minutes."
            };
            choice_setting(ui, false, "When overloaded", overload_note, &mut next.overload_backup, &DEFAULTS.overload_backup, &[(false, "Wait and try again"), (true, "Use a backup model")]);
            choice_setting(ui, false, "Plan usage warning", "", &mut next.usage_warn, &DEFAULTS.usage_warn, &[(0, "Off"), (75, "25% left"), (90, "10% left")]);
            choice_setting(ui, false, "Plan limits show", "", &mut next.limits_used, &DEFAULTS.limits_used, &[(false, "What's left"), (true, "What's used")]);
            switch_setting(ui, false, "Sidebar usage button", "", &mut next.sidebar_usage, DEFAULTS.sidebar_usage);
        });

        let checks = providers.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let needs_refresh = checks.as_ref().is_some_and(|info| {
            info[0].path != saved.claude.path || info[1].path != saved.codex.path || info[2].path != saved.agy.path || info[3].path != saved.copilot.path
        });

        ui.add_space(24.0);
        let mut check_again = false;
        ui.horizontal(|ui| {
            settings_label(ui, "Providers");
            info(ui, "Drag to set priority order. Auto and auto-switch follow this order.");
            let usual = DEFAULTS.normalized_order();
            if reset_arrow(ui, "provider order", next.normalized_order() != usual || !next.auto_skip.is_empty()) {
                (next.provider_order, next.auto_skip) = (usual, vec![]);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let busy = checks.is_none();
                let word = RichText::new(if busy { "Checking…" } else { "Check again" }).size(12.5).color(p().muted);
                let button = egui::Button::new((ico(icon::ARROW_CLOCKWISE).size(13.0).color(p().muted), word)).frame_when_inactive(false).corner_radius(8).min_size(egui::vec2(0.0, 28.0));
                check_again = turning(ui, icon::ARROW_CLOCKWISE, true, busy, |ui| ui.add_enabled(!busy, button)).on_hover_text("Re-check CLI versions and sign-in status").clicked();
            });
        });
        ui.add_space(8.0);

        let (mut sign, mut asked) = (None, None);
        let order = next.normalized_order();
        let enabled_count = order.iter().filter(|&&p| next.prefs(p).enabled).count();
        let drag_id = egui::Id::new("provider-order-grab");
        let lifted_id = drag_id.with("lifted");
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let dragging = order.iter().copied().find(|&provider| ui.ctx().is_being_dragged(provider_handle(provider)));
        let mut lifted = ui.data(|d| d.get_temp::<Provider>(lifted_id));
        if let Some(provider) = dragging {
            lifted = Some(provider);
            let handle = provider_handle(provider);
            if ui.ctx().drag_started_id() == Some(handle)
                && let Some(response) = ui.ctx().read_response(handle)
                && let Some(press) = ui.input(|i| i.pointer.press_origin())
            {
                ui.data_mut(|d| d.insert_temp(drag_id, press.y - response.rect.top()));
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let grab = ui.data(|d| d.get_temp::<f32>(drag_id)).unwrap_or(PROVIDER_ROW_HEIGHT / 2.0);
        let mut centers = Vec::with_capacity(order.len());
        let mut key_move = None;
        let layout_id = egui::Id::new("provider-order-layout");

        settings_rows(ui, |ui| {
            let origin = ui.cursor().top();
            let in_auto = next.auto_providers();
            for (position, &provider) in order.iter().enumerate() {
                let bounds = ui.available_rect_before_wrap();
                let slot = bounds.top() - origin;
                centers.push(bounds.top() + PROVIDER_ROW_HEIGHT / 2.0);
                let handle = provider_handle(provider);
                let held = pointer.filter(|_| dragging == Some(provider)).map(|pos| pos.y - origin - grab);
                let duration = if held.is_some() { 0.0 } else { ui.style().animation_time };
                let target = held.unwrap_or(slot);
                let animated = ui.ctx().animate_value_with_time(layout_id.with(provider.name()), target, duration);
                let shown = if duration == 0.0 { target } else { animated };
                let offset = egui::vec2(0.0, shown - slot);
                let floating = lifted == Some(provider) && (held.is_some() || offset.y.abs() > 0.5);
                if lifted == Some(provider) && !floating {
                    lifted = None;
                }
                let mut builder = egui::UiBuilder::new().id(handle.with("row")).max_rect(bounds.translate(offset));
                if floating {
                    builder = builder.layer_id(egui::LayerId::new(egui::Order::Tooltip, handle.with("floating")));
                }
                let mut row = ui.new_child(builder);
                if position > 0 && !floating {
                    row.painter().hline(bounds.x_range(), origin + shown, Stroke::new(1.0, p().line));
                }
                let surface = floating.then(|| row.painter().add(egui::Shape::Noop));
                let rank = in_auto.iter().position(|&p| p == provider).map(|i| i + 1);
                let (moved_by_key, cmd, ask) = self.provider_row(&mut row, &mut next, provider, position, order.len(), enabled_count, rank, floating, checks.as_ref(), &codex_models, &agy_models);
                if let Some(surface) = surface {
                    row.painter().set(surface, egui::Shape::rect_filled(row.min_rect(), 8, p().page));
                }
                ui.advance_cursor_after_rect(row.min_rect().translate(-offset));
                if moved_by_key.is_some() {
                    key_move = moved_by_key;
                }
                if cmd.is_some() {
                    sign = cmd;
                }
                if ask.is_some() {
                    asked = ask;
                }
            }
        });
        ui.data_mut(|d| {
            if let Some(provider) = lifted {
                d.insert_temp(lifted_id, provider);
            } else {
                d.remove::<Provider>(lifted_id);
            }
        });

        if let Some((from, to)) = key_move {
            let mut reordered = order;
            reordered.swap(from, to);
            next.provider_order = reordered;
        } else if let (Some(dragged), Some(pointer)) = (dragging, pointer)
            && let Some(from) = order.iter().position(|&provider| provider == dragged)
        {
            let crossed = centers.iter().enumerate().filter_map(|(i, &center)| {
                ((i < from && pointer.y < center) || (i > from && pointer.y > center)).then_some(i)
            });
            if let Some(to) = crossed.max_by_key(|i| i.abs_diff(from)) {
                let mut reordered = order;
                reordered.remove(from);
                reordered.insert(to, dragged);
                next.provider_order = reordered;
                ui.ctx().request_repaint();
            }
        }

        if next != saved {
            let enabled = next.copilot.enabled && !saved.copilot.enabled;
            self.core.merge_settings(&saved, next);
            if enabled { self.recheck_providers(&ui.ctx().clone()); }
        }
        if let Some(command) = sign {
            self.recheck_on_terminal_exit = true;
            self.launch_terminal_command(command);
        }
        if let Some(ask) = asked {
            self.answer_updates(ask);
        }
        if needs_refresh || check_again || self.programs.looked.is_none() {
            self.look_for_updates();
        }
        if needs_refresh || check_again {
            self.recheck_providers(ui.ctx());
        }
        if (saved.codex.enabled || saved.agy.enabled) && (!self.models_requested || check_again) {
            self.models_requested = false;
            self.load_listed_models();
        }
    }

    fn load_listed_models(&mut self) {
        if std::mem::replace(&mut self.models_requested, true) {
            return;
        }
        let (codex, agy) = {
            let st = self.core.lock();
            (st.settings.codex.enabled && st.codex_models.is_empty(), st.settings.agy.enabled && st.agy_models.is_empty())
        };
        if codex {
            crate::codex::load_models(&self.core);
        }
        if agy {
            crate::agy::load_models(&self.core);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn provider_row(
        &self,
        ui: &mut Ui,
        next: &mut Settings,
        provider: Provider,
        position: usize,
        total: usize,
        enabled_count: usize,
        auto_rank: Option<usize>,
        being_dragged: bool,
        info: Option<&[ProviderInfo; Provider::ALL.len()]>,
        codex_models: &[(String, String)],
        agy_models: &[(String, String)],
    ) -> (Option<(usize, usize)>, Option<String>, Option<updates::Ask>) {
        let index = provider_index(provider);
        let name = PROVIDERS[index].1;
        let fold_id = egui::Id::new(("provider-fold", provider.name()));
        let mut fold = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), fold_id, false);
        let open = fold.is_open();
        let openness = fold.openness(ui.ctx());

        let mut enabled = next.prefs(provider).enabled;
        let prefs_path = next.prefs(provider).path.clone();
        let status = info.map(|i| &i[index]).filter(|i| i.path == prefs_path);
        let (dot_color, short_status) = match status {
            None => (None, "Checking…".to_string()),
            Some(x) if !x.installed && !x.path.is_empty() => (Some(p().bad), "CLI path invalid".into()),
            Some(x) if !x.installed => (Some(p().faint), "Not installed".into()),
            Some(x) if provider == Provider::Copilot && !enabled => (Some(p().faint), format!("Off · {}", x.version)),
            Some(x) if x.signed_in => (Some(p().good), format!("Signed in · {}", x.version)),
            Some(x) => (Some(p().warn), format!("Signed out · {}", x.version)),
        };
        let newer = enabled && self.program_update(provider);
        let short_status = if newer { format!("{short_status} · Update available") } else { short_status };

        let (row_rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), PROVIDER_ROW_HEIGHT), Sense::hover());
        let handle_rect = egui::Rect::from_min_size(row_rect.min, egui::vec2(26.0, row_rect.height()));
        let handle = provider_handle(provider);
        let handle_resp = ui.interact(handle_rect, handle, Sense::click_and_drag());
        handle_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Reorder {name}")));
        let mut key_move = None;
        if handle_resp.has_focus() {
            ui.memory_mut(|memory| memory.set_focus_lock_filter(handle, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
            if position > 0 && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                key_move = Some((position, position - 1));
            } else if position + 1 < total && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                key_move = Some((position, position + 1));
            }
        }

        let controls_w = if enabled { 164.0 } else { 82.0 };
        let body_rect = egui::Rect::from_min_max(
            egui::pos2(handle_rect.right(), row_rect.top()),
            egui::pos2((row_rect.right() - controls_w).max(handle_rect.right() + 40.0), row_rect.bottom()),
        );
        let controls_rect = egui::Rect::from_min_max(egui::pos2(body_rect.right(), row_rect.top()), row_rect.right_top() + egui::vec2(0.0, row_rect.height()));
        let body_resp = ui.interact(body_rect, ui.id().with(("prov-body", provider.name())), Sense::click());
        body_resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, name));

        let hover_bg = if being_dragged {
            p().tint
        } else {
            row_fill(ui, &body_resp, open)
        };
        let card_rect = row_rect.expand2(egui::vec2(8.0, -4.0));
        ui.painter().rect_filled(card_rect, 8, hover_bg);
        if being_dragged {
            ui.painter().rect_stroke(card_rect, 8, Stroke::new(1.5, p().accent), egui::StrokeKind::Inside);
        } else if body_resp.has_focus() {
            ui.painter().rect_stroke(card_rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }
        if handle_resp.has_focus() {
            ui.painter().rect_stroke(handle_rect.shrink2(egui::vec2(2.0, 8.0)), 6, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
        }

        let grip_color = if being_dragged || handle_resp.hovered() { p().text } else { p().faint };
        let grip = ui.painter().layout_no_wrap(icon::DOTS_SIX_VERTICAL.into(), crate::theme::icon_font(14.0), grip_color);
        ui.painter().galley(
            egui::pos2(handle_rect.center().x - grip.size().x / 2.0, handle_rect.center().y - grip.mesh_bounds.center().y),
            grip,
            grip_color,
        );
        handle_resp
            .on_hover_cursor(if being_dragged { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab })
            .on_hover_text("Drag to reorder (or focus and press Up/Down)");

        let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body_rect.shrink2(egui::vec2(4.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
        body_ui.spacing_mut().item_spacing.x = 10.0;
        body_ui.label(RichText::new(format!("{}", position + 1)).font(mono(12.0)).color(p().faint));
        body_ui.add(provider_logo(provider, 20.0));
        body_ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(9.0);
            let ink = if enabled { p().text } else { p().faint };
            ui.add(egui::Label::new(RichText::new(name).font(medium(13.5)).color(ink)).truncate().selectable(false));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(dot_c) = dot_color {
                    let (d, _) = ui.allocate_exact_size(egui::vec2(8.0, 14.0), Sense::hover());
                    ui.painter().circle_filled(d.center(), 3.2, dot_c);
                } else {
                    loading_spinner(ui, 11.0);
                }
                ui.add(egui::Label::new(RichText::new(&short_status).size(11.5).color(p().faint)).truncate().selectable(false));
            });
        });

        let mut toggle_expand = body_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
        let mut ctrl_ui = ui.new_child(egui::UiBuilder::new().max_rect(controls_rect).layout(Layout::right_to_left(Align::Center)));
        ctrl_ui.spacing_mut().item_spacing.x = 10.0;
        let chevron_resp = ctrl_ui.allocate_exact_size(egui::vec2(24.0, 28.0), Sense::click()).1;
        let glyph = ctrl_ui.painter().layout_no_wrap(icon::CARET_RIGHT.into(), crate::theme::icon_font(12.0), if chevron_resp.hovered() { p().text } else { p().faint });
        let turned = egui::epaint::TextShape::new(chevron_resp.rect.center() - glyph.size() / 2.0, glyph, if chevron_resp.hovered() { p().text } else { p().faint })
            .with_angle_and_anchor(openness * std::f32::consts::FRAC_PI_2, egui::Align2::CENTER_CENTER);
        ctrl_ui.painter().add(turned);
        chevron_resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, format!("{name} details")));
        toggle_expand |= chevron_resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if open { "Collapse" } else { "Expand" }).clicked();

        let can_disable = enabled_count > usize::from(enabled) || !enabled;
        let sw_resp = ctrl_ui
            .add_enabled_ui(can_disable, |ui| {
                if !can_disable {
                    ui.multiply_opacity(0.45);
                }
                switch(ui, &format!("Enable {name}"), &mut enabled);
            })
            .response;
        sw_resp.on_disabled_hover_text("At least one provider must stay enabled");
        next.prefs_mut(provider).enabled = enabled;

        if enabled {
            let mut in_auto = auto_rank.is_some();
            let auto_label = match auto_rank {
                Some(r) => format!("Auto #{r}"),
                None => "Auto off".into(),
            };
            let tip = match auto_rank {
                Some(r) => format!("Included in Auto (choice #{r}). Click to exclude."),
                None => "Excluded from Auto. Click to allow Auto to pick it.".into(),
            };
            if pill_toggle(&mut ctrl_ui, &auto_label, &mut in_auto, &tip) {
                next.auto_skip.retain(|&p| p != provider);
                if !in_auto {
                    next.auto_skip.push(provider);
                }
            }
        }

        if toggle_expand {
            fold.set_open(!open);
            fold.store(ui.ctx());
        }

        let mut sign = None;
        let mut ask = None;
        fold.show_body_unindented(ui, |ui| {
            let detail_note = match status {
                None => "Checking CLI…".into(),
                Some(x) if !x.installed && !x.path.is_empty() => "Could not run the configured CLI".into(),
                Some(x) if !x.installed => format!("Install the {} CLI to use it", provider.name()),
                Some(x) if x.signed_in => format!("Signed in {} · {}", x.how, x.version),
                Some(x) if provider == Provider::Copilot => x.how.clone(),
                Some(x) => format!("Not signed in · {}", x.version),
            };
            let listed = |models: &[(&str, &str)]| models.iter().map(|&(id, name)| (id.to_string(), name.to_string())).collect::<Vec<_>>();
            let models = match provider {
                Provider::Claude => listed(CLAUDE_MODELS),
                Provider::Codex => codex_models.to_vec(),
                Provider::Agy if agy_models.is_empty() => listed(AGY_MODELS),
                Provider::Agy => agy_models.to_vec(),
                Provider::Copilot => crate::copilot::models(&self.core.lock()),
            };

            ui.push_id(provider.name(), |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(28.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let prefs = next.prefs_mut(provider);
                        let program = self.core.program(provider).filter(|_| enabled);
                        if let Some(program) = &program {
                            let stage = self.core.program_stage(provider);
                            let note = match stage {
                                Some(Stage::Failed) => "The last update did not finish".into(),
                                _ if newer || program.newest.is_none() => updates::by_hand(&program.how).unwrap_or_default(),
                                _ => String::new(),
                            };
                            setting(ui, true, |ui| label_with_note(ui, "Version", &note), |ui| {
                                if stage == Some(Stage::Updating) {
                                    ui.add_enabled(false, secondary_button("Updating…"));
                                } else if self.update_waits(provider) {
                                    ui.add_enabled(false, secondary_button("Waiting…")).on_disabled_hover_text(format!("Waits until {} is idle", provider.spoken()));
                                } else if newer {
                                    if ui.add(secondary_button("See updates")).clicked() {
                                        ask = Some(updates::Ask::See);
                                    }
                                } else if program.newest.is_none() && program.can_update() && ui.add(secondary_button("Update")).clicked() {
                                    ask = Some(updates::Ask::Update(provider));
                                }
                                quiet(ui, &program.version, p().muted);
                            });
                        }
                        setting(
                            ui,
                            program.is_none(),
                            |ui| label_with_note(ui, "Account", &detail_note),
                            |ui| {
                                if let Some(status) = status
                                    && let Some(binary) = &status.binary
                                {
                                    let (login, logout) = match provider {
                                        Provider::Claude => ("auth login", "auth logout"),
                                        Provider::Codex | Provider::Agy | Provider::Copilot => ("login", "logout"),
                                    };
                                    let args = if status.signed_in {
                                        let button = ui.button("Sign out");
                                        egui::Popup::menu(&button)
                                            .show(|ui| {
                                                menu_list(ui);
                                                menu_heading(ui, &format!("Sign out of {name}?"));
                                                menu_item(ui, icon::SIGN_OUT, "Sign out", "", p().bad).clicked()
                                            })
                                            .is_some_and(|response| response.inner)
                                            .then_some(logout)
                                    } else {
                                        ui.add(secondary_button("Sign in"))
                                            .on_hover_text("Runs the provider's own sign-in in the terminal")
                                            .clicked()
                                            .then_some(login)
                                    };
                                    if let Some(args) = args {
                                        let binary = if status.path.is_empty() { Path::new(provider.name()) } else { binary };
                                        sign = Some(auth_command(binary, args));
                                    }
                                } else {
                                    quiet(ui, &detail_note, p().faint);
                                }
                            },
                        );
                        let mut reset = false;
                        setting(
                            ui,
                            false,
                            |ui| reset = reset_label(ui, "CLI path", "", !prefs.path.is_empty()),
                            |ui| {
                                cli_path_field(ui, provider, &prefs.path, info.map_or("Use PATH", |info| &info[index].path_hint));
                            },
                        );
                        if reset {
                            ui.data_mut(|d| d.remove::<PathEdit>(cli_path_id(provider)));
                            prefs.path.clear();
                        }
                        let (changed, mut reset) = (!prefs.model.is_empty(), false);
                        setting(
                            ui,
                            false,
                            |ui| reset = reset_label(ui, "Default model", "", changed),
                            |ui| {
                                let usual = {
                                    let st = self.core.lock();
                                    let id = crate::core::usual_model(&st, provider);
                                    (id.clone(), crate::core::picked_name(&st, provider, &id))
                                };
                                provider_default(ui, provider, "model", &mut prefs.model, usual, &models);
                            },
                        );
                        if reset {
                            prefs.model.clear();
                        }
                        hidden_models_row(ui, next, provider, &models);
                        let prefs = next.prefs_mut(provider);
                        let listed = self.core.lock().efforts(provider, &prefs.model);
                        if !listed.is_empty() {
                            let (changed, mut reset) = (!prefs.effort.is_empty(), false);
                            setting(
                                ui,
                                false,
                                |ui| reset = reset_label(ui, "Default effort", "", changed),
                                |ui| {
                                    let usual = {
                                        let st = self.core.lock();
                                        let model = if prefs.model.is_empty() { crate::core::usual_model(&st, provider) } else { prefs.model.clone() };
                                        st.fit_effort(provider, &model, "")
                                    };
                                    let efforts: Vec<_> = listed.iter().map(|effort| (effort.clone(), effort_label(effort))).collect();
                                    provider_default(ui, provider, "effort", &mut prefs.effort, (usual.clone(), effort_label(&usual)), &efforts);
                                },
                            );
                            if reset {
                                prefs.effort.clear();
                            }
                        }
                        if provider == Provider::Copilot {
                            let (account, error) = {
                                let st = self.core.lock();
                                (st.copilot.as_ref().map(|q| q.login.clone()), st.copilot_error.clone())
                            };
                            if account.is_none() && !error.is_empty() {
                                ui.add_space(8.0);
                                ui.label(RichText::new(&error).color(p().bad));
                                ui.add_space(8.0);
                            }
                            if let Some(login) = account {
                                let was = next.copilot_unattended.as_ref() == Some(&login);
                                let mut on = was;
                                let note = format!("Agents, reviews and scheduled runs keep using Copilot when the allowance is low, used up or not reported. GitHub may bill {login} for it. {error}");
                                switch_setting(ui, false, "Unattended use", note.trim_end(), &mut on, false);
                                if on != was {
                                    next.copilot_unattended = on.then_some(login);
                                }
                            }
                        }
                    });
                });
                ui.add_space(6.0);
            });
        });

        (key_move, sign, ask)
    }

    fn notification_settings(&mut self, ui: &mut Ui, next: &mut crate::state::Settings) {
        let (mut preview, mut hear, mut pick, mut test) = (false, false, false, false);
        let picking = self.sound_job.is_some();
        section(ui, "Notifications", |ui| {
            switch_setting(ui, true, "Notify me", "", &mut next.notify, DEFAULTS.notify);
            if next.notify && crate::mac::notifications_denied() {
                let r = ui.cursor();
                ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(ico(icon::WARNING).color(p().warn));
                    ui.label(RichText::new("macOS notifications are off for Leo Code.").size(12.5).color(p().text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Open System Settings").clicked() {
                            std::thread::spawn(|| {
                                let _ = Command::new("open").arg("x-apple.systempreferences:com.apple.preference.notifications").status();
                            });
                        }
                    });
                });
                ui.add_space(10.0);
            }
            ui.add_enabled_ui(next.notify, |ui| {
                if !next.notify {
                    ui.multiply_opacity(0.45);
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                let events = |s: &crate::state::Settings| (s.notify_finished, s.notify_approval, s.notify_failed);
                let (changed, mut reset) = (events(next) != events(&DEFAULTS), false);
                setting_choice(
                    ui,
                    false,
                    |ui| reset = reset_label(ui, "Notify when", "", changed),
                    |ui| {
                        let events = [
                            ("Finishes", &mut next.notify_finished, "Turn ended with a reply ready"),
                            ("Needs approval", &mut next.notify_approval, "Agent paused to ask a question or for approval"),
                            ("Agent fails", &mut next.notify_failed, "Error, crash, or limit with no fallback"),
                        ];
                        let on: Vec<&str> = events.iter().filter(|(_, on, _)| **on).map(|(label, ..)| *label).collect();
                        let said = match on.len() {
                            0 => "Nothing".into(),
                            3 => "Anything happens".into(),
                            _ => on.join(", "),
                        };
                        ui.spacing_mut().interact_size.x = 210.0;
                        let button = drop_button(ui, "Notify when", (egui::AtomExt::atom_shrink(RichText::new(said).size(13.0).color(p().text), true), egui::Atom::grow()));
                        self.hot.insert("notify-when", button.rect);
                        egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                            menu_list(ui);
                            for (label, on, about) in events {
                                if menu_check(ui, label, *on).on_hover_text(about).clicked() {
                                    *on = !*on;
                                }
                            }
                        });
                    },
                );
                if reset {
                    (next.notify_finished, next.notify_approval, next.notify_failed) = events(&DEFAULTS);
                }
                switch_setting(ui, false, "Play sound", "", &mut next.notify_sound, DEFAULTS.notify_sound);
                let (changed, mut reset) = (next.sound_name != DEFAULTS.sound_name, false);
                setting_choice(
                    ui,
                    false,
                    |ui| reset = reset_label(ui, "Sound", "", changed),
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let options: Vec<(String, String)> = sound_choices(next).into_iter().map(|(id, label)| (id.to_string(), shortened(label))).collect();
                            let options: Vec<(String, &str)> = options.iter().map(|(id, label)| (id.clone(), label.as_str())).collect();
                            hear = choice(ui, "Sound", &mut next.sound_name, &options);
                            pick = if next.sound_file.is_empty() {
                                ui.add_enabled(!picking, egui::Button::new("Choose file…")).clicked()
                            } else {
                                tip_icon_button(ui, icon::FOLDER_OPEN, &format!("Choose another file. Now: {}", next.sound_file), !picking).clicked()
                            };
                            preview = tip_icon_button(ui, icon::SPEAKER_HIGH, "Preview sound", true).clicked();
                        });
                    },
                );
                if reset {
                    next.sound_name = DEFAULTS.sound_name.clone();
                }
                let (changed, mut reset) = (next.sound_volume != DEFAULTS.sound_volume, false);
                setting_choice(
                    ui,
                    false,
                    |ui| reset = reset_label(ui, "Volume", "", changed),
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.label(ico(icon::SPEAKER_LOW).color(p().muted));
                            hear |= volume_slider(ui, &mut next.sound_volume);
                            ui.label(ico(icon::SPEAKER_HIGH).color(p().muted));
                        });
                    },
                );
                if reset {
                    next.sound_volume = DEFAULTS.sound_volume;
                }
                setting(ui, false, |ui| label_with_note(ui, "Try it", ""), |ui| test = ui.button("Test").clicked());
            });
            switch_setting(ui, false, "Quiet my phone while I use Leo here", "", &mut next.phone_quiet, DEFAULTS.phone_quiet);
        });
        if preview {
            self.toast(format!("Sound preview: {}", sound_label(next)));
        }
        let denied = test && crate::mac::notifications_denied();
        if denied {
            self.toast_as(Tone::Warn, "macOS notifications are off for Leo Code.");
        } else if test {
            notify(Some(crate::mac::TEST_ALERT), "Test alert", "This is how alerts look");
        }
        if preview || hear || test && !denied && next.notify_sound {
            play_sound(next, self.core.store.dir());
        }
        if pick
            && let Some(path) = rfd::FileDialog::new().set_title("Choose a sound").add_filter("Sounds", &SOUND_TYPES).pick_file()
        {
            let core = self.core.clone();
            self.sound_job = Some(spawn_job(ui.ctx(), move || import_sound(&core.store, &path)));
        }
    }

    fn typography(&mut self, ui: &mut Ui, next: &mut crate::state::Settings) {
        let fonts = |offered: &[(&str, &'static str)]| offered.iter().map(|&(key, label)| (key.to_string(), label)).collect::<Vec<_>>();
        let chat_sizes: Vec<(f32, String)> = crate::remote::settings::with_current(&crate::theme::CHAT_SIZES, next.transcript_size, |size| format!("{size} px"));
        let chat_sizes: Vec<(f32, &str)> = chat_sizes.iter().map(|(size, label)| (*size, label.as_str())).collect();
        let code_sizes = crate::theme::CODE_SIZES.map(|size| (size, format!("{size} px")));
        let code_sizes: Vec<(f32, &str)> = code_sizes.iter().map(|(size, label)| (*size, label.as_str())).collect();
        section(ui, "Typography", |ui| {
            let (changed, mut reset) = (next.interface_font != DEFAULTS.interface_font, false);
            setting_choice(
                ui,
                true,
                |ui| reset = override_lead(ui, "Interface font", changed, |ui| quiet(ui, "Everything outside code and the terminal", p().faint)),
                |ui| {
                    choice(ui, "Interface font", &mut next.interface_font, &fonts(&crate::theme::INTERFACE_FONTS));
                },
            );
            if reset {
                next.interface_font = DEFAULTS.interface_font.clone();
            }

            let chat = |s: &crate::state::Settings| (s.transcript_font.clone(), s.transcript_size);
            let (changed, mut reset) = (chat(next) != chat(&DEFAULTS), false);
            setting_choice(
                ui,
                false,
                |ui| reset = override_lead(ui, "Chat text", changed, |ui| quiet(ui, "Messages, replies and the box you type in", p().faint)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    choice(ui, "Chat font", &mut next.transcript_font, &fonts(&TRANSCRIPT_FONTS));
                    choice(ui, "Chat text size", &mut next.transcript_size, &chat_sizes);
                },
            );
            if reset {
                (next.transcript_font, next.transcript_size) = chat(&DEFAULTS);
            }
            sample(ui, |ui| {
                let (words, mark) = (egui::TextFormat::simple(voice(15.5), p().text), |color| egui::TextFormat::simple(voice(15.5), color));
                let mut line = egui::text::LayoutJob { wrap: egui::text::TextWrapping::wrap_at_width(ui.available_width()), ..Default::default() };
                for (text, format) in [
                    ("Ask Leo to refactor ", words.clone()),
                    ("@src/greeting.rs", mark(p().link)),
                    (", run ", words.clone()),
                    ("/review", mark(p().link)),
                    (", then open a pull request.", words),
                ] {
                    line.append(text, 0.0, format);
                }
                ui.label(line);
            });

            let code = |s: &crate::state::Settings| (s.code_font.clone(), crate::theme::code_points(&s.code_size));
            let (changed, mut reset) = (code(next) != code(&DEFAULTS), false);
            setting_choice(
                ui,
                false,
                |ui| reset = override_lead(ui, "Code and terminal", changed, |ui| quiet(ui, "Code blocks, diffs, open files and the terminal", p().faint)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    choice(ui, "Code font", &mut next.code_font, &fonts(&crate::theme::CODE_FONTS));
                    let mut size = crate::theme::code_points(&next.code_size);
                    if choice(ui, "Code text size", &mut size, &code_sizes) {
                        next.code_size = size.to_string();
                    }
                },
            );
            if reset {
                (next.code_font, next.code_size) = (DEFAULTS.code_font.clone(), DEFAULTS.code_size.clone());
            }
            sample(ui, |ui| {
                let (added, removed) = p().change_colors(next.diff_blue);
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(RichText::new("src/greeting.rs").font(mono(13.0)).color(p().text));
                    ui.label(RichText::new("+1").font(mono(13.0)).color(added));
                    ui.label(RichText::new("−1").font(mono(13.0)).color(removed));
                });
                for (line, color) in [("-    format!(\"Hi {name}\")", removed), ("+    format!(\"Hello, {name}!\")", added)] {
                    let slot = ui.painter().add(egui::Shape::Noop);
                    let drawn = ui.add(egui::Label::new(RichText::new(line).font(mono(13.0)).color(p().text)).truncate());
                    let band = egui::Rect::from_x_y_ranges(ui.max_rect().x_range().expand(6.0), drawn.rect.y_range().expand(2.0));
                    ui.painter().set(slot, egui::Shape::rect_filled(band, 4, color.gamma_multiply(0.14)));
                }
                ui.add_space(6.0);
                let mut line = egui::text::LayoutJob::default();
                for (text, color) in [("$ ", p().faint), ("cargo test", p().text)] {
                    line.append(text, 0.0, egui::TextFormat::simple(mono(13.0), color));
                }
                ui.label(line);
                ui.label(RichText::new("test result: ok. 12 passed").font(mono(13.0)).color(p().muted));
            });

            let (changed, mut reset) = (next.diff_wrap != DEFAULTS.diff_wrap, false);
            setting(ui, false, |ui| reset = override_lead(ui, "Word wrap", changed, |ui| quiet(ui, "Long lines in diffs and open files", p().faint)), |ui| {
                switch(ui, "Word wrap", &mut next.diff_wrap);
            });
            if reset {
                next.diff_wrap = DEFAULTS.diff_wrap;
            }
        });
    }

    fn appearance_page(&mut self, ui: &mut Ui) {
        let saved = self.core.lock().settings.clone();
        let mut next = saved.clone();
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            settings_label(ui, "Theme");
            if reset_arrow(ui, "Theme", next.theme != DEFAULTS.theme) {
                next.theme = DEFAULTS.theme.clone();
            }
        });
        ui.add_space(8.0);
        settings_rows(ui, |ui| {
            ui.add_space(14.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(14.0, 14.0);
                for (value, label) in [("system", "System"), ("light", "Light"), ("dark", "Dark")] {
                    let response = pick_card(ui, label, saved.theme == value, egui::vec2(168.0, 102.0), |ui, rect| {
                        if value == "system" {
                            let middle = rect.center().x;
                            let left = ui.painter().with_clip_rect(rect.with_max_x(middle).intersect(ui.clip_rect()));
                            scheme_preview(&left, rect, crate::theme::palette(false));
                            let right = ui.painter().with_clip_rect(rect.with_min_x(middle).intersect(ui.clip_rect()));
                            scheme_preview(&right, rect, crate::theme::palette(true));
                        } else {
                            scheme_preview(ui.painter(), rect, crate::theme::palette(value == "light"));
                        }
                    });
                    if response.clicked() {
                        next.theme = value.to_string();
                    }
                }
            });
            ui.add_space(14.0);
            let (changed, mut reset) = (crate::theme::accent_id(&next.accent) != crate::theme::accent_id(&DEFAULTS.accent), false);
            setting(
                ui,
                false,
                |ui| reset = reset_label(ui, "Accent color", "", changed),
                |ui| {
                    if let Some(id) = accent_swatches(ui, &next.accent) {
                        next.accent = id.to_string();
                    }
                },
            );
            if reset {
                next.accent = DEFAULTS.accent.clone();
            }
            let r = ui.cursor();
            ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
            ui.add_space(12.0);
            if reset_label(ui, "Background", "", saved.background != DEFAULTS.background) {
                next.background = DEFAULTS.background.clone();
            }
            ui.add_space(10.0);
            let gap = 12.0;
            let cols = if ui.available_width() < 420.0 { 2 } else { 3 };
            let card_w = ((ui.available_width() - gap * (cols - 1) as f32) / cols as f32).max(96.0);
            let card_h = (card_w * 4.0 / 7.0).round();
            let current_scene = super::sky::scene(&saved.background);
            for row_scenes in super::sky::SCENES.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for &(value, label) in row_scenes {
                        let response = pick_card(ui, label, current_scene == value, egui::vec2(card_w, card_h), |ui, rect| {
                            super::sky::thumbnail(ui, rect, value);
                        });
                        if response.clicked() {
                            next.background = value.to_string();
                        }
                    }
                });
                ui.add_space(12.0);
            }
            let mut strength = super::sky::strength(&saved.background_strength).to_string();
            let scene_on = current_scene != "none";
            ui.add_enabled_ui(scene_on, |ui| {
                if !scene_on {
                    ui.multiply_opacity(0.45);
                }
                let options = super::sky::STRENGTHS.map(|(id, label)| (id.to_string(), label));
                let before = strength.clone();
                choice_setting(ui, false, "Background strength", "", &mut strength, &DEFAULTS.background_strength, &options);
                if strength != before {
                    next.background_strength = strength;
                }
            });
        });
        self.typography(ui, &mut next);
        section(ui, "Interface", |ui| {
            let (changed, mut reset) = (next.ui_zoom != DEFAULTS.ui_zoom, false);
            setting_choice(ui, true, |ui| reset = override_lead(ui, "Everything", changed, |ui| quiet(ui, "Sidebar, panels and chat together", p().faint)), |ui| zoom_slider(ui, &mut next.ui_zoom));
            if reset {
                next.ui_zoom = DEFAULTS.ui_zoom;
            }
            choice_setting(ui, false, "Sidebar rows", "", &mut next.compact_sidebar, &DEFAULTS.compact_sidebar, &[(false, "Comfortable"), (true, "Compact")]);
            choice_setting(ui, false, "Chat width", "", &mut next.chat_width, &DEFAULTS.chat_width, &crate::theme::CHAT_WIDTHS);
            let (changed, mut reset) = (next.diff_blue != DEFAULTS.diff_blue, false);
            setting_choice(ui, false, |ui| reset = reset_label(ui, "Code change colors", "", changed), |ui| {
                let (added, removed) = p().change_colors(next.diff_blue);
                for (sample, color) in [("+4", added), ("−3", removed)] {
                    Frame::new().fill(color.gamma_multiply(0.16)).corner_radius(5).inner_margin(Margin::symmetric(8, 2)).show(ui, |ui| {
                        ui.label(RichText::new(sample).font(mono(12.5)).color(color));
                    });
                }
                choice(ui, "Code change colors", &mut next.diff_blue, &[(false, "Green and red"), (true, "Blue and orange")]);
            });
            if reset {
                next.diff_blue = DEFAULTS.diff_blue;
            }
            switch_setting(ui, false, "Reduce motion", "", &mut next.reduce_motion, DEFAULTS.reduce_motion);
        });
        if next != saved {
            self.core.save_settings(next);
        }
    }

    fn projects_page(&mut self, ui: &mut Ui) {
        let projects = self.core.lock().projects.clone();
        let asked = ui.data(|d| d.get_temp::<String>(egui::Id::new(SELECTED_PROJECT))).or_else(|| self.project.clone());
        let selected = asked.and_then(|id| projects.iter().find(|p| p.id == id)).or_else(|| projects.first());
        let other = |draft| ui.data(|d| d.get_temp::<(String, String)>(egui::Id::new(draft))).is_some_and(|(of, _)| selected.is_none_or(|p| p.id != of));
        if other(SETUP_DRAFT) || other(CLEANUP_DRAFT) || other(CHECK_DRAFT) {
            self.settle_setup(ui.ctx());
        }
        if other(RULES_DRAFT) {
            self.settle_rules(ui.ctx(), None);
        }
        let Some(selected) = selected else {
            section(ui, "", |ui| {
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.add_space(32.0);
                    ui.label(ico(icon::FOLDERS).size(28.0).color(p().faint));
                    ui.label(RichText::new("No projects added").font(medium(15.0)).color(p().text));
                    ui.add(egui::Label::new(RichText::new("Open a folder or clone a repository to set it up here.").color(p().muted)).wrap());
                    ui.add_space(8.0);
                    let add = ui.add(primary_button("Add project"));
                    self.hot.insert("projects-add", add.rect);
                    if add.clicked() {
                        self.open_project();
                    }
                    ui.add_space(32.0);
                });
            });
            return;
        };
        self.prefetch_setup(ui.ctx(), &projects);
        ui.add_space(24.0);
        let width = ui.available_width();
        if width >= 540.0 {
            let list = if width >= 700.0 { 208.0 } else { 172.0 };
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.allocate_ui_with_layout(egui::vec2(list, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(list);
                    let key = egui::Id::new("settings-project-list");
                    let top = ui.cursor().top();
                    let height = ui.data(|d| d.get_temp::<f32>(key)).unwrap_or(f32::INFINITY);
                    let stuck = if height < ui.clip_rect().height() { (ui.clip_rect().top() - top).max(0.0) } else { 0.0 };
                    ui.add_space(stuck);
                    let shown = ui.scope(|ui| self.project_list(ui, &projects, &selected.id)).response.rect.height();
                    ui.data_mut(|d| d.insert_temp(key, shown));
                });
                ui.vertical(|ui| self.project_detail(ui, selected));
            });
        } else {
            self.project_list(ui, &projects, &selected.id);
            ui.add_space(24.0);
            self.project_detail(ui, selected);
        }
        ui.add_space(24.0);
    }

    fn project_list(&mut self, ui: &mut Ui, projects: &[Project], selected: &str) {
        ui.spacing_mut().item_spacing.y = 4.0;
        for (i, project) in projects.iter().enumerate() {
            let count = project.overrides.count();
            let mut note = match count {
                0 => "Using global defaults".to_string(),
                1 => "1 override".into(),
                n => format!("{n} overrides"),
            };
            if project.archived {
                note = format!("Closed · {note}");
            }
            let row = row_of(ui, 48.0, &project.name, project.id == selected, 0.0, |ui| {
                self.project_icon(ui, project, 28.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add_space(7.0);
                    ui.add(egui::Label::new(RichText::new(&project.name).color(p().text)).truncate().selectable(false));
                    ui.add(egui::Label::new(RichText::new(note).size(11.5).color(p().faint)).truncate().selectable(false));
                });
            });
            if let Some(name) = ["projects-first", "projects-second"].get(i) {
                self.hot.insert(name, row.rect);
            }
            if row.clicked() {
                ui.data_mut(|d| d.insert_temp(egui::Id::new(SELECTED_PROJECT), project.id.clone()));
                ui.ctx().request_repaint();
            }
        }
        ui.add_space(8.0);
        let add = ui.add(egui::Button::new((ico(icon::PLUS).color(p().muted), RichText::new("Add project").color(p().muted))).frame_when_inactive(false).min_size(egui::vec2(ui.available_width(), 32.0)));
        self.hot.insert("projects-add", add.rect);
        if add.clicked() {
            self.open_project();
        }
        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            ui.label(ico(icon::LOCK).size(13.0).color(p().faint));
            quiet(ui, "Stored locally in Leo Code. Nothing is written inside the repository.", p().faint);
        });
        let saved = ui.data(|d| d.get_temp::<Instant>(egui::Id::new(SAVED_AT))).filter(|at| at.elapsed() < Duration::from_secs(2));
        if let Some(at) = saved {
            let shown = reveal(ui.ctx(), at, BASE);
            ui.label(RichText::new("Saved").size(12.0).color(p().good.gamma_multiply(shown)));
            ui.ctx().request_repaint_after(Duration::from_secs(2).saturating_sub(at.elapsed()));
        }
    }

    fn project_detail(&mut self, ui: &mut Ui, project: &Project) {
        let shown_id = egui::Id::new("settings-project-shown");
        let since = ui.data(|d| d.get_temp::<(String, Instant)>(shown_id)).filter(|(shown, _)| *shown == project.id).map_or_else(Instant::now, |(_, since)| since);
        ui.data_mut(|d| d.insert_temp(shown_id, (project.id.clone(), since)));
        ui.multiply_opacity(egui::lerp(0.6..=1.0, reveal(ui.ctx(), since, BASE)));
        let (settings, global, over_model, models) = {
            let st = self.core.lock();
            let mut global = (st.settings.provider(), st.settings.model.clone(), st.settings.effort.clone());
            global.2 = st.fit_effort(global.0, &global.1, &global.2);
            let describe = |choice: &(Provider, String, String)| {
                if choice.1 == AUTO {
                    "Auto".to_string()
                } else if choice.2.is_empty() {
                    model_label(&st, &choice.1)
                } else {
                    format!("{} · {}", model_label(&st, &choice.1), effort_label(&choice.2))
                }
            };
            let over = st.model_override(&project.id).cloned();
            let models = (describe(&global), project.overrides.model.as_ref().filter(|_| over.is_none()).map(|m| m.0));
            (st.settings.clone(), global, over, models)
        };
        let (global_model, turned_off) = models;
        let mut next = project.overrides.clone();
        let home = std::env::var("HOME").unwrap_or_default();

        ui.horizontal(|ui| {
            let badge = self.project_icon(ui, project, 32.0);
            self.icon_menu(ui, project, badge);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add(egui::Label::new(RichText::new(&project.name).font(medium(15.0)).color(p().text)).truncate());
                ui.add(egui::Label::new(RichText::new(tilde(&project.path, &home)).size(12.0).color(p().faint)).truncate());
            });
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if ui.add(primary_button("Open")).clicked() {
                self.core.set_project_archived(&project.id, false);
                self.select_project(project.id.clone());
            }
            if ui.button("Show in Finder").clicked() {
                let path = project.path.clone();
                std::thread::spawn(move || {
                    let _ = Command::new("open").arg("-R").arg(path).status();
                });
            }
            let remove = ui.button(RichText::new("Remove project…").color(p().danger));
            self.hot.insert("projects-remove", remove.rect);
            if remove.clicked() {
                ui.data_mut(|data| data.insert_temp(egui::Id::new(sidebar::REMOVE), project.id.clone()));
            }
        });

        self.setup_rows(ui, &project.id);

        section(ui, "Defaults for new threads", |ui| {
            let overridden = next.model.is_some();
            let (mut reset, mut picked) = (false, None);
            setting(
                ui,
                true,
                |ui| {
                    reset = override_lead(ui, "Model and effort", overridden, |ui| {
                        quiet(ui, &format!("Global default: {global_model}"), p().faint);
                        if let Some(provider) = turned_off {
                            quiet(ui, &format!("{} is turned off, so new threads use the global default", provider.short_label()), p().warn);
                        }
                    });
                },
                |ui| {
                    let mut shown = over_model.clone().unwrap_or_else(|| global.clone());
                    shown.2 = self.core.lock().fit_effort(shown.0, &shown.1, &shown.2);
                    let mut choice = shown.clone();
                    self.pick_for(ui, &mut choice, Approve::Hidden);
                    if let Some(&chip) = self.hot.get("model-chip") {
                        self.hot.insert("project-model-chip", chip);
                    }
                    picked = (choice != shown).then_some(choice);
                },
            );
            if let Some(choice) = picked {
                next.model = Some(choice);
            }
            if reset {
                next.model = None;
            }
            let inherited = if settings.autonomous { "Run freely" } else { "Ask first" };
            let note = match next.autonomous {
                None => format!("Inherits {inherited}. Captains and walled threads never auto-approve."),
                Some(_) => "Captains and walled threads never auto-approve.".into(),
            };
            let overridden = next.autonomous.is_some();
            let (mut reset, mut mode) = (false, next.autonomous);
            setting_choice(
                ui,
                false,
                |ui| {
                    reset = override_lead(ui, "Approval mode", overridden, |ui| {
                        quiet(ui, &note, p().faint);
                    });
                },
                |ui| {
                    let control = ui.scope(|ui| choice(ui, "Approval mode", &mut mode, &[(None, "Global"), (Some(false), "Ask first"), (Some(true), "Run freely")]));
                    self.hot.insert("project-approval", control.response.rect);
                },
            );
            next.autonomous = if reset { None } else { mode };
        });

        section(ui, "Worktrees and branches", |ui| {
            let overridden = next.worktree.is_some();
            let (mut reset, mut mode) = (false, next.worktree);
            setting_choice(
                ui,
                true,
                |ui| {
                    reset = override_lead(ui, "Where new threads start", overridden, |ui| {
                        quiet(ui, "Project folder or separate worktree", p().faint);
                    });
                },
                |ui| {
                    let control = ui.scope(|ui| choice(ui, "Where new threads start", &mut mode, &[(None, "Global"), (Some(false), "This folder"), (Some(true), "Separate copy")]));
                    self.hot.insert("project-worktree", control.response.rect);
                },
            );
            next.worktree = if reset { None } else { mode };
            let overridden = next.fresh.is_some();
            let (mut reset, mut mode) = (false, next.fresh);
            setting_choice(
                ui,
                false,
                |ui| {
                    reset = override_lead(ui, "New copies of this project", overridden, |ui| {
                        quiet(ui, "Where their code comes from. Your folder when offline", p().faint);
                    });
                },
                |ui| {
                    let control = ui.scope(|ui| choice(ui, "New copies of this project", &mut mode, &[(None, "Global"), (Some(true), "Latest main"), (Some(false), "This folder")]));
                    self.hot.insert("project-fresh", control.response.rect);
                },
            );
            next.fresh = if reset { None } else { mode };
            let field = egui::Id::new(("project-branch", &project.id));
            let stored = project.overrides.branch_prefix.clone();
            let (mut draft, before) = ui
                .data(|d| d.get_temp::<(String, Option<String>)>(field))
                .unwrap_or_else(|| (stored.clone().unwrap_or_default(), stored.clone()));
            stacked(ui, |ui| {
                let reset = override_lead(ui, "Branch prefix", next.branch_prefix.is_some(), |_| {});
                if reset {
                    next.branch_prefix = None;
                    draft = String::new();
                    ui.memory_mut(|m| m.surrender_focus(field));
                }
                ui.add_space(5.0);
                let checked = branch_prefix(&draft);
                let edit = egui::TextEdit::singleline(&mut draft).id(field).font(mono(12.5)).hint_text(BRANCH_PREFIX);
                let response = ui.add(text_field(edit).desired_width(f32::INFINITY));
                self.hot.insert("project-prefix", response.rect);
                let checked = if response.changed() { branch_prefix(&draft) } else { checked };
                if response.changed() {
                    next.branch_prefix = checked.clone().unwrap_or_else(|_| before.clone());
                }
                match checked {
                    Ok(prefix) => {
                        ui.horizontal(|ui| {
                            ui.label(ico(icon::GIT_BRANCH).size(12.0).color(p().muted));
                            quiet(ui, &format!("{}otter-3f2a", prefix.as_deref().unwrap_or(BRANCH_PREFIX)), p().muted);
                        });
                    }
                    Err(why) => {
                        ui.painter().rect_stroke(response.rect, 8, Stroke::new(2.0, p().bad), egui::StrokeKind::Inside);
                        quiet(ui, &format!("{why}. Not saved."), p().bad);
                    }
                }
                if response.has_focus() || branch_prefix(&draft).is_err() {
                    ui.data_mut(|d| d.insert_temp(field, (draft.clone(), before.clone())));
                } else {
                    ui.data_mut(|d| d.remove::<(String, Option<String>)>(field));
                }
            });
            let pending = egui::Id::new(SETUP_DRAFT);
            let mut command = ui.data(|d| d.get_temp::<(String, String)>(pending)).map_or_else(|| project.setup.clone(), |(_, draft)| draft);
            stacked(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    setting_name(ui, "Worktree setup command");
                    info(ui, "Runs once in each new worktree after .env files are copied in.");
                    if reset_arrow(ui, "Worktree setup command", !command.is_empty()) {
                        command.clear();
                        ui.data_mut(|d| d.insert_temp(pending, (project.id.clone(), String::new())));
                        self.settle_setup(ui.ctx());
                    }
                });
                ui.add_space(5.0);
                let edit = egui::TextEdit::singleline(&mut command).id_salt(("project-setup", &project.id)).font(mono(12.5)).hint_text("npm ci");
                let response = ui.add(text_field(edit).desired_width(f32::INFINITY));
                self.hot.insert("project-setup", response.rect);
                if response.changed() {
                    ui.data_mut(|d| d.insert_temp(pending, (project.id.clone(), command.clone())));
                }
                if response.lost_focus() {
                    self.settle_setup(ui.ctx());
                }
            });
            let pending = egui::Id::new(CLEANUP_DRAFT);
            let mut command = ui.data(|d| d.get_temp::<(String, String)>(pending)).map_or_else(|| project.cleanup.clone(), |(_, draft)| draft);
            stacked(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    setting_name(ui, "Before removing a copy");
                    info(ui, "Runs in the copy just before Leo deletes it");
                    if reset_arrow(ui, "Before removing a copy", !command.is_empty()) {
                        command.clear();
                        ui.data_mut(|d| d.insert_temp(pending, (project.id.clone(), String::new())));
                        self.settle_setup(ui.ctx());
                    }
                });
                ui.add_space(5.0);
                let edit = egui::TextEdit::singleline(&mut command).id_salt(("project-cleanup", &project.id)).font(mono(12.5)).hint_text("npm run clean");
                let response = ui.add(text_field(edit).desired_width(f32::INFINITY));
                self.hot.insert("project-cleanup", response.rect);
                if response.changed() {
                    ui.data_mut(|d| d.insert_temp(pending, (project.id.clone(), command.clone())));
                }
                if response.lost_focus() {
                    self.settle_setup(ui.ctx());
                }
            });
            let general = settings.write_rules.trim().lines().next().unwrap_or_default();
            let hint = if general.is_empty() { "Same as all projects".to_string() } else { format!("Same as all projects: {general}") };
            let words = ("How to write commits and pull requests", hint.as_str());
            if let Some(text) = rules_field(ui, &project.id, project.overrides.write_rules.as_deref().unwrap_or_default(), words) {
                next.write_rules = Some(text).filter(|text| !text.is_empty());
            }
            let pending = egui::Id::new(CHECK_DRAFT);
            let before = &project.checks;
            let mut checks = before.clone();
            checks.command = ui.data(|d| d.get_temp::<(String, String)>(pending)).map_or(checks.command, |(_, draft)| draft);
            let saved_command = checks.command.clone();
            switch_setting(ui, false, "Check the work", "After an agent changes files, Leo reads its test results and another agent reviews the change", &mut checks.on, true);
            if !checks.on && aimed_at(ui.ctx(), &CHECK_DETAILS) {
                aim_at(ui.ctx(), "Check the work");
                ui.ctx().request_repaint();
            }
            if checks.on {
                let fold = egui::Id::new(("project-check-details", &project.id));
                let mut open = ui.data(|d| d.get_temp::<bool>(fold)).unwrap_or(false);
                if !open && aimed_at(ui.ctx(), &CHECK_DETAILS) {
                    open = true;
                    ui.data_mut(|d| d.insert_temp(fold, true));
                }
                let (rect, head) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::click());
                head.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, "Check details"));
                self.hot.insert("project-check-details", rect);
                let ink = if head.hovered() || head.has_focus() { p().text } else { p().muted };
                if head.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    open = !open;
                    ui.data_mut(|d| d.insert_temp(fold, open));
                }
                ui.painter().text(rect.left_center() - egui::vec2(0.0, 4.0), egui::Align2::LEFT_CENTER, "Details", egui::FontId::proportional(13.0), ink);
                let caret = egui::Rect::from_center_size(rect.right_center() - egui::vec2(8.0, 4.0), egui::Vec2::splat(14.0));
                disclosure_caret(ui, caret, disclosure_openness(ui.ctx(), fold, open), p().faint, 13.0);
                disclosure_body(ui, fold, open, |ui| {
                    stacked(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            setting_name(ui, "Test command");
                            info(ui, "Empty: the agent picks the tests for its change. Otherwise Leo runs this with your shell, without asking.");
                            if reset_arrow(ui, "Test command", !checks.command.is_empty()) {
                                checks.command.clear();
                                ui.data_mut(|d| d.insert_temp(pending, (project.id.clone(), String::new())));
                                self.settle_setup(ui.ctx());
                            }
                        });
                        ui.add_space(5.0);
                        let edit = egui::TextEdit::singleline(&mut checks.command).id(egui::Id::new(("project-check", &project.id))).font(mono(12.5)).hint_text("The agent decides");
                        let response = ui.add(text_field(edit).desired_width(f32::INFINITY));
                        self.hot.insert("project-check", response.rect);
                        if response.changed() {
                            ui.data_mut(|d| d.insert_temp(pending, (project.id.clone(), checks.command.clone())));
                        }
                        if response.lost_focus() {
                            self.settle_setup(ui.ctx());
                        }
                    });
                    let reviewers = crate::state::ReviewBy::ALL.map(|by| (by, by.label()));
                    choice_setting(ui, false, "Reviewer", "", &mut checks.review, &Default::default(), &reviewers);
                    switch_setting(ui, false, "Fix problems by itself", "Sends failing tests and review comments back to the agent until they are fixed or a try changes nothing. A review runs once per request", &mut checks.fix, true);
                });
            }
            if (checks.on, checks.review, checks.fix) != (before.on, before.review, before.fix) {
                ui.data_mut(|d| d.remove::<(String, String)>(pending));
                checks.command = if checks.command.is_empty() { String::new() } else { saved_command.trim().to_string() };
                self.core.set_project_checks(&project.id, checks);
                ui.data_mut(|d| d.insert_temp(egui::Id::new(SAVED_AT), Instant::now()));
            }
        });

        let count = next.count();
        let confirm = egui::Id::new(RESET_CONFIRM);
        let asking = ui.data(|d| d.get_temp::<String>(confirm)).is_some_and(|of| of == project.id);
        let opening = ui.ctx().animate_bool_responsive(confirm.with(&project.id), asking && count > 0);
        if count > 0 && !asking {
            ui.add_space(16.0);
            let reset = ui.add(egui::Button::new((ico(icon::ARROW_COUNTER_CLOCKWISE), "Reset all overrides")));
            self.hot.insert("projects-reset", reset.rect);
            if reset.clicked() {
                ui.data_mut(|d| d.insert_temp(confirm, project.id.clone()));
            }
        } else if count > 0 {
            ui.scope(|ui| {
                ui.multiply_opacity(opening);
                section(ui, "", |ui| {
                    ui.add_space(12.0);
                    let plural = if count == 1 { "override" } else { "overrides" };
                    ui.label(RichText::new(format!("Reset {count} {plural} for {}?", project.name)).font(medium(14.0)).color(p().text));
                    ui.add_space(4.0);
                    quiet(ui, "Model, approval mode, worktree mode, where copies start, branch prefix, writing rules and agent rules go back to the global defaults. Commands stay.", p().muted);
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let go = ui.button(RichText::new("Reset").color(p().danger));
                        self.hot.insert("projects-reset-confirm", go.rect);
                        if go.clicked() {
                            next = Overrides::default();
                            ui.data_mut(|d| {
                                d.remove::<(String, Option<String>)>(egui::Id::new(("project-branch", &project.id)));
                                d.remove::<(String, String)>(egui::Id::new(RULES_DRAFT));
                            });
                        }
                        if go.clicked() || ui.button("Cancel").clicked() {
                            ui.data_mut(|d| d.remove::<String>(confirm));
                        }
                    });
                    ui.add_space(12.0);
                });
            });
        }

        if next != project.overrides {
            self.core.set_project_overrides(&project.id, next);
            ui.data_mut(|d| d.insert_temp(egui::Id::new(SAVED_AT), Instant::now()));
            ui.ctx().request_repaint();
        }
    }

    fn settle_setup(&self, ctx: &egui::Context) {
        let take = |draft| ctx.data_mut(|d| d.remove_temp::<(String, String)>(egui::Id::new(draft)));
        if let Some((project, command)) = take(SETUP_DRAFT)
            && self.core.lock().project(&project).is_some_and(|p| p.setup != command.trim())
        {
            self.core.set_project_setup(&project, &command);
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(SAVED_AT), Instant::now()));
        }
        if let Some((project, command)) = take(CLEANUP_DRAFT)
            && self.core.lock().project(&project).is_some_and(|p| p.cleanup != command.trim())
        {
            self.core.set_project_cleanup(&project, &command);
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(SAVED_AT), Instant::now()));
        }
        if let Some((project, command)) = take(CHECK_DRAFT) {
            let changed = self.core.lock().project(&project).filter(|p| p.checks.command != command.trim()).map(|p| p.checks.clone());
            if let Some(mut checks) = changed {
                checks.command = command.trim().to_string();
                self.core.set_project_checks(&project, checks);
                ctx.data_mut(|d| d.insert_temp(egui::Id::new(SAVED_AT), Instant::now()));
            }
        }
    }

    fn settle_rules(&self, ctx: &egui::Context, showing: Option<usize>) {
        let pending = egui::Id::new(RULES_DRAFT);
        let Some((owner, text)) = ctx.data(|d| d.get_temp::<(String, String)>(pending)) else { return };
        if showing == Some(if owner.is_empty() { 0 } else { PROJECTS_TAB }) {
            return;
        }
        ctx.data_mut(|d| d.remove::<(String, String)>(pending));
        let text = text.trim().to_string();
        if owner.is_empty() {
            let current = self.core.lock().settings.clone();
            self.core.save_settings(crate::state::Settings { write_rules: text, ..current });
            return;
        }
        let overrides = self.core.lock().project(&owner).map(|p| p.overrides.clone());
        if let Some(overrides) = overrides {
            self.core.set_project_overrides(&owner, Overrides { write_rules: Some(text).filter(|text| !text.is_empty()), ..overrides });
        }
    }

    pub(super) fn open_project_settings(&mut self, ctx: &egui::Context, project: &str) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(SELECTED_PROJECT), project.to_string()));
        self.settings_search.clear();
        self.settings_tab = PROJECTS_TAB;
        self.show_settings = true;
    }

    pub(super) fn open_connectors(&mut self) {
        self.settings_search.clear();
        self.settings_tab = CONNECTORS_TAB;
        self.show_settings = true;
    }

    pub(super) fn open_schedules(&mut self) {
        self.settings_search.clear();
        self.settings_tab = SCHEDULES_TAB;
        self.show_settings = true;
    }

    fn shortcuts_page(&mut self, ui: &mut Ui) {
        let id = egui::Id::new("settings-shortcut-search");
        let mut query = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
        ui.add_space(20.0);
        search_bar(ui, egui::Id::new("settings-shortcut-search-input"), &mut query, "Search shortcuts");
        let needle = query.trim().to_lowercase();
        ui.data_mut(|d| d.insert_temp(id, query));
        ui.add_space(10.0);
        let note = match (&self.rebind_refused, self.recording) {
            (Some(why), _) => RichText::new(why).color(p().warn),
            (None, Some(_)) => RichText::new("Press the new shortcut, or esc to cancel.").color(p().agent),
            (None, None) => RichText::new("Click a shortcut to change it.").color(p().faint),
        };
        ui.label(note);
        let send_on_enter = self.core.lock().settings.send_on_enter;
        let groups = shortcut_rows(&self.keys, send_on_enter, &needle);
        if groups.iter().all(Vec::is_empty) && self.anywhere.matches(&needle).is_empty() {
            ui.add_space(20.0);
            ui.label(RichText::new("No matching shortcuts").color(p().faint));
        }
        for (title, rows) in SHORTCUT_GROUPS.into_iter().zip(groups) {
            if rows.is_empty() {
                continue;
            }
            section(ui, title, |ui| {
                for (i, ShortcutRow { action, keys, label }) in rows.into_iter().enumerate() {
                    if i > 0 {
                        let r = ui.cursor();
                        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                    }
                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 40.0), Layout::right_to_left(Align::Center), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let caps = |ui: &mut Ui| {
                                for cap in keycaps(&keys).into_iter().rev() {
                                    keycap(ui, cap);
                                }
                            };
                            let Some(action) = action else {
                                caps(ui);
                                return;
                            };
                            let waiting = self.recording == Some(action);
                            let bg_idx = ui.painter().add(egui::Shape::Noop);
                            let target = ui.scope_builder(egui::UiBuilder::new().id_salt(("rebind", action)).sense(Sense::click()), |ui| {
                                if waiting {
                                    keycap(ui, "Press keys");
                                } else {
                                    caps(ui);
                                }
                            });
                            let bg = row_fill(ui, &target.response, waiting);
                            if bg != Color32::TRANSPARENT {
                                ui.painter().set(bg_idx, egui::Shape::rect_filled(target.response.rect.expand2(egui::vec2(4.0, 3.0)), 6, bg));
                            }
                            let target = target.response.on_hover_text("Change this shortcut").on_hover_cursor(egui::CursorIcon::PointingHand);
                            if action == Action::NewThread {
                                self.hot.insert("rebind-new-thread", target.rect);
                            }
                            if target.clicked() {
                                self.recording = (!waiting).then_some(action);
                                self.anywhere.stop_recording();
                                self.rebind_refused = None;
                            }
                            if self.keys.changed(action) {
                                ui.add_space(8.0);
                                if reset_arrow(ui, label, true) {
                                    self.rebind(action, Keys::default_chord(action));
                                }
                            }
                        });
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(label).color(p().text)).wrap());
                        });
                    });
                }
            });
        }
        self.anywhere_rows(ui, &needle);
    }

    fn settings_nav(&mut self, ui: &mut Ui) {
        let before = ui.cursor().min;
        search_bar(ui, egui::Id::new("settings-nav-search"), &mut self.settings_search, "Search settings");
        self.hot.insert("settings-search", egui::Rect::from_min_size(before, egui::vec2(ui.available_width(), 36.0)));
        let searching = !self.settings_search.trim().is_empty();
        let shown: Vec<usize> = SETTINGS_NAV.iter().flat_map(|(_, tabs)| tabs.iter().copied()).filter(|&i| tab_matches(i, &self.settings_search)).collect();
        if let Some(&first) = shown.first()
            && !shown.contains(&self.settings_tab)
        {
            self.settings_tab = first;
        }
        let attention = schedules::attention(&self.core.lock());
        for (group, tabs) in SETTINGS_NAV {
            if !tabs.iter().any(|i| shown.contains(i)) {
                continue;
            }
            ui.add_space(12.0);
            if !group.is_empty() {
                ui.label(RichText::new(group).size(12.0).color(p().faint));
                ui.add_space(2.0);
            }
            for &i in tabs.iter().filter(|i| shown.contains(i)) {
                let (glyph, name, hot, _) = SETTINGS_TABS[i];
                let on = self.settings_tab == i;
                let r = row(ui, name, on, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(glyph).color(if on { p().text } else { p().faint })));
                    ui.label(RichText::new(name).color(if on { p().text } else { p().muted }));
                    if i == SCHEDULES_TAB {
                        schedules::badge(ui, attention);
                    }
                    if i == ABOUT_TAB {
                        let update = matches!(self.updates.as_ref().map(|watch| &watch.state), Some(UpdateState::Checked(Ok(Outcome::Available(_) | Outcome::Ready(..)))));
                        let (text, color) = if update { ("Update", p().accent) } else { (concat!("v", env!("CARGO_PKG_VERSION")), p().faint) };
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(text).size(11.5).color(color)));
                    }
                });
                self.hot.insert(hot, r.rect);
                if r.clicked() {
                    self.settings_tab = i;
                }
                for &(_, label, _) in FOUND.iter().filter(|entry| searching && entry.0 == i && setting_matches(**entry, &self.settings_search)) {
                    let hit = row_of(ui, 28.0, label, false, 24.0, |ui| {
                        ui.add(egui::Label::new(RichText::new(label).size(12.5).color(p().muted)).truncate().selectable(false));
                    });
                    self.hot.entry("settings-found").or_insert(hit.rect);
                    if hit.clicked() {
                        self.settings_tab = i;
                        aim_at(ui.ctx(), label);
                    }
                }
            }
        }
        if shown.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new("No matching settings").color(p().faint));
        }
    }

    pub(super) fn records_shortcuts(&self) -> bool {
        self.show_settings && self.settings_tab == SHORTCUTS_TAB && self.settings_search.is_empty()
    }

    pub(super) fn settings_modal(&mut self, ctx: &egui::Context) {
        let layer = egui::Id::new("settings");
        let open = self.show_settings;
        let shown = presence(ctx, layer, open);
        if !open {
            self.settle_setup(ctx);
            self.settle_rules(ctx, None);
            ctx.data_mut(|d| {
                d.remove::<String>(egui::Id::new(RESET_CONFIRM));
                d.remove::<ProfileForm>(egui::Id::new(PROFILE_FORM));
            });
            if shown == 0.0 {
                self.settings_search.clear();
                self.leave_environments();
                return;
            }
        }
        let screen = ctx.content_rect().size();
        let size = egui::vec2((screen.x - 48.0).min(1080.0), (screen.y - 64.0).min(760.0));
        let frame = Frame::new().fill(p().page).stroke(Stroke::new(1.0, p().line)).shadow(lift()).corner_radius(16);
        let on_top = open && ctx.memory(|m| m.top_modal_layer()).is_none_or(|top| top.id == layer);
        let close = on_top && self.keys.consume(ctx, Action::Settings);
        let modal = fading_modal(ctx, layer, frame, shown, open, |ui| {
            if !self.settings_search.is_empty() && on_top && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                self.settings_search.clear();
            } else if ui.data(|d| d.get_temp::<String>(egui::Id::new(RESET_CONFIRM))).is_some() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                ui.data_mut(|d| d.remove::<String>(egui::Id::new(RESET_CONFIRM)));
            } else if on_top && self.escape_text_edit.is_some() {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
            } else if let Some((id, form)) = open_profile(ctx)
                && !egui::Popup::is_any_open(ctx)
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
            {
                ui.data_mut(|d| d.insert_temp(id, ProfileForm { open: false, ..form }));
            }
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let nav = rect.with_max_x(rect.left() + 220.0);
            let corners = egui::CornerRadius { nw: 16, sw: 16, ne: 0, se: 0 };
            ui.painter().rect_filled(nav, corners, p().ground);
            ui.painter().vline(nav.right(), nav.y_range(), Stroke::new(1.0, p().line));
            let mut side = ui.new_child(egui::UiBuilder::new().id_salt("settings-nav").max_rect(nav.shrink(12.0)).layout(Layout::top_down(Align::Min)));
            slim_bar(&mut side);
            egui::ScrollArea::vertical().id_salt("settings-nav-scroll").show(&mut side, |ui| self.settings_nav(ui));
            // Ends above the rounded corner, or the scroll fade paints a square one over it.
            let body = rect.with_min_x(nav.right() + 1.0).with_max_y(rect.bottom() - 16.0);
            let mut page = ui.new_child(egui::UiBuilder::new().id_salt("settings-body").max_rect(body).layout(Layout::top_down(Align::Min)));
            page.set_clip_rect(body);
            self.settings_page(&mut page);
        });
        let Some(modal) = modal else { return };
        if close || leaves(&modal) {
            self.show_settings = false;
        }
        if self.settings_tab != ENVIRONMENTS_TAB {
            self.leave_environments();
        }
        self.settle_rules(ctx, Some(self.settings_tab));
        if self.settings_tab != AGENTS_TAB {
            ctx.data_mut(|d| d.remove::<ProfileForm>(egui::Id::new(PROFILE_FORM)));
        }
        if !self.show_settings || self.settings_tab != CONNECTORS_TAB {
            self.tools.read = false;
        }
        if self.settings_tab != PROJECTS_TAB {
            self.settle_setup(ctx);
            ctx.data_mut(|d| d.remove::<String>(egui::Id::new(RESET_CONFIRM)));
        }
        if !self.show_settings {
            ctx.request_repaint();
        } else if self.settings_tab == SCHEDULES_TAB {
            self.schedule_windows(ctx);
        } else if self.settings_tab == ENVIRONMENTS_TAB {
            self.environment_windows(ctx);
        }
    }

    fn profiles_section(&mut self, ui: &mut Ui, next: &mut crate::state::Settings) {
        let id = egui::Id::new(PROFILE_FORM);
        let draft_id = egui::Id::new(PROFILE_DRAFT);
        let mut form = ui.data(|d| d.get_temp::<ProfileForm>(id));
        let mut draft = ui.data(|d| d.get_temp::<ProfileForm>(draft_id));
        let open_at = |form: &Option<ProfileForm>, at: Option<usize>| form.as_ref().is_some_and(|form| form.open && form.at == at);
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            settings_label(ui, "Worker profiles");
            info(ui, "Saved setups for the workers an agent starts, such as a read-only reviewer. An agent picks one by its name.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = ui.add(egui::Button::new((ico(icon::PLUS).size(13.0).color(p().muted), RichText::new("Add profile").size(13.0).color(p().text))).frame(false));
                self.hot.insert("profile-add", button.rect);
                if button.clicked() && !open_at(&draft, None) {
                    form = form.take().map(|form| ProfileForm { open: false, ..form });
                    draft = Some(ProfileForm::new(ui.ctx(), None, Default::default()));
                    self.load_listed_models();
                }
            });
        });
        ui.add_space(8.0);
        settings_rows(ui, |ui| {
            let adding = open_at(&draft, None);
            disclosure_body(ui, draft_id.with(None::<usize>), adding, |ui| {
                if let Some(form) = draft.as_mut() {
                    self.profile_form(ui, form, &mut next.profiles);
                }
            });
            if next.profiles.is_empty() && !adding {
                ui.add_space(10.0);
                quiet(ui, "No worker profiles yet.", p().faint);
                ui.add_space(10.0);
            }
            let mut remove = None;
            for i in 0..next.profiles.len() {
                let profile = next.profiles[i].clone();
                let body_id = id.with(Some(i));
                let open = open_at(&form, Some(i));
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::hover());
                if i > 0 || adding {
                    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
                }
                let body = rect.with_max_x(rect.right() - 36.0);
                let row = ui.interact(body, id.with(("row", i)), Sense::click());
                row.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::CollapsingHeader, true, format!("Edit {}", profile.name)));
                if row.has_focus() {
                    ui.painter().rect_stroke(body.expand2(egui::vec2(8.0, -4.0)), 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                }
                let caret = egui::Rect::from_center_size(body.right_center() - egui::vec2(12.0, 0.0), egui::Vec2::splat(16.0));
                let mut line = ui.new_child(egui::UiBuilder::new().max_rect(body.with_max_x(caret.left() - 8.0)).layout(Layout::left_to_right(Align::Center)));
                line.spacing_mut().item_spacing.x = 10.0;
                match profile.provider.filter(|_| next.task_routing) {
                    Some(provider) => line.add(provider_logo(provider, 18.0)),
                    None => line.add_sized([18.0, 18.0], egui::Label::new(ico(icon::ROBOT).size(17.0).color(p().muted))),
                };
                line.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add_space(8.0);
                    let name = if profile.name.trim().is_empty() { "Unnamed profile" } else { &profile.name };
                    ui.add(egui::Label::new(RichText::new(name).font(medium(13.5)).color(p().text)).truncate().selectable(false));
                    ui.add(egui::Label::new(RichText::new(self.profile_line(&profile, next.task_routing)).size(12.0).color(p().faint)).truncate().selectable(false));
                });
                let ink = if row.hovered() || open { p().text } else { p().faint };
                disclosure_caret(ui, caret, disclosure_openness(ui.ctx(), body_id, open), ink, 13.0);
                let mut end = ui.new_child(egui::UiBuilder::new().max_rect(rect.with_min_x(body.right())).layout(Layout::right_to_left(Align::Center)));
                if tip_icon_button(&mut end, icon::TRASH, &format!("Remove {}", profile.name), true).clicked() {
                    remove = Some(i);
                }
                if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    match &mut form {
                        Some(form) if open => form.open = false,
                        _ => {
                            form = Some(ProfileForm::new(ui.ctx(), Some(i), profile));
                            self.load_listed_models();
                        }
                    }
                }
                disclosure_body(ui, body_id, open, |ui| {
                    if let Some(form) = form.as_mut().filter(|form| form.at == Some(i)) {
                        self.profile_form(ui, form, &mut next.profiles);
                    }
                });
            }
            if let Some(i) = remove {
                next.profiles.remove(i);
                form = form.take().filter(|form| form.at != Some(i)).map(|form| ProfileForm { at: form.at.map(|at| at - usize::from(at > i)), ..form });
            }
        });
        for (id, form) in [(id, form), (draft_id, draft)] {
            let form = form.filter(|form| form.open || disclosure_openness(ui.ctx(), id.with(form.at), false) > 0.0);
            ui.data_mut(|d| match form {
                Some(form) => {
                    d.insert_temp(id, form);
                }
                None => d.remove::<ProfileForm>(id),
            });
        }
    }

    fn profile_line(&self, profile: &crate::state::Profile, routed: bool) -> String {
        let st = self.core.lock();
        let model = profile.model.as_deref().filter(|_| routed).map(|model| model_label(&st, model));
        let effort = profile.effort.as_deref().filter(|_| routed).map(effort_label);
        let agent = profile.provider.filter(|_| routed && model.is_none()).map(|provider| provider.label().to_string());
        let access = if profile.scout { "Read only" } else { "Read and edit" };
        agent.into_iter().chain(model).chain(effort).chain([access.to_string()]).collect::<Vec<_>>().join(" · ")
    }

    fn profile_form(&mut self, ui: &mut Ui, form: &mut ProfileForm, profiles: &mut Vec<crate::state::Profile>) {
        let (routed, models, efforts) = {
            let st = self.core.lock();
            let mut models: Vec<(Option<String>, String)> = vec![(None, "Leo picks".into())];
            if let Some(provider) = form.profile.provider {
                models.extend(super::picker::catalog(&st).into_iter().filter(|(of, ..)| *of == provider).map(|(_, id, name)| (Some(id), name)));
            }
            if let Some(model) = form.profile.model.as_ref().filter(|model| models.iter().all(|(id, _)| id.as_ref() != Some(model))) {
                models.push((Some(model.clone()), model_label(&st, model)));
            }
            let provider = form.profile.provider.unwrap_or(st.settings.provider());
            let mut efforts: Vec<(Option<String>, String)> = vec![(None, "Auto".into())];
            efforts.extend(st.efforts(provider, form.profile.model.as_deref().unwrap_or_default()).into_iter().map(|effort| (Some(effort.clone()), effort_label(&effort))));
            if let Some(effort) = form.profile.effort.as_ref().filter(|effort| efforts.iter().all(|(id, _)| id.as_ref() != Some(effort))) {
                efforts.push((Some(effort.clone()), effort_label(effort)));
            }
            (st.settings.task_routing, models, efforts)
        };
        let fresh = form.at.is_none();
        let (mut add, mut cancel) = (false, false);
        let inset = Margin { left: if fresh { 0 } else { 28 }, right: 0, top: 4, bottom: 18 };
        Frame::new().inner_margin(inset).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            let name = ui.label(RichText::new("Name").size(12.0).color(p().muted)).id;
            let edit = egui::TextEdit::singleline(&mut form.profile.name).id(ProfileForm::field(form.at, "name")).hint_text("reviewer").frame(Frame::NONE).desired_width(f32::INFINITY);
            let field = outlined_field(ui, |ui| ui.add(edit)).labelled_by(name);
            self.hot.insert("profile-name", field.rect);
            if fresh && !form.shown {
                field.request_focus();
            }
            add |= fresh && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if field.changed() {
                form.error = "";
            }
            ui.add_space(8.0);
            let models: Vec<(Option<String>, &str)> = models.iter().map(|(id, name)| (id.clone(), name.as_str())).collect();
            let efforts: Vec<(Option<String>, &str)> = efforts.iter().map(|(id, name)| (id.clone(), name.as_str())).collect();
            let agents: Vec<(Option<Provider>, &str)> = std::iter::once((None, "Any agent")).chain(Provider::ALL.map(|provider| (Some(provider), provider.label()))).collect();
            let has_model = form.profile.provider.is_some() || form.profile.model.is_some();
            let picks: Vec<&str> = ["Agent", "Model", "Effort", "Access"].into_iter().filter(|pick| *pick == "Access" || routed && (*pick != "Model" || has_model)).collect();
            for line in picks.chunks(if ui.available_width() < 680.0 { 2 } else { 4 }) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    for pick in line {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(*pick).size(12.0).color(p().muted));
                            let at = ui.cursor().min;
                            match *pick {
                                "Agent" => {
                                    if choice_of(ui, pick, &mut form.profile.provider, &agents, |provider| provider.map(|provider| provider_logo(provider, 15.0).into())) {
                                        (form.profile.model, form.profile.effort) = (None, None);
                                    }
                                    self.hot.insert("profile-agent", egui::Rect::from_min_size(at, egui::vec2(100.0, 28.0)));
                                }
                                "Model" => {
                                    if choice(ui, pick, &mut form.profile.model, &models) {
                                        form.profile.effort = None;
                                    }
                                }
                                "Effort" => {
                                    choice(ui, pick, &mut form.profile.effort, &efforts);
                                }
                                _ => {
                                    choice(ui, pick, &mut form.profile.scout, &[(false, "Read and edit"), (true, "Read only")]);
                                }
                            }
                        });
                    }
                });
                ui.add_space(8.0);
            }
            if !routed {
                quiet(ui, "To give a profile its own agent and model, turn on “Choose models by task”.", p().faint);
                ui.add_space(8.0);
            }
            let words = ui.label(RichText::new("Instructions").size(12.0).color(p().muted)).id;
            let edit = egui::TextEdit::multiline(&mut form.profile.instructions).id(ProfileForm::field(form.at, "instructions")).hint_text("What this worker should do").desired_rows(3).frame(Frame::NONE).desired_width(f32::INFINITY);
            outlined_field(ui, |ui| ui.add(edit)).labelled_by(words);
            if !form.error.is_empty() {
                ui.add_space(4.0);
                quiet(ui, form.error, p().bad);
            }
            if fresh {
                ui.add_space(8.0);
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let button = ui.add(primary_button("Add").min_size(egui::vec2(64.0, 30.0)));
                    self.hot.insert("profile-save", button.rect);
                    add |= button.clicked();
                    cancel = ui.add(egui::Button::new(RichText::new("Cancel").color(p().muted)).frame(false).min_size(egui::vec2(64.0, 30.0))).clicked();
                });
            }
        });
        let changed = form.at.is_some_and(|at| profiles.get(at).is_some_and(|saved| *saved != form.profile));
        if add || changed && form.open {
            match form.place(profiles) {
                Ok(()) => {
                    form.error = "";
                    form.open = !fresh;
                }
                Err(why) => form.error = why,
            }
        }
        form.open &= !cancel;
        if form.open && !form.shown {
            ui.scroll_to_rect_animation(ui.min_rect(), None, egui::style::ScrollAnimation::none());
            let id = egui::Id::new(if fresh { PROFILE_DRAFT } else { PROFILE_FORM });
            form.shown = disclosure_openness(ui.ctx(), id.with(form.at), true) >= 1.0;
        }
    }

    fn memory_section(&self, ui: &mut Ui) {
        type RowsSlot = Arc<Mutex<Option<(u64, Vec<crate::memory::InspectRow>)>>>;
        #[derive(Clone, Default)]
        struct MemCache {
            seq: u64,
            slot: Arc<Mutex<Option<(u64, crate::memory::Stats)>>>,
            stats: Option<crate::memory::Stats>,
            at: Option<Instant>,
            open: bool,
            query: String,
            ns: Option<String>,
            last_filter: Option<(String, Option<String>)>,
            in_flight: bool,
            pending_refresh: bool,
            rows_slot: RowsSlot,
            rows: Vec<crate::memory::InspectRow>,
        }
        let id = egui::Id::new("project-memory-stats");
        let mut cache = ui.data(|d| d.get_temp::<MemCache>(id)).unwrap_or_default();
        if let Some((seq, stats)) = cache.slot.lock().unwrap_or_else(|e| e.into_inner()).take()
            && seq == cache.seq
        {
            cache.stats = Some(stats);
            cache.in_flight = false;
        }
        if let Some((seq, rows)) = cache.rows_slot.lock().unwrap_or_else(|e| e.into_inner()).take()
            && seq == cache.seq
        {
            cache.rows = rows;
            cache.in_flight = false;
        }
        let next_seq = |cache: &mut MemCache| {
            cache.seq = cache.seq.wrapping_add(1);
            cache.seq
        };
        let poll_due = cache.at.is_none_or(|t| t.elapsed() >= Duration::from_secs(5));
        if poll_due || cache.pending_refresh {
            if cache.in_flight {
                cache.pending_refresh = true;
            } else {
                cache.at = Some(Instant::now());
                cache.in_flight = true;
                cache.pending_refresh = false;
                let seq = next_seq(&mut cache);
                let (core, s_slot, r_slot, ctx, q, ns, open) =
                    (self.core.clone(), cache.slot.clone(), cache.rows_slot.clone(), ui.ctx().clone(), cache.query.clone(), cache.ns.clone(), cache.open);
                std::thread::spawn(move || {
                    *s_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, core.memory_stats()));
                    if open {
                        *r_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, core.browse_memory(&q, ns.as_deref(), 50)));
                    }
                    ctx.request_repaint();
                });
            }
        }
        let note = match &cache.stats {
            None => "Checking local project memory…".to_string(),
            Some(s) => {
                let rate = s.ok_rate_pct.map_or("—".to_string(), |r| format!("{r}% clean"));
                format!(
                    "{} saved ({} pinned, {} swarm) · {} runs ({rate}) · stored locally with secret filtering",
                    s.entries, s.pinned, s.swarm, s.trajectories
                )
            }
        };
        let has_data = cache.stats.as_ref().is_some_and(|s| s.entries > 0 || s.trajectories > 0);
        let mut cleared = false;
        let mut toggled = false;
        let mut mutate_pin: Option<(crate::memory::InspectRow, bool)> = None;
        let mut mutate_del: Option<crate::memory::InspectRow> = None;
        section(ui, "Project memory", |ui| {
            setting(
                ui,
                true,
                |ui| {
                    if cache.stats.is_none() {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new("Shared memory and adaptive routing").color(p().text));
                            loading_spinner(ui, 12.0);
                        });
                    } else {
                        label_with_note(ui, "Shared memory and adaptive routing", &note);
                    }
                },
                |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let clear_ink = if has_data { p().danger } else { p().faint };
                        if ui
                            .add_enabled(has_data, egui::Button::new(RichText::new("Clear").color(clear_ink)))
                            .on_hover_text("Clear all saved project memory and routing data")
                            .clicked()
                        {
                            cleared = true;
                        }
                        if ui.button(if cache.open { "Hide" } else { "Inspect" }).clicked() {
                            cache.open = !cache.open;
                            toggled = true;
                        }
                    });
                },
            );
            if cache.open {
                ui.add_space(6.0);
                search_bar(ui, egui::Id::new("memory-inspector-search"), &mut cache.query, "Search key, value, or tag…");
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.selectable_value(&mut cache.ns, None, "All");
                    for ns in crate::memory::NAMESPACES {
                        ui.selectable_value(&mut cache.ns, Some(ns.to_string()), ns);
                    }
                });
                ui.add_space(8.0);
                if cache.rows.is_empty() {
                    ui.label(RichText::new("No matching memory entries.").size(12.0).color(p().faint));
                    ui.add_space(8.0);
                } else {
                    egui::ScrollArea::vertical().id_salt("memory-inspector-scroll").max_height(240.0).show(ui, |ui| {
                        for row in &cache.rows {
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if tip_icon_button(ui, icon::TRASH, "Delete memory entry", true).clicked() {
                                        mutate_del = Some(row.clone());
                                    }
                                    if ui
                                        .small_button(if row.pin { "Unpin" } else { "Pin" })
                                        .on_hover_text(if row.pin { "Unpin entry" } else { "Pin entry so it stays in memory" })
                                        .clicked()
                                    {
                                        mutate_pin = Some((row.clone(), !row.pin));
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.label(RichText::new(format!("[{}]", row.namespace)).font(mono(11.0)).color(p().faint));
                                        ui.add(egui::Label::new(RichText::new(&row.key).font(medium(12.0)).color(p().text)).truncate());
                                        ui.add(egui::Label::new(RichText::new(&row.project_name).size(11.0).color(p().faint)).truncate());
                                    });
                                });
                            });
                            let preview: String = row.value.chars().take(160).collect::<String>().replace('\n', " ");
                            ui.add(egui::Label::new(RichText::new(preview).size(12.0).color(p().muted)).wrap());
                            ui.add_space(6.0);
                        }
                    });
                }
            }
        });
        let filter_now = (cache.query.clone(), cache.ns.clone());
        if cache.open && (toggled || cache.last_filter.as_ref() != Some(&filter_now)) {
            cache.last_filter = Some(filter_now);
            if cache.in_flight {
                cache.pending_refresh = true;
            } else {
                cache.in_flight = true;
                let seq = next_seq(&mut cache);
                let (core, r_slot, ctx, q, ns) = (self.core.clone(), cache.rows_slot.clone(), ui.ctx().clone(), cache.query.clone(), cache.ns.clone());
                std::thread::spawn(move || {
                    *r_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, core.browse_memory(&q, ns.as_deref(), 50)));
                    ctx.request_repaint();
                });
            }
        }
        if let Some((row, pin)) = mutate_pin {
            let seq = next_seq(&mut cache);
            cache.in_flight = true;
            let (core, s_slot, r_slot, ctx, q, ns) = (self.core.clone(), cache.slot.clone(), cache.rows_slot.clone(), ui.ctx().clone(), cache.query.clone(), cache.ns.clone());
            std::thread::spawn(move || {
                core.set_memory_pin(&row.project_id, &row.namespace, &row.key, &row.scope, pin);
                *s_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, core.memory_stats()));
                *r_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, core.browse_memory(&q, ns.as_deref(), 50)));
                ctx.request_repaint();
            });
        }
        if let Some(row) = mutate_del {
            let seq = next_seq(&mut cache);
            cache.in_flight = true;
            let (core, s_slot, r_slot, ctx, q, ns) = (self.core.clone(), cache.slot.clone(), cache.rows_slot.clone(), ui.ctx().clone(), cache.query.clone(), cache.ns.clone());
            std::thread::spawn(move || {
                core.delete_memory(&row.project_id, &row.namespace, &row.key, &row.scope);
                *s_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, core.memory_stats()));
                *r_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, core.browse_memory(&q, ns.as_deref(), 50)));
                ctx.request_repaint();
            });
        }
        if cleared {
            let seq = next_seq(&mut cache);
            cache.in_flight = true;
            cache.pending_refresh = false;
            cache.stats = Some(crate::memory::Stats::default());
            cache.rows.clear();
            cache.at = Some(Instant::now());
            let (core, slot, rows_slot, ctx) = (self.core.clone(), cache.slot.clone(), cache.rows_slot.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                core.clear_memory();
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, core.memory_stats()));
                *rows_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, Vec::new()));
                ctx.request_repaint();
            });
        }
        ui.data_mut(|d| d.insert_temp(id, cache));
    }

    fn recent_runs(&self, ui: &mut Ui) {
        #[derive(Clone, Default)]
        struct Runs {
            slot: Arc<Mutex<Option<Vec<serde_json::Value>>>>,
            rows: Vec<serde_json::Value>,
            /// Worker turns started and workers idle when the logs were last read: rows are only added when a turn ends.
            read_at: Option<(usize, u64, usize)>,
        }
        let id = egui::Id::new("recent-worker-runs");
        let mut runs = ui.data(|d| d.get_temp::<Runs>(id)).unwrap_or_default();
        if let Some(rows) = runs.slot.lock().unwrap().take() {
            runs.rows = rows;
        }
        let turns = {
            let st = self.core.lock();
            let workers = st.threads.iter().filter(|t| t.is_worker());
            (workers.clone().count(), workers.clone().map(|t| t.turn).sum::<u64>(), workers.filter(|t| !t.busy()).count())
        };
        if runs.read_at != Some(turns) {
            runs.read_at = Some(turns);
            let (core, slot, ctx) = (self.core.clone(), runs.slot.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                *slot.lock().unwrap() = Some(core.recent_runs(12));
                ctx.request_repaint();
            });
        }
        let rows: Vec<_> = {
            let st = self.core.lock();
            runs.rows.iter().take(12).map(|r| (r, model_label(&st, r["model"].as_str().unwrap_or_default()))).collect()
        };
        let wide = ui.available_width() >= 460.0;
        let tokens = |r: &serde_json::Value, key: &str, unit: &str| RichText::new(format!("{:>5} {unit}", compact(r[key].as_u64().unwrap_or(0)))).font(mono(12.0)).color(p().muted);
        section(ui, "Recent worker runs", |ui| {
            ui.add_space(8.0);
            if rows.is_empty() {
                ui.label(RichText::new("No worker runs yet today").color(p().faint));
            }
            egui::Grid::new("recent-worker-runs-grid").spacing([12.0, 8.0]).show(ui, |ui| {
                for (r, model) in &rows {
                    ui.label(RichText::new(r["tier"].as_str().filter(|t| !t.is_empty()).unwrap_or("—")).color(p().text));
                    ui.horizontal(|ui| {
                        let prov = match r["provider"].as_str() {
                            Some("codex") => Provider::Codex,
                            Some("agy") => Provider::Agy,
            Some("copilot") => Provider::Copilot,
                            _ => Provider::Claude,
                        };
                        if wide {
                            ui.set_max_width(120.0);
                        }
                        ui.add(provider_logo(prov, 14.0));
                        if wide {
                            ui.add(egui::Label::new(RichText::new(model).color(p().muted)).truncate());
                        }
                    });
                    ui.label(tokens(r, "tokens_in", "in"));
                    ui.label(tokens(r, "tokens_out", "out"));
                    let secs = r["duration_ms"].as_u64().unwrap_or(0) / 1000;
                    let time = if secs < 60 { format!("{secs}s") } else { format!("{}m {:02}s", secs / 60, secs % 60) };
                    ui.label(RichText::new(format!("{time:>7}")).font(mono(12.0)).color(p().muted));
                    let end = r["end"].as_str().unwrap_or("done");
                    let (word, bad) = match end {
                        "completed" => ("done", false),
                        "failed" | "send_failed" => ("failed", true),
                        "stopped" | "stop_timed_out" => ("stopped", false),
                        other => (other, false),
                    };
                    ui.label(RichText::new(word).color(if bad { p().bad } else { p().faint }));
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
        });
        ui.data_mut(|d| d.insert_temp(id, runs));
    }

    fn about_page(&mut self, ui: &mut Ui) {
        let result = match self.updates.as_ref().map(|watch| &watch.state) {
            None => "Update checks disabled".into(),
            Some(UpdateState::Checking) => "Checking for updates…".into(),
            Some(UpdateState::Checked(Err(_))) => "Update check failed".into(),
            Some(UpdateState::Checked(Ok(Outcome::Current))) => "Up to date".into(),
            Some(UpdateState::Checked(Ok(Outcome::Available(version) | Outcome::Ready(version, _)))) => format!("Update available · {version}"),
        };
        let version = format!("Version {} · {result}", env!("CARGO_PKG_VERSION"));
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            app_mark(ui, 64.0);
            ui.label(RichText::new("Leo Code").font(medium(16.0)).color(p().text));
            ui.label(RichText::new(version).size(12.0).color(p().faint));
            if matches!(self.updates.as_ref().map(|w| &w.state), Some(UpdateState::Checking)) {
                loading_spinner(ui, 12.0);
            }
        });

        let dir = crate::store::Store::default_dir();
        section(ui, "Updates", |ui| {
            let can_check = self.updates.is_some();
            if can_check {
                setting(ui, true, |ui| label_with_note(ui, "Updates", ""), |ui| {
                    let Some(watch) = &mut self.updates else { return };
                    if let UpdateState::Checked(Ok(Outcome::Ready(_, bundle))) = &watch.state {
                        if ui.add(primary_button("Restart to update")).clicked() {
                            let bundle = bundle.clone();
                            self.restart_into(ui.ctx(), bundle);
                        }
                        return;
                    }
                    let checked = matches!(&watch.state, UpdateState::Checked(_));
                    if ui.add_enabled(checked, egui::Button::new("Check now")).clicked() && watch.check.try_send(false).is_ok() {
                        watch.state = UpdateState::Checking;
                    }
                    if matches!(&watch.state, UpdateState::Checked(Ok(Outcome::Available(_)))) {
                        ui.hyperlink_to("View release", update::RELEASES);
                    }
                });
            }
            let mut prefs = self.core.lock().settings.clone();
            let saved = prefs.auto_update;
            let can_update = update::enabled();
            let (changed, mut reset) = (can_update && saved != DEFAULTS.auto_update, false);
            setting(ui, !can_check, |ui| reset = reset_label(ui, "Install updates automatically", "", changed), |ui| {
                ui.add_enabled_ui(can_update, |ui| {
                    if !can_update {
                        ui.multiply_opacity(0.45);
                    }
                    switch(ui, "Install updates automatically", &mut prefs.auto_update);
                });
            });
            if reset {
                prefs.auto_update = DEFAULTS.auto_update;
            }
            if prefs.auto_update != saved {
                self.core.save_settings(prefs);
            }
            let dir_str = dir.to_string_lossy();
            setting(
                ui,
                false,
                |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        setting_name(ui, "Data folder");
                        ui.add(egui::Label::new(RichText::new(dir_str.as_ref()).size(12.0).color(p().faint)).truncate())
                            .on_hover_text(dir_str.as_ref());
                    });
                },
                |ui| {
                    if ui.button("Show in Finder").clicked() {
                        let dir = dir.clone();
                        std::thread::spawn(move || {
                            let _ = Command::new("open").arg(dir).status();
                        });
                    }
                },
            );
        });
        self.diagnostics(ui, &dir);
    }

    fn diagnostics(&mut self, ui: &mut Ui, dir: &Path) {
        let providers = self.provider_checks(ui.ctx());
        self.diag.poll(ui.ctx());
        let (total, loaded, running) = {
            let st = self.core.lock();
            (st.threads.len(), st.threads.iter().filter(|t| t.loaded).count(), st.threads.iter().filter(|t| t.busy()).count())
        };
        let claude = self.core.claude.lock().unwrap().len();
        let codex = self.core.codex.lock().unwrap().is_some();
        let memory = self.diag.rss_kb.lock().unwrap().map_or("Checking".to_string(), |kb| format!("{:.0} MB", kb as f64 / 1024.0));
        let frame = if self.diag.dts.is_empty() {
            "Measuring".to_string()
        } else {
            format!("{:.1} ms", self.diag.dts.iter().sum::<f32>() / self.diag.dts.len() as f32 * 1000.0)
        };
        let rows = [
            ("Memory", memory),
            ("Threads", format!("{total} total · {loaded} loaded · {running} running")),
            ("Agent processes", format!("{claude} Claude · Codex server {}", if codex { "up" } else { "down" })),
            ("Frame interval", frame),
            ("UI pass · p95", self.diag.ui_p95().map_or_else(|| "Measuring".into(), |d| format!("{:.2} ms", d.as_secs_f64() * 1000.0))),
        ];
        let mut copy = false;
        section(ui, "Diagnostics", |ui| {
            for (i, (label, value)) in rows.iter().enumerate() {
                setting(ui, i == 0, |ui| label_with_note(ui, label, ""), |ui| {
                    ui.label(RichText::new(value).size(13.0).color(p().muted));
                });
            }
            setting(ui, false, |ui| label_with_note(ui, "Copy diagnostics", "Versions, counts, and recent log lines; never prompts or tokens"), |ui| {
                copy = ui
                    .add_enabled(self.diag.copy.is_none(), egui::Button::new("Copy"))
                    .on_hover_text("Copy versions, counts, and recent log lines")
                    .clicked();
            });
        });
        if copy {
            let mut text = format!("Leo {}\nmacOS {}\n", env!("CARGO_PKG_VERSION"), MACOS.get().map_or("unknown", |v| v.as_str()));
            for (label, value) in &rows {
                text += &format!("{label}: {value}\n");
            }
            text += &format!("Data folder: {}\n", dir.display());
            let info = providers.lock().unwrap().clone();
            for (i, (_, name)) in PROVIDERS.into_iter().enumerate() {
                let note = match info.as_ref().map(|info| &info[i]) {
                    None => "checking".to_string(),
                    Some(x) if !x.installed => "not installed".to_string(),
                    Some(x) => format!("{}{}", x.version, if x.signed_in { "" } else { " (not signed in)" }),
                };
                text += &format!("{name}: {note}\n");
            }
            let dir = dir.to_owned();
            self.diag.copy = Some(spawn_job(ui.ctx(), move || {
                if let Some((name, tail)) = log_tail(&dir) {
                    text += &format!("\nLast 30 lines of logs/{name}\n{tail}\n");
                }
                text
            }));
        }
    }

    fn finished_block(&self, ui: &mut Ui, storage: &Storage) -> (bool, Option<String>) {
        let (copies, mut remove, mut open) = (&storage.finished, false, None);
        if copies.is_empty() {
            return (false, None);
        }
        let sizes: Option<u64> = copies.iter().map(|copy| copy.size).sum();
        let size = sizes.map_or("Measuring…".into(), toast::decimal_size);
        let words = if copies.len() == 1 { "copy" } else { "copies" };
        setting(ui, false, |ui| label_with_note(ui, &format!("{} finished {words} · {size}", copies.len()), "Threads stay. A copy comes back if you write in it."), |ui| {
            if storage.removing {
                ui.label(RichText::new("Removing…").size(13.0).color(p().muted));
                loading_spinner(ui, 12.0);
            } else {
                remove = ui.button("Remove").clicked();
            }
        });
        let more = egui::Id::new("settings-finished-more");
        let all = ui.data(|d| d.get_temp::<bool>(more)).unwrap_or_default();
        let now = crate::core::unix_now();
        for copy in copies.iter().take(if all { copies.len() } else { 5 }) {
            let when = match copy.merged_at {
                Some(at) => format!("merged {}", history::age(now, at).to_lowercase()),
                None => format!("last used {}", history::age(now, copy.last_active).to_lowercase()),
            };
            let facts = [when.trim_end().to_string()].into_iter().chain(copy.size.map(toast::decimal_size)).collect::<Vec<_>>().join(" · ");
            let taken = self.core.terminal_in(&copy.path);
            let row = row_of(ui, 34.0, &format!("{}, {facts}", copy.name()), false, 0.0, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&facts).size(13.0).color(p().faint)).selectable(false));
                    if taken {
                        ui.add(egui::Label::new(RichText::new("A terminal is open in it").size(13.0).color(p().faint)).truncate().selectable(false));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(copy.name()).font(mono(12.5)).color(p().text)).truncate().selectable(false));
                    });
                });
            });
            if row.clicked() {
                open = Some(copy.thread.clone());
            }
        }
        if copies.len() > 5 && !all {
            let label = RichText::new(format!("Show {} more", copies.len() - 5)).size(13.0).color(p().muted);
            if ui.add(egui::Button::new(label).frame_when_inactive(false)).clicked() {
                ui.data_mut(|d| d.insert_temp(more, true));
            }
        }
        ui.add_space(10.0);
        (remove, open)
    }

    fn context_and_storage_section(&mut self, ui: &mut Ui, next: &mut crate::state::Settings) {
        let id = egui::Id::new("settings_storage");
        let cache = ui.ctx().data_mut(|data| data.get_temp_mut_or_insert_with::<Arc<Mutex<Storage>>>(id, Arc::default).clone());
        let storage = cache.lock().unwrap().clone();
        let (pending, usage) = (storage.pending, &storage.usage);
        let (mut clear, mut remove, mut open) = (false, false, None);
        section(ui, "Context & storage", |ui| {
            choice_setting(ui, true, "Lead cache duration", "Costs more to write than the 5-minute cache; cheaper when you come back within the hour. Applies to new agents.", &mut next.lead_cache_1h, &DEFAULTS.lead_cache_1h, &[(false, "5 min"), (true, "1 hour")]);
            switch_setting(ui, false, "Let agents manage context", "Agents can summarize earlier events and retrieve originals by tag.", &mut next.agent_context, DEFAULTS.agent_context);
            switch_setting(ui, false, "Auto-clear idle build files", "After 7 days, removes ignored target and node_modules folders in idle worktrees.", &mut next.auto_clear_build_files, DEFAULTS.auto_clear_build_files);
            setting(ui, false, |ui| label_with_note(ui, "Worktree build files", ""), |ui| {
                clear = ui.add_enabled(!pending, egui::Button::new("Clear build files")).clicked();
            });
            (remove, open) = self.finished_block(ui, &storage);
            let size = |bytes: Option<u64>| match bytes {
                Some(bytes) if bytes >= 1 << 30 => format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64),
                Some(bytes) => format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64),
                None => "Unavailable".into(),
            };
            ui.add_space(6.0);
            if let Some((data, worktrees)) = usage {
                ui.label(RichText::new(format!("Leo data · {}", size(*data))).size(12.0).color(p().muted));
                for (path, bytes) in worktrees {
                    ui.label(RichText::new(format!("{path} · {}", size(*bytes))).size(12.0).color(p().faint));
                }
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    loading_spinner(ui, 12.0);
                    ui.label(RichText::new("Calculating storage…").size(12.0).color(p().faint));
                });
            }
            ui.add_space(10.0);
        });
        let refresh = Duration::from_secs(30);
        let waited = storage.scanned.map_or(refresh, |at| at.elapsed());
        let held: Vec<PathBuf> = self.editor.unsaved_roots().into_iter().chain(self.preview.file().map(Path::to_path_buf)).collect();
        if remove {
            cache.lock().unwrap().removing = true;
            let (core, ctx, cache, held) = (self.core.clone(), ui.ctx().clone(), cache.clone(), held.clone());
            std::thread::spawn(move || {
                let removed = core.remove_finished(&storage.finished, &held);
                let mut storage = cache.lock().unwrap();
                storage.removing = false;
                storage.finished.retain(|copy| !removed.contains(&copy.path));
                if let Some((_, worktrees)) = &mut storage.usage {
                    worktrees.retain(|(path, _)| !removed.contains(path));
                }
                drop(storage);
                ctx.request_repaint();
            });
        } else if !pending && !storage.removing && (clear || waited >= refresh) {
            cache.lock().unwrap().pending = true;
            let core = self.core.clone();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                if clear {
                    core.clean_worktrees(crate::core::unix_now(), true);
                }
                let mut finished = core.finished_copies(&held);
                {
                    let mut storage = cache.lock().unwrap();
                    if storage.finished.is_empty() {
                        storage.finished = finished.clone();
                    }
                }
                ctx.request_repaint();
                let mut usage = core.storage_usage();
                for copy in &mut finished {
                    copy.size = usage.1.iter().find(|(path, _)| *path == copy.path).and_then(|(_, size)| *size).or(Some(0));
                }
                usage.1.retain(|(path, _)| Path::new(path).exists());
                finished.retain(|copy| Path::new(&copy.path).exists());
                let mut storage = cache.lock().unwrap();
                (storage.scanned, storage.pending) = (Some(Instant::now()), false);
                if !storage.removing {
                    (storage.finished, storage.usage) = (finished, Some(usage));
                }
                drop(storage);
                ctx.request_repaint();
            });
        } else if !pending {
            ui.ctx().request_repaint_after(refresh.saturating_sub(waited));
        }
        if let Some(thread) = open {
            let project = self.core.lock().thread(&thread).map(|t| t.project.clone());
            if let Some(project) = project {
                self.open_thread(project, thread);
            }
        }
    }

    fn general_page(&mut self, ui: &mut Ui) {
        let saved = self.core.lock().settings.clone();
        let mut next = saved.clone();
        section(ui, "Sending", |ui| {
            choice_setting(ui, true, "Send message with", "", &mut next.send_on_enter, &DEFAULTS.send_on_enter, &[(false, "⌘↵"), (true, "Enter")]);
            let note = match (next.steer_mid_turn, next.send_on_enter) {
                (false, _) => "Your message waits until the agent is done. ⌘↵ sends it now.",
                (true, true) => "Your message reaches the agent after its current step. ⌘↵ makes it wait instead.",
                (true, false) => "⌘↵ reaches the agent after its current step. ↵ makes it wait.",
            };
            choice_setting(ui, false, "While agent is working", note, &mut next.steer_mid_turn, &DEFAULTS.steer_mid_turn, &[(false, "Queue"), (true, "Steer")]);
            switch_setting(ui, false, "Check spelling", "", &mut next.check_spelling, DEFAULTS.check_spelling);
            switch_setting(ui, false, "Suggest my next message", "Uses a little of your plan after each reply", &mut next.suggest_next, DEFAULTS.suggest_next);
        });
        self.notification_settings(ui, &mut next);
        section(ui, "This Mac", |ui| {
            choice_setting(ui, true, "Times", "", &mut next.clock_24h, &DEFAULTS.clock_24h, &[(false, "12-hour"), (true, "24-hour")]);
            switch_setting(ui, false, "Swipe to go back", "", &mut next.swipe_back, DEFAULTS.swipe_back);
            switch_setting(ui, false, "Keep Mac awake while agents work", "", &mut next.keep_awake, DEFAULTS.keep_awake);
        });
        section(ui, "Commits and pull requests", |ui| {
            choice_setting(ui, true, "Merge with", "", &mut next.merge_method, &DEFAULTS.merge_method, &crate::state::MergeMethod::ALL);
            switch_setting(ui, false, "Follow the project's pull request template", "", &mut next.pr_template, DEFAULTS.pr_template);
            if let Some(text) = rules_field(ui, "", &saved.write_rules, ("How to write them", "Short titles. Mention the ticket number.")) {
                next.write_rules = text;
            }
        });
        self.core.merge_settings(&saved, next);
    }

    fn threads_page(&mut self, ui: &mut Ui) {
        let saved = self.core.lock().settings.clone();
        // The chips edit the composer's choice, so they borrow those fields for the default and give them back.
        let draft = (
            self.provider,
            std::mem::replace(&mut self.model, saved.model.clone()),
            std::mem::replace(&mut self.effort, saved.effort.clone()),
        );
        self.provider = saved.provider();
        let mut next = saved.clone();
        section(ui, "New threads", |ui| {
            let first = (&DEFAULTS.model, &DEFAULTS.effort);
            let changed = (&saved.model, &saved.effort) != first && saved.prefs(DEFAULTS.provider()).enabled;
            let mut reset = false;
            setting(ui, true, |ui| reset = reset_label(ui, "Default model & effort", "", changed), |ui| {
                self.model_menu(ui, Approve::Everywhere, &Provider::ALL);
                if let Some(&chip) = self.hot.get("model-chip") {
                    self.hot.insert("settings-model-chip", chip);
                }
            });
            if reset {
                (self.provider, self.model, self.effort) = (DEFAULTS.provider(), DEFAULTS.model.clone(), DEFAULTS.effort.clone());
            }
            let picked = (self.provider, std::mem::replace(&mut self.model, draft.1), std::mem::replace(&mut self.effort, draft.2));
            self.provider = draft.0;
            if picked.1 != saved.model || picked.2 != saved.effort {
                self.unseed_choice();
                (self.provider, self.model, self.effort) = picked.clone();
                let current = self.core.lock().settings.clone();
                self.core.save_settings(crate::state::Settings { model: picked.1, effort: picked.2, ..current });
            }
            choice_setting(ui, false, "New threads start in", "A separate copy keeps a thread's edits away from your folder. A project can have its own choice.", &mut next.separate_copy, &DEFAULTS.separate_copy, &[(false, "This folder"), (true, "Separate copy")]);
            choice_setting(ui, false, "New copies start from", "The code a separate copy begins with. Uses your folder when offline.", &mut next.fresh_copies, &DEFAULTS.fresh_copies, &[(true, "Latest main"), (false, "This folder")]);
            choice_setting(ui, false, "Reply style", "", &mut next.terse_replies, &DEFAULTS.terse_replies, &[(true, "Short"), (false, "Standard")]);
            switch_setting(ui, false, "Continue open plans", "Nudges an agent that stops with steps left, up to 10 times per message", &mut next.auto_continue, DEFAULTS.auto_continue);
        });
        section(ui, "In a chat", |ui| {
            choice_setting(ui, true, "Open chats at", "", &mut next.open_at_last, &DEFAULTS.open_at_last, &[(false, "The end"), (true, "My last message")]);
            let mut tools = if next.tools_hidden { 2 } else { u8::from(next.tools_open) };
            choice_setting(ui, false, "Tool activity", "The commands and edits an agent makes. Hidden leaves only replies, approvals and problems.", &mut tools, &0, &[(0, "Folded"), (1, "Open"), (2, "Hidden")]);
            (next.tools_open, next.tools_hidden) = (tools == 1, tools == 2);
        });
        section(ui, "Finished threads", |ui| {
            choice_setting(ui, true, "Settle after", "Threads with nothing new for this long fold under Settled in the sidebar. A merged or closed pull request settles its thread at once.", &mut next.settle_days, &DEFAULTS.settle_days, &[(0, "Never"), (1, "1 day"), (3, "3 days"), (7, "7 days")]);
        });
        self.core.merge_settings(&saved, next);
    }

    fn agent_settings(&mut self, ui: &mut Ui) {
        let saved = self.core.lock().settings.clone();
        let mut next = saved.clone();
        section(ui, "Permissions", |ui| {
            choice_setting(ui, true, "Command approvals", "Run freely still asks before a command that could lose work or reach your secrets.", &mut next.autonomous, &DEFAULTS.autonomous, &[(false, "Ask first"), (true, "Run freely")]);
            switch_setting(ui, false, "Let agents use this Mac", "Agents can take screenshots, click and type. Needs Screen Recording and Accessibility permission from macOS.", &mut next.computer_use, DEFAULTS.computer_use);
        });
        section(ui, "Workers", |ui| {
            choice_setting(ui, true, "Close idle agents after", "Frees memory. The agent picks up where it was on your next message. Codex always closes after 2 minutes.", &mut next.idle_minutes, &DEFAULTS.idle_minutes, &[(5, "5 min"), (10, "10 min"), (30, "30 min")]);
            choice_setting(ui, false, "Agents running at once", "Workers wait past this. Your own messages always start.", &mut next.max_procs, &DEFAULTS.max_procs, &[(4, "4"), (10, "10"), (20, "20")]);
            switch_setting(ui, false, "Choose models by task", "Small tasks go to a cheaper model and hard ones to a stronger one, across all your providers.", &mut next.task_routing, DEFAULTS.task_routing);
        });
        let enabled_providers: Vec<Provider> = next.normalized_order().into_iter().filter(|&p| next.prefs(p).enabled).collect();
        if next.task_routing && !enabled_providers.is_empty() {
            section(ui, "Default models by task", |ui| {
                for (i, (tier, label, use_for)) in [
                    ("small", "Small", "Search, renames, running tests"),
                    ("medium", "Medium", "Normal multi-file work, the default"),
                    ("large", "Large", "Design, hard bugs, anything that failed"),
                ]
                .into_iter()
                .enumerate()
                {
                    let (pref, _, _) = crate::mcp::route(tier, None, "default").expect("known tier");
                    let chosen = if enabled_providers.contains(&pref) { pref } else { enabled_providers[0] };
                    let picked = if chosen == Provider::Codex { crate::mcp::codex_tier_model(&self.core, tier) } else { "default".into() };
                    let st = self.core.lock();
                    let (provider, model, effort) = crate::mcp::route(tier, Some(chosen), &picked).expect("known tier");
                    let model = format!("{} · {}", model_label(&st, model), effort_label(effort));
                    drop(st);
                    setting(
                        ui,
                        i == 0,
                        |ui| {
                            override_lead(ui, label, false, |ui| quiet(ui, use_for, p().faint));
                        },
                        |ui| {
                            ui.add(provider_logo(provider, 14.0));
                            ui.add(egui::Label::new(RichText::new(model).color(p().muted)).truncate());
                        },
                    );
                }
            });
        }
        self.profiles_section(ui, &mut next);
        let (toggle, advanced) = disclosure(ui, "Advanced", "Context, storage, memory, and recent runs", aimed_at(ui.ctx(), &ADVANCED));
        self.hot.insert("settings-advanced", toggle);
        if advanced {
            self.context_and_storage_section(ui, &mut next);
        }
        self.core.merge_settings(&saved, next);
        if advanced {
            self.memory_section(ui);
            self.recent_runs(ui);
        }
    }

    pub(super) fn settings_page(&mut self, ui: &mut Ui) {
        let tab = self.settings_tab.min(SETTINGS_TABS.len() - 1);
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new("Settings  /").font(medium(15.0)).color(p().faint));
                ui.label(RichText::new(SETTINGS_TABS[tab].1).font(medium(15.0)).color(p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let close = tip_icon_button(ui, icon::X, "Close settings", true);
                    self.hot.insert("settings-close", close.rect);
                    if close.clicked() {
                        self.show_settings = false;
                    }
                });
            });
        });
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
        ui.spacing_mut().item_spacing.y = gap;
        {
            super::thread::page_scroll(ui, ("settings-scroll", tab), false, |ui| {
                column(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let id = egui::Id::new("settings-tab-shown");
                    let since = ui.data(|d| d.get_temp::<(usize, Instant)>(id)).filter(|(shown, _)| *shown == tab).map_or_else(Instant::now, |(_, since)| since);
                    ui.data_mut(|d| d.insert_temp(id, (tab, since)));
                    let settled = reveal(ui.ctx(), since, BASE);
                    ui.multiply_opacity(settled);
                    ui.add_space((1.0 - settled) * 6.0);
                    match tab {
                        0 => self.general_page(ui),
                        THREADS_TAB => self.threads_page(ui),
                        1 => self.providers_page(ui),
                        SCHEDULES_TAB => self.schedules_page(ui),
                        RULES_TAB => self.rules_page(ui),
                        CONNECTORS_TAB => {
                            self.tickets_section(ui);
                            self.tools_section(ui);
                        }
                        AGENTS_TAB => self.agent_settings(ui),
                        3 => self.shortcuts_page(ui),
                        5 => self.appearance_page(ui),
                        6 => self.projects_page(ui),
                        ENVIRONMENTS_TAB => self.environments_page(ui),
                        _ => self.about_page(ui),
                    }
                    ui.add_space(24.0);
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_run_turns_on_whoever_is_signed_in_once() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let mut info: [ProviderInfo; Provider::ALL.len()] = Default::default();
        info[2].signed_in = true;
        info[3].signed_in = true;
        app.turn_on_found(&info);
        let settings = app.core.lock().settings.clone();
        assert!(settings.agy.enabled && settings.copilot.enabled);
        let mut off = settings;
        off.copilot.enabled = false;
        app.core.save_settings(off);
        app.turn_on_found(&info);
        assert!(!app.core.lock().settings.copilot.enabled);
    }

    #[test]
    fn a_cli_installed_outside_the_path_is_remembered_by_its_location() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.core.update(|st| st.settings.codex.path = "/mine/codex".into());
        let mut info: [ProviderInfo; Provider::ALL.len()] = Default::default();
        for (at, name) in [(0, "claude"), (1, "codex")] {
            info[at].binary = Some(PathBuf::from(format!("/home/.local/bin/{name}")));
            info[at].off_path = true;
        }
        app.providers = Some(Arc::new(Mutex::new(Some(info))));
        app.signed_in();
        let settings = app.core.lock().settings.clone();
        assert_eq!(settings.claude.path, "/home/.local/bin/claude");
        assert_eq!(settings.codex.path, "/mine/codex");
        assert_eq!(settings.agy.path, "");
        let info = app.providers.as_ref().unwrap().lock().unwrap().clone().unwrap();
        assert!(info[0].path == settings.claude.path && !info[0].off_path);
    }

    #[test]
    fn writing_rules_typed_in_either_box_are_kept_when_the_page_goes() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let ctx = egui::Context::default();
        let typed = |owner: &str, text: &str| ctx.data_mut(|d| d.insert_temp(egui::Id::new(RULES_DRAFT), (owner.to_string(), text.to_string())));
        let rules = |of: &str| app.core.lock().write_rules(of).to_string();
        typed("", " Short titles. ");
        app.settle_rules(&ctx, Some(0));
        assert_eq!(rules(&project), "");
        app.settle_rules(&ctx, Some(PROJECTS_TAB));
        assert_eq!(rules(&project), "Short titles.");
        typed(&project, "Lower case.");
        app.settle_rules(&ctx, Some(PROJECTS_TAB));
        assert_eq!(rules(&project), "Short titles.");
        app.settle_rules(&ctx, None);
        assert_eq!((rules(&project), rules("")), ("Lower case.".into(), "Short titles.".into()));
        typed(&project, "  ");
        app.settle_rules(&ctx, None);
        assert!(app.core.lock().project(&project).unwrap().overrides.is_empty());
    }

    #[test]
    fn install_commands_are_plain_https_one_liners_without_sudo() {
        for provider in Provider::ALL {
            let command = install_command(provider);
            assert!(command.starts_with("curl -fsSL https://") && command.lines().count() == 1, "{command}");
            assert!(!command.contains("sudo") && !command.contains("http://"), "{command}");
        }
    }

    #[test]
    fn provider_checks_wait_for_the_provider_page_and_reuse_the_result() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        core.update(|st| {
            st.settings.claude.path = "/bin/echo".into();
            st.settings.codex.path = "/bin/echo".into();
            st.settings.agy.path = "/bin/echo".into();
            st.settings.copilot.path = "/bin/echo".into();
            st.settings.codex.enabled = false;
        });
        let mut app = App::new(core, lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let _ = ctx.run_ui(Default::default(), |ui| app.settings_page(ui));
        assert!(app.providers.is_none());
        app.settings_tab = 1;
        let _ = ctx.run_ui(Default::default(), |ui| app.settings_page(ui));
        let slot = app.providers.clone().unwrap();
        assert!(Arc::ptr_eq(&slot, &app.provider_checks(&ctx)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while slot.lock().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(slot.lock().unwrap().as_ref().unwrap().iter().all(|p| p.path == "/bin/echo"));
    }

    #[test]
    fn provider_rows_follow_the_drag_slide_and_save_the_order() {
        use Provider::{Agy, Claude, Codex};

        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.providers = Some(Arc::new(Mutex::new(Some(std::array::from_fn(|_| ProviderInfo::default())))));
        app.models_requested = true;
        app.settings_tab = 1;
        let initial = [Agy, Claude, Codex];
        app.core.update(|state| state.settings.provider_order = initial.to_vec());

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|style| style.animation_time = BASE);
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab-shown"), (1usize, Instant::now() - Duration::from_secs(1))));
        let mut time = 0.0;
        let seen = std::cell::RefCell::new(std::collections::HashMap::new());
        let mut frame = |app: &mut App, events, elapsed| {
            time += elapsed;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(860.0, 800.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                app.settings_page(ui);
                for provider in [Agy, Claude, Codex] {
                    if let Some(row) = ui.ctx().read_response(provider_handle(provider)) {
                        seen.borrow_mut().insert(provider.name(), row.rect.center());
                    }
                }
            });
        };
        let handle = |provider: Provider| seen.borrow()[provider.name()];
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for _ in 0..3 {
            frame(&mut app, vec![], 0.3);
        }
        let origin = handle(Agy);
        let claude = handle(Claude);
        frame(&mut app, vec![egui::Event::PointerMoved(origin)], 0.02);
        let grip = provider_handle(Agy);
        assert!(ctx.read_response(grip).unwrap().contains_pointer(), "handle at {:?}, pointer at {origin:?}", handle(Agy));
        frame(&mut app, vec![button(origin, true)], 0.02);
        let nearby = origin + egui::vec2(0.0, 18.0);
        frame(&mut app, vec![egui::Event::PointerMoved(nearby)], 0.02);
        assert_eq!(ctx.dragged_id(), Some(grip));
        assert!((handle(Agy).y - nearby.y).abs() < 1.0, "handle at {:?}, pointer at {nearby:?}", handle(Agy));
        assert_eq!(app.core.lock().settings.provider_order, initial);

        let target = handle(Codex) + egui::vec2(0.0, 20.0);
        frame(&mut app, vec![egui::Event::PointerMoved(target)], 0.02);
        assert_eq!(app.core.lock().settings.provider_order, [Claude, Codex, Agy]);
        frame(&mut app, vec![], 0.02);
        assert!((handle(Agy).y - target.y).abs() < 1.0);
        frame(&mut app, vec![], 0.06);
        assert!(handle(Claude).y < claude.y && handle(Claude).y > origin.y);
        frame(&mut app, vec![button(target, false)], 0.02);
        assert!((handle(Agy).y - target.y).abs() < 1.0);
        frame(&mut app, vec![], 0.3);
        assert!((handle(Agy).y - (origin.y + 2.0 * PROVIDER_ROW_HEIGHT)).abs() < 1.0);
        assert_eq!(crate::store::Store::open(dir.0.clone()).load().settings.provider_order, [Claude, Codex, Agy]);

        ctx.memory_mut(|memory| memory.request_focus(provider_handle(Agy)));
        let up = egui::Event::Key { key: Key::ArrowUp, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        frame(&mut app, vec![up], 0.02);
        assert_eq!(app.core.lock().settings.provider_order, [Claude, Agy, Codex]);
    }

    #[test]
    fn opening_and_leaving_project_settings_saves_nothing() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        let project = core.open_project("/tmp/leo-set");
        let stored = Overrides { model: Some((Provider::Claude, "default".into(), "ultra".into())), ..Default::default() };
        core.set_project_overrides(&project, stored.clone());
        core.set_project_setup(&project, "npm ci");
        let mut app = App::new(core, lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        app.open_project_settings(&ctx, &project);
        for _ in 0..3 {
            let _ = ctx.run_ui(Default::default(), |ui| app.settings_page(ui));
        }
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(SETUP_DRAFT), (project.clone(), " npm ci ".to_string())));
        app.settle_setup(&ctx);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(SETUP_DRAFT), ("gone".to_string(), "make".to_string())));
        app.settle_setup(&ctx);
        assert_eq!(app.core.lock().project(&project).unwrap().overrides, stored);
        assert_eq!(ctx.data(|d| d.get_temp::<Instant>(egui::Id::new(SAVED_AT))), None);
    }

    #[test]
    fn every_tab_is_in_the_menu_once_and_search_finds_settings_by_what_they_hold() {
        let mut listed: Vec<usize> = SETTINGS_NAV.iter().flat_map(|(_, tabs)| tabs.iter().copied()).collect();
        listed.sort_unstable();
        assert_eq!(listed, (0..SETTINGS_TABS.len()).collect::<Vec<_>>());
        let found = |query| (0..SETTINGS_TABS.len()).filter(|&i| tab_matches(i, query)).collect::<Vec<_>>();
        assert_eq!(found(" Theme "), [5]);
        assert_eq!(found("codex"), [1, THREADS_TAB]);
        assert_eq!(found("squash"), [0]);
        assert_eq!(found("idle agents"), [AGENTS_TAB]);
        assert_eq!(found("tailscale"), [ENVIRONMENTS_TAB]);
        assert_eq!(found("").len(), SETTINGS_TABS.len());
        assert!(found("zzz").is_empty());
    }

    #[test]
    fn a_profile_is_saved_only_with_a_name_of_its_own() {
        let named = |name: &str| crate::state::Profile { name: name.into(), ..Default::default() };
        let mut saved = vec![named("review"), named("tests")];
        let form = |at, name| ProfileForm { at, profile: named(name), ..Default::default() };
        assert!(form(None, "  ").place(&mut saved).is_err());
        assert!(form(None, " review ").place(&mut saved).is_err());
        assert!(form(Some(1), "review").place(&mut saved).is_err());
        assert_eq!(saved, [named("review"), named("tests")]);
        form(Some(0), "review").place(&mut saved).unwrap();
        form(Some(1), " checks ").place(&mut saved).unwrap();
        form(None, "docs").place(&mut saved).unwrap();
        assert_eq!(saved, [named("review"), named("checks"), named("docs")]);
        let mut read_only = form(Some(0), "docs");
        read_only.profile.scout = true;
        assert!(read_only.place(&mut saved).is_err());
        assert_eq!(saved[0], crate::state::Profile { scout: true, ..named("review") });
    }

    #[test]
    fn an_unfinished_new_profile_is_still_there_after_leaving_the_page() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.providers = Some(Arc::new(Mutex::new(Some(std::array::from_fn(|_| ProviderInfo::default())))));
        app.models_requested = true;
        (app.show_settings, app.settings_tab) = (true, AGENTS_TAB);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let frame = |app: &mut App, key: Option<Key>| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1400.0));
            let events = key.map(|key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }).into_iter().collect();
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| app.settings_modal(ui.ctx()));
        };
        let draft = || ctx.data(|d| d.get_temp::<ProfileForm>(egui::Id::new(PROFILE_DRAFT)));
        let mut form = ProfileForm::new(&ctx, None, Default::default());
        form.profile.instructions = "Find real bugs".into();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(PROFILE_DRAFT), form));
        frame(&mut app, None);
        app.settings_tab = 0;
        frame(&mut app, None);
        app.settings_tab = AGENTS_TAB;
        frame(&mut app, Some(Key::Escape));
        for _ in 0..3 {
            frame(&mut app, None);
        }
        assert!(!app.show_settings);
        app.show_settings = true;
        frame(&mut app, None);
        assert_eq!(draft().unwrap().profile.instructions, "Find real bugs");
        let empty = ProfileForm::new(&ctx, None, Default::default());
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(PROFILE_DRAFT), empty));
        frame(&mut app, None);
        frame(&mut app, Some(Key::Escape));
        for _ in 0..3 {
            frame(&mut app, None);
        }
        assert!(app.show_settings && draft().is_none());
    }

    #[test]
    fn shortcuts_split_into_one_cap_per_key() {
        assert_eq!(keycaps("⇧⌘O"), ["⇧", "⌘", "O"]);
        assert_eq!(keycaps("⌃`"), ["⌃", "`"]);
        assert_eq!(keycaps("Ctrl+Shift+Tab"), ["Ctrl", "Shift", "Tab"]);
        assert_eq!(keycaps("esc"), ["esc"]);
    }

    #[test]
    fn shortcut_groups_cover_every_binding_and_search_uses_the_current_keys() {
        let keys = Keys::new(&[("NewThread".into(), "cmd+shift+N".into())].into());
        let [threads, in_thread, window] = shortcut_rows(&keys, false, "");
        let listed = threads.iter().chain(&in_thread).chain(&window).collect::<Vec<_>>();
        assert_eq!(listed.len(), SHORTCUTS.len());
        for (bound, label) in SHORTCUTS {
            let entry = listed.iter().find(|row| row.label == *label).unwrap();
            let action = match bound {
                Bound::Set(action, ..) => Some(*action),
                Bound::Fixed(_) => None,
            };
            assert_eq!(entry.action, action);
        }
        assert!(threads.iter().any(|row| row.keys == "Ctrl+Shift+Tab"));
        assert!(in_thread.iter().any(|row| row.action == Some(Action::Find)));
        assert!(window.iter().any(|row| row.action == Some(Action::Settings)));
        let [threads, _, _] = shortcut_rows(&keys, false, "⇧⌘n");
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].action, Some(Action::NewThread));
        let [_, in_thread, _] = shortcut_rows(&keys, true, "new line");
        assert_eq!(in_thread.len(), 1);
        assert_eq!(in_thread[0].keys, "↵");
    }

    #[test]
    fn ui_profile_uses_only_recent_passes() {
        let mut diag = Diag::default();
        assert_eq!(diag.ui_p95(), None);
        for ms in (1..=140).rev() {
            diag.record_ui(Duration::from_millis(ms));
        }
        assert_eq!(diag.ui_p95(), Some(Duration::from_millis(114)));
    }

    #[test]
    fn auth_command_quotes_the_executable() {
        assert_eq!(auth_command(Path::new("/custom path/cli'copy"), "auth logout"), "'/custom path/cli'\\''copy' auth logout");
    }

    #[test]
    fn cli_terminates_a_process_that_exceeds_its_deadline() {
        assert!(cli(Path::new("/bin/sleep"), &["10"], Duration::from_millis(100)).is_none());
        assert_eq!(cli(Path::new("/bin/echo"), &["ready"], Duration::from_secs(2)), Some((true, "ready".into())));
    }

    #[test]
    fn a_settings_window_that_is_leaving_lets_escape_through() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.03;
            let mut escape = false;
            let input = egui::RawInput { time: Some(time), predicted_dt: 0.03, events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                app.settings_modal(ui.ctx());
                escape |= ui.input(|i| i.key_pressed(Key::Escape));
            });
            out.textures_delta.clear();
            escape
        };
        app.show_settings = true;
        for _ in 0..8 {
            frame(&mut app, vec![]);
        }
        app.show_settings = false;
        frame(&mut app, vec![]);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(RESET_CONFIRM), "p".to_string()));
        let key = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        assert!(frame(&mut app, vec![key]));
    }

    #[test]
    fn setting_choice_is_single_row_when_wide_and_stacks_when_narrow() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let run = |width: f32| {
            let mut val = false;
            let (mut lead_rect, mut ctrl_rect) = (egui::Rect::NOTHING, egui::Rect::NOTHING);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0))),
                ..Default::default()
            };
            for _ in 0..3 {
                let mut out = ctx.run_ui(input.clone(), |ui| {
                    ui.set_width(width);
                    ui.push_id(width as i32, |ui| {
                        setting_choice(
                            ui,
                            true,
                            |ui| {
                                lead_rect = ui.label("Send message with").rect;
                            },
                            |ui| {
                                ctrl_rect = ui.scope(|ui| choice(ui, "Send", &mut val, &[(false, "⌘↵"), (true, "Enter")])).response.rect;
                            },
                        );
                    });
                });
                out.textures_delta.clear();
            }
            (lead_rect, ctrl_rect)
        };
        let (wide_lead, wide_ctrl) = run(680.0);
        assert!((wide_lead.center().y - wide_ctrl.center().y).abs() <= 1.0, "{wide_lead:?} vs {wide_ctrl:?}");
        assert!(wide_ctrl.left() > wide_lead.right(), "{wide_lead:?} vs {wide_ctrl:?}");
        let (narrow_lead, narrow_ctrl) = run(320.0);
        assert!(narrow_ctrl.top() >= narrow_lead.bottom(), "{narrow_lead:?} vs {narrow_ctrl:?}");
    }

    #[test]
    fn the_undo_arrow_shows_only_on_a_changed_setting_and_restores_it() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let frame = |size: &mut u8, on: &mut bool, events| {
            let out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                choice_setting(ui, true, "Size", "A note", size, &1, &[(1, "One"), (2, "Two")]);
                switch_setting(ui, false, "Sound", "", on, true);
            });
            out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == icon::ARROW_COUNTER_CLOCKWISE => Some(t.galley.rect.translate(t.pos.to_vec2()).center()),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let (mut size, mut on) = (1, true);
        assert!(frame(&mut size, &mut on, vec![]).is_empty());
        (size, on) = (2, false);
        for left in [1, 0] {
            let pos = frame(&mut size, &mut on, vec![])[0];
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                frame(&mut size, &mut on, vec![egui::Event::PointerMoved(pos), button]);
            }
            assert_eq!(frame(&mut size, &mut on, vec![]).len(), left);
        }
        assert_eq!((size, on), (1, true));
    }

    #[test]
    fn dragging_the_zoom_resizes_live_and_the_knob_stays_under_the_pointer() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let window = egui::vec2(1400.0, 300.0);
        let (mut zoom, mut knob) = (1.0_f32, 0.0);
        let mut frame = |zoom: &mut f32, screen: Option<f32>, button: Option<bool>| {
            let scale = ctx.zoom_factor();
            let at = egui::pos2(screen.unwrap_or(0.0) / scale, 10.0);
            let mut events = Vec::new();
            if screen.is_some() {
                events.push(egui::Event::PointerMoved(at));
            }
            if let Some(pressed) = button {
                events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            }
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, window / scale)), events, ..Default::default() };
            let _ = ctx.run_ui(input, |ui| {
                let left = ui.ctx().content_rect().center().x + 100.0;
                let row = egui::Rect::from_min_size(egui::pos2(left, 0.0), egui::vec2(260.0, 20.0));
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)));
                zoom_slider(&mut ui, zoom);
                let inset = row.height() / 2.5;
                knob = egui::lerp(left + inset..=left + 180.0 - inset, slider_fraction(*zoom * 100.0, &ZOOM)) * ui.ctx().zoom_factor();
                ui.ctx().set_zoom_factor(*zoom);
            });
            knob
        };
        frame(&mut zoom, None, None);
        let start = frame(&mut zoom, None, None);
        frame(&mut zoom, Some(start), None);
        frame(&mut zoom, Some(start), Some(true));
        assert_eq!(zoom, 1.0);
        let mut last = zoom;
        for step in 1..=12 {
            let pointer = start + 10.0 * step as f32;
            frame(&mut zoom, Some(pointer), None);
            let live = zoom;
            assert!(live >= last, "went back from {last} to {live}");
            for _ in 0..4 {
                let knob = frame(&mut zoom, None, None);
                assert_eq!(zoom, live, "moved while the pointer was still");
                assert!((knob - pointer).abs() < 20.0, "knob at {knob}, pointer at {pointer}");
            }
            last = live;
        }
        assert!(zoom > 1.15, "{zoom}");
        frame(&mut zoom, Some(0.0), None);
        frame(&mut zoom, None, None);
        assert_eq!(zoom, 0.8);
        frame(&mut zoom, Some(1390.0), None);
        frame(&mut zoom, None, Some(false));
        assert_eq!(zoom, 1.5);
        frame(&mut zoom, Some(0.0), None);
        frame(&mut zoom, None, None);
        assert_eq!(zoom, 1.5);
        zoom = 0.5;
        frame(&mut zoom, None, None);
        frame(&mut zoom, None, None);
        assert_eq!(zoom, 0.5, "only showing the slider keeps a size set with the keyboard");
    }

    #[test]
    fn setting_choice_settles_at_every_width() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in (300..760).step_by(4) {
            let (mut picked, mut passes) = (0, 0);
            for _ in 0..4 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width as f32, 400.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    ui.push_id(width, |ui| {
                        setting_choice(
                            ui,
                            true,
                            |ui| {
                                override_lead(ui, "Where new threads start", false, |ui| quiet(ui, "Project folder or separate worktree", p().faint));
                            },
                            |ui| {
                                choice(ui, "Start", &mut picked, &[(0, "Global"), (1, "This folder"), (2, "Separate copy")]);
                            },
                        );
                    });
                });
                out.textures_delta.clear();
                passes = out.platform_output.num_completed_passes;
            }
            assert_eq!(passes, 1, "still relaying out at width {width}");
        }
    }

    #[test]
    fn all_settings_tabs_render_without_overflow_with_reduced_motion() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.providers = Some(Arc::new(Mutex::new(Some(std::array::from_fn(|_| ProviderInfo::default())))));
        app.models_requested = true;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        crate::theme::follow_system(&ctx, "system", true);
        app.show_settings = true;
        for tab in 0..SETTINGS_TABS.len() {
            app.settings_tab = tab;
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(960.0, 720.0))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| app.settings_modal(ui.ctx()));
                out.textures_delta.clear();
            }
        }
    }

    #[test]
    fn a_found_setting_is_drawn_on_the_page_it_opens() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.providers = Some(Arc::new(Mutex::new(Some(std::array::from_fn(|_| ProviderInfo::default())))));
        app.models_requested = true;
        app.core.open_project(&dir.0.to_string_lossy());
        app.show_settings = true;
        for (tab, label, _) in FOUND {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            app.settings_tab = tab;
            aim_at(&ctx, label);
            let mut seen = Vec::new();
            for _ in 0..4 {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 720.0));
                let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| app.settings_modal(ui.ctx()));
                seen = out.shapes.iter().filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => Some((t.pos.y, s.clip_rect)),
                    _ => None,
                }).collect();
            }
            assert!(seen.iter().any(|(y, clip)| clip.y_range().contains(*y)), "{label} on tab {tab}: {seen:?}");
        }
    }

    #[test]
    fn settings_move_in_the_same_frame_as_the_trackpad() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.show_settings = true;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut at = 0.0;
        let mut title = |app: &mut App, phase: egui::TouchPhase, scroll: f32| {
            at += 1.0 / 60.0;
            let events = vec![egui::Event::PointerMoved(egui::pos2(600.0, 400.0)), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, scroll), phase, modifiers: Default::default() }];
            let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(960.0, 720.0)));
            let out = ctx.run_ui(egui::RawInput { time: Some(at), screen_rect: screen, events, ..Default::default() }, |ui| app.settings_modal(ui.ctx()));
            out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Check spelling" => Some(t.pos.y),
                _ => None,
            }).unwrap()
        };
        let still = (0..60).map(|_| title(&mut app, egui::TouchPhase::Start, 0.0)).last().unwrap();
        for moved in 1..=5 {
            let at = title(&mut app, egui::TouchPhase::Move, -12.0);
            assert!((at - (still - 12.0 * moved as f32)).abs() <= 1.0, "{at} {still}");
        }
    }
}

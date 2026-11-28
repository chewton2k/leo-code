use crate::core::Core;
use crate::git::FileChange;
use crate::state::*;
use crate::theme::*;
use eframe::egui::{self, Align, Color32, CornerRadius, Frame, Key, Layout, Margin, RichText, Sense, Stroke, Ui};
use egui_phosphor::regular as icon;
use std::collections::HashSet;
use std::sync::Arc;

pub struct App {
    core: Arc<Core>,
    _lock: std::fs::File,
    project: Option<String>,
    thread: Option<String>,
    draft: String,
    provider: Provider,
    model: String,
    effort: String,
    show_settings: bool,
    settings_tab: usize,
    seen_busy: std::collections::HashSet<String>,
    seen_waiting: std::collections::HashSet<String>,
    awake: Option<std::process::Child>,
    shown: Option<String>,
    changes_at: std::time::Instant,
    providers: Arc<std::sync::Mutex<Option<[ProviderInfo; 2]>>>,
    terminal_cmd: Option<String>,
    focus_composer: bool,
    models_requested: bool,
    show_changes: bool,
    show_terminal: bool,
    expanded: HashSet<String>,
    md: egui_commonmark::CommonMarkCache,
    changes: Option<Result<Vec<FileChange>, String>>,
    commit_msg: String,
    git_note: Option<Result<String, String>>,
    terminal: Option<crate::terminal::Terminal>,
    quitting: bool,
    first_frame: bool,
    shot: Option<String>,
    shot_sent: bool,
    driver: Option<crate::driver::Driver>,
    /// Screen rects of buttons the scripted driver can click, refreshed every frame.
    hot: std::collections::HashMap<&'static str, egui::Rect>,
}

impl App {
    pub fn new(core: Arc<Core>, lock: std::fs::File) -> Self {
        let st = core.lock();
        let settings = st.settings.clone();
        let thread = st.threads.iter().rev().find(|t| t.parent.is_none()).map(|t| t.id.clone());
        let project =
            thread.as_ref().and_then(|t| st.thread(t)).map(|t| t.project.clone()).or_else(|| st.projects.first().map(|p| p.id.clone()));
        drop(st);
        App {
            core,
            _lock: lock,
            project,
            thread,
            draft: String::new(),
            provider: settings.provider(),
            model: settings.model.clone(),
            effort: settings.effort.clone(),
            show_settings: false,
            settings_tab: 0,
            seen_busy: Default::default(),
            seen_waiting: Default::default(),
            awake: None,
            shown: None,
            changes_at: std::time::Instant::now(),
            providers: Default::default(),
            terminal_cmd: None,
            focus_composer: true,
            models_requested: false,
            show_changes: false,
            show_terminal: false,
            expanded: HashSet::new(),
            md: Default::default(),
            changes: None,
            commit_msg: String::new(),
            git_note: None,
            terminal: None,
            quitting: false,
            first_frame: true,
            shot: std::env::var("LEO_SHOT").ok(),
            shot_sent: false,
            driver: crate::driver::Driver::from_env(),
            hot: Default::default(),
        }
    }

    fn project_path(&self) -> Option<String> {
        let id = self.project.as_ref()?;
        self.core.lock().project(id).map(|p| p.path.clone())
    }

    fn open_project(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().set_title("Open project").pick_folder() {
            let id = self.core.open_project(&dir.to_string_lossy());
            self.select_project(id);
        }
    }

    fn select_project(&mut self, id: String) {
        if self.project.as_deref() != Some(&id) {
            self.terminal = None;
            self.changes = None;
        }
        self.project = Some(id);
        self.thread = None;
        self.focus_composer = true;
    }

    fn new_thread(&mut self) {
        self.thread = None;
        self.draft.clear();
        self.focus_composer = true;
    }

    fn send(&mut self) {
        let text = self.draft.trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(project) = self.project.clone() else { return };
        let id = match &self.thread {
            Some(t) => t.clone(),
            None => {
                let t = self.core.new_thread(&project, self.provider, &self.model, None);
                let effort = self.effort.clone();
                self.core.edit(&t, |x| x.effort = Some(effort));
                self.thread = Some(t.clone());
                t
            }
        };
        self.core.send(&id, &text);
        self.draft.clear();
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{KeyboardShortcut as K, Modifiers as M};
        let terminal_focused = self.terminal.as_ref().is_some_and(|t| t.focused);
        let settings = ctx.input_mut(|i| i.consume_shortcut(&K::new(M::COMMAND, Key::Comma)));
        if settings {
            self.toggle_settings();
        }
        let (n, o, d, j, tick, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&K::new(M::COMMAND, Key::N)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::O)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::D)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::J)),
                i.consume_shortcut(&K::new(M::CTRL, Key::Backtick)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::Enter)),
                !terminal_focused && i.consume_key(M::NONE, Key::Escape),
            )
        });
        if n {
            self.new_thread();
        }
        if o {
            self.open_project();
        }
        if d {
            self.toggle_changes();
        }
        if j {
            self.jump_waiting();
        }
        if tick {
            self.show_terminal = !self.show_terminal;
        }
        if enter {
            self.send();
        }
        if esc && self.show_settings {
            self.show_settings = false;
        } else if esc && let Some(t) = &self.thread {
            if self.core.lock().thread(t).is_some_and(|t| t.busy()) {
                self.core.stop(t);
            }
        }
    }

    fn toggle_settings(&mut self) {
        self.show_settings = !self.show_settings;
        if self.show_settings {
            check_providers(&self.providers);
        }
    }

    /// Select the next thread (sidebar order, wrapping) that is waiting for an approval.
    fn jump_waiting(&mut self) {
        fn walk<'a>(st: &'a State, id: &str, out: &mut Vec<&'a Thread>) {
            for c in st.threads.iter().filter(|c| c.parent.as_deref() == Some(id)) {
                out.push(c);
                walk(st, &c.id, out);
            }
        }
        let hit = {
            let st = self.core.lock();
            let mut order = vec![];
            for proj in &st.projects {
                for t in st.threads.iter().rev().filter(|t| t.project == proj.id && t.parent.is_none()) {
                    order.push(t);
                    walk(&st, &t.id, &mut order);
                }
            }
            let n = order.len();
            let start = order.iter().position(|t| Some(&t.id) == self.thread.as_ref()).map_or(0, |i| i + 1);
            (0..n).map(|k| order[(start + k) % n]).find(|t| t.status == Status::WaitingApproval).map(|t| (t.project.clone(), t.id.clone()))
        };
        if let Some((project, id)) = hit {
            self.project = Some(project);
            self.thread = Some(id);
        }
    }

    fn toggle_changes(&mut self) {
        self.show_changes = !self.show_changes;
        if self.show_changes {
            self.refresh_changes();
        }
    }

    fn refresh_changes(&mut self) {
        self.changes = self.project_path().map(|p| crate::git::changes(&p));
        self.changes_at = std::time::Instant::now();
    }
}

impl crate::driver::Host for App {
    fn open_dir(&mut self, dir: &str) {
        let id = self.core.open_project(dir);
        self.select_project(id);
    }
    fn set_provider(&mut self, provider: &str, model: &str) -> bool {
        self.provider = match provider {
            "claude" => Provider::Claude,
            "codex" => Provider::Codex,
            _ => return false,
        };
        self.model = model.to_string();
        true
    }
    fn set_commit_message(&mut self, text: &str) {
        self.commit_msg = text.to_string();
    }
    fn hot(&self) -> &std::collections::HashMap<&'static str, egui::Rect> {
        &self.hot
    }
    fn observe(&self) -> (String, usize, usize) {
        let st = self.core.lock();
        let t = self.thread.as_ref().and_then(|id| st.thread(id));
        let status = match t.map(|t| t.status) {
            Some(Status::Running) => "running",
            Some(Status::WaitingApproval) => "waiting",
            Some(Status::Idle) => "idle",
            Some(Status::Failed) => "failed",
            Some(Status::Cancelled) => "cancelled",
            None => "none",
        };
        let children = t.map(|t| st.descendants(&t.id).len()).unwrap_or(0);
        (status.to_string(), children, st.threads.len())
    }
    fn project_dir(&self) -> Option<String> {
        self.project_path()
    }
    fn screenshot(&mut self, path: String) {
        self.shot = Some(path);
        self.shot_sent = false;
    }
    fn quit(&mut self) {
        self.quitting = true;
    }
    fn shot_pending(&self) -> bool {
        self.shot.is_some()
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(mut d) = self.driver.take() {
            d.tick(self, ctx, raw);
            if self.quitting {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            self.driver = Some(d);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // AppKit resets the buttons on resize and full screen; re-place them every frame (cheap).
        crate::mac::place_traffic_lights(20.0, 30.0);
        if std::env::var("LEO_SIZE").is_ok() && self.first_frame {
            if let Some(n) = crate::mac::window_number() {
                eprintln!("leo: window id {n}");
            }
        }
        if self.driver.as_ref().is_some_and(|d| !d.done) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            crate::mac::hide_app();
        }
        let pending = self
            .core
            .lock()
            .threads
            .iter()
            .flat_map(|t| &t.items)
            .filter(|i| matches!(i.kind, Kind::Approval { answer: None, .. }))
            .count();
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        self.watch_agents(focused);
        crate::mac::set_badge(if pending > 0 && !focused { Some(pending.to_string()) } else { None }.as_deref());
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.hot.clear();
        let ctx = ui.ctx().clone();
        let theme = self.core.lock().settings.theme.clone();
        crate::theme::follow_system(&ctx, &theme);
        self.shortcuts(&ctx);
        self.sidebar(ui);
        if self.show_changes {
            // Agents change files under us; re-read at most every 2 s while the panel is open.
            if self.changes_at.elapsed() > std::time::Duration::from_secs(2) {
                self.refresh_changes();
            }
            self.changes_panel(ui);
        }
        if self.show_terminal {
            self.terminal_drawer(ui);
        }
        egui::CentralPanel::default().frame(Frame::new().fill(p().page)).show(ui, |ui| self.main(ui));
        if self.first_frame {
            self.first_frame = false;
            if let Some(t0) = std::env::var("LEO_T0").ok().and_then(|v| v.parse::<u128>().ok()) {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
                eprintln!("leo: first frame {:.1} ms after launch", (now.saturating_sub(t0)) as f64 / 1e6);
            }
        }
        self.screenshot(&ctx);
    }

    fn on_exit(&mut self) {
        self.terminal = None;
        self.core.shutdown();
    }
}

/// leo's ink-blot mark (from leo-cli's `leo-mark`), drawn in a square of `size`.
pub fn blot(ui: &mut Ui, size: f32, color: Color32) -> egui::Response {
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
fn window_drag(ui: &Ui, resp: &egui::Response) {
    if resp.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if resp.double_clicked() {
        let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
    }
}

/// One line icon per kind of tool call, from its summary line ("Bash cargo test", "$ ls", "leo.leo_run").
fn tool_icon(summary: &str) -> &'static str {
    let first = summary.split_whitespace().next().unwrap_or("");
    match first {
        "$" | "Bash" => icon::TERMINAL,
        "Read" | "NotebookRead" => icon::FILE_TEXT,
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => icon::PENCIL_SIMPLE,
        "Grep" | "Glob" | "ToolSearch" | "Search" => icon::MAGNIFYING_GLASS,
        "WebFetch" | "WebSearch" => icon::GLOBE,
        f if f.contains("leo_run") || f.starts_with("leo.") => icon::GIT_FORK,
        f if f.starts_with("mcp__") || f.contains('.') => icon::PLUG,
        _ => icon::FILE_TEXT,
    }
}

fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, color);
}

fn status_color(t: &Thread) -> Color32 {
    match t.status {
        Status::Running | Status::WaitingApproval => p().agent,
        Status::Failed => p().bad,
        Status::Idle if t.is_worker() && t.final_text.is_some() => p().good,
        _ => p().faint,
    }
}

fn keycap(ui: &mut Ui, s: &str) {
    let galley = ui.painter().layout_no_wrap(s.to_string(), mono(12.0), p().muted);
    let size = galley.size() + egui::vec2(8.0, 2.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size.x, 18.0), Sense::hover());
    ui.painter().rect_stroke(rect, 4, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, p().muted);
}

/// 12400 -> "12.4k", 310000 -> "310k", 1_500_000 -> "1.5M".
fn compact(n: u64) -> String {
    let (v, u) = if n < 1000 {
        return n.to_string();
    } else if n < 999_500 {
        (n as f64 / 1e3, "k")
    } else {
        (n as f64 / 1e6, "M")
    };
    if v >= 100.0 { format!("{v:.0}{u}") } else { format!("{v:.1}{u}") }
}

/// Local clock time of a unix timestamp, e.g. "3:10 pm", with a weekday when it is over 18 hours away.
fn clock(secs: i64) -> String {
    let (t, mut tm) = (secs as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    unsafe { libc::localtime_r(&t, &mut tm) };
    let h = tm.tm_hour;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let day = if secs - now > 18 * 3600 {
        format!("{} ", ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][tm.tm_wday.rem_euclid(7) as usize])
    } else {
        String::new()
    };
    format!("{day}{}:{:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, tm.tm_min, if h < 12 { "am" } else { "pm" })
}

const REVIEW_PROMPT: &str = "Review the uncommitted changes in this repository (run `git diff HEAD` and `git status`). List concrete bugs, risky changes and missing tests, most severe first, with file:line. Do not edit files.";

fn tag(s: &str) -> RichText {
    RichText::new(s).font(mono(12.0)).color(p().faint)
}

/// A full-width 32px row; returns the click response.
fn row(ui: &mut Ui, selected: bool, indent: f32, content: impl FnOnce(&mut Ui)) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 32.0), Sense::click());
    let bg = if selected {
        p().soft()
    } else if resp.hovered() {
        p().tint
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 8, bg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().agent), egui::StrokeKind::Inside);
    }
    let inner = rect.shrink2(egui::vec2(8.0, 0.0)).with_min_x(rect.min.x + 8.0 + indent);
    let mut row_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    row_ui.spacing_mut().item_spacing.x = 8.0;
    content(&mut row_ui);
    resp
}

impl App {
    fn sidebar(&mut self, ui: &mut Ui) {
        egui::Panel::left("sidebar")
            .show_separator_line(false)
            .exact_size(248.0)
            .resizable(false)
            .frame(Frame::new().fill(p().ground).inner_margin(Margin { left: 8, right: 8, top: 0, bottom: 12 }))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                // The leo mark is the one living mark: it breathes (opacity only) while any agent works.
                let working = self.core.lock().threads.iter().any(|t| t.busy());
                let ink = if working {
                    let t = ui.input(|i| i.time) as f32;
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                    p().text.gamma_multiply(0.55 + 0.45 * (0.5 + 0.5 * (t * std::f32::consts::TAU / 2.4).sin()))
                } else {
                    p().text
                };
                // The head shares the 52px top bar with the traffic lights, which leave in full screen.
                let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
                let (head, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click_and_drag());
                window_drag(ui, &resp);
                let mut head_ui = ui.new_child(egui::UiBuilder::new().max_rect(head).layout(Layout::left_to_right(Align::Center)));
                head_ui.add_space(if full || !cfg!(target_os = "macos") { 8.0 } else { 76.0 });
                head_ui.spacing_mut().item_spacing.x = 6.0;
                blot(&mut head_ui, 18.0, ink);
                head_ui.label(RichText::new("leo").font(medium(15.0)).color(p().text));
                head_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(8.0);
                    keycap(ui, "⌘N");
                });
                ui.add_space(4.0);
                if self.show_settings {
                    // Settings take over the sidebar, as in T3 and leo notes.
                    if row(ui, false, 0.0, |ui| {
                        ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::ARROW_LEFT).color(p().faint)));
                        ui.label(RichText::new("Back to threads").color(p().muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "esc"));
                    })
                    .clicked()
                    {
                        self.show_settings = false;
                    }
                    ui.add_space(12.0);
                    for (i, (glyph, name, _)) in SETTINGS_TABS.iter().enumerate() {
                        let on = self.settings_tab == i;
                        let r = row(ui, on, 0.0, |ui| {
                            ui.add_sized([16.0, 16.0], egui::Label::new(ico(glyph).color(if on { p().text } else { p().faint })));
                            ui.label(RichText::new(*name).color(if on { p().text } else { p().muted }));
                        });
                        self.hot.insert(["tab-general", "tab-providers", "tab-agents", "tab-shortcuts", "tab-about"][i], r.rect);
                        if r.clicked() {
                            self.settings_tab = i;
                        }
                    }
                    return;
                }
                if row(ui, false, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::PLUS).color(p().faint)));
                    ui.label(RichText::new("New thread").color(p().muted));
                })
                .clicked()
                {
                    self.new_thread();
                }
                if row(ui, false, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::FOLDER_SIMPLE).color(p().faint)));
                    ui.label(RichText::new("Open project").color(p().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "⌘O"));
                })
                .clicked()
                {
                    self.open_project();
                }
                let (projects, threads): (Vec<Project>, Vec<Thread>) = {
                    let st = self.core.lock();
                    (st.projects.clone(), st.threads.iter().map(|t| Thread { items: vec![], ..t.clone() }).collect())
                };
                let limits = self.core.lock().codex_limits.clone();
                let footer = if limits.is_some() { 28.0 } else { 0.0 } + 40.0;
                egui::ScrollArea::vertical().max_height(ui.available_height() - footer).auto_shrink(false).show(ui, |ui| {
                    for (i, proj) in projects.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(8.0);
                        }
                        let selected_project = self.project.as_deref() == Some(&proj.id);
                        let label = ui
                            .horizontal(|ui| {
                                ui.spacing_mut().interact_size.y = 16.0;
                                ui.add_space(8.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&proj.name).size(12.0).color(if selected_project {
                                        p().muted
                                    } else {
                                        p().faint
                                    }))
                                    .sense(Sense::click()),
                                )
                            })
                            .inner;
                        if label.clicked() {
                            self.select_project(proj.id.clone());
                        }
                        for t in threads.iter().rev().filter(|t| t.project == proj.id && t.parent.is_none()) {
                            self.thread_row(ui, t, &threads, 0);
                        }
                    }
                });
                if let Some(l) = limits {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(8.0);
                        let faint = |s: String| RichText::new(s).size(12.0).color(p().faint);
                        let win = match l.window_mins {
                            Some(300) => "5h".to_string(),
                            Some(10080) => "7d".to_string(),
                            Some(n) => format!("{n}m"),
                            None => "plan".to_string(),
                        };
                        ui.label(faint(format!("Codex {win} · ")));
                        let pct = RichText::new(format!("{:.0}%", l.used_percent)).size(12.0);
                        ui.label(pct.color(if l.used_percent >= 90.0 { p().bad } else { p().faint }));
                        let reset = l.resets_at.map(|r| format!(" · resets {}", clock(r))).unwrap_or_default();
                        ui.add(egui::Label::new(faint(format!(" used{reset}"))).truncate());
                    });
                }
                ui.add_space(4.0);
                if row(ui, self.show_settings, 0.0, |ui| {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(icon::GEAR_SIX).color(p().faint)));
                    ui.label(RichText::new("Settings").color(p().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "⌘,"));
                })
                .clicked()
                {
                    self.toggle_settings();
                }
            });
    }

    fn thread_row(&mut self, ui: &mut Ui, t: &Thread, all: &[Thread], level: usize) {
        let selected = self.thread.as_deref() == Some(&t.id);
        let indent = level as f32 * 16.0;
        let resp = row(ui, selected, indent, |ui| {
            if t.busy() {
                blot(ui, 10.0, p().agent);
            } else {
                dot(ui, status_color(t));
            }
            let emoji = t.name.split(' ').next().unwrap_or("");
            ui.label(RichText::new(emoji).color(if selected { p().text } else { p().muted })).on_hover_text(&t.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(provider_logo(t.provider, 13.0).tint(if t.provider == Provider::Codex {
                    if selected { p().muted } else { p().faint }
                } else {
                    Color32::WHITE
                }))
                .on_hover_text(t.provider.name());
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&t.title).color(if selected { p().text } else { p().muted })).truncate());
                });
            });
        });
        if level > 0 {
            let x = resp.rect.min.x + indent;
            ui.painter().vline(x, resp.rect.y_range().expand(1.0), Stroke::new(1.0, p().line));
        }
        if resp.clicked() {
            self.project = Some(t.project.clone());
            self.thread = Some(t.id.clone());
        }
        for c in all.iter().filter(|c| c.parent.as_deref() == Some(&t.id)) {
            self.thread_row(ui, c, all, level + 1);
        }
    }

    fn main(&mut self, ui: &mut Ui) {
        let notice = self.core.lock().notice.clone();
        if let Some(text) = notice {
            Frame::new().fill(p().raised).shadow(lift()).corner_radius(10).inner_margin(Margin::symmetric(16, 10)).outer_margin(12).show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(ico(icon::WARNING).color(p().muted));
                        ui.add(egui::Label::new(RichText::new(&text).color(p().text)).wrap());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Dismiss").clicked() {
                                self.core.update(|st| st.notice = None);
                            }
                        });
                    });
                },
            );
        }
        if self.show_settings {
            self.settings_page(ui);
            return;
        }
        let Some(_) = &self.project else {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 2.0 - 40.0);
                    ui.label(RichText::new("Open a project folder to start").color(p().muted));
                    ui.add_space(12.0);
                    if ui.add(primary_button("Open project")).clicked() {
                        self.open_project();
                    }
                });
            });
            return;
        };
        if self.shown != self.thread {
            // A different transcript: drop caches that belonged to the old one.
            self.md = Default::default();
            self.expanded.clear();
            self.shown = self.thread.clone();
            self.core.set_focus(self.thread.as_deref());
        }
        if let Some(id) = &self.thread {
            self.core.ensure_loaded(id);
        }
        let thread = self.thread.as_ref().and_then(|id| self.core.lock().thread(id).cloned());
        self.header(ui, thread.as_ref());
        let composer_h = 112.0;
        let avail = ui.available_height() - composer_h - ui.spacing().item_spacing.y;
        egui::ScrollArea::vertical().max_height(avail).auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            column(ui, |ui| {
                ui.add_space(24.0);
                match &thread {
                    Some(t) => self.transcript(ui, t),
                    None => {
                        ui.add_space(80.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("New thread. Pick a model below and describe the task").color(p().faint))
                        });
                    }
                }
                ui.add_space(16.0);
            });
        });
        column(ui, |ui| self.composer(ui, thread.as_ref()));
    }

    fn header(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        let item_spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.horizontal_centered(|ui| {
                // Right side first so the title truncates instead of running under the buttons.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if toggle_button(ui, icon::TERMINAL_WINDOW, "Terminal", self.show_terminal).clicked() {
                        self.show_terminal = !self.show_terminal;
                    }
                    let counts = match &self.changes {
                        Some(Ok(c)) if !c.is_empty() => {
                            format!("  +{} −{}", c.iter().map(|f| f.added).sum::<usize>(), c.iter().map(|f| f.removed).sum::<usize>())
                        }
                        _ => String::new(),
                    };
                    if toggle_button(ui, icon::GIT_DIFF, &format!("Changes{counts}"), self.show_changes).clicked() {
                        self.toggle_changes();
                    }
                    ui.add_space(16.0);
                    if let Some(t) = t {
                        let u = &t.usage;
                        if u.input + u.cached + u.output > 0 {
                            ui.label(tag(&format!("{} tokens", compact(u.input + u.cached + u.output)))).on_hover_text(format!(
                                "Billed for this thread: {} in, {} read from cache, {} out over {} turns",
                                compact(u.input),
                                compact(u.cached),
                                compact(u.output),
                                u.turns
                            ));
                        }
                        let model = model_label(&self.core.lock(), &t.model);
                        ui.label(tag(&format!("{model} · {}", effort_label(t.effort.as_deref().unwrap_or("default")))));
                        ui.add(provider_logo(t.provider, 13.0)).on_hover_text(t.provider.name());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if let Some(t) = t {
                            let emoji = t.name.split(' ').next().unwrap_or("");
                            ui.label(RichText::new(emoji).size(14.0).color(p().muted)).on_hover_text(&t.name);
                        }
                        let title = t.map(|t| t.title.as_str()).unwrap_or("New thread");
                        ui.add(egui::Label::new(RichText::new(title).font(medium(15.0)).color(p().text)).truncate());
                    });
                });
            });
        });
        let r = ui.cursor();
        let bar = egui::Rect::from_min_max(egui::pos2(r.min.x, r.min.y - 52.0), egui::pos2(r.max.x, r.min.y));
        let resp = ui.interact(bar, ui.id().with("top-bar"), Sense::click_and_drag());
        window_drag(ui, &resp);
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = item_spacing;
    }

    fn transcript(&mut self, ui: &mut Ui, t: &Thread) {
        ui.spacing_mut().item_spacing.y = 16.0;
        for item in &t.items {
            match &item.kind {
                Kind::User => {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        Frame::new().fill(p().tint).corner_radius(14).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                            ui.set_max_width(ui.available_width() * 0.8);
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.add(egui::Label::new(RichText::new(&item.text).font(writing(15.0)).color(p().text)).wrap());
                            });
                        });
                    });
                }
                Kind::Assistant => {
                    // Markdown rows must be text height, or list bullets sit above their line.
                    ui.scope(|ui| {
                        ui.spacing_mut().interact_size.y = 20.0;
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.visuals_mut().widgets.noninteractive.fg_stroke.color = p().text;
                        ui.visuals_mut().widgets.noninteractive.bg_stroke = Stroke::new(1.0, p().line);
                        ui.visuals_mut().code_bg_color = p().code_bg;
                        // The agents speak in the serif, as Felix does in leo notes.
                        ui.style_mut().text_styles.insert(egui::TextStyle::Body, voice(16.5));
                        ui.style_mut().text_styles.insert(egui::TextStyle::Heading, voice(20.0));
                        egui_commonmark::CommonMarkViewer::new().show(ui, &mut self.md, &item.text);
                    });
                }
                Kind::Tool => {
                    let open = self.expanded.contains(&item.id);
                    let resp = ui
                        .horizontal(|ui| {
                            let ic = tool_icon(&item.text);
                            ui.label(ico(ic).color(p().faint));
                            ui.add(
                                egui::Label::new(RichText::new(item.text.lines().next().unwrap_or("")).font(mono(12.0)).color(p().faint))
                                    .truncate()
                                    .sense(Sense::click()),
                            )
                        })
                        .inner;
                    if resp.clicked() && !item.detail.is_empty() {
                        if open {
                            self.expanded.remove(&item.id);
                        } else {
                            self.expanded.insert(item.id.clone());
                        }
                    }
                    if open {
                        Frame::new().fill(p().code_bg).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(&item.detail).font(mono(12.0)).color(p().muted)).wrap());
                        });
                    }
                }
                Kind::Approval { answer, .. } => self.approval(ui, t, item, *answer),
                Kind::Notice => {
                    ui.label(RichText::new(&item.text).color(p().muted));
                }
                Kind::Child { thread } => self.child_card(ui, item, thread),
            }
        }
        if t.status == Status::Running && !t.items.last().is_some_and(|i| i.kind == Kind::Assistant && !i.done) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                blot(ui, 12.0, p().agent);
                let step =
                    t.items.iter().rev().find(|i| i.kind == Kind::Tool && !i.done).map(|i| i.text.lines().next().unwrap_or("").to_string());
                ui.label(RichText::new(step.unwrap_or_else(|| "Working".into())).color(p().faint));
            });
        }
    }

    fn approval(&mut self, ui: &mut Ui, t: &Thread, item: &Item, answer: Option<bool>) {
        let waiting = answer.is_none();
        let frame = Frame::new().fill(p().raised).corner_radius(14).inner_margin(Margin::symmetric(16, 14));
        let frame = if waiting { frame.shadow(lift()) } else { frame.fill(p().tint) };
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                ui.label(ico(icon::SHIELD_CHECK).color(p().muted));
                ui.label(RichText::new(&item.text).color(p().text));
                if waiting {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(RichText::new("Waiting for you").size(12.0).color(p().agent));
                        let (r, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.0, p().agent);
                    });
                }
            });
            if !item.detail.is_empty() {
                Frame::new().fill(p().code_bg).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(&item.detail).font(mono(12.0)).color(p().text)).wrap());
                });
            }
            match answer {
                None => {
                    ui.horizontal(|ui| {
                        let allow = ui.add(primary_button("Allow"));
                        self.hot.entry("allow").or_insert(allow.rect);
                        if allow.clicked() {
                            self.core.answer(&t.id, &item.id, true);
                        }
                        if ui.button("Deny").clicked() {
                            self.core.answer(&t.id, &item.id, false);
                        }
                        let several = self.core.lock().threads.iter().filter(|t| t.status == Status::WaitingApproval).count() > 1;
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if several {
                                ui.label(RichText::new("next waiting").size(12.0).color(p().faint));
                                keycap(ui, "⌘J");
                            } else {
                                ui.label(RichText::new("Esc stops the turn").size(12.0).color(p().faint));
                            }
                        });
                    });
                }
                Some(a) => {
                    ui.label(RichText::new(if a { "Allowed" } else { "Denied" }).color(p().faint));
                }
            }
        });
    }

    fn child_card(&mut self, ui: &mut Ui, item: &Item, child: &str) {
        self.core.ensure_loaded(child);
        let c = self.core.lock().thread(child).map(|c| {
            let latest = c
                .items
                .iter()
                .rev()
                .find(|i| matches!(i.kind, Kind::Assistant | Kind::Tool | Kind::Notice))
                .map(|i| i.text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").to_string())
                .unwrap_or_default();
            (status_color(&c), c.status, latest, c.name.clone())
        });
        let resp = Frame::new().fill(p().raised).shadow(lift()).corner_radius(14).inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.spacing_mut().interact_size.y = 20.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                // Status on the right first, so a long task line truncates instead of overlapping it.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((color, status, ..)) = &c {
                        let word = match status {
                            Status::Running => "running",
                            Status::WaitingApproval => "needs you",
                            Status::Idle => "done",
                            Status::Failed => "failed",
                            Status::Cancelled => "cancelled",
                        };
                        ui.label(tag(word));
                        dot(ui, *color);
                    }
                    let (emoji, name) = c.as_ref().map_or(("", ""), |(.., name)| name.split_once(' ').unwrap_or(("", name)));
                    ui.add_space(8.0);
                    ui.label(tag(&format!("{name} · {}", item.detail)));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(ico(icon::GIT_FORK).color(p().muted));
                        if !emoji.is_empty() {
                            ui.label(RichText::new(emoji).color(p().muted));
                        }
                        ui.add(egui::Label::new(RichText::new(&item.text).color(p().text)).truncate());
                    });
                });
            });
            if let Some((_, _, latest, _)) = &c
                && !latest.is_empty()
            {
                ui.add(egui::Label::new(tag(latest)).truncate());
            }
        });
        if resp.response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.thread = Some(child.to_string());
        }
    }

    fn composer(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        let busy = t.is_some_and(|t| t.busy());
        let fresh = t.is_none_or(|t| t.items.is_empty());
        Frame::new()
            .fill(p().raised)
            .shadow(lift())
            .corner_radius(14)
            .inner_margin(Margin::same(12))
            .outer_margin(Margin { bottom: 16, ..Default::default() })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let edit = egui::TextEdit::multiline(&mut self.draft)
                    .hint_text(RichText::new("Describe the task").font(writing(15.0)).color(p().faint))
                    .font(writing(15.0))
                    .desired_rows(2)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                let resp = ui.add(edit);
                // Typing should land in the composer whenever nothing else holds focus.
                if self.focus_composer || ui.memory(|m| m.focused().is_none()) {
                    resp.request_focus();
                    self.focus_composer = false;
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(32.0);
                    if fresh && t.is_none() {
                        self.model_picker(ui);
                    } else if let Some(t) = t {
                        let st = self.core.lock();
                        let label = format!("{} · {}", model_label(&st, &t.model), effort_label(t.effort.as_deref().unwrap_or("default")));
                        drop(st);
                        ui.add(provider_logo(t.provider, 14.0));
                        ui.label(tag(&label)).on_hover_text("Model and effort stay fixed for a thread, so its prompt cache keeps working");
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if busy {
                            if ui
                                .add(egui::Button::new((ico(icon::STOP).color(p().muted), "Stop")).min_size(egui::vec2(0.0, 28.0)))
                                .clicked()
                                && let Some(t) = t
                            {
                                self.core.stop(&t.id);
                            }
                            keycap(ui, "esc");
                        } else {
                            if self.draft.trim().is_empty() {
                                ui.add(egui::Button::new(RichText::new("Send").color(p().muted)).fill(p().tint).sense(Sense::hover()));
                            } else if ui.add(primary_button("Send")).clicked() {
                                self.send();
                            }
                            keycap(ui, "⌘↵");
                        }
                    });
                });
            });
    }

    /// Model and effort chips, like T3's composer: real versions, grouped by provider.
    fn model_picker(&mut self, ui: &mut Ui) {
        let (label, codex) = {
            let st = self.core.lock();
            (model_label(&st, &self.model), st.codex_models.clone())
        };
        let chip = |text: String| (RichText::new(text).color(p().text), ico(icon::CARET_DOWN).color(p().muted));
        let menu = egui::containers::menu::MenuButton::new((
            provider_logo(self.provider, 14.0),
            RichText::new(label).color(p().text),
            ico(icon::CARET_DOWN).color(p().muted),
        ))
        .ui(ui, |ui| {
            ui.set_min_width(200.0);
            ui.label(RichText::new("Claude").size(12.0).color(p().faint));
            for (id, name) in CLAUDE_MODELS {
                if ui.add(egui::Button::selectable(self.model == *id, (provider_logo(Provider::Claude, 14.0), *name))).clicked() {
                    self.provider = Provider::Claude;
                    self.model = id.to_string();
                }
            }
            ui.separator();
            ui.label(RichText::new("Codex").size(12.0).color(p().faint));
            if codex.is_empty() {
                ui.label(RichText::new("Loading models").color(p().faint));
            }
            for (id, name) in &codex {
                if ui.add(egui::Button::selectable(self.model == *id, (provider_logo(Provider::Codex, 14.0), name.as_str()))).clicked() {
                    self.provider = Provider::Codex;
                    self.model = id.clone();
                }
            }
        });
        if menu.0.clicked() && codex.is_empty() && !self.models_requested {
            self.models_requested = true;
            crate::codex::load_models(&self.core);
        }
        if !self.provider.efforts().contains(&self.effort.as_str()) {
            self.effort = "high".into();
        }
        egui::containers::menu::MenuButton::new(chip(effort_label(&self.effort))).ui(ui, |ui| {
            for e in self.provider.efforts() {
                if ui.selectable_label(self.effort == *e, effort_label(e)).clicked() {
                    self.effort = e.to_string();
                }
            }
        });
    }

    fn changes_panel(&mut self, ui: &mut Ui) {
        egui::Panel::right("changes")
            .show_separator_line(false)
            .exact_size(380.0)
            .resizable(false)
            .frame(Frame::new().fill(p().ground))
            .show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
                    ui.set_height(52.0);
                    ui.horizontal_centered(|ui| {
                        ui.label(RichText::new("Changes").font(medium(14.0)).color(p().text));
                        if let Some(Ok(c)) = &self.changes {
                            ui.label(tag(&format!(
                                "{} files · +{} −{}",
                                c.len(),
                                c.iter().map(|f| f.added).sum::<usize>(),
                                c.iter().map(|f| f.removed).sum::<usize>()
                            )));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(egui::Button::new("Refresh").frame(false)).clicked() {
                                self.refresh_changes();
                            }
                        });
                    });
                });
                let files = match &self.changes {
                    Some(Ok(c)) => c.clone(),
                    Some(Err(e)) => {
                        Frame::new().inner_margin(16).show(ui, |ui| ui.label(RichText::new(e).color(p().muted)));
                        return;
                    }
                    None => vec![],
                };
                let footer_h = 140.0;
                egui::ScrollArea::vertical().max_height(ui.available_height() - footer_h).auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if files.is_empty() {
                        Frame::new().inner_margin(16).show(ui, |ui| ui.label(RichText::new("No changes").color(p().faint)));
                    }
                    for f in &files {
                        let open = self.expanded.contains(&format!("diff:{}", f.path));
                        let resp = row(ui, false, 8.0, |ui| {
                            ui.label(RichText::new(f.status.to_string()).font(mono(11.0)).color(p().faint));
                            ui.add(egui::Label::new(RichText::new(&f.path).color(p().muted)).truncate());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_space(8.0);
                                ui.label(tag(&if f.removed > 0 {
                                    format!("+{} −{}", f.added, f.removed)
                                } else {
                                    format!("+{}", f.added)
                                }));
                            });
                        });
                        if resp.clicked() {
                            let k = format!("diff:{}", f.path);
                            if !self.expanded.remove(&k) {
                                self.expanded.insert(k);
                            }
                        }
                        if open {
                            Frame::new().fill(p().page).inner_margin(Margin::symmetric(0, 8)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                for l in f.lines.iter().take(600) {
                                    let (fg, bg) = match l.as_bytes().first() {
                                        Some(b'+') => (p().text, p().good.gamma_multiply(0.16)),
                                        Some(b'-') => (p().text, p().bad.gamma_multiply(0.16)),
                                        Some(b'@') => (p().faint, Color32::TRANSPARENT),
                                        _ => (p().muted, Color32::TRANSPARENT),
                                    };
                                    Frame::new().fill(bg).inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(egui::Label::new(RichText::new(l).font(mono(12.0)).color(fg)).truncate());
                                    });
                                }
                            });
                        }
                    }
                });
                let r = ui.cursor();
                ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                Frame::new().inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.add(
                        egui::TextEdit::singleline(&mut self.commit_msg)
                            .hint_text(RichText::new("Commit message").color(p().muted))
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(12, 8)),
                    );
                    let other = match self.thread.as_ref().and_then(|id| self.core.lock().thread(id).map(|t| t.provider)) {
                        Some(Provider::Codex) => Provider::Claude,
                        _ => Provider::Codex,
                    };
                    ui.horizontal(|ui| {
                        let label = format!("Commit {} file{}", files.len(), if files.len() == 1 { "" } else { "s" });
                        let commit = ui.add_enabled(!files.is_empty(), primary_button(&label));
                        self.hot.insert("commit", commit.rect);
                        if commit.clicked()
                            && let Some(p) = self.project_path()
                        {
                            let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
                            self.git_note = Some(crate::git::commit(&p, &self.commit_msg, &paths));
                            if matches!(self.git_note, Some(Ok(_))) {
                                self.commit_msg.clear();
                            }
                            self.refresh_changes();
                        }
                        if ui.add(egui::Button::new((ico(icon::GIT_PULL_REQUEST).color(p().muted), "Create PR"))).clicked()
                            && let Some(p) = self.project_path()
                        {
                            self.git_note = Some(crate::git::create_pr(&p));
                        }
                    });
                    let label = format!("Review with {}", if other == Provider::Codex { "Codex" } else { "Claude" });
                    let review = ui.add_enabled(
                        !files.is_empty(),
                        egui::Button::new((provider_logo(other, 14.0), label)).min_size(egui::vec2(ui.available_width(), 28.0)),
                    );
                    self.hot.insert("review", review.rect);
                    if review.clicked()
                        && let Some(project) = self.project.clone()
                    {
                        let model = match other {
                            Provider::Claude => "claude-sonnet-5-5".to_string(),
                            Provider::Codex => crate::codex::codex_model(&self.core, "mid"),
                        };
                        let id = self.core.new_thread(&project, other, &model, None);
                        self.core.edit(&id, |t| t.effort = Some("medium".into()));
                        self.core.send(&id, REVIEW_PROMPT);
                        self.thread = Some(id);
                    }
                    if let Some(note) = &self.git_note {
                        let (text, color) = match note {
                            Ok(t) => (t.as_str(), p().muted),
                            Err(e) => (e.as_str(), p().danger),
                        };
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
                    }
                });
            });
    }

    fn terminal_drawer(&mut self, ui: &mut Ui) {
        let path = self.project_path().unwrap_or_else(|| std::env::var("HOME").unwrap_or_else(|_| "/".into()));
        egui::Panel::bottom("terminal")
            .show_separator_line(false)
            .exact_size(220.0)
            .resizable(false)
            .frame(Frame::new().fill(p().ground).stroke(Stroke::new(1.0, p().line)).inner_margin(Margin::symmetric(16, 8)))
            .show(ui, |ui| {
                if self.terminal.as_ref().is_none_or(|t| t.cwd != path) {
                    self.terminal = Some(crate::terminal::Terminal::new(ui.ctx(), &path));
                }
                if let (Some(cmd), Some(t)) = (self.terminal_cmd.take(), &mut self.terminal) {
                    t.run(&cmd);
                }
                ui.horizontal(|ui| {
                    ui.label(ico(icon::TERMINAL_WINDOW).color(p().faint));
                    ui.label(RichText::new(&path).size(12.0).color(p().faint));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, "⌃`"));
                });
                if let Some(t) = &mut self.terminal {
                    t.show(ui);
                }
            });
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.shot.clone() else { return };
        let got = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = got {
            let [w, h] = img.size;
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in &img.pixels {
                ppm.extend_from_slice(&[p.r(), p.g(), p.b()]);
            }
            let _ = std::fs::write(&path, ppm);
            eprintln!("leo: screenshot saved to {path}");
            self.shot = None;
        } else if !self.shot_sent && ctx.cumulative_frame_nr() >= 30 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            self.shot_sent = true;
        } else {
            ctx.request_repaint();
        }
    }
}

const SETTINGS_TABS: [(&str, &str, &str); 5] = [
    (icon::SLIDERS_HORIZONTAL, "General", "How new threads start and how leo looks"),
    (icon::PLUG, "Providers", "The agent CLIs leo runs, signed in with your own accounts"),
    (icon::TREE_STRUCTURE, "Agents", "How agents run unattended and hand work to each other"),
    (icon::KEYBOARD, "Shortcuts", "Everything you can do from the keyboard"),
    (icon::INFO, "About", "Version and where leo keeps your threads"),
];

/// What each provider CLI reports about itself, read off the UI thread.
#[derive(Clone, Default)]
pub struct ProviderInfo {
    pub installed: bool,
    pub version: String,
    pub signed_in: bool,
    pub how: String,
}

fn cli(program: &str, args: &[&str]) -> Option<(bool, String)> {
    let out = std::process::Command::new(program).args(args).env("PATH", crate::env::login_path()).output().ok()?;
    let text = String::from_utf8_lossy(if out.stdout.is_empty() { &out.stderr } else { &out.stdout }).trim().to_string();
    Some((out.status.success(), text))
}

fn check_providers(slot: &Arc<std::sync::Mutex<Option<[ProviderInfo; 2]>>>) {
    let slot = slot.clone();
    std::thread::spawn(move || {
        let version = |p: &str| cli(p, &["--version"]).map(|(_, v)| v.split_whitespace().next().unwrap_or("").to_string());
        let mut claude =
            ProviderInfo { installed: version("claude").is_some(), version: version("claude").unwrap_or_default(), ..Default::default() };
        if let Some((_, json)) = cli("claude", &["auth", "status"]) {
            let v: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
            claude.signed_in = v["loggedIn"] == true;
            claude.how = match v["authMethod"].as_str() {
                Some("claude.ai") => "with your Claude plan".into(),
                Some(m) => format!("with {m}"),
                None => String::new(),
            };
        }
        let mut codex = ProviderInfo {
            installed: version("codex").is_some(),
            version: cli("codex", &["--version"]).map(|(_, v)| v.split_whitespace().last().unwrap_or("").to_string()).unwrap_or_default(),
            ..Default::default()
        };
        if let Some((ok, text)) = cli("codex", &["login", "status"]) {
            codex.signed_in = ok && text.to_lowercase().contains("logged in");
            codex.how = if text.contains("ChatGPT") {
                "with ChatGPT".into()
            } else if codex.signed_in {
                "with an API key".into()
            } else {
                String::new()
            };
        }
        *slot.lock().unwrap() = Some([claude, codex]);
    });
}

fn notify(title: &str, body: &str) {
    let esc = |t: &str| t.replace('\\', "").replace('"', "'");
    let script = format!("display notification \"{}\" with title \"leo\" subtitle \"{}\"", esc(body), esc(title));
    if let Ok(mut child) = std::process::Command::new("osascript").args(["-e", &script]).spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

impl App {
    /// Notifications while leo is in the background, and keeping the Mac awake while agents work.
    fn watch_agents(&mut self, focused: bool) {
        let (busy, waiting, names, settings) = {
            let st = self.core.lock();
            let busy: std::collections::HashSet<String> = st.threads.iter().filter(|t| t.busy()).map(|t| t.id.clone()).collect();
            let waiting: std::collections::HashSet<String> =
                st.threads.iter().filter(|t| t.status == Status::WaitingApproval).map(|t| t.id.clone()).collect();
            let names: std::collections::HashMap<String, (String, String, bool)> = st
                .threads
                .iter()
                .filter(|t| busy.contains(&t.id) || self.seen_busy.contains(&t.id))
                .map(|t| (t.id.clone(), (t.name.clone(), t.title.clone(), t.status == Status::Failed)))
                .collect();
            (busy, waiting, names, st.settings.clone())
        };
        if settings.notify && !focused && !self.first_frame {
            for id in self.seen_busy.difference(&busy) {
                if let Some((name, title, failed)) = names.get(id) {
                    notify(title, &format!("{name} {}", if *failed { "stopped with an error" } else { "finished" }));
                }
            }
            for id in waiting.difference(&self.seen_waiting) {
                if let Some((name, title, _)) = names.get(id) {
                    notify(title, &format!("{name} needs you"));
                }
            }
        }
        let want_awake = settings.keep_awake && !busy.is_empty();
        if want_awake && self.awake.is_none() {
            // caffeinate exits by itself if leo dies (-w), so it can never outlive us.
            self.awake = std::process::Command::new("caffeinate").args(["-i", "-w", &std::process::id().to_string()]).spawn().ok();
        } else if !want_awake && let Some(mut c) = self.awake.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.seen_busy = busy;
        self.seen_waiting = waiting;
    }
}

/// An on/off switch: a small track and knob, ink when on.
fn switch(ui: &mut Ui, on: &mut bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(36.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let track = if *on { p().text } else { p().tint };
    ui.painter().rect_filled(rect, 10, track);
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 7.0, if *on { p().page } else { p().muted });
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), 12, Stroke::new(2.0, p().agent), egui::StrokeKind::Outside);
    }
    resp.clicked()
}

/// A row of mutually exclusive choices; returns true when the value changed.
fn choice<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    for (v, label) in options.iter().rev() {
        let on = *value == *v;
        let b = egui::Button::new(RichText::new(*label).color(if on { p().text } else { p().muted })).fill(if on {
            p().soft()
        } else {
            Color32::TRANSPARENT
        });
        if ui.add(b).clicked() && !on {
            *value = v.clone();
            changed = true;
        }
    }
    changed
}

/// A titled group of settings: one lifted panel, rows split by hairlines.
fn section(ui: &mut Ui, title: &str, rows: impl FnOnce(&mut Ui)) {
    ui.add_space(24.0);
    ui.label(RichText::new(title).size(13.0).color(p().faint));
    ui.add_space(8.0);
    Frame::new().fill(p().raised).shadow(lift()).corner_radius(14).inner_margin(Margin::symmetric(16, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        rows(ui);
    });
}

/// One settings row: label (and an optional quiet line under it) left, controls right.
fn setting(ui: &mut Ui, first: bool, lead: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    if !first {
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
    }
    ui.horizontal(|ui| {
        ui.set_min_height(56.0);
        lead(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
}

fn label_with_note(ui: &mut Ui, label: &str, note: &str) {
    ui.vertical(|ui| {
        ui.add_space(10.0);
        ui.label(RichText::new(label).color(p().text));
        if !note.is_empty() {
            ui.label(RichText::new(note).size(12.0).color(p().faint));
        }
    });
}

impl App {
    fn settings_page(&mut self, ui: &mut Ui) {
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new("Settings").font(medium(15.0)).color(p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new("Done")).clicked() {
                        self.show_settings = false;
                    }
                });
            });
        });
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
        let info = self.providers.lock().unwrap().clone();
        const TABS: [(&str, &str, &str); 5] = SETTINGS_TABS;
        {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                column(ui, |ui| {
                    ui.add_space(28.0);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (_, title, blurb) = TABS[self.settings_tab.min(TABS.len() - 1)];
                    ui.label(RichText::new(title).font(medium(20.0)).color(p().text));
                    ui.add_space(4.0);
                    ui.label(RichText::new(blurb).color(p().muted));
                    ui.add_space(-8.0);
                    match self.settings_tab {
                        0 => {
                section(ui, "New threads", |ui| {
                    setting(
                        ui,
                        true,
                        |ui| label_with_note(ui, "Model and effort", "Each thread keeps its own; this is where new ones start"),
                        |ui| {
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add_space((ui.available_width() - 260.0).max(0.0));
                                self.model_picker(ui);
                            });
                        },
                    );
                });
                let saved = self.core.lock().settings.clone();
                if saved.model != self.model || saved.effort != self.effort {
                    self.core.save_settings(crate::state::Settings { model: self.model.clone(), effort: self.effort.clone(), ..saved.clone() });
                }

                section(ui, "Appearance", |ui| {
                    setting(
                        ui,
                        true,
                        |ui| label_with_note(ui, "Theme", "Warm paper, dark or light, like leo notes"),
                        |ui| {
                            let mut theme = saved.theme.clone();
                            for (value, label) in [("dark", "Dark"), ("light", "Light"), ("system", "System")] {
                                let on = theme == value;
                                let b = egui::Button::new(RichText::new(label).color(if on { p().text } else { p().muted }))
                                    .fill(if on { p().soft() } else { Color32::TRANSPARENT });
                                if ui.add(b).clicked() {
                                    theme = value.to_string();
                                }
                            }
                            if theme != saved.theme {
                                self.core.save_settings(crate::state::Settings { theme, ..self.core.lock().settings.clone() });
                            }
                        },
                    );
                });

                        }
                        1 => {
                section(ui, "Providers", |ui| {
                    for (i, (provider, name, login, logout)) in [
                        (Provider::Claude, "Claude Code", "claude auth login", "claude auth logout"),
                        (Provider::Codex, "Codex", "codex login", "codex logout"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let p_info = info.as_ref().map(|a| a[i].clone());
                        setting(
                            ui,
                            i == 0,
                            |ui| {
                                ui.add(provider_logo(provider, 22.0));
                                ui.add_space(4.0);
                                let note = match &p_info {
                                    None => "Checking".to_string(),
                                    Some(x) if !x.installed => format!("Not installed. Install the {} CLI to use it", provider.name()),
                                    Some(x) if x.signed_in => format!("Signed in {} · {}", x.how, x.version),
                                    Some(x) => format!("Not signed in · {}", x.version),
                                };
                                label_with_note(ui, name, &note);
                            },
                            |ui| {
                                let signed_in = p_info.as_ref().is_some_and(|x| x.signed_in);
                                let installed = p_info.as_ref().is_none_or(|x| x.installed);
                                if installed {
                                    let (label, cmd) = if signed_in { ("Sign out", logout) } else { ("Sign in", login) };
                                    let b = if signed_in { egui::Button::new(label) } else { primary_button(label) };
                                    if ui.add(b).on_hover_text("Runs the provider's own sign-in in the terminal").clicked() {
                                        self.terminal_cmd = Some(cmd.to_string());
                                        self.show_terminal = true;
                                    }
                                }
                            },
                        );
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    if ui.add(egui::Button::new(RichText::new("Check again").size(12.0).color(p().faint)).frame(false)).clicked() {
                        *self.providers.lock().unwrap() = None;
                        check_providers(&self.providers);
                    }
                });

                        }
                        2 => {
                let mut next = self.core.lock().settings.clone();
                section(ui, "While agents work", |ui| {
                    setting(ui, true, |ui| label_with_note(ui, "Notify me", "When an agent finishes or needs you while leo is in the background"), |ui| {
                        switch(ui, &mut next.notify);
                    });
                    setting(ui, false, |ui| label_with_note(ui, "Keep the Mac awake", "Only while an agent is working, so long runs aren't cut off by sleep"), |ui| {
                        switch(ui, &mut next.keep_awake);
                    });
                    setting(ui, false, |ui| label_with_note(ui, "Close idle agents after", "Frees their memory; the next message picks up where they left off"), |ui| {
                        choice(ui, &mut next.idle_minutes, &[(5, "5 min"), (10, "10 min"), (30, "30 min")]);
                    });
                });
                section(ui, "Delegation", |ui| {
                    setting(ui, true, |ui| label_with_note(ui, "Workers per thread", "How many agents one thread can run at once"), |ui| {
                        choice(ui, &mut next.max_workers, &[(2, "2"), (4, "4"), (8, "8")]);
                    });
                    setting(ui, false, |ui| label_with_note(ui, "Move work to Claude", "When your Codex plan window is this full"), |ui| {
                        choice(ui, &mut next.codex_fallback, &[(80, "80%"), (90, "90%"), (0, "Never")]);
                    });
                });
                if next != self.core.lock().settings {
                    self.core.save_settings(next);
                }

                section(ui, "Tiers", |ui| {
                    let small = crate::codex::codex_model(&self.core, "small");
                    let st = self.core.lock();
                    let small = if small != "default" {
                        model_label(&st, &small)
                    } else {
                        st.codex_models
                            .iter()
                            .find(|(id, _)| id.contains("luna") || id.contains("terra"))
                            .map_or_else(|| "A cheap Codex model".to_string(), |(_, name)| name.clone())
                    };
                    drop(st);
                    for (i, (tier, provider, model, use_for)) in [
                        ("Small", Provider::Codex, format!("{small} · High"), "Search, renames, running tests"),
                        ("Medium", Provider::Claude, "Sonnet 5.5 · Medium".to_string(), "Normal multi-file work, the default"),
                        ("Large", Provider::Claude, "Opus 5.5 · High".to_string(), "Design, hard bugs, anything that failed"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        setting(ui, i == 0, |ui| label_with_note(ui, tier, use_for), |ui| {
                            ui.label(RichText::new(model).color(p().muted));
                            ui.add(provider_logo(provider, 14.0));
                        });
                    }
                });
                ui.add_space(8.0);
                ui.label(RichText::new("Agents choose the tier when they hand off work; leo picks the model. Small work moves to Claude when your Codex window is nearly used.").size(12.0).color(p().faint));

                        }
                        3 => {
                section(ui, "Shortcuts", |ui| {
                    for (i, (keys, what)) in [
                        ("⌘N", "New thread"),
                        ("⌘O", "Open project"),
                        ("⌘↵", "Send"),
                        ("esc", "Stop the running turn"),
                        ("⌘J", "Next agent waiting for you"),
                        ("⌘D", "Changes"),
                        ("⌃`", "Terminal"),
                        ("⌘,", "Settings"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if i > 0 {
                            let r = ui.cursor();
                            ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                        }
                        ui.horizontal(|ui| {
                            ui.set_min_height(40.0);
                            ui.label(RichText::new(what).color(p().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| keycap(ui, keys));
                        });
                    }
                });

                        }
                        _ => {
                section(ui, "About", |ui| {
                    setting(ui, true, |ui| label_with_note(ui, "leo", &format!("Version {}", env!("CARGO_PKG_VERSION"))), |ui| {
                        blot(ui, 18.0, p().text);
                    });
                    let dir = crate::store::Store::default_dir();
                    setting(ui, false, |ui| label_with_note(ui, "Data folder", &dir.display().to_string()), |ui| {
                        if ui.button("Show in Finder").clicked() {
                            let _ = std::process::Command::new("open").arg(&dir).spawn().map(|mut c| std::thread::spawn(move || c.wait()));
                        }
                    });
                });
                        }
                    }
                });
            });
        }
    }
}

/// Centered transcript column, max 760 wide with 20px gutters.
fn column(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    let w = (ui.available_width() - 40.0).min(760.0);
    let pad = ((ui.available_width() - w) / 2.0).max(0.0);
    ui.horizontal(|ui| {
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.set_width(w);
            f(ui)
        });
    });
}

fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(p().page))
        .fill(p().text)
        .corner_radius(CornerRadius::same(6))
        .min_size(egui::vec2(0.0, 28.0))
}

fn toggle_button(ui: &mut Ui, glyph: &str, text: &str, on: bool) -> egui::Response {
    let b = egui::Button::new((ico(glyph).color(p().muted), RichText::new(text).color(p().text)))
        .fill(if on { p().soft() } else { Color32::TRANSPARENT })
        .stroke(Stroke::NONE);
    ui.add(b)
}

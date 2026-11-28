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
    mode: Mode,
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
}

impl App {
    pub fn new(core: Arc<Core>, lock: std::fs::File) -> Self {
        let st = core.lock();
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
            provider: Provider::Claude,
            model: "default".into(),
            mode: Mode::Auto,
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
    }

    fn new_thread(&mut self) {
        self.thread = None;
        self.draft.clear();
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
                let t = self.core.new_thread(&project, self.provider, &self.model, self.mode, None);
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
        let (n, o, d, tick, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&K::new(M::COMMAND, Key::N)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::O)),
                i.consume_shortcut(&K::new(M::COMMAND, Key::D)),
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
        if tick {
            self.show_terminal = !self.show_terminal;
        }
        if enter {
            self.send();
        }
        if esc && let Some(t) = &self.thread {
            if self.core.lock().thread(t).is_some_and(|t| t.busy()) {
                self.core.stop(t);
            }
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
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
        crate::mac::set_badge(if pending > 0 && !focused { Some(pending.to_string()) } else { None }.as_deref());
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.shortcuts(&ctx);
        self.sidebar(ui);
        if self.show_changes {
            self.changes_panel(ui);
        }
        if self.show_terminal {
            self.terminal_drawer(ui);
        }
        egui::CentralPanel::default().frame(Frame::new().fill(BG)).show(ui, |ui| self.main(ui));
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
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let p = |x: f32, y: f32| rect.min + egui::vec2(x, y) * (size / 100.0);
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

fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, color);
}

fn status_color(t: &Thread) -> Color32 {
    match t.status {
        Status::Running | Status::WaitingApproval => ACCENT,
        Status::Failed => NEG,
        Status::Idle if t.is_worker() && t.final_text.is_some() => POS,
        _ => T3,
    }
}

fn keycap(ui: &mut Ui, s: &str) {
    let galley = ui.painter().layout_no_wrap(s.to_string(), mono(11.0), T2);
    let size = galley.size() + egui::vec2(8.0, 2.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size.x, 18.0), Sense::hover());
    ui.painter().rect_stroke(rect, 4, Stroke::new(1.0, Color32::from_rgba_unmultiplied(237, 237, 237, 30)), egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, T2);
}

fn tag(s: &str) -> RichText {
    RichText::new(s).font(mono(11.0)).color(T3)
}

/// A full-width 32px row; returns the click response.
fn row(ui: &mut Ui, selected: bool, indent: f32, content: impl FnOnce(&mut Ui)) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 32.0), Sense::click());
    let bg = if selected {
        RAISED
    } else if resp.hovered() {
        CARD
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect.shrink2(egui::vec2(0.0, 1.0)), 8, bg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, T1), egui::StrokeKind::Inside);
    }
    let inner = rect.shrink2(egui::vec2(8.0, 0.0)).with_min_x(rect.min.x + 8.0 + indent);
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        content(ui)
    });
    resp
}

impl App {
    fn sidebar(&mut self, ui: &mut Ui) {
        egui::Panel::left("sidebar")
            .exact_size(248.0)
            .resizable(false)
            .frame(Frame::new().fill(BG0).inner_margin(Margin::symmetric(8, 12)).stroke(Stroke::new(1.0, LINE)))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.spacing_mut().item_spacing.x = 6.0;
                    blot(ui, 18.0, T1);
                    ui.label(RichText::new("leo").font(medium(15.0)).color(T1));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        keycap(ui, "⌘N");
                    });
                });
                ui.add_space(10.0);
                if row(ui, false, 0.0, |ui| {
                    ui.label(ico(icon::PLUS).color(T3));
                    ui.label(RichText::new("New thread").color(T2));
                })
                .clicked()
                {
                    self.new_thread();
                }
                if row(ui, false, 0.0, |ui| {
                    ui.label(ico(icon::FOLDER_SIMPLE).color(T3));
                    ui.label(RichText::new("Open project").color(T2));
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
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for p in &projects {
                        ui.add_space(16.0);
                        let selected_project = self.project.as_deref() == Some(&p.id);
                        let label = ui
                            .horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&p.name).size(12.0).color(if selected_project { T2 } else { T3 }))
                                        .sense(Sense::click()),
                                )
                            })
                            .inner;
                        if label.clicked() {
                            self.select_project(p.id.clone());
                        }
                        ui.add_space(2.0);
                        for t in threads.iter().rev().filter(|t| t.project == p.id && t.parent.is_none()) {
                            self.thread_row(ui, t, &threads, 0);
                        }
                    }
                });
            });
    }

    fn thread_row(&mut self, ui: &mut Ui, t: &Thread, all: &[Thread], level: usize) {
        let selected = self.thread.as_deref() == Some(&t.id);
        let indent = level as f32 * 16.0;
        let resp = row(ui, selected, indent, |ui| {
            if t.busy() {
                blot(ui, 10.0, ACCENT);
            } else {
                dot(ui, status_color(t));
            }
            let emoji = t.name.split(' ').next().unwrap_or("");
            ui.label(RichText::new(emoji).color(if selected { T1 } else { T2 })).on_hover_text(&t.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(t.provider.name()).font(mono(11.0)).color(if selected { T2 } else { T3 }));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&t.title).color(if selected { T1 } else { T2 })).truncate());
                });
            });
        });
        if level > 0 {
            let x = resp.rect.min.x + indent - 4.0;
            ui.painter().vline(x, resp.rect.y_range(), Stroke::new(1.0, Color32::from_rgba_unmultiplied(237, 237, 237, 61)));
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
        let Some(_) = &self.project else {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 2.0 - 40.0);
                    ui.label(RichText::new("Open a project folder to start").color(T2));
                    ui.add_space(12.0);
                    if ui.add(primary_button("Open project")).clicked() {
                        self.open_project();
                    }
                });
            });
            return;
        };
        let thread = self.thread.as_ref().and_then(|id| self.core.lock().thread(id).cloned());
        self.header(ui, thread.as_ref());
        let composer_h = 112.0;
        let avail = ui.available_height() - composer_h;
        egui::ScrollArea::vertical().max_height(avail).auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            column(ui, |ui| {
                ui.add_space(24.0);
                match &thread {
                    Some(t) => self.transcript(ui, t),
                    None => {
                        ui.add_space(80.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("New thread. Pick a provider below and describe the task").color(T3))
                        });
                    }
                }
                ui.add_space(16.0);
            });
        });
        column(ui, |ui| self.composer(ui, thread.as_ref()));
    }

    fn header(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.horizontal_centered(|ui| {
                let title = t.map(|t| t.title.as_str()).unwrap_or("New thread");
                ui.add(egui::Label::new(RichText::new(title).font(medium(14.0)).color(T1)).truncate());
                if let Some(t) = t {
                    let mode = if t.mode == Mode::Ask { "Ask" } else { "Auto" };
                    ui.label(tag(&format!("{} · {} · {} · {mode}", t.name, t.provider.name(), t.model)));
                }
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
                });
            });
        });
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, LINE));
    }

    fn transcript(&mut self, ui: &mut Ui, t: &Thread) {
        ui.spacing_mut().item_spacing.y = 16.0;
        for item in &t.items {
            match &item.kind {
                Kind::User => {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        Frame::new().fill(RAISED).corner_radius(12).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.set_max_width(ui.available_width() * 0.8);
                            ui.add(egui::Label::new(RichText::new(&item.text).color(T1)).wrap());
                        });
                    });
                }
                Kind::Assistant => {
                    // Markdown rows must be text height, or list bullets sit above their line.
                    ui.scope(|ui| {
                        ui.spacing_mut().interact_size.y = 20.0;
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.visuals_mut().widgets.noninteractive.fg_stroke.color = BODY;
                        egui_commonmark::CommonMarkViewer::new().show(ui, &mut self.md, &item.text);
                    });
                }
                Kind::Tool => {
                    let open = self.expanded.contains(&item.id);
                    let resp = ui
                        .horizontal(|ui| {
                            let ic = if item.text.starts_with('$') { icon::TERMINAL } else { icon::FILE_TEXT };
                            ui.label(ico(ic).color(T3));
                            ui.add(
                                egui::Label::new(RichText::new(item.text.lines().next().unwrap_or("")).font(mono(12.0)).color(T3))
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
                        Frame::new().fill(BG0).corner_radius(8).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(&item.detail).font(mono(12.0)).color(T2)).wrap());
                        });
                    }
                }
                Kind::Approval { answer, .. } => self.approval(ui, t, item, *answer),
                Kind::Notice => {
                    ui.label(RichText::new(&item.text).color(T3));
                }
                Kind::Child { thread } => self.child_card(ui, item, thread),
            }
        }
        if t.status == Status::Running && !t.items.last().is_some_and(|i| i.kind == Kind::Assistant && !i.done) {
            ui.label(RichText::new("Working…").color(T3));
        }
    }

    fn approval(&mut self, ui: &mut Ui, t: &Thread, item: &Item, answer: Option<bool>) {
        let border = if answer.is_none() { Color32::from_rgba_unmultiplied(0xe8, 0xa3, 0x3d, 90) } else { LINE };
        Frame::new().fill(CARD).stroke(Stroke::new(1.0, border)).corner_radius(12).inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.label(ico(icon::SHIELD_CHECK).color(if answer.is_none() { ACCENT } else { T3 }));
                ui.label(RichText::new(&item.text).color(T1));
            });
            if !item.detail.is_empty() {
                Frame::new().fill(BG0).corner_radius(8).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(&item.detail).font(mono(12.0)).color(T1)).wrap());
                });
            }
            match answer {
                None => {
                    ui.horizontal(|ui| {
                        if ui.add(primary_button("Allow")).clicked() {
                            self.core.answer(&t.id, &item.id, true);
                        }
                        if ui.button("Deny").clicked() {
                            self.core.answer(&t.id, &item.id, false);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new("Esc stops the turn").font(mono(11.0)).color(T2))
                        });
                    });
                }
                Some(a) => {
                    ui.label(RichText::new(if a { "Allowed" } else { "Denied" }).color(T3));
                }
            }
        });
    }

    fn child_card(&mut self, ui: &mut Ui, item: &Item, child: &str) {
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
        let resp = Frame::new().fill(CARD).stroke(Stroke::new(1.0, LINE)).corner_radius(12).inner_margin(Margin::symmetric(16, 12)).show(
            ui,
            |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    ui.label(ico(icon::GIT_FORK).color(T2));
                    if let Some((.., name)) = &c {
                        ui.label(RichText::new(name).color(T2));
                    }
                    ui.add(egui::Label::new(RichText::new(&item.text).color(T1)).truncate());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some((color, status, ..)) = &c {
                            let word = match status {
                                Status::Running => "running",
                                Status::WaitingApproval => "needs approval",
                                Status::Idle => "done",
                                Status::Failed => "failed",
                                Status::Cancelled => "cancelled",
                            };
                            ui.label(tag(word));
                            dot(ui, *color);
                        }
                        ui.label(tag(&item.detail));
                    });
                });
                if let Some((_, _, latest, _)) = &c
                    && !latest.is_empty()
                {
                    ui.add(egui::Label::new(RichText::new(latest).font(mono(11.0)).color(T3)).truncate());
                }
            },
        );
        if resp.response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.thread = Some(child.to_string());
        }
    }

    fn composer(&mut self, ui: &mut Ui, t: Option<&Thread>) {
        let busy = t.is_some_and(|t| t.busy());
        let fresh = t.is_none_or(|t| t.items.is_empty());
        Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(12)
            .inner_margin(Margin::same(12))
            .outer_margin(Margin { bottom: 16, ..Default::default() })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let edit = egui::TextEdit::multiline(&mut self.draft)
                    .hint_text(RichText::new("Message").color(T3))
                    .desired_rows(2)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                let resp = ui.add(edit);
                if self.first_frame {
                    resp.request_focus();
                }
                ui.horizontal(|ui| {
                    if fresh && t.is_none() {
                        let label = format!("{} · {}  ▾", self.provider.name(), self.model);
                        egui::containers::menu::MenuButton::new(RichText::new(label).color(T1)).ui(ui, |ui| {
                            for p in [Provider::Claude, Provider::Codex] {
                                for m in p.models() {
                                    if ui.button(format!("{} · {m}", p.name())).clicked() {
                                        self.provider = p;
                                        self.model = m.to_string();
                                    }
                                }
                            }
                        });
                        segmented(ui, &mut self.mode);
                    } else if let Some(t) = t {
                        ui.label(tag(&format!("{} · {}", t.provider.name(), t.model)));
                        let mut mode = t.mode;
                        if segmented(ui, &mut mode) {
                            self.core.edit(&t.id, |x| x.mode = mode);
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if busy {
                            if ui.add(egui::Button::new((ico(icon::STOP).color(T2), "Stop"))).clicked()
                                && let Some(t) = t
                            {
                                self.core.stop(&t.id);
                            }
                            ui.label(tag("esc"));
                        } else {
                            if ui.add_enabled(!self.draft.trim().is_empty(), primary_button("Send")).clicked() {
                                self.send();
                            }
                            ui.label(tag("⌘↵"));
                        }
                    });
                });
            });
    }

    fn changes_panel(&mut self, ui: &mut Ui) {
        egui::Panel::right("changes").exact_size(380.0).resizable(false).frame(Frame::new().fill(BG0).stroke(Stroke::new(1.0, LINE))).show(
            ui,
            |ui| {
                Frame::new().inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
                    ui.set_height(52.0);
                    ui.horizontal_centered(|ui| {
                        ui.label(RichText::new("Changes").font(medium(14.0)).color(T1));
                        if let Some(Ok(c)) = &self.changes {
                            ui.label(tag(&format!(
                                "{} files · +{} −{}",
                                c.len(),
                                c.iter().map(|f| f.added).sum::<usize>(),
                                c.iter().map(|f| f.removed).sum::<usize>()
                            )));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(egui::Button::new(RichText::new("Refresh").size(12.0)).frame(false)).clicked() {
                                self.refresh_changes();
                            }
                        });
                    });
                });
                let files = match &self.changes {
                    Some(Ok(c)) => c.clone(),
                    Some(Err(e)) => {
                        Frame::new().inner_margin(16).show(ui, |ui| ui.label(RichText::new(e).color(T2)));
                        return;
                    }
                    None => vec![],
                };
                let footer_h = 96.0;
                egui::ScrollArea::vertical().max_height(ui.available_height() - footer_h).auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if files.is_empty() {
                        Frame::new().inner_margin(16).show(ui, |ui| ui.label(RichText::new("No changes").color(T3)));
                    }
                    for f in &files {
                        let open = self.expanded.contains(&format!("diff:{}", f.path));
                        let resp = row(ui, false, 8.0, |ui| {
                            ui.label(RichText::new(f.status.to_string()).font(mono(11.0)).color(T3));
                            ui.add(egui::Label::new(RichText::new(&f.path).color(T2)).truncate());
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
                            Frame::new().fill(BG).inner_margin(Margin::symmetric(0, 8)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                for l in f.lines.iter().take(600) {
                                    let (fg, bg) = match l.as_bytes().first() {
                                        Some(b'+') => {
                                            (Color32::from_rgb(0xb7, 0xe4, 0xcc), Color32::from_rgba_unmultiplied(76, 195, 138, 20))
                                        }
                                        Some(b'-') => {
                                            (Color32::from_rgb(0xf0, 0xb3, 0xb5), Color32::from_rgba_unmultiplied(229, 72, 77, 20))
                                        }
                                        Some(b'@') => (T3, Color32::TRANSPARENT),
                                        _ => (T2, Color32::TRANSPARENT),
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
                ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, LINE));
                Frame::new().inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.add(
                        egui::TextEdit::singleline(&mut self.commit_msg)
                            .hint_text(RichText::new("Commit message").color(T2))
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(12, 8)),
                    );
                    ui.horizontal(|ui| {
                        let label = format!("Commit {} file{}", files.len(), if files.len() == 1 { "" } else { "s" });
                        if ui.add_enabled(!files.is_empty(), primary_button(&label)).clicked()
                            && let Some(p) = self.project_path()
                        {
                            let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
                            self.git_note = Some(crate::git::commit(&p, &self.commit_msg, &paths));
                            if matches!(self.git_note, Some(Ok(_))) {
                                self.commit_msg.clear();
                            }
                            self.refresh_changes();
                        }
                        if ui.add(egui::Button::new((ico(icon::GIT_PULL_REQUEST).color(T2), "Create PR"))).clicked()
                            && let Some(p) = self.project_path()
                        {
                            self.git_note = Some(crate::git::create_pr(&p));
                        }
                    });
                    if let Some(note) = &self.git_note {
                        let (text, color) = match note {
                            Ok(t) => (t.as_str(), T2),
                            Err(e) => (e.as_str(), NEG),
                        };
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
                    }
                });
            },
        );
    }

    fn terminal_drawer(&mut self, ui: &mut Ui) {
        let Some(path) = self.project_path() else { return };
        egui::Panel::bottom("terminal")
            .exact_size(220.0)
            .resizable(false)
            .frame(Frame::new().fill(BG0).stroke(Stroke::new(1.0, LINE)).inner_margin(Margin::symmetric(16, 8)))
            .show(ui, |ui| {
                if self.terminal.as_ref().is_none_or(|t| t.cwd != path) {
                    self.terminal = Some(crate::terminal::Terminal::new(ui.ctx(), &path));
                }
                ui.horizontal(|ui| {
                    ui.label(ico(icon::TERMINAL_WINDOW).color(T3));
                    ui.label(RichText::new(&path).size(12.0).color(T3));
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
        } else if ctx.cumulative_frame_nr() == 30 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        } else if ctx.cumulative_frame_nr() < 30 {
            ctx.request_repaint();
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
    egui::Button::new(RichText::new(text.to_string()).color(BG)).fill(T1).corner_radius(CornerRadius::same(8))
}

fn toggle_button(ui: &mut Ui, glyph: &str, text: &str, on: bool) -> egui::Response {
    let b = egui::Button::new((ico(glyph).color(T2), RichText::new(text).size(12.0).color(T1)))
        .fill(if on { RAISED } else { CARD })
        .stroke(Stroke::new(1.0, if on { Color32::from_rgba_unmultiplied(237, 237, 237, 40) } else { LINE }));
    ui.add(b)
}

/// Ask/Auto switch; returns true when changed.
fn segmented(ui: &mut Ui, mode: &mut Mode) -> bool {
    let mut changed = false;
    Frame::new().fill(BG0).corner_radius(8).inner_margin(2).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (m, label) in [(Mode::Auto, "Auto"), (Mode::Ask, "Ask")] {
            let on = *mode == m;
            let b = egui::Button::new(RichText::new(label).size(12.0).color(if on { T1 } else { T2 }))
                .fill(if on { RAISED } else { Color32::TRANSPARENT })
                .stroke(Stroke::NONE)
                .corner_radius(6);
            if ui
                .add(b)
                .on_hover_text(if m == Mode::Ask {
                    "Ask before every command and edit"
                } else {
                    "Work without asking; ask only before risky commands or edits outside the project"
                })
                .clicked()
                && !on
            {
                *mode = m;
                changed = true;
            }
        }
    });
    changed
}

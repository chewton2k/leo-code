use super::*;
use egui::Modifiers as M;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Commands,
    Threads,
    Files,
    Symbols,
}

type Entry = (Cmd, String, String);

const PALETTE_TOP: f32 = 96.0;
/// Everything in the palette around its rows, and the gap kept below it.
const PALETTE_REST: f32 = 196.0;

pub(super) struct Palette {
    pub mode: Mode,
    query: String,
    sel: usize,
    root: Option<String>,
    changed: Instant,
    job: Option<(Instant, Job<Vec<Entry>>)>,
    results: Option<Vec<Entry>>,
}

impl Palette {
    pub fn new(mode: Mode) -> Self {
        Self { mode, query: String::new(), sel: 0, root: None, changed: Instant::now(), job: None, results: None }
    }

    fn search(&mut self, ctx: &egui::Context, root: Option<String>, edited: bool) -> &'static str {
        if edited || self.root != root {
            self.root = root;
            self.changed = Instant::now();
            self.results = None;
            self.sel = 0;
        }
        let Some(root) = &self.root else { return "Open a project or wait for its worktree" };
        if self.query.trim().is_empty() && self.mode == Mode::Symbols {
            return "Type a symbol name to find its definition";
        }
        if self.results.is_some() {
            return "No matches";
        }
        if let Some((started, job)) = &self.job {
            let Some(rows) = job.lock().unwrap().take() else { return "Searching…" };
            let current = *started == self.changed;
            self.job = None;
            if current {
                self.results = Some(rows);
                return "No matches";
            }
        }
        let delay = Duration::from_millis(120).saturating_sub(self.changed.elapsed());
        if delay.is_zero() {
            let (mode, root, query) = (self.mode, root.clone(), self.query.trim().to_owned());
            self.job = Some((self.changed, spawn_job(ctx, move || references(mode, &root, &query))));
        } else {
            ctx.request_repaint_after(delay);
        }
        "Searching…"
    }
}

fn references(mode: Mode, root: &str, query: &str) -> Vec<Entry> {
    if mode == Mode::Files {
        let files = crate::graph::files(root);
        return composer::matching_files(&files, &query.to_lowercase(), 32)
            .map(|path| {
                let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
                (Cmd::Insert(composer::file_reference(path)), file.into(), dir.into())
            })
            .collect();
    }
    crate::graph::symbols(root, query, 32).into_iter().map(|s| {
        let text = format!("{}({} at line {}) ", composer::file_reference(&s.path), s.name, s.line);
        (Cmd::Insert(text), s.name, format!("{}:{}", s.path, s.line))
    }).collect()
}

#[derive(Clone)]
enum Cmd {
    Search(Mode),
    Insert(String),
    Thread(String, String),
    RemoteThread(String, String),
    NewThread,
    OpenProject,
    Settings,
    Changes,
    CodeEditor,
    CodeWorkspace,
    Terminal,
    Details,
    Waiting,
    Agents,
    History,
    Schedules,
    Prompt(bool),
}

fn subsequence(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if hay.is_ascii() && needle.is_ascii() {
        let mut bytes = hay.bytes();
        return needle.bytes().all(|c| bytes.any(|h| h.eq_ignore_ascii_case(&c)));
    }
    let mut hay = hay.chars().flat_map(char::to_lowercase);
    needle.chars().flat_map(char::to_lowercase).all(|c| hay.any(|h| h == c))
}

impl App {
    /// Actions first, then live threads (newest first, project name faint), filtered by `query`.
    fn palette_items(&self, mode: Mode, query: &str) -> Vec<(Cmd, String, String)> {
        let remote_open = self.remote_open();
        let actions = [
            (Cmd::Search(Mode::Threads), "Switch thread"),
            (Cmd::NewThread, "New thread"),
            (Cmd::Search(Mode::Files), "Add file to draft"),
            (Cmd::Search(Mode::Symbols), "Add symbol to draft"),
            (Cmd::Agents, "Agents overview"),
            (Cmd::History, "Thread history"),
            (Cmd::Schedules, "Scheduled tasks"),
            (Cmd::Waiting, "Jump to thread that needs you"),
            (Cmd::Changes, "Toggle Changes and checkpoints"),
            (Cmd::CodeEditor, "Open Code editor"),
            (Cmd::CodeWorkspace, "Open Code workspace (expanded)"),
            (Cmd::Details, "Toggle tool details and thinking"),
            (Cmd::Prompt(true), "Previous message of yours"),
            (Cmd::Prompt(false), "Next message of yours"),
            (Cmd::Terminal, "Toggle Terminal"),
            (Cmd::OpenProject, "Open project"),
            (Cmd::Settings, "Settings"),
        ];
        let local_only = |cmd: &Cmd| {
            matches!(
                cmd,
                Cmd::Search(Mode::Files | Mode::Symbols) | Cmd::Changes | Cmd::CodeEditor | Cmd::CodeWorkspace | Cmd::Terminal
            )
        };
        let st = self.core.lock();
        let matches_draft = mode == Mode::Threads && subsequence("draft", query);
        let remote_threads: Vec<(Cmd, String, String)> = self
            .remote_palette_threads(query)
            .into_iter()
            .map(|(mac_id, tid, title, detail)| (Cmd::RemoteThread(mac_id, tid), title, detail))
            .collect();
        actions.into_iter().filter(|(cmd, label)| mode == Mode::Commands && !(remote_open && local_only(cmd)) && subsequence(label, query))
            .map(|(cmd, label)| (cmd, label.to_string(), String::new()))
            .chain(st.threads.iter().rev().filter(|t| !t.archived && !t.is_side_chat()).filter_map(|t| {
                let (place, false) = st.place(t)? else { return None };
                let matches = subsequence(&t.title, query) || subsequence(place, query);
                if !matches && !matches_draft {
                    return None;
                }
                let draft = mode == Mode::Threads && (composer::has_images(Some(&t.id)) || if self.draft_owner.as_ref() == Some(&t.id) {
                    !self.draft.trim().is_empty()
                } else {
                    !self.drafts.is_empty() && self.drafts.get(&Some(t.id.clone())).is_some_and(|(text, _)| !text.trim().is_empty())
                });
                (matches || draft).then(|| {
                    let detail = if draft { format!("Draft · {place}") } else { place.to_string() };
                    (Cmd::Thread(t.project.clone(), t.id.clone()), t.title.clone(), detail)
                })
            }))
            .chain(remote_threads)
            .collect()
    }

    fn run_palette(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Search(mode) => {
                if self.remote_open() && matches!(mode, Mode::Files | Mode::Symbols) {
                    return;
                }
                self.palette = Some(Palette::new(mode));
            }
            Cmd::Insert(text) => {
                if self.remote_open() {
                    return;
                }
                (self.compare, self.captain_form) = (None, None);
                self.show_agents = false;
                self.show_settings = false;
                self.sync_draft();
                if !self.draft.is_empty() && !self.draft.ends_with(char::is_whitespace) {
                    self.draft.push(' ');
                }
                self.draft.push_str(&text);
                self.focus_composer = true;
            }
            Cmd::Thread(project, id) => {
                self.open_thread(project, id);
            }
            Cmd::RemoteThread(mac_id, id) => {
                self.open_remote_thread(mac_id, id);
            }
            Cmd::NewThread => self.new_thread(),
            Cmd::Prompt(back) => {
                if self.remote_open() {
                    self.remote_ui.prompt_step = (!self.show_settings && !self.page_open()).then_some(back);
                } else {
                    self.prompt_step = (!self.show_settings && !self.page_open()).then_some(back);
                }
            }
            Cmd::OpenProject => self.open_project(),
            Cmd::Settings => self.toggle_settings(),
            Cmd::Changes => self.toggle_changes(),
            Cmd::CodeEditor => {
                if self.remote_open() {
                    return;
                }
                (self.compare, self.captain_form) = (None, None);
                self.show_agents = false;
                self.show_settings = false;
                self.show_changes = true;
                self.editor.tab = changes::RightTab::Code;
            }
            Cmd::CodeWorkspace => {
                if self.remote_open() {
                    return;
                }
                (self.compare, self.captain_form) = (None, None);
                self.show_agents = false;
                self.show_settings = false;
                self.show_changes = true;
                self.editor.tab = changes::RightTab::Code;
                self.editor.expanded = true;
            }
            Cmd::Details => {
                self.details = !self.details;
                self.tool_toggles.clear();
                self.remote_ui.tool_toggles.clear();
            }
            Cmd::Terminal => self.toggle_terminal(),
            Cmd::Waiting => self.jump_waiting(),
            Cmd::Agents => self.toggle_agents(),
            Cmd::History => self.toggle_overview(true),
            Cmd::Schedules => self.open_schedules(),
        }
    }

    pub(super) fn close_palette(&mut self) {
        if let Some(palette) = self.palette.take() {
            self.palette_leaving = Some(palette);
        }
    }

    pub(super) fn palette_ui(&mut self, ctx: &egui::Context) {
        let layer = egui::Id::new("palette");
        let open = self.palette.is_some();
        let progress = presence(ctx, layer, open);
        if open || progress == 0.0 {
            self.palette_leaving = None;
        }
        let Some(mut palette) = self.palette.take().or_else(|| self.palette_leaving.take()) else { return };
        let hint = match palette.mode {
            Mode::Threads => "Find a thread, project or draft",
            Mode::Commands => "Search actions, projects and threads",
            Mode::Files => "Find a file to add to your draft",
            Mode::Symbols => "Find a symbol to add to your draft",
        };
        let input_id = egui::Id::new(("palette-query", hint));
        let heading = match palette.mode {
            Mode::Threads => "Switch thread",
            Mode::Commands => "Command palette",
            Mode::Files => "Project files",
            Mode::Symbols => "Project symbols",
        };
        let mut run = None;
        let mut close = false;
        let backdrop = scrim(ctx, "palette-scrim", progress, open);
        let window = ctx.content_rect().height();
        let top = PALETTE_TOP.min(window * 0.12);
        let y_offset = top - (1.0 - progress) * 10.0;
        let area = egui::Area::new(layer)
            .interactable(open)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, y_offset))
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_opacity(progress);
                Frame::new().fill(p().raised).shadow(pop()).corner_radius(14).inner_margin(12).show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 56.0).clamp(180.0, 520.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(heading).font(medium(14.0)).color(p().text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close = ui.add(egui::Button::new(tag("Close")).frame_when_inactive(false)).clicked();
                        });
                    });
                    ui.add_space(10.0);
                    // Taken before the text field sees them: it would otherwise move its cursor or drop focus.
                    let (down, up, enter) = ui.ctx().input_mut(|i| {
                        open.then(|| (i.consume_key(M::NONE, Key::ArrowDown), i.consume_key(M::NONE, Key::ArrowUp), i.consume_key(M::NONE, Key::Enter)))
                    }).unwrap_or_default();
                    // Same field as the sidebar filter: tinted, padded, a hairline instead of a bright ring when focused.
                    let pad = ((32.0 - ui.text_style_height(&egui::TextStyle::Body)) / 2.0).round() as i8;
                    let edit = ui.scope(|ui| {
                        ui.visuals_mut().selection.stroke = egui::Stroke::new(1.0, p().line);
                        ui.add(
                            egui::TextEdit::singleline(&mut palette.query).id(input_id).hint_text(hint).background_color(p().tint)
                                .margin(egui::Margin::symmetric(12, pad)).desired_width(f32::INFINITY),
                        )
                    }).inner;
                    if open {
                        ui.memory_mut(|m| m.request_focus(input_id));
                    }
                    let reset_scroll = palette.results.is_none() || edit.changed();
                    let none_yet = "No threads yet.";
                    let empty = if matches!(palette.mode, Mode::Commands | Mode::Threads) {
                        if edit.changed() || palette.results.is_none() {
                            palette.results = Some(self.palette_items(palette.mode, &palette.query));
                            palette.sel = 0;
                        }
                        match (palette.mode, palette.query.trim().is_empty()) {
                            (Mode::Threads, true) => none_yet,
                            (Mode::Threads, false) => "No matching threads. Try a project name or “draft”.",
                            _ => "No matching commands or threads.",
                        }
                    } else {
                        palette.search(ctx, self.git_dir(), edit.changed())
                    };
                    let items = palette.results.as_deref().unwrap_or_default();
                    let mut sel = palette.sel;
                    if !items.is_empty() {
                        if down { sel = (sel + 1) % items.len(); }
                        if up { sel = (sel + items.len() - 1) % items.len(); }
                    }
                    palette.sel = sel;
                    ui.add_space(8.0);
                    if items.is_empty() {
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(RichText::new(empty).color(p().muted)).wrap());
                        ui.add_space(8.0);
                    }
                    let mut pick = enter.then_some(sel);
                    let height = (items.len() as f32 * (32.0 + ui.spacing().item_spacing.y)).min((window - top - PALETTE_REST).clamp(80.0, 360.0));
                    let scroll = egui::ScrollArea::vertical().id_salt(heading).min_scrolled_height(height).max_height(height).auto_shrink([false, true]);
                    let scroll = if reset_scroll { scroll.vertical_scroll_offset(0.0) } else { scroll };
                    let moved = !up && !down && !enter && !edit.changed() && ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                    let mut hovered = None;
                    scroll.show_rows(ui, 32.0, items.len(), |ui, rows| {
                        if !items.is_empty() && (down || up || edit.changed()) {
                            let offset = (sel as f32 - rows.start as f32) * (32.0 + ui.spacing().item_spacing.y);
                            let pos = ui.max_rect().min + egui::vec2(0.0, offset);
                            ui.scroll_to_rect(egui::Rect::from_min_size(pos, egui::vec2(ui.available_width(), 32.0)), None);
                        }
                        for i in rows {
                            let (_, label, project) = &items[i];
                            let r = row(ui, label, i == sel, 0.0, |ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !project.is_empty() {
                                        let size = egui::vec2(ui.available_width() * 0.34, 18.0);
                                        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                                            ui.set_min_size(size);
                                            ui.add(egui::Label::new(RichText::new(project).size(12.0).color(p().muted)).truncate());
                                        });
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(egui::Label::new(RichText::new(label).color(p().text)).truncate());
                                    });
                                });
                            });
                            if i == 0 {
                                self.hot.insert("palette-first", r.rect);
                            }
                            if moved && r.hovered() {
                                hovered = Some(i);
                            }
                            if r.on_hover_text(format!("{label}  {project}").trim_end()).clicked() {
                                pick = Some(i);
                            }
                        }
                    });
                    if let Some(i) = hovered {
                        sel = i;
                        palette.sel = i;
                    }
                    if items.len() > 1 {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(tag(&format!("{} of {}", sel + 1, items.len())));
                        });
                    }
                    if let Some(i) = pick.filter(|i| *i < items.len()) {
                        run = palette.results.as_ref().map(|rows| rows[i].0.clone());
                    }
                });
            });
        if !open {
            self.palette_leaving = Some(palette);
            return;
        }
        let outside = backdrop
            || ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|pos| !area.response.rect.contains(pos)));
        if let Some(cmd) = run {
            self.palette_leaving = Some(palette);
            self.run_palette(cmd);
        } else if !outside && !close {
            self.palette = Some(palette);
        } else {
            self.palette_leaving = Some(palette);
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
impl App {
    pub(super) fn palette_labels_for_test(&self) -> Vec<String> {
        self.palette_items(Mode::Commands, "").into_iter().map(|(_, label, _)| label).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_preserves_order_case_and_unicode() {
        assert!(subsequence("Keyboard", "KbD"));
        assert!(!subsequence("Keyboard", "dbk"));
        assert!(subsequence("Éditeur 東京", "é東"));
        assert!(subsequence("Review", ""));
    }

    #[test]
    fn inserting_after_a_thread_switch_preserves_the_other_drafts_paste() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let first = app.core.new_thread(&project, Provider::Codex, "default", None);
        let second = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project.clone(), first.clone());
        app.sync_draft();
        let chip = "[Pasted 50 lines]";
        app.draft = chip.into();
        app.pastes.insert(chip.into(), "private".into());
        let rows = app.palette_items(Mode::Threads, "draft");
        assert_eq!(rows.len(), 1);
        assert!(matches!(&rows[0].0, Cmd::Thread(_, id) if id == &first));
        app.run_palette(Cmd::Thread(project.clone(), second));
        app.run_palette(Cmd::Insert("@src/main.rs".into()));
        assert_eq!(app.draft, "@src/main.rs");
        assert_eq!(app.palette_items(Mode::Threads, "draft").len(), 2);
        assert!(app.pastes.is_empty());
        app.run_palette(Cmd::Thread(project, first));
        app.run_palette(Cmd::Insert("@src/lib.rs".into()));
        assert_eq!(app.draft, format!("{chip} @src/lib.rs"));
        assert_eq!(app.pastes[chip], "private");
    }

    #[test]
    fn switcher_wraps_to_the_last_thread_and_scrolls_it_into_view() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let mut palette = Palette::new(Mode::Threads);
        palette.results = Some((0..500).map(|i| (Cmd::Thread("p".into(), i.to_string()), format!("Item {i}"), "repo".into())).collect());
        app.palette = Some(palette);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut frame = |time, key| {
            let mut input = egui::RawInput { time: Some(time), ..Default::default() };
            if let Some(key) = key {
                input.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: M::NONE });
            }
            ctx.run_ui(input, |_| app.palette_ui(&ctx))
        };
        frame(0.0, None);
        frame(0.1, Some(Key::ArrowUp));
        frame(0.2, None);
        for i in 3..10 { frame(i as f64 * 0.1, None); }
        let output = frame(1.0, None);
        assert!(output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Item 499" && s.clip_rect.contains(t.pos))));
        assert!(output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "500 of 500" && s.clip_rect.contains(t.pos))));
        frame(1.1, Some(Key::Enter));
        assert_eq!(app.thread.as_deref(), Some("499"));
    }

    #[test]
    fn file_results_rank_names_before_directories_and_preserve_spaces() {
        let files = ["probe/a.rs", "src/PROBE.rs", "src/probe test.rs"].map(String::from);
        assert_eq!(composer::matching_files(&files, "probe", 2).collect::<Vec<_>>(), ["src/PROBE.rs", "src/probe test.rs"]);
        assert_eq!(composer::file_reference(&files[2]), "\"src/probe test.rs\" ");
    }

    #[test]
    fn typing_after_results_arrive_can_start_the_next_lookup() {
        let mut palette = Palette::new(Mode::Files);
        palette.root = Some("repo".into());
        palette.job = Some((palette.changed, Arc::new(Mutex::new(Some(vec![])))));
        let ctx = egui::Context::default();
        palette.search(&ctx, Some("repo".into()), false);
        assert!(palette.results.is_some() && palette.job.is_none());
        palette.query = "main".into();
        palette.search(&ctx, Some("repo".into()), true);
        assert!(palette.results.is_none() && palette.job.is_none());
    }

    #[test]
    fn switching_roots_discards_old_search_results() {
        let mut search = Palette::new(Mode::Files);
        search.root = Some("old".into());
        let rows = vec![(Cmd::Insert("@old".into()), "old".into(), String::new())];
        search.job = Some((search.changed - Duration::from_secs(1), Arc::new(Mutex::new(Some(rows)))));
        let ctx = egui::Context::default();
        search.search(&ctx, Some("new".into()), false);
        assert!(search.results.is_none() && search.job.is_none());
    }
}

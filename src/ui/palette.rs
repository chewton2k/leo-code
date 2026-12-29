use super::keys::Action;
use super::*;
use egui::Modifiers as M;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Commands,
    Threads,
    Files,
    Symbols,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    NeedsYou,
    Recent,
    Actions,
    Results,
}

impl Group {
    fn heading(self) -> Option<&'static str> {
        match self {
            Self::NeedsYou => Some("Needs you"),
            Self::Recent => Some("Recent"),
            Self::Actions => Some("Actions"),
            Self::Results => None,
        }
    }
}

struct Entry {
    cmd: Cmd,
    group: Group,
    glyph: &'static str,
    label: String,
    detail: String,
    shortcut: Option<Action>,
}

enum DisplayRow {
    Heading(&'static str),
    Item(usize),
}

const PALETTE_TOP: f32 = 96.0;
const PALETTE_REST: f32 = 164.0;
const ROW_H: f32 = 34.0;
const HEADER_H: f32 = 24.0;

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
                Entry {
                    cmd: Cmd::Insert(composer::file_reference(path)),
                    group: Group::Results,
                    glyph: icon::FILE,
                    label: file.into(),
                    detail: dir.into(),
                    shortcut: None,
                }
            })
            .collect();
    }
    crate::graph::symbols(root, query, 32).into_iter().map(|s| {
        let text = format!("{}({} at line {}) ", composer::file_reference(&s.path), s.name, s.line);
        Entry {
            cmd: Cmd::Insert(text),
            group: Group::Results,
            glyph: icon::CODE,
            label: s.name,
            detail: format!("{}:{}", s.path, s.line),
            shortcut: None,
        }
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
    fn palette_items(&self, mode: Mode, query: &str) -> Vec<Entry> {
        let remote_open = self.remote_open();
        let actions = [
            (Cmd::Search(Mode::Threads), icon::CHAT_CIRCLE, "Switch thread", Some(Action::Threads)),
            (Cmd::NewThread, icon::PLUS, "New thread", Some(Action::NewThread)),
            (Cmd::Search(Mode::Files), icon::FILE, "Add file to draft", Some(Action::Files)),
            (Cmd::Search(Mode::Symbols), icon::BRACKETS_CURLY, "Add symbol to draft", Some(Action::Symbols)),
            (Cmd::Agents, icon::USERS_THREE, "Agents overview", Some(Action::Agents)),
            (Cmd::History, icon::CLOCK_COUNTER_CLOCKWISE, "Thread history", None),
            (Cmd::Schedules, icon::CALENDAR, "Scheduled tasks", None),
            (Cmd::Waiting, icon::WARNING, "Jump to thread that needs you", Some(Action::Waiting)),
            (Cmd::Changes, icon::GIT_DIFF, "Toggle Changes and checkpoints", Some(Action::Changes)),
            (Cmd::CodeEditor, icon::FILE_CODE, "Open Code editor", None),
            (Cmd::CodeWorkspace, icon::ARROWS_OUT, "Open Code workspace (expanded)", None),
            (Cmd::Details, icon::EYE, "Toggle tool details and thinking", Some(Action::Details)),
            (Cmd::Prompt(true), icon::ARROW_UP, "Previous message of yours", Some(Action::PrevPrompt)),
            (Cmd::Prompt(false), icon::ARROW_DOWN, "Next message of yours", Some(Action::NextPrompt)),
            (Cmd::Terminal, icon::TERMINAL, "Toggle Terminal", Some(Action::Terminal)),
            (Cmd::OpenProject, icon::FOLDER_SIMPLE, "Open project", Some(Action::OpenProject)),
            (Cmd::Settings, icon::GEAR_SIX, "Settings", Some(Action::Settings)),
        ];
        let local_only = |cmd: &Cmd| {
            matches!(
                cmd,
                Cmd::Search(Mode::Files | Mode::Symbols) | Cmd::Changes | Cmd::CodeEditor | Cmd::CodeWorkspace | Cmd::Terminal
            )
        };
        let st = self.core.lock();
        let matches_draft = mode == Mode::Threads && subsequence("draft", query);
        let mut needs_you = Vec::new();
        let mut recent = Vec::new();
        for t in st.threads.iter().rev().filter(|t| !t.archived && !t.is_side_chat()) {
            let Some((place, false)) = st.place(t) else { continue };
            let matches = subsequence(&t.title, query) || subsequence(place, query);
            let draft = mode == Mode::Threads && (composer::has_images(Some(&t.id)) || if self.draft_owner.as_ref() == Some(&t.id) {
                !self.draft.trim().is_empty()
            } else {
                !self.drafts.is_empty() && self.drafts.get(&Some(t.id.clone())).is_some_and(|(text, _)| !text.trim().is_empty())
            });
            if !matches && !(matches_draft && draft) {
                continue;
            }
            if t.status == Status::WaitingApproval {
                let detail = if draft { format!("approval · Draft · {place}") } else { format!("approval · {place}") };
                needs_you.push(Entry {
                    cmd: Cmd::Thread(t.project.clone(), t.id.clone()),
                    group: Group::NeedsYou,
                    glyph: icon::WARNING,
                    label: t.title.clone(),
                    detail,
                    shortcut: None,
                });
            } else {
                let detail = if draft { format!("Draft · {place}") } else { place.to_string() };
                recent.push(Entry {
                    cmd: Cmd::Thread(t.project.clone(), t.id.clone()),
                    group: Group::Recent,
                    glyph: icon::CHAT_CIRCLE,
                    label: t.title.clone(),
                    detail,
                    shortcut: None,
                });
            }
        }
        drop(st);
        let remote_threads = self
            .remote_palette_threads(query)
            .into_iter()
            .map(|(mac_id, tid, title, detail)| Entry {
                cmd: Cmd::RemoteThread(mac_id, tid),
                group: Group::Recent,
                glyph: icon::DESKTOP,
                label: title,
                detail,
                shortcut: None,
            });
        recent.extend(remote_threads);
        let action_entries = actions
            .into_iter()
            .filter(|(cmd, _, label, _)| mode == Mode::Commands && !(remote_open && local_only(cmd)) && subsequence(label, query))
            .map(|(cmd, glyph, label, shortcut)| Entry {
                cmd,
                group: Group::Actions,
                glyph,
                label: label.to_string(),
                detail: String::new(),
                shortcut,
            });
        needs_you.into_iter().chain(recent).chain(action_entries).collect()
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
            Mode::Commands => "Search threads and actions",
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
                Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).shadow(pop()).corner_radius(14).inner_margin(12).show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 56.0).clamp(180.0, 520.0));
                    let (down, up, enter) = ui.ctx().input_mut(|i| {
                        open.then(|| (i.consume_key(M::NONE, Key::ArrowDown), i.consume_key(M::NONE, Key::ArrowUp), i.consume_key(M::NONE, Key::Enter)))
                    }).unwrap_or_default();
                    let edit = Frame::new()
                        .fill(p().tint)
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(ico(icon::MAGNIFYING_GLASS).size(14.0).color(p().faint));
                                ui.add(
                                    egui::TextEdit::singleline(&mut palette.query)
                                        .id(input_id)
                                        .frame(Frame::NONE)
                                        .hint_text(hint)
                                        .desired_width(f32::INFINITY),
                                )
                            })
                            .inner
                        })
                        .inner;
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
                    let mut display_rows = Vec::with_capacity(items.len() + 3);
                    let mut last_group = None;
                    for (i, item) in items.iter().enumerate() {
                        if last_group != Some(item.group) {
                            last_group = Some(item.group);
                            if let Some(title) = item.group.heading() {
                                display_rows.push(DisplayRow::Heading(title));
                            }
                        }
                        display_rows.push(DisplayRow::Item(i));
                    }
                    ui.add_space(6.0);
                    if items.is_empty() {
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if palette.job.is_some() {
                                blot(ui, 14.0, p().agent);
                            }
                            ui.add(egui::Label::new(RichText::new(empty).color(p().muted)).wrap());
                        });
                        ui.add_space(10.0);
                    }
                    let mut pick = enter.then_some(sel);
                    let total_h = display_rows.iter().fold(0.0_f32, |acc, r| match r {
                        DisplayRow::Heading(_) => acc + HEADER_H,
                        DisplayRow::Item(_) => acc + ROW_H,
                    });
                    let height = (total_h + display_rows.len().saturating_sub(1) as f32 * 1.0).min((window - top - PALETTE_REST).clamp(80.0, 380.0));
                    let scroll = egui::ScrollArea::vertical().id_salt(heading).min_scrolled_height(height).max_height(height).auto_shrink([false, true]);
                    let scroll = if reset_scroll { scroll.vertical_scroll_offset(0.0) } else { scroll };
                    let moved = !up && !down && !enter && !edit.changed() && ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                    let mut hovered = None;
                    let uniform = display_rows.iter().all(|r| matches!(r, DisplayRow::Item(_)));
                    let draw_entry = |ui: &mut Ui, i: usize, sel: usize, hovered: &mut Option<usize>, pick: &mut Option<usize>, hot: &mut HashMap<&'static str, egui::Rect>| {
                        let entry = &items[i];
                        let key_label = entry.shortcut.map(|a| self.keys.label(a));
                        let r = row_of(ui, ROW_H, &entry.label, i == sel, 0.0, |ui| {
                            let icon_color = if entry.group == Group::NeedsYou { p().warn } else { p().muted };
                            ui.add_sized([16.0, 16.0], egui::Label::new(ico(entry.glyph).size(14.0).color(icon_color)));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if let Some(ref k) = key_label {
                                    kbd(ui, k);
                                }
                                if !entry.detail.is_empty() {
                                    let max_w = (ui.available_width() * 0.36).max(40.0);
                                    ui.allocate_ui_with_layout(egui::vec2(max_w, 18.0), Layout::right_to_left(Align::Center), |ui| {
                                        ui.add(egui::Label::new(RichText::new(&entry.detail).size(12.0).color(p().faint)).truncate());
                                    });
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(egui::Label::new(RichText::new(&entry.label).color(p().text)).truncate());
                                });
                            });
                        });
                        if i == 0 {
                            hot.insert("palette-first", r.rect);
                        }
                        if moved && r.hovered() {
                            *hovered = Some(i);
                        }
                        let tip = match (entry.detail.is_empty(), &key_label) {
                            (true, None) => entry.label.clone(),
                            (false, None) => format!("{}  {}", entry.label, entry.detail),
                            (true, Some(k)) => format!("{}  {k}", entry.label),
                            (false, Some(k)) => format!("{}  {}  {k}", entry.label, entry.detail),
                        };
                        if r.on_hover_text(tip).clicked() {
                            *pick = Some(i);
                        }
                    };
                    if uniform {
                        ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            scroll.show_rows(ui, ROW_H, items.len(), |ui, rows| {
                                if !items.is_empty() && (down || up || edit.changed()) {
                                    let offset = (sel as f32 - rows.start as f32) * (ROW_H + 1.0);
                                    let pos = ui.max_rect().min + egui::vec2(0.0, offset);
                                    ui.scroll_to_rect(egui::Rect::from_min_size(pos, egui::vec2(ui.available_width(), ROW_H)), None);
                                }
                                for i in rows {
                                    draw_entry(ui, i, sel, &mut hovered, &mut pick, &mut self.hot);
                                }
                            });
                        });
                    } else {
                        scroll.show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            let mut heading_idx = 0usize;
                            for dr in &display_rows {
                                match *dr {
                                    DisplayRow::Heading(title) => {
                                        if heading_idx > 0 {
                                            ui.add_space(5.0);
                                        }
                                        heading_idx += 1;
                                        let (hr, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::hover());
                                        let pos = egui::pos2(hr.left() + 10.0, hr.center().y);
                                        let color = if title == "Needs you" { p().warn } else { p().faint };
                                        ui.painter().text(pos, egui::Align2::LEFT_CENTER, title, medium(11.0), color);
                                    }
                                    DisplayRow::Item(i) => {
                                        let before = ui.cursor().top();
                                        draw_entry(ui, i, sel, &mut hovered, &mut pick, &mut self.hot);
                                        if i == sel && (down || up || edit.changed()) {
                                            let r = egui::Rect::from_min_size(egui::pos2(ui.max_rect().left(), before), egui::vec2(ui.available_width(), ROW_H));
                                            ui.scroll_to_rect(r, None);
                                        }
                                    }
                                }
                            }
                        });
                    }
                    if let Some(i) = hovered {
                        sel = i;
                        palette.sel = i;
                    }
                    ui.add_space(6.0);
                    let (sep, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().hline(sep.x_range(), sep.center().y, Stroke::new(1.0, p().line));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        kbd(ui, "↑↓");
                        ui.label(RichText::new("move").size(12.0).color(p().faint));
                        ui.add_space(4.0);
                        kbd(ui, "↵");
                        ui.label(RichText::new("open").size(12.0).color(p().faint));
                        ui.add_space(4.0);
                        kbd(ui, "esc");
                        ui.label(RichText::new("close").size(12.0).color(p().faint));
                        if items.len() > 1 {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(format!("{} of {}", sel + 1, items.len())).size(12.0).color(p().faint));
                            });
                        }
                    });
                    if let Some(i) = pick.filter(|i| *i < items.len()) {
                        run = palette.results.as_ref().map(|rows| rows[i].cmd.clone());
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
        } else if !outside {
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
        self.palette_items(Mode::Commands, "").into_iter().map(|entry| entry.label).collect()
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
        assert!(matches!(&rows[0].cmd, Cmd::Thread(_, id) if id == &first));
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
    fn palette_puts_needs_you_first_and_shows_only_real_shortcuts() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let normal = app.core.new_thread(&project, Provider::Claude, "default", None);
        let waiting = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.core.edit(&normal, |t| t.title = "Normal thread".into());
        app.core.edit(&waiting, |t| {
            t.title = "Waiting thread".into();
            t.status = Status::WaitingApproval;
        });
        let rows = app.palette_items(Mode::Commands, "");
        assert_eq!(rows[0].label, "Waiting thread");
        assert_eq!(rows[0].group, Group::NeedsYou);
        assert!(rows[0].shortcut.is_none());
        assert_eq!(rows[1].label, "Normal thread");
        assert_eq!(rows[1].group, Group::Recent);
        assert!(rows[1].shortcut.is_none());
        let settings = rows.iter().find(|r| r.label == "Settings").unwrap();
        assert_eq!(settings.shortcut, Some(Action::Settings));
        let history = rows.iter().find(|r| r.label == "Thread history").unwrap();
        assert!(history.shortcut.is_none());
    }

    #[test]
    fn switcher_wraps_to_the_last_thread_and_scrolls_it_into_view() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let mut palette = Palette::new(Mode::Threads);
        palette.results = Some((0..500).map(|i| Entry {
            cmd: Cmd::Thread("p".into(), i.to_string()),
            group: Group::Results,
            glyph: icon::CHAT_CIRCLE,
            label: format!("Item {i}"),
            detail: "repo".into(),
            shortcut: None,
        }).collect());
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
        let rows = vec![Entry {
            cmd: Cmd::Insert("@old".into()),
            group: Group::Results,
            glyph: icon::FILE,
            label: "old".into(),
            detail: String::new(),
            shortcut: None,
        }];
        search.job = Some((search.changed - Duration::from_secs(1), Arc::new(Mutex::new(Some(rows)))));
        let ctx = egui::Context::default();
        search.search(&ctx, Some("new".into()), false);
        assert!(search.results.is_none() && search.job.is_none());
    }
}

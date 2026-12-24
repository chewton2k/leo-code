use super::*;
use crate::git::{self, Source};
use egui::Modifiers as M;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
enum Then {
    Add,
    Create(String),
    Clone(Source, String),
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Start,
    Name,
    Address,
    GitHub,
    Folder(Then),
}

#[derive(Clone)]
enum Choice {
    Go(Step),
    Paste(Source, String),
    Project(String),
    Enter(String),
}

pub(super) struct Import {
    step: Step,
    query: String,
    sel: usize,
    error: Option<String>,
    listing: Option<(PathBuf, Job<Listed>)>,
    cursor_to_end: bool,
}

pub(super) struct Cloning {
    name: String,
    dest: PathBuf,
    started: Instant,
    progress: Arc<git::Progress>,
    result: Job<Result<(), String>>,
    failed: Option<String>,
}

impl Cloning {
    pub(super) fn summary(&self) -> (String, bool) {
        match self.failed {
            Some(_) => (format!("Could not set up {}", self.name), true),
            None => (format!("Setting up {}…", self.name), false),
        }
    }
}

type Listed = Result<Vec<String>, String>;

const FIELD: &str = "import-query";
const SOURCES: [(&str, &str, &str); 4] = [
    (icon::GIT_BRANCH, "New project", "Start a new Git repository from a name"),
    (icon::FOLDER_PLUS, "Local folder", "Browse a folder on disk"),
    (icon::LINK, "Git URL", "Clone from a remote address"),
    (icon::GITHUB_LOGO, "GitHub repository", "Clone owner/name"),
];
const SHORTCUT_KEYS: [Key; 5] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5];

impl Import {
    pub(super) fn new() -> Self {
        Self { step: Step::Start, query: String::new(), sel: 0, error: None, listing: None, cursor_to_end: false }
    }

    fn show(&mut self, step: Step, query: String) {
        (self.step, self.query, self.sel, self.error, self.cursor_to_end) = (step, query, 0, None, true);
    }

    fn folders(&mut self, ctx: &egui::Context, home: &str) -> Option<Result<Vec<String>, String>> {
        let (dir, partial) = split_path(&self.query);
        let dir = expand(dir, home);
        if self.listing.as_ref().is_none_or(|(at, _)| *at != dir) {
            let at = dir.clone();
            self.listing = Some((dir, spawn_job(ctx, move || list_folders(&at))));
        }
        let (_, job) = self.listing.as_ref()?;
        let listed = job.lock().unwrap_or_else(|e| e.into_inner());
        listed.as_ref().map(|listed| listed.as_ref().map(|names| matching(names, partial)).map_err(String::clone))
    }
}

fn list_folders(dir: &Path) -> Result<Vec<String>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("Could not read this folder: {e}")),
    };
    let mut names: Vec<String> = entries.flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    Ok(names)
}

fn matching(names: &[String], partial: &str) -> Vec<String> {
    let partial = partial.to_lowercase();
    names.iter()
        .filter(|name| name.to_lowercase().starts_with(&partial) && (partial.starts_with('.') || !name.starts_with('.')))
        .take(200)
        .cloned()
        .collect()
}

fn split_path(query: &str) -> (&str, &str) {
    query.rfind('/').map_or(("", query), |at| query.split_at(at + 1))
}

fn expand(path: &str, home: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some(rest) if !home.is_empty() => PathBuf::from(format!("{}{rest}", home.trim_end_matches('/'))),
        _ => PathBuf::from(path),
    }
}

fn already_there(folder: &Path, name: &str) -> Option<String> {
    (folder.is_absolute() && folder.join(name).exists()).then(|| format!("“{name}” already exists here. Choose another folder."))
}

fn parent_path(query: &str) -> Option<&str> {
    let inner = query.strip_suffix('/')?;
    inner.rfind('/').map(|at| &query[..at + 1])
}

impl App {
    pub(super) fn open_project(&mut self) {
        self.show_settings = false;
        self.palette = None;
        self.import = Some(Import::new());
    }

    pub(super) fn poll_cloning(&mut self) {
        let Some(cloning) = &self.cloning else { return };
        let Some(result) = cloning.result.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let watching = self.import.as_ref().is_some_and(|import| import.step == Step::Start);
        let Some(mut cloning) = self.cloning.take() else { return };
        let name = cloning.name.clone();
        match result {
            Ok(()) if watching => {
                self.import = None;
                self.add_project(&cloning.dest);
                self.toast(format!("Added {name}"));
            }
            Ok(()) => {
                let id = self.register_project(&cloning.dest);
                self.toast_with_action(format!("Added {name}"), "Open", ToastAction::OpenProject(id));
            }
            Err(error) if error == git::CANCELLED => self.toast(format!("Cancelled {name}")),
            Err(error) => {
                if !watching {
                    self.toast_with_action(format!("Could not set up {name}"), "Show", ToastAction::ShowImport);
                }
                cloning.failed = Some(error);
                self.cloning = Some(cloning);
            }
        }
    }

    pub(super) fn stop_cloning(&mut self) {
        let Some(cloning) = self.cloning.take().filter(|cloning| cloning.failed.is_none()) else { return };
        cloning.progress.cancel();
        let give_up = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = cloning.result.lock().unwrap_or_else(|e| e.into_inner()).take() {
                if result.is_ok() {
                    self.register_project(&cloning.dest);
                }
                return;
            }
            if Instant::now() >= give_up {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn register_project(&mut self, path: &Path) -> String {
        let tidy: PathBuf = path.components().collect();
        let real = std::fs::canonicalize(&tidy).ok();
        let known: Vec<String> = self.core.lock().projects.iter().map(|project| project.path.clone()).collect();
        let same = known.into_iter().find(|known| real.is_some() && std::fs::canonicalize(known).ok() == real);
        self.core.open_project(&same.unwrap_or_else(|| tidy.to_string_lossy().into_owned()))
    }

    fn add_project(&mut self, path: &Path) {
        let id = self.register_project(path);
        self.core.set_project_archived(&id, false);
        self.select_project(id);
    }

    fn cloning_status(&mut self, ui: &mut Ui) {
        let Some(cloning) = &self.cloning else { return };
        let (title, failed) = cloning.summary();
        let seconds = cloning.started.elapsed().as_secs();
        let (mut cancel, mut dismiss, mut at) = (false, false, None);
        Frame::new().inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                if !failed {
                    blot(ui, 12.0, p().agent);
                }
                let title = if failed { title } else { format!("{title} {}:{:02}", seconds / 60, seconds % 60) };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let button = ui.button(if failed { "Dismiss" } else { "Cancel" });
                    at = Some(button.rect);
                    (cancel, dismiss) = (!failed && button.clicked(), failed && button.clicked());
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(title).color(if failed { p().bad } else { p().text })).truncate());
                    });
                });
            });
            match &cloning.failed {
                Some(error) => {
                    ui.add(egui::Label::new(RichText::new(error).size(12.0).color(p().muted)).wrap());
                }
                None => {
                    let line = cloning.progress.line();
                    let line = if line.is_empty() { "Starting…".to_string() } else { line };
                    ui.add(egui::Label::new(RichText::new(line).font(mono(12.0)).color(p().muted)).truncate());
                    ui.label(RichText::new("Close this to keep working; it carries on").size(12.0).color(p().faint));
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                }
            }
        });
        if let Some(rect) = at {
            self.hot.insert("import-cancel", rect);
        }
        if cancel {
            cloning.progress.cancel();
        }
        if dismiss {
            self.cloning = None;
        }
        let line = ui.cursor();
        ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
    }

    fn start_folder(&self, home: &str) -> String {
        let recent = self.core.lock().projects.iter().rev().find(|p| !p.archived)
            .and_then(|p| Path::new(&p.path).parent().map(|d| d.to_string_lossy().into_owned()));
        recent.filter(|dir| Path::new(dir).is_dir()).map_or_else(|| "~/".into(), |dir| format!("{}/", tilde(&dir, home).trim_end_matches('/')))
    }

    fn finish_import(&mut self, ctx: &egui::Context, then: Then, folder: PathBuf) -> Result<(), String> {
        if !folder.is_absolute() || !folder.is_dir() {
            return Err("That folder does not exist".into());
        }
        let (name, dest, source) = match then {
            Then::Add => {
                self.add_project(&folder);
                return Ok(());
            }
            Then::Create(name) => (name.clone(), folder.join(name), None),
            Then::Clone(source, name) => (name.clone(), folder.join(name), Some(source)),
        };
        if self.cloning.as_ref().is_some_and(|cloning| cloning.failed.is_none()) {
            return Err("Another project is still being set up".into());
        }
        if dest.exists() {
            return Err(format!("{} already exists", dest.display()));
        }
        let progress = Arc::<git::Progress>::default();
        let (at, told) = (dest.clone(), progress.clone());
        let result = spawn_job(ctx, move || match source {
            Some(source) => git::clone_project(&source, &at, &told),
            None => git::new_project(&at, &told),
        });
        self.cloning = Some(Cloning { name, dest, started: Instant::now(), progress, result, failed: None });
        self.import = Some(Import::new());
        Ok(())
    }

    pub(super) fn import_ui(&mut self, ctx: &egui::Context) {
        let Some(mut import) = self.import.take() else { return };
        let home = std::env::var("HOME").unwrap_or_default();
        let (projects, current): (Vec<Project>, Option<String>) = {
            let st = self.core.lock();
            let mut stored = st.projects.clone();
            stored.sort_by_key(|p| p.archived);
            (stored, self.project.clone())
        };
        let needle = import.query.trim().to_lowercase();
        let mut choices: Vec<Choice> = Vec::new();
        let mut hint = "Search";
        let mut note: Option<String> = None;
        let mut enter_step: Option<Step> = None;
        let mut action = "";
        match &import.step {
            Step::Start => {
                let steps = [Step::Name, Step::Folder(Then::Add), Step::Address, Step::GitHub];
                match git::pasted_source(&import.query) {
                    Some(Ok((source, name))) => choices.push(Choice::Paste(source, name)),
                    Some(Err(e)) => note = Some(e),
                    None => {}
                }
                choices.extend(SOURCES.iter().zip(steps).filter(|((_, name, _), _)| name.to_lowercase().contains(&needle)).map(|(_, step)| Choice::Go(step)));
                choices.extend(projects.iter().filter(|p| p.name.to_lowercase().contains(&needle)).map(|p| Choice::Project(p.id.clone())));
            }
            Step::Name => {
                hint = "Name of the new project";
                match git::folder_name(&import.query) {
                    Ok(name) => enter_step = Some(Step::Folder(Then::Create(name.to_string()))),
                    Err(e) if !needle.is_empty() => note = Some(e),
                    Err(_) => note = Some("Type a name, then choose where to put it".into()),
                }
            }
            Step::Address | Step::GitHub => {
                let github = import.step == Step::GitHub;
                hint = if github { "owner/name" } else { "https://… or git@host:path" };
                let parsed = if github { git::github_source(&import.query) } else { git::url_source(&import.query) };
                match parsed {
                    Ok((source, name)) => enter_step = Some(Step::Folder(Then::Clone(source, name))),
                    Err(e) if !needle.is_empty() => note = Some(e),
                    Err(_) => note = Some("Paste the repository, then choose where to clone it".into()),
                }
            }
            Step::Folder(then) => {
                hint = "~/";
                action = match then {
                    Then::Add => "Add",
                    Then::Create(_) => "Create here",
                    Then::Clone(..) => "Clone here",
                };
                match import.folders(ctx, &home) {
                    Some(Ok(names)) => choices.extend(names.into_iter().map(Choice::Enter)),
                    Some(Err(error)) => note = Some(error),
                    None => note = Some("Reading folders…".into()),
                }
            }
        }

        let taken = match &import.step {
            Step::Folder(Then::Create(name) | Then::Clone(_, name)) => already_there(&expand(&import.query, &home), name),
            _ => None,
        };

        let count = choices.len();
        let end = egui::text::CCursor::new(import.query.chars().count()).index;
        let caret_at_end = egui::TextEdit::load_state(ctx, egui::Id::new(FIELD))
            .and_then(|state| state.cursor.char_range())
            .is_none_or(|range| range.primary.index == end && range.secondary.index == end);
        let (mut down, mut up, mut enter, mut confirm, mut back, mut escape, mut jump) = (false, false, false, false, false, false, None);
        ctx.input_mut(|i| {
            confirm = i.consume_key(M::COMMAND, Key::Enter);
            enter = i.consume_key(M::NONE, Key::Enter);
            down = i.consume_key(M::NONE, Key::ArrowDown);
            up = i.consume_key(M::NONE, Key::ArrowUp);
            escape = i.consume_key(M::NONE, Key::Escape);
            let up_a_level = caret_at_end && matches!(import.step, Step::Folder(_)) && parent_path(&import.query).is_some();
            if up_a_level || (import.query.is_empty() && import.step != Step::Start) {
                back = i.consume_key(M::NONE, Key::Backspace);
            }
            if import.step == Step::Start {
                jump = SHORTCUT_KEYS.iter().position(|key| i.consume_key(M::COMMAND, *key));
            }
        });
        if count > 0 {
            if down { import.sel = (import.sel + 1) % count; }
            if up { import.sel = (import.sel + count - 1) % count; }
            import.sel = import.sel.min(count - 1);
        }

        let mut picked = None;
        let mut leave = false;
        let mut browse = false;
        let width = (ctx.content_rect().width() - 80.0).clamp(280.0, 600.0);
        let height = (ctx.content_rect().height() - 320.0).clamp(120.0, 400.0);
        let frame = Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(16).shadow(pop());
        let id = egui::Id::new("import-project");
        let area = egui::Modal::default_area(id).anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 96.0));
        let modal = egui::Modal::new(id).area(area).frame(frame).show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(32.0);
                    if import.step != Step::Start && ui.add(egui::Button::new(ico(icon::ARROW_LEFT).color(p().muted)).frame(false)).on_hover_text("Back").clicked() {
                        back = true;
                        import.query.clear();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !action.is_empty() && ui.add_enabled(taken.is_none(), primary_button(&format!("{action}  ⌘↵"))).clicked() {
                            confirm = true;
                        }
                        let field = egui::TextEdit::singleline(&mut import.query).id(egui::Id::new(FIELD)).hint_text(hint)
                            .frame(egui::Frame::NONE).margin(Margin::symmetric(4, 6)).desired_width(f32::INFINITY);
                        let edit = ui.add(field);
                        if ui.memory(|m| m.focused().is_none()) {
                            edit.request_focus();
                        }
                        if edit.changed() {
                            (import.sel, import.error) = (0, None);
                        }
                    });
                });
            });
            let line = ui.cursor();
            ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
            if import.step == Step::Start {
                self.cloning_status(ui);
            }
            let message = import.error.clone().map(|e| (e, p().bad))
                .or_else(|| taken.clone().map(|t| (t, p().warn)))
                .or_else(|| note.clone().map(|n| (n, p().muted)));
            if let Some((message, color)) = &message {
                Frame::new().inner_margin(Margin { left: 16, right: 16, top: 10, bottom: 2 }).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(message).color(*color)).wrap());
                });
            }
            Frame::new().inner_margin(8).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt(("import-rows", std::mem::discriminant(&import.step))).max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let mut heading = "";
                    let mut shortcut = 0;
                    for (i, choice) in choices.iter().enumerate() {
                        let title = match choice {
                            Choice::Go(_) | Choice::Paste(..) => "Sources",
                            Choice::Project(_) => "Projects",
                            Choice::Enter(_) => "Folders",
                        };
                        if title != heading {
                            heading = title;
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.label(RichText::new(title).size(12.0).color(p().faint));
                            });
                            ui.add_space(4.0);
                        }
                        let selected = i == import.sel;
                        let response = match choice {
                            Choice::Go(step) => {
                                let at = [Step::Name, Step::Folder(Then::Add), Step::Address, Step::GitHub].iter().position(|s| s == step).unwrap_or(0);
                                let (glyph, name, about) = SOURCES[at];
                                let response = row_of(ui, 34.0, name, selected, 0.0, |ui| {
                                    ui.add_sized([20.0, 18.0], egui::Label::new(ico(glyph).color(p().muted)));
                                    ui.label(RichText::new(name).color(p().text));
                                    ui.add(egui::Label::new(RichText::new(about).size(12.0).color(p().faint)).truncate());
                                });
                                self.hot.insert(["import-new", "import-folder", "import-url", "import-github"][at], response.rect);
                                response
                            }
                            Choice::Project(id) => {
                                let Some(project) = projects.iter().find(|p| p.id == *id) else { continue };
                                let number = shortcut;
                                shortcut += 1;
                                row_of(ui, 44.0, &project.name, selected, 0.0, |ui| {
                                    self.project_icon(ui, project, 18.0);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if number < SHORTCUT_KEYS.len() {
                                            keycap(ui, &format!("⌘{}", number + 1));
                                        }
                                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                            ui.spacing_mut().item_spacing.y = 1.0;
                                            ui.add_space(5.0);
                                            ui.add(egui::Label::new(RichText::new(&project.name).color(p().text)).truncate());
                                            let here = if current.as_ref() == Some(id) { "Current · " } else if project.archived { "Closed · " } else { "" };
                                            ui.add(egui::Label::new(RichText::new(format!("{here}{}", tilde(&project.path, &home))).size(12.0).color(p().faint)).truncate());
                                        });
                                    });
                                })
                            }
                            Choice::Paste(_, name) => {
                                let label = format!("Clone {name}");
                                let response = row_of(ui, 34.0, &label, selected, 0.0, |ui| {
                                    ui.add_sized([20.0, 18.0], egui::Label::new(ico(icon::LINK).color(p().muted)));
                                    ui.label(RichText::new(&label).color(p().text));
                                    ui.label(RichText::new("From the link you pasted").size(12.0).color(p().faint));
                                });
                                self.hot.insert("import-paste", response.rect);
                                response
                            }
                            Choice::Enter(name) => row_of(ui, 34.0, name, selected, 0.0, |ui| {
                                ui.add_sized([20.0, 18.0], egui::Label::new(ico(icon::FOLDER_SIMPLE).color(p().muted)));
                                ui.add(egui::Label::new(RichText::new(name).color(p().text)).truncate());
                            }),
                        };
                        if selected && (down || up) {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() {
                            picked = Some(i);
                        }
                    }
                    if message.is_none() && choices.is_empty() && enter_step.is_none() {
                        Frame::new().inner_margin(Margin::symmetric(8, 8)).show(ui, |ui| {
                            ui.label(RichText::new(if matches!(import.step, Step::Folder(_)) { "No folders here" } else { "No matches" }).color(p().muted));
                        });
                    }
                    if let Some(Step::Folder(Then::Create(name) | Then::Clone(_, name))) = &enter_step {
                        let label = format!("Continue with {name}");
                        if row_of(ui, 34.0, &label, true, 0.0, |ui| {
                            ui.add_sized([20.0, 18.0], egui::Label::new(ico(icon::ARROW_RIGHT).color(p().muted)));
                            ui.label(RichText::new(&label).color(p().text));
                        }).clicked() {
                            enter = true;
                        }
                    }
                });
            });
            let line = ui.cursor();
            ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
            Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (keys, what) in [("↑↓", "Navigate"), ("↵", "Select"), ("⌫", "Back"), ("esc", "Close")] {
                        keycap(ui, keys);
                        ui.label(RichText::new(what).size(12.0).color(p().faint));
                        ui.add_space(8.0);
                    }
                    if matches!(import.step, Step::Folder(_)) {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            browse = ui.add(egui::Button::new(tag("Choose in Finder")).frame(false)).clicked();
                        });
                    }
                });
            });
        });
        if modal.backdrop_response.clicked() {
            leave = true;
        }
        if escape {
            if import.step == Step::Start { leave = true; } else { back = true; import.query.clear(); }
        }

        if enter && picked.is_none() && count > 0 {
            picked = Some(import.sel);
        }
        if let Some(n) = jump
            && let Some(id) = choices.iter().filter_map(|c| match c { Choice::Project(id) => Some(id.clone()), _ => None }).nth(n)
        {
            self.select_project(id);
            return;
        }
        if browse
            && let Step::Folder(then) = import.step.clone()
            && let Some(folder) = rfd::FileDialog::new().set_title("Choose a folder").pick_folder()
        {
            match self.finish_import(ctx, then, folder) {
                Ok(()) => return,
                Err(e) => import.error = Some(e),
            }
        }
        if leave {
            return;
        }
        if back {
            match &import.step {
                Step::Folder(_) if parent_path(&import.query).is_some() => {
                    let up = parent_path(&import.query).unwrap_or("~/").to_string();
                    import.show(import.step.clone(), up);
                }
                _ => import.show(Step::Start, String::new()),
            }
        } else if confirm && let Step::Folder(then) = import.step.clone() {
            let folder = expand(&import.query, &home);
            match self.finish_import(ctx, then, folder) {
                Ok(()) => return,
                Err(e) => import.error = Some(e),
            }
        } else if let Some(choice) = picked.and_then(|i| choices.get(i).cloned()) {
            match choice {
                Choice::Go(step) => {
                    let query = if matches!(step, Step::Folder(_)) { self.start_folder(&home) } else { String::new() };
                    import.show(step, query);
                }
                Choice::Project(id) => {
                    self.core.set_project_archived(&id, false);
                    self.select_project(id);
                    return;
                }
                Choice::Paste(source, name) => {
                    let query = self.start_folder(&home);
                    import.show(Step::Folder(Then::Clone(source, name)), query);
                }
                Choice::Enter(name) => {
                    let query = format!("{}{name}/", split_path(&import.query).0);
                    import.show(import.step.clone(), query);
                }
            }
        } else if enter && let Some(step) = enter_step {
            let query = self.start_folder(&home);
            import.show(step, query);
        }
        if std::mem::take(&mut import.cursor_to_end) {
            let id = egui::Id::new(FIELD);
            let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(import.query.chars().count()))));
            state.store(ctx, id);
            ctx.request_repaint();
        }
        self.import = Some(import);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_paths_split_expand_and_go_up() {
        assert_eq!(split_path("~/Desk"), ("~/", "Desk"));
        assert_eq!(split_path("~/a/"), ("~/a/", ""));
        assert_eq!(expand("~/a", "/Users/x/"), PathBuf::from("/Users/x/a"));
        assert_eq!(expand("/tmp", "/Users/x"), PathBuf::from("/tmp"));
        assert_eq!(parent_path("~/a/b/"), Some("~/a/"));
        assert_eq!(parent_path("/a/"), Some("/"));
        assert_eq!(parent_path("~/"), None);
        assert_eq!(parent_path("~/a"), None);
    }

    #[test]
    fn folder_listing_filters_by_the_last_segment_and_hides_dot_folders() {
        let dir = crate::core::tests::TestDir::new();
        for name in ["Desk", "docs", ".secret"] {
            std::fs::create_dir_all(dir.0.join(name)).unwrap();
        }
        std::fs::write(dir.0.join("file"), "x").unwrap();
        let names = list_folders(&dir.0).unwrap();
        for (typed, shown) in [("", vec!["Desk", "docs"]), ("do", vec!["docs"]), (".", vec![".secret"])] {
            assert_eq!(matching(&names, typed), shown, "{typed}");
        }
        assert_eq!(list_folders(&dir.0.join("missing")), Ok(vec![]));
        assert!(list_folders(&dir.0.join("file")).is_err());
    }

    #[test]
    fn a_taken_folder_name_is_reported_before_submitting() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(dir.0.join("app")).unwrap();
        assert!(already_there(&dir.0, "app").is_some());
        assert!(already_there(&dir.0, "other").is_none());
    }

    fn app(dir: &crate::core::tests::TestDir) -> App {
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        App::new(Core::new(store, || {}), lock, Default::default())
    }

    #[test]
    fn a_folder_is_one_project_however_its_path_is_written() {
        let dir = crate::core::tests::TestDir::new();
        let folder = dir.0.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = app(&dir);
        app.add_project(&folder);
        let first = app.project.clone().unwrap();
        app.core.set_project_archived(&first, true);
        app.add_project(Path::new(&format!("{}/", folder.display())));
        assert_eq!(app.project.as_deref(), Some(first.as_str()));
        let st = app.core.lock();
        assert_eq!(st.projects.len(), 1);
        assert!(!st.projects[0].archived);
    }

    #[test]
    fn a_clone_finishing_in_the_background_leaves_you_where_you_are() {
        let dir = crate::core::tests::TestDir::new();
        let (here, cloned) = (dir.0.join("here"), dir.0.join("cloned"));
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(&cloned).unwrap();
        let mut app = app(&dir);
        app.add_project(&here);
        let selected = app.project.clone();
        app.show_settings = true;
        app.cloning = Some(Cloning { name: "cloned".into(), dest: cloned, started: Instant::now(), progress: Default::default(), result: Arc::new(Mutex::new(Some(Ok(())))), failed: None });
        app.poll_cloning();
        assert!(app.project == selected && app.show_settings && app.cloning.is_none());
        assert_eq!(app.core.lock().projects.len(), 2);
    }
}

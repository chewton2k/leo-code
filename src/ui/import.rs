use super::*;
use crate::chats::{self, Chat};
use crate::git::{self, Source};
use egui::Modifiers as M;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn clone_progress(line: &str) -> Option<(u8, &str)> {
    let rest = line.strip_prefix("Receiving objects:")?.trim();
    let (percent, rest) = rest.split_once('%')?;
    let percent: u8 = percent.trim().parse().ok()?;
    if percent > 100 { return None; }
    let (_, details) = rest.split_once("), ")?;
    Some((percent, details.trim_end_matches('.')))
}

#[derive(Clone, Debug, PartialEq)]
enum Then {
    Add,
    Project,
    Create(String),
    Clone(Source, String),
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Start,
    Name,
    Address,
    Chats,
    Folder(Then),
    Found(PathBuf, usize),
    Together(Then, String),
}

#[derive(Clone)]
enum Choice {
    Paste(Source, String),
    PastePath(PathBuf),
    Project(String),
    Enter(Folder),
    Chat(usize),
    HoldRepos,
    OnlyFolder,
}

#[derive(Clone, Debug, PartialEq)]
struct Folder {
    name: String,
    repo: bool,
    branch: Option<String>,
}

pub(super) struct Import {
    step: Step,
    ticked: Vec<PathBuf>,
    query: String,
    sel: usize,
    error: Option<String>,
    listing: Option<(PathBuf, Job<Listed>)>,
    path_check: Option<(PathBuf, Job<bool>)>,
    counting: Option<(PathBuf, Job<usize>)>,
    branches: Option<Job<HashMap<String, Option<String>>>>,
    branch_map: HashMap<String, Option<String>>,
    branches_loaded: bool,
    cursor_to_end: bool,
    chats: Chats,
}

/// A chosen chat with the folder to open for it and its messages, or `None` if it cannot be taken in.
type Read = (Chat, Option<(String, Vec<Item>)>);

#[derive(Default)]
struct Chats {
    looking: Option<Job<Listing>>,
    found: Listing,
    ticked: HashSet<String>,
    reading: Option<Job<Vec<Read>>>,
    arrowed: bool,
}

#[derive(Default)]
struct Listing {
    chats: Vec<Chat>,
    unreadable: usize,
    gone: HashSet<String>,
}

/// Leo's own data and the walled captain homes, which no imported thread may work in.
fn private(data: &Path) -> [PathBuf; 4] {
    [data.with_extension("captains"), data.with_extension(crate::state::CHATS), data.with_extension(crate::state::COMBINED), data.to_path_buf()]
}

fn foot(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let size = egui::vec2(ui.available_width(), 28.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), content);
}

/// The project already open on this folder, however either path is written.
fn same_project(real: &Path, known: &[String]) -> Option<String> {
    known.iter().find(|known| std::fs::canonicalize(known).is_ok_and(|known| known == real)).cloned()
}

/// Resolves the folder now rather than at the scan, and opens what it resolves to.
fn read_chats(chosen: Vec<Chat>, data: &Path, known: Vec<String>) -> Vec<Read> {
    let read = |chat: &Chat| {
        let real = std::fs::canonicalize(&chat.cwd).ok().filter(|real| real.is_dir() && !chats::within(real, &private(data)))?;
        let folder = same_project(&real, &known).unwrap_or_else(|| real.to_string_lossy().into_owned());
        Some((folder, chats::history(chat)?))
    };
    chosen
        .into_iter()
        .map(|chat| {
            let taken = read(&chat);
            (chat, taken)
        })
        .collect()
}

fn find_chats(data: PathBuf) -> Listing {
    let found = chats::find(&chats::Homes::from_env(), &private(&data));
    let gone = found.chats.iter().filter(|chat| !Path::new(&chat.cwd).is_dir()).map(|chat| chat.session.clone()).collect();
    Listing { chats: found.chats, unreadable: found.unreadable, gone }
}

fn chat_folders(listing: &Listing, home: &Path) -> Vec<(PathBuf, usize)> {
    let home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let mut folders: Vec<(PathBuf, usize)> = vec![];
    for chat in listing.chats.iter().filter(|chat| !listing.gone.contains(&chat.session)) {
        let Ok(real) = std::fs::canonicalize(&chat.cwd) else { continue };
        if home.starts_with(&real) {
            continue;
        }
        match folders.iter_mut().find(|(folder, _)| *folder == real) {
            Some((_, count)) => *count += 1,
            None => folders.push((real, 1)),
        }
    }
    folders.truncate(3);
    folders
}

impl Listing {
    fn rows(&self, needle: &str, current: Option<&str>) -> Vec<usize> {
        let mut folders: Vec<&str> = vec![];
        for chat in &self.chats {
            if !folders.contains(&chat.cwd.as_str()) {
                folders.push(&chat.cwd);
            }
        }
        folders.sort_by_key(|folder| Some(*folder) != current);
        let matches = |chat: &Chat| [&chat.title, &chat.cwd].into_iter().any(|text| text.to_lowercase().contains(needle));
        folders.iter().flat_map(|folder| (0..self.chats.len()).filter(|&n| self.chats[n].cwd == *folder && matches(&self.chats[n]))).collect()
    }
}

fn counted(count: usize) -> String {
    format!("{count} chat{}", if count == 1 { "" } else { "s" })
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

type Listed = Result<Vec<Folder>, String>;

fn folder_heading(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(title).font(medium(11.5)).color(p().faint));
    });
    ui.add_space(4.0);
}

const FOLDER_ROW_HEIGHT: f32 = 34.0;
const FIELD: &str = "import-query";
const SHORTCUT_KEYS: [Key; 5] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5];

fn way_in_buttons() -> [(&'static str, &'static str, &'static str, &'static str, Step); 5] {
    [
        (icon::FOLDER_SIMPLE, "Folder", "Open a local folder", "import-folder", Step::Folder(Then::Add)),
        (icon::FOLDER_PLUS, "New repo", "Create a new Git repository", "import-new", Step::Name),
        ("", "Project", "Open a folder that holds several repos", "import-project", Step::Folder(Then::Project)),
        (icon::GITHUB_LOGO, "Clone", "Clone a Git repository", "import-clone", Step::Address),
        (icon::TERMINAL_WINDOW, "Terminal chats", "Import terminal chats", "import-chats", Step::Chats),
    ]
}

impl Import {
    pub(super) fn new() -> Self {
        Self {
            step: Step::Start,
            ticked: vec![],
            query: String::new(),
            sel: 0,
            error: None,
            listing: None,
            path_check: None,
            counting: None,
            branches: None,
            branch_map: HashMap::new(),
            branches_loaded: false,
            cursor_to_end: false,
            chats: Chats::default(),
        }
    }

    fn show(&mut self, step: Step, query: String) {
        (self.step, self.query, self.sel, self.error, self.cursor_to_end, self.counting) = (step, query, 0, None, true, None);
    }

    fn check_path(&mut self, ctx: &egui::Context, path: &Path) -> Option<bool> {
        if self.path_check.as_ref().is_none_or(|(at, _)| at != path) {
            let target = path.to_path_buf();
            self.path_check = Some((path.to_path_buf(), spawn_job(ctx, move || target.is_dir())));
        }
        let (_, job) = self.path_check.as_ref()?;
        let done = job.lock().unwrap_or_else(|e| e.into_inner());
        *done
    }

    fn poll_branches(&mut self, ctx: &egui::Context, projects: &[(Project, i64)]) {
        let found = self.branches.as_ref().and_then(|job| job.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Some(found) = found {
            self.branch_map = found;
            self.branches = None;
            self.branches_loaded = true;
        }
        if !self.branches_loaded && self.branches.is_none() && !projects.is_empty() {
            let paths: Vec<String> = projects.iter().map(|(p, _)| p.path.clone()).collect();
            self.branches = Some(spawn_job(ctx, move || {
                paths.into_iter().map(|path| {
                    let branch = git::current_branch(&path);
                    (path, branch)
                }).collect()
            }));
        }
    }

    fn folders(&mut self, ctx: &egui::Context, home: &str) -> Option<Listed> {
        let (dir, partial) = split_path(&self.query);
        let dir = expand(dir, home);
        if self.listing.as_ref().is_none_or(|(at, _)| *at != dir) {
            let (at, top) = (dir.clone(), expand("~/", home) == dir);
            self.listing = Some((dir, spawn_job(ctx, move || list_folders(&at, top))));
        }
        let (_, job) = self.listing.as_ref()?;
        let listed = job.lock().unwrap_or_else(|e| e.into_inner());
        listed.as_ref().map(|listed| listed.as_ref().map(|names| matching(names, partial)).map_err(String::clone))
    }
}

const GUARDED: [&str; 8] = ["Desktop", "Documents", "Downloads", "Library", "Movies", "Music", "Pictures", "Public"];

fn list_folders(dir: &Path, home: bool) -> Listed {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("Could not read this folder: {e}")),
    };
    let mut folders: Vec<Folder> = entries.flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let git = entry.path().join(".git");
            let repo = !(home && GUARDED.contains(&name.as_str())) && git.exists();
            let head = repo.then(|| std::fs::read_to_string(git.join("HEAD")).ok()).flatten();
            Folder { branch: head.and_then(|head| Some(head.trim().strip_prefix("ref: refs/heads/")?.to_string())), name, repo }
        })
        .collect();
    folders.sort_by_key(|folder| folder.name.to_lowercase());
    Ok(folders)
}

fn matching(folders: &[Folder], partial: &str) -> Vec<Folder> {
    let partial = partial.to_lowercase();
    folders.iter()
        .filter(|folder| folder.name.to_lowercase().starts_with(&partial) && (partial.starts_with('.') || !folder.name.starts_with('.')))
        .take(200)
        .cloned()
        .collect()
}

pub(super) fn short_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned())
}

fn shared_name(repos: &[PathBuf], home: &str) -> String {
    let parent = repos.first().and_then(|repo| repo.parent()).filter(|dir| *dir != Path::new(home) && repos.iter().all(|repo| repo.parent() == Some(dir)));
    parent.and_then(Path::file_name).map_or_else(
        || repos.iter().take(2).map(|repo| short_name(repo)).collect::<Vec<_>>().join(" and "),
        |name| name.to_string_lossy().into_owned(),
    )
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

fn pasted_path(input: &str, home: &str) -> Option<PathBuf> {
    let text = input.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| text.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(text)
        .trim();
    if text != "~" && !text.starts_with("~/") && !text.starts_with('/') {
        return None;
    }
    let path = expand(text, home);
    path.is_absolute().then_some(path)
}

fn clone_source(input: &str) -> Result<(Source, String), String> {
    match git::pasted_source(input) {
        Some(result) => result,
        None => git::github_source(input).map_err(|_| "Enter owner/name, an https:// or ssh:// address, or user@host:path".into()),
    }
}

fn recent_projects(projects: &[Project], threads: &[Thread]) -> Vec<(Project, i64)> {
    let mut active: HashMap<&str, i64> = HashMap::new();
    for t in threads {
        if !t.archived && !t.is_side_chat() && t.last_active > 0 {
            let entry = active.entry(t.project.as_str()).or_default();
            if t.last_active > *entry {
                *entry = t.last_active;
            }
        }
    }
    let mut rows: Vec<(usize, Project, i64)> = projects
        .iter()
        .enumerate()
        .map(|(i, pr)| (i, pr.clone(), active.get(pr.id.as_str()).copied().unwrap_or(0)))
        .collect();
    rows.sort_by_key(|(i, pr, at)| (pr.archived, std::cmp::Reverse(*at), *i));
    rows.into_iter().map(|(_, pr, at)| (pr, at)).collect()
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
        self.close_palette();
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
                self.toast_as(Tone::Good, format!("Added {name}"));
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
        let same = std::fs::canonicalize(&tidy).ok().and_then(|real| same_project(&real, &self.project_paths()));
        let id = self.core.open_project(&same.unwrap_or_else(|| tidy.to_string_lossy().into_owned()));
        let main = self.core.lock().projects.iter().find(|p| p.holds_repos && p.id != id && tidy.starts_with(&p.path)).map(|p| p.id.clone());
        if let Some(main) = main {
            let core = self.core.clone();
            std::thread::spawn(move || core.find_repos(&main, false));
        }
        id
    }

    fn project_paths(&self) -> Vec<String> {
        self.core.lock().projects.iter().map(|project| project.path.clone()).collect()
    }

    fn add_project(&mut self, path: &Path) {
        let id = self.register_project(path);
        self.core.set_project_archived(&id, false);
        self.select_project(id);
    }

    pub(super) fn past_folders(&self, ctx: &egui::Context) -> Job<Vec<(PathBuf, usize)>> {
        let data = self.core.store.dir().to_path_buf();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        spawn_job(ctx, move || chat_folders(&find_chats(data), &home))
    }

    pub(super) fn open_past_folder(&mut self, folder: &Path) {
        let held = private(self.core.store.dir());
        match std::fs::canonicalize(folder).ok().filter(|real| real.is_dir() && !chats::within(real, &held)) {
            Some(real) => self.add_project(&real),
            None => self.toast_as(Tone::Warn, format!("Could not open {}", short_name(folder))),
        }
    }

    pub(super) fn open_dropped(&mut self, folders: &[PathBuf], mut beside: Option<(String, bool)>) -> Option<String> {
        let held = private(self.core.store.dir());
        let (mut added, mut last) = (vec![], None);
        for folder in folders {
            let Some(real) = std::fs::canonicalize(folder).ok().filter(|real| real.is_dir() && !chats::within(real, &held)) else {
                self.toast_as(Tone::Warn, format!("Could not open {}", short_name(folder)));
                continue;
            };
            let known = self.project_paths();
            let listed = same_project(&real, &known).is_some_and(|path| self.core.lock().projects.iter().any(|p| p.path == path && !p.archived));
            let id = self.register_project(&real);
            self.core.set_project_archived(&id, false);
            if !listed {
                if let Some((by, after)) = &beside {
                    self.core.move_project(&id, by, *after);
                }
                beside = Some((id.clone(), true));
                added.push(short_name(&real));
            }
            last = Some(id);
        }
        match &added[..] {
            [] => {}
            [name] => self.toast_as(Tone::Good, format!("Added {name}")),
            names => self.toast_as(Tone::Good, format!("Added {} projects", names.len())),
        }
        let id = last?;
        if self.bar.is_some() {
            self.show_project(None);
        }
        self.select_project(id.clone());
        Some(id)
    }

    fn add_main_project(&mut self, path: &Path) {
        let tidy: PathBuf = path.components().collect();
        let same = std::fs::canonicalize(&tidy).ok().and_then(|real| same_project(&real, &self.project_paths()));
        let id = self.core.open_main_project(&same.unwrap_or_else(|| tidy.to_string_lossy().into_owned()));
        let (core, main) = (self.core.clone(), id.clone());
        std::thread::spawn(move || core.find_repos(&main, true));
        self.select_project(id);
    }

    fn is_new_folder(&self, path: &Path) -> bool {
        path.is_absolute() && path.is_dir() && std::fs::canonicalize(path).is_ok_and(|real| same_project(&real, &self.project_paths()).is_none())
    }

    fn count_repos(&self, ctx: &egui::Context, import: &mut Import, folder: PathBuf) {
        let at = folder.to_string_lossy().into_owned();
        import.counting = Some((folder, spawn_job(ctx, move || git::repos_in(&at).len())));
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
                    let closing = "Cloning continues if you close this window.";
                    if let Some((percent, details)) = clone_progress(&line) {
                        ui.horizontal(|ui| {
                            info(ui, closing);
                            ui.label(RichText::new(format!("Downloading · {percent}%")).size(12.0).color(p().muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(details.replace(" | ", " · ")).size(12.0).color(p().muted)).truncate());
                            });
                        });
                        ui.add(egui::ProgressBar::new(f32::from(percent) / 100.0).fill(p().running).desired_width(ui.available_width()).desired_height(6.0));
                    } else {
                        ui.horizontal(|ui| {
                            info(ui, closing);
                            ui.add(egui::Label::new(RichText::new(line).font(mono(12.0)).color(p().muted)).truncate());
                        });
                    }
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

    fn add_together(&mut self, repos: &[PathBuf], name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the project a name".into());
        }
        let projects = self.core.lock().projects.clone();
        let paths: Vec<String> = projects.iter().map(|p| p.path.clone()).collect();
        for repo in repos {
            let real = std::fs::canonicalize(repo).map_err(|_| format!("{} is no longer there", short_name(repo)))?;
            let held = same_project(&real, &paths).and_then(|path| projects.iter().find(|p| p.path == path));
            if held.is_some_and(|p| p.holds_repos) {
                return Err(format!("{} already holds several repos. Choose the repos inside it.", short_name(repo)));
            }
            let st = self.core.lock();
            let main = held.filter(|p| !p.archived || !st.may_leave(p)).and_then(|p| p.parent.clone())
                .or_else(|| projects.iter().find(|p| p.holds_repos && !p.archived && real.starts_with(&p.path)).map(|p| p.id.clone()));
            if let Some(main) = main.and_then(|id| st.project(&id)) {
                return Err(format!("{} is already in {}. Take it out of that project first.", short_name(repo), main.name));
            }
        }
        let mut ids: Vec<String> = vec![];
        for repo in repos {
            let id = self.register_project(repo);
            self.core.leave_project(&id);
            self.core.set_project_archived(&id, false);
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let mut main = ids.first().cloned().ok_or("Choose at least two repos")?;
        for id in ids.iter().skip(1) {
            main = self.core.combine_projects(id, &main)?;
        }
        self.core.rename_project(&main, name);
        self.select_project(main);
        Ok(())
    }

    fn finish_import(&mut self, ctx: &egui::Context, then: Then, folder: PathBuf) -> Result<(), String> {
        if then == Then::Project && folder.is_absolute() && !folder.exists() && folder.parent().is_some_and(Path::is_dir) {
            std::fs::create_dir(&folder).map_err(|e| format!("Could not create this folder: {e}"))?;
        }
        if !folder.is_absolute() || !folder.is_dir() {
            return Err("That folder does not exist".into());
        }
        let (name, dest, source) = match then {
            Then::Add => {
                self.add_project(&folder);
                return Ok(());
            }
            Then::Project if folder.join(".git").exists() => return Err("This folder is a repo itself. Choose the folder your repos are in.".into()),
            Then::Project => {
                self.add_main_project(&folder);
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

    fn held_sessions(&self) -> HashSet<String> {
        self.core.lock().threads.iter().flat_map(|t| [t.session.clone(), t.imported.clone()]).flatten().collect()
    }

    fn add_chats(&mut self, read: Vec<Read>) {
        let (mut added, mut failed) = (0, 0);
        let mut held = self.held_sessions();
        for (chat, read) in read.into_iter().rev() {
            let Some((folder, items)) = read else {
                failed += 1;
                continue;
            };
            if !held.insert(chat.session.clone()) {
                continue;
            }
            let project = self.core.open_project(&folder);
            added += usize::from(self.core.import_chat(&project, &chat, items).is_some());
            if self.project.is_none() {
                self.select_project(project);
            }
        }
        match failed {
            0 => self.toast_as(Tone::Good, format!("Imported {}", counted(added))),
            _ => self.toast_as(Tone::Warn, format!("Imported {}. {} could not be read", counted(added), counted(failed))),
        }
    }

    fn chat_rows(&mut self, ui: &mut Ui, import: &mut Import, choices: &[Choice], projects: &[Project], moved: bool) -> Option<usize> {
        let quiet = |ui: &mut Ui, text: &str| ui.label(RichText::new(text).color(p().muted));
        if import.chats.looking.is_some() {
            Frame::new().inner_margin(8).show(ui, |ui| {
                ui.horizontal(|ui| {
                    blot(ui, 14.0, p().agent);
                    quiet(ui, "Looking for chats…");
                });
            });
            return None;
        }
        let chats = &import.chats.found.chats;
        let unreadable = import.chats.found.unreadable;
        if unreadable > 0 {
            Frame::new().inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
                let which = if chats.is_empty() { "" } else { " The rest are listed." };
                ui.add(egui::Label::new(RichText::new(format!("{} could not be read.{which}", counted(unreadable))).color(p().bad)).wrap());
            });
        }
        if chats.is_empty() {
            Frame::new().inner_margin(Margin::symmetric(8, 24)).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("No terminal chats found").color(p().text));
                    quiet(ui, "Ones you start with claude, codex, agy or copilot show here.");
                });
            });
            return None;
        }
        if choices.is_empty() {
            Frame::new().inner_margin(8).show(ui, |ui| quiet(ui, "No matches"));
        }
        let held = self.held_sessions();
        let gone = &import.chats.found.gone;
        let free = |n: usize| !held.contains(&chats[n].session) && !gone.contains(&chats[n].session);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let show_cursor = import.chats.arrowed || !import.query.is_empty();
        let (mut picked, mut folder, mut first, mut every) = (None, "", true, None);
        for (i, choice) in choices.iter().enumerate() {
            let &Choice::Chat(n) = choice else { continue };
            let chat = &chats[n];
            if folder != chat.cwd {
                folder = &chat.cwd;
                let project = projects.iter().find(|p| p.path.trim_end_matches('/') == folder.trim_end_matches('/'));
                let name = project.map(|p| p.name.clone()).unwrap_or_else(|| Path::new(folder).file_name().map_or(folder.into(), |n| n.to_string_lossy().into_owned()));
                let group: Vec<usize> = choices.iter().filter_map(|c| match c { Choice::Chat(n) if chats[*n].cwd == folder && free(*n) => Some(*n), _ => None }).collect();
                let all = !group.is_empty() && group.iter().all(|&n| import.chats.ticked.contains(&chats[n].session));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new(name).size(12.0).color(p().faint));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        let button = ui.add_enabled(!group.is_empty(), egui::Button::new(tag(if all { "Clear" } else { "Choose all" })).frame(false));
                        if std::mem::take(&mut first) {
                            self.hot.insert("chat-all", button.rect);
                        }
                        if button.clicked() {
                            every = Some((group, all));
                        }
                    });
                });
                ui.add_space(4.0);
            }
            let why = if held.contains(&chat.session) { Some("Already a thread") } else if gone.contains(&chat.session) { Some("Folder is gone") } else { None };
            let ticked = why.is_none() && import.chats.ticked.contains(&chat.session);
            let about = why.map_or_else(|| {
                let more = if chat.partial { "+" } else { "" };
                format!("{} · {}{more} message{}", history::age(now, chat.at), chat.messages, if chat.messages == 1 { "" } else { "s" })
            }, str::to_string);
            let cursor = show_cursor && i == import.sel;
            let response = ui.scope(|ui| {
                if why.is_some() {
                    ui.multiply_opacity(0.5);
                }
                row_of(ui, 44.0, &chat.title, ticked || cursor, 0.0, |ui| {
                    ui.add_sized([20.0, 18.0], provider_logo(chat.provider, 14.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ticked {
                            ui.label(ico(icon::CHECK).color(p().text));
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.add_space(5.0);
                            ui.add(egui::Label::new(RichText::new(&chat.title).color(p().text)).truncate());
                            ui.add(egui::Label::new(RichText::new(about).size(12.0).color(p().faint)).truncate());
                        });
                    });
                })
            }).inner;
            if n == 0 {
                self.hot.insert("chat-first", response.rect);
            }
            if cursor && moved {
                response.scroll_to_me(None);
            }
            if response.clicked() {
                picked = Some(i);
            }
        }
        if let Some((group, all)) = every {
            for n in group {
                if all {
                    import.chats.ticked.remove(&chats[n].session);
                } else {
                    import.chats.ticked.insert(chats[n].session.clone());
                }
            }
        }
        picked
    }

    pub(super) fn import_ui(&mut self, ctx: &egui::Context) {
        let Some(mut import) = self.import.take() else { return };
        let home = std::env::var("HOME").unwrap_or_default();
        let now = crate::core::unix_now();
        let current = self.project.clone();
        let (recent, full_names): (Vec<(Project, i64)>, HashMap<String, String>) = {
            let st = self.core.lock();
            let nested = st.projects.iter().filter(|p| p.parent.is_some());
            (recent_projects(&st.projects, &st.threads), nested.map(|p| (p.id.clone(), st.full_name(p))).collect())
        };
        let projects: Vec<Project> = recent.iter().map(|(pr, _)| pr.clone()).collect();
        let needle = import.query.trim().to_lowercase();
        let picks = matches!(import.step, Step::Folder(Then::Add | Then::Project));
        let mut choices: Vec<Choice> = Vec::new();
        let mut hint = "Search, or paste a path or Git URL";
        let mut note: Option<String> = None;
        let mut enter_step: Option<Step> = None;
        let mut folders_loading = false;
        let mut action = "";
        let mut go_step: Option<Step> = None;
        if let Some((folder, count)) = import.counting.as_ref().and_then(|(folder, job)| Some((folder.clone(), job.lock().unwrap_or_else(|e| e.into_inner()).take()?))) {
            import.counting = None;
            if count < 2 {
                self.add_project(&folder);
                return;
            }
            import.show(Step::Found(folder, count), String::new());
        }
        match &import.step {
            Step::Found(..) => choices.extend([Choice::HoldRepos, Choice::OnlyFolder]),
            Step::Together(..) => {
                hint = "Project name";
                action = "Create project";
            }
            Step::Start => {
                import.poll_branches(ctx, &recent);
                match git::pasted_source(&import.query) {
                    Some(Ok((source, name))) => choices.push(Choice::Paste(source, name)),
                    Some(Err(e)) => note = Some(e),
                    None => {
                        if let Some(path) = pasted_path(&import.query, &home) {
                            match import.check_path(ctx, &path) {
                                Some(true) => choices.push(Choice::PastePath(path)),
                                Some(false) => note = Some("That folder does not exist".into()),
                                None => note = Some("Checking folder…".into()),
                            }
                        }
                    }
                }
                choices.extend(
                    recent
                        .iter()
                        .filter(|(p, _)| {
                            needle.is_empty()
                                || full_names.get(&p.id).unwrap_or(&p.name).to_lowercase().contains(&needle)
                                || tilde(&p.path, &home).to_lowercase().contains(&needle)
                        })
                        .map(|(p, _)| Choice::Project(p.id.clone())),
                );
            }
            Step::Name => {
                hint = "Project name";
                match git::folder_name(&import.query) {
                    Ok(name) => enter_step = Some(Step::Folder(Then::Create(name.to_string()))),
                    Err(e) if !needle.is_empty() => note = Some(e),
                    Err(_) => note = Some("Choose a folder next".into()),
                }
            }
            Step::Address => {
                hint = "owner/name, https://… or git@host:path";
                match clone_source(&import.query) {
                    Ok((source, name)) => enter_step = Some(Step::Folder(Then::Clone(source, name))),
                    Err(e) if !needle.is_empty() => note = Some(e),
                    Err(_) => note = Some("Choose a clone location next".into()),
                }
            }
            Step::Chats => {
                hint = "Search terminal chats";
                if let Some(found) = import.chats.looking.as_ref().and_then(|job| job.lock().unwrap_or_else(|e| e.into_inner()).take()) {
                    (import.chats.found, import.chats.looking) = (found, None);
                }
                if let Some(read) = import.chats.reading.as_ref().and_then(|job| job.lock().unwrap_or_else(|e| e.into_inner()).take()) {
                    self.add_chats(read);
                    return;
                }
                let folder = current.as_ref().and_then(|id| projects.iter().find(|p| p.id == *id)).map(|p| p.path.as_str());
                if import.chats.looking.is_none() {
                    choices.extend(import.chats.found.rows(&needle, folder).into_iter().map(Choice::Chat));
                }
            }
            Step::Folder(then) => {
                hint = "~/";
                action = match then {
                    _ if picks && !import.ticked.is_empty() => "",
                    Then::Add => "Add",
                    Then::Project if already_there(&expand(&import.query, &home), "").is_none() => "Create project",
                    Then::Project => "Add project",
                    Then::Create(_) => "Create here",
                    Then::Clone(..) => "Clone here",
                };
                match import.folders(ctx, &home) {
                    Some(Ok(folders)) => choices.extend(folders.into_iter().map(Choice::Enter)),
                    Some(Err(error)) => note = Some(error),
                    None => folders_loading = true,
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
        import.chats.arrowed |= down || up;
        if count > 0 {
            if down { import.sel = (import.sel + 1) % count; }
            if up { import.sel = (import.sel + count - 1) % count; }
            import.sel = import.sel.min(count - 1);
        }

        let mut picked = None;
        let mut leave = false;
        let mut browse = false;
        let mut toggle: Option<PathBuf> = None;
        let width = (ctx.content_rect().width() - 80.0).clamp(280.0, 560.0);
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
                    if import.step != Step::Start && toggle_button(ui, icon::ARROW_LEFT, "Back", "", false).clicked() {
                        back = true;
                        import.query.clear();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if import.step == Step::Start {
                            leave = toggle_button(ui, icon::X, "Close project picker", "", false).clicked();
                        }
                        if !action.is_empty() && ui.add_enabled(taken.is_none(), primary_button(action)).clicked() {
                            confirm = true;
                        }
                        if let Step::Found(folder, repos) = &import.step {
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let name = folder.file_name().map_or_else(|| tilde(&folder.to_string_lossy(), &home), |name| name.to_string_lossy().into_owned());
                                ui.add(egui::Label::new(RichText::new(format!("{name} holds {repos} repos")).font(medium(14.0)).color(p().text)).truncate());
                            });
                            return;
                        }
                        let field = text_field(egui::TextEdit::singleline(&mut import.query).id(egui::Id::new(FIELD)).hint_text(hint).desired_width(f32::INFINITY));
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
            if import.step != Step::Start {
                let line = ui.cursor();
                ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
            }
            if import.step == Step::Start {
                Frame::new().inner_margin(Margin { left: 14, right: 14, top: 2, bottom: 8 }).show(ui, |ui| {
                    let buttons = way_in_buttons();
                    let gap = 8.0;
                    let avail = ui.available_width();
                    let cols = if avail >= 400.0 { 5 } else { 2 };
                    let tile_w = ((avail - gap * (cols - 1) as f32) / cols as f32).max(40.0);
                    for chunk in buttons.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for &(glyph, label, accessible, hot_key, ref step) in chunk {
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(tile_w, 60.0), Sense::click());
                                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, accessible));
                                let bg = row_fill(ui, &resp, false);
                                if bg != Color32::TRANSPARENT {
                                    ui.painter().rect_filled(rect, 10, bg);
                                }
                                ui.painter().rect_stroke(
                                    rect,
                                    10,
                                    if resp.has_focus() { Stroke::new(2.0, p().text) } else { Stroke::new(1.0, p().line) },
                                    egui::StrokeKind::Inside,
                                );
                                let icon_color = if resp.hovered() { p().text } else { p().muted };
                                let icon_g = ui.painter().layout_no_wrap(glyph.to_string(), icon_font(18.0), icon_color);
                                let label_g = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(12.0), p().text);
                                let icon_h = icon_g.size().y;
                                let total_h = icon_h + 5.0 + label_g.size().y;
                                let top = rect.center().y - total_h * 0.5;
                                if glyph.is_empty() {
                                    let size = egui::Vec2::splat(20.0);
                                    avatar::blocks(ui.painter(), egui::Rect::from_center_size(egui::pos2(rect.center().x, top + icon_h * 0.5), size), 0);
                                } else {
                                    ui.painter().galley(egui::pos2(rect.center().x - icon_g.size().x * 0.5, top), icon_g, icon_color);
                                }
                                ui.painter().galley(egui::pos2(rect.center().x - label_g.size().x * 0.5, top + icon_h + 5.0), label_g, p().text);
                                self.hot.insert(hot_key, rect);
                                let resp = resp.on_hover_text(accessible).on_hover_cursor(egui::CursorIcon::PointingHand);
                                if resp.clicked() {
                                    go_step = Some(step.clone());
                                }
                            }
                        });
                        if cols < 5 {
                            ui.add_space(gap);
                        }
                    }
                });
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
                egui::ScrollArea::vertical().id_salt(("import-rows", std::mem::discriminant(&import.step))).max_height(height).min_scrolled_height(height).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if import.step == Step::Chats {
                        picked = self.chat_rows(ui, &mut import, &choices, &projects, down || up);
                        return;
                    }
                    if folders_loading {
                        let skeleton = Skeleton::new(ui, ui.id().with(("folder-loading", &import.query)));
                        folder_heading(ui, "Folders");
                        for fraction in [0.64, 0.48, 0.56] {
                            skeleton.row(ui, FOLDER_ROW_HEIGHT, 0.0, |ui| {
                                skeleton.block(ui, 20.0, 16.0, 4.0);
                                skeleton.label(ui, ui.available_width() * fraction, egui::TextStyle::Body.resolve(ui.style()));
                            });
                        }
                    }
                    let mut heading = "";
                    for (i, choice) in choices.iter().enumerate() {
                        let title = match choice {
                            Choice::Paste(..) | Choice::PastePath(_) => "",
                            Choice::Project(_) => "Recent",
                            Choice::Enter(_) => "Folders",
                            Choice::HoldRepos | Choice::OnlyFolder => "Open as",
                            Choice::Chat(_) => continue,
                        };
                        if title != heading {
                            heading = title;
                            folder_heading(ui, title);
                        }
                        let selected = i == import.sel;
                        let response = match choice {
                            Choice::Project(id) => {
                                let Some((project, last_active)) = recent.iter().find(|(p, _)| p.id == *id) else { continue };
                                let short = tilde(&project.path, &home);
                                let detail = match import.branch_map.get(&project.path).and_then(|b| b.as_deref()) {
                                    Some(branch) => format!("{short} · {branch}"),
                                    None => short.clone(),
                                };
                                let age = compact_age(now, *last_active);
                                let is_current = current.as_ref() == Some(id);
                                let title = full_names.get(id).unwrap_or(&project.name);
                                row_of(ui, 48.0, title, selected, 0.0, |ui| {
                                    self.project_icon(ui, project, 24.0);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if is_current {
                                            ui.label(RichText::new("current").size(12.0).color(p().faint));
                                        } else if project.archived {
                                            chip(ui, "closed", p().faint, p().tint);
                                        } else if !age.is_empty() {
                                            ui.label(RichText::new(age).size(12.0).color(p().faint));
                                        }
                                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                            ui.spacing_mut().item_spacing.y = 1.0;
                                            ui.add_space(7.0);
                                            ui.add(egui::Label::new(RichText::new(title).color(p().text)).truncate());
                                            ui.add(egui::Label::new(RichText::new(&detail).size(12.0).color(p().faint)).truncate());
                                        });
                                    });
                                }).on_hover_text(detail)
                            }
                            Choice::Paste(_, name) => {
                                let label = format!("Clone {name}");
                                let response = row_of(ui, 36.0, &label, selected, 0.0, |ui| {
                                    ui.add_sized([20.0, 18.0], egui::Label::new(ico(icon::LINK).color(p().muted)));
                                    ui.add(egui::Label::new(RichText::new(&label).color(p().text)).truncate());
                                });
                                self.hot.insert("import-paste", response.rect);
                                response
                            }
                            Choice::PastePath(path) => {
                                let short = tilde(&path.to_string_lossy(), &home);
                                let label = format!("Open {short}");
                                let response = row_of(ui, 36.0, &label, selected, 0.0, |ui| {
                                    ui.add_sized([20.0, 18.0], egui::Label::new(ico(icon::FOLDER_SIMPLE).color(p().muted)));
                                    ui.add(egui::Label::new(RichText::new(&label).color(p().text)).truncate());
                                });
                                self.hot.insert("import-paste", response.rect);
                                response
                            }
                            Choice::Enter(Folder { name, repo, branch }) => row_of(ui, FOLDER_ROW_HEIGHT, name, selected, 0.0, |ui| {
                                let repo = *repo && picks;
                                let path = expand(split_path(&import.query).0, &home).join(name);
                                if repo {
                                    let mut on = import.ticked.contains(&path);
                                    let tick = ui.checkbox(&mut on, "");
                                    tick.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, format!("Choose {name}")));
                                    if tick.on_hover_text("Choose for a project with several repos").clicked() {
                                        toggle = Some(path);
                                    }
                                }
                                let glyph = if repo { icon::GIT_BRANCH } else { icon::FOLDER_SIMPLE };
                                ui.add_sized([20.0, 18.0], egui::Label::new(ico(glyph).color(p().muted)));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if let Some(branch) = branch.as_ref().filter(|_| repo) {
                                        let size = egui::vec2(ui.available_width() * 0.4, 18.0);
                                        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                                            ui.add(egui::Label::new(RichText::new(branch).font(mono(12.0)).color(p().faint)).truncate());
                                        });
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(egui::Label::new(RichText::new(name).color(p().text)).truncate());
                                    });
                                });
                            }),
                            Choice::HoldRepos | Choice::OnlyFolder => {
                                let Step::Found(_, repos) = &import.step else { continue };
                                let holds = matches!(choice, Choice::HoldRepos);
                                let (title, detail) = if holds { (format!("Project with {repos} repos"), "Threads can work in all of them") } else { ("One folder".into(), "Threads see it as a single folder") };
                                let response = row_of(ui, 48.0, &title, selected, 0.0, |ui| {
                                    let (mark, _) = ui.allocate_exact_size(egui::Vec2::splat(24.0), Sense::hover());
                                    if holds {
                                        avatar::blocks(ui.painter(), mark.shrink(1.0), 0);
                                    } else {
                                        ui.painter().text(mark.center(), egui::Align2::CENTER_CENTER, icon::FOLDER_SIMPLE, icon_font(18.0), p().muted);
                                    }
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.add_space(7.0);
                                        ui.add(egui::Label::new(RichText::new(&title).color(p().text)).truncate());
                                        ui.add(egui::Label::new(RichText::new(detail).size(12.0).color(p().faint)).truncate());
                                    });
                                });
                                self.hot.insert(if holds { "import-holds" } else { "import-single" }, response.rect);
                                response
                            }
                            Choice::Chat(_) => continue,
                        };
                        if selected && (down || up) {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() {
                            picked = Some(i);
                        }
                    }
                    if let Step::Together(..) = &import.step {
                        folder_heading(ui, "In this project");
                        for repo in &import.ticked {
                            let (name, dir) = (short_name(repo), repo.parent().map(|dir| tilde(&dir.to_string_lossy(), &home)).unwrap_or_default());
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), FOLDER_ROW_HEIGHT), Layout::left_to_right(Align::Center), |ui| {
                                ui.add_space(8.0);
                                ui.add_sized([20.0, 18.0], egui::Label::new(ico(icon::GIT_BRANCH).color(p().muted)));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.add_space(8.0);
                                    let size = egui::vec2(ui.available_width() * 0.6, 18.0);
                                    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                                        ui.add(egui::Label::new(RichText::new(dir).size(12.0).color(p().faint)).truncate());
                                    });
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(egui::Label::new(RichText::new(name).color(p().text)).truncate());
                                    });
                                });
                            });
                        }
                        return;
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
                            ui.add(egui::Label::new(RichText::new(&label).color(p().text)).truncate());
                        }).clicked() {
                            enter = true;
                        }
                    }
                });
            });
            if import.step == Step::Chats && import.chats.looking.is_none() && !import.chats.found.chats.is_empty() {
                let line = ui.cursor();
                ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
                Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                    foot(ui, |ui| {
                        let ticked = import.chats.ticked.len();
                        let busy = import.chats.reading.is_some();
                        let label = if busy { "Importing…".into() } else if ticked == 0 { "Import".into() } else { format!("Import {ticked}") };
                        let button = ui.add_enabled(ticked > 0 && !busy, primary_button(&label));
                        self.hot.insert("chat-import", button.rect);
                        confirm |= button.clicked();
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let about = if ticked == 0 { "Choose at least one" } else { "They carry on where they stopped" };
                            ui.label(RichText::new(about).size(12.0).color(p().faint));
                        });
                    });
                });
            }
            if matches!(import.step, Step::Folder(_)) {
                let line = ui.cursor();
                ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
                Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                    if picks && !import.ticked.is_empty() {
                        ui.horizontal(|ui| {
                            let count = import.ticked.len();
                            let label = if count == 1 { "Add 1 repo".into() } else { format!("Combine {count}") };
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let button = ui.add(primary_button(&label));
                                self.hot.insert("import-combine", button.rect);
                                confirm |= button.clicked();
                                ui.with_layout(Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                    for repo in &import.ticked {
                                        let name = short_name(repo);
                                        let chip = egui::Button::new((RichText::new(&name).size(12.0).color(p().text), ico(icon::X).size(11.0).color(p().faint)))
                                            .fill(p().tint).corner_radius(7).min_size(egui::vec2(0.0, 24.0));
                                        let chip = ui.add(chip);
                                        chip.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Leave out {name}")));
                                        if chip.on_hover_text(tilde(&repo.to_string_lossy(), &home)).clicked() {
                                            toggle = Some(repo.clone());
                                        }
                                    }
                                });
                            });
                        });
                        return;
                    }
                    foot(ui, |ui| {
                        let button = ui.add(egui::Button::new(tag("Choose in Finder")).frame_when_inactive(false));
                        self.hot.insert("import-finder", button.rect);
                        browse = button.clicked();
                    });
                });
            }
        });
        self.hot.insert("import-window", modal.response.rect);
        if modal.backdrop_response.clicked() {
            leave = true;
        }
        if escape {
            if import.step == Step::Start { leave = true; } else { back = true; import.query.clear(); }
        }

        if enter && picked.is_none() && count > 0 {
            picked = Some(import.sel);
        }
        confirm |= enter && matches!(import.step, Step::Together(..));
        if let Some(Choice::Enter(folder)) = picked.and_then(|i| choices.get(i))
            && picks && folder.repo && (!import.ticked.is_empty() || import.step == Step::Folder(Then::Project))
        {
            toggle = Some(expand(split_path(&import.query).0, &home).join(&folder.name));
            picked = None;
        }
        if let Some(path) = toggle {
            match import.ticked.iter().position(|held| *held == path) {
                Some(at) => { import.ticked.remove(at); }
                None => import.ticked.push(path),
            }
            import.error = None;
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
            if then == Then::Add && self.is_new_folder(&folder) {
                self.count_repos(ctx, &mut import, folder);
            } else {
                match self.finish_import(ctx, then, folder) {
                    Ok(()) => return,
                    Err(e) => import.error = Some(e),
                }
            }
        }
        if leave {
            return;
        }
        if back {
            import.chats = Chats::default();
            match import.step.clone() {
                Step::Together(then, query) => import.show(Step::Folder(then), query),
                Step::Folder(_) if parent_path(&import.query).is_some() => {
                    let up = parent_path(&import.query).unwrap_or("~/").to_string();
                    import.show(import.step.clone(), up);
                }
                _ => import.show(Step::Start, String::new()),
            }
        } else if confirm && import.step == Step::Chats {
            let chosen: Vec<Chat> = import.chats.found.chats.iter().filter(|chat| import.chats.ticked.contains(&chat.session)).cloned().collect();
            if !chosen.is_empty() && import.chats.reading.is_none() {
                let (data, known) = (self.core.store.dir().to_path_buf(), self.project_paths());
                import.chats.reading = Some(spawn_job(ctx, move || read_chats(chosen, &data, known)));
            }
        } else if confirm && matches!(import.step, Step::Together(..)) {
            match self.add_together(&import.ticked, &import.query) {
                Ok(()) => return,
                Err(e) => import.error = Some(e),
            }
        } else if confirm && picks && let Step::Folder(then) = import.step.clone() && let [first, rest @ ..] = &import.ticked[..] {
            if rest.is_empty() {
                self.add_project(&first.clone());
                return;
            }
            let name = shared_name(&import.ticked, &home);
            import.show(Step::Together(then, import.query.clone()), name);
        } else if confirm && let Step::Folder(then) = import.step.clone() {
            let folder = expand(&import.query, &home);
            if then == Then::Add && self.is_new_folder(&folder) {
                self.count_repos(ctx, &mut import, folder);
            } else {
                match self.finish_import(ctx, then, folder) {
                    Ok(()) => return,
                    Err(e) => import.error = Some(e),
                }
            }
        } else if let Some(step) = go_step {
            let query = if matches!(step, Step::Folder(_)) { "~/".into() } else { String::new() };
            import.ticked.clear();
            if step == Step::Chats {
                let data = self.core.store.dir().to_path_buf();
                import.chats = Chats { looking: Some(spawn_job(ctx, move || find_chats(data))), ..Default::default() };
            }
            import.show(step, query);
        } else if let Some(choice) = picked.and_then(|i| choices.get(i).cloned()) {
            match choice {
                Choice::Project(id) => {
                    self.core.set_project_archived(&id, false);
                    self.select_project(id);
                    return;
                }
                Choice::Paste(source, name) => {
                    import.show(Step::Folder(Then::Clone(source, name)), "~/".into());
                }
                Choice::PastePath(path) if self.is_new_folder(&path) => self.count_repos(ctx, &mut import, path),
                Choice::PastePath(path) => {
                    self.add_project(&path);
                    return;
                }
                Choice::HoldRepos | Choice::OnlyFolder => {
                    let Step::Found(folder, _) = &import.step else { return };
                    if matches!(choice, Choice::HoldRepos) {
                        self.add_main_project(folder);
                    } else {
                        self.add_project(folder);
                    }
                    return;
                }
                Choice::Enter(Folder { name, .. }) => {
                    let query = format!("{}{name}/", split_path(&import.query).0);
                    import.show(import.step.clone(), query);
                }
                Choice::Chat(n) => {
                    let held = self.held_sessions();
                    if let Some(chat) = import.chats.found.chats.get(n).filter(|chat| !held.contains(&chat.session) && !import.chats.found.gone.contains(&chat.session))
                        && !import.chats.ticked.remove(&chat.session)
                    {
                        import.chats.ticked.insert(chat.session.clone());
                    }
                }
            }
        } else if enter && let Some(step) = enter_step {
            import.show(step, "~/".into());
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
    fn parses_clone_download_progress() {
        assert_eq!(clone_progress("Receiving objects:  45% (45/100), 3.2 MiB | 1.1 MiB/s"), Some((45, "3.2 MiB | 1.1 MiB/s")));
        assert_eq!(clone_progress("Receiving objects: 101% (1/1), 3 MiB"), None);
        assert_eq!(clone_progress("Resolving deltas: 45% (1/2)"), None);
    }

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
        let names = list_folders(&dir.0, false).unwrap();
        for (typed, shown) in [("", vec!["Desk", "docs"]), ("do", vec!["docs"]), (".", vec![".secret"])] {
            assert_eq!(matching(&names, typed).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), shown, "{typed}");
        }
        assert_eq!(list_folders(&dir.0.join("missing"), false), Ok(vec![]));
        assert!(list_folders(&dir.0.join("file"), false).is_err());
        for name in ["Desktop", "app"] {
            std::fs::create_dir_all(dir.0.join(name).join(".git")).unwrap();
            std::fs::write(dir.0.join(name).join(".git/HEAD"), "ref: refs/heads/fix/one\n").unwrap();
        }
        let repos = |home: bool| list_folders(&dir.0, home).unwrap().into_iter().filter(|f| f.repo).map(|f| (f.name, f.branch.unwrap())).collect::<Vec<_>>();
        assert_eq!(repos(true), [("app".to_string(), "fix/one".to_string())], "Desktop is not looked into from the home folder");
        assert_eq!(repos(false).len(), 2);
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
    fn an_imported_chat_becomes_one_thread_on_its_borrowed_session() {
        let dir = crate::core::tests::TestDir::new();
        let folder = dir.0.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        chats::tests::claude_chat(&dir, chats::tests::CLAUDE, folder.to_str().unwrap(), "cli");
        let mut app = app(&dir);
        let data = dir.0.join("data");
        let read = || read_chats(chats::find(&chats::tests::homes(&dir), &[]).chats, &data, vec![]);
        app.add_chats(read());
        app.add_chats(read());
        assert!(app.held_sessions().contains(chats::tests::CLAUDE));
        let thread = {
            let st = app.core.lock();
            assert_eq!((st.projects.len(), st.threads.len()), (1, 1));
            let t = &st.threads[0];
            assert_eq!(st.projects[0].path, folder.canonicalize().unwrap().to_str().unwrap());
            assert_eq!((t.title.as_str(), t.cwd.as_deref()), ("Move the made-up billing", None));
            assert!(t.on_borrowed_session());
            t.id.clone()
        };
        app.core.store.flush();
        assert_eq!(app.core.store.read_items(&thread).len(), 2);
    }

    #[test]
    fn chats_list_the_current_folder_first_and_filter_by_title_or_folder() {
        let chat = |cwd: &str, title: &str| Chat { provider: Provider::Codex, session: title.into(), path: PathBuf::new(), cwd: cwd.into(), title: title.into(), model: "default".into(), messages: 1, partial: false, at: 0 };
        let listing = Listing { chats: vec![chat("/a", "Alpha"), chat("/b", "Beta"), chat("/a", "Gamma")], ..Default::default() };
        assert_eq!(listing.rows("", None), [0, 2, 1]);
        assert_eq!(listing.rows("", Some("/b")), [1, 0, 2]);
        assert_eq!(listing.rows("gam", None), [2]);
        assert_eq!(listing.rows("/b", None), [1]);
    }

    #[test]
    fn past_folders_are_the_three_latest_that_still_exist_with_their_chat_counts() {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.canonicalize().unwrap();
        for name in ["a", "b", "c", "d"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        let chat = |folder: PathBuf, session: &str| Chat { provider: Provider::Codex, session: session.into(), path: PathBuf::new(), cwd: folder.to_string_lossy().into_owned(), title: String::new(), model: "default".into(), messages: 1, partial: false, at: 0 };
        let chats = vec![
            chat(root.clone(), "home"), chat(root.join("gone"), "gone"), chat(root.join("b"), "1"), chat(root.join("a"), "2"),
            chat(root.join("a/../b"), "3"), chat(root.join("c"), "4"), chat(root.join("d"), "5"),
        ];
        let listing = Listing { chats, gone: HashSet::from(["gone".to_string()]), ..Default::default() };
        assert_eq!(chat_folders(&listing, &root), [(root.join("b"), 2), (root.join("a"), 1), (root.join("c"), 1)]);
    }

    #[test]
    fn a_past_folder_opens_as_a_project_unless_it_is_gone_or_private() {
        let dir = crate::core::tests::TestDir::new();
        let folder = dir.0.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = app(&dir);
        app.open_past_folder(&dir.0.join("gone"));
        app.open_past_folder(&dir.0.join("data"));
        assert!(app.project.is_none() && app.core.lock().projects.is_empty());
        app.open_past_folder(&folder);
        assert!(app.project.is_some());
        assert_eq!(app.core.lock().projects[0].path, folder.canonicalize().unwrap().to_str().unwrap());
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

    #[test]
    fn a_folder_swapped_into_a_captain_home_after_the_scan_is_not_opened() {
        let dir = crate::core::tests::TestDir::new();
        let folder = dir.0.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        chats::tests::claude_chat(&dir, chats::tests::CLAUDE, folder.to_str().unwrap(), "cli");
        let mut app = app(&dir);
        let found = chats::find(&chats::tests::homes(&dir), &[]).chats;
        let home = app.core.store.captain_home("one");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&home, &folder).unwrap();
        app.add_chats(read_chats(found, app.core.store.dir(), vec![]));
        let st = app.core.lock();
        assert_eq!((st.projects.len(), st.threads.len()), (0, 0));
    }

    #[test]
    fn a_chat_that_is_already_a_thread_leaves_its_project_archived() {
        let dir = crate::core::tests::TestDir::new();
        let folder = dir.0.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        chats::tests::claude_chat(&dir, chats::tests::CLAUDE, folder.to_str().unwrap(), "cli");
        let mut app = app(&dir);
        let data = dir.0.join("data");
        let read = || read_chats(chats::find(&chats::tests::homes(&dir), &[]).chats, &data, vec![]);
        app.add_chats(read());
        let project = app.project.clone().unwrap();
        app.core.set_project_archived(&project, true);
        app.add_chats(read());
        assert!(app.core.lock().projects[0].archived);
    }

    #[test]
    fn pasted_path_recognizes_local_and_home_paths() {
        assert_eq!(pasted_path("~/code/demo", "/Users/bob"), Some(PathBuf::from("/Users/bob/code/demo")));
        assert_eq!(pasted_path("\"~/code/demo\"", "/Users/bob"), Some(PathBuf::from("/Users/bob/code/demo")));
        assert_eq!(pasted_path("'/tmp/proj'", "/Users/bob"), Some(PathBuf::from("/tmp/proj")));
        assert_eq!(pasted_path("~", "/Users/bob"), Some(PathBuf::from("/Users/bob")));
        assert_eq!(pasted_path("~", ""), None);
        assert_eq!(pasted_path("demo", "/Users/bob"), None);
        assert_eq!(pasted_path("owner/repo", "/Users/bob"), None);
    }

    #[test]
    fn clone_source_accepts_urls_and_github_shorthand() {
        assert_eq!(clone_source("owner/repo"), Ok((Source::GitHub("owner/repo".into()), "repo".into())));
        assert_eq!(clone_source("https://github.com/owner/repo"), Ok((Source::GitHub("owner/repo".into()), "repo".into())));
        assert_eq!(clone_source("git@github.com:owner/repo.git"), Ok((Source::Url("git@github.com:owner/repo.git".into()), "repo".into())));
        assert_eq!(clone_source("git clone https://example.com/a/b.git"), Ok((Source::Url("https://example.com/a/b.git".into()), "b".into())));
        assert!(clone_source("not valid").is_err());
    }

    #[test]
    fn recent_projects_orders_active_by_last_thread_activity() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let core = Core::new(store, || {});
        let a = core.open_project("/tmp/leo-recent-a");
        let b = core.open_project("/tmp/leo-recent-b");
        let c = core.open_project("/tmp/leo-recent-c");
        let d = core.open_project("/tmp/leo-recent-d");
        core.set_project_archived(&b, true);
        let t1 = core.new_thread(&a, Provider::Claude, "default", None);
        let t2 = core.new_thread(&c, Provider::Claude, "default", None);
        let t3 = core.new_thread(&d, Provider::Claude, "default", None);
        let t4 = core.new_thread(&d, Provider::Claude, "default", None);
        core.edit(&t1, |t| t.last_active = 100);
        core.edit(&t2, |t| t.last_active = 500);
        core.edit(&t3, |t| { t.last_active = 900; t.archived = true; });
        core.edit(&t4, |t| { t.last_active = 800; t.side_of = Some(t1.clone()); });
        let st = core.lock();
        let ordered = recent_projects(&st.projects, &st.threads);
        assert_eq!(ordered.iter().map(|(p, at)| (p.id.as_str(), *at)).collect::<Vec<_>>(), [
            (c.as_str(), 500),
            (a.as_str(), 100),
            (d.as_str(), 0),
            (b.as_str(), 0),
        ]);
    }

    #[test]
    fn import_ui_shows_every_way_in_and_opens_a_pasted_folder() {
        let dir = crate::core::tests::TestDir::new();
        let (single, shop) = (dir.0.join("demo"), dir.0.join("shop"));
        std::fs::create_dir_all(single.join("a/.git")).unwrap();
        std::fs::create_dir_all(shop.join("api/.git")).unwrap();
        std::fs::create_dir_all(shop.join("web/.git")).unwrap();
        let mut app = app(&dir);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(940.0, 640.0));
        let run = |app: &mut App, events| {
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |_ui| {
                app.import_ui(&ctx);
            });
        };
        let click = |app: &mut App, key: &str| {
            let pos = app.hot[key].center();
            let ev = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            run(app, vec![egui::Event::PointerMoved(pos)]);
            run(app, vec![ev(true)]);
            run(app, vec![ev(false)]);
        };
        let paste = |app: &mut App, target: &Path| {
            app.open_project();
            if let Some(import) = &mut app.import {
                import.branches_loaded = true;
                import.query = target.to_string_lossy().into_owned();
                import.path_check = Some((target.to_path_buf(), Arc::new(Mutex::new(Some(true)))));
            }
            run(app, vec![]);
            for key in ["import-folder", "import-new", "import-project", "import-clone", "import-chats", "import-paste"] {
                assert!(screen.contains_rect(app.hot[key]), "missing or clipped {key}");
            }
            click(app, "import-paste");
            for _ in 0..400 {
                run(app, vec![]);
                if app.import.as_ref().is_none_or(|import| import.counting.is_none()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        paste(&mut app, &single);
        assert!(app.import.is_none());
        assert_eq!(app.core.lock().projects.len(), 1);

        app.open_project();
        if let Some(import) = &mut app.import {
            import.show(Step::Folder(Then::Add), format!("{}/", shop.display()));
        }
        for _ in 0..3 {
            run(&mut app, vec![]);
            std::thread::sleep(Duration::from_millis(20));
        }
        let gap = app.hot["import-window"].bottom() - app.hot["import-finder"].bottom();
        assert!(gap < 16.0, "{gap} points of empty space under the footer");
        app.import = None;

        paste(&mut app, &shop);
        assert!(matches!(&app.import.as_ref().unwrap().step, Step::Found(_, 2)));
        click(&mut app, "import-holds");
        assert!(app.import.is_none());
        let main = app.project.clone().unwrap();
        for _ in 0..400 {
            if app.core.lock().repos(&main).count() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let st = app.core.lock();
        assert!(st.holds_repos(&main));
        assert_eq!(st.repos(&main).map(|p| p.name.as_str()).collect::<Vec<_>>(), ["api", "web"]);
    }

    #[test]
    fn ticked_repos_from_different_folders_become_one_named_project() {
        let dir = crate::core::tests::TestDir::new();
        let [api, web, own] = ["one/api", "two/web", "shop/own"].map(|at| dir.0.join(at));
        for repo in [&api, &web, &own] {
            std::fs::create_dir_all(repo.join(".git")).unwrap();
        }
        let mut app = app(&dir);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let run = |app: &mut App, keys: &[Key]| {
            let events = keys.iter().map(|&key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }).collect();
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(940.0, 640.0)));
            let _ = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |_ui| app.import_ui(&ctx));
        };
        app.open_project();
        for folder in ["one", "two"] {
            app.import.as_mut().unwrap().show(Step::Folder(Then::Project), format!("{}/", dir.0.join(folder).display()));
            for _ in 0..200 {
                run(&mut app, &[]);
                if app.import.as_ref().unwrap().listing.as_ref().is_some_and(|(at, job)| at.ends_with(folder) && job.lock().unwrap().is_some()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            run(&mut app, &[Key::Enter]);
        }
        let import = app.import.as_ref().unwrap();
        assert_eq!(import.ticked, [api.clone(), web.clone()]);
        assert_eq!(shared_name(&import.ticked, ""), "api and web");
        assert_eq!(shared_name(&[dir.0.join("one/a"), dir.0.join("one/b")], ""), "one");
        app.import.as_mut().unwrap().show(Step::Together(Then::Project, "~/".into()), "School".into());
        run(&mut app, &[Key::Enter]);
        assert!(app.import.is_none());
        let main = app.project.clone().unwrap();
        {
            let st = app.core.lock();
            assert_eq!(st.project(&main).unwrap().name, "School");
            assert_eq!(st.repos(&main).map(|p| p.name.as_str()).collect::<Vec<_>>(), ["api", "web"]);
        }
        let taken = app.add_together(&[own.clone(), api], "Other").unwrap_err();
        assert!(taken.contains("already in School"), "{taken}");
        assert_eq!(app.core.lock().projects.len(), 3, "nothing is added when one repo is taken");
        assert!(app.add_together(&[own], "  ").is_err());
    }
}

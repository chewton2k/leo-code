use super::*;
use crate::git::{CheckState, Pr};
use super::overview::Part;
use super::usage::{Metric, graph, stat, stat_width};
use crate::machine::{Load, share};

pub(super) const CARD_WIDTH: f32 = 280.0;
pub(super) const CARD_NEEDS: f32 = 760.0;
const GIT_EVERY: Duration = Duration::from_secs(30);
const CHECKS_EVERY: Duration = Duration::from_secs(10);
const AWAY_EVERY: Duration = Duration::from_secs(60);
const LOAD_EVERY: Duration = crate::machine::EVERY;
const TEXT: f32 = 13.0;
const SMALL: f32 = 12.0;
pub(super) const ROW: f32 = 28.0;
// Six and a half rows, so the cut one shows there is more.
const AGENT_LIST: f32 = 188.0;
const EDITORS: [&str; 12] = [
    "Visual Studio Code", "Visual Studio Code - Insiders", "Cursor", "Windsurf", "Zed", "Xcode", "Sublime Text", "Nova", "IntelliJ IDEA", "PyCharm", "WebStorm", "RustRover",
];
const FINDER: &str = "Finder";
const FINDER_APP: &str = "/System/Library/CoreServices/Finder.app";

type GitRead = (Result<Option<Pr>, String>, Option<(usize, usize)>, crate::git::Place, usize);

#[derive(Default)]
pub(super) struct Side {
    pub(super) dir: Option<String>,
    git_job: Option<Job<GitRead>>,
    repo_job: Option<Job<Option<String>>>,
    repo_url: Option<String>,
    repo_loaded: bool,
    git: GitInfo,
    git_at: Option<Instant>,
    away: bool,
    load: Option<Load>,
    chart: super::usage::Chart,
    pub(super) order: Option<Vec<super::sections::Section>>,
    merge_job: Option<(u64, Job<Result<bool, String>>)>,
    confirm_merge: Option<(u64, String)>,
    /// The pull request whose "Merge when ready" waits for a yes.
    confirm_ready: Option<u64>,
    /// The thread asked to resolve this branch's conflict.
    resolving: Option<String>,
    checks_open: Option<bool>,
    /// The agent was working at the last look; when it stops, the branch may have changed.
    busy: bool,
    comments_open: bool,
    new_script: Option<String>,
    editors: Option<Vec<(&'static str, String)>>,
    pub(super) branches: super::overview::Branches,
    pub(super) fits: bool,
    pub(super) card: bool,
}

#[derive(Clone, Default)]
struct GitInfo {
    pr: Option<Pr>,
    totals: Option<(usize, usize)>,
    place: crate::git::Place,
    files: usize,
    loaded: bool,
}

pub(super) fn take<T>(job: &Job<T>) -> Option<T> {
    job.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn installed_editors() -> Vec<(&'static str, String)> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut found: Vec<(&'static str, String)> = EDITORS
        .into_iter()
        .filter_map(|name| {
            let paths = [format!("/Applications/{name}.app"), format!("{home}/Applications/{name}.app")];
            paths.into_iter().find(|path| std::path::Path::new(path).exists()).map(|path| (name, path))
        })
        .collect();
    if let Some(usual) = mac_default_editor()
        && let Some(at) = found.iter().position(|(name, _)| *name == usual)
    {
        found[..=at].rotate_right(1);
    }
    found
}

fn mac_default_editor() -> Option<String> {
    if cfg!(test) {
        return None;
    }
    let probe = std::env::temp_dir().join("leo-default-editor.py");
    if !probe.exists() {
        std::fs::write(&probe, "").ok()?;
    }
    Some(crate::mac::default_app(&probe)?.file_stem()?.to_string_lossy().into_owned())
}

pub(super) fn open_in(app: Option<&'static str>, dir: String) {
    std::thread::spawn(move || {
        let mut command = std::process::Command::new("open");
        if let Some(app) = app {
            command.args(["-a", app]);
        }
        let _ = command.arg(dir).status();
    });
}

pub(super) fn editor_name(app: &str) -> &str {
    if app == "Visual Studio Code" { "VS Code" } else { app }
}

fn gigabytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

pub(super) fn line(ui: &mut Ui, label: &str, glyph: &str, color: Color32, content: impl FnOnce(&mut Ui)) -> egui::Response {
    row_of(ui, ROW, label, false, 0.0, |ui| {
        ui.label(ico(glyph).color(color));
        content(ui);
    })
}

fn with_trailing(ui: &mut Ui, trailing: impl FnOnce(&mut Ui), content: impl FnOnce(&mut Ui)) {
    let size = egui::vec2(ui.available_width(), ROW);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        trailing(ui);
        content(ui);
    });
}

fn padded(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    Frame::new().inner_margin(Margin::symmetric(8, 2)).show(ui, content);
}

fn meter(ui: &mut Ui, name: &str, value: &str) -> (egui::Rect, egui::Response) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{name} {value}")));
    let y = rect.top() + 9.0;
    ui.painter().text(egui::pos2(rect.left(), y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(SMALL), p().muted);
    ui.painter().text(egui::pos2(rect.right(), y), egui::Align2::RIGHT_CENTER, value, egui::FontId::proportional(SMALL), p().faint);
    let bar = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 8.0), egui::pos2(rect.right(), rect.bottom() - 4.0));
    (bar, response)
}

pub(super) fn small(text: &str) -> RichText {
    RichText::new(text).size(SMALL).color(p().muted)
}

fn context_meter(ui: &mut Ui, thread: &Thread) {
    let window = thread.effective_context_window();
    if window > 0 {
        let text = format!("{} of {}", compact(thread.context_tokens), compact(window));
        let (bar, _) = meter(ui, "Context", &text);
        usage_bar(ui, bar, 100.0 * thread.context_tokens as f64 / window as f64);
    }
}

fn caret(ui: &mut Ui, open: bool) {
    ui.label(ico(if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }).color(p().faint));
}

pub(super) fn name(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(p().text)).truncate());
}

pub(super) fn counts(ui: &mut Ui, added: usize, removed: usize) {
    ui.label(RichText::new(format!("−{removed}")).font(mono(SMALL)).color(p().removed()));
    ui.label(RichText::new(format!("+{added}")).font(mono(SMALL)).color(p().added()));
}

pub(super) fn checks_warning(pr: &Pr) -> Option<RichText> {
    let color = if pr.count(CheckState::Failed) > 0 { p().bad } else { p().orange };
    pr.unfinished().map(|unfinished| RichText::new(format!("{unfinished}.")).color(color))
}

impl App {
    pub(super) fn pr_state(&self) -> Option<&str> {
        self.side.git.pr.as_ref().map(|pr| pr.state.as_str())
    }

    pub(super) fn branch_pr(&self) -> Option<Pr> {
        self.side.git.pr.clone()
    }

    pub(super) fn branch_place(&self) -> Option<crate::git::Place> {
        self.side.git.loaded.then(|| self.side.git.place.clone())
    }

    pub(super) fn side_pushed(&mut self) {
        (self.side.git.place.unpushed, self.side.git_job) = (0, None);
    }

    pub(super) fn side_committed(&mut self, rest: bool) {
        let place = &mut self.side.git.place;
        (place.dirty, place.unpushed, place.own) = (rest, place.unpushed + 1, place.own + 1);
        self.side.git_job = None;
    }

    pub(super) fn side_totals(&self) -> Option<(usize, usize)> {
        self.side.git.totals
    }

    pub(super) fn pulls_loading(&self) -> bool {
        self.side.dir.is_some() && !self.side.git.loaded
    }

    pub(super) fn home_repo(&self) -> Option<String> {
        self.side.repo_url.clone().map(crate::github::known)
    }

    pub(super) fn refresh_side(&mut self) {
        self.side.git_at = None;
        self.refresh_repos();
    }

    pub(super) fn pull_thread(&self) -> Option<Thread> {
        let st = self.core.lock();
        let t = st.thread(self.thread.as_ref()?).filter(|t| crate::core::pulls::may_watch(t))?;
        (Some(thread_dir(&st, t)) == self.side.dir).then(|| t.list_entry())
    }

    pub(super) fn poll_repo_url(&mut self, ctx: &egui::Context) {
        let dir = self.git_dir();
        if self.side.dir != dir {
            if let Some(dir) = &dir {
                crate::machine::watch(dir);
            }
            self.side = Side {
                dir: dir.clone(),
                editors: self.side.editors.take(),
                chart: self.side.chart,
                load: self.side.load.take(),
                fits: self.side.fits,
                merge_job: self.side.merge_job.take(),
                branches: self.side.branches.moved_on(),
                ..Side::default()
            };
        }
        if let Some(url) = self.side.repo_job.as_ref().and_then(take) {
            self.side.repo_url = url;
            self.side.repo_loaded = true;
            self.side.repo_job = None;
        }
        if !self.side.repo_loaded && self.side.repo_job.is_none()
            && let Some(cwd) = self.side.dir.clone()
        {
            self.side.repo_job = Some(spawn_job(ctx, move || crate::git::repo_url(&cwd)));
        }
    }

    pub(super) fn poll_side(&mut self, ctx: &egui::Context) {
        self.poll_repo_url(ctx);
        if let Some((pr, totals, place, files)) = self.side.git_job.as_ref().and_then(take) {
            let place = crate::git::Place { github: pr.is_ok() || self.side.git.place.github, ..place };
            // A read that failed keeps what was last known.
            let pr = pr.unwrap_or_else(|_| self.side.git.pr.take());
            self.side.git = GitInfo { pr, totals, place, files, loaded: true };
            self.side.git_job = None;
        }
        self.side.load = crate::machine::latest().or(self.side.load);
        if let Some((number, result)) = self.side.merge_job.as_ref().and_then(|(n, job)| take(job).map(|r| (*n, r))) {
            self.side.merge_job = None;
            self.side.git_at = None;
            match result {
                Ok(true) => {}
                Ok(false) => self.toast_as(Tone::Good, format!("Merged #{number}")),
                Err(e) => self.toast_as(Tone::Bad, format!("Could not merge #{number}: {e}")),
            }
        }
        let Some(dir) = self.side.dir.clone() else { return };
        ctx.request_repaint_after(LOAD_EVERY);
        let busy = self.thread.as_ref().is_some_and(|id| {
            let st = self.core.lock();
            st.working(id) || st.thread(id).is_some_and(Thread::uncommitted)
        });
        if std::mem::replace(&mut self.side.busy, busy) && !busy {
            self.side.git_at = None;
        }
        let running = self.side.git.pr.as_ref().is_some_and(|pr| pr.state == "OPEN" && pr.count(CheckState::Pending) > 0);
        let away = ctx.input(|i| i.viewport().focused == Some(false));
        if std::mem::replace(&mut self.side.away, away) && !away {
            self.side.git_at = None;
        }
        let every = if away { AWAY_EVERY } else if running { CHECKS_EVERY } else { GIT_EVERY };
        if self.side.git_job.is_none() && self.side.git_at.is_none_or(|at| at.elapsed() >= every) {
            self.side.git_at = Some(Instant::now());
            let (core, cwd) = (self.core.clone(), dir.clone());
            let outside = self.no_project();
            self.side.git_job = Some(spawn_job(ctx, move || {
                if outside {
                    return (Ok(None), None, Default::default(), crate::core::moves::count_files(Path::new(&cwd)));
                }
                let pr = crate::git::pr_status(&cwd, None);
                core.settle_fixes(&cwd, pr.as_ref().ok().and_then(Option::as_ref));
                (pr, crate::git::branch_totals(&cwd).ok(), crate::git::place(&cwd), 0)
            }));
        }
    }

    pub(super) fn overview_card(&mut self, ui: &mut Ui) {
        let panel = egui::Panel::right("overview-card").frame(Frame::NONE).show_separator_line(false).resizable(false).exact_size(CARD_WIDTH);
        panel.show_collapsible(ui, &mut { self.side.card }, |ui| {
            Frame::new().outer_margin(Margin { left: 0, right: 12, top: 8, bottom: 8 }).show(ui, |ui| self.overview_content(ui, false));
        });
    }

    pub(super) fn editors(&mut self) -> Vec<&'static str> {
        self.side.editors.get_or_insert_with(installed_editors).iter().map(|(name, _)| *name).collect()
    }

    fn app_mark(&self, ui: &mut Ui, app: Option<&str>) {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), Sense::hover());
        let path = match app {
            Some(app) => self.side.editors.iter().flatten().find(|(name, _)| *name == app).map(|(_, path)| path.as_str()),
            None => Some(FINDER_APP),
        };
        match path.and_then(|path| super::avatar::app_face(ui.ctx(), path)) {
            Some(texture) => egui::Image::from_texture(&texture).paint_at(ui, rect),
            None => {
                let glyph = if app.is_some() { icon::CODE } else { icon::FOLDER };
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, icon_font(14.0), p().muted);
            }
        }
    }

    pub(super) fn branch_moved(&mut self) {
        self.editor.branch_at = None;
        (self.side.git, self.side.git_at) = (GitInfo::default(), None);
    }

    pub(super) fn overview_content(&mut self, ui: &mut Ui, flat: bool) {
        let ctx = ui.ctx().clone();
        self.poll_side(&ctx);
        egui::ScrollArea::vertical().id_salt("overview-panel").auto_shrink([false, true]).show(ui, |ui| {
            for (style, font) in &mut ui.style_mut().text_styles {
                font.size = if *style == egui::TextStyle::Small { SMALL } else { TEXT };
            }
            Frame::new().inner_margin(Margin::symmetric(4, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                self.panel_sections(ui, flat);
            });
        });
    }

    pub(super) fn folder_rows(&mut self, ui: &mut Ui) {
        if self.shows(Part::Folder) {
            self.folder_and_editor_rows(ui);
        }
        if self.shows(Part::Terminal) {
            self.terminal_rows(ui);
        }
        if self.shows(Part::Folder) && self.no_project() {
            self.files_row(ui);
        }
        if self.shows(Part::Servers) {
            self.server_rows(ui);
        }
        if self.shows(Part::Schedules) {
            self.schedule_rows(ui);
        }
    }

    fn files_row(&mut self, ui: &mut Ui) {
        let count = self.side.git.files;
        let row = line(ui, "Files", icon::FILE_CODE, p().muted, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if count > 0 {
                    ui.label(RichText::new(count.to_string()).color(p().faint));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| name(ui, "Files"));
            });
        });
        if row.clicked() {
            self.editor.tab = changes::RightTab::Code;
            self.set_panel(true);
        }
    }

    fn folder_and_editor_rows(&mut self, ui: &mut Ui) {
        let Some(dir) = self.work_dir() else { return };
        let home = std::env::var("HOME").unwrap_or_default();
        let thread = self.focused.as_ref().map(|(_, t)| t);
        let own_folder = thread.is_some_and(|t| t.project.is_empty());
        let worktree = thread.is_some_and(|t| t.cwd.is_some()) && !own_folder;
        let outside = self.no_project();
        let shown = if outside {
            NO_PROJECT.into()
        } else if own_folder {
            "Captain's folder".into()
        } else if worktree {
            std::path::Path::new(&dir).file_name().map_or(dir.clone(), |n| n.to_string_lossy().into_owned())
        } else {
            let st = self.core.lock();
            self.project.as_deref().and_then(|id| st.project(id)).map_or_else(|| tilde(&dir, &home), |project| project.name.clone())
        };
        let glyph = if outside { icon::FOLDER_DASHED } else if worktree { icon::GIT_FORK } else { icon::FOLDER };
        let copy = line(ui, "Copy folder path", glyph, p().muted, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(ico(icon::COPY).color(p().faint));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| name(ui, &shown));
            });
        });
        if copy.on_hover_text(format!("{dir} (click to copy)")).clicked() {
            ui.ctx().copy_text(dir.clone());
            self.toast_as(Tone::Good, "Copied path");
        }
        if !outside {
            self.open_in_row(ui, dir);
        }
    }

    fn open_in_row(&mut self, ui: &mut Ui, dir: String) {
        let editors = self.editors();
        let saved = self.core.lock().settings.editor.clone();
        let chosen = if saved == FINDER { None } else { editors.iter().copied().find(|e| *e == saved).or_else(|| editors.first().copied()) };
        let label = format!("Open in {}", chosen.map_or(FINDER, editor_name));
        let mut picked = None;
        let row = |ui: &mut Ui, app: &App| {
            let response = row_of(ui, ROW, &label, false, 0.0, |ui| {
                app.app_mark(ui, chosen);
                name(ui, &label);
            });
            response.clicked()
        };
        let size = egui::vec2(ui.available_width(), ROW);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            if !editors.is_empty() {
                let caret = toggle_button(ui, icon::CARET_DOWN, "Choose an app", "", false);
                egui::Popup::menu(&caret).show(|ui| {
                    menu_list(ui);
                    for app in editors.iter().copied().map(Some).chain([None]) {
                        let title = app.map_or(FINDER, editor_name);
                        let entry = menu_row(ui, title, app == chosen, |ui| {
                            self.app_mark(ui, app);
                            name(ui, title);
                        });
                        if entry.clicked() {
                            picked = Some(app);
                            ui.close();
                        }
                    }
                });
                self.hot.insert("open-in-pick", caret.rect);
            }
            if row(ui, self) {
                open_in(chosen, dir.clone());
            }
        });
        if let Some(app) = picked {
            self.core.update(|st| st.settings.editor = app.unwrap_or(FINDER).to_string());
            open_in(app, dir);
        }
    }

    fn terminal_rows(&mut self, ui: &mut Ui) {
        if line(ui, "Terminal", icon::TERMINAL_WINDOW, p().muted, |ui| name(ui, "Terminal")).clicked() {
            self.open_terminal_drawer();
        }
        self.script_rows(ui);
    }

    fn script_rows(&mut self, ui: &mut Ui) {
        let Some(project) = self.project.clone() else { return };
        let Some(scripts) = self.core.lock().project(&project).map(|p| p.scripts.clone()) else { return };
        let running = self.thread.as_deref().and_then(|id| self.core.script_run(id)).filter(|run| run.running());
        if let Some((run, id)) = running.zip(self.thread.clone()) {
            let label = format!("Stop {}", run.script);
            if line(ui, &label, icon::STOP, p().running, |ui| name(ui, &label)).clicked() {
                self.core.stop_script(&id);
            }
        }
        let mut remove = None;
        for (i, script) in scripts.iter().enumerate() {
            let run = line(ui, script, icon::PLAY, p().muted, |ui| {
                ui.add(egui::Label::new(RichText::new(script).font(mono(TEXT)).color(p().text)).truncate());
            });
            if run.clicked() {
                let dir = self.work_dir().unwrap_or_else(|| ".".into()).replace('\'', "'\\''");
                self.terminal_cmd = Some(format!("cd '{dir}' && {script}"));
                self.open_terminal_drawer();
            }
            run.context_menu(|ui| {
                menu_list(ui);
                if menu_item(ui, icon::TRASH, "Remove script", "", p().bad).clicked() {
                    remove = Some(i);
                    ui.close();
                }
            });
        }
        if let Some(i) = remove {
            let mut scripts = scripts.clone();
            scripts.remove(i);
            self.core.set_project_scripts(&project, scripts);
        }
        match self.side.new_script.take() {
            None => {
                if line(ui, "Add script", icon::PLUS, p().muted, |ui| name(ui, "Add script")).clicked() {
                    self.side.new_script = Some(String::new());
                }
            }
            Some(mut text) => {
                let field = ui.add(text_field(egui::TextEdit::singleline(&mut text)).hint_text("Command, then Enter").font(mono(TEXT)).desired_width(f32::INFINITY));
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if entered && !text.trim().is_empty() {
                    let mut scripts = scripts;
                    scripts.push(text.trim().to_string());
                    self.core.set_project_scripts(&project, scripts);
                } else if !field.lost_focus() {
                    field.request_focus();
                    self.side.new_script = Some(text);
                }
            }
        }
    }

    pub(super) fn git_rows(&mut self, ui: &mut Ui) {
        if self.picks_repo() {
            if self.shows(Part::Changes) || self.shows(Part::Branch) {
                self.repo_rows(ui);
            }
            if self.shows(Part::Changes) {
                self.ship_row(ui);
            }
            if self.shows(Part::Branch) {
                self.thread_pr_rows(ui);
            }
            return;
        }
        if self.shows(Part::Branch) {
            self.branch_and_pr_rows(ui);
        }
        if self.shows(Part::Changes) {
            self.change_rows(ui);
        }
    }

    fn branch_and_pr_rows(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let branch = self.poll_branch(&ctx).map(str::to_string);
        if let Some(branch) = branch {
            self.branch_row(ui, &branch);
        } else {
            line(ui, "No git branch", icon::GIT_BRANCH, p().faint, |ui| name(ui, "No git branch"));
        }
        if let Some(pr) = self.side.git.pr.clone() {
            self.pr_rows(ui, &pr, false);
        }
        self.thread_pr_rows(ui);
    }

    fn change_rows(&mut self, ui: &mut Ui) {
        let mut open_tab = None;
        let GitInfo { totals, loaded, .. } = self.side.git;
        let plain = loaded && totals.is_none() && self.side.git.place.branch.is_empty();
        let changed = !plain && line(ui, "Changes", icon::GIT_DIFF, p().muted, |ui| {
            name(ui, "Changes");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match totals {
                Some((added, removed)) if added + removed > 0 => counts(ui, added, removed),
                None if !loaded => {
                    ui.label(small("…"));
                }
                _ => {}
            });
        }).clicked();
        if changed {
            open_tab = Some(changes::RightTab::Changes);
        }
        if line(ui, "Browse code", icon::FILE_CODE, p().muted, |ui| name(ui, "Browse code")).clicked() {
            open_tab = Some(changes::RightTab::Code);
        }
        self.ship_row(ui);
        if let Some(tab) = open_tab {
            self.editor.tab = tab;
            self.show_changes = true;
        }
    }

    /// `panel`: the Pull requests panel, which also holds the switches.
    pub(super) fn pr_rows(&mut self, ui: &mut Ui, pr: &Pr, panel: bool) {
        let thread = self.pull_thread();
        let watch = thread.as_ref().map(|t| t.harness.pull.of(pr.number)).unwrap_or_default();
        let run = thread.as_ref().map(|t| self.core.pull_run(&t.id)).unwrap_or_default();
        let busy = thread.as_ref().is_some_and(|t| self.core.lock().working(&t.id));
        let committing = thread.as_ref().is_some_and(Thread::uncommitted);
        let fixing = run.preparing || committing || busy && watch.fixing.is_some();
        let open = pr.state == "OPEN";
        let broken = open && (pr.count(CheckState::Failed) > 0 || pr.changes_requested && !pr.open_comments(false).is_empty());
        let pending = open && pr.count(CheckState::Pending) > 0;
        let (glyph, color, state) = match (pr.state.as_str(), pr.draft) {
            ("MERGED", _) => (icon::GITHUB_LOGO, p().merged, "Merged"),
            ("CLOSED", _) => (icon::GITHUB_LOGO, p().bad, "Closed"),
            (_, true) => (icon::GITHUB_LOGO, p().faint, "Draft"),
            _ => (icon::GITHUB_LOGO, p().link, "Open"),
        };
        let title = if panel { "Open on GitHub".into() } else { format!("#{} {}", pr.number, pr.title) };
        let merging = self.side.merge_job.is_some() || run.merging;
        let mut fix = None;
        let mut ask_merge = false;
        let mut open_in_leo = false;
        with_trailing(
            ui,
            |ui| {
                let tag = |ui: &mut Ui, text: &str, color| ui.label(RichText::new(text).size(SMALL).color(color));
                let mut merge = |ui: &mut Ui| {
                    if pr.mergeable() {
                        ask_merge = ui.add(egui::Button::new(RichText::new("Merge").color(p().text)).fill(p().tint)).clicked();
                    }
                };
                ui.add_space(8.0);
                if fixing {
                    tag(ui, if committing && !busy { "Committing…" } else { "Fixing…" }, p().running);
                } else if merging {
                    tag(ui, "Merging…", color);
                } else if open && pr.conflicting {
                    tag(ui, "Conflicts", p().bad);
                } else if broken && thread.is_some() {
                    let button = egui::Button::new(RichText::new("Fix").color(p().text)).fill(p().tint);
                    let tip = if pr.fork {
                        "Send the failing logs and open comments to this thread. This PR is from a fork, so you review, commit and push the fix"
                    } else {
                        "Send the failing logs and open comments to this thread. Leo commits the fix and you push it"
                    };
                    let button = ui.add_enabled(!busy, button).on_hover_text(tip).on_disabled_hover_text("Waiting for the agent to finish");
                    self.hot.insert("pr-fix", button.rect);
                    if button.clicked() {
                        fix = Some(true);
                    }
                    merge(ui);
                } else if pending && watch.merge {
                    merge(ui);
                    tag(ui, "Waiting", p().warn);
                } else if pending && !watch.tried_head.is_empty() {
                    merge(ui);
                    tag(ui, "Checking…", p().warn);
                } else if pr.mergeable() {
                    merge(ui);
                } else {
                    tag(ui, state, color);
                }
            },
            |ui| {
                let open = line(ui, &title, glyph, color, |ui| {
                    ui.add(egui::Label::new(RichText::new(&title).color(color)).truncate());
                });
                let tip = if panel { format!("{title} (open on GitHub)") } else { format!("{title} (open in Leo)") };
                if open.on_hover_text(tip).clicked() {
                    if panel {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&pr.url));
                    } else {
                        open_in_leo = true;
                    }
                }
            },
        );
        if ask_merge {
            self.side.confirm_merge = Some((pr.number, pr.head.clone()));
        }
        if open_in_leo {
            self.open_pull(pr.url.clone());
        }
        if self.side.confirm_merge.as_ref().is_some_and(|(n, head)| *n == pr.number && *head == pr.head) {
            let method = self.core.lock().settings.merge_method;
            ui.add(egui::Label::new(RichText::new(format!("{} #{} into {}?", method.action(), pr.number, pr.base)).size(SMALL).color(p().warn)).wrap());
            if let Some(warning) = checks_warning(pr) {
                ui.add(egui::Label::new(warning.size(SMALL)).wrap());
            }
            ui.horizontal(|ui| {
                if ui.button("Confirm merge").clicked() {
                    self.side.confirm_merge = None;
                    if let Some(dir) = self.side.dir.clone() {
                        let (number, url, head) = (pr.number, pr.url.clone(), pr.head.clone());
                        let (core, target) = (self.core.clone(), thread.as_ref().map(|t| t.id.clone()));
                        self.side.merge_job = Some((number, spawn_job(ui.ctx(), move || {
                            crate::git::merge_pr(&dir, &url, &head, method)?;
                            Ok(target.is_some_and(|id| core.settle_pull(&id, number)))
                        })));
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.side.confirm_merge = None;
                }
            });
        }
        if !open {
            return;
        }
        self.check_rows(ui, pr, panel);
        let unanswered = pr.open_comments(false);
        if !pr.comments.is_empty() {
            let summary = match unanswered.len() {
                0 => format!("{} comment{} answered", pr.comments.len(), if pr.comments.len() == 1 { "" } else { "s" }),
                n => format!("{n} review comment{}", if n == 1 { "" } else { "s" }),
            };
            let shown = self.side.comments_open;
            let toggle = line(ui, "Review comments", icon::CHAT_CIRCLE_TEXT, p().muted, |ui| {
                name(ui, &summary);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| caret(ui, shown));
            });
            self.hot.insert("pr-comments", toggle.rect);
            if toggle.clicked() {
                self.side.comments_open = !shown;
            }
            for c in pr.comments.iter().filter(|c| shown && (unanswered.is_empty() || !c.answered)) {
                let text = c.said.first().map(|s| crate::github::one_line(&s.2, 200)).unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    let label = egui::Label::new(RichText::new(format!("{} · {text}", c.place())).size(SMALL).color(p().muted)).truncate();
                    if c.path.is_empty() {
                        ui.add(label).on_hover_text(&text);
                    } else if ui.add(label.sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(&text).clicked() {
                        self.open_review_comment(pr.url.clone(), c.id);
                    }
                });
            }
        }
        let Some(t) = thread else { return };
        if let Some((check, asked)) = run.no_log.as_ref().filter(|(_, asked)| asked.url == pr.url) {
            let mut retry = None;
            error_card(ui, &format!("Could not read the {check} log. GitHub did not answer."), |ui| {
                if ui.add_enabled(!busy, egui::Button::new("Try again")).clicked() {
                    retry = Some(true);
                }
                let without = ui.add_enabled(!busy, egui::Button::new("Send without the log"));
                self.hot.insert("pr-without-log", without.rect);
                if without.clicked() {
                    retry = Some(false);
                }
            });
            if let Some(logs) = retry
                && let Some(dir) = &self.side.dir
            {
                self.core.fix_pull(&t.id, dir, asked, logs);
            }
        }
        if let Some(logs) = fix
            && let Some(dir) = &self.side.dir
        {
            self.core.fix_pull(&t.id, dir, pr, logs);
        }
        if pr.conflicting {
            let who = t.provider.short_label();
            let by_hand = crate::core::pulls::resolve_by_hand(pr);
            if (busy || run.preparing) && self.side.resolving.as_ref() == Some(&t.id) {
                ui.add(egui::Label::new(small(&format!("{who} is resolving the conflict with {}.", pr.base))).wrap());
            } else {
                error_card(ui, &format!("This branch conflicts with {}, so it cannot merge yet.", pr.base), |ui| {
                    if let Some(why) = by_hand {
                        ui.add(egui::Label::new(small(why)).wrap());
                        return;
                    }
                    let held = watch.made.is_some();
                    let ask = ui
                        .add_enabled(!busy && !fixing && !held, egui::Button::new(format!("Ask {who} to resolve")))
                        .on_disabled_hover_text(if held { "Push the fix that is ready first" } else { "Waiting for the agent to finish" });
                    self.hot.insert("pr-resolve", ask.rect);
                    if ask.clicked() {
                        self.side.resolving = Some(t.id.clone());
                        self.core.resolve_conflicts(&t.id, pr);
                    }
                });
            }
        }
        if panel {
            padded(ui, |ui| self.pull_switches(ui, pr, &t, &watch));
        }
    }

    fn pull_switches(&mut self, ui: &mut Ui, pr: &Pr, t: &Thread, watch: &crate::state::PullWatch) {
        let alone = crate::core::pulls::may_fix_alone(t, pr);
        if !alone && pr.conflicting {
            return;
        }
        ui.add_space(4.0);
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
        ui.add_space(10.0);
        let mut fix = watch.fix;
        if alone {
            let toggled = switch_row(ui, "Fix automatically", "Commits a fix when a check fails or a review asks for changes. You push it", &mut fix);
            self.hot.insert("pr-auto", toggled.rect);
            if fix != watch.fix {
                self.core.set_pull_watch(&t.id, pr.number, |w| w.set_fix(fix));
            }
        }
        if pr.conflicting {
            return;
        }
        ui.add_space(10.0);
        let held = t.fix_pending();
        let asking = !held && self.side.confirm_ready == Some(pr.number);
        let mut merge = watch.merge || asking;
        let note = if held { "Off until the fix is committed" } else { "Merges once every check passes, then settles this thread" };
        let toggled = ui.add_enabled_ui(!held, |ui| switch_row(ui, "Merge when ready", note, &mut merge)).inner;
        self.hot.insert("pr-ready", toggled.rect);
        match (merge, watch.merge) {
            (true, false) => self.side.confirm_ready = Some(pr.number),
            (false, on) => {
                self.side.confirm_ready = None;
                if on {
                    self.core.set_pull_watch(&t.id, pr.number, |w| w.merge = false);
                }
            }
            _ => {}
        }
        if watch.merge && pr.checks.is_empty() {
            ui.add_space(4.0);
            ui.add(egui::Label::new(small("It has no checks yet, so Leo will not merge it on its own.")).wrap());
        }
        if asking && merge && !watch.merge {
            let method = self.core.lock().settings.merge_method;
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(format!("{} #{} into {} as soon as its checks pass?", method.action(), pr.number, pr.base)).size(SMALL).color(p().warn)).wrap());
            ui.horizontal(|ui| {
                let on = ui.add(primary_button("Turn on"));
                self.hot.insert("pr-ready-yes", on.rect);
                if on.clicked() {
                    self.side.confirm_ready = None;
                    self.core.set_pull_watch(&t.id, pr.number, |w| (w.merge, w.merge_head, w.merge_base, w.by_agent) = (true, pr.head.clone(), pr.base.clone(), false));
                }
                if ui.button("Cancel").clicked() {
                    self.side.confirm_ready = None;
                }
            });
        }
    }

    fn check_rows(&mut self, ui: &mut Ui, pr: &Pr, panel: bool) {
        if pr.checks.is_empty() {
            return;
        }
        let (failed, pending, passed) = (pr.count(CheckState::Failed), pr.count(CheckState::Pending), pr.count(CheckState::Passed));
        let total = pr.checks.len();
        let (glyph, color, summary) = if failed > 0 {
            (icon::X_CIRCLE, p().bad, format!("{failed} of {total} checks failed"))
        } else if pending > 0 {
            (icon::CLOCK, p().warn, format!("{passed} of {total} checks passing"))
        } else {
            (icon::CHECK_CIRCLE, p().good, if total == 1 { "1 check passed".into() } else { format!("All {total} checks passed") })
        };
        let open = self.side.checks_open.unwrap_or(panel);
        let toggle = line(ui, "Checks", glyph, color, |ui| {
            ui.add(egui::Label::new(RichText::new(&summary).color(if failed > 0 { p().bad } else { p().text })).truncate());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| caret(ui, open));
        });
        if toggle.clicked() {
            self.side.checks_open = Some(!open);
        }
        let mut picked = None;
        if open {
            for check in &pr.checks {
                let (glyph, color) = match check.state {
                    CheckState::Passed => (icon::CHECK_CIRCLE, p().good),
                    CheckState::Failed => (icon::X_CIRCLE, p().bad),
                    CheckState::Pending => (icon::CLOCK, p().warn),
                };
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.label(ico(glyph).color(color));
                    let label = egui::Label::new(RichText::new(&check.name).size(SMALL).color(p().muted)).truncate();
                    if check.state != CheckState::Failed {
                        ui.add(label);
                    } else if ui.add(label.sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Read the log").clicked() {
                        picked = Some((check.name.clone(), check.link.clone()));
                    }
                });
            }
        }
        if let Some((name, link)) = picked {
            self.open_failed_check(pr.url.clone(), name, link);
        }
    }

    pub(super) fn agent_rows(&mut self, ui: &mut Ui) {
        if self.shows(Part::Agent) {
            self.agent_and_context_rows(ui);
        }
        if self.shows(Part::Limits) {
            padded(ui, |ui| self.limit_rows(ui));
        }
        if self.shows(Part::SideChats) {
            self.side_chat_rows(ui);
        }
        if self.shows(Part::Cost) {
            self.used_rows(ui);
        }
    }

    fn agent_and_context_rows(&mut self, ui: &mut Ui) {
        let Some(thread) = self.focused.as_ref().map(|(_, t)| t.list_entry()) else { return };
        let mut open_agent = None;
        if let Some(agents) = self.lineage_agents(&thread) {
            let id = egui::Id::new(("overview-prev", &agents[0].id));
            let mut show_previous = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
            let (finished, active): (Vec<_>, Vec<_>) = agents.iter().skip(1).partition(|a| !a.busy() && a.status != Status::Failed);
            let failed = active.iter().filter(|a| a.status == Status::Failed).count();
            let mut draw_agent = |ui: &mut Ui, agent: &Thread| {
                let r = row_of(ui, ROW, &agent.title, agent.id == thread.id, 0.0, |ui| {
                    agent_mark(ui, &face(agent), agent.provider, Some(status_color(agent)));
                    name(ui, &agent.title);
                });
                if r.clicked() {
                    open_agent = Some((agent.project.clone(), agent.id.clone()));
                }
            };
            draw_agent(ui, &agents[0]);
            // Many agents scroll inside the card instead of pushing the sections below them away.
            egui::ScrollArea::vertical().id_salt("overview-agents").max_height(AGENT_LIST).auto_shrink([false, true]).show(ui, |ui| {
                for agent in active {
                    draw_agent(ui, agent);
                }
                if !finished.is_empty() || failed > 0 {
                    let toggle = line(ui, "Previous agents", icon::ROBOT, p().muted, |ui| {
                        name(ui, "Previous agents");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            caret(ui, show_previous);
                            if !finished.is_empty() {
                                ui.label(small(&finished.len().to_string()));
                            }
                            if failed > 0 {
                                ui.label(RichText::new(format!("{failed} failed")).size(SMALL).color(p().bad));
                            }
                        });
                    });
                    if toggle.clicked() {
                        show_previous = !show_previous;
                        ui.data_mut(|d| d.insert_temp(id, show_previous));
                    }
                    if show_previous {
                        for agent in finished {
                            draw_agent(ui, agent);
                        }
                    }
                }
            });
            ui.separator();
        }
        padded(ui, |ui| self.provider_rows(ui, &thread));
        if let Some((project, id)) = open_agent {
            self.open_thread(project, id);
        }
    }

    pub(super) fn provider_rows(&self, ui: &mut Ui, thread: &Thread) {
        self.plan_meters(ui, thread.provider);
        context_meter(ui, thread);
    }

    pub(super) fn plan_meters(&self, ui: &mut Ui, provider: Provider) {
        let (limits, used) = {
            let st = self.core.lock();
            (plan_limits(&st, provider), st.settings.limits_used)
        };
        let now = crate::core::unix_now();
        for (window, remaining, reset) in limits {
            let Some(remaining) = remaining else { continue };
            let resets = reset.map_or_else(String::new, |at| format!(" · resets {}", clock(at)));
            let name = if window.starts_with("Monthly ") { "Monthly" } else { plan_label(&window) };
            let (bar, response) = meter(ui, name, &format!("{}{resets}", limit_words(remaining, used)));
            plan_bar(ui, bar, remaining, used);
            if let Some(even) = super::thread::even_pace_left(&window, reset, now) {
                let x = bar.left() + bar.width() * (limit_fill(even, used) / 100.0) as f32;
                ui.painter().vline(x, bar.center().y - 5.0..=bar.center().y + 5.0, Stroke::new(1.0, p().text));
                response.on_hover_text("The mark is where an even pace would be.");
            }
        }
    }

    pub(super) fn resource_rows(&mut self, ui: &mut Ui) {
        Frame::new().inner_margin(Margin::symmetric(4, 2)).show(ui, |ui| self.machine_rows(ui));
    }

    fn machine_rows(&mut self, ui: &mut Ui) {
        let Some(load) = self.side.load else {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.label(small("Reading machine load…"));
            });
            return;
        };
        let long = |name: &str, (used, total): (u64, u64)| {
            format!("{name}: {:.1} of {:.0} GB in use, {:.1} GB free", gigabytes(used), gigabytes(total), gigabytes(total.saturating_sub(used)))
        };
        let gap = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let open = self.side.chart.open;
        let stats = [
            (Metric::Cpu, load.cpu_percent, format!("{:.0}%", load.cpu_percent), format!("CPU: how busy the {cores} cores were over the last few seconds")),
            (Metric::Memory, share(load.memory), format!("{:.1} GB", gigabytes(load.memory.0)), long("Memory", load.memory)),
            (Metric::Disk, share(load.disk), format!("{:.0} GB free", gigabytes(load.disk.1.saturating_sub(load.disk.0))), long("Disk", load.disk)),
        ];
        let mut opened = false;
        let widths: f32 = stats.iter().map(|(metric, _, value, _)| stat_width(ui, *metric, value)).sum();
        let spare = (ui.available_width() - widths) / (stats.len() - 1) as f32;
        let row = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = egui::vec2(spare.clamp(0.0, 12.0), 2.0);
            for (metric, percent, value, hint) in &stats {
                let response = stat(ui, *metric, *percent, value, hint, open == Some(*metric));
                self.hot.insert(metric.title(), response.rect);
                if response.clicked() {
                    self.side.chart.toggle(*metric);
                    opened = self.side.chart.open.is_some();
                }
            }
        };
        if spare >= 0.0 {
            ui.horizontal(row);
        } else {
            ui.vertical(row);
        }
        let id = ui.make_persistent_id("machine-graph");
        let open = self.side.chart.open.is_some();
        disclosure_body(ui, id, open, |ui| {
            ui.add_space(gap + 4.0);
            graph(ui, self.side.chart, &crate::machine::history(), crate::core::unix_now());
        });
        if open && (opened || disclosure_openness(ui.ctx(), id, open) < 1.0) {
            ui.scroll_to_cursor_animation(None, egui::style::ScrollAnimation::none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Core;

    #[test]
    fn the_overview_offers_a_merge_beside_a_fix_and_says_what_has_not_passed() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let id = app.core.new_thread(&project, crate::state::Provider::Claude, "default", None);
        (app.project, app.thread) = (Some(project), Some(id.clone()));
        app.side.dir = app.git_dir();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let check = |state| crate::git::Check { name: "test".into(), state, link: String::new() };
        let mut pr = Pr { number: 42, title: "Keep the project list in sync when branches change".into(), url: "https://github.com/team/repo/pull/42".into(), state: "OPEN".into(), head: "abc".into(), base: "main".into(), unstable: true, checks: vec![check(CheckState::Failed)], ..Default::default() };
        let frame = |app: &mut App, pr: &Pr, events| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(280.0, 500.0))), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| app.pr_rows(ui, pr, false));
            out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0)) } else { None }).collect::<Vec<_>>()
        };
        let says = |words: &[(String, egui::Pos2)], text: &str| words.iter().any(|(word, _)| word == text);
        let press = |app: &mut App, pr: &Pr, word: &str| {
            let at = frame(app, pr, vec![]).iter().find(|(text, _)| text == word).unwrap_or_else(|| panic!("no {word}")).1;
            for event in [egui::Event::PointerMoved(at)].into_iter().chain([true, false].map(|pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() })) {
                frame(app, pr, vec![event]);
            }
            frame(app, pr, vec![])
        };
        let words = frame(&mut app, &pr, vec![]);
        assert!(says(&words, "Fix") && says(&words, "Merge") && !says(&words, "Confirm merge"), "{words:?}");
        let words = press(&mut app, &pr, "Merge");
        assert!(says(&words, "1 check failed.") && says(&words, "Confirm merge"), "{words:?}");
        assert!(app.side.merge_job.is_none(), "nothing merges before the person confirms");
        press(&mut app, &pr, "Cancel");

        pr.checks = vec![check(CheckState::Pending)];
        app.core.edit(&id, |t| (t.harness.pull.number, t.harness.pull.merge) = (42, true));
        let words = press(&mut app, &pr, "Merge");
        assert!(says(&words, "Waiting") && says(&words, "1 check is still running."), "{words:?}");
        press(&mut app, &pr, "Cancel");
        for stopped in [Pr { unstable: false, ..pr.clone() }, Pr { draft: true, ..pr.clone() }, Pr { conflicting: true, ..pr }] {
            assert!(!says(&frame(&mut app, &stopped, vec![]), "Merge"));
        }
    }

    #[test]
    fn a_pull_request_is_read_less_while_away_and_at_once_on_return() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.project = Some(app.core.open_project(&dir.0.to_string_lossy()));
        (app.side.dir, app.side.repo_loaded) = (app.git_dir(), true);
        let ctx = egui::Context::default();
        let poll = |app: &mut App, focused| {
            let mut input = egui::RawInput::default();
            input.viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(focused);
            let _ = ctx.run_ui(input, |ui| app.poll_side(ui.ctx()));
        };
        app.side.git_at = Instant::now().checked_sub(GIT_EVERY * 3 / 2);
        poll(&mut app, false);
        assert!(app.side.git_job.is_none() && app.side.git_at.is_some());
        app.side.git_job = Some(Job::default());
        poll(&mut app, true);
        assert!(app.side.git_at.is_none());
    }
}

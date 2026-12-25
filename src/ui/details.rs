use super::*;
use crate::git::{CheckState, Pr};
use super::usage::{Metric, gauge, graph};
use crate::machine::{Load, share};

pub(super) const CARD_WIDTH: f32 = 280.0;
pub(super) const CARD_NEEDS: f32 = 760.0;
const GIT_EVERY: Duration = Duration::from_secs(30);
const LOAD_EVERY: Duration = crate::machine::EVERY;
const TEXT: f32 = 13.0;
const SMALL: f32 = 12.0;
const ROW: f32 = 28.0;
// Six and a half rows, so the cut one shows there is more.
const AGENT_LIST: f32 = 188.0;
const EDITORS: [&str; 5] = ["Visual Studio Code", "Cursor", "Zed", "Xcode", "Sublime Text"];

#[derive(Default)]
pub(super) struct Side {
    pub(super) dir: Option<String>,
    git_job: Option<Job<GitInfo>>,
    git: GitInfo,
    git_at: Option<Instant>,
    load_job: Option<Job<Load>>,
    load: Option<Load>,
    load_at: Option<Instant>,
    chart: super::usage::Chart,
    pub(super) order: Option<Vec<super::sections::Section>>,
    merge_job: Option<(u64, Job<Result<(), String>>)>,
    confirm_merge: Option<(u64, String)>,
    checks_open: bool,
    new_script: Option<String>,
    editors: Option<Vec<&'static str>>,
    pub(super) fits: bool,
    pub(super) card: bool,
}

#[derive(Clone, Default)]
struct GitInfo {
    pr: Option<Pr>,
    totals: Option<(usize, usize)>,
}

pub(super) fn take<T>(job: &Job<T>) -> Option<T> {
    job.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn installed_editors() -> Vec<&'static str> {
    let home = std::env::var("HOME").unwrap_or_default();
    EDITORS
        .into_iter()
        .filter(|name| {
            [format!("/Applications/{name}.app"), format!("{home}/Applications/{name}.app")].iter().any(|path| std::path::Path::new(path).exists())
        })
        .collect()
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

fn line(ui: &mut Ui, label: &str, glyph: &str, color: Color32, content: impl FnOnce(&mut Ui)) -> egui::Response {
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

fn small(text: &str) -> RichText {
    RichText::new(text).size(SMALL).color(p().muted)
}

fn caret(ui: &mut Ui, open: bool) {
    ui.label(ico(if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }).color(p().faint));
}

fn name(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(p().text)).truncate());
}

fn counts(ui: &mut Ui, added: usize, removed: usize) {
    ui.label(RichText::new(format!("−{removed}")).font(mono(SMALL)).color(p().bad));
    ui.label(RichText::new(format!("+{added}")).font(mono(SMALL)).color(p().good));
}

impl App {
    pub(super) fn branch_pr(&self) -> Option<Pr> {
        self.side.git.pr.clone()
    }

    pub(super) fn poll_side(&mut self, ctx: &egui::Context) {
        let dir = self.git_dir();
        if self.side.dir != dir {
            self.side = Side {
                dir,
                editors: self.side.editors.take(),
                chart: self.side.chart,
                load: self.side.load.take(),
                fits: self.side.fits,
                ..Side::default()
            };
        }
        if let Some(info) = self.side.git_job.as_ref().and_then(take) {
            self.side.git = info;
            self.side.git_job = None;
        }
        if let Some(load) = self.side.load_job.as_ref().and_then(take) {
            self.side.load = Some(load);
            self.side.load_job = None;
        }
        if let Some((number, result)) = self.side.merge_job.as_ref().and_then(|(n, job)| take(job).map(|r| (*n, r))) {
            self.side.merge_job = None;
            self.side.git_at = None;
            match result {
                Ok(()) => self.toast_as(Tone::Good, format!("Merged #{number}")),
                Err(e) => self.toast_as(Tone::Bad, format!("Could not merge #{number}: {e}")),
            }
        }
        let Some(dir) = self.side.dir.clone() else { return };
        ctx.request_repaint_after(LOAD_EVERY);
        if self.side.git_job.is_none() && self.side.git_at.is_none_or(|at| at.elapsed() >= GIT_EVERY) {
            self.side.git_at = Some(Instant::now());
            let cwd = dir.clone();
            self.side.git_job = Some(spawn_job(ctx, move || GitInfo {
                pr: crate::git::pr_status(&cwd).ok().flatten(),
                totals: crate::git::branch_totals(&cwd).ok(),
            }));
        }
        if self.side.load_job.is_none() && self.side.load_at.is_none_or(|at| at.elapsed() >= LOAD_EVERY) {
            self.side.load_at = Some(Instant::now());
            crate::machine::watch(&dir);
            self.side.load_job = Some(spawn_job(ctx, move || crate::machine::load(&dir)));
        }
    }

    pub(super) fn overview_card(&mut self, ui: &mut Ui) {
        let panel = egui::Panel::right("overview-card").frame(Frame::NONE).show_separator_line(false).resizable(false).exact_size(CARD_WIDTH);
        panel.show_collapsible(ui, &mut { self.side.card }, |ui| {
            Frame::new().outer_margin(Margin { left: 0, right: 12, top: 8, bottom: 8 }).show(ui, |ui| self.overview_content(ui));
        });
    }

    pub(super) fn editors(&mut self) -> Vec<&'static str> {
        self.side.editors.get_or_insert_with(installed_editors).clone()
    }

    pub(super) fn overview_content(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.poll_side(&ctx);
        egui::ScrollArea::vertical().id_salt("overview-panel").auto_shrink([false, true]).show(ui, |ui| {
            for (style, font) in &mut ui.style_mut().text_styles {
                font.size = if *style == egui::TextStyle::Small { SMALL } else { TEXT };
            }
            Frame::new().inner_margin(Margin::symmetric(4, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                self.panel_sections(ui);
            });
        });
    }

    pub(super) fn folder_rows(&mut self, ui: &mut Ui) {
        line(ui, "This Mac", icon::DESKTOP, p().muted, |ui| name(ui, &crate::machine::name()));
        let Some(dir) = self.side.dir.clone() else { return };
        let home = std::env::var("HOME").unwrap_or_default();
        let thread = self.focused.as_ref().map(|(_, t)| t);
        let own_folder = thread.is_some_and(|t| t.project.is_empty());
        let worktree = thread.is_some_and(|t| t.cwd.is_some()) && !own_folder;
        let shown = if own_folder {
            "Captain's folder".into()
        } else if worktree {
            std::path::Path::new(&dir).file_name().map_or(dir.clone(), |n| n.to_string_lossy().into_owned())
        } else {
            tilde(&dir, &home)
        };
        let glyph = if worktree { icon::GIT_FORK } else { icon::FOLDER };
        let copy = line(ui, "Copy folder path", glyph, p().muted, |ui| name(ui, &shown));
        if copy.on_hover_text(format!("{dir} (click to copy)")).clicked() {
            ui.ctx().copy_text(dir.clone());
            self.toast_as(Tone::Good, "Copied path");
        }
        let editors = self.editors();
        let first = editors.first().copied();
        let label = format!("Open in {}", first.map_or("Finder", editor_name));
        with_trailing(
            ui,
            |ui| {
                if first.is_none() {
                    return;
                }
                ui.menu_button(ico(icon::CARET_DOWN).color(p().faint), |ui| {
                    menu_rows(ui);
                    for app in editors.iter().copied().map(Some).chain([None]) {
                        if ui.button(app.unwrap_or("Finder")).clicked() {
                            open_in(app, dir.clone());
                            ui.close();
                        }
                    }
                });
            },
            |ui| {
                if line(ui, &label, icon::CODE, p().muted, |ui| name(ui, &label)).clicked() {
                    open_in(first, dir.clone());
                }
            },
        );
        if line(ui, "Terminal", icon::TERMINAL_WINDOW, p().muted, |ui| name(ui, "Terminal")).clicked() {
            self.show_terminal = true;
            self.terminal_wants_focus = true;
        }
        self.script_rows(ui);
    }

    fn script_rows(&mut self, ui: &mut Ui) {
        let Some(project) = self.project.clone() else { return };
        let Some(scripts) = self.core.lock().project(&project).map(|p| p.scripts.clone()) else { return };
        let mut remove = None;
        for (i, script) in scripts.iter().enumerate() {
            let run = line(ui, script, icon::PLAY, p().muted, |ui| {
                ui.add(egui::Label::new(RichText::new(script).font(mono(TEXT)).color(p().text)).truncate());
            });
            if run.clicked() {
                let dir = self.side.dir.as_deref().unwrap_or(".").replace('\'', "'\\''");
                self.terminal_cmd = Some(format!("cd '{dir}' && {script}"));
                self.show_terminal = true;
                self.terminal_wants_focus = true;
            }
            run.context_menu(|ui| {
                menu_rows(ui);
                if ui.button("Remove script").clicked() {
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
                if line(ui, "Add project script", icon::PLUS, p().muted, |ui| name(ui, "Add project script")).clicked() {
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
        let ctx = ui.ctx().clone();
        let branch = self.poll_branch(&ctx).map(str::to_string);
        if let Some(branch) = branch {
            let r = line(ui, &branch, icon::GIT_BRANCH, p().link, |ui| {
                ui.add(egui::Label::new(RichText::new(&branch).font(mono(TEXT)).color(p().link)).truncate());
            });
            if r.on_hover_text("Click to copy branch name").clicked() {
                ui.ctx().copy_text(branch.clone());
                self.toast_as(Tone::Good, format!("Copied branch “{branch}”"));
            }
        } else {
            line(ui, "No git branch", icon::GIT_BRANCH, p().faint, |ui| name(ui, "No git branch"));
        }
        if let Some(pr) = self.side.git.pr.clone() {
            self.pr_rows(ui, &pr);
        }
        let mut open_tab = None;
        if line(ui, "Commit", icon::GIT_COMMIT, p().muted, |ui| name(ui, "Commit")).clicked() {
            open_tab = Some(changes::RightTab::Changes);
        }
        let totals = self.side.git.totals;
        let changed = line(ui, "Changes", icon::GIT_DIFF, p().muted, |ui| {
            name(ui, "Changes vs main");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match totals {
                Some((added, removed)) => counts(ui, added, removed),
                None => {
                    ui.label(small("…"));
                }
            });
        });
        if changed.clicked() {
            open_tab = Some(changes::RightTab::Changes);
        }
        if line(ui, "Browse code", icon::FILE_CODE, p().muted, |ui| name(ui, "Browse & edit code")).clicked() {
            open_tab = Some(changes::RightTab::Code);
        }
        if let Some(tab) = open_tab {
            self.editor.tab = tab;
            self.show_changes = true;
        }
    }

    pub(super) fn pr_rows(&mut self, ui: &mut Ui, pr: &Pr) {
        let (glyph, color, state) = match (pr.state.as_str(), pr.draft) {
            ("MERGED", _) => (icon::GITHUB_LOGO, p().merged, "Merged"),
            ("CLOSED", _) => (icon::GITHUB_LOGO, p().bad, "Closed"),
            (_, true) => (icon::GITHUB_LOGO, p().faint, "Draft"),
            _ => (icon::GITHUB_LOGO, p().link, "Open"),
        };
        let title = format!("#{} {}", pr.number, pr.title);
        let merging = self.side.merge_job.is_some();
        with_trailing(
            ui,
            |ui| {
                if pr.can_merge() && !merging {
                    if ui.add(egui::Button::new(RichText::new("Merge").color(p().text)).fill(p().tint)).clicked() {
                        self.side.confirm_merge = Some((pr.number, pr.head.clone()));
                    }
                } else {
                    ui.label(RichText::new(if merging { "Merging…" } else { state }).size(SMALL).color(color));
                }
            },
            |ui| {
                let open = line(ui, &title, glyph, color, |ui| {
                    ui.add(egui::Label::new(RichText::new(&title).color(color)).truncate());
                });
                if open.on_hover_text(format!("{title} (open on GitHub)")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(&pr.url));
                }
            },
        );
        if self.side.confirm_merge.as_ref().is_some_and(|(n, head)| *n == pr.number && *head == pr.head) {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("Merge #{} into its base branch?", pr.number)).size(SMALL).color(p().warn));
                if ui.button("Confirm merge").clicked() {
                    self.side.confirm_merge = None;
                    if let Some(dir) = self.side.dir.clone() {
                        let (number, head) = (pr.number, pr.head.clone());
                        self.side.merge_job = Some((number, spawn_job(ui.ctx(), move || crate::git::merge_pr(&dir, number, &head))));
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.side.confirm_merge = None;
                }
            });
        }
        if pr.checks.is_empty() || pr.state != "OPEN" {
            return;
        }
        let (failed, pending, passed) = (pr.count(CheckState::Failed), pr.count(CheckState::Pending), pr.count(CheckState::Passed));
        let total = pr.checks.len();
        let (glyph, color, summary) = if failed > 0 {
            (icon::X_CIRCLE, p().bad, format!("{failed} of {total} checks failed"))
        } else if pending > 0 {
            (icon::CLOCK, p().warn, format!("{passed} of {total} checks passing"))
        } else {
            (icon::CHECK_CIRCLE, p().good, format!("All {total} checks passed"))
        };
        let open = self.side.checks_open;
        let toggle = line(ui, "Checks", glyph, color, |ui| {
            ui.add(egui::Label::new(RichText::new(&summary).color(if failed > 0 { p().bad } else { p().text })).truncate());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| caret(ui, open));
        });
        if toggle.clicked() {
            self.side.checks_open = !open;
        }
        if open {
            for (check, state) in &pr.checks {
                let (glyph, color) = match state {
                    CheckState::Passed => (icon::CHECK_CIRCLE, p().good),
                    CheckState::Failed => (icon::X_CIRCLE, p().bad),
                    CheckState::Pending => (icon::CLOCK, p().warn),
                };
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.label(ico(glyph).color(color));
                    ui.add(egui::Label::new(RichText::new(check).size(SMALL).color(p().muted)).truncate());
                });
            }
        }
    }

    pub(super) fn agent_rows(&mut self, ui: &mut Ui) {
        let Some(thread) = self.focused.as_ref().map(|(_, t)| t.clone()) else { return };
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
                            ui.label(small(&finished.len().to_string()));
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
        let (label, limits) = {
            let st = self.core.lock();
            (model_label(&st, &thread.model), plan_limits(&st, thread.provider))
        };
        ui.horizontal(|ui| {
            ui.add(provider_logo(thread.provider, 14.0));
            ui.label(RichText::new(thread.provider.name()).font(medium(TEXT)).color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::Label::new(small(&label)).truncate());
            });
        });
        super::thread::plan_rows(ui, limits);
        let used = 100.0 * thread.context_tokens as f64 / thread.effective_context_window() as f64;
        let text = format!("{} / {}", compact(thread.context_tokens), compact(thread.effective_context_window()));
        let (bar, _) = super::thread::usage_row(ui, "Context", &text);
        usage_bar(ui, bar, used);
    }

    pub(super) fn resource_rows(&mut self, ui: &mut Ui) {
        padded(ui, |ui| self.machine_rows(ui));
    }

    fn machine_rows(&mut self, ui: &mut Ui) {
        let Some(load) = self.side.load else {
            ui.label(small("Reading machine load…"));
            return;
        };
        let short = |(used, total): (u64, u64)| format!("{:.0}/{:.0} GB", gigabytes(used), gigabytes(total));
        let long = |name: &str, (used, total): (u64, u64)| {
            format!("{name}: {:.1} of {:.0} GB in use, {:.1} GB free", gigabytes(used), gigabytes(total), gigabytes(total.saturating_sub(used)))
        };
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let open = self.side.chart.open;
        let gauges = [
            (Metric::Cpu, load.cpu_percent, format!("{cores} cores"), format!("CPU: average load over the last minute across {cores} cores")),
            (Metric::Memory, share(load.memory), short(load.memory), long("Memory", load.memory)),
            (Metric::Disk, share(load.disk), short(load.disk), long("Disk", load.disk)),
        ];
        let mut opened = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let width = ui.available_width() / 3.0;
            for (metric, percent, detail, hint) in &gauges {
                let response = gauge(ui, width, *metric, *percent, detail, hint, open == Some(*metric));
                self.hot.insert(metric.title(), response.rect);
                if response.clicked() {
                    self.side.chart.toggle(*metric);
                    opened = self.side.chart.open.is_some();
                }
            }
        });
        if self.side.chart.open.is_some() {
            graph(ui, &mut self.side.chart, &crate::machine::history(), crate::core::unix_now());
            if opened {
                ui.scroll_to_cursor(Some(Align::Max));
            }
        }
    }
}

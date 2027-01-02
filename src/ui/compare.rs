use super::*;
use crate::git::Brought;
use crate::state::Checked;

const UNCOMMITTED_REFRESH: Duration = Duration::from_secs(5);
const CHANGES_REFRESH: Duration = Duration::from_secs(2);
const IDLE_CHANGES_REFRESH: Duration = Duration::from_secs(10);
const SIDE_BY_SIDE: f32 = 620.0;
const COLUMN_GAP: f32 = 32.0;

type Loaded = HashMap<String, Result<Vec<FileChange>, String>>;

#[derive(Default)]
pub(super) struct Compare {
    pub(super) pair: String,
    selected: HashMap<String, String>,
    changes: Loaded,
    loading: Option<Job<Loaded>>,
    loaded_at: Option<Instant>,
    asking: Option<String>,
    discarding: bool,
    conflicts: Option<(String, Vec<String>)>,
}

impl Compare {
    pub(super) fn dialog_open(&self) -> bool {
        self.asking.is_some() || self.discarding || self.conflicts.is_some()
    }
}

enum Done {
    Kept(Result<(Brought, Option<String>), String>),
    Resolved(Result<bool, String>),
    Discarded(Vec<String>),
}

pub(super) struct Keeping {
    pair: String,
    winner: String,
    done: Job<Done>,
}

#[derive(Default)]
pub(super) struct Uncommitted {
    project: String,
    asked_at: Option<Instant>,
    job: Option<Job<Result<usize, String>>>,
    count: Option<Result<usize, String>>,
}

impl Uncommitted {
    pub(super) fn blocked(&self, project: &str) -> bool {
        self.project != project || !matches!(self.count, Some(Ok(_)))
    }

    #[cfg(test)]
    pub(super) fn seed(&mut self, project: &str, count: Result<usize, String>) {
        self.project = project.into();
        self.asked_at = Some(Instant::now());
        self.job = None;
        self.count = Some(count);
    }

    pub(super) fn count(&mut self, ctx: &egui::Context, project: &str) -> Option<usize> {
        match self.poll(ctx, project)? {
            Ok(n) => Some(*n),
            Err(_) => None,
        }
    }

    pub(super) fn warning(&mut self, ctx: &egui::Context, project: &str) -> Option<String> {
        match self.poll(ctx, project)? {
            Ok(0) => None,
            Ok(n) => Some(format!("{n} uncommitted file{} won't be in either copy.", plural(*n))),
            Err(error) => Some(format!("Try two can't run here: {error}")),
        }
    }

    fn poll(&mut self, ctx: &egui::Context, project: &str) -> Option<&Result<usize, String>> {
        if self.project != project {
            *self = Uncommitted { project: project.into(), ..Default::default() };
        }
        if let Some(count) = self.job.as_ref().and_then(finished) {
            (self.count, self.job) = (Some(count), None);
        }
        let focused = ctx.input(|i| i.viewport().focused != Some(false));
        if self.job.is_none() && (self.asked_at.is_none() || (focused && self.asked_at.is_some_and(|at| at.elapsed() >= UNCOMMITTED_REFRESH))) {
            let path = project.to_string();
            self.asked_at = Some(Instant::now());
            self.job = Some(spawn_job(ctx, move || crate::git::uncommitted_count(&path)));
        }
        self.count.as_ref()
    }
}

struct Attempt {
    id: String,
    project: String,
    title: String,
    turn: u64,
    provider: Provider,
    model: String,
    busy: bool,
    say: String,
    took: u64,
    checks: Option<Checked>,
    status: &'static str,
    color: Color32,
    dirs: Option<(String, String)>,
}

enum Action {
    Pick(String, String),
    Ask(String),
    Keep(String),
    Resolve(String),
    Stop(String),
    Open(String, String),
    Side(String, String),
    Discard,
}

fn finished<T>(job: &Job<T>) -> Option<T> {
    job.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn status(t: &Thread) -> (&'static str, Color32) {
    match t.status {
        Status::Running if t.worktree_pending => ("Preparing worktree", p().agent),
        Status::Running => ("Working", p().agent),
        Status::WaitingApproval => ("Needs you", p().agent),
        Status::Stopping => ("Stopping", p().muted),
        Status::Failed => ("Failed", p().bad),
        Status::Cancelled => ("Stopped", p().muted),
        Status::Idle if t.last_turn_stopped => ("Stopped", p().muted),
        Status::Idle => ("Done", p().good),
    }
}

fn opening(text: &str, cap: usize) -> String {
    let Some((end, _)) = text.char_indices().nth(cap) else { return text.to_string() };
    match text[..end].trim_end().rfind('\n') {
        Some(line) => format!("{}\n\n…", text[..line].trim_end()),
        None => format!("{}…", &text[..end]),
    }
}

fn attempts(st: &State, pair: &str) -> Vec<Attempt> {
    st.threads.iter().filter(|t| !t.archived && t.pair.as_deref() == Some(pair)).map(|t| {
        let (status, color) = status(t);
        let say = match &t.final_text {
            Some(text) if !t.busy() => opening(text, 600),
            _ => agents::activity(t),
        };
        let dirs = t.cwd.clone().filter(|_| !t.worktree_pending).and_then(|cwd| Some((st.project(&t.project)?.path.clone(), cwd)));
        Attempt {
            id: t.id.clone(),
            project: t.project.clone(),
            title: t.title.clone(),
            turn: t.turn,
            provider: t.provider,
            model: match st.level_word(t) {
                Some(level) => format!("{} · {level}", model_label(st, &t.model)),
                None => model_label(st, &t.model),
            },
            busy: t.busy(),
            say,
            took: if t.busy() { 0 } else { t.turn_ms },
            checks: t.items.iter().rev().find_map(|i| match i.kind {
                Kind::Check { state, .. } => Some(state),
                _ => None,
            }),
            status,
            color,
            dirs,
        }
    }).collect()
}

fn took(ms: u64) -> String {
    let secs = ms / 1000;
    if secs < 60 { format!("{secs}s") } else { format!("{}m", secs / 60) }
}

fn checked(state: Checked) -> (&'static str, Color32) {
    match state {
        Checked::Running => ("running", p().orange),
        Checked::Passed => ("passed", p().good),
        Checked::Failed => ("failed", p().bad),
        Checked::Stopped => ("stopped", p().muted),
        Checked::Skipped => ("not tested", p().muted),
    }
}

fn totals(files: &[FileChange]) -> (usize, usize) {
    (files.iter().map(|f| f.added).sum(), files.iter().map(|f| f.removed).sum())
}

fn attempt_column(ui: &mut Ui, md: &mut egui_commonmark::CommonMarkCache, a: &Attempt, changes: Option<&Result<Vec<FileChange>, String>>, picked: Option<&String>, keeping: bool, action: &mut Option<Action>) {
    ui.set_width(ui.available_width());
    ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
    ui.horizontal(|ui| {
        ui.add(provider_logo(a.provider, 14.0));
        ui.label(RichText::new(&a.model).font(medium(14.0)).color(p().text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let status = if a.took > 0 { format!("{} · {}", a.status, took(a.took)) } else { a.status.to_string() };
            ui.label(RichText::new(status).size(12.0).color(a.color));
            if a.busy {
                blot(ui, 10.0, p().agent);
            }
        });
    });
    let files = changes.and_then(|c| c.as_ref().ok()).map_or(&[][..], Vec::as_slice);
    if let Some(Err(error)) = changes {
        ui.with_layout(Layout::top_down(Align::Min), |ui| ui.add(egui::Label::new(RichText::new(error).size(12.0).color(p().bad)).wrap()));
    }
    if !a.say.is_empty() {
        ui.with_layout(Layout::top_down(Align::Min), |ui| super::pr_helper::rich(ui, md, &format!("attempt-{}", a.id), &a.say));
    }
    let shown = picked.and_then(|path| files.iter().find(|f| f.path == *path)).or_else(|| files.first());
    if !files.is_empty() {
        egui::ScrollArea::vertical().id_salt(("compare-files", &a.id)).max_height(150.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for file in files {
                let line = ui.cursor();
                ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
                let picked = files.len() > 1 && shown.is_some_and(|s| s.path == file.path);
                let resp = row_of(ui, 34.0, &file.path, picked, 0.0, |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(line_counts(file.added, file.removed));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let ink = if picked { p().text } else { p().muted };
                            ui.style_mut().interaction.selectable_labels = false;
                            path_label(ui, &file.path, mono(12.0), ink);
                        });
                    });
                });
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    *action = Some(Action::Pick(a.id.clone(), file.path.clone()));
                }
            }
        });
    }
    if let Some(file) = shown {
        if file.lines.is_empty() {
            ui.label(RichText::new("No text diff to show: the file is binary, empty or the diff is too large.").color(p().muted));
        } else {
            egui::ScrollArea::vertical().id_salt(("compare-lines", &a.id, &file.path)).max_height(360.0).show(ui, |ui| {
                diff::file_diff(ui, file, egui::Id::new(("compare-diff", &a.id)), false);
            });
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let ready = !a.busy && !keeping && matches!(changes, Some(Ok(_)));
        let why = if a.busy { "Wait for the agent to finish" } else if keeping { "Working on it" } else { "Its changes haven't loaded" };
        if ui.add_enabled(ready, primary_button("Keep this one")).on_disabled_hover_text(why).clicked() {
            *action = Some(Action::Ask(a.id.clone()));
        }
        if a.busy && ui.add(secondary_button("Stop")).clicked() {
            *action = Some(Action::Stop(a.id.clone()));
        }
        if ui.add(secondary_button("Open thread")).clicked() {
            *action = Some(Action::Open(a.project.clone(), a.id.clone()));
        }
        if ui.add(secondary_button("Ask it something")).on_hover_text("Ask on the side, without changing this attempt").clicked() {
            *action = Some(Action::Side(a.project.clone(), a.id.clone()));
        }
    });
}

fn what_differs(ui: &mut Ui, width: f32, attempts: &[Attempt], changes: &Loaded) {
    let [first, second] = attempts else { return };
    let files = |a: &Attempt| changes.get(&a.id).and_then(|c| c.as_ref().ok());
    let (Some(left), Some(right)) = (files(first), files(second)) else { return };
    let beside = width >= SIDE_BY_SIDE;
    let value = if beside { (width - COLUMN_GAP) / 4.0 } else { width / 3.0 };
    let (first_value, side) = if beside { (value, Layout::right_to_left(Align::Center)) } else { (width - 2.0 * value, Layout::left_to_right(Align::Center)) };
    let row = |ui: &mut Ui, name: &str, cells: [egui::WidgetText; 2]| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 38.0), Sense::hover());
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
        let cell = |ui: &mut Ui, from: f32, wide: f32, layout: Layout, text: egui::WidgetText| {
            let area = egui::Rect::from_min_size(egui::pos2(from, rect.top()), egui::vec2(wide, rect.height()));
            ui.new_child(egui::UiBuilder::new().max_rect(area).layout(layout)).add(egui::Label::new(text).truncate());
        };
        cell(ui, rect.left(), first_value, Layout::left_to_right(Align::Center), RichText::new(name).color(p().muted).into());
        let [a, b] = cells;
        cell(ui, rect.left() + first_value, value, side, a);
        cell(ui, rect.right() - value, value, side, b);
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.label(RichText::new("What differs").font(medium(13.0)).color(p().text));
    ui.add_space(6.0);
    let count = |f: &[FileChange]| egui::WidgetText::from(f.len().to_string());
    row(ui, "Files touched", [count(left), count(right)]);
    let lines = |f: &[FileChange]| {
        let (added, removed) = totals(f);
        egui::WidgetText::from(line_counts(added, removed))
    };
    row(ui, "Lines changed", [lines(left), lines(right)]);
    let time = |a: &Attempt| egui::WidgetText::from(if a.took > 0 { took(a.took) } else { "—".into() });
    if first.took > 0 || second.took > 0 {
        row(ui, "Time", [time(first), time(second)]);
    }
    let check = |a: &Attempt| {
        let (word, color) = a.checks.map_or(("not run", p().muted), checked);
        egui::WidgetText::from(RichText::new(word).color(color))
    };
    if first.checks.is_some() || second.checks.is_some() {
        row(ui, "Checks", [check(first), check(second)]);
    }
}

impl App {
    pub(super) fn open_compare(&mut self, project: String, pair: String) {
        self.clear_remote();
        if self.project.as_ref() != Some(&project) {
            self.drawer_shells.discard_shown();
        }
        self.show_agents = false;
        self.show_settings = false;
        self.opening = None;
        self.project = Some(project);
        self.thread = None;
        self.composing = false;
        self.focus_composer = false;
        if self.compare.as_ref().is_none_or(|c| c.pair != pair) {
            self.compare = Some(Compare { pair, ..Default::default() });
        }
        self.core.set_focus(None);
        self.shown = None;
    }

    pub(super) fn send_both(&mut self, project: &str, second: (Provider, String, String), text: &str, images: Vec<PathBuf>) {
        let picked = self.picked.remove(project);
        self.copy_picks.remove(project);
        let approvals = self.approval_picks.remove(project);
        let text = picked.as_ref().map_or_else(|| text.to_string(), |p| format!("{}\n\n{text}", p.block));
        let first = (self.provider, self.model.as_str(), self.effort.as_str());
        let ids = self.core.new_pair(project, [first, (second.0, second.1.as_str(), second.2.as_str())]);
        let picks = self.second_options(&second.1);
        self.core.edit(&ids[1], |t| t.options = picks);
        let pair = self.core.lock().thread(&ids[0]).and_then(|t| t.pair.clone());
        for id in &ids {
            if let Some(picked) = &picked {
                self.core.edit(id, |t| t.title = picked.title.clone());
            }
            if approvals.is_some() {
                self.core.set_approvals(id, approvals);
            }
            self.core.send_with(id, &text, images.clone());
        }
        (self.second, self.second_picks) = (None, None);
        self.clear_draft();
        if let Some(pair) = pair {
            self.open_compare(project.to_string(), pair);
        }
    }

    fn start_keep(&mut self, ctx: &egui::Context, pair: String, winner: String, resolve: bool) {
        if self.keeping.is_some() {
            return;
        }
        let (core, id) = (self.core.clone(), winner.clone());
        let done = spawn_job(ctx, move || if resolve { Done::Resolved(core.resolve_bring(&id)) } else { Done::Kept(core.keep(&id)) });
        self.keeping = Some(Keeping { pair, winner, done });
    }

    fn start_discard(&mut self, ctx: &egui::Context, pair: String) {
        if self.keeping.is_some() {
            return;
        }
        let (core, id) = (self.core.clone(), pair.clone());
        let done = spawn_job(ctx, move || Done::Discarded(core.discard_pair(&id)));
        self.keeping = Some(Keeping { pair, winner: String::new(), done });
    }

    pub(super) fn poll_keep(&mut self) {
        let Some(keeping) = &self.keeping else { return };
        let Some(done) = finished(&keeping.done) else { return };
        let winner = keeping.winner.clone();
        let watching = !self.show_agents && !self.show_settings && self.compare.as_ref().is_some_and(|c| c.pair == keeping.pair);
        self.keeping = None;
        let project = self.core.lock().thread(&winner).map(|t| t.project.clone());
        match done {
            Done::Kept(Ok((Brought::Files(n), kept_folder))) => {
                self.toast(match n {
                    0 => "No changes to add to your folder".to_string(),
                    n => format!("Added changes to {n} file{} in your folder, uncommitted", plural(n)),
                });
                if let Some(why) = kept_folder {
                    self.toast_as(Tone::Warn, format!("The other attempt's folder was kept: {why}"));
                }
                if let Some(project) = project.filter(|_| watching) {
                    self.compare = None;
                    self.open_thread(project, winner);
                }
            }
            Done::Kept(Ok((Brought::Conflicts(files), _))) => match self.compare.as_mut().filter(|_| watching) {
                Some(compare) => compare.conflicts = Some((winner, files)),
                None => self.toast_as(Tone::Warn, format!("Nothing was changed: {} conflict with your edits", files.join(", "))),
            },
            Done::Resolved(Ok(true)) => {
                if let Some(project) = project.filter(|_| watching) {
                    self.open_thread(project, winner);
                }
            }
            Done::Resolved(Ok(false)) => self.toast("No conflict any more. Choose Keep this one again."),
            Done::Kept(Err(error)) | Done::Resolved(Err(error)) => self.toast_as(Tone::Bad, error),
            Done::Discarded(kept) => {
                self.toast("Both attempts discarded. Your folder is unchanged.");
                for why in kept {
                    self.toast_as(Tone::Warn, format!("An attempt's folder was kept: {why}"));
                }
                if watching {
                    self.compare = None;
                }
            }
        }
    }

    fn load_changes(&mut self, ctx: &egui::Context, compare: &mut Compare, attempts: &[Attempt]) {
        if let Some(loaded) = compare.loading.as_ref().and_then(finished) {
            (compare.changes, compare.loading) = (loaded, None);
        }
        let focused = ctx.input(|i| i.viewport().focused != Some(false));
        if !focused || compare.loading.is_some() || self.keeping.is_some() {
            return;
        }
        let every = if attempts.iter().any(|a| a.busy) { CHANGES_REFRESH } else { IDLE_CHANGES_REFRESH };
        if let Some(wait) = compare.loaded_at.and_then(|at| every.checked_sub(at.elapsed())) {
            ctx.request_repaint_after(wait);
            return;
        }
        let dirs: Vec<_> = attempts.iter().filter_map(|a| Some((a.id.clone(), a.dirs.clone()?))).collect();
        compare.loaded_at = Some(Instant::now());
        compare.loading = Some(spawn_job(ctx, move || {
            dirs.into_iter().map(|(id, (repo, cwd))| (id, crate::git::worktree_changes(&repo, &cwd))).collect()
        }));
    }

    pub(super) fn compare_page(&mut self, ui: &mut Ui) {
        let Some(mut compare) = self.compare.take() else { return };
        let attempts = attempts(&self.core.lock(), &compare.pair);
        if attempts.len() < 2 && self.keeping.is_none() {
            if let Some(last) = attempts.into_iter().next() {
                self.open_thread(last.project, last.id);
            }
            ui.ctx().request_repaint();
            return;
        }
        let focused = ui.input(|i| i.focused);
        for a in attempts.iter().filter(|a| focused && !a.busy) {
            self.seen_turn.insert(a.id.clone(), a.turn);
            self.clear_unread(&a.id);
        }
        self.load_changes(ui.ctx(), &mut compare, &attempts);
        let keeping = self.keeping.is_some();
        let mut action = None;
        let discard_asked = compare.discarding;
        let title = attempts.first().map(|a| a.title.clone()).unwrap_or_default();
        Frame::new().inner_margin(Margin::symmetric(24, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if attempts.len() == 2 && ui.add_enabled(!keeping, secondary_button("Discard both")).clicked() {
                    action = Some(Action::Discard);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(super::sidebar::under_toggle(ui));
                    ui.add(egui::Label::new(RichText::new(title).font(medium(14.0)).color(p().text)).truncate());
                    ui.add(egui::Label::new(RichText::new("two attempts").color(p().muted)).truncate());
                });
            });
        });
        let top = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), top, Stroke::new(1.0, p().line));
        egui::ScrollArea::vertical().id_salt(("compare", &compare.pair)).auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(24, 16)).show(ui, |ui| {
                let mut column = |ui: &mut Ui, a: &Attempt, action: &mut Option<Action>| {
                    ui.push_id(&a.id, |ui| attempt_column(ui, &mut self.side_md, a, compare.changes.get(&a.id), compare.selected.get(&a.id), keeping, action));
                };
                let width = ui.available_width();
                if width >= SIDE_BY_SIDE {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                        ui.columns(2, |columns| {
                            for (ui, a) in columns.iter_mut().zip(&attempts) {
                                column(ui, a, &mut action);
                            }
                        });
                    });
                    let split = ui.min_rect();
                    ui.painter().vline(split.center().x, split.y_range(), Stroke::new(1.0, p().line));
                } else {
                    ui.spacing_mut().item_spacing.y = 24.0;
                    for a in &attempts {
                        column(ui, a, &mut action);
                    }
                }
                ui.add_space(24.0);
                what_differs(ui, width, &attempts, &compare.changes);
            });
        });
        if let Some(winner) = compare.asking.clone()
            && let Some(a) = attempts.iter().find(|a| a.id == winner)
        {
            let modal = dialog(ui.ctx(), egui::Id::new("keep-attempt")).show(ui.ctx(), |ui| {
                ui.set_max_width(360.0);
                ui.label(RichText::new(format!("Keep {}'s changes?", a.model)).font(medium(15.0)).color(p().text));
                ui.label("They are added to your folder as uncommitted changes. You review and commit them as usual.");
                let other = "The other attempt is stopped and archived. Its work is saved on its branch and its folder is removed, including ignored files such as build output.";
                ui.label(RichText::new(other).color(p().muted));
                ui.horizontal(|ui| (ui.add(primary_button("Keep changes")).clicked(), ui.button("Cancel").clicked())).inner
            });
            let (keep, cancel) = modal.inner;
            if keep {
                action = Some(Action::Keep(winner));
            }
            if keep || cancel || modal.should_close() {
                compare.asking = None;
            }
        }
        if compare.discarding {
            let modal = dialog(ui.ctx(), egui::Id::new("discard-attempts")).show(ui.ctx(), |ui| {
                ui.set_max_width(360.0);
                ui.label(RichText::new("Discard both attempts?").font(medium(15.0)).color(p().text));
                ui.label("Both are stopped and archived. Nothing is added to your folder.");
                ui.label(RichText::new("Their work is saved on their branches and their folders are removed, including ignored files such as build output.").color(p().muted));
                ui.horizontal(|ui| (ui.add(primary_button("Discard both")).clicked(), ui.button("Cancel").clicked())).inner
            });
            let (discard, cancel) = modal.inner;
            if discard {
                action = Some(Action::Discard);
            }
            if discard || cancel || modal.should_close() {
                compare.discarding = false;
            }
        }
        if let Some((winner, files)) = compare.conflicts.clone() {
            let modal = dialog(ui.ctx(), egui::Id::new("keep-conflicts")).show(ui.ctx(), |ui| {
                ui.set_max_width(360.0);
                let count = if files.len() == 1 { "1 file conflicts".to_string() } else { format!("{} files conflict", files.len()) };
                ui.label(RichText::new(format!("{count} with your edits")).font(medium(15.0)).color(p().text));
                egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                    ui.label(RichText::new(files.join("\n")).font(mono(12.0)));
                });
                ui.label(RichText::new("Nothing in your folder has been touched.").color(p().muted));
                ui.horizontal(|ui| (ui.add(primary_button("Ask the agent to resolve")).clicked(), ui.button("Cancel").clicked())).inner
            });
            let (resolve, cancel) = modal.inner;
            if resolve {
                action = Some(Action::Resolve(winner));
            }
            if resolve || cancel || modal.should_close() {
                compare.conflicts = None;
            }
        }
        if let Some(Action::Pick(id, path)) = &action {
            compare.selected.insert(id.clone(), path.clone());
            ui.ctx().request_repaint();
        }
        if let Some(Action::Ask(id)) = &action {
            compare.asking = Some(id.clone());
            ui.ctx().request_repaint();
        }
        let confirmed = matches!(action, Some(Action::Discard)) && !compare.discarding && discard_asked;
        if matches!(action, Some(Action::Discard)) && !discard_asked {
            compare.discarding = true;
            ui.ctx().request_repaint();
        }
        let pair = compare.pair.clone();
        self.compare = Some(compare);
        match action {
            Some(Action::Keep(id)) => self.start_keep(ui.ctx(), pair, id, false),
            Some(Action::Resolve(id)) => self.start_keep(ui.ctx(), pair, id, true),
            Some(Action::Stop(id)) => self.core.stop(&id),
            Some(Action::Open(project, id)) => self.open_thread(project, id),
            Some(Action::Side(project, id)) => {
                self.open_thread(project, id);
                self.show_side_chat();
            }
            Some(Action::Discard) if confirmed => self.start_discard(ui.ctx(), pair),
            Some(Action::Pick(..) | Action::Ask(_) | Action::Discard) | None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_answer_is_cut_between_lines() {
        assert_eq!(opening("short", 10), "short");
        assert_eq!(opening("one\n\n[two](/a/long/path)", 12), "one\n\n…");
        assert_eq!(opening("naïve words", 4), "naïv…");
    }

    #[test]
    fn what_differs_lines_up_with_the_attempts_above_it() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let ids = app.core.new_pair(&project, [(Provider::Claude, "default", "high"), (Provider::Codex, "default", "low")]);
        let pair = app.core.lock().thread(&ids[0]).unwrap().pair.clone().unwrap();
        app.open_compare(project, pair);
        let files = |count: usize| (0..count).map(|n| FileChange { path: format!("{n}.rs"), added: 1, ..Default::default() }).collect::<Vec<_>>();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut drawn = |width: f32| {
            let compare = app.compare.as_mut().unwrap();
            (compare.loading, compare.loaded_at) = (None, Some(Instant::now()));
            compare.changes = ids.iter().cloned().zip([Ok(files(2)), Ok(files(3))]).collect();
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.0))), ..Default::default() };
            let out = ctx.run_ui(input, |ui| app.compare_page(ui));
            let texts: Vec<_> = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))) } else { None }).collect();
            move |word: &str| texts.iter().filter(|(text, _)| text == word).map(|(_, rect)| *rect).collect::<Vec<_>>()
        };
        for width in [700.0, 1000.0, 1600.0] {
            let find = drawn(width);
            let (heads, values) = (find("Done"), [find("2")[0], find("3")[0]]);
            assert_eq!(heads.len(), 2);
            for (head, value) in heads.iter().zip(values) {
                assert!((head.right() - value.right()).abs() < 1.5, "{width}: {head:?} {value:?}");
            }
            assert!(find("Files touched")[0].right() < values[0].left());
        }
        let find = drawn(500.0);
        assert!(find("Files touched")[0].right() < find("2")[0].left() && find("2")[0].right() < find("3")[0].left());
    }

    #[test]
    fn a_pair_has_one_page_until_one_of_its_threads_is_opened() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let ids = app.core.new_pair(&project, [(Provider::Claude, "default", "high"), (Provider::Codex, "default", "low")]);
        let pair = app.core.lock().thread(&ids[0]).unwrap().pair.clone().unwrap();
        app.open_compare(project.clone(), pair.clone());

        let found = attempts(&app.core.lock(), &pair);
        assert_eq!(found.iter().map(|a| (a.id.as_str(), a.status)).collect::<Vec<_>>(), [(ids[0].as_str(), "Done"), (ids[1].as_str(), "Done")]);
        assert_eq!(app.core.lock().partner(&ids[0]).map(|t| t.id.clone()), Some(ids[1].clone()));

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let _ = ctx.run_ui(Default::default(), |ui| app.compare_page(ui));
        assert!(app.page_open() && app.thread.is_none());

        app.core.set_archived(&ids[1], true);
        let _ = ctx.run_ui(Default::default(), |ui| app.compare_page(ui));
        assert!(!app.page_open() && app.thread.as_ref() == Some(&ids[0]));
    }
}

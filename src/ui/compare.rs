use super::*;
use crate::git::Brought;

const UNCOMMITTED_REFRESH: Duration = Duration::from_secs(5);
const CHANGES_REFRESH: Duration = Duration::from_secs(2);
const IDLE_CHANGES_REFRESH: Duration = Duration::from_secs(10);

type Loaded = HashMap<String, Result<Vec<FileChange>, String>>;
type Picked = (String, String);

#[derive(Default)]
pub(super) struct Compare {
    pub(super) pair: String,
    selected: Option<Picked>,
    changes: Loaded,
    loading: Option<Job<Loaded>>,
    loaded_at: Option<Instant>,
    asking: Option<String>,
    conflicts: Option<(String, Vec<String>)>,
}

impl Compare {
    pub(super) fn dialog_open(&self) -> bool {
        self.asking.is_some() || self.conflicts.is_some()
    }
}

enum Done {
    Kept(Result<(Brought, Option<String>), String>),
    Resolved(Result<bool, String>),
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
            Ok(n) => Some(format!("{n} uncommitted file{} won't be in either copy. Both start from your last commit.", plural(*n))),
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
    output: u64,
    say: String,
    status: &'static str,
    color: Color32,
    dirs: Option<(String, String)>,
}

enum Action {
    Pick(Picked),
    Ask(String),
    Keep(String),
    Resolve(String),
    Stop(String),
    Open(String, String),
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

fn attempts(st: &State, pair: &str) -> Vec<Attempt> {
    st.threads.iter().filter(|t| !t.archived && t.pair.as_deref() == Some(pair)).map(|t| {
        let (status, color) = status(t);
        let say = match &t.final_text {
            Some(text) if !t.busy() => {
                let mut start: String = text.chars().take(400).collect();
                if start.len() < text.len() {
                    start.push('…');
                }
                start
            }
            _ => agents::activity(t),
        };
        let dirs = t.cwd.clone().filter(|_| !t.worktree_pending).and_then(|cwd| Some((st.project(&t.project)?.path.clone(), cwd)));
        Attempt {
            id: t.id.clone(),
            project: t.project.clone(),
            title: t.title.clone(),
            turn: t.turn,
            provider: t.provider,
            model: match &t.effort {
                Some(effort) => format!("{} · {}", model_label(st, &t.model), effort_label(effort)),
                None => model_label(st, &t.model),
            },
            busy: t.busy(),
            output: t.usage.output,
            say,
            status,
            color,
            dirs,
        }
    }).collect()
}

fn attempt_card(ui: &mut Ui, a: &Attempt, changes: Option<&Result<Vec<FileChange>, String>>, shown: Option<&Picked>, keeping: bool, action: &mut Option<Action>) {
    let chosen = shown.is_some_and(|(id, _)| *id == a.id);
    let fill = if chosen { p().raised } else { Color32::TRANSPARENT };
    Frame::new().fill(fill).corner_radius(12).inner_margin(Margin::same(16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.horizontal(|ui| {
            ui.add(provider_logo(a.provider, 14.0));
            ui.label(RichText::new(&a.model).font(medium(14.0)).color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(a.status).size(12.0).color(a.color));
                if a.busy {
                    blot(ui, 10.0, p().agent);
                }
            });
        });
        let files = changes.and_then(|c| c.as_ref().ok()).map_or(&[][..], Vec::as_slice);
        let added = files.iter().map(|f| f.added).sum::<usize>();
        let removed = files.iter().map(|f| f.removed).sum::<usize>();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} file{}", files.len(), plural(files.len()))).size(13.0).color(p().text));
            ui.label(line_counts(added, removed));
            if a.output > 0 {
                ui.label(tag(&format!("{} out", compact(a.output))));
            }
        });
        if let Some(Err(error)) = changes {
            ui.add(egui::Label::new(RichText::new(error).size(12.0).color(p().bad)).wrap());
        }
        if !a.say.is_empty() {
            ui.add(egui::Label::new(RichText::new(&a.say).size(13.0).color(p().muted)).wrap());
        }
        if !files.is_empty() {
            egui::ScrollArea::vertical().id_salt(("compare-files", &a.id)).max_height(220.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for file in files {
                    let line = ui.cursor();
                    ui.painter().hline(line.x_range(), line.min.y, Stroke::new(1.0, p().line));
                    let picked = shown.is_some_and(|(id, path)| *id == a.id && *path == file.path);
                    let resp = row_of(ui, 36.0, &file.path, picked, 0.0, |ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(line_counts(file.added, file.removed));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let ink = if picked { p().text } else { p().muted };
                                ui.add(egui::Label::new(RichText::new(&file.path).font(mono(12.0)).color(ink)).truncate().selectable(false));
                            });
                        });
                    });
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        *action = Some(Action::Pick((a.id.clone(), file.path.clone())));
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let ready = !a.busy && !keeping && matches!(changes, Some(Ok(_)));
            let why = if a.busy { "Wait for the agent to finish" } else if keeping { "Working on it" } else { "Its changes haven't loaded" };
            let keep_btn = if chosen { primary_button("Keep this one") } else { secondary_button("Keep this one") };
            if ui.add_enabled(ready, keep_btn).on_disabled_hover_text(why).clicked() {
                *action = Some(Action::Ask(a.id.clone()));
            }
            if a.busy && ui.add(secondary_button("Stop")).clicked() {
                *action = Some(Action::Stop(a.id.clone()));
            }
            if ui.add(secondary_button("Open thread")).clicked() {
                *action = Some(Action::Open(a.project.clone(), a.id.clone()));
            }
        });
    });
}

impl App {
    pub(super) fn open_compare(&mut self, project: String, pair: String) {
        self.clear_remote();
        if self.project.as_ref() != Some(&project) {
            self.terminal = None;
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
        let first = (self.provider, self.model.as_str(), self.effort.as_str());
        let ids = self.core.new_pair(project, [first, (second.0, second.1.as_str(), second.2.as_str())]);
        let pair = self.core.lock().thread(&ids[0]).and_then(|t| t.pair.clone());
        for id in &ids {
            self.core.send_with(id, text, images.clone());
        }
        self.second = None;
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
        let files_of = |id: &str| compare.changes.get(id).and_then(|c| c.as_ref().ok()).map_or(&[][..], Vec::as_slice);
        let shown = compare
            .selected
            .clone()
            .filter(|(id, path)| files_of(id).iter().any(|f| f.path == *path))
            .or_else(|| attempts.iter().find_map(|a| Some((a.id.clone(), files_of(&a.id).first()?.path.clone()))));
        let mut action = None;
        let title = attempts.first().map(|a| a.title.clone()).unwrap_or_default();
        Frame::new().inner_margin(Margin::symmetric(24, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(title).font(medium(14.0)).color(p().text)).truncate());
            });
        });
        egui::ScrollArea::vertical().id_salt(("compare", &compare.pair)).auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(24, 8)).show(ui, |ui| {
                if ui.available_width() >= 620.0 {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        ui.columns(2, |columns| {
                            for (ui, a) in columns.iter_mut().zip(&attempts) {
                                attempt_card(ui, a, compare.changes.get(&a.id), shown.as_ref(), keeping, &mut action);
                            }
                        });
                    });
                } else {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    for a in &attempts {
                        attempt_card(ui, a, compare.changes.get(&a.id), shown.as_ref(), keeping, &mut action);
                    }
                }
                if let Some((id, path)) = &shown
                    && let Some(a) = attempts.iter().find(|a| a.id == *id)
                    && let Some(file) = files_of(id).iter().find(|f| f.path == *path)
                {
                    ui.add_space(20.0);
                    let head_w = ui.available_width();
                    let (head_rect, _) = ui.allocate_exact_size(egui::vec2(head_w, 36.0), Sense::hover());
                    let mut hui = ui.new_child(egui::UiBuilder::new().max_rect(head_rect).layout(Layout::left_to_right(Align::Center)));
                    hui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(line_counts(file.added, file.removed));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let name = format!("{} · {}", file.path, a.model);
                            ui.add(egui::Label::new(RichText::new(name).font(mono(12.5)).color(p().text)).truncate());
                        });
                    });
                    ui.painter().hline(head_rect.x_range(), head_rect.bottom(), Stroke::new(1.0, p().line));
                    ui.add_space(6.0);
                    if file.lines.is_empty() {
                        ui.label(RichText::new("No text diff to show: the file is binary, empty or the diff is too large.").color(p().muted));
                    } else {
                        diff::file_diff(ui, file, egui::Id::new(("compare-diff", id)), false);
                    }
                }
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
        if let Some(Action::Pick(picked)) = &action {
            compare.selected = Some(picked.clone());
            ui.ctx().request_repaint();
        }
        if let Some(Action::Ask(id)) = &action {
            compare.asking = Some(id.clone());
            ui.ctx().request_repaint();
        }
        let pair = compare.pair.clone();
        self.compare = Some(compare);
        match action {
            Some(Action::Keep(id)) => self.start_keep(ui.ctx(), pair, id, false),
            Some(Action::Resolve(id)) => self.start_keep(ui.ctx(), pair, id, true),
            Some(Action::Stop(id)) => self.core.stop(&id),
            Some(Action::Open(project, id)) => self.open_thread(project, id),
            Some(Action::Pick(_) | Action::Ask(_)) | None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

use super::changes::{PrForm, RightTab, notes_id};
use super::pr_helper::{PullAct, spin};
use super::*;
use crate::git::{ChangeView, Place, Pr};
use std::sync::atomic::{AtomicBool, Ordering};

const HEIGHT: f32 = 34.0;
const STEADY: f64 = 0.4;
const UNHOOKED: &str = "Git hooks were skipped, because a fix nobody has read or a fork could have changed them";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    Commit,
    Push,
    Pull,
}

impl Way {
    fn label(self, commits: bool) -> &'static str {
        match (self, commits) {
            (Way::Commit, _) => "Commit",
            (Way::Push, true) => "Commit & push",
            (Way::Pull, true) => "Commit, push & PR",
            (Way::Push, false) => "Push",
            (Way::Pull, false) => "Open pull request",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Way::Commit => icon::GIT_COMMIT,
            Way::Push => icon::ARROW_UP,
            Way::Pull => icon::GIT_PULL_REQUEST,
        }
    }

    fn waits(self, place: &Place) -> bool {
        match self {
            Way::Commit => false,
            Way::Push => place.unpushed > 0,
            Way::Pull => place.own > 0,
        }
    }

    fn why_not(self, place: Option<&Place>, open: Option<&Pr>) -> Option<String> {
        let Some(place) = place.filter(|_| self != Way::Commit) else { return (self != Way::Commit).then(|| "Checking this branch".into()) };
        if !place.remote {
            Some("This folder has no GitHub remote".into())
        } else if place.branch.starts_with('@') {
            Some("This folder is not on a branch".into())
        } else if place.branch.starts_with(crate::git::FORK_BRANCH) || place.borrowed && open.is_some_and(|pr| pr.fork) {
            Some(crate::git::FROM_FORK.into())
        } else if self == Way::Push {
            None
        } else if let Some(pr) = open {
            Some(format!("Pull request #{} is open", pr.number))
        } else if !place.github {
            Some("Leo can't reach this folder's repository on GitHub".into())
        } else if place.base.is_none() {
            Some("Leo can't tell which branch is the main one. In a terminal, run git remote set-head origin -a.".into())
        } else {
            (place.base.as_deref() == Some(&place.branch)).then(|| format!("A pull request needs its own branch. This folder is on {}.", place.branch))
        }
    }
}

fn first_way(picked: Option<Way>, commits: bool, place: Option<&Place>, open: Option<&Pr>) -> Way {
    let can = |way: &Way| way.why_not(place, open).is_none() && (commits || place.is_some_and(|place| way.waits(place)));
    let own_branch = place.is_some_and(|place| !commits && place.unpushed > 0 || place.github && place.base.as_ref().is_some_and(|base| *base != place.branch));
    picked
        .filter(can)
        .or_else(|| [Way::Pull, Way::Push].into_iter().filter(|_| own_branch).find(can))
        .unwrap_or(Way::Commit)
}

struct Split<'a> {
    owner: egui::Id,
    way: Way,
    commits: bool,
    label: &'a str,
    tip: &'a str,
    off: Option<&'a str>,
    idle: bool,
    quiet: bool,
    acts: bool,
    place: Option<&'a Place>,
    open: Option<&'a Pr>,
}

enum Pressed {
    Main,
    Picked(Way),
}

fn split_button(ui: &mut Ui, split: &Split, more: impl FnOnce(&mut Ui)) -> (Option<Pressed>, [egui::Rect; 2]) {
    let Split { owner, way, commits, acts, .. } = *split;
    let changed = egui::Id::new(("ship-changed", acts));
    let now = ui.input(|i| i.time);
    let steady = ui.data_mut(|d| {
        let last = d.get_temp_mut_or_insert_with(changed, || (owner, way, f64::MIN));
        if (last.0, last.1) != (owner, way) {
            *last = (owner, way, if last.0 == owner { now } else { f64::MIN });
        }
        now - last.2 >= STEADY
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let (fill, ink) = match (split.off, split.quiet) {
            (Some(_), _) => (p().tint, p().muted),
            (None, true) => (p().tint, p().text),
            (None, false) => (p().accent, p().on_accent),
        };
        let radius = |left: bool| if left { CornerRadius { nw: 9, sw: 9, ne: 0, se: 0 } } else { CornerRadius { nw: 0, sw: 0, ne: 9, se: 9 } };
        let room = (ui.available_width() - 33.0).max(0.0);
        let button = egui::Button::new((ico(way.glyph()).size(15.0).color(ink), egui::AtomExt::atom_shrink(RichText::new(split.label).font(medium(13.0)).color(ink), true)))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(radius(true))
            .truncate()
            .min_size(egui::vec2(room, HEIGHT));
        let main = ui.scope(|ui| {
            ui.set_max_width(room);
            ui.add_enabled(split.off.is_none(), button)
        }).inner.on_hover_text(split.tip).on_disabled_hover_text(split.off.unwrap_or_default());
        let mut pressed = (main.clicked() && steady).then_some(Pressed::Main);
        let caret = egui::Button::new(ico(icon::CARET_DOWN).size(12.0).color(ink))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(radius(false))
            .min_size(egui::vec2(32.0, HEIGHT));
        let caret = ui.add_enabled(split.idle, caret);
        caret.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, split.idle, "More ways to commit"));
        egui::Popup::menu(&caret).show(|ui| {
            menu_list(ui);
            for other in [Way::Commit, Way::Push, Way::Pull] {
                let idle = !commits && (other == Way::Commit || acts && !split.place.is_some_and(|place| other.waits(place)));
                let why = other.why_not(split.place, split.open).or_else(|| idle.then(|| if other == Way::Push { "Nothing to push" } else { "Nothing to commit" }.into()));
                let item = ui.add_enabled_ui(why.is_none(), |ui| menu_item(ui, other.glyph(), other.label(commits), "", p().text)).inner;
                if other == way && !acts {
                    ui.painter().text(item.rect.right_center() - egui::vec2(9.0, 0.0), egui::Align2::RIGHT_CENTER, icon::CHECK, icon_font(14.0), p().muted);
                }
                if item.on_disabled_hover_text(why.unwrap_or_default()).clicked() {
                    pressed = Some(Pressed::Picked(other));
                    ui.close();
                }
            }
            more(ui);
        });
        (pressed, [main.rect, caret.rect])
    })
    .inner
}

fn card_row<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new().inner_margin(Margin::symmetric(8, 6)).show(ui, content).inner
}

fn step_row(ui: &mut Ui, step: &str, height: f32) {
    ui.ctx().request_repaint_after(Duration::from_millis(200));
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), Layout::left_to_right(Align::Center), |ui| {
        spin(ui, 14.0, p().running);
        ui.label(RichText::new(step).color(p().running));
    });
}

#[derive(Default)]
struct Progress {
    step: Mutex<&'static str>,
    committed: AtomicBool,
    pushed: AtomicBool,
    unhooked: AtomicBool,
}

impl Progress {
    fn say(&self, text: &'static str) {
        *self.step.lock().unwrap_or_else(|e| e.into_inner()) = text;
    }

    fn done(&self) -> &'static str {
        match (self.committed.load(Ordering::Acquire), self.pushed.load(Ordering::Acquire)) {
            (_, true) => "The branch was pushed. ",
            (true, false) => "Committed on this Mac. ",
            (false, false) => "",
        }
    }
}

pub(super) struct Run {
    owner: egui::Id,
    progress: Arc<Progress>,
    way: Way,
    rest: bool,
}

impl Run {
    pub(super) fn committed(&self) -> bool {
        self.progress.committed.load(Ordering::Acquire)
    }
}

pub(super) struct Shipped {
    owner: egui::Id,
    made: String,
}

struct Load {
    message: String,
    root: String,
    paths: Vec<String>,
    seen: Vec<(String, Option<String>, String)>,
    index: Option<String>,
    diff: String,
}

impl Load {
    fn same(&self) -> bool {
        self.seen.iter().all(|(path, from, seen)| seen.is_empty() || crate::git::seen(&self.root, path, from.as_deref()) == *seen)
    }
}

fn still_on(cwd: &str, branch: &str, not_done: &str) -> Result<(), String> {
    let now = crate::git::current_branch(cwd).unwrap_or_default();
    if now == branch { Ok(()) } else { Err(format!("This folder moved from {branch} to {now}, so nothing was {not_done}. Look at it and try again.")) }
}

fn carry_out(core: &Core, (by, project, issue): (Option<Provider>, &str, Option<&str>), cwd: &str, branch: Option<&str>, load: Option<Load>, way: Way, progress: &Progress) -> Result<String, String> {
    let hooked = || {
        let hooks = core.ship_hooks(cwd)?;
        if !hooks && crate::git::has_hooks(cwd) {
            progress.unhooked.store(true, Ordering::Release);
        }
        Ok::<bool, String>(hooks)
    };
    hooked()?;
    let place = Place { github: true, ..crate::git::place(cwd) };
    if let Some(why) = way.why_not(Some(&place), None) {
        return Err(why);
    }
    let branch = branch.unwrap_or(&place.branch);
    let mut made = String::new();
    if let Some(load) = load {
        let mut message = load.message.clone();
        if message.trim().is_empty() {
            progress.say("Writing the message…");
            let by = by.ok_or("Write a commit message first")?;
            message = crate::draft::commit(core, by, project, cwd, &load.diff).map_err(|_| format!("{} could not write a commit message. Write one and try again.", by.short_label()))?;
        }
        progress.say("Committing…");
        still_on(cwd, branch, "committed")?;
        let hooks = hooked()?;
        made = match &load.index {
            Some(shown) => crate::git::commit_staged(&load.root, &message, shown, hooks)?,
            None if !load.same() => return Err("These files changed after you last saw them, so nothing was committed. Look at them and try again.".into()),
            None => crate::git::commit(&load.root, &message, &load.paths, hooks)?,
        };
        progress.committed.store(true, Ordering::Release);
    }
    if way == Way::Commit {
        return Ok(made);
    }
    progress.say("Pushing…");
    still_on(cwd, branch, "pushed")?;
    crate::git::push_head(cwd, hooked()?)?;
    core.settle_fixes(cwd, None);
    progress.pushed.store(true, Ordering::Release);
    if way == Way::Push {
        return Ok(place.branch);
    }
    progress.say("Writing the description…");
    let (title, body) = by
        .and_then(|by| crate::draft::pull(core, by, project, cwd).ok())
        .or_else(|| crate::git::last_subject(cwd).map(|title| (title, String::new())))
        .ok_or("This branch has no commits yet")?;
    progress.say("Opening the pull request…");
    crate::git::open_pr(cwd, &title, &crate::draft::closing(body, issue, cwd), crate::git::base_branch(cwd).as_deref())
}

fn pull_url(said: &str) -> Option<&str> {
    said.lines().map(str::trim).rfind(|line| line.starts_with("https://") && line.contains("/pull/"))
}

impl App {
    pub(super) fn ship(&mut self, ctx: &egui::Context, view: &ChangeView, way: Way) {
        let Some(cwd) = self.git_project.clone().filter(|_| self.git_job.is_none() && !self.review.busy()) else { return };
        let owner = notes_id(&self.git_project, &self.git_thread);
        let staged = !view.staged.is_empty();
        let load = (staged || !view.committable.is_empty()).then(|| Load {
            message: std::mem::take(&mut self.commit_msg),
            root: view.root.clone(),
            paths: view.committable.clone(),
            seen: view.files.iter().filter(|f| view.committable.contains(&f.path)).map(|f| (f.path.clone(), f.renamed_from.clone(), f.seen.clone())).collect(),
            index: staged.then(|| view.index.clone()),
            diff: if staged { crate::draft::diff_text(view.staged.iter()) } else { crate::draft::diff_text(view.files.iter().filter(|f| view.committable.contains(&f.path))) },
        });
        let first = if load.is_some() { "Committing…" } else { "Pushing…" };
        let run = Run { owner, progress: Arc::new(Progress { step: Mutex::new(first), ..Default::default() }), way, rest: staged && !view.files.is_empty() };
        let (core, by, progress, branch) = (self.core.clone(), self.drafter(), run.progress.clone(), self.branch_place().map(|place| place.branch));
        (self.git_note, self.changes_at, self.shipped, self.draft_error) = (None, None, None, None);
        let project = self.git_project_id().unwrap_or_default();
        let issue = self.closes();
        let (path, message) = (cwd.clone(), load.as_ref().map(|load| load.message.clone()));
        self.shipping = Some(run);
        self.git_job = Some((path, owner, message, spawn_job(ctx, move || carry_out(&core, (by, &project, issue.as_deref()), &cwd, branch.as_deref(), load, way, &progress))));
    }

    pub(super) fn ship_read(&mut self, ctx: &egui::Context) {
        let Some((way, branch)) = self.ship_asked.take() else { return };
        let Some(read) = self.changes.take() else { return };
        let here = self.branch_place().map(|place| place.branch).unwrap_or_default();
        let busy = self.git_project.clone().is_some_and(|dir| self.folder_busy(&dir));
        match &read {
            Ok(_) if busy || here != branch => self.toast_as(Tone::Warn, if busy { "An agent started working here, so nothing was committed".into() } else { format!("This folder moved from {branch} to {here}, so nothing was committed") }),
            Ok(view) if !view.staged.is_empty() => {
                self.editor.tab = RightTab::Changes;
                self.set_panel(true);
                self.toast_as(Tone::Warn, "Some changes are staged. Check them here, then commit");
            }
            Ok(view) if !view.committable.is_empty() || self.branch_place().is_some_and(|place| way.waits(&place)) => self.ship(ctx, view, way),
            Ok(_) => self.toast_as(Tone::Warn, if self.git_thread.is_some() { "This thread has no changes to commit" } else { "Nothing to commit" }),
            Err(why) => self.toast_as(Tone::Bad, format!("Could not read the changes: {}", crate::github::one_line(why, 200))),
        }
        self.changes = Some(read);
    }

    pub(super) fn finish_ship(&mut self, result: Result<String, String>, told: bool) {
        let Some(run) = self.shipping.take() else { return };
        let here = run.owner == notes_id(&self.git_project, &self.git_thread);
        let watched = here && self.show_changes && !self.page_open() && self.editor.tab == RightTab::Changes;
        if here && run.committed() {
            self.side_committed(run.rest);
            (self.review.outdated, self.review.shipped) = (true, true);
        }
        if here && run.progress.pushed.load(Ordering::Acquire) {
            self.side_pushed();
        }
        self.refresh_side();
        let unhooked = run.progress.unhooked.load(Ordering::Acquire);
        match result {
            Ok(made) => {
                let text = said(run.way, &made);
                let opened = run.way == Way::Pull && here && !run.rest;
                if opened {
                    self.shipped = Some(Shipped { owner: run.owner, made });
                }
                match (opened && watched, unhooked) {
                    (true, true) => self.toast(UNHOOKED),
                    (true, false) => {}
                    (false, true) => self.toast_as(Tone::Good, format!("{text}. {UNHOOKED}")),
                    (false, false) => self.toast_as(Tone::Good, text),
                }
            }
            Err(why) => {
                let why = format!("{}{why}", run.progress.done());
                if !watched && !told {
                    self.toast_as(Tone::Bad, crate::github::one_line(&why, 200));
                }
                self.git_note = Some((run.owner, Err(why)));
            }
        }
    }

    fn ship_step(&self, owner: egui::Id) -> Option<&'static str> {
        let run = self.shipping.as_ref().filter(|run| run.owner == owner)?;
        Some(*run.progress.step.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(super) fn ship_row(&mut self, ui: &mut Ui) {
        let owner = notes_id(&self.git_project, &self.git_thread);
        if let Some(step) = self.ship_step(owner).or(self.ship_asked.as_ref().map(|_| "Reading the changes…")) {
            return card_row(ui, |ui| step_row(ui, step, HEIGHT));
        }
        let Some((place, dir)) = self.branch_place().zip(self.git_project.clone()) else { return };
        let pr = self.branch_pr();
        let open = pr.as_ref().filter(|pr| pr.state == "OPEN");
        let commits = place.dirty;
        let way = first_way(ui.data(|d| d.get_temp::<Way>(owner.with("ship-way"))), commits, Some(&place), open);
        let opened = place.unpushed == 0 && self.shipped.as_ref().is_some_and(|done| done.owner == owner);
        let shipped = opened || pr.as_ref().is_some_and(|pr| pr.state == "OPEN" || place.unpushed == 0 || place.tip == pr.head);
        if !commits && (!way.waits(&place) || way == Way::Pull && shipped) {
            return;
        }
        let off = if self.draft_job.as_ref().is_some_and(|(of, pull, _)| *of == owner && !*pull) {
            Some("Waiting for the message")
        } else if self.git_job.is_some() || self.review.busy() {
            Some("Waiting for Git")
        } else if self.folder_busy(&dir) {
            Some("Waiting for the agent to finish")
        } else {
            (commits && self.commit_msg.trim().is_empty() && self.drafter().is_none()).then_some("Write a commit message in Changes first")
        };
        let repo = self.picked_repo(&self.core.lock()).map(|repo| repo.name.clone());
        let words = way.label(commits);
        let label = repo.map_or_else(|| words.to_string(), |repo| format!("{words} · {repo}"));
        let split = Split { owner, way, commits, label: &label, tip: &label, off, idle: off.is_none(), quiet: true, acts: true, place: Some(&place), open };
        let (pressed, [main, caret]) = card_row(ui, |ui| split_button(ui, &split, |_| {}));
        self.hot.insert("card-ship", main);
        self.hot.insert("card-ship-more", caret);
        if let Some(pressed) = pressed {
            self.ship_asked = Some((if let Pressed::Picked(other) = pressed { other } else { way }, place.branch.clone()));
            (self.changes_job, self.changes_at) = (None, None);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn ship_footer(&mut self, ui: &mut Ui, view: &ChangeView, quiet: bool) {
        let owner = notes_id(&self.git_project, &self.git_thread);
        if let Some(step) = self.ship_step(owner) {
            return step_row(ui, step, HEIGHT * 2.0 + 8.0);
        }
        let staged = view.staged.len();
        let commits = staged > 0 || !view.committable.is_empty();
        let open = self.branch_pr().filter(|pr| pr.state == "OPEN");
        let place = self.branch_place();
        if commits && !(self.review.outdated && self.review.shipped) {
            self.shipped = None;
        } else if self.outcome(ui, owner, open.as_ref(), place.as_ref()) {
            return;
        }
        self.commit_field(ui, owner, view);
        let picked = owner.with("ship-way");
        let way = first_way(ui.data(|d| d.get_temp::<Way>(picked)), commits, place.as_ref(), open.as_ref());
        let writing = self.draft_job.as_ref().is_some_and(|(of, pull, _)| *of == owner && !*pull);
        let idle = !writing && self.git_job.is_none() && !self.review.busy() && !self.review.outdated && self.git_project.is_some();
        let worth = commits || place.as_ref().is_some_and(|place| way.waits(place));
        let words = !commits || !self.commit_msg.trim().is_empty() || self.drafter().is_some();
        let label = if staged > 0 { format!("{} · {staged}", way.label(commits)) } else { way.label(commits).to_string() };
        let tip = if staged > 0 { format!("Only what is staged: {staged} file{}", if staged == 1 { "" } else { "s" }) } else if commits { "Every file listed here".into() } else { way.label(false).into() };
        let off = if writing {
            Some("Waiting for the message")
        } else if !idle {
            Some("Waiting for Git")
        } else if !worth {
            Some("Nothing to commit")
        } else {
            (!words).then_some("Write a commit message first")
        };
        let split = Split { owner, way, commits, label: &label, tip: &tip, off, idle, quiet, acts: false, place: place.as_ref(), open: open.as_ref() };
        let mut own_words = false;
        let (pressed, [main, caret]) = split_button(ui, &split, |ui| {
            ui.separator();
            let why = Way::Pull.why_not(place.as_ref(), open.as_ref());
            let item = ui.add_enabled_ui(why.is_none(), |ui| menu_item(ui, icon::PENCIL_SIMPLE, "Write the PR yourself", "", p().text)).inner;
            if item.on_disabled_hover_text(why.unwrap_or_default()).clicked() {
                own_words = true;
                ui.close();
            }
        });
        self.hot.insert("commit", main);
        self.hot.insert("commit-more", caret);
        match pressed {
            Some(Pressed::Main) => self.ship(ui.ctx(), view, way),
            Some(Pressed::Picked(other)) => {
                ui.data_mut(|d| d.insert_temp(picked, other));
            }
            None => {}
        }
        if own_words && let Some(cwd) = self.git_project.clone() {
            let base = spawn_job(ui.ctx(), move || crate::git::base_branch(&cwd));
            self.pr_forms.insert(owner, PrForm::reading(base));
            self.start_draft(ui.ctx(), owner, None);
        }
    }

    fn outcome(&mut self, ui: &mut Ui, owner: egui::Id, open: Option<&Pr>, place: Option<&Place>) -> bool {
        if place.is_some_and(|place| place.unpushed > 0) {
            self.shipped = None;
            return false;
        }
        let shipped = self.shipped.as_ref().filter(|done| done.owner == owner);
        let (glyph, text, url) = match (shipped, open) {
            (_, Some(pr)) => (icon::GIT_PULL_REQUEST, format!("#{} {}", pr.number, pr.title), Some(pr.url.clone())),
            (Some(Shipped { made, .. }), None) => (icon::GIT_PULL_REQUEST, said(Way::Pull, made), pull_url(made).map(String::from)),
            _ => return false,
        };
        let mut show = false;
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), HEIGHT), Layout::right_to_left(Align::Center), |ui| {
            if url.is_some() {
                let button = ui.add(secondary_button("Open"));
                self.hot.insert("shipped-open", button.rect);
                show = button.clicked();
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(ico(glyph).size(16.0).color(p().good));
                ui.add(egui::Label::new(RichText::new(&text).color(p().text)).truncate());
            });
        });
        if show && let Some(url) = url {
            self.act_on_pull(url, PullAct::Open);
        }
        true
    }
}

fn said(way: Way, made: &str) -> String {
    match way {
        Way::Commit => "Committed on this Mac".into(),
        Way::Push => format!("Pushed to {made}"),
        Way::Pull => match pull_url(made).and_then(|url| url.rsplit('/').next()) {
            Some(number) => format!("Opened #{number}"),
            None => "Opened the pull request".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(branch: &str) -> Place {
        Place { branch: branch.into(), base: Some("main".into()), remote: true, github: true, borrowed: false, unpushed: 0, tip: String::new(), own: 1, dirty: false }
    }

    #[test]
    fn the_button_offers_the_furthest_step_that_is_safe_here() {
        let open = Pr { number: 12, state: "OPEN".into(), ..Default::default() };
        let fork = Pr { fork: true, ..open.clone() };
        let branch = at("fix");
        for (picked, commits, place, pr, way) in [
            (None, true, Some(at("fix")), None, Way::Pull),
            (None, true, Some(at("fix")), Some(&open), Way::Push),
            (Some(Way::Commit), true, Some(at("fix")), None, Way::Commit),
            (Some(Way::Pull), true, Some(at("fix")), Some(&open), Way::Push),
            (None, true, Some(at("main")), None, Way::Commit),
            (Some(Way::Pull), true, Some(at("main")), None, Way::Commit),
            (Some(Way::Push), true, Some(at("main")), None, Way::Push),
            (None, true, Some(Place { remote: false, ..at("fix") }), None, Way::Commit),
            (None, true, Some(at("@abc1234")), None, Way::Commit),
            (None, true, Some(Place { github: false, ..at("fix") }), None, Way::Commit),
            (Some(Way::Pull), true, Some(Place { base: None, ..at("develop") }), None, Way::Commit),
            (None, true, Some(at("leo/pr-42")), None, Way::Commit),
            (Some(Way::Push), true, Some(Place { borrowed: true, ..at("fix") }), Some(&fork), Way::Commit),
            (Some(Way::Push), true, Some(at("fix")), Some(&fork), Way::Push),
            (None, true, None, None, Way::Commit),
            (None, false, Some(at("fix")), None, Way::Pull),
            (None, false, Some(Place { unpushed: 2, ..at("main") }), None, Way::Push),
            (None, false, Some(Place { github: false, unpushed: 2, ..at("fix") }), None, Way::Push),
            (None, true, Some(Place { unpushed: 2, ..at("main") }), None, Way::Commit),
            (Some(Way::Commit), false, Some(Place { unpushed: 1, ..at("fix") }), Some(&open), Way::Push),
            (Some(Way::Push), false, Some(at("fix")), None, Way::Pull),
            (Some(Way::Push), false, Some(at("fix")), Some(&open), Way::Commit),
        ] {
            assert_eq!(first_way(picked, commits, place.as_ref(), pr), way, "{picked:?} {commits} {place:?}");
        }
        assert!(Way::Pull.why_not(Some(&branch), Some(&open)).unwrap().contains("#12"));
        assert!(Way::Pull.why_not(Some(&at("main")), None).unwrap().contains("main"));
    }

    #[test]
    fn the_overview_button_commits_and_pushes_from_the_card() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let (repo, origin) = (dir.0.join("repo"), dir.0.join("origin.git"));
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?} {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(&["init", "-q", "--template=", "-b", "main"]);
        for (key, value) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgSign", "false"), ("core.hooksPath", "/dev/null")] {
            run(&["config", "--local", key, value]);
        }
        run(&["commit", "-qm", "init", "--allow-empty"]);
        run(&["init", "-q", "--bare", "--template=", origin.to_str().unwrap()]);
        run(&["remote", "add", "origin", origin.to_str().unwrap()]);
        run(&["push", "-q", "origin", "main"]);
        run(&["switch", "-qc", "fix"]);
        std::fs::write(repo.join("a.txt"), "one").unwrap();

        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let project = core.open_project(repo.to_str().unwrap());
        app.project = Some(project.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(super::super::details::CARD_WIDTH, 700.0));
        let clock = std::cell::Cell::new(0.0);
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            app.hot.clear();
            clock.set(clock.get() + 0.5);
            let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(clock.get()), events, ..Default::default() }, |ui| {
                app.update_git(&ctx);
                app.overview_content(ui, false);
            });
            out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0)) } else { None }).collect::<Vec<_>>()
        };
        let settle = |app: &mut App| {
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                let words = frame(app, vec![]);
                if app.branch_place().is_some() && app.ship_asked.is_none() && app.shipping.is_none() && app.git_job.is_none() {
                    return words;
                }
                assert!(Instant::now() < until, "git never settled");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let dirty = |app: &mut App| {
            let until = Instant::now() + Duration::from_secs(20);
            while !app.branch_place().is_some_and(|place| place.dirty) {
                assert!(Instant::now() < until, "the change never showed");
                frame(app, vec![]);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let click = |app: &mut App, pos: egui::Pos2| {
            let press = |pressed| egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: Default::default() };
            for event in [egui::Event::PointerMoved(pos), press(true), press(false)] {
                frame(app, vec![event]);
            }
        };
        let says = |words: &[(String, egui::Pos2)], text: &str| words.iter().find(|(word, _)| word.contains(text)).map(|(_, at)| *at);

        let words = settle(&mut app);
        assert!(says(&words, "Commit").is_some(), "{words:?}");
        assert!(["card-ship", "card-ship-more"].iter().all(|key| screen.contains_rect(app.hot[key])));
        app.commit_msg = "Add a".into();
        let pos = app.hot["card-ship"].center();
        click(&mut app, pos);
        let words = settle(&mut app);
        assert_eq!((run(&["log", "-1", "--format=%s"]), run(&["status", "--porcelain"])), ("Add a".into(), String::new()));
        assert!(run(&["ls-remote", "origin", "fix"]).is_empty(), "Commit never pushes");
        assert_eq!(app.toasts.last().unwrap().text, "Committed on this Mac");
        assert!(says(&words, "Push").is_some() && says(&words, "Commit").is_none(), "{words:?}");

        std::fs::write(repo.join("a.txt"), "two").unwrap();
        app.refresh_side();
        dirty(&mut app);
        app.commit_msg = "Change a".into();
        settle(&mut app);
        let pos = app.hot["card-ship-more"].center();
        click(&mut app, pos);
        let words = frame(&mut app, vec![]);
        click(&mut app, says(&words, "Commit & push").expect("the menu is open"));
        settle(&mut app);
        assert_eq!(run(&["log", "-1", "--format=%s"]), "Change a");
        assert!(run(&["ls-remote", "origin", "fix"]).starts_with(&run(&["rev-parse", "HEAD"])));
        assert!(!app.hot.contains_key("card-ship"), "nothing is left to do");

        std::fs::write(repo.join("a.txt"), "staged").unwrap();
        run(&["add", "a.txt"]);
        app.refresh_side();
        dirty(&mut app);
        app.commit_msg = "Staged".into();
        settle(&mut app);
        assert!(!app.show_changes);
        let pos = app.hot["card-ship"].center();
        click(&mut app, pos);
        settle(&mut app);
        assert!(app.show_changes && app.editor.tab == RightTab::Changes, "staged files are shown before they are committed");
        assert_eq!(run(&["log", "-1", "--format=%s"]), "Change a");
        (app.show_changes, app.commit_msg) = (false, String::new());
        run(&["reset", "-q"]);

        run(&["switch", "-qc", "other"]);
        app.ship_asked = Some((Way::Commit, "fix".into()));
        (app.changes_job, app.changes_at) = (None, None);
        app.refresh_side();
        let until = Instant::now() + Duration::from_secs(20);
        while app.ship_asked.is_some() || app.branch_place().is_none_or(|place| place.branch != "other") {
            assert!(Instant::now() < until, "the read never finished");
            frame(&mut app, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(run(&["log", "-1", "--format=%s"]), "Change a", "a press never follows the folder to another branch");
        run(&["switch", "-q", "fix"]);
        app.refresh_side();
        let until = Instant::now() + Duration::from_secs(20);
        while app.branch_place().is_none_or(|place| place.branch != "fix") {
            assert!(Instant::now() < until, "the branch never came back");
            frame(&mut app, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }

        let thread = core.new_thread(&project, Provider::Claude, "default", None);
        std::fs::write(repo.join("a.txt"), "not from the thread").unwrap();
        app.open_thread(project, thread.clone());
        app.refresh_side();
        dirty(&mut app);
        core.edit(&thread, |t| t.status = crate::state::Status::Running);
        settle(&mut app);
        let pos = app.hot["card-ship"].center();
        click(&mut app, pos);
        assert!(app.ship_asked.is_none(), "it waits for the agent");
        core.edit(&thread, |t| t.status = crate::state::Status::Idle);
        settle(&mut app);
        let pos = app.hot["card-ship"].center();
        click(&mut app, pos);
        settle(&mut app);
        assert_eq!(app.toasts.last().unwrap().text, "This thread has no changes to commit");
        assert_eq!(run(&["log", "-1", "--format=%s"]), "Change a");
    }

    #[test]
    fn one_press_commits_and_pushes_and_says_how_far_it_got() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let (repo, origin) = (dir.0.join("repo"), dir.0.join("origin.git"));
        std::fs::create_dir_all(&repo).unwrap();
        let cwd = repo.to_str().unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?} {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(&["init", "-q", "--template=", "-b", "main"]);
        for (key, value) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgSign", "false"), ("core.hooksPath", "/dev/null")] {
            run(&["config", "--local", key, value]);
        }
        run(&["commit", "-qm", "init", "--allow-empty"]);
        run(&["init", "-q", "--bare", "--template=", origin.to_str().unwrap()]);
        run(&["remote", "add", "origin", origin.to_str().unwrap()]);
        run(&["push", "-q", "origin", "main"]);
        run(&["switch", "-qc", "fix"]);
        let progress = Progress::default();
        let committed = || progress.committed.load(Ordering::Acquire);
        let go = |load, way| {
            progress.committed.store(false, Ordering::Release);
            carry_out(&core, (None, "", None), cwd, None, load, way, &progress)
        };
        let load = |message: &str| {
            std::fs::write(repo.join("a.txt"), message).unwrap();
            let seen = crate::git::seen(cwd, "a.txt", None);
            Some(Load { message: message.into(), root: cwd.into(), paths: vec!["a.txt".into()], seen: vec![("a.txt".into(), None, seen)], index: None, diff: String::new() })
        };
        assert!(go(load(""), Way::Push).unwrap_err().contains("message"));
        assert_eq!((run(&["log", "-1", "--format=%s"]), committed()), ("init".into(), false));

        assert!(go(load("one"), Way::Commit).unwrap().ends_with("one"));
        assert_eq!(crate::git::place(cwd), Place { branch: "fix".into(), base: Some("main".into()), remote: true, github: false, borrowed: false, unpushed: 1, tip: run(&["rev-parse", "HEAD"]), own: 1, dirty: false });
        assert!(run(&["ls-remote", "origin", "fix"]).is_empty(), "Commit never pushes");

        assert_eq!(go(load("two"), Way::Push), Ok("fix".into()));
        assert!(run(&["ls-remote", "origin", "fix"]).starts_with(&run(&["rev-parse", "HEAD"])));
        assert_eq!(crate::git::place(cwd).unpushed, 0);

        run(&["remote", "set-url", "origin", dir.0.join("gone.git").to_str().unwrap()]);
        assert!(go(load("three"), Way::Push).is_err());
        assert!(committed() && run(&["log", "-1", "--format=%s"]) == "three", "a failed push keeps the commit");

        run(&["switch", "-q", "main"]);
        let before = run(&["rev-parse", "HEAD"]);
        assert!(go(load("four"), Way::Pull).unwrap_err().contains("own branch"));
        assert_eq!(run(&["rev-parse", "HEAD"]), before, "nothing is committed when a pull request cannot follow");
        let old = load("four");
        std::fs::write(repo.join("a.txt"), "edited since").unwrap();
        assert!(go(old, Way::Commit).unwrap_err().contains("changed after you last saw them"));
        assert_eq!(run(&["rev-parse", "HEAD"]), before);
        let moved = carry_out(&core, (None, "", None), cwd, Some("fix"), load("five"), Way::Push, &progress).unwrap_err();
        assert!(moved.contains("from fix to main") && run(&["rev-parse", "HEAD"]) == before, "{moved}");

        run(&["remote", "set-url", "origin", origin.to_str().unwrap()]);
        run(&["switch", "-qfc", "leo/pr-7"]);
        assert!(go(None, Way::Push).unwrap_err().contains("fork") && run(&["ls-remote", "origin", "leo/pr-7"]).is_empty());

        run(&["switch", "-qf", "fix"]);
        let hooks = repo.join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        for name in ["pre-push", "pre-commit"] {
            std::fs::write(hooks.join(name), format!("#!/bin/sh\ntouch '{}'\n", dir.0.join(name).display())).unwrap();
            std::fs::set_permissions(hooks.join(name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        run(&["add", "hooks"]);
        run(&["commit", "-qm", "hooks"]);
        run(&["config", "--local", "core.hooksPath", "hooks"]);
        let project = core.open_project(cwd);
        let id = core.new_thread(&project, Provider::Claude, "default", None);
        let fix = |from: Option<&str>| core.edit(&id, |t| t.harness.pull.fixing = Some(crate::state::Fixing { turn: 1, from: from.map(String::from), ..Default::default() }));
        let ran = || ["pre-push", "pre-commit"].map(|name| std::fs::remove_file(dir.0.join(name)).is_ok());
        let unhooked = || progress.unhooked.swap(false, Ordering::AcqRel);
        fix(Some("abc"));
        assert!(go(load("six"), Way::Push).unwrap_err().contains("fix is still being made"));
        core.edit(&id, |t| t.worktree_pending = true);
        go(load("its own copy"), Way::Push).unwrap();
        assert_eq!((ran(), unhooked()), ([true, true], false), "a fix that gets its own copy holds up nothing here");
        core.edit(&id, |t| t.worktree_pending = false);
        fix(None);
        core.mark_fix(&id);
        core.edit(&id, |t| t.harness = Default::default());
        go(load("seven"), Way::Commit).unwrap();
        assert_eq!((ran(), unhooked()), ([false, false], true), "hooks a fix could have written stay off, and the person is told");
        run(&["config", "--local", "hook.own.command", &format!("touch '{}'", dir.0.join("pre-commit").display())]);
        run(&["config", "--local", "hook.own.event", "pre-commit"]);
        go(load("eight"), Way::Push).unwrap();
        assert_eq!((ran(), unhooked()), ([false, false], true), "a hook set in Git's config stays off too");
        run(&["config", "--local", "--remove-section", "hook.own"]);
        go(load("read"), Way::Push).unwrap();
        assert_eq!((ran(), unhooked()), ([true, true], false), "once the person has pushed it all, the project's hooks are back");
        let pushed = run(&["rev-parse", "HEAD"]);
        core.edit(&id, |t| t.harness.pull.made = Some(crate::state::Made { commit: pushed, ..Default::default() }));
        go(load("nine"), Way::Push).unwrap();
        assert_eq!((ran(), unhooked(), core.lock().thread(&id).unwrap().harness.pull.made.clone()), ([true, true], false, None), "a fix pushed any other way stops waiting");

        run(&["switch", "-qC", "leo/pr-7"]);
        go(load("ten"), Way::Commit).unwrap();
        assert_eq!((ran(), unhooked()), ([false, false], true), "a fork brings its own hooks, which never run");
    }

    #[test]
    fn a_project_inside_a_larger_repo_commits_the_files_it_shows() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let sub = dir.0.join("repo/app");
        std::fs::create_dir_all(sub.join("app")).unwrap();
        let cwd = sub.to_str().unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(&sub).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?} {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(&["init", "-q", "--template=", "-b", "main", ".."]);
        for (key, value) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgSign", "false")] {
            run(&["config", "--local", key, value]);
        }
        run(&["commit", "-qm", "init", "--allow-empty"]);
        for file in ["a.txt", "app/a.txt"] {
            std::fs::write(sub.join(file), file).unwrap();
        }
        let view = crate::git::review_view(cwd, None).unwrap();
        let path = "app/a.txt".to_string();
        let seen = view.files.iter().find(|f| f.path == path).unwrap().seen.clone();
        let load = Load { message: "one".into(), root: view.root.clone(), paths: vec![path.clone()], seen: vec![(path, None, seen)], index: None, diff: String::new() };
        carry_out(&core, (None, "", None), cwd, None, Some(load), Way::Commit, &Progress::default()).unwrap();
        assert_eq!(run(&["show", "--format=", "--name-only", "HEAD"]), "app/a.txt");
        assert_eq!(run(&["show", "HEAD:app/a.txt"]), "a.txt", "the file beside it with the same ending stays out");
    }

    #[test]
    fn what_was_done_is_said_in_plain_words() {
        assert_eq!(said(Way::Pull, "Creating…\nhttps://github.com/team/repo/pull/399\n"), "Opened #399");
        assert_eq!(said(Way::Push, "fix"), "Pushed to fix");
        assert_eq!(said(Way::Pull, ""), "Opened the pull request");
    }
}

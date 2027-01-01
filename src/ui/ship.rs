use super::changes::{PrForm, notes_id};
use super::pr_helper::{PullAct, spin};
use super::*;
use crate::git::{ChangeView, Place, Pr};
use std::sync::atomic::{AtomicBool, Ordering};

const HEIGHT: f32 = 34.0;
const STEADY: f64 = 0.4;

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
            (Way::Push, true) => "Commit and push",
            (Way::Pull, true) => "Commit and open PR",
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

    fn why_not(self, place: Option<&Place>, open: Option<&Pr>) -> Option<String> {
        let Some(place) = place.filter(|_| self != Way::Commit) else { return (self != Way::Commit).then(|| "Checking this branch".into()) };
        if !place.remote {
            Some("This folder has no GitHub remote".into())
        } else if place.branch.starts_with('@') {
            Some("This folder is not on a branch".into())
        } else if self == Way::Push {
            None
        } else if let Some(pr) = open {
            Some(format!("Pull request #{} is open", pr.number))
        } else {
            (place.base.as_deref() == Some(&place.branch)).then(|| format!("A pull request needs its own branch. This folder is on {}.", place.branch))
        }
    }
}

fn first_way(picked: Option<Way>, commits: bool, place: Option<&Place>, open: Option<&Pr>) -> Way {
    let can = |way: &Way| way.why_not(place, open).is_none() && (commits || *way != Way::Commit);
    let own_branch = place.is_some_and(|place| place.base.as_deref() != Some(&place.branch));
    picked
        .filter(can)
        .or_else(|| [Way::Pull, Way::Push].into_iter().filter(|_| own_branch).find(can))
        .unwrap_or(Way::Commit)
}

pub(super) struct Run {
    owner: egui::Id,
    step: Arc<Mutex<&'static str>>,
    committed: Arc<AtomicBool>,
    way: Way,
    rest: bool,
}

impl Run {
    pub(super) fn committed(&self) -> bool {
        self.committed.load(Ordering::Acquire)
    }
}

pub(super) struct Shipped {
    owner: egui::Id,
    way: Way,
    made: String,
}

struct Load {
    message: String,
    paths: Vec<String>,
    staged: Option<(String, String)>,
    diff: String,
}

fn carry_out(core: &Core, by: Option<Provider>, cwd: &str, load: Option<Load>, way: Way, step: &Mutex<&'static str>, committed: &AtomicBool) -> Result<String, String> {
    let say = |text| *step.lock().unwrap_or_else(|e| e.into_inner()) = text;
    let place = crate::git::place(cwd);
    if let Some(why) = way.why_not(Some(&place), None) {
        return Err(why);
    }
    let mut made = String::new();
    if let Some(load) = load {
        let mut message = load.message;
        if message.trim().is_empty() {
            say("Writing the message…");
            let by = by.ok_or("Write a commit message first")?;
            message = crate::draft::commit(core, by, &load.diff).map_err(|_| format!("{} could not write a commit message. Write one and try again.", by.short_label()))?;
        }
        say("Committing…");
        made = match &load.staged {
            Some((root, shown)) => crate::git::commit_staged(root, &message, shown)?,
            None => crate::git::commit(cwd, &message, &load.paths)?,
        };
        committed.store(true, Ordering::Release);
    }
    if way == Way::Commit {
        return Ok(made);
    }
    say("Pushing…");
    crate::git::push_head(cwd)?;
    if way == Way::Push {
        return Ok(place.branch);
    }
    say("Writing the description…");
    let (title, body) = by
        .and_then(|by| crate::draft::pull(core, by, cwd).ok())
        .or_else(|| crate::git::last_subject(cwd).map(|title| (title, String::new())))
        .ok_or("This branch has no commits yet")?;
    say("Opening the pull request…");
    crate::git::open_pr(cwd, &title, &body, crate::git::base_branch(cwd).as_deref())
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
            paths: view.committable.clone(),
            staged: staged.then(|| (view.root.clone(), view.index.clone())),
            diff: if staged { crate::draft::diff_text(view.staged.iter()) } else { crate::draft::diff_text(view.files.iter().filter(|f| view.committable.contains(&f.path))) },
        });
        let first = if load.is_some() { "Committing…" } else { "Pushing…" };
        let run = Run { owner, step: Arc::new(Mutex::new(first)), committed: Arc::default(), way, rest: staged && !view.files.is_empty() };
        let (core, by, step, committed) = (self.core.clone(), self.drafter(), run.step.clone(), run.committed.clone());
        (self.git_note, self.changes_at, self.shipped, self.draft_error) = (None, None, None, None);
        let (path, message) = (cwd.clone(), load.as_ref().map(|load| load.message.clone()));
        self.shipping = Some(run);
        self.git_job = Some((path, owner, message, spawn_job(ctx, move || carry_out(&core, by, &cwd, load, way, &step, &committed))));
    }

    pub(super) fn finish_ship(&mut self, result: Result<String, String>) {
        let Some(run) = self.shipping.take() else { return };
        self.refresh_side();
        match result {
            Ok(made) if run.rest || run.owner != notes_id(&self.git_project, &self.git_thread) => self.toast_as(Tone::Good, said(run.way, &made)),
            Ok(made) => self.shipped = Some(Shipped { owner: run.owner, way: run.way, made }),
            Err(why) => {
                let done = if run.committed() { "Committed on this Mac. " } else { "" };
                self.git_note = Some((run.owner, Err(format!("{done}{why}"))));
            }
        }
    }

    pub(super) fn ship_footer(&mut self, ui: &mut Ui, view: &ChangeView, quiet: bool) {
        let owner = notes_id(&self.git_project, &self.git_thread);
        if let Some(run) = self.shipping.as_ref().filter(|run| run.owner == owner) {
            let step = *run.step.lock().unwrap_or_else(|e| e.into_inner());
            ui.ctx().request_repaint_after(Duration::from_millis(200));
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), HEIGHT * 2.0 + 8.0), Layout::left_to_right(Align::Center), |ui| {
                spin(ui, 14.0, p().running);
                ui.label(RichText::new(step).color(p().running));
            });
            return;
        }
        let staged = view.staged.len();
        let commits = staged > 0 || !view.committable.is_empty();
        let open = self.branch_pr().filter(|pr| pr.state == "OPEN");
        let place = self.branch_place();
        if commits {
            self.shipped = None;
        } else if self.outcome(ui, owner, open.as_ref(), place.as_ref()) {
            return;
        }
        self.commit_field(ui, owner, view);
        let picked = owner.with("ship-way");
        let way = first_way(ui.data(|d| d.get_temp::<Way>(picked)), commits, place.as_ref(), open.as_ref());
        let changed = egui::Id::new("ship-changed");
        let now = ui.input(|i| i.time);
        let steady = ui.data_mut(|d| {
            let last = d.get_temp_mut_or_insert_with(changed, || (owner, way, f64::MIN));
            if (last.0, last.1) != (owner, way) {
                *last = (owner, way, if last.0 == owner { now } else { f64::MIN });
            }
            now - last.2 >= STEADY
        });
        let idle = self.git_job.is_none() && !self.review.busy() && !self.review.outdated && self.git_project.is_some();
        let worth = commits || way != Way::Commit && place.as_ref().is_some_and(|place| if way == Way::Push { place.unpushed > 0 } else { place.own > 0 });
        let words = !commits || !self.commit_msg.trim().is_empty() || self.drafter().is_some();
        let label = if staged > 0 { format!("{} · {staged}", way.label(commits)) } else { way.label(commits).to_string() };
        let (fill, ink) = if quiet { (p().tint, p().text) } else { (p().accent, p().on_accent) };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            let on = idle && worth && words;
            let (fill, ink) = if on { (fill, ink) } else { (p().tint, p().muted) };
            let radius = |left: bool| if left { CornerRadius { nw: 9, sw: 9, ne: 0, se: 0 } } else { CornerRadius { nw: 0, sw: 0, ne: 9, se: 9 } };
            let button = egui::Button::new((ico(way.glyph()).size(15.0).color(ink), RichText::new(label.as_str()).font(medium(13.0)).color(ink)))
                .fill(fill)
                .stroke(Stroke::NONE)
                .corner_radius(radius(true))
                .truncate()
                .min_size(egui::vec2(ui.available_width() - 33.0, HEIGHT));
            let main = ui
                .add_enabled(on, button)
                .on_hover_text(if staged > 0 { format!("Only what is staged: {staged} file{}", if staged == 1 { "" } else { "s" }) } else if commits { "Every file listed here".into() } else { way.label(false).into() })
                .on_disabled_hover_text(if !idle {
                    "Waiting for Git"
                } else if !worth {
                    "Nothing to commit"
                } else {
                    "Write a commit message first"
                });
            self.hot.insert("commit", main.rect);
            if main.clicked() && steady {
                self.ship(ui.ctx(), view, way);
            }
            let caret = egui::Button::new(ico(icon::CARET_DOWN).size(12.0).color(ink))
                .fill(fill)
                .stroke(Stroke::NONE)
                .corner_radius(radius(false))
                .min_size(egui::vec2(32.0, HEIGHT));
            let caret = ui.add_enabled(idle, caret);
            caret.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, idle, "More ways to commit"));
            self.hot.insert("commit-more", caret.rect);
            let mut own_words = false;
            egui::Popup::menu(&caret).show(|ui| {
                menu_list(ui);
                for other in [Way::Commit, Way::Push, Way::Pull] {
                    let why = other.why_not(place.as_ref(), open.as_ref()).or_else(|| (!commits && other == Way::Commit).then(|| "Nothing to commit".into()));
                    let item = ui.add_enabled_ui(why.is_none(), |ui| menu_item(ui, other.glyph(), other.label(commits), "", p().text)).inner;
                    if other == way {
                        ui.painter().text(item.rect.right_center() - egui::vec2(9.0, 0.0), egui::Align2::RIGHT_CENTER, icon::CHECK, icon_font(14.0), p().muted);
                    }
                    if item.on_disabled_hover_text(why.unwrap_or_default()).clicked() {
                        ui.data_mut(|d| d.insert_temp(picked, other));
                        ui.close();
                    }
                }
                ui.separator();
                let why = Way::Pull.why_not(place.as_ref(), open.as_ref());
                let item = ui.add_enabled_ui(why.is_none(), |ui| menu_item(ui, icon::PENCIL_SIMPLE, "Write the PR yourself", "", p().text)).inner;
                if item.on_disabled_hover_text(why.unwrap_or_default()).clicked() {
                    own_words = true;
                    ui.close();
                }
            });
            if own_words && let Some(cwd) = self.git_project.clone() {
                let base = spawn_job(ui.ctx(), move || crate::git::base_branch(&cwd));
                self.pr_forms.insert(owner, PrForm::reading(base));
                self.start_draft(ui.ctx(), owner, None);
            }
        });
    }

    fn outcome(&mut self, ui: &mut Ui, owner: egui::Id, open: Option<&Pr>, place: Option<&Place>) -> bool {
        let shipped = self.shipped.as_ref().filter(|done| done.owner == owner);
        let waiting = place.is_some_and(|place| place.unpushed > 0);
        let (glyph, text, url) = match (shipped, open) {
            (Some(Shipped { way: Way::Pull, made, .. }), None) => (icon::GIT_PULL_REQUEST, said(Way::Pull, made), pull_url(made).map(String::from)),
            (None | Some(Shipped { way: Way::Pull | Way::Push, .. }), Some(pr)) if !waiting || shipped.is_some() => {
                (icon::GIT_PULL_REQUEST, format!("#{} {}", pr.number, pr.title), Some(pr.url.clone()))
            }
            (Some(Shipped { way: Way::Push, made, .. }), None) => (icon::CHECK, said(Way::Push, made), None),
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
        Place { branch: branch.into(), base: Some("main".into()), remote: true, unpushed: 0, own: 1 }
    }

    #[test]
    fn the_button_offers_the_furthest_step_that_is_safe_here() {
        let open = Pr { number: 12, state: "OPEN".into(), ..Default::default() };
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
            (None, true, None, None, Way::Commit),
            (None, false, Some(at("fix")), None, Way::Pull),
            (Some(Way::Commit), false, Some(at("fix")), Some(&open), Way::Push),
        ] {
            assert_eq!(first_way(picked, commits, place.as_ref(), pr), way, "{picked:?} {commits} {place:?}");
        }
        assert!(Way::Pull.why_not(Some(&branch), Some(&open)).unwrap().contains("#12"));
        assert!(Way::Pull.why_not(Some(&at("main")), None).unwrap().contains("main"));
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
        let (step, committed) = (Mutex::new(""), AtomicBool::new(false));
        let go = |load, way| {
            committed.store(false, Ordering::Release);
            carry_out(&core, None, cwd, load, way, &step, &committed)
        };
        let load = |message: &str| {
            std::fs::write(repo.join("a.txt"), message).unwrap();
            Some(Load { message: message.into(), paths: vec!["a.txt".into()], staged: None, diff: String::new() })
        };
        assert!(go(load(""), Way::Push).unwrap_err().contains("message"));
        assert_eq!((run(&["log", "-1", "--format=%s"]), committed.load(Ordering::Acquire)), ("init".into(), false));

        assert!(go(load("one"), Way::Commit).unwrap().ends_with("one"));
        assert_eq!(crate::git::place(cwd), Place { branch: "fix".into(), base: Some("main".into()), remote: true, unpushed: 1, own: 1 });
        assert!(run(&["ls-remote", "origin", "fix"]).is_empty(), "Commit never pushes");

        assert_eq!(go(load("two"), Way::Push), Ok("fix".into()));
        assert!(run(&["ls-remote", "origin", "fix"]).starts_with(&run(&["rev-parse", "HEAD"])));
        assert_eq!(crate::git::place(cwd).unpushed, 0);

        run(&["remote", "set-url", "origin", dir.0.join("gone.git").to_str().unwrap()]);
        assert!(go(load("three"), Way::Push).is_err());
        assert!(committed.load(Ordering::Acquire) && run(&["log", "-1", "--format=%s"]) == "three", "a failed push keeps the commit");

        run(&["switch", "-q", "main"]);
        let before = run(&["rev-parse", "HEAD"]);
        assert!(go(load("four"), Way::Pull).unwrap_err().contains("own branch"));
        assert_eq!(run(&["rev-parse", "HEAD"]), before, "nothing is committed when a pull request cannot follow");
    }

    #[test]
    fn what_was_done_is_said_in_plain_words() {
        assert_eq!(said(Way::Pull, "Creating…\nhttps://github.com/team/repo/pull/399\n"), "Opened #399");
        assert_eq!(said(Way::Push, "fix"), "Pushed to fix");
        assert_eq!(said(Way::Pull, ""), "Opened the pull request");
    }
}

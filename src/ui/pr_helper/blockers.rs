use super::*;
use crate::core::pr_helper::PullEdit;
use crate::state::Made;

const ROW: f32 = 34.0;
const WAIT: Duration = Duration::from_secs(45);
const AGAIN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum PullAct {
    Open,
    Explain,
    Review,
    Fix,
    Merge,
}

pub(super) enum Do {
    Fix(bool, Vec<u64>),
    Push,
    Log(Sub),
    Change(Made),
    Resolve,
    Merge,
    Answer(Action),
    Edit(PullEdit),
}

#[derive(Default)]
pub(super) struct Fixes {
    pub thread: Option<Thread>,
    pub running: bool,
    pub busy: bool,
    pub checks: bool,
    pub comments: Vec<u64>,
    pub made: Option<Made>,
    pub pushing: bool,
}

impl Fixes {
    pub(super) fn read(app: &App, pull: &PullInfo) -> Self {
        let Some(t) = branch_thread(app, pull) else { return Self::default() };
        let run = app.core.pull_run(&t.id);
        let busy = app.core.lock().working(&t.id);
        let watch = t.harness.pull.of(pull.pr.number);
        let running = run.preparing || t.harness.pull.number == pull.pr.number && watch.fixing.is_some() && (busy || t.uncommitted());
        let (checks, comments) = match &watch.fixing {
            _ if run.preparing => run.wants,
            Some(f) if running => (f.checks, f.comments.clone()),
            _ => Default::default(),
        };
        let made = watch.made.filter(|_| !pull.pr.fork && watch.committed == pull.pr.head);
        Self { thread: Some(t), running, busy, checks, comments, made, pushing: run.pushing }
    }

    pub(super) fn who(&self) -> &'static str {
        self.thread.as_ref().map_or("The agent", |t| t.provider.short_label())
    }

    pub(super) fn held(&self) -> Option<&'static str> {
        if self.made.is_some() {
            Some("Push the fix that is ready first")
        } else if self.busy || self.running {
            Some("Waiting for the agent to finish")
        } else {
            None
        }
    }

    pub(super) fn fixed(&self, id: u64) -> bool {
        self.made.as_ref().is_some_and(|m| m.comments.contains(&id))
    }
}

pub(super) fn start_fix(ctx: &egui::Context, app: &mut App, pull: &PullInfo, only: &Pr) {
    match branch_thread(app, pull) {
        Some(t) => {
            let dir = thread_dir(&app.core.lock(), &t);
            app.core.fix_pull(&t.id, &dir, only, true);
        }
        None => app.start_asking(ctx, entry(pull), issues::Ask { pull: only.clone(), request: String::new(), fixing: Some(Box::new(|_| {})) }),
    }
}

pub(super) fn word_button(ui: &mut Ui, label: &str, why_not: Option<&str>) -> bool {
    let ink = if why_not.is_some() { p().faint } else { p().text };
    let button = egui::Button::new(RichText::new(label).size(12.5).color(ink)).frame_when_inactive(false).corner_radius(8).min_size(egui::vec2(0.0, 26.0));
    let response = ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 7.0;
        ui.add_enabled(why_not.is_none(), button)
    }).inner;
    match why_not {
        Some(why) => response.on_disabled_hover_text(why).clicked(),
        None => response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked(),
    }
}

pub(in crate::ui) fn spin(ui: &mut Ui, size: f32, color: Color32) {
    if ui.style().animation_time > 0.0 {
        ui.add(egui::Spinner::new().size(size).color(color));
    } else {
        ui.add_sized([size, size], egui::Label::new(ico(icon::CIRCLE_NOTCH).size(size).color(color)));
    }
}

enum Lead {
    Icon(&'static str, Color32),
    Spin(Color32),
}

fn line(ui: &mut Ui, lead: Lead, title: &str, detail: &str, buttons: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), ROW), Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_height(ROW);
        ui.spacing_mut().item_spacing.x = 2.0;
        buttons(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let ink = match lead {
                Lead::Icon(glyph, color) => {
                    ui.add_sized([16.0, 16.0], egui::Label::new(ico(glyph).size(15.0).color(color)));
                    p().text
                }
                Lead::Spin(color) => {
                    spin(ui, 14.0, color);
                    color
                }
            };
            ui.add(egui::Label::new(RichText::new(title).size(13.0).color(ink)).truncate());
            if !detail.is_empty() {
                ui.add(egui::Label::new(RichText::new(detail).size(12.5).color(p().faint)).truncate());
            }
        });
    });
}

fn top(ui: &mut Ui, mark: Option<(&str, Color32)>, words: &str, buttons: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 40.0), Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_height(40.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        buttons(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some((glyph, color)) = mark {
                ui.label(ico(glyph).size(17.0).color(color));
            }
            ui.add(egui::Label::new(RichText::new(words).font(medium(14.0)).color(p().text)).truncate()).on_hover_text(words);
        });
    });
}

fn names(list: impl IntoIterator<Item = String>) -> String {
    let mut out: Vec<String> = vec![];
    for name in list {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out.join(", ")
}

pub(super) fn people_menu(ui: &mut Ui, pull: &PullInfo) -> Option<String> {
    menu_list(ui);
    let asked = |who: &str| pull.reviewers.iter().any(|r| r.login == who && r.state == "REQUESTED");
    let may = |who: &String| !who.eq_ignore_ascii_case(&pull.author) && !who.eq_ignore_ascii_case(&pull.standing.viewer) && !asked(who);
    let earlier: Vec<&String> = pull.reviewers.iter().map(|r| &r.login).filter(|w| pull.standing.people.contains(w) && may(w)).collect();
    let rest = pull.standing.people.iter().filter(|w| may(w) && !earlier.contains(w));
    let all: Vec<&String> = earlier.iter().copied().chain(rest).collect();
    if all.is_empty() {
        ui.add(egui::Label::new(RichText::new("Nobody else can review this.").size(12.5).color(p().faint)).wrap());
        return None;
    }
    let mut picked = None;
    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        for who in all {
            let response = row_of(ui, 32.0, who, false, 0.0, |ui| {
                person(ui, who, login_face(who).as_deref(), 18.0);
                ui.add(egui::Label::new(RichText::new(who).size(13.0).color(p().text)).truncate().selectable(false));
            });
            if response.clicked() {
                picked = Some(who.clone());
            }
        }
    });
    if picked.is_some() {
        egui::Popup::close_all(ui.ctx());
    }
    picked
}

fn resolve_block(pull: &PullInfo, fixes: &Fixes) -> Option<&'static str> {
    let base = &pull.pr.base;
    let plain = !base.is_empty() && !base.starts_with('-') && base.chars().all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c));
    if pull.pr.fork {
        Some("This pull request comes from a fork, so resolve the conflicts yourself.")
    } else if fixes.made.is_some() || fixes.busy || fixes.running {
        fixes.held()
    } else if !plain {
        Some("The base branch has an unusual name, so resolve the conflicts yourself.")
    } else {
        None
    }
}

impl App {
    pub(in crate::ui) fn act_on_pull(&mut self, url: String, act: PullAct) {
        self.open_pull(url);
        let Some(detail) = &mut self.pull_browser.detail else { return };
        match act {
            PullAct::Open => {}
            PullAct::Explain => detail.command = Some((Action::Explain, String::new())),
            PullAct::Review => detail.command = Some((Action::Review, String::new())),
            PullAct::Fix | PullAct::Merge => detail.pending = Some(act),
        }
    }
}

impl Detail {
    pub(super) fn poll_acts(&mut self, ui: &Ui, app: &mut App, pull: &PullInfo, session: &Mutex<Session>) {
        if self.updating.as_ref().is_some_and(|(head, at)| *head != pull.pr.head || at.elapsed() > WAIT) {
            self.updating = None;
        }
        if self.hurry.is_some_and(|until| Instant::now() < until) {
            ui.ctx().request_repaint_after(AGAIN);
        }
        if let Some(t) = branch_thread(app, pull)
            && let Some(pushed) = app.core.take_pushed(&t.id)
        {
            match pushed {
                Ok(()) => {
                    app.toast_as(Tone::Good, format!("Pushed to {}", github::one_line(&pull.pr.branch, 60)));
                    self.look_again();
                }
                Err(why) => app.toast_as(Tone::Bad, format!("Could not push: {}", github::one_line(&why, 200))),
            }
        }
        let acted = session.lock().unwrap().acted.take();
        let Some((act, result)) = acted else { return };
        if let Err(why) = result {
            app.toast_as(Tone::Bad, github::one_line(&why, 240));
            self.checked = None;
            return;
        }
        let said = match &act {
            PullEdit::Approve(body) | PullEdit::AskChanges(body) => {
                if self.comment == *body {
                    self.comment.clear();
                }
                if matches!(act, PullEdit::Approve(_)) { "Approved on GitHub".to_string() } else { "Asked for changes on GitHub".into() }
            }
            PullEdit::AskReview(who) => format!("Asked {who} for a review"),
            PullEdit::Update => {
                self.updating = Some((pull.pr.head.clone(), Instant::now()));
                String::new()
            }
            PullEdit::Draft(on) => if *on { "Turned into a draft" } else { "Ready for review" }.into(),
            PullEdit::Open(on) => if *on { "Reopened" } else { "Closed the pull request" }.into(),
            PullEdit::Resolve(..) => String::new(),
        };
        if !said.is_empty() {
            app.toast_as(Tone::Good, said);
        }
        app.refresh_side();
        self.look_again();
    }

    pub(super) fn look_again(&mut self) {
        (self.loading, self.checked, self.hurry) = (None, None, Some(Instant::now() + WAIT));
    }

    pub(super) fn reload_every(&self) -> Duration {
        if self.hurry.is_some_and(|until| Instant::now() < until) { AGAIN } else { Duration::from_secs(60) }
    }

    pub(super) fn run_pending(&mut self, ctx: &egui::Context, app: &mut App, pull: &Arc<PullInfo>) {
        let fixes = Fixes::read(app, pull);
        match self.pending.take() {
            Some(PullAct::Fix) => {
                let (checks, comments) = fixable(pull);
                if pull.pr.state != "OPEN" || !checks && comments.is_empty() {
                    app.toast("Nothing to fix here");
                } else if let Some(why) = fixes.held() {
                    app.toast(why);
                } else {
                    start_fix(ctx, app, pull, &pull.pr);
                }
            }
            Some(PullAct::Merge) if pull.pr.can_merge() => self.confirm_merge = Some((pull.pr.number, pull.pr.head.clone())),
            Some(PullAct::Merge) => app.toast_as(Tone::Warn, format!("#{} cannot merge yet", pull.pr.number)),
            _ => {}
        }
    }

    pub(super) fn blockers(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session, start: &mut Option<(Action, String)>) {
        let pr = &pull.pr;
        let fixes = Fixes::read(app, pull);
        let mut act = None;
        let base = github::one_line(&pr.base, 40);
        let posting = state.posting.then_some("Waiting for GitHub");
        match pr.state.as_str() {
            "MERGED" => return top(ui, Some((icon::GIT_MERGE, p().merged)), &format!("Merged into {base}"), |_| {}),
            "CLOSED" => {
                top(ui, Some((icon::X_CIRCLE, p().bad)), "Closed without merging", |ui| {
                    if pull.standing.can_edit && ui.add_enabled(posting.is_none(), secondary_button("Reopen")).clicked() {
                        act = Some(Do::Edit(PullEdit::Open(true)));
                    }
                });
                return self.run(ui, app, target, pull, &fixes, act, start);
            }
            _ => {}
        }
        let viewer = &pull.standing.viewer;
        let reviewing = !pull.mine && !viewer.is_empty();
        if reviewing {
            let mine = pull.reviewers.iter().find(|r| r.login.eq_ignore_ascii_case(viewer)).map(|r| r.state.as_str());
            let author = github::one_line(&pull.author, 40);
            let words = match mine {
                Some("APPROVED") => "You approved this".to_string(),
                Some("CHANGES_REQUESTED") => "You asked for changes".into(),
                Some("REQUESTED") => format!("{author} asked you to review this"),
                _ => format!("{author} wants to merge this"),
            };
            let busy = state.running.is_some() || state.posting;
            top(ui, None, &words, |ui| {
                for action in [Action::Review, Action::Explain] {
                    if ui.add_enabled(!busy, secondary_button(action.label())).clicked() {
                        act = Some(Do::Answer(action));
                    }
                }
            });
        }
        let merging = self.merge_job.is_some();
        let (failed, pending, total) = (pr.count(CheckState::Failed), pr.count(CheckState::Pending), pr.checks.len());
        let open: Vec<&github::Comment> = pr.open_comments(false);
        let ready = pr.can_merge();
        let held = fixes.held();
        let blocked = matches!(pull.merge_state.as_str(), "BEHIND" | "BLOCKED");
        let behind = pull.standing.behind > 0 && blocked || self.updating.is_some();
        let waiting: Vec<String> = pull.reviewers.iter().filter(|r| r.state == "REQUESTED").map(|r| github::one_line(&r.login, 40)).collect();
        let against: Vec<String> = pull.reviewers.iter().filter(|r| r.state == "CHANGES_REQUESTED").map(|r| r.login.clone()).collect();
        let tests = failed + pending > 0;
        let other = !ready && !tests && open.is_empty() && !behind && !pr.draft && !pr.conflicting && !pull.review_needed && !pr.changes_requested;
        let count = [tests, !open.is_empty(), behind, pr.draft, pr.conflicting, pull.review_needed, pr.changes_requested, other].into_iter().filter(|on| *on).count();
        let fix = (failed > 0 && !fixes.checks) || open.iter().any(|c| !fixes.comments.contains(&c.id));

        if merging {
            top(ui, None, "Merging…", |ui| spin(ui, 16.0, p().running));
        } else if ready {
            top(ui, Some((icon::CHECK_CIRCLE, p().good)), "Ready to merge", |ui| {
                let button = if reviewing { secondary_button("Merge") } else { primary_button("Merge") };
                if (pull.standing.can_write || viewer.is_empty()) && ui.add(button).clicked() {
                    act = Some(Do::Merge);
                }
            });
        } else if !reviewing {
            let words = if count == 1 { "1 thing before this can merge".to_string() } else { format!("{count} things before this can merge") };
            top(ui, None, &words, |ui| {
                if fixes.pushing {
                    ui.label(RichText::new("Pushing…").size(13.0).color(p().running));
                } else if let Some(made) = &fixes.made {
                    let n = made.fixes();
                    let label = if n == 1 { "Push 1 fix".to_string() } else { format!("Push {n} fixes") };
                    if ui.add(primary_button(&label)).on_hover_text("Sends the fix to this pull request").clicked() {
                        act = Some(Do::Push);
                    }
                } else if fix {
                    let button = ui.add_enabled(held.is_none(), primary_button("Fix all"));
                    let button = match held {
                        Some(why) => button.on_disabled_hover_text(why),
                        None => button.on_hover_text("An agent fixes the tests and answers the comments. You push the result."),
                    };
                    if button.clicked() {
                        act = Some(Do::Fix(true, open.iter().map(|c| c.id).collect()));
                    }
                }
            });
        }
        if reviewing && (fixes.made.is_some() || fixes.pushing) {
            line(ui, Lead::Icon(icon::CHECK, p().good), "A fix is ready", "", |ui| {
                if word_button(ui, if fixes.pushing { "Pushing…" } else { "Push" }, fixes.pushing.then_some("Pushing")) {
                    act = Some(Do::Push);
                }
            });
        }
        if tests {
            let made = fixes.made.as_ref().filter(|m| m.checks && failed > 0);
            if fixes.checks && failed > 0 {
                line(ui, Lead::Spin(p().running), &format!("{} is fixing the tests", fixes.who()), "", |_| {});
            } else if let Some(made) = made {
                let files = if made.files == 1 { "1 file".to_string() } else { format!("{} files", made.files) };
                line(ui, Lead::Icon(icon::CHECK, p().good), "Test fix ready", &files, |ui| {
                    if word_button(ui, "See change", None) {
                        act = Some(Do::Change(made.clone()));
                    }
                });
            } else if failed > 0 {
                let first = pr.failed().next().cloned();
                line(ui, Lead::Icon(icon::X_CIRCLE, p().bad), "Tests failed", "", |ui| {
                    if word_button(ui, "Fix", held) {
                        act = Some(Do::Fix(true, vec![]));
                    }
                    if let Some(check) = first
                        && word_button(ui, "See log", None)
                    {
                        act = Some(Do::Log(Sub::Check { name: check.name, link: check.link }));
                    }
                    self.checks_button(ui, app, target, pull, Some(format!("{failed} of {total} check{}", if total == 1 { "" } else { "s" })));
                });
            } else {
                line(ui, Lead::Spin(p().orange), "Tests running", "", |ui| self.checks_button(ui, app, target, pull, Some(format!("{} of {total} done", total - pending))));
            }
        }
        if !open.is_empty() {
            let who = names(open.iter().filter_map(|c| c.said.first()).map(|(who, _, _)| github::one_line(who, 40)));
            let some = |ids: &dyn Fn(u64) -> bool| open.iter().any(|c| ids(c.id));
            let made = fixes.made.as_ref().filter(|_| open.iter().all(|c| fixes.fixed(c.id)));
            if some(&|id| fixes.comments.contains(&id)) {
                line(ui, Lead::Spin(p().running), &format!("{} is answering the comments", fixes.who()), "", |_| {});
            } else if let Some(made) = made {
                let words = match open.len() {
                    1 => "Comment fixed",
                    2 => "Both comments fixed",
                    _ => "All comments fixed",
                };
                line(ui, Lead::Icon(icon::CHECK, p().good), words, &who, |ui| {
                    if word_button(ui, "See change", None) {
                        act = Some(Do::Change(made.clone()));
                    }
                });
            } else {
                let (words, label) = match open.len() {
                    1 => ("1 comment open".to_string(), "Fix"),
                    2 => ("2 comments open".into(), "Fix both"),
                    n => (format!("{n} comments open"), "Fix all of them"),
                };
                line(ui, Lead::Icon(icon::CHAT_CIRCLE, p().muted), &words, &who, |ui| {
                    if word_button(ui, label, held) {
                        act = Some(Do::Fix(false, open.iter().map(|c| c.id).collect()));
                    }
                });
            }
        }
        if pr.conflicting {
            let why = resolve_block(pull, &fixes);
            line(ui, Lead::Icon(icon::WARNING, p().warn), &format!("Conflicts with {base}"), "", |ui| {
                if word_button(ui, "Resolve conflicts", why) {
                    act = Some(Do::Resolve);
                }
            });
        } else if self.updating.is_some() || state.acting == Some(PullEdit::Update) {
            line(ui, Lead::Spin(p().running), &format!("Updating from {base}"), "", |_| {});
        } else if behind {
            let n = pull.standing.behind;
            let words = format!("{n} commit{} behind {base}", if n == 1 { "" } else { "s" });
            line(ui, Lead::Icon(icon::GIT_BRANCH, p().muted), &words, "", |ui| {
                if pull.standing.can_update_branch && word_button(ui, "Update", held.or(posting)) {
                    act = Some(Do::Edit(PullEdit::Update));
                }
            });
        }
        if pr.draft {
            line(ui, Lead::Icon(icon::PENCIL_SIMPLE, p().muted), "Still a draft", "", |ui| {
                if pull.standing.can_edit && word_button(ui, "Mark as ready", posting) {
                    act = Some(Do::Edit(PullEdit::Draft(false)));
                }
            });
        }
        if !reviewing && !against.is_empty() && pr.changes_requested {
            let who = names(against.iter().map(|w| github::one_line(w, 40)));
            line(ui, Lead::Icon(icon::WARNING_CIRCLE, p().warn), &format!("{who} asked for changes"), "", |ui| {
                if let [one] = against.as_slice()
                    && pull.standing.can_write
                    && word_button(ui, "Ask again", posting)
                {
                    act = Some(Do::Edit(PullEdit::AskReview(one.clone())));
                }
            });
        } else if !reviewing && pull.review_needed {
            let words = if waiting.is_empty() { "No one has approved".to_string() } else { format!("Waiting for {}", names(waiting)) };
            line(ui, Lead::Icon(icon::USERS, p().muted), &words, "", |ui| {
                if pull.reviewers.iter().any(|r| r.state == "REQUESTED") || !pull.standing.can_write {
                    return;
                }
                let button = egui::Button::new(RichText::new("Ask for a review").size(12.5).color(p().text)).frame_when_inactive(false).corner_radius(8).min_size(egui::vec2(0.0, 26.0));
                let response = ui.add_enabled(posting.is_none(), button);
                egui::Popup::menu(&response).show(|ui| {
                    if let Some(who) = people_menu(ui, pull) {
                        act = Some(Do::Edit(PullEdit::AskReview(who)));
                    }
                });
            });
        }
        if other && !reviewing {
            let (words, link) = if blocked { ("A rule on GitHub is not met yet", true) } else { ("GitHub is still checking this", false) };
            line(ui, Lead::Icon(icon::GITHUB_LOGO, p().muted), words, "", |ui| {
                if link && word_button(ui, "Open on GitHub", None) {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(&pr.url));
                }
            });
        }
        fix_retry(ui, app, pull, target);
        self.run(ui, app, target, pull, &fixes, act, start);
    }

    #[allow(clippy::too_many_arguments)]
    fn run(&mut self, ui: &Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, fixes: &Fixes, act: Option<Do>, start: &mut Option<(Action, String)>) {
        let pr = &pull.pr;
        match act {
            None => {}
            Some(Do::Fix(checks, comments)) => {
                let only = Pr {
                    checks: if checks { pr.checks.clone() } else { vec![] },
                    comments: pr.comments.iter().filter(|c| comments.contains(&c.id)).cloned().collect(),
                    ..pr.clone()
                };
                start_fix(ui.ctx(), app, pull, &only);
            }
            Some(Do::Push) => {
                if let Some(t) = &fixes.thread
                    && !app.core.push_fix(&t.id, pr)
                {
                    app.toast_as(Tone::Warn, "That fix is no longer waiting to be pushed");
                }
            }
            Some(Do::Log(sub)) => (self.sub, self.scrolled) = (Some(sub), false),
            Some(Do::Change(made)) => {
                let repo = fixes.thread.as_ref().and_then(|t| app.core.lock().project(&t.project).map(|p| p.path.clone())).unwrap_or_default();
                let (from, oid, shown) = (pr.head.clone(), made.commit.clone(), pull.clone());
                let job = spawn_job(ui.ctx(), move || Ok(parsed_diff(&crate::git::fix_patch(&repo, &from, &oid)?, &shown, false)));
                self.tab = DetailTab::Code;
                self.commit = Some(CommitDiff { oid: made.commit, job: Some(job), diff: None });
                self.diff_head = Some(pr.head.clone());
                self.toggled_files.clear();
            }
            Some(Do::Resolve) => match &fixes.thread {
                Some(t) => {
                    app.core.send(&t.id, &resolve_request(&pr.base));
                    app.toast_as(Tone::Good, "Sent to this branch's thread");
                    if app.thread.as_ref() != Some(&t.id) {
                        app.open_thread(t.project.clone(), t.id.clone());
                    }
                }
                None => app.start_asking(ui.ctx(), entry(pull), issues::Ask { pull: pr.clone(), request: resolve_request(&pr.base), fixing: None }),
            },
            Some(Do::Merge) => {
                self.merge_error = None;
                self.confirm_merge = Some((pr.number, pr.head.clone()));
            }
            Some(Do::Answer(action)) => {
                *start = Some((action, String::new()));
            }
            Some(Do::Edit(edit)) => {
                app.core.act_on_pull(target.clone(), pull.clone(), edit);
            }
        }
    }
}

fn fixable(pull: &PullInfo) -> (bool, Vec<u64>) {
    (pull.pr.count(CheckState::Failed) > 0, pull.pr.open_comments(false).iter().map(|c| c.id).collect())
}

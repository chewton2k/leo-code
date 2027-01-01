use super::*;
use crate::github::{Comment, Issue};

/// Below this the two footer buttons stack.
const NARROW: f32 = 270.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Sub {
    Check { name: String, link: String },
    Comment(u64),
}

/// The check that was opened, or the one that replaced it under the same name after a rerun.
fn find_check<'a>(pr: &'a Pr, name: &str, link: &str) -> Option<&'a crate::git::Check> {
    let named = || pr.checks.iter().filter(|c| c.name == name);
    named().find(|c| c.link == link).or_else(|| named().min_by_key(|c| c.state == CheckState::Passed))
}

pub(super) struct IssueView {
    url: String,
    job: Option<Job<Result<Issue, String>>>,
    issue: Option<Result<Issue, String>>,
}

impl IssueView {
    pub(super) fn new(url: String) -> Self {
        Self { url, job: None, issue: None }
    }

    pub(super) fn url(&self) -> &str {
        &self.url
    }

    /// Returns true to go back.
    pub(super) fn show(&mut self, ui: &mut Ui, app: &mut App, cwd: &str) -> bool {
        if sub_header(ui, "Issue", Some(&self.url)).clicked() {
            return true;
        }
        if let Some(result) = self.job.as_ref().and_then(take) {
            (self.issue, self.job) = (Some(result), None);
        }
        if self.issue.is_none() && self.job.is_none() {
            let (cwd, url) = (cwd.to_string(), self.url.clone());
            self.job = Some(spawn_job(ui.ctx(), move || github::issue(&cwd, &url)));
        }
        let issue = match &self.issue {
            None => {
                let skeleton = Skeleton::new(ui, ui.id().with("issue-loading"));
                body(ui, ("issue", &self.url), footer_height(ui), |ui| {
                    skeleton.label(ui, ui.available_width() * 0.8, medium(17.0));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                        skeleton.block(ui, 42.0, 17.0, 6.0);
                        skeleton.block(ui, 58.0, 17.0, 6.0);
                    });
                    ui.add_space(4.0);
                    skeleton.label(ui, ui.available_width() * 0.62, egui::FontId::proportional(12.0));
                    ui.add_space(10.0);
                    for fraction in [0.91, 0.72, 0.57] {
                        skeleton.label(ui, ui.available_width() * fraction, egui::TextStyle::Body.resolve(ui.style()));
                    }
                });
                footer(ui, |_| {}, |ui| {
                    ui.add_enabled(false, accent_button(icon::PLAY, "Start a thread"));
                });
                return false;
            }
            Some(Err(error)) => {
                if error_state(ui, "Could not load the issue", error, Some("Try again")) {
                    self.issue = None;
                }
                return false;
            }
            Some(Ok(issue)) => issue,
        };
        let now = crate::core::unix_now();
        let mut start = false;
        let height = footer_height(ui);
        body(ui, ("issue", &issue.url), height, |ui| {
            title(ui, &issue.title);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                let (word, color) = if issue.open { ("Open", p().good) } else { ("Closed", p().merged) };
                chip(ui, color, word);
                for label in &issue.labels {
                    chip(ui, if label.eq_ignore_ascii_case("bug") { p().bad } else { p().link }, label);
                }
            });
            ui.add_space(4.0);
            let age = issue.created_at.map(|at| history::age(now, at)).unwrap_or_default();
            quiet(ui, &[format!("#{}", issue.number), issue.author.clone(), age]);
            ui.add_space(10.0);
            if !issue.body.is_empty() {
                super::rich(ui, &mut app.side_md, "issue-body", &github::readable(&issue.body, 16_000));
            }
            for (n, c) in issue.comments.iter().enumerate() {
                said(ui, &mut app.side_md, n, &c.author, c.created_at.map(|at| history::age(now, at)), &c.body);
            }
        });
        footer(ui, |_| {}, |ui| start = ui.add(accent_button(icon::PLAY, "Start a thread")).clicked());
        if start {
            let entry = github::Entry { pull: false, number: issue.number, title: issue.title.clone(), tag: String::new(), url: issue.url.clone() };
            app.start_from(ui.ctx(), entry);
        }
        false
    }
}

impl Detail {
    pub(super) fn sub_header(&self, ui: &mut Ui, sub: &Sub) -> bool {
        let pull = self.pull.as_deref();
        let (kind, url) = match sub {
            Sub::Check { name, link } => ("Check log".to_string(), pull.and_then(|p| find_check(&p.pr, name, link)).map(|c| c.link.clone())),
            Sub::Comment(id) => (
                pull.map_or_else(|| "Review comment".into(), |p| format!("Review comment · #{}", p.pr.number)),
                pull.map(|p| format!("{}#discussion_r{id}", p.pr.url)),
            ),
        };
        sub_header(ui, &kind, url.as_deref().or(self.url.as_deref())).clicked()
    }

    pub(super) fn sub_view(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session, sub: Sub) {
        match sub {
            Sub::Check { name, link } => self.check_view(ui, app, target, pull, &name, &link),
            Sub::Comment(id) => self.comment_view(ui, app, target, pull, state, id),
        }
    }

    fn check_view(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, name: &str, link: &str) {
        let Some(check) = find_check(&pull.pr, name, link).cloned() else {
            return body(ui, ("check-gone", name), 0.0, |ui| guide(ui, false, "This check is no longer on the pull request."));
        };
        let key = format!("{name}\n{}", check.link);
        if let Some(result) = self.check_log_jobs.get(&key).and_then(take) {
            self.check_log_jobs.remove(&key);
            self.check_logs.insert(key.clone(), result);
        }
        let failed = check.state == CheckState::Failed;
        let only = Pr { checks: vec![check.clone()], comments: vec![], ..pull.pr.clone() };
        if failed && !self.check_logs.contains_key(&key) && !self.check_log_jobs.contains_key(&key) {
            let (cwd, pr, check_name) = (target.cwd.clone(), only.clone(), name.to_string());
            self.check_log_jobs.insert(key.clone(), spawn_job(ui.ctx(), move || github::check_report(&cwd, &pr, &check_name)));
        }
        let open = pull.pr.state == "OPEN";
        let mut retry = false;
        let scrolled = &mut self.scrolled;
        let log = self.check_logs.get(&key).filter(|_| failed);
        let height = if failed && open { footer_height(ui) } else { 0.0 };
        body(ui, ("check", &pull.pr.url, name), height, |ui| {
            let (glyph, color) = check_mark(check.state);
            ui.horizontal(|ui| {
                ui.label(ico(glyph).size(17.0).color(color));
                ui.add(egui::Label::new(RichText::new(github::one_line(name, 80)).font(medium(17.0)).color(p().text)).wrap());
            });
            let mut facts = vec![format!("#{}", pull.pr.number)];
            if let Some(Ok(log)) = log {
                facts.extend(log.seconds.map(duration));
                facts.extend((log.failed_steps > 0).then(|| format!("{} step{} failed", log.failed_steps, if log.failed_steps == 1 { "" } else { "s" })));
            }
            quiet(ui, &facts);
            ui.add_space(10.0);
            match log {
                _ if check.state == CheckState::Pending => guide(ui, true, "Running…"),
                _ if !failed => guide(ui, false, "This check passed."),
                None => code_box_loading(ui, Skeleton::new(ui, ui.id().with(("check-log-loading", name)))),
                Some(Err(error)) => retry = error_state(ui, "Could not read check log", error, Some("Try again")),
                Some(Ok(log)) => {
                    if log.cut {
                        quiet(ui, &["Earlier lines cut short.".into()]);
                        ui.add_space(4.0);
                    }
                    let clean = github::clean_text(&log.log, 16_000);
                    let text = if clean.is_empty() { "No log output.".into() } else { clean.replace("##[error]", "✕ ").replace("##[group]", "").replace("##[endgroup]", "") };
                    let lines: Vec<_> = text
                        .lines()
                        .map(|line| if failing(line) { (line, p().text, Some(p().bad.gamma_multiply(0.14))) } else { (line, p().muted, None) })
                        .collect();
                    let first = code_box(ui, egui::Id::new(("check-log", &pull.pr.url, name)), &lines);
                    if !std::mem::replace(scrolled, true)
                        && let Some(line) = first
                    {
                        ui.scroll_to_rect(line, Some(Align::Center));
                    }
                    if log.outside && check.link.starts_with("https://") {
                        ui.add_space(8.0);
                        if ui.button((ico(icon::ARROW_UP_RIGHT).size(13.0), "Open check")).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&check.link));
                        }
                    }
                }
            }
            if failed && open {
                fix_retry(ui, app, &only.url, target);
            }
        });
        let copyable = match log {
            Some(Ok(log)) => Some(github::clean_text(&log.log, 16_000)),
            _ => None,
        };
        let mut copied = false;
        if retry {
            self.check_logs.remove(&key);
        }
        if !failed || !open && copyable.is_none() {
            return;
        }
        let rerunnable = open && github::job_of(&check.link, &pull.pr).is_some();
        let rerun = |ui: &mut Ui| {
            if let Some(text) = &copyable
                && ui.add(quiet_button(icon::COPY, "Copy log")).clicked()
            {
                ui.ctx().copy_text(text.clone());
                copied = true;
            }
            if rerunnable {
                let running = self.rerun.is_some();
                let button = quiet_button(icon::ARROWS_CLOCKWISE, if running { "Rerunning…" } else { "Rerun" });
                if ui.add_enabled(!running, button).clicked() {
                    let (cwd, pr, check_name) = (target.cwd.clone(), only.clone(), name.to_string());
                    self.rerun = Some((name.to_string(), spawn_job(ui.ctx(), move || github::rerun(&cwd, &pr, &check_name))));
                }
            }
        };
        footer(ui, rerun, |ui| {
            if open {
                fix_button(ui, app, pull, &only, target, FixLook::Primary);
            }
        });
        if copied {
            app.toast("Copied the check log");
        }
    }

    fn comment_view(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session, id: u64) {
        let Some(comment) = pull.pr.comments.iter().find(|c| c.id == id) else {
            return body(ui, ("comment-gone", id), 0.0, |ui| guide(ui, false, "This comment is no longer on the pull request."));
        };
        let only = Pr { checks: vec![], comments: vec![Comment { answered: false, ..comment.clone() }], ..pull.pr.clone() };
        let now = crate::core::unix_now();
        let mut reopen = false;
        let height = footer_height(ui);
        body(ui, ("comment", &pull.pr.url, id), height, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add(egui::Label::new(RichText::new(github::one_line(&comment.path, 200)).font(mono(12.0)).color(p().text)).wrap());
                if let Some(line) = comment.line {
                    ui.label(RichText::new(format!("line {line}")).size(12.0).color(p().muted));
                }
                if comment.answered {
                    chip(ui, p().faint, "Resolved");
                }
            });
            if !comment.hunk.is_empty() {
                ui.add_space(8.0);
                let lines: Vec<_> = comment
                    .hunk
                    .lines()
                    .map(|line| match line.chars().next() {
                        Some('+') => (line, p().text, Some(p().good.gamma_multiply(0.14))),
                        Some('-') => (line, p().text, Some(p().bad.gamma_multiply(0.14))),
                        Some('@') => (line, p().faint, None),
                        _ => (line, p().muted, None),
                    })
                    .collect();
                code_box(ui, egui::Id::new(("hunk", &pull.pr.url, id)), &lines);
            }
            for (i, (who, _, text)) in comment.said.iter().enumerate() {
                let age = comment.times.get(i).copied().flatten().map(|at| history::age(now, at));
                said(ui, &mut app.side_md, i, &github::one_line(who, 80), age, text);
            }
            ui.add_space(8.0);
            let field = egui::TextEdit::multiline(self.replies.entry(id).or_default()).id_salt(("pr-reply", id)).hint_text("Reply…").desired_width(f32::INFINITY).desired_rows(2);
            ui.add(text_field(field));
            if state.posting {
                guide(ui, true, "Sending to GitHub…");
            }
            if let Some((text, reply_to, error)) = &state.comment_error
                && *reply_to == Some(id)
            {
                ui.add_space(6.0);
                ui.colored_label(p().bad, error);
                reopen = !self.replies.get(&id).is_some_and(|reply| reply.contains(text.as_str())) && ui.button("Reopen reply").clicked();
            }
            fix_retry(ui, app, &only.url, target);
        });
        if reopen && let Some((text, _, _)) = &state.comment_error {
            add_to_draft(self.replies.entry(id).or_default(), text);
        }
        let mut send = false;
        let post = |ui: &mut Ui| {
            let enabled = !state.posting && self.replies.get(&id).is_some_and(|reply| !reply.trim().is_empty());
            let button = ui.add_enabled(enabled, quiet_button(icon::ARROW_UP, "Post reply"));
            send = button.clicked() && !button.double_clicked() && !button.triple_clicked();
        };
        let open = pull.pr.state == "OPEN";
        footer(ui, post, |ui| {
            if open {
                fix_button(ui, app, pull, &only, target, FixLook::Primary);
            }
        });
        if send && let Some(reply) = self.replies.get_mut(&id) {
            match ready_to_post(reply, &mut self.hold_until) {
                Some(true) => {
                    app.core.post_pull_comment(target.clone(), pull.clone(), reply.clone(), Some(id));
                }
                Some(false) => app.toast_as(Tone::Warn, "Reply adjusted for mentions, hidden comments or length. Check it, then send again."),
                None => {}
            }
        }
    }
}

pub(super) fn check_mark(state: CheckState) -> (&'static str, Color32) {
    match state {
        CheckState::Passed => (icon::CHECK_CIRCLE, p().good),
        CheckState::Failed => (icon::X_CIRCLE, p().bad),
        CheckState::Pending => (icon::CLOCK, p().warn),
    }
}

/// The branch's own thread, when the pull request shown is the one for that branch.
pub(super) fn matching(app: &App, pull: &PullInfo) -> Option<Thread> {
    let branch_matches = app.branch_pr().is_some_and(|b| b.url.eq_ignore_ascii_case(&pull.pr.url));
    app.pull_thread().filter(|_| branch_matches)
}

pub(super) fn branch_thread(app: &App, pull: &PullInfo) -> Option<Thread> {
    let pr = &pull.pr;
    matching(app, pull).or_else(|| {
        if pr.fork || pr.branch.is_empty() {
            return None;
        }
        let (project, folder) = (app.git_project_id()?, app.folder_on(&pr.branch));
        let st = app.core.lock();
        let ours = |t: &&Thread| {
            t.project == project && !t.archived && crate::core::pulls::may_watch(t)
                && (st.works_on(t, &pr.branch)
                    || t.worktree_pending && t.harness.from.as_ref().is_some_and(|from| from.url == pr.url)
                    || folder.is_some() && !t.worktree_pending && thread_dir(&st, t) == *folder.as_deref().unwrap_or_default()
                        && t.harness.from.as_ref().is_some_and(|from| from.url == pr.url))
        };
        st.threads.iter().rfind(ours).map(Thread::list_entry)
    })
}

pub(super) fn merge_fix_warning(app: &App, t: &Thread, number: u64) -> Option<&'static str> {
    if t.uncommitted() {
        Some("A fix is not committed yet, so merging now leaves it out.")
    } else if app.core.pull_run(&t.id).preparing
        || app.core.lock().working(&t.id) && t.harness.pull.number == number && t.harness.pull.fixing.is_some()
    {
        Some("A fix is running, so merging now leaves it out.")
    } else {
        None
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum FixLook {
    Primary,
    Quiet,
    Word,
}

/// Sends the failures and open comments in `only` to this branch's thread.
pub(super) fn fix_button(ui: &mut Ui, app: &mut App, pull: &PullInfo, only: &Pr, target: &Target, look: FixLook) {
    let label = if look == FixLook::Word { "Fix" } else { "Fix with an agent" };
    let button = |ink: Color32, fill: Color32| {
        if look == FixLook::Word {
            return egui::Button::new(RichText::new(label).size(12.0).color(if fill == p().tint { p().faint } else { p().link })).frame(false);
        }
        egui::Button::new((ico(icon::ROBOT).size(14.0).color(ink), RichText::new(label).size(12.5).color(ink)))
            .corner_radius(8)
            .min_size(egui::vec2(0.0, 32.0))
            .fill(fill)
    };
    let Some(t) = matching(app, pull) else {
        ui.add_enabled(false, button(p().muted, p().tint)).on_disabled_hover_text("Open this pull request's branch thread to fix it.");
        return;
    };
    let run = app.core.pull_run(&t.id);
    let busy = app.core.lock().working(&t.id);
    let committing = t.uncommitted();
    if run.preparing || committing || busy && t.harness.pull.of(pull.pr.number).fixing.is_some() {
        ui.label(RichText::new(if committing && !busy { "Committing…" } else { "Fixing…" }).size(12.0).color(p().agent));
        return;
    }
    let tip = if busy {
        "Waiting for the agent to finish"
    } else if pull.pr.fork {
        "Send this to the branch's thread. This PR is from a fork, so you review, commit and push the fix"
    } else {
        "Send this to the branch's thread. leo commits the fix and you push it"
    };
    let styled = if look == FixLook::Primary { button(p().on_accent, p().accent) } else { button(p().text, if busy { p().tint } else { Color32::TRANSPARENT }) };
    if ui.add_enabled(!busy, styled).on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
        app.core.fix_pull(&t.id, &target.cwd, only, true);
    }
}

/// Offered when the last fix could not read a check's log.
pub(super) fn fix_retry(ui: &mut Ui, app: &mut App, url: &str, target: &Target) {
    let Some(t) = app.pull_thread().filter(|_| app.branch_pr().is_some_and(|b| b.url.eq_ignore_ascii_case(url))) else { return };
    let Some((check, asked)) = app.core.pull_run(&t.id).no_log.filter(|(_, asked)| asked.url.eq_ignore_ascii_case(url)) else { return };
    let busy = app.core.lock().working(&t.id);
    let mut logs = None;
    ui.add_space(8.0);
    error_card(ui, &format!("Could not read the {check} log. GitHub did not answer."), |ui| {
        if ui.add_enabled(!busy, egui::Button::new("Try again")).clicked() {
            logs = Some(true);
        }
        if ui.add_enabled(!busy, egui::Button::new("Send without the log")).clicked() {
            logs = Some(false);
        }
    });
    if let Some(logs) = logs {
        app.core.fix_pull(&t.id, &target.cwd, &asked, logs);
    }
}

fn body(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, footer: f32, content: impl FnOnce(&mut Ui)) {
    let height = (ui.available_height() - footer).max(50.0);
    egui::ScrollArea::vertical().id_salt(id).max_height(height).auto_shrink([false, false]).show(ui, |ui| {
        inset(ui, |ui| {
            ui.add_space(6.0);
            content(ui);
            ui.add_space(8.0);
        });
    });
}

fn footer_height(ui: &Ui) -> f32 {
    if ui.available_width() < NARROW { 104.0 } else { 68.0 }
}

/// The quiet action on the left and the main one on the right, stacked when the panel is narrow.
fn footer(ui: &mut Ui, quiet: impl FnOnce(&mut Ui), main: impl FnOnce(&mut Ui)) {
    ui.separator();
    if ui.available_width() < NARROW {
        main(ui);
        quiet(ui);
    } else {
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
            quiet(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), main);
        });
    }
    ui.add_space(8.0);
}

fn title(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(medium(17.0)).color(p().text)).wrap());
    ui.add_space(8.0);
}

fn quiet(ui: &mut Ui, facts: &[String]) {
    let line = facts.iter().filter(|f| !f.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" · ");
    ui.add(egui::Label::new(RichText::new(line).size(12.0).color(p().muted)).wrap());
}

fn said(ui: &mut Ui, md: &mut egui_commonmark::CommonMarkCache, n: usize, who: &str, age: Option<String>, text: &str) {
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        person(ui, who, login_face(who).as_deref(), 20.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(age) = age.filter(|a| !a.is_empty()) {
                ui.label(RichText::new(age).size(12.0).color(p().muted));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(who).font(medium(12.5)).color(p().text)).truncate());
            });
        });
    });
    let text = github::readable(text, 4096);
    if !text.is_empty() {
        ui.add_space(4.0);
        super::rich(ui, md, &format!("said-{n}"), &text);
    }
}

fn accent_button(glyph: &str, label: &str) -> egui::Button<'static> {
    egui::Button::new((ico(glyph).size(14.0).color(p().on_accent), RichText::new(label.to_string()).size(12.5).color(p().on_accent)))
        .fill(p().accent)
        .corner_radius(8)
        .min_size(egui::vec2(0.0, 32.0))
}

fn quiet_button(glyph: &str, label: &str) -> egui::Button<'static> {
    egui::Button::new((ico(glyph).size(14.0).color(p().muted), RichText::new(label.to_string()).size(12.5).color(p().muted)))
        .frame(false)
        .min_size(egui::vec2(0.0, 32.0))
}

fn duration(seconds: i64) -> String {
    match seconds {
        ..60 => format!("{seconds}s"),
        _ => format!("{}m {}s", seconds / 60, seconds % 60),
    }
}

/// Whether a log line says what went wrong.
fn failing(line: &str) -> bool {
    let line = line.trim_start();
    !line.starts_with("test result:")
        && (["✕", "✗", "●", "FAIL ", "error:", "error[", "assertion", "left:", "right:"].iter().any(|start| line.starts_with(start))
            || line.contains("FAILED")
            || line.contains("panicked at"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failing_lines_stand_out_from_the_rest_of_a_log() {
        for line in ["test upload ... FAILED", "✕ Process completed with exit code 1.", "thread 'x' panicked at src/a.rs:4", "assertion `left == right` failed", "  left: 2", " right: 3", "error[E0308]: mismatched types", "● upload › retries"] {
            assert!(failing(line), "{line}");
        }
        for line in ["running 42 tests", "test send ... ok", "test result: FAILED. 41 passed; 1 failed", "warning: unused", "0 errors"] {
            assert!(!failing(line), "{line}");
        }
        assert_eq!((duration(9), duration(130)), ("9s".to_string(), "2m 10s".to_string()));
    }
}

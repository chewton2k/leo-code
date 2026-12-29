use super::*;
use crate::core::pr_helper::{self as helper, Action, Answer, Delta, Preview, Session, Severity, Target};
use crate::git::{CheckState, FileChange, Pr};
use crate::github::{self, CheckLog, PullInfo};
use activity::heading;
use details::take;
use sprites::{Pose, sprite};
use std::collections::{HashMap, HashSet};
use views::{IssueView, Sub, check_mark, fix_button, fix_retry};

mod views;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DetailTab {
    #[default]
    Overview,
    Changes,
    Checks,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FindingsFilter {
    #[default]
    All,
    Open,
    Fixed,
}

#[derive(Default)]
pub(super) struct Browser {
    owner: Option<(String, Option<String>)>,
    list: Option<Result<Vec<PullInfo>, String>>,
    listing: Option<Job<Result<Vec<PullInfo>, String>>>,
    limit: usize,
    stale: bool,
    detail: Option<Detail>,
    issue: Option<IssueView>,
}

type MergeJob = (u64, String, Job<Result<(), String>>);
type DiffJob = (String, Job<Result<(String, bool), String>>);

#[derive(Default)]
struct Detail {
    number: Option<u64>,
    url: Option<String>,
    command: Option<(Action, String)>,
    pull: Option<Arc<PullInfo>>,
    loading: Option<Job<Result<PullInfo, String>>>,
    checked: Option<Instant>,
    error: Option<String>,
    tab: DetailTab,
    findings_filter: FindingsFilter,
    question: String,
    finding: Option<(usize, usize)>,
    to_top: bool,
    preview: Option<Preview>,
    cleaned: bool,
    comment_draft: Option<(String, bool, bool)>,
    confirm_merge: Option<(u64, String)>,
    merge_job: Option<MergeJob>,
    merge_error: Option<String>,
    diff_head: Option<String>,
    diff_job: Option<DiffJob>,
    diff: Option<Result<(Vec<FileChange>, bool), String>>,
    toggled_files: HashSet<String>,
    sub: Option<Sub>,
    scrolled: bool,
    replies: HashMap<u64, String>,
    reply_to: Option<u64>,
    rerun: Option<(String, Job<Result<(), String>>)>,
    check_logs_head: Option<String>,
    check_logs: HashMap<String, Result<CheckLog, String>>,
    check_log_jobs: HashMap<String, Job<Result<CheckLog, String>>>,
}

impl App {
    pub(super) fn pull_command(&mut self, name: &str, arg: &str) -> bool {
        let (action, number, question) = match Action::command(name, arg) {
            Ok(cmd) => cmd,
            Err(e) => {
                self.toast_as(Tone::Warn, e);
                return false;
            }
        };
        let Some(project) = self.project.clone() else { return false };
        self.pull_browser.sync(project, self.thread.clone());
        (self.pull_browser.detail, self.pull_browser.issue) = (Some(Detail { number, command: Some((action, question)), ..Default::default() }), None);
        self.editor.tab = changes::RightTab::Pulls;
        self.set_panel(true);
        true
    }

    /// Opens a pull request on one of its failed checks or review comments.
    fn open_pull_at(&mut self, url: String, sub: Sub) {
        let Some(project) = self.project.clone() else { return };
        self.pull_browser.sync(project, self.thread.clone());
        let kept = self.pull_browser.detail.take().filter(|d| d.url.as_deref() == Some(url.as_str()));
        self.open_pull(url);
        if let Some(detail) = &mut self.pull_browser.detail {
            if let Some(kept) = kept {
                *detail = kept;
            }
            (detail.sub, detail.scrolled) = (Some(sub), false);
        }
    }

    pub(super) fn open_failed_check(&mut self, url: String, name: String, link: String) {
        self.open_pull_at(url, Sub::Check { name, link });
    }

    /// The browser is taken out while it draws, so whatever a click inside it opened is carried back.
    pub(super) fn with_pull_browser(&mut self, show: impl FnOnce(&mut Browser, &mut App)) {
        let mut browser = std::mem::take(&mut self.pull_browser);
        show(&mut browser, self);
        let opened = std::mem::replace(&mut self.pull_browser, browser);
        if opened.detail.is_some() || opened.issue.is_some() {
            (self.pull_browser.detail, self.pull_browser.issue) = (opened.detail, opened.issue);
        }
    }

    pub(super) fn open_review_comment(&mut self, url: String, id: u64) {
        self.open_pull_at(url, Sub::Comment(id));
    }

    pub(super) fn open_issue(&mut self, url: String) {
        let Some(project) = self.project.clone() else { return };
        self.pull_browser.sync(project, self.thread.clone());
        (self.pull_browser.detail, self.pull_browser.issue) = (None, Some(IssueView::new(url)));
        self.editor.tab = changes::RightTab::Pulls;
        self.set_panel(true);
    }

    pub(super) fn open_pull(&mut self, url: String) {
        let Some(project) = self.project.clone() else { return };
        let Some(Ok(entry)) = github::pasted(&url, &url) else { return };
        if !entry.pull {
            return;
        }
        self.pull_browser.sync(project, self.thread.clone());
        (self.pull_browser.detail, self.pull_browser.issue) = (Some(Detail { number: Some(entry.number), url: Some(entry.url), ..Default::default() }), None);
        self.editor.tab = changes::RightTab::Pulls;
        self.set_panel(true);
    }
}

fn short_status(pr: &Pr) -> (&'static str, Color32, &'static str) {
    match pr.state.as_str() {
        "MERGED" => (icon::GIT_MERGE, p().merged, "Merged"),
        "CLOSED" => (icon::X_CIRCLE, p().bad, "Closed"),
        _ if pr.count(CheckState::Failed) > 0 => (icon::X_CIRCLE, p().bad, "Failed"),
        _ if pr.conflicting => (icon::WARNING, p().warn, "Conflicts"),
        _ if pr.changes_requested => (icon::WARNING_CIRCLE, p().warn, "Changes"),
        _ if pr.draft => (icon::GIT_PULL_REQUEST, p().faint, "Draft"),
        _ if pr.can_merge() => (icon::CHECK_CIRCLE, p().good, "Ready"),
        _ if pr.count(CheckState::Pending) > 0 => (icon::CLOCK, p().warn, "Running"),
        _ => (icon::GIT_PULL_REQUEST, p().good, "Open"),
    }
}

fn status(pr: &Pr) -> (&'static str, Color32, &'static str) {
    match pr.state.as_str() {
        "MERGED" => (icon::GIT_MERGE, p().merged, "Merged"),
        "CLOSED" => (icon::X_CIRCLE, p().bad, "Closed"),
        _ if pr.count(CheckState::Failed) > 0 => (icon::X_CIRCLE, p().bad, "Checks failed"),
        _ if pr.conflicting => (icon::WARNING, p().warn, "Conflicts"),
        _ if pr.changes_requested => (icon::WARNING_CIRCLE, p().warn, "Changes requested"),
        _ if pr.draft => (icon::GIT_PULL_REQUEST, p().faint, "Draft"),
        _ if pr.can_merge() => (icon::CHECK_CIRCLE, p().good, "Ready to merge"),
        _ if pr.count(CheckState::Pending) > 0 => (icon::CLOCK, p().warn, "Checks running"),
        _ => (icon::GIT_PULL_REQUEST, p().good, "Open"),
    }
}

fn chip(ui: &mut Ui, color: Color32, text: &str) {
    Frame::new().corner_radius(6).fill(color.gamma_multiply(0.12)).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
        ui.label(RichText::new(text).font(medium(11.0)).color(color));
    });
}

fn meta(ui: &mut Ui, pull: &PullInfo) {
    let (_, color, state) = status(&pull.pr);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let index = egui::Id::new(pull.author.to_ascii_lowercase()).value() as usize % animals::ANIMALS.len();
        sprite(ui, animals::ANIMALS[index].name, 18.0, Pose::Still);
        ui.label(RichText::new(format!("#{}", pull.pr.number)).size(12.0).color(p().muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(format!("−{}", pull.removed)).font(mono(11.5)).color(p().bad));
            ui.label(RichText::new(format!("+{}", pull.added)).font(mono(11.5)).color(p().good));
            chip(ui, color, state);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&pull.author).size(12.0).color(p().muted)).truncate());
            });
        });
    });
}

fn pull_row(ui: &mut Ui, pull: &PullInfo) -> bool {
    let (icon, color, state) = status(&pull.pr);
    let title = github::one_line(&pull.pr.title, 256);
    let label = format!("#{} {title} by {}, {state}", pull.pr.number, pull.author);
    row_of(ui, 58.0, &label, false, 0.0, |ui| {
        ui.style_mut().interaction.selectable_labels = false;
        ui.label(ico(icon).color(color));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(5.0);
            ui.add(egui::Label::new(RichText::new(&title).font(medium(14.0)).color(p().text)).truncate());
            meta(ui, pull);
        });
    })
    .on_hover_text(label)
    .clicked()
}

fn guide(ui: &mut Ui, working: bool, text: &str) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        sprite(ui, "leo", 36.0, if working { Pose::Working } else { Pose::Still });
        ui.add(egui::Label::new(RichText::new(text).color(if working { p().agent } else { p().muted })).wrap());
    });
}

impl Browser {
    fn sync(&mut self, project: String, thread: Option<String>) {
        let owner = Some((project, thread));
        if owner != self.owner {
            let same_project = self.owner.as_ref().map(|o| &o.0) == owner.as_ref().map(|o| &o.0);
            let list = self.list.take().filter(|_| same_project);
            *self = Self { owner, list, limit: 100, stale: true, ..Default::default() };
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, app: &mut App, branch: Option<&Pr>, links: &[String], loading: bool) {
        let (Some(project), Some(cwd)) = (app.project.clone(), app.git_dir()) else {
            return activity::empty(ui, "Choose a project", "Open a project with a GitHub remote to see its pull requests.");
        };
        self.sync(project.clone(), app.thread.clone());
        if let Some(issue) = &mut self.issue {
            if issue.show(ui, app, &cwd) {
                self.issue = None;
            }
            return;
        }
        if let Some(detail) = &mut self.detail {
            if detail.show(ui, app, Target { project, thread: app.thread.clone(), cwd }) {
                self.detail = None;
                self.stale = true;
            }
            return;
        }
        if let Some(result) = self.listing.as_ref().and_then(take) {
            self.list = Some(result);
            self.listing = None;
        }
        if self.listing.is_none() && (std::mem::take(&mut self.stale) || self.list.is_none()) {
            let limit = self.limit;
            self.listing = Some(spawn_job(ui.ctx(), move || github::pull_list(&cwd, limit)));
        }
        let pulls = self.list.as_ref().and_then(|r| r.as_ref().ok()).map(Vec::as_slice).unwrap_or_default();
        let mut picked = None;
        let mut refresh = false;
        egui::ScrollArea::vertical().id_salt(("pulls-panel", &self.owner)).auto_shrink([false, true]).show(ui, |ui| {
            ui.horizontal(|ui| {
                heading(ui, "This branch");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    refresh = icon_button(ui, icon::ARROWS_CLOCKWISE, "Refresh pull requests", false, self.listing.is_none())
                        .on_hover_text("Refresh")
                        .clicked();
                });
            });
            if let Some(pr) = branch {
                if let Some(info) = pulls.iter().find(|p| p.pr.url == pr.url) {
                    if pull_row(ui, info) {
                        picked = Some(pr.url.clone());
                    }
                } else if ui.add(egui::Button::new(format!("#{} {}", pr.number, pr.title)).truncate()).clicked() {
                    picked = Some(pr.url.clone());
                }
                app.pr_rows(ui, pr, true);
            } else {
                ui.label(
                    RichText::new(if app.pulls_loading() { "Reading checks…" } else { "No pull request for this branch." })
                        .color(p().muted),
                );
            }
            heading(ui, "Open in this project");
            match &self.list {
                None => {
                    ui.add_space(6.0);
                    skeleton_rows(ui, ui.id().with("pr-list-loading"), 3);
                }
                Some(Err(e)) => {
                    refresh |= error_state(ui, "Could not load pull requests", e, Some("Try again"));
                }
                Some(Ok(_)) => {
                    let others = pulls.iter().filter(|p| branch.is_none_or(|pr| pr.url != p.pr.url));
                    let mut open = 0;
                    for p in others.clone().filter(|p| p.pr.state == "OPEN") {
                        open += 1;
                        if pull_row(ui, p) {
                            picked = Some(p.pr.url.clone());
                        }
                    }
                    if open == 0 {
                        ui.label(RichText::new("No other open pull requests.").color(p().muted));
                    }
                    if pulls.iter().filter(|p| p.pr.state == "OPEN").count() >= self.limit && ui.button("Show more").clicked() {
                        self.limit += 100;
                        refresh = true;
                    }
                    heading(ui, "Recently closed");
                    let mut closed = others.filter(|p| p.pr.state != "OPEN").take(5).peekable();
                    if closed.peek().is_none() {
                        ui.label(RichText::new("None recently.").color(p().muted));
                    }
                    for p in closed {
                        if pull_row(ui, p) {
                            picked = Some(p.pr.url.clone());
                        }
                    }
                }
            }
            if !links.is_empty() || loading {
                heading(ui, "In this thread");
            }
            let home = app.home_repo().or_else(|| pulls.first().map(|p| p.pr.url.clone())).or_else(|| branch.map(|pr| pr.url.clone()));
            for link in links {
                if let Some(info) = pulls.iter().find(|p| p.pr.url == *link) {
                    if pull_row(ui, info) {
                        picked = Some(link.clone());
                    }
                    continue;
                }
                let short = link.trim_start_matches("https://github.com/").replace("/pull/", " #");
                let same = home.as_deref().is_some_and(|url| matches!(github::pasted(link, url), Some(Ok(_))));
                if home.is_none() && self.listing.is_some() {
                    ui.add(egui::Label::new(RichText::new(&short).color(p().muted)).truncate());
                    continue;
                }
                if row(ui, &short, false, 0.0, |ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    ui.label(ico(icon::GITHUB_LOGO).color(p().link));
                    ui.add(egui::Label::new(&short).truncate());
                })
                .on_hover_text(link)
                .clicked()
                {
                    if same {
                        picked = Some(link.clone());
                    } else {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(link));
                    }
                }
            }
        });
        if refresh {
            self.stale = true;
            self.list = self.list.take().filter(Result::is_ok);
        }
        if let Some(url) = picked {
            let number = url.rsplit('/').next().and_then(|n| n.parse().ok());
            self.detail = Some(Detail { number, url: Some(url), ..Default::default() });
        }
    }
}

impl Detail {
    fn show(&mut self, ui: &mut Ui, app: &mut App, target: Target) -> bool {
        let mut back = false;
        if let Some(sub) = self.sub.clone() {
            if self.sub_header(ui, &sub) {
                self.sub = None;
                ui.ctx().request_repaint();
                return false;
            }
        } else {
            ui.horizontal(|ui| {
                let back_btn = egui::Button::new((ico(icon::ARROW_LEFT).size(14.0).color(p().muted), RichText::new("Back").size(12.5).color(p().muted)))
                    .frame(false)
                    .min_size(egui::vec2(0.0, 28.0));
                back = ui.add(back_btn).clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(url) = &self.url
                        && icon_button(ui, icon::ARROW_UP_RIGHT, "Open on GitHub", false, true)
                            .on_hover_text("Open on GitHub")
                            .clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                    if icon_button(ui, icon::ARROWS_CLOCKWISE, "Refresh pull request", false, self.loading.is_none())
                        .on_hover_text("Refresh")
                        .clicked()
                    {
                        self.checked = None;
                        self.diff_head = None;
                        self.diff = None;
                        self.diff_job = None;
                        self.check_logs.clear();
                        self.check_log_jobs.clear();
                        self.check_logs_head = None;
                    }
                });
            });
        }
        if back {
            return true;
        }
        if let Some((name, result)) = self.rerun.as_ref().and_then(|(name, job)| take(job).map(|r| (name.clone(), r))) {
            self.rerun = None;
            match result {
                Ok(()) => {
                    app.toast_as(Tone::Good, format!("Rerunning {name}"));
                    (self.checked, self.scrolled) = (None, false);
                }
                Err(e) => app.toast_as(Tone::Bad, format!("Could not rerun {name}: {}", github::one_line(&e, 200))),
            }
        }
        if let Some((number, head, result)) = self.merge_job.as_ref().and_then(|(n, h, j)| take(j).map(|r| (*n, h.clone(), r))) {
            self.merge_job = None;
            self.checked = None;
            app.refresh_side();
            match result {
                Ok(()) => {
                    self.merge_error = None;
                    app.toast_as(Tone::Good, format!("Merged #{number}"));
                }
                Err(e) => {
                    let msg = if self.pull.as_ref().is_some_and(|p| p.pr.head != head) {
                        format!("Could not merge #{number}: head commit moved.")
                    } else {
                        format!("Could not merge #{number}: {}", github::one_line(&e, 200))
                    };
                    self.merge_error = Some(msg.clone());
                    app.toast_as(Tone::Bad, msg);
                }
            }
        }
        if let Some(result) = self.loading.as_ref().and_then(take) {
            self.loading = None;
            self.checked = Some(Instant::now());
            match result {
                Ok(info) if self.url.as_ref().is_none_or(|url| url.eq_ignore_ascii_case(&info.pr.url)) => {
                    if self.check_logs_head.as_deref() != Some(&info.pr.head) {
                        self.check_logs.clear();
                        self.check_log_jobs.clear();
                        self.check_logs_head = Some(info.pr.head.clone());
                    }
                    if self.confirm_merge.as_ref().is_some_and(|(_, head)| *head != info.pr.head) {
                        self.confirm_merge = None;
                        self.merge_error = Some("This pull request moved to a new commit. Confirm again for the latest commit.".into());
                    }
                    self.number = Some(info.pr.number);
                    self.url = Some(info.pr.url.clone());
                    self.pull = Some(Arc::new(info));
                    self.error = None;
                }
                Ok(_) => self.error = Some("This folder now points to a different repository.".into()),
                Err(e) => self.error = Some(e),
            }
        }
        if self.preview.is_none()
            && self.comment_draft.is_none()
            && self.loading.is_none()
            && self.checked.is_none_or(|at| self.error.is_none() && at.elapsed() > Duration::from_secs(60))
        {
            let (cwd, number) = (target.cwd.clone(), self.number);
            self.loading = Some(spawn_job(ui.ctx(), move || github::pull_view(&cwd, number)));
        }
        if let Some(error) = &self.error {
            ui.add_space(6.0);
            card(p().raised).stroke(Stroke::new(1.0, p().bad.gamma_multiply(0.35))).inner_margin(10).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.colored_label(p().bad, error);
                ui.add_space(4.0);
                if ui.button("Try again").clicked() {
                    self.checked = None;
                }
            });
            if self.pull.is_none() {
                return false;
            }
        }
        let Some(pull) = self.pull.clone() else {
            ui.add_space(6.0);
            skeleton_rows(ui, ui.id().with("pr-view-loading"), 3);
            return false;
        };
        let signed = app.signed_in();
        let session = app.core.pull_session(&target.project, &pull.pr.url);
        let (posted_comment, unsent) = {
            let mut s = session.lock().unwrap();
            (s.comment_posted.take(), s.unsent.take())
        };
        if let Some(question) = unsent
            && self.question.is_empty()
        {
            self.question = question;
        }
        if posted_comment.is_some() {
            app.toast_as(Tone::Good, "Comment posted");
            self.reply_to = None;
            self.checked = None;
        }
        let state = session.lock().unwrap().clone();
        let busy = state.running.is_some() || state.posting;
        if let Some(sub) = self.sub.clone() {
            self.sub_view(ui, app, &target, &pull, &state, sub);
            self.dialogs(ui, app, target, &pull, &state);
            return false;
        }
        let mut start = self.command.take();
        if start.is_some() {
            self.tab = DetailTab::Overview;
        }
        let mut focus = false;
        let footer = if self.tab == DetailTab::Overview { 76.0 } else { 12.0 };
        let height = (ui.available_height() - footer).max(50.0);
        let mut scroll = egui::ScrollArea::vertical().id_salt(("pull-detail", &pull.pr.url)).max_height(height).auto_shrink([false, false]);
        if std::mem::take(&mut self.to_top) || start.is_some() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show(ui, |ui| {
            ui.add_space(6.0);
            let title = github::clean_text(&pull.pr.title, 256);
            ui.add(egui::Label::new(RichText::new(&title).font(medium(16.0)).color(p().text)).wrap());
            ui.add_space(4.0);
            self.detail_meta(ui, &pull);
            ui.add_space(10.0);
            self.detail_tabs(ui, &pull);
            ui.add_space(8.0);
            match self.tab {
                DetailTab::Overview => {
                    focus |= self.overview_tab(ui, app, &target, &pull, &state, signed, busy, &mut start);
                }
                DetailTab::Changes => {
                    focus |= self.changes_tab(ui, &target, &pull, &state);
                }
                DetailTab::Checks => {
                    self.checks_tab(ui, app, &target, &pull);
                }
            }
            ui.add_space(8.0);
        });
        if self.tab == DetailTab::Overview {
            ui.add_space(5.0);
            ui.separator();
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.question)
                        .id_salt(("pr-ask", &pull.pr.url))
                        .hint_text("Ask about this PR…")
                        .margin(Margin::symmetric(10, 8))
                        .desired_width((ui.available_width() - 62.0).max(20.0)),
                );
                if self.question.is_empty() {
                    self.finding = None;
                }
                if focus {
                    edit.request_focus();
                }
                let enabled = !busy && !self.question.trim().is_empty();
                if ui.add_enabled(enabled, primary_button("Ask")).clicked()
                    || enabled && edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                {
                    start = Some((Action::Ask(self.finding.take()), std::mem::take(&mut self.question)));
                    self.to_top = true;
                }
            });
            ui.add_space(8.0);
        }
        if let Some((action, question)) = start {
            self.tab = DetailTab::Overview;
            app.core.answer_pull(target.clone(), pull.clone(), action, question, signed);
        }
        self.dialogs(ui, app, target, &pull, &state);
        false
    }

    fn dialogs(&mut self, ui: &mut Ui, app: &mut App, target: Target, pull: &Arc<PullInfo>, state: &Session) {
        if let Some(preview) = &mut self.preview {
            let (close, send) = confirm(ui.ctx(), preview, &state.answers[preview.index], &mut self.cleaned);
            if send {
                self.to_top = true;
                app.core.post_pull(target.clone(), preview.clone());
            }
            if close || send {
                self.preview = None;
                self.cleaned = false;
            }
        }
        if let Some((mut text, mut previewing, mut cleaned)) = self.comment_draft.take() {
            let (close, send) = comment_dialog(ui.ctx(), pull, &mut text, &mut previewing, &mut cleaned, self.reply_to.is_some());
            if send {
                self.to_top = true;
                if !app.core.post_pull_comment(target, pull.clone(), text.clone(), self.reply_to) {
                    self.comment_draft = Some((text, previewing, cleaned));
                } else if let Some(id) = self.reply_to {
                    self.replies.remove(&id);
                }
            } else if !close {
                self.comment_draft = Some((text, previewing, cleaned));
            } else if let Some(id) = self.reply_to {
                self.replies.insert(id, text);
            }
        }
    }

    fn detail_meta(&self, ui: &mut Ui, pull: &PullInfo) {
        let (_, color, state) = short_status(&pull.pr);
        let mut line = format!("#{} {}", pull.pr.number, github::one_line(&pull.author, 40));
        if !pull.pr.branch.is_empty() && !pull.pr.base.is_empty() {
            line.push_str(&format!(" · {} → {}", github::one_line(&pull.pr.branch, 40), github::one_line(&pull.pr.base, 32)));
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
            ui.add(egui::Label::new(RichText::new(&line).size(12.0).color(p().muted)).wrap());
            chip(ui, color, state);
        });
    }

    fn detail_tabs(&mut self, ui: &mut Ui, pull: &PullInfo) {
        let width = ui.available_width();
        let compact = width < 270.0;
        let (failed, pending, passed) = (
            pull.pr.count(CheckState::Failed),
            pull.pr.count(CheckState::Pending),
            pull.pr.count(CheckState::Passed),
        );
        let font = medium(if compact { 11.5 } else { 12.5 });
        let tabs = [DetailTab::Overview, DetailTab::Changes, DetailTab::Checks];
        let job_for = |tab: DetailTab, active: bool| -> egui::text::LayoutJob {
            let mut job = egui::text::LayoutJob::default();
            let base = if active { p().page } else { p().muted };
            let fmt = |color: Color32, f: egui::FontId| egui::text::TextFormat::simple(f, color);
            match tab {
                DetailTab::Overview => job.append("Overview", 0.0, fmt(base, font.clone())),
                DetailTab::Changes => {
                    job.append("Changes", 0.0, fmt(base, font.clone()));
                    if !compact {
                        job.append(&format!(" +{}", pull.added), 0.0, fmt(if active { p().page } else { p().good }, mono(11.0)));
                        job.append(&format!(" −{}", pull.removed), 0.0, fmt(if active { p().page } else { p().bad }, mono(11.0)));
                    }
                }
                DetailTab::Checks => {
                    job.append("Checks", 0.0, fmt(base, font.clone()));
                    if !compact && (failed > 0 || pending > 0 || passed > 0) {
                        let (count, glyph, color) = if failed > 0 {
                            (failed, icon::X, p().bad)
                        } else if pending > 0 {
                            (pending, icon::CLOCK, p().warn)
                        } else {
                            (passed, icon::CHECK, p().good)
                        };
                        let ink = if active { p().page } else { color };
                        job.append(&format!(" {count}"), 0.0, fmt(ink, font.clone()));
                        job.append(glyph, 2.0, fmt(ink, icon_font(11.0)));
                    }
                }
            }
            job
        };
        Frame::new().fill(p().tint).corner_radius(9).inner_margin(3).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                for tab in tabs {
                    let active = self.tab == tab;
                    let galley = ui.painter().layout_job(job_for(tab, active));
                    let pad = if compact { egui::vec2(7.0, 4.0) } else { egui::vec2(10.0, 4.0) };
                    let (rect, resp) = ui.allocate_exact_size(galley.size() + pad * 2.0, Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if active {
                        ui.painter().rect_filled(rect, 7, p().link);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 7, p().wash);
                    }
                    let pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0);
                    ui.painter().galley(pos, galley, if active { p().page } else { p().muted });
                    let name = match tab {
                        DetailTab::Overview => "Overview",
                        DetailTab::Changes => "Changes",
                        DetailTab::Checks => "Checks",
                    };
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, active, name));
                    if resp.clicked() {
                        self.tab = tab;
                    }
                }
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn overview_tab(
        &mut self,
        ui: &mut Ui,
        app: &mut App,
        target: &Target,
        pull: &Arc<PullInfo>,
        state: &Session,
        signed: [bool; 3],
        busy: bool,
        start: &mut Option<(Action, String)>,
    ) -> bool {
        let mut focus = false;
        let body = github::clean_text(&pull.body, 16_000);
        Frame::new().fill(p().raised).corner_radius(10).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if body.is_empty() {
                ui.label(RichText::new("No description.").color(p().muted));
            } else {
                ui.add(egui::Label::new(RichText::new(&body).color(p().text)).wrap());
            }
        });
        let now = crate::core::unix_now();
        for c in &pull.comments {
            ui.add_space(6.0);
            Frame::new().fill(p().raised).corner_radius(10).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(RichText::new(github::one_line(&c.author, 80)).font(medium(12.5)).color(p().text));
                    let age = c.created_at.map(|ts| history::age(now, ts)).filter(|s| !s.is_empty());
                    let sub = match age {
                        Some(age) => format!("commented · {age}"),
                        None => "commented".into(),
                    };
                    ui.label(RichText::new(sub).size(12.0).color(p().muted));
                });
                let clean = github::clean_text(&c.body, 4096);
                if !clean.is_empty() {
                    ui.add_space(3.0);
                    ui.add(egui::Label::new(RichText::new(clean).color(p().text)).wrap());
                }
            });
        }
        for c in &pull.pr.comments {
            let Some((who, _, _)) = c.said.first() else { continue };
            ui.add_space(6.0);
            let shown = Frame::new().fill(p().raised).corner_radius(10).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(RichText::new(github::one_line(who, 80)).font(medium(12.5)).color(p().text));
                    ui.label(RichText::new(c.place()).font(mono(11.5)).color(p().muted));
                    if c.answered {
                        chip(ui, p().faint, "Resolved");
                    }
                });
                for (_, _, text) in &c.said {
                    let clean = github::clean_text(text, 1536);
                    if !clean.is_empty() {
                        ui.add_space(3.0);
                        ui.add(egui::Label::new(RichText::new(clean).color(p().text)).wrap());
                    }
                }
            });
            self.comment_link(ui, c, shown.response.rect);
        }
        ui.add_space(10.0);
        let merging = self.merge_job.is_some();
        let (mut settings, walled) = {
            let st = app.core.lock();
            let walled = target.thread.as_deref().and_then(|id| st.thread(id)).is_some_and(|t| t.walled || t.fixing());
            (st.settings.clone(), walled)
        };
        let allowed = helper::available(&settings, signed, walled);
        let mut options = vec![(None, "Auto")];
        options.extend(allowed.iter().map(|&by| (Some(by), by.short_label())));
        let mut selected = settings.pr_provider.filter(|p| allowed.contains(p));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for (action, glyph) in [(Action::Explain, icon::BOOK_OPEN), (Action::Review, icon::MAGNIFYING_GLASS)] {
                let primary = action == Action::Explain;
                let color = if primary { p().on_accent } else { p().text };
                let button = egui::Button::new((ico(glyph).size(14.0).color(color), RichText::new(action.label()).size(12.5).color(color)))
                    .fill(if primary { p().accent } else { p().tint })
                    .corner_radius(8)
                    .min_size(egui::vec2(0.0, 30.0));
                let response = ui.add_enabled(!busy, button);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !busy, action.label()));
                if response.clicked() && !response.double_clicked() {
                    *start = Some((action, String::new()));
                }
            }
            let comment_btn = egui::Button::new((ico(icon::CHAT_CIRCLE_TEXT).size(14.0).color(p().text), RichText::new("Comment").size(12.5).color(p().text)))
                .fill(p().tint)
                .corner_radius(8)
                .min_size(egui::vec2(0.0, 30.0));
            if ui.add_enabled(!busy, comment_btn).clicked() {
                (self.comment_draft, self.reply_to) = (Some((String::new(), false, false)), None);
            }
            if merging {
                ui.label(RichText::new("Merging…").size(12.5).color(p().muted));
            } else if pull.pr.can_merge() {
                let merge_btn = egui::Button::new((ico(icon::GIT_MERGE).size(14.0).color(p().good), RichText::new("Merge").size(12.5).color(p().good)))
                    .fill(p().tint)
                    .corner_radius(8)
                    .min_size(egui::vec2(0.0, 30.0));
                if ui.add(merge_btn).clicked() {
                    self.merge_error = None;
                    self.confirm_merge = Some((pull.pr.number, pull.pr.head.clone()));
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
            let describe_btn = egui::Button::new((ico(icon::PENCIL_SIMPLE).size(13.0).color(p().muted), RichText::new("Describe").size(12.0).color(p().muted)))
                .fill(p().raised)
                .stroke(Stroke::new(1.0, p().line))
                .corner_radius(7)
                .min_size(egui::vec2(0.0, 26.0));
            if ui.add_enabled(!busy, describe_btn).clicked() {
                *start = Some((Action::Describe, String::new()));
            }
            let chosen = options.iter().find(|(by, _)| *by == selected).map_or("Auto", |(_, label)| *label);
            let mut changed = false;
            egui::ComboBox::from_id_salt("pr-provider")
                .width(72.0)
                .selected_text(RichText::new(chosen).size(12.0).color(p().muted))
                .show_ui(ui, |ui| {
                    for &(by, label) in &options {
                        changed |= ui.selectable_value(&mut selected, by, label).changed();
                    }
                })
                .response
                .on_hover_text("Which agent answers");
            if changed {
                settings.pr_provider = selected;
                app.core.save_settings(settings);
            }
        });
        if let Some((number, head)) = self.confirm_merge.clone().filter(|(n, _)| *n == pull.pr.number) {
            ui.add_space(6.0);
            Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().warn.gamma_multiply(0.45))).corner_radius(10).inner_margin(10).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let short = &head[..head.len().min(7)];
                let moved = head != pull.pr.head;
                if moved {
                    ui.colored_label(p().warn, "This pull request moved to a new commit. Confirm again for the latest commit.");
                } else {
                    ui.add(egui::Label::new(RichText::new(format!("Merge #{number} into {} at {short}?", github::one_line(&pull.pr.base, 40))).color(p().warn)).wrap());
                }
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if !moved {
                        let go = egui::Button::new(RichText::new("Confirm merge").color(p().page)).fill(p().good).corner_radius(7);
                        if ui.add(go).clicked() {
                            self.confirm_merge = None;
                            if pull.pr.head != head {
                                self.merge_error = Some("This pull request moved to a new commit. Refresh and try again.".into());
                            } else {
                                let cwd = target.cwd.clone();
                                let job_head = head.clone();
                                self.merge_job = Some((number, head, spawn_job(ui.ctx(), move || crate::git::merge_pr(&cwd, number, &job_head))));
                            }
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_merge = None;
                    }
                });
            });
        }
        if let Some(error) = self.merge_error.clone() {
            ui.add_space(6.0);
            card(p().raised).stroke(Stroke::new(1.0, p().bad.gamma_multiply(0.35))).inner_margin(10).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.colored_label(p().bad, error);
                if ui.button("Refresh").clicked() {
                    self.merge_error = None;
                    self.checked = None;
                }
            });
        }
        if let Some(action) = state.running {
            guide(ui, true, &format!("{} · Reading the diff…", action.label()));
        }
        if let Some(error) = &state.error {
            ui.add_space(6.0);
            ui.colored_label(p().bad, error);
        }
        if state.posting {
            guide(ui, true, "Sending to GitHub…");
        }
        if let Some((preview, error)) = &state.failed_post {
            ui.add_space(6.0);
            ui.colored_label(p().bad, error);
            if ui.button("Reopen preview").clicked() {
                self.preview = Some(preview.clone());
            }
        }
        if let Some((body, reply_to, error)) = &state.comment_error {
            ui.add_space(6.0);
            ui.colored_label(p().bad, error);
            if ui.button(if reply_to.is_some() { "Reopen reply" } else { "Reopen comment" }).clicked() {
                (self.comment_draft, self.reply_to) = (Some((body.clone(), true, false)), *reply_to);
            }
        }
        for (index, answer) in state.answers.iter().enumerate().rev() {
            ui.add_space(8.0);
            ui.push_id(index, |ui| {
                if answer.action == Action::Review {
                    focus |= self.review_answer(ui, pull, state, index, busy, start);
                } else {
                    card(p().raised).inner_margin(12).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        focus |= self.answer(ui, pull, state, index, answer);
                    });
                }
            });
        }
        focus
    }

    fn changes_tab(&mut self, ui: &mut Ui, target: &Target, pull: &Arc<PullInfo>, state: &Session) -> bool {
        let mut focus = false;
        if self.diff_head.as_deref() != Some(&pull.pr.head) {
            self.diff_head = Some(pull.pr.head.clone());
            self.diff = None;
            self.diff_job = None;
            self.toggled_files.clear();
        }
        if let Some((head, result)) = self.diff_job.as_ref().and_then(|(h, j)| take(j).map(|r| (h.clone(), r))) {
            self.diff_job = None;
            if head == pull.pr.head {
                self.diff = Some(result.map(|(raw, cut)| (crate::git::parse_diff(&raw), cut)));
            }
        }
        if self.diff.is_none() && self.diff_job.is_none() {
            let (cwd, pr, head) = (target.cwd.clone(), pull.pr.clone(), pull.pr.head.clone());
            self.diff_job = Some((head, spawn_job(ui.ctx(), move || github::pull_diff(&cwd, &pr))));
        }
        let Some(diff) = self.diff.clone() else {
            ui.add_space(6.0);
            skeleton_lines(ui, ui.id().with("pr-diff-loading"), &[0.80, 0.55, 0.68, 0.45]);
            return false;
        };
        let (files, cut) = match diff {
            Ok(data) => data,
            Err(error) => {
                if error_state(ui, "Could not read changes", &error, Some("Try again")) {
                    self.diff = None;
                    self.diff_job = None;
                }
                return false;
            }
        };
        if files.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new("No changed files.").color(p().muted));
            return false;
        }
        if cut {
            ui.colored_label(p().warn, "Large diff cut short. Showing the first part.");
            ui.add_space(4.0);
        }
        let store = egui::Id::new(("pr-diff", &pull.pr.url, &pull.pr.head));
        let default_open = files.len() <= 8;
        let review = state.answers.iter().enumerate().rev().find(|(_, a)| a.action == Action::Review && a.head == pull.pr.head);
        for (idx, file) in files.iter().enumerate() {
            let open = (default_open || idx == 0) ^ self.toggled_files.contains(&file.path);
            let display = github::one_line(&file.path, 200);
            let row_resp = row_of(ui, 30.0, &display, false, 0.0, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                ui.label(ico(if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }).color(p().faint));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("−{}", file.removed)).font(mono(11.5)).color(p().bad));
                    ui.label(RichText::new(format!("+{}", file.added)).font(mono(11.5)).color(p().good));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&display).font(mono(12.0)).color(p().text)).truncate());
                    });
                });
            })
            .on_hover_text(&display);
            if row_resp.clicked() && !self.toggled_files.remove(&file.path) {
                self.toggled_files.insert(file.path.clone());
            }
            if open {
                ui.push_id(("pr-file", idx), |ui| {
                    diff::file_diff(ui, file, store, false);
                });
                if let Some((answer_idx, answer)) = review {
                    for (issue_idx, issue) in answer.issues.iter().enumerate().filter(|(_, i)| i.file == file.path) {
                        let (word, color) = severity_style(issue.severity);
                        ui.add_space(4.0);
                        Frame::new().fill(p().raised).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(RichText::new(word).font(medium(12.0)).color(color));
                                ui.label(RichText::new(format!("line {} · from review", issue.line)).size(12.0).color(p().muted));
                                if let Some((delta_word, delta_color)) = delta_style(issue.delta) {
                                    ui.label(RichText::new(delta_word).font(medium(11.5)).color(delta_color));
                                }
                            });
                            ui.add(egui::Label::new(RichText::new(github::clean_text(&issue.comment, 2000)).color(p().text)).wrap());
                            if ui.small_button("Ask about it").clicked() {
                                self.finding = Some((answer_idx, issue_idx));
                                self.question = format!("How would I fix finding {} on line {}?", issue_idx + 1, issue.line);
                                self.tab = DetailTab::Overview;
                                focus = true;
                            }
                        });
                    }
                }
                for c in pull.pr.comments.iter().filter(|c| c.path == file.path) {
                    let Some((who, _, _)) = c.said.first() else { continue };
                    ui.add_space(4.0);
                    let shown = Frame::new().fill(p().raised).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new(github::one_line(who, 80)).font(medium(12.0)).color(p().text));
                            ui.label(RichText::new(c.place()).font(mono(11.5)).color(p().muted));
                            if c.answered {
                                chip(ui, p().faint, "Resolved");
                            }
                        });
                        for (_, _, text) in &c.said {
                            let clean = github::clean_text(text, 1536);
                            if !clean.is_empty() {
                                ui.add(egui::Label::new(RichText::new(clean).color(p().text)).wrap());
                            }
                        }
                    });
                    self.comment_link(ui, c, shown.response.rect);
                }
                ui.add_space(8.0);
            }
        }
        focus
    }

    /// Makes a review comment's card open it. A review's own text has no line to open.
    fn comment_link(&mut self, ui: &mut Ui, comment: &github::Comment, card: egui::Rect) {
        if comment.path.is_empty() {
            return;
        }
        let resp = ui.interact(card, ui.id().with(("comment", comment.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Open comment on {}", comment.place())));
        if resp.hovered() || resp.has_focus() {
            ui.painter().rect_stroke(card, 10, Stroke::new(1.0, p().faint), egui::StrokeKind::Inside);
        }
        if resp.clicked() {
            self.sub = Some(Sub::Comment(comment.id));
        }
    }

    fn checks_tab(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>) {
        if pull.pr.checks.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new("No checks reported.").color(p().muted));
            return;
        }
        for check in &pull.pr.checks {
            let (glyph, color) = check_mark(check.state);
            let failed = check.state == CheckState::Failed;
            let name = github::one_line(&check.name, 80);
            let resp = row_of(ui, 32.0, &name, false, 0.0, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                ui.label(ico(glyph).color(color));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if failed {
                        ui.label(ico(icon::CARET_RIGHT).color(p().faint));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&name).color(p().text)).truncate());
                    });
                });
            })
            .on_hover_text(if failed { format!("{name} (click for log)") } else { name.clone() });
            if failed && resp.clicked() {
                (self.sub, self.scrolled) = (Some(Sub::Check { name: check.name.clone(), link: check.link.clone() }), false);
            }
        }
        let open_pr = pull.pr.state == "OPEN";
        let broken = open_pr && (pull.pr.count(CheckState::Failed) > 0 || pull.pr.changes_requested && !pull.pr.open_comments(false).is_empty());
        if broken {
            ui.add_space(10.0);
            fix_button(ui, app, pull, &pull.pr, target, false);
            fix_retry(ui, app, &pull.pr.url, target);
        }
    }

    fn review_answer(
        &mut self,
        ui: &mut Ui,
        pull: &Arc<PullInfo>,
        state: &Session,
        index: usize,
        busy: bool,
        start: &mut Option<(Action, String)>,
    ) -> bool {
        let answer = &state.answers[index];
        let stale = answer.head != pull.pr.head;
        if stale {
            card(p().raised)
                .fill(p().warn.gamma_multiply(0.08))
                .stroke(Stroke::new(1.0, p().warn.gamma_multiply(0.45)))
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(ico(icon::WARNING).size(14.0).color(p().warn));
                        ui.add(egui::Label::new(RichText::new("New commits pushed").font(medium(13.5)).color(p().text)).truncate());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            chip(ui, p().warn, "Outdated");
                        });
                    });
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new("Re-review to update findings for the latest commit.").size(12.5).color(p().muted)).wrap());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let btn = egui::Button::new((
                            ico(icon::ARROWS_CLOCKWISE).size(13.0).color(p().on_accent),
                            RichText::new("Re-review").font(medium(12.0)).color(p().on_accent),
                        ))
                        .fill(p().accent)
                        .corner_radius(7)
                        .min_size(egui::vec2(0.0, 28.0));
                        if ui.add_enabled(!busy, btn).clicked() {
                            *start = Some((Action::Review, String::new()));
                        }
                    }));
                });
            return false;
        }
        if answer.cut {
            ui.colored_label(p().warn, "Large diff cut short. This answer covers only the first part.");
            ui.add_space(4.0);
        }
        if answer.skipped > 0 {
            ui.label(RichText::new(format!("Left out, outside the diff: {}", answer.skipped)).size(12.0).color(p().muted));
            ui.add_space(4.0);
        }
        let open_count = answer.issues.len();
        let fixed_count = answer.fixed.len();
        if open_count == 0 && fixed_count == 0 {
            card(p().raised).inner_margin(12).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.add(provider_logo(answer.by, 14.0));
                    ui.label(RichText::new("Review").font(medium(14.0)).color(p().text));
                    ui.label(RichText::new(answer.by.short_label()).size(12.0).color(p().muted));
                });
                ui.add_space(4.0);
                ui.label(RichText::new("No findings in the reviewed lines.").color(p().muted));
            });
            return false;
        }
        if open_count == 0 {
            card(p().raised)
                .fill(p().good.gamma_multiply(0.08))
                .stroke(Stroke::new(1.0, p().good.gamma_multiply(0.36)))
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(ico(icon::CHECK_CIRCLE).size(14.0).color(p().good));
                        ui.add(egui::Label::new(RichText::new("All findings fixed").font(medium(13.5)).color(p().text)).truncate());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            chip(ui, p().good, "0 open");
                        });
                    });
                });
            ui.add_space(8.0);
            findings_list(ui, |ui| {
                for (n, fixed) in answer.fixed.iter().enumerate() {
                    if n > 0 {
                        finding_divider(ui);
                    }
                    fixed_row(ui, fixed);
                }
            });
            return false;
        }
        let mut focus = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add(provider_logo(answer.by, 14.0));
            ui.label(RichText::new("Findings").font(medium(13.5)).color(p().text));
            let summary = if answer.repeat {
                format!("{open_count} open · {fixed_count} fixed")
            } else {
                format!("{open_count} found")
            };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(summary).size(12.0).color(p().faint)).truncate());
            });
        });
        ui.add_space(6.0);
        let filter = if answer.repeat {
            findings_filter_bar(ui, &mut self.findings_filter, open_count, fixed_count);
            ui.add_space(6.0);
            self.findings_filter
        } else {
            FindingsFilter::All
        };
        let show_open = filter != FindingsFilter::Fixed;
        let show_fixed = answer.repeat && filter != FindingsFilter::Open && fixed_count > 0;
        if show_open {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                for severity in [Severity::Bug, Severity::Risk, Severity::Note] {
                    let (word, color) = severity_style(severity);
                    let n = answer.issues.iter().filter(|i| i.severity == severity).count();
                    chip(ui, color, &format!("{word} · {n}"));
                }
            });
            ui.add_space(6.0);
        }
        findings_list(ui, |ui| {
            let mut drawn = 0;
            if show_open {
                for (n, issue) in answer.issues.iter().enumerate() {
                    if drawn > 0 {
                        finding_divider(ui);
                    }
                    drawn += 1;
                    let (sev_word, sev_color) = severity_style(issue.severity);
                    let dot_color = delta_style(issue.delta).map_or(sev_color, |(_, c)| c);
                    Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 18.0), Sense::hover());
                            ui.painter().circle_filled(egui::pos2(dot_rect.center().x, dot_rect.top() + 8.0), 4.0, dot_color);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.set_max_width(ui.available_width());
                                ui.add(egui::Label::new(RichText::new(&issue.comment).size(12.5).color(p().text)).wrap());
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 2.0);
                                    ui.add(egui::Label::new(RichText::new(format!("{}:{}", issue.file, issue.line)).font(mono(11.0)).color(p().faint)).wrap());
                                    ui.label(RichText::new(sev_word).font(medium(11.0)).color(sev_color));
                                    if let Some((delta_word, delta_color)) = delta_style(issue.delta) {
                                        let resp = ui.label(RichText::new(delta_word).font(medium(11.5)).color(delta_color));
                                        if issue.delta == Delta::Moved
                                            && let Some(from) = issue.moved_from
                                        {
                                            resp.on_hover_text(format!("Moved from line {from}"));
                                        }
                                    }
                                });
                                let id = ui.id().with(("lines", n));
                                let mut show = ui.data(|d| d.get_temp::<bool>(id).unwrap_or_default());
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                                    if !issue.lines.is_empty() && ui.small_button(if show { "Hide lines" } else { "Show lines" }).clicked() {
                                        show = !show;
                                        ui.data_mut(|d| d.insert_temp(id, show));
                                    }
                                    if ui.small_button("Ask about it").clicked() {
                                        self.finding = Some((index, n));
                                        self.question = format!("How would I fix finding {} on line {}?", n + 1, issue.line);
                                        focus = true;
                                    }
                                });
                                if show && !issue.lines.is_empty() {
                                    ui.add_space(2.0);
                                    Frame::new().fill(p().code_bg).corner_radius(6).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        for (line, text) in &issue.lines {
                                            let ink = match text.as_bytes().first() {
                                                Some(b'+') => p().good,
                                                Some(b'-') => p().bad,
                                                _ => p().muted,
                                            };
                                            ui.add(egui::Label::new(RichText::new(format!("{line:>4} {text}")).font(mono(11.0)).color(ink)).wrap());
                                        }
                                    });
                                }
                            });
                        });
                    });
                }
            }
            if show_fixed {
                for fixed in &answer.fixed {
                    if drawn > 0 {
                        finding_divider(ui);
                    }
                    drawn += 1;
                    fixed_row(ui, fixed);
                }
            }
            if drawn == 0 {
                Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(RichText::new("No fixed findings yet.").size(12.5).color(p().faint));
                });
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(url) = state.posted.get(&index) {
                    ui.hyperlink_to("Posted on GitHub", url);
                } else if !state.posting && ui.add(primary_button("Preview post…")).clicked() {
                    self.preview = Some(Preview::new(pull.clone(), index, answer));
                }
            });
        });
        focus
    }

    fn answer(&mut self, ui: &mut Ui, pull: &Arc<PullInfo>, state: &Session, index: usize, answer: &Answer) -> bool {
        ui.horizontal_wrapped(|ui| {
            let title = match answer.action {
                Action::Explain => "Explanation",
                Action::Review => "Review",
                Action::Describe => "Draft",
                Action::Ask(_) => "Answer",
            };
            ui.label(RichText::new(title).font(medium(15.0)).color(p().text));
            ui.label(RichText::new(answer.by.short_label()).size(12.0).color(p().muted));
        });
        let stale = answer.head != pull.pr.head;
        if stale {
            ui.colored_label(p().warn, "This PR has new commits since this answer.");
        }
        if answer.cut {
            ui.colored_label(p().warn, "Large diff cut short. This answer covers only the first part.");
        }
        if answer.skipped > 0 {
            ui.label(RichText::new(format!("Left out, outside the diff: {}", answer.skipped)).size(12.0).color(p().muted));
        }
        if !answer.question.is_empty() {
            ui.add(egui::Label::new(RichText::new(&answer.question).font(medium(13.0))).wrap());
        }
        ui.add(egui::Label::new(&answer.text).wrap().selectable(true));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if answer.action == Action::Describe && ui.button("Copy").clicked() {
                ui.ctx().copy_text(answer.text.clone());
            }
            if let Some(url) = state.posted.get(&index) {
                ui.hyperlink_to("Posted on GitHub", url);
            } else if !state.posting && ui.button("Preview post…").clicked() {
                self.preview = Some(Preview::new(pull.clone(), index, answer));
            }
        });
        false
    }
}

fn findings_list(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(p().page)
        .stroke(Stroke::new(1.0, p().line))
        .corner_radius(10)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            body(ui);
        });
}

fn finding_divider(ui: &mut Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, p().line));
}

fn fixed_row(ui: &mut Ui, fixed: &helper::FixedIssue) {
    Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 18.0), Sense::hover());
            ui.painter().circle_filled(egui::pos2(dot_rect.center().x, dot_rect.top() + 8.0), 4.0, p().good);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.set_max_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(&fixed.comment).size(12.5).color(p().faint)).wrap());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 2.0);
                    ui.add(egui::Label::new(RichText::new(format!("{}:{}", fixed.file, fixed.line)).font(mono(11.0)).color(p().faint)).wrap());
                    ui.label(RichText::new("Fixed").font(medium(11.5)).color(p().good)).on_hover_text("The latest review did not raise this again");
                });
            });
        });
    });
}

fn findings_filter_bar(ui: &mut Ui, filter: &mut FindingsFilter, open: usize, fixed: usize) {
    let options = [
        (FindingsFilter::All, format!("All ({})", open + fixed)),
        (FindingsFilter::Open, format!("Open ({open})")),
        (FindingsFilter::Fixed, format!("Fixed ({fixed})")),
    ];
    let font = medium(11.5);
    let inner_w = (ui.available_width() - 6.0).max(1.0);
    let widest = options
        .iter()
        .map(|(_, label)| ui.painter().layout_no_wrap(label.clone(), font.clone(), p().muted).size().x + 12.0)
        .fold(0.0_f32, f32::max);
    let col_w = ((inner_w - 4.0) / 3.0).max(1.0);
    Frame::new().fill(p().tint).corner_radius(9).inner_margin(3).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        if col_w >= widest {
            let (track, _) = ui.allocate_exact_size(egui::vec2(inner_w, 26.0), Sense::hover());
            for (idx, (value, label)) in options.iter().enumerate() {
                let active = *filter == *value;
                let left = track.left() + idx as f32 * (col_w + 2.0);
                let rect = egui::Rect::from_min_size(egui::pos2(left, track.top()), egui::vec2(col_w, 26.0));
                let resp = ui.interact(rect, ui.id().with(("findings-filter", idx)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if active {
                    ui.painter().rect_filled(rect, 7, p().raised);
                    ui.painter().rect_stroke(rect, 7, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 7, p().wash);
                }
                let galley = ui.painter().layout_no_wrap(label.clone(), font.clone(), if active { p().text } else { p().muted });
                let pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0);
                ui.painter().galley(pos, galley, if active { p().text } else { p().muted });
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, active, label.clone()));
                if resp.clicked() {
                    *filter = *value;
                }
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                for (value, label) in options {
                    let active = *filter == value;
                    let btn = egui::Button::new(RichText::new(label).font(font.clone()).color(if active { p().text } else { p().muted }))
                        .fill(if active { p().raised } else { Color32::TRANSPARENT })
                        .stroke(if active { Stroke::new(1.0, p().line) } else { Stroke::NONE })
                        .corner_radius(7)
                        .min_size(egui::vec2(0.0, 24.0));
                    if ui.add(btn).clicked() {
                        *filter = value;
                    }
                }
            });
        }
    });
}

fn delta_style(delta: Delta) -> Option<(&'static str, Color32)> {
    match delta {
        Delta::Plain => None,
        Delta::New => Some(("New", p().bad)),
        Delta::Back => Some(("Back", p().orange)),
        Delta::Moved => Some(("Moved", p().faint)),
    }
}

fn severity_style(severity: Severity) -> (&'static str, Color32) {
    match severity {
        Severity::Bug => ("Bug", p().bad),
        Severity::Risk => ("Risk", p().warn),
        Severity::Note => ("Note", p().link),
    }
}

fn comment_dialog(ctx: &egui::Context, pull: &PullInfo, text: &mut String, previewing: &mut bool, cleaned: &mut bool, reply: bool) -> (bool, bool) {
    let (mut cancel, mut send) = (false, false);
    let pr = &pull.pr;
    let (_, owner, repo) = github::repo_of(&pr.url).unwrap();
    let modal = dialog(ctx, egui::Id::new(("comment-pull", &pr.url))).show(ctx, |ui| {
        ui.set_width((ctx.content_rect().width() - 80.0).clamp(240.0, 500.0));
        ui.label(RichText::new(format!("{owner}/{repo} #{}", pr.number)).font(medium(16.0)));
        if *previewing {
            ui.label(format!("Confirm this {} before posting it as your GitHub account.", if reply { "reply" } else { "comment" }));
            egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.4).show(ui, |ui| {
                Frame::new().fill(p().page).stroke(Stroke::new(1.0, p().line)).corner_radius(8).inner_margin(10).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(text.as_str()).color(p().text)).wrap());
                });
            });
            if *cleaned {
                ui.colored_label(p().warn, "Text adjusted for mentions, hidden comments or length. Check the updated preview.");
            }
            ui.horizontal_wrapped(|ui| {
                cancel = ui.button("Cancel").clicked();
                if ui.button("Edit").clicked() {
                    *previewing = false;
                    *cleaned = false;
                }
                let post = ui.add_enabled(!text.trim().is_empty(), primary_button(if reply { "Post reply" } else { "Post comment" }));
                if post.clicked() && !post.double_clicked() {
                    let safe = github::post_text(text, 32_000);
                    *cleaned = safe != *text;
                    *text = safe;
                    send = !*cleaned && !text.is_empty();
                }
            });
        } else {
            ui.label(if reply { "Write a reply to preview before posting." } else { "Write a comment to preview before posting." });
            ui.add(
                egui::TextEdit::multiline(text)
                    .hint_text("Write your comment…")
                    .margin(Margin::symmetric(10, 8))
                    .desired_width(f32::INFINITY)
                    .desired_rows(4),
            );
            ui.horizontal_wrapped(|ui| {
                cancel = ui.button("Cancel").clicked();
                if ui.add_enabled(!text.trim().is_empty(), primary_button("Preview…")).clicked() {
                    let safe = github::post_text(text, 32_000);
                    *cleaned = safe != *text;
                    *text = safe;
                    if !text.is_empty() {
                        *previewing = true;
                    }
                }
            });
        }
    });
    let close = cancel || modal.should_close();
    (close, send && !close)
}

fn confirm(ctx: &egui::Context, preview: &mut Preview, answer: &Answer, cleaned: &mut bool) -> (bool, bool) {
    let (mut cancel, mut send) = (false, false);
    let pull = preview.pull.clone();
    let pr = &pull.pr;
    let (_, owner, repo) = github::repo_of(&pr.url).unwrap();
    let modal = dialog(ctx, egui::Id::new(("post-pull", &pr.url, preview.index))).show(ctx, |ui| {
        ui.set_width((ctx.content_rect().width() - 80.0).clamp(240.0, 500.0));
        ui.label(RichText::new(format!("{owner}/{repo} #{}", pr.number)).font(medium(16.0)));
        let verb = if preview.title.is_some() {
            ui.colored_label(p().warn, "This replaces the current title and description on GitHub.");
            "Replace title and description"
        } else if answer.action == Action::Review {
            ui.label("Post the selected comments as one GitHub review. This won’t approve the PR or request changes.");
            "Post review"
        } else {
            ui.label("Post this comment on the pull request as your GitHub account.");
            "Post comment"
        };
        egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.5).show(ui, |ui| {
            if let Some(title) = &mut preview.title {
                heading(ui, "Current title and description");
                ui.add(egui::Label::new(&pr.title).wrap());
                ui.add(egui::Label::new(&preview.pull.body).wrap());
                heading(ui, "New title and description");
                ui.add(egui::TextEdit::singleline(title).margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY));
            }
            ui.add(egui::TextEdit::multiline(&mut preview.body).margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY).desired_rows(3));
            for (issue, (include, text)) in answer.issues.iter().zip(&mut preview.comments) {
                ui.checkbox(include, format!("{}:{} ({})", issue.file, issue.line, if issue.deleted { "old" } else { "new" }));
                ui.add_enabled(*include, egui::TextEdit::multiline(text).margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY).desired_rows(2));
            }
        });
        if *cleaned {
            ui.colored_label(p().warn, "Text adjusted for mentions, hidden comments or length. Check the updated preview.");
        }
        ui.horizontal_wrapped(|ui| {
            cancel = ui.button("Cancel").clicked();
            let enabled = !preview.body.trim().is_empty()
                && preview.title.as_ref().is_none_or(|s| !s.trim().is_empty())
                && (preview.comments.is_empty()
                    || preview.comments.iter().any(|(yes, _)| *yes)
                        && preview.comments.iter().all(|(yes, s)| !*yes || !s.trim().is_empty()));
            let post = ui.add_enabled(enabled, primary_button(verb));
            if post.clicked() && !post.double_clicked() {
                *cleaned = preview.clean();
                send = !*cleaned;
            }
        });
    });
    let close = cancel || modal.should_close();
    (close, send && !close)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull() -> PullInfo {
        PullInfo {
            pr: Pr {
                number: 42,
                title: "Keep the project list in sync when branches change".into(),
                url: "https://github.com/team/repo/pull/42".into(),
                head: "abc".into(),
                state: "OPEN".into(),
                ..Default::default()
            },
            author: "long-name-with-many-more-characters".into(),
            added: 1234,
            removed: 61,
            ..Default::default()
        }
    }

    #[test]
    fn pull_states_have_words_and_matching_colors() {
        let mut pr = pull().pr;
        let check = |pr: &Pr, color, text| assert_eq!((status(pr).1, status(pr).2), (color, text));
        check(&pr, p().good, "Open");
        pr.clear = true;
        check(&pr, p().good, "Ready to merge");
        pr.draft = true;
        check(&pr, p().faint, "Draft");
        pr.draft = false;
        pr.changes_requested = true;
        check(&pr, p().warn, "Changes requested");
        pr.conflicting = true;
        check(&pr, p().warn, "Conflicts");
        pr.conflicting = false;
        pr.changes_requested = false;
        pr.checks.push(crate::git::Check { state: CheckState::Pending, name: "CI".into(), link: String::new() });
        check(&pr, p().warn, "Checks running");
        pr.checks[0].state = CheckState::Failed;
        check(&pr, p().bad, "Checks failed");
        pr.state = "MERGED".into();
        check(&pr, p().merged, "Merged");
        pr.state = "CLOSED".into();
        check(&pr, p().bad, "Closed");
    }

    #[test]
    fn slash_opens_the_helper_without_starting_a_thread_or_posting() {
        let dir = crate::core::tests::TestDir::new();
        let (core, id) = crate::core::tests::thread(&dir);
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.project = Some(core.lock().thread(&id).unwrap().project.clone());
        app.thread = Some(id.clone());
        app.sync_draft();
        app.draft = "/leo:pr-ask #42 What changed?".into();
        app.send();
        assert!(app.editor.tab == changes::RightTab::Pulls && app.show_changes);
        let d = app.pull_browser.detail.unwrap();
        assert_eq!(d.number, Some(42));
        assert_eq!(d.command, Some((Action::Ask(None), "What changed?".into())));
        assert!(d.preview.is_none() && app.draft.is_empty());
        assert_eq!(core.lock().threads.len(), 1);
        assert!(core.lock().thread(&id).unwrap().items.is_empty());
    }

    #[test]
    fn list_and_detail_fit_and_render_model_links_as_plain_text() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.project = Some(project.clone());
        app.signed_in = [true; 3];
        let info = Arc::new(pull());
        let session = core.pull_session(&project, &info.pr.url);
        let mut closed = pull();
        closed.pr.state = "MERGED".into();
        closed.pr.number = 43;
        closed.pr.title = "Fix sign-in on startup".into();
        closed.pr.url = "https://github.com/team/repo/pull/43".into();
        let mut browser = Browser::default();
        browser.sync(project.clone(), None);
        browser.list = Some(Ok(vec![pull(), closed]));
        browser.stale = false;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let draw = |app: &mut App, browser: &mut Browser, width: f32| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.0))),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                Frame::new().inner_margin(Margin::symmetric(12, 0)).show(ui, |ui| browser.show(ui, app, None, &[], false));
                assert!(ui.min_rect().right() <= width + 1.0, "{:?}", ui.min_rect());
            });
            assert!(out.platform_output.commands.is_empty());
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let text = "![image](https://example.org/pixel) [link](https://example.org)";
        for (width, theme) in [(320.0, "dark"), (450.0, "light")] {
            crate::theme::follow_system(&ctx, theme, true);
            browser.detail = None;
            let list = draw(&mut app, &mut browser, width);
            assert!(list.contains("Recently closed") && list.contains("Merged"), "{list}");
            browser.detail = Some(Detail {
                pull: Some(info.clone()),
                url: Some(info.pr.url.clone()),
                checked: Some(Instant::now()),
                ..Default::default()
            });
            session.lock().unwrap().answers = vec![Arc::new(Answer {
                action: Action::Explain,
                by: Provider::Claude,
                head: "old".into(),
                cut: true,
                question: String::new(),
                text: text.into(),
                issues: vec![],
                skipped: 0,
                repeat: false,
                fixed: vec![],
            })];
            let detail = draw(&mut app, &mut browser, width);
            assert!(
                detail.contains("Explain") && detail.contains("new commits") && detail.contains(text) && detail.contains("Ask"),
                "{detail}"
            );
            let review = Arc::new(Answer {
                action: Action::Review,
                by: Provider::Codex,
                head: "abc".into(),
                cut: false,
                question: String::new(),
                text: String::new(),
                issues: vec![helper::Issue {
                    severity: Severity::Bug,
                    file: "src/ui/an_unusually_long_path_that_needs_to_wrap_on_a_narrow_panel.rs".into(),
                    line: 87,
                    comment: "An empty selection still starts a job.".into(),
                    deleted: false,
                    lines: vec![(87, "+start();".into())],
                    code_line: "start();".into(),
                    delta: Delta::New,
                    moved_from: None,
                }],
                skipped: 1,
                repeat: false,
                fixed: vec![],
            });
            session.lock().unwrap().answers = vec![review.clone()];
            let finding = draw(&mut app, &mut browser, width);
            assert!(finding.contains("Bug") && finding.contains("Ask about it") && finding.contains("Show lines"), "{finding}");
            browser.detail.as_mut().unwrap().preview = Some(Preview::new(info.clone(), 0, &review));
            draw(&mut app, &mut browser, width);
            let modal = draw(&mut app, &mut browser, width);
            assert!(modal.contains("team/repo #42") && modal.contains("Cancel") && modal.contains("Post review"), "{modal}");
            assert!(core.pull_session(&project, "other").lock().unwrap().answers.is_empty());
            assert!(core.pull_session("other", &info.pr.url).lock().unwrap().answers.is_empty());
        }
    }

    #[test]
    fn a_view_opened_while_the_panel_draws_is_kept_and_so_is_its_reply_draft() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.project = Some(project.clone());
        app.pull_browser.sync(project, None);
        let url = "https://github.com/team/repo/pull/42".to_string();

        app.with_pull_browser(|_, app| app.open_failed_check(url.clone(), "test".into(), String::new()));
        let detail = app.pull_browser.detail.as_mut().expect("the click's view survives the draw");
        assert_eq!(detail.sub, Some(Sub::Check { name: "test".into(), link: String::new() }));

        detail.replies.insert(1, "half a reply".into());
        app.open_review_comment(url, 1);
        let detail = app.pull_browser.detail.as_ref().unwrap();
        assert_eq!((detail.sub.clone(), detail.replies[&1].as_str()), (Some(Sub::Comment(1)), "half a reply"));
    }

    #[test]
    fn detail_tabs_render_cleanly_at_narrow_width_and_keep_content_inert() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.project = Some(project.clone());
        app.signed_in = [true; 3];
        let mut info = pull();
        info.pr.branch = "feature/retry".into();
        info.pr.base = "main".into();
        info.pr.clear = true;
        info.body = "Uploads retry.\u{1b}[31m![img](https://evil.example/x)".into();
        info.comments = vec![github::PullComment { author: "sam".into(), body: "Should cancel retry?<!-- hide -->".into(), created_at: Some(crate::core::unix_now() - 7200) }];
        info.pr.checks = vec![
            crate::git::Check { name: "test".into(), state: CheckState::Failed, link: String::new() },
            crate::git::Check { name: "clippy".into(), state: CheckState::Passed, link: String::new() },
        ];
        info.pr.comments = vec![github::Comment {
            id: 1,
            path: "src/upload.rs".into(),
            line: Some(4),
            answered: false,
            said: vec![("mira".into(), true, "Check cancelled state.".into())],
            times: vec![Some(crate::core::unix_now() - 7200)],
            hunk: "@@ -1,3 +1,4 @@\n fn send() {\n+    retry();".into(),
        }];
        let info = Arc::new(info);
        let diff_raw = "diff --git a/src/upload.rs b/src/upload.rs\n--- a/src/upload.rs\n+++ b/src/upload.rs\n@@ -1,3 +1,4 @@\n fn send() {\n-    post();\n+    retry();\n+    ok();\n }\n";
        let mut browser = Browser::default();
        browser.sync(project.clone(), None);
        let mut detail = Detail {
            number: Some(42),
            url: Some(info.pr.url.clone()),
            pull: Some(info.clone()),
            checked: Some(Instant::now()),
            diff_head: Some(info.pr.head.clone()),
            diff: Some(Ok((crate::git::parse_diff(diff_raw), false))),
            check_logs_head: Some(info.pr.head.clone()),
            check_logs: HashMap::from([("test\n".into(), Ok(CheckLog { log: "running 2 tests\nassertion failed: retries == 3".into(), seconds: Some(130), failed_steps: 1, ..Default::default() }))]),
            confirm_merge: Some((42, "abc".into())),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let draw = |app: &mut App, browser: &mut Browser, width: f32| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.0))),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                Frame::new().inner_margin(Margin::symmetric(12, 0)).show(ui, |ui| browser.show(ui, app, None, &[], false));
                assert!(ui.min_rect().right() <= width + 1.0, "{:?}", ui.min_rect());
            });
            assert!(out.platform_output.commands.is_empty());
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        for width in [200.0, 320.0] {
            detail.tab = DetailTab::Overview;
            browser.detail = Some(detail);
            let overview = draw(&mut app, &mut browser, width);
            assert!(overview.contains("feature/retry") && overview.contains("Uploads retry.") && !overview.contains('\u{1b}') && !overview.contains("<!--"), "{overview}");
            assert!(overview.contains("sam") && overview.contains("Comment") && overview.contains("Confirm merge"), "{overview}");
            detail = browser.detail.take().unwrap();

            detail.tab = DetailTab::Changes;
            browser.detail = Some(detail);
            let changes = draw(&mut app, &mut browser, width);
            assert!(changes.contains("src/upload.rs") && changes.contains("retry()") && changes.contains("Check cancelled state."), "{changes}");
            detail = browser.detail.take().unwrap();

            detail.tab = DetailTab::Checks;
            browser.detail = Some(detail);
            let checks = draw(&mut app, &mut browser, width);
            assert!(checks.contains("test") && checks.contains("clippy") && checks.contains("Fix with an agent"), "{checks}");
            detail = browser.detail.take().unwrap();

            detail.sub = Some(Sub::Check { name: "test".into(), link: String::new() });
            browser.detail = Some(detail);
            draw(&mut app, &mut browser, width);
            let log = draw(&mut app, &mut browser, width);
            assert!(log.contains("Check log") && log.contains("2m 10s") && log.contains("assertion failed: retries == 3") && log.contains("Fix with an agent"), "{log}");
            detail = browser.detail.take().unwrap();

            detail.sub = Some(Sub::Comment(1));
            detail.replies.insert(1, "Yes".into());
            browser.detail = Some(detail);
            draw(&mut app, &mut browser, width);
            let comment = draw(&mut app, &mut browser, width);
            assert!(comment.contains("#42") && comment.contains("retry();") && comment.contains("Check cancelled state.") && comment.contains("Preview reply"), "{comment}");
            detail = browser.detail.take().unwrap();
            detail.sub = None;
        }
        detail.tab = DetailTab::Overview;
        detail.comment_draft = Some(("hello @team <!--no-->".into(), true, true));
        detail.reply_to = None;
        browser.detail = Some(detail);
        draw(&mut app, &mut browser, 320.0);
        let modal = draw(&mut app, &mut browser, 320.0);
        assert!(modal.contains("Post comment") && modal.contains("Edit") && modal.contains("adjusted"), "{modal}");

        app.open_pull("https://github.com/team/repo/pull/99".into());
        assert!(app.editor.tab == changes::RightTab::Pulls && app.show_changes);
        assert_eq!(app.pull_browser.detail.unwrap().number, Some(99));
    }

    #[test]
    fn findings_states_render_repeat_first_clean_and_stale() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.project = Some(project.clone());
        app.signed_in = [true; 3];
        let info = Arc::new(pull());
        let session = core.pull_session(&project, &info.pr.url);
        let mut browser = Browser::default();
        browser.sync(project, None);
        browser.detail = Some(Detail {
            number: Some(42),
            url: Some(info.pr.url.clone()),
            pull: Some(info.clone()),
            checked: Some(Instant::now()),
            ..Default::default()
        });
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let draw = |app: &mut App, browser: &mut Browser, width: f32| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.0))),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                Frame::new().inner_margin(Margin::symmetric(12, 0)).show(ui, |ui| browser.show(ui, app, None, &[], false));
                assert!(ui.min_rect().right() <= width + 1.0, "{:?}", ui.min_rect());
            });
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        let make_issue = |line, delta, moved_from, comment: &str| helper::Issue {
            severity: Severity::Bug,
            file: "upload.rs".into(),
            line,
            comment: comment.into(),
            deleted: false,
            lines: vec![(line, "+send();".into())],
            code_line: "send();".into(),
            delta,
            moved_from,
        };
        let fixed_issue = helper::FixedIssue {
            severity: Severity::Risk,
            file: "tests.rs".into(),
            line: 112,
            comment: "Timing test".into(),
            deleted: false,
        };

        session.lock().unwrap().answers = vec![Arc::new(Answer {
            action: Action::Review,
            by: Provider::Codex,
            head: "abc".into(),
            cut: false,
            question: String::new(),
            text: String::new(),
            issues: vec![
                make_issue(42, Delta::New, None, "New problem"),
                make_issue(18, Delta::Back, None, "Returned problem"),
                make_issue(94, Delta::Moved, Some(80), "Moved problem"),
                make_issue(10, Delta::Plain, None, "Unchanged problem"),
            ],
            skipped: 0,
            repeat: true,
            fixed: vec![fixed_issue.clone()],
        })];
        let repeat = draw(&mut app, &mut browser, 320.0);
        for expected in ["Findings", "4 open · 1 fixed", "All (5)", "Open (4)", "Fixed (1)", "New", "Back", "Moved", "Fixed", "Timing test"] {
            assert!(repeat.contains(expected), "missing {expected} in {repeat}");
        }

        session.lock().unwrap().answers = vec![Arc::new(Answer {
            action: Action::Review,
            by: Provider::Codex,
            head: "abc".into(),
            cut: false,
            question: String::new(),
            text: String::new(),
            issues: vec![],
            skipped: 0,
            repeat: true,
            fixed: vec![fixed_issue],
        })];
        let clean = draw(&mut app, &mut browser, 320.0);
        assert!(clean.contains("All findings fixed") && clean.contains("0 open") && clean.contains("Fixed"), "{clean}");

        session.lock().unwrap().answers = vec![Arc::new(Answer {
            action: Action::Review,
            by: Provider::Codex,
            head: "older".into(),
            cut: false,
            question: String::new(),
            text: String::new(),
            issues: vec![make_issue(1, Delta::New, None, "Old finding")],
            skipped: 0,
            repeat: false,
            fixed: vec![],
        })];
        let stale = draw(&mut app, &mut browser, 320.0);
        assert!(stale.contains("New commits pushed") && stale.contains("Outdated") && stale.contains("Re-review"), "{stale}");
    }
}

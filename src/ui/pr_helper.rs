use super::*;
use crate::core::pr_helper::{self as helper, Action, Answer, Preview, Session, Severity, Target};
use crate::git::{CheckState, Pr};
use crate::github::{self, PullInfo};
use activity::heading;
use details::take;
use sprites::{Pose, sprite};

#[derive(Default)]
pub(super) struct Browser {
    owner: Option<(String, Option<String>)>,
    list: Option<Result<Vec<PullInfo>, String>>,
    listing: Option<Job<Result<Vec<PullInfo>, String>>>,
    limit: usize,
    stale: bool,
    detail: Option<Detail>,
}

#[derive(Default)]
struct Detail {
    number: Option<u64>,
    url: Option<String>,
    command: Option<(Action, String)>,
    pull: Option<Arc<PullInfo>>,
    loading: Option<Job<Result<PullInfo, String>>>,
    checked: Option<Instant>,
    error: Option<String>,
    question: String,
    finding: Option<(usize, usize)>,
    to_top: bool,
    preview: Option<Preview>,
    cleaned: bool,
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
        self.pull_browser.detail = Some(Detail { number, command: Some((action, question)), ..Default::default() });
        self.editor.tab = changes::RightTab::Pulls;
        self.set_panel(true);
        true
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
                    guide(ui, true, "Reading pull requests…");
                }
                Some(Err(e)) => {
                    ui.colored_label(p().bad, e);
                    refresh |= ui.button("Try again").clicked();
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
            let home = pulls.first().map(|p| &p.pr.url).or_else(|| branch.map(|pr| &pr.url));
            for link in links {
                if let Some(info) = pulls.iter().find(|p| p.pr.url == *link) {
                    if pull_row(ui, info) {
                        picked = Some(link.clone());
                    }
                    continue;
                }
                let short = link.trim_start_matches("https://github.com/").replace("/pull/", " #");
                let same = home.is_some_and(|url| matches!(github::pasted(link, url), Some(Ok(_))));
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
        ui.horizontal(|ui| {
            back = ui.button((ico(icon::ARROW_LEFT), "Back")).clicked();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(url) = &self.url
                    && ui.button((ico(icon::GITHUB_LOGO), "GitHub")).clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                if icon_button(ui, icon::ARROWS_CLOCKWISE, "Refresh pull request", false, self.loading.is_none()).clicked() {
                    self.checked = None;
                }
            });
        });
        if back {
            return true;
        }
        if let Some(result) = self.loading.as_ref().and_then(take) {
            self.loading = None;
            self.checked = Some(Instant::now());
            match result {
                Ok(info) if self.url.as_ref().is_none_or(|url| url.eq_ignore_ascii_case(&info.pr.url)) => {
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
            && self.loading.is_none()
            && self.checked.is_none_or(|at| self.error.is_none() && at.elapsed() > Duration::from_secs(60))
        {
            let (cwd, number) = (target.cwd.clone(), self.number);
            self.loading = Some(spawn_job(ui.ctx(), move || github::pull_view(&cwd, number)));
        }
        if let Some(error) = &self.error {
            ui.colored_label(p().bad, error);
            if ui.button("Try again").clicked() {
                self.checked = None;
            }
            if self.pull.is_none() {
                return false;
            }
        }
        let Some(pull) = self.pull.clone() else {
            guide(ui, true, "Reading this pull request…");
            return false;
        };
        let signed = app.signed_in();
        let session = app.core.pull_session(&target.project, &pull.pr.url);
        if let Some(question) = session.lock().unwrap().unsent.take()
            && self.question.is_empty()
        {
            self.question = question;
        }
        let state = session.lock().unwrap().clone();
        let busy = state.running.is_some() || state.posting;
        let mut start = self.command.take();
        let mut focus = false;
        let height = (ui.available_height() - 76.0).max(50.0);
        let mut scroll = egui::ScrollArea::vertical().id_salt(("pull-detail", &pull.pr.url)).max_height(height).auto_shrink([false, false]);
        if std::mem::take(&mut self.to_top) || start.is_some() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show(ui, |ui| {
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(&pull.pr.title).font(medium(17.0)).color(p().text)).wrap());
            meta(ui, &pull);
            ui.add_space(6.0);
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
                ui.spacing_mut().item_spacing.x = 5.0;
                for (action, glyph) in
                    [(Action::Explain, icon::BOOK_OPEN), (Action::Review, icon::MAGNIFYING_GLASS), (Action::Describe, icon::PENCIL_SIMPLE)]
                {
                    let primary = action == Action::Explain;
                    let color = if primary { p().on_accent } else { p().text };
                    let button =
                        egui::Button::new((ico(glyph).size(14.0).color(color), RichText::new(action.label()).size(12.5).color(color)))
                            .fill(if primary { p().accent } else { p().tint })
                            .corner_radius(8)
                            .min_size(egui::vec2(0.0, 30.0));
                    let response = ui.add_enabled(!busy, button);
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !busy, action.label()));
                    if response.clicked() && !response.double_clicked() {
                        start = Some((action, String::new()));
                    }
                }
                let chosen = options.iter().find(|(by, _)| *by == selected).map_or("Auto", |(_, label)| *label);
                let mut changed = false;
                if ui.available_size_before_wrap().x < 92.0 {
                    ui.end_row();
                }
                egui::ComboBox::from_id_salt("pr-provider")
                    .width(72.0)
                    .selected_text(RichText::new(chosen).size(12.5).color(p().muted))
                    .show_ui(ui, |ui| {
                        for &(by, label) in &options {
                            changed |= ui.selectable_value(&mut selected, by, label).changed();
                        }
                    })
                    .response
                    .on_hover_text("Which agent answers");
                if changed {
                    settings.pr_provider = selected;
                    app.core.save_settings(settings.clone());
                }
            });
            if let Some(action) = state.running {
                guide(ui, true, &format!("{} · Reading the diff…", action.label()));
            } else if state.answers.is_empty() && state.error.is_none() {
                guide(ui, false, "Start with Explain for a reading order, or ask about a specific change below.");
            }
            if let Some(error) = &state.error {
                ui.colored_label(p().bad, error);
            }
            if state.posting {
                guide(ui, true, "Sending to GitHub…");
            }
            if let Some((preview, error)) = &state.failed_post {
                ui.colored_label(p().bad, error);
                if ui.button("Reopen preview").clicked() {
                    self.preview = Some(preview.clone());
                }
            }
            for (index, answer) in state.answers.iter().enumerate().rev() {
                ui.add_space(8.0);
                ui.push_id(index, |ui| {
                    card(p().raised).inner_margin(12).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        focus |= self.answer(ui, &pull, &state, index, answer);
                    });
                });
            }
        });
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
        if let Some((action, question)) = start {
            app.core.answer_pull(target.clone(), pull, action, question, signed);
        }
        if let Some(preview) = &mut self.preview {
            let (close, send) = confirm(ui.ctx(), preview, &state.answers[preview.index], &mut self.cleaned);
            if send {
                self.to_top = true;
                app.core.post_pull(target, preview.clone());
            }
            if close || send {
                self.preview = None;
                self.cleaned = false;
            }
        }
        false
    }

    fn answer(&mut self, ui: &mut Ui, pull: &Arc<PullInfo>, state: &Session, index: usize, answer: &Answer) -> bool {
        let mut focus = false;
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
        if answer.action == Action::Review {
            if answer.issues.is_empty() {
                ui.label("No findings in the reviewed lines.");
                return false;
            }
            ui.horizontal_wrapped(|ui| {
                for severity in [Severity::Bug, Severity::Risk, Severity::Note] {
                    let (word, color) = severity_style(severity);
                    let n = answer.issues.iter().filter(|i| i.severity == severity).count();
                    chip(ui, color, &format!("{word} · {n}"));
                }
            });
            for (n, issue) in answer.issues.iter().enumerate() {
                let (word, color) = severity_style(issue.severity);
                ui.add_space(4.0);
                let frame = Frame::new().fill(p().page).inner_margin(10).corner_radius(8).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(word).font(medium(12.0)).color(color));
                        ui.add(egui::Label::new(RichText::new(format!("{}:{}", issue.file, issue.line)).font(mono(12.0)).color(p().muted)).wrap());
                    });
                    ui.add(egui::Label::new(&issue.comment).wrap());
                    let id = ui.id().with(("lines", n));
                    let mut show = ui.data(|d| d.get_temp::<bool>(id).unwrap_or_default());
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button(if show { "Hide lines" } else { "Show lines" }).clicked() {
                            show = !show;
                            ui.data_mut(|d| d.insert_temp(id, show));
                        }
                        if ui.small_button("Ask about it").clicked() {
                            self.finding = Some((index, n));
                            self.question = format!("How would I fix finding {} on line {}?", n + 1, issue.line);
                            focus = true;
                        }
                    });
                    if show {
                        for (line, text) in &issue.lines {
                            let ink = match text.as_bytes().first() {
                                Some(b'+') => p().good,
                                Some(b'-') => p().bad,
                                _ => p().muted,
                            };
                            ui.add(egui::Label::new(RichText::new(format!("{line:>4} {text}")).font(mono(11.5)).color(ink)).wrap());
                        }
                    }
                });
                let rect = frame.response.rect;
                ui.painter().vline(rect.left() + 1.5, rect.top() + 7.0..=rect.bottom() - 7.0, Stroke::new(3.0, color));
            }
        } else {
            ui.add(egui::Label::new(&answer.text).wrap().selectable(true));
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if answer.action == Action::Describe && ui.button("Copy").clicked() {
                ui.ctx().copy_text(answer.text.clone());
            }
            if let Some(url) = state.posted.get(&index) {
                ui.hyperlink_to("Posted on GitHub", url);
            } else if !(state.posting || stale && answer.action == Action::Review) && ui.button("Preview post…").clicked() {
                self.preview = Some(Preview::new(pull.clone(), index, answer));
            }
        });
        focus
    }
}

fn severity_style(severity: Severity) -> (&'static str, Color32) {
    match severity {
        Severity::Bug => ("Bug", p().bad),
        Severity::Risk => ("Risk", p().warn),
        Severity::Note => ("Note", p().link),
    }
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
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))),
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
                }],
                skipped: 1,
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
}

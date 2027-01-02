use super::*;
use crate::core::pr_helper::{self as helper, Action, Answer, Delta, Preview, PullEdit, Session, Target};
use crate::core::{Finding, ReviewFile};
use crate::git::{CheckState, FileChange, Pr};
use crate::github::{self, CheckLog, PullInfo, PullList};
use activity::{heading, row_heading, row_note};
use details::take;
use egui::AtomExt as _;
use std::collections::{BTreeMap, HashMap, HashSet};
use blockers::{Fixes, Steps, people_menu, reviewing, start_fix};
pub(super) use blockers::{PullAct, spin};
use views::{IssueView, Sub, branch_thread, check_mark, fix_retry, merge_fix_warning};

pub(super) mod answer;
pub(super) mod blockers;
mod views;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DetailTab {
    #[default]
    Summary,
    Timeline,
    Code,
}

enum Menu {
    Refresh,
    Comment,
    Describe,
    Merge,
    Edit(PullEdit),
}

struct CommitDiff {
    oid: String,
    job: Option<Job<Result<ParsedDiff, String>>>,
    diff: Option<Result<ParsedDiff, String>>,
}

#[derive(Default)]
pub(super) struct Browser {
    owner: Option<(String, Option<String>)>,
    list: Option<Result<PullList, String>>,
    listing: Option<Job<Result<PullList, String>>>,
    limit: usize,
    stale: bool,
    detail: Option<Detail>,
    issue: Option<IssueView>,
    kept: std::collections::HashMap<String, PullList>,
}

type MergeJob = (u64, String, Job<Result<(), String>>);
type DiffJob = (String, Job<Result<ParsedDiff, String>>);
type ParsedDiff = Arc<(Vec<FileChange>, bool)>;

fn load_diff(cwd: &str, pull: &PullInfo, commit: Option<&str>) -> Result<ParsedDiff, String> {
    Ok(parsed_diff(&github::pull_diff(cwd, &pull.pr, commit)?, pull, commit.is_none(), cwd))
}

fn parsed_diff(raw: &str, pull: &PullInfo, whole: bool, cwd: &str) -> ParsedDiff {
    let mut files = crate::git::parse_diff(raw);
    let missing = if !whole {
        files.is_empty()
    } else {
        files.len() < pull.files as usize
            || files.iter().map(|f| f.added as u64).sum::<u64>() < pull.added
            || files.iter().map(|f| f.removed as u64).sum::<u64>() < pull.removed
    };
    if missing {
        files.last_mut().into_iter().for_each(FileChange::by_blob);
    }
    crate::viewed::stamp(&crate::git::repo_identity(cwd), &mut files);
    Arc::new((files, missing))
}

fn diff_unavailable(ui: &mut Ui, pull: &PullInfo, error: Option<&str>) {
    ui.add(egui::Label::new(RichText::new(error.unwrap_or("GitHub omitted part of this diff.")).color(p().warn)).wrap());
    if ui.button("Open on GitHub").clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(format!("{}/files", pull.pr.url)));
    }
}

struct MergedFiles {
    answer: Arc<Answer>,
    extra: Option<Arc<helper::ReviewExtra>>,
    diff: Option<ParsedDiff>,
    files: Arc<Vec<ReviewFile>>,
}

#[derive(Default)]
struct Detail {
    number: Option<u64>,
    url: Option<String>,
    command: Option<(Action, String)>,
    pull: Option<Arc<PullInfo>>,
    loading: Option<Job<Result<PullInfo, String>>>,
    checked: Option<Instant>,
    refreshing: bool,
    error: Option<String>,
    tab: DetailTab,
    open_files: HashMap<(usize, String), bool>,
    fixed_open: bool,
    review_scroll_to: Option<(usize, String, review::LineAt)>,
    question: String,
    choice: Option<composer::Choice>,
    finding: Option<(usize, usize)>,
    to_top: bool,
    preview: Option<Preview>,
    cleaned: bool,
    comment: String,
    asking: bool,
    adjusted: bool,
    hold_until: Option<Instant>,
    restored: bool,
    focus_box: bool,
    box_height: f32,
    follow: bool,
    watching: bool,
    scroll_after: Option<Arc<PullInfo>>,
    edit: Option<helper::Edit>,
    ticking: bool,
    refs: Refs,
    confirm_merge: Option<(u64, String)>,
    merge_job: Option<MergeJob>,
    merge_error: Option<String>,
    diff_head: Option<String>,
    diff_job: Option<DiffJob>,
    diff: Option<Result<ParsedDiff, String>>,
    merged_files: HashMap<usize, MergedFiles>,
    toggled_files: HashSet<String>,
    ticks: Arc<crate::viewed::Ticks>,
    commit: Option<CommitDiff>,
    sub: Option<Sub>,
    scrolled: bool,
    replies: HashMap<u64, String>,
    replying: Option<u64>,
    pending: Option<PullAct>,
    updating: Option<(String, Instant)>,
    hurry: Option<Instant>,
    rerun: Option<(String, Job<Result<(), String>>)>,
    check_steps: Steps,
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
        let Some(project) = self.git_project_id() else { return false };
        self.pull_browser.sync(project, self.thread.clone());
        (self.pull_browser.detail, self.pull_browser.issue) = (Some(Detail { number, command: Some((action, question)), ..Default::default() }), None);
        self.editor.tab = changes::RightTab::Pulls;
        self.set_panel(true);
        true
    }

    /// Opens a pull request on one of its failed checks or review comments.
    fn open_pull_at(&mut self, url: String, sub: Sub) {
        self.pick_repo_of(&url);
        let Some(project) = self.git_project_id() else { return };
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
            if let Some((project, thread)) = opened.owner {
                self.pull_browser.sync(project, thread);
            }
            (self.pull_browser.detail, self.pull_browser.issue) = (opened.detail, opened.issue);
        }
    }

    pub(super) fn open_review_comment(&mut self, url: String, id: u64) {
        self.open_pull_at(url, Sub::Comment(id));
    }

    pub(super) fn open_issue(&mut self, url: String) {
        self.pick_repo_of(&url);
        let Some(project) = self.git_project_id() else { return };
        self.aim_browser(project, &url);
        self.editor.tab = changes::RightTab::Pulls;
        self.set_panel(true);
    }

    pub(super) fn open_pull(&mut self, url: String) {
        self.pick_repo_of(&url);
        let Some(project) = self.git_project_id() else { return };
        if !matches!(github::pasted(&url, &url), Some(Ok(entry)) if entry.pull) {
            return;
        }
        self.aim_browser(project, &url);
        self.editor.tab = changes::RightTab::Pulls;
        self.set_panel(true);
    }

    pub(super) fn aim_browser(&mut self, project: String, url: &str) {
        let Some(Ok(entry)) = github::pasted(url, url) else { return };
        self.pull_browser.sync(project, self.thread.clone());
        (self.pull_browser.detail, self.pull_browser.issue) = if entry.pull {
            (Some(Detail { number: Some(entry.number), url: Some(entry.url), ..Default::default() }), None)
        } else {
            (None, Some(IssueView::new(entry.url)))
        };
    }
}

fn status(pr: &Pr) -> (&'static str, Color32, &'static str) {
    match pr.state.as_str() {
        "MERGED" => (icon::GIT_MERGE, p().merged, "Merged"),
        "CLOSED" => (crate::theme::PULL_CLOSED, p().bad, "Closed"),
        _ if pr.count(CheckState::Failed) > 0 => (icon::X_CIRCLE, p().bad, "Checks failed"),
        _ if pr.conflicting => (icon::WARNING, p().warn, "Conflicts"),
        _ if pr.changes_requested => (icon::WARNING_CIRCLE, p().warn, "Changes requested"),
        _ if pr.draft => (crate::theme::PULL_DRAFT, p().faint, "Draft"),
        _ if pr.can_merge() => (icon::CHECK_CIRCLE, p().good, "Ready to merge"),
        _ if pr.count(CheckState::Pending) > 0 => (icon::CLOCK, p().warn, "Checks running"),
        _ => (icon::GIT_PULL_REQUEST, p().good, "Open"),
    }
}

fn chip(ui: &mut Ui, color: Color32, text: &str) {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), medium(11.0), color);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + egui::vec2(12.0, 4.0), Sense::hover());
    ui.painter().rect_filled(rect, 6, color.gamma_multiply(0.12));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
}

fn meta(ui: &mut Ui, pull: &PullInfo) {
    let (_, color, state) = status(&pull.pr);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        person(ui, &pull.author, login_face(&pull.author).as_deref(), 16.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let age = history::age(crate::core::unix_now(), pull.updated.unwrap_or_default());
            ui.label(RichText::new(age).size(12.0).color(p().faint));
            if pull.pr.state == "OPEN" && !matches!(state, "Open" | "Draft") {
                chip(ui, color, state);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.scope(|ui| {
                    ui.set_max_width(ui.available_width() * 0.45);
                    ui.add(egui::Label::new(RichText::new(&pull.author).size(12.0).color(p().muted)).truncate());
                });
                if !pull.pr.branch.is_empty() {
                    let way = format!("{} → {}", pull.pr.branch, pull.pr.base);
                    ui.add(egui::Label::new(RichText::new(way).font(mono(11.5)).color(p().faint)).truncate());
                }
            });
        });
    });
}

pub(super) fn pulls_foot(ui: &mut Ui, (open, total, read_at): (usize, usize, i64)) {
    let age = history::age(crate::core::unix_now(), read_at).to_lowercase();
    let (all, still) = (spend::grouped(total as u64), spend::grouped(open as u64));
    let words = format!("{all} pull request{}  ·  {still} open  ·  synced {age}", if total == 1 { "" } else { "s" });
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p().line));
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), PULLS_FOOT), Layout::left_to_right(Align::Center), |ui| {
        ui.add_space(18.0);
        ui.add(egui::Label::new(RichText::new(words).size(12.0).color(p().faint)).truncate());
    });
    ui.ctx().request_repaint_after(Duration::from_secs(60));
}

pub(super) fn more_pulls(ui: &mut Ui) -> bool {
    let seen = ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(1.0, PULL_ROW_HEIGHT)));
    pull_rows_loading(ui, Skeleton::new(ui, ui.id().with("more-pulls")), &[0.68, 0.55]);
    seen
}

/// Height the question box takes at the foot of a pull request.
const ASK: f32 = 140.0;
const BOX_TEXT: f32 = 40.0;
const PULL_ROW_HEIGHT: f32 = 58.0;
const PULLS_FOOT: f32 = 32.0;
const PULLS_PAGE: usize = 100;
pub(super) const MORE_PULLS: usize = 200;
const FILE_ROW_HEIGHT: f32 = 34.0;
const DETAIL_TABS: [(DetailTab, &str); 3] = [(DetailTab::Summary, "Summary"), (DetailTab::Timeline, "Timeline"), (DetailTab::Code, "Code")];

pub(super) fn inset(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    Frame::new().inner_margin(Margin::symmetric(10, 0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        content(ui);
    });
}

fn page(ui: &mut Ui, edge: f32, content: impl FnOnce(&mut Ui)) {
    let free = ui.available_rect_before_wrap();
    let side = (free.width() - PAGE) / 2.0;
    let rect = free.shrink2(egui::vec2(if side > 10.0 { side } else { edge }, 0.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_width(rect.width());
        content(ui);
    });
}

fn hash_word(text: &str, cursor: usize) -> Option<(usize, String)> {
    let before: Vec<char> = text.chars().take(cursor).collect();
    let start = before.iter().rposition(|c| c.is_whitespace() || *c == '(').map_or(0, |i| i + 1);
    let query = before.get(start..)?.strip_prefix(&['#'])?;
    (!query.is_empty() && !query.contains(&'#')).then(|| (start, query.iter().collect()))
}

#[derive(Default)]
struct Refs {
    job: Option<Job<Result<github::Listing, String>>>,
    entries: Option<Vec<github::Entry>>,
    sel: (String, usize),
    dismissed: Option<usize>,
}

impl Refs {
    fn menu(&mut self, ui: &Ui, id: egui::Id, text: &str, cwd: &str) -> Option<composer::Menu> {
        let cursor = egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range()).map_or(text.chars().count(), |r| r.primary.index.into());
        let Some((start, query)) = hash_word(text, cursor) else {
            self.dismissed = None;
            return None;
        };
        if self.dismissed == Some(start) {
            return None;
        }
        if let Some(result) = self.job.as_ref().and_then(take) {
            (self.job, self.entries) = (None, Some(result.map(|l| l.entries).unwrap_or_default()));
        }
        let Some(entries) = &self.entries else {
            if self.job.is_none() {
                let cwd = cwd.to_string();
                self.job = Some(spawn_job(ui.ctx(), move || github::list(&cwd)));
            }
            return None;
        };
        let sel = if self.sel.0 == query { self.sel.1 } else { 0 };
        composer::ref_menu(entries, start, cursor, &query, sel)
    }

    fn pick(ctx: &egui::Context, id: egui::Id, text: &mut String, menu: &composer::Menu, row: usize) {
        let at = |c: usize| text.char_indices().nth(c).map_or(text.len(), |(i, _)| i);
        let (from, to) = (at(menu.start), at(menu.end));
        let insert = menu.insert(row);
        text.replace_range(from..to, insert);
        if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
            let cursor = egui::text::CCursor::new(menu.start + insert.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
            state.store(ctx, id);
        }
    }

    fn keys(&mut self, ui: &Ui, app: &App, id: egui::Id, text: &mut String, cwd: &str) {
        if composer::ime_composing_for(ui, id) || !ui.memory(|m| m.has_focus(id)) && app.escape_text_edit != Some(id) {
            return;
        }
        let Some(menu) = self.menu(ui, id, text, cwd) else { return };
        let (up, down, pick, escape) = ui.input_mut(|i| {
            let mut take = |key| i.consume_key(egui::Modifiers::NONE, key);
            (take(Key::ArrowUp), take(Key::ArrowDown), take(Key::Enter) | take(Key::Tab), take(Key::Escape))
        });
        let count = menu.len();
        let sel = (menu.sel + usize::from(down) + count - usize::from(up)) % count;
        self.sel = (menu.key.clone(), sel);
        if escape {
            self.dismissed = Some(menu.start);
        } else if pick {
            Self::pick(ui.ctx(), id, text, &menu, sel);
        }
        if escape || pick {
            ui.memory_mut(|m| m.request_focus(id));
        }
    }

    fn popup(&mut self, ui: &Ui, app: &App, edit: &egui::Response, text: &mut String, cwd: &str) {
        if !edit.has_focus() {
            return;
        }
        let Some(menu) = self.menu(ui, edit.id, text, cwd) else { return };
        composer::mark_menu_open(ui.ctx());
        if let Some(row) = app.menu_popup(ui.ctx(), &menu, edit.rect.intersect(ui.clip_rect())) {
            Self::pick(ui.ctx(), edit.id, text, &menu, row);
            edit.request_focus();
        }
    }
}

fn compose_frame() -> Frame {
    Frame::new().stroke(Stroke::new(1.0, p().line)).fill(p().raised).corner_radius(12).inner_margin(Margin::symmetric(10, 8))
}

fn entry(pull: &PullInfo) -> github::Entry {
    let pr = &pull.pr;
    github::Entry { pull: true, number: pr.number, title: pr.title.clone(), tag: String::new(), url: pr.url.clone() }
}

fn review_word(state: &str) -> (&'static str, Color32, &'static str) {
    match state {
        "APPROVED" => (icon::CHECK_CIRCLE, p().good, "Approved"),
        "CHANGES_REQUESTED" => (icon::WARNING_CIRCLE, p().warn, "Changes requested"),
        "REQUESTED" => (icon::CLOCK, p().faint, "Review requested"),
        _ => (icon::CHAT_CIRCLE_TEXT, p().muted, "Commented"),
    }
}

fn detail_meta(ui: &mut Ui, pull: &PullInfo, wide: bool) {
    let pr = &pull.pr;
    let (word, color) = match pr.state.as_str() {
        "MERGED" => ("Merged", p().merged),
        "CLOSED" => ("Closed", p().bad),
        _ if pr.draft => ("Draft", p().faint),
        _ if pr.changes_requested => ("Changes requested", p().warn),
        _ => ("Open", p().good),
    };
    let branches = if pr.branch.is_empty() || pr.base.is_empty() { String::new() } else { format!("{} ← {}", github::one_line(&pr.base, 32), github::one_line(&pr.branch, 40)) };
    let age = pull.updated.map(|at| history::age(crate::core::unix_now(), at)).filter(|a| !a.is_empty());
    let mut more = vec![];
    if !wide && !branches.is_empty() {
        more.push(branches.clone());
    }
    if let Some(age) = age {
        more.push(format!("Updated {}", age.to_lowercase()));
    }
    if pull.files > 0 {
        more.push(format!("{} file{}", pull.files, if pull.files == 1 { "" } else { "s" }));
    }
    let more = more.join("\n");
    let row = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(7.0, 4.0);
        ui.label(RichText::new(word).size(13.0).color(color));
        person(ui, &pull.author, login_face(&pull.author).as_deref(), 18.0);
        ui.label(RichText::new(github::one_line(&pull.author, 40)).size(13.0).color(p().muted));
        if wide && !branches.is_empty() {
            ui.add_space(5.0);
            ui.label(RichText::new(branches).font(mono(11.5)).color(p().muted));
        }
        ui.label(ui.painter().layout_job(line_counts(pull.added as usize, pull.removed as usize)));
    }).response;
    if !more.is_empty() {
        row.on_hover_text(more);
    }
}

fn commit_row(ui: &mut Ui, on: bool, subject: &str, hash: &str, rest: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 50.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, format!("{subject} {hash}")));
    let fill = if response.hovered() || response.has_focus() { p().wash } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, 8, fill);
    if response.has_focus() {
        ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let inner = rect.shrink2(egui::vec2(10.0, 7.0));
    if on {
        ui.painter().text(egui::pos2(inner.left() + 7.0, inner.top() + 9.0), egui::Align2::CENTER_CENTER, icon::CHECK, icon_font(13.0), p().text);
    }
    let words = egui::Rect::from_min_max(egui::pos2(inner.left() + 24.0, inner.top()), inner.max);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(words).layout(Layout::top_down(Align::Min)));
    child.spacing_mut().item_spacing = egui::vec2(0.0, 1.0);
    child.add(egui::Label::new(RichText::new(subject).size(13.0).color(p().text)).truncate().selectable(false));
    child.horizontal(|ui| {
        if !hash.is_empty() {
            ui.add(egui::Label::new(RichText::new(hash).font(mono(11.5)).color(p().muted)).selectable(false));
        }
        let rest = if hash.is_empty() || rest.is_empty() { rest.to_string() } else { format!(" · {rest}") };
        ui.add(egui::Label::new(RichText::new(rest).size(12.0).color(p().muted)).truncate().selectable(false));
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn head_line(ui: &mut Ui, who: &str, age: Option<String>, actions: impl FnOnce(&mut Ui)) {
    ui.spacing_mut().item_spacing.x = 6.0;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        actions(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add(egui::Label::new(RichText::new(github::one_line(who, 80)).font(medium(12.5)).color(p().text)).truncate());
            if let Some(age) = age.filter(|a| !a.is_empty()) {
                ui.add(egui::Label::new(RichText::new(age).size(12.0).color(p().faint)).truncate());
            }
        });
    });
}

fn comment_head(ui: &mut Ui, who: &str, age: Option<String>, actions: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        person(ui, who, login_face(who).as_deref(), 18.0);
        head_line(ui, who, age, actions);
    });
}

fn on_rail(ui: &mut Ui, who: &str, more: bool, content: impl FnOnce(&mut Ui)) {
    let rail = ui.painter().add(egui::Shape::Noop);
    let row = ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.horizontal(|ui| person(ui, who, login_face(who).as_deref(), 18.0));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            content(ui);
        });
    });
    ui.add_space(12.0);
    if more {
        let x = row.response.rect.left() + 9.0;
        let line = egui::Shape::line_segment([egui::pos2(x, row.response.rect.top() + ui.spacing().interact_size.y / 2.0 + 13.0), egui::pos2(x, ui.cursor().top() - 2.0)], Stroke::new(1.0, p().line));
        ui.painter().set(rail, line);
    }
}

const PAGE: f32 = 820.0;
const COMMENT_BOX: &str = "pr-comment-box";

pub(super) fn typing_comment(ctx: &egui::Context) -> bool {
    let comment = ctx.data(|d| d.get_temp::<egui::Id>(egui::Id::new(COMMENT_BOX)));
    comment.is_some() && ctx.memory(|m| m.focused()) == comment
}

fn add_to_draft(draft: &mut String, text: &str) {
    if draft.trim().is_empty() {
        text.clone_into(draft);
    } else if !draft.contains(text) {
        *draft = format!("{draft}\n\n{text}");
    }
}

fn ready_to_post(draft: &mut String, hold_until: &mut Option<Instant>) -> Option<bool> {
    if hold_until.is_some_and(|until| Instant::now() < until) {
        return None;
    }
    let safe = github::post_text(draft, 32_000);
    if safe == *draft && !safe.is_empty() {
        return Some(true);
    }
    if !safe.is_empty() {
        *draft = safe;
    }
    *hold_until = Some(Instant::now() + std::time::Duration::from_millis(800));
    Some(false)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Said {
    Note(usize),
    Review(usize),
    Verdict(usize),
}

/// Everyone's comments, review comments and review verdicts, oldest first.
fn conversation(pull: &PullInfo) -> Vec<Said> {
    let mut said: Vec<(Option<i64>, Said)> = pull.comments.iter().enumerate().map(|(n, c)| (c.created_at, Said::Note(n))).collect();
    said.extend(pull.pr.comments.iter().enumerate().filter(|(_, c)| !c.said.is_empty()).map(|(n, c)| (c.times.first().copied().flatten(), Said::Review(n))));
    let wrote = |login: &str| pull.pr.comments.iter().any(|c| c.path.is_empty() && c.said.first().is_some_and(|(who, _, _)| who == login));
    said.extend(pull.reviewers.iter().enumerate().filter(|(_, r)| (matches!(r.state.as_str(), "APPROVED" | "CHANGES_REQUESTED") || r.state == "COMMENTED" && !r.body.is_empty()) && !wrote(&r.login)).map(|(n, r)| (r.at, Said::Verdict(n))));
    said.sort_by_key(|(at, _)| *at);
    said.into_iter().map(|(_, said)| said).collect()
}

fn section_head(ui: &mut Ui, glyph: &str, title: &str, count: usize, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_sized([18.0, 18.0], egui::Label::new(ico(glyph).size(15.0).color(p().muted)));
        ui.label(RichText::new(title).font(medium(14.0)).color(p().text));
        if count > 0 {
            ui.label(RichText::new(count.to_string()).size(13.0).color(p().faint));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            right(ui);
        });
    });
    ui.add_space(2.0);
}

fn audience(ui: &mut Ui, glyph: &str, words: &str) {
    if ui.available_width() > 90.0 {
        ui.label(RichText::new(words).size(11.5).color(p().faint));
        ui.label(ico(glyph).size(12.0).color(p().faint));
    }
}

fn section_end(ui: &mut Ui) {
    ui.add_space(20.0);
}

fn answer_head(ui: &mut Ui, title: &str, by: Provider, made: &str) {
    let text = ui.painter().layout_no_wrap(made.to_owned(), egui::FontId::proportional(12.0), p().faint);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        blot(ui, 18.0, p().text);
        let room = ui.available_width() - text.size().x - 13.0 - 6.0 - 8.0;
        ui.vertical(|ui| {
            ui.set_width(room.max(60.0));
            ui.add(egui::Label::new(RichText::new(title).font(strong(13.0)).color(p().text)).selectable(true).wrap());
        });
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(provider_logo(by, 13.0));
        ui.label(text);
    });
}

fn add_to_chat(app: &mut App, number: u64, who: &str, body: &str) {
    let who = github::one_line(who, 40);
    let block = github::block("comment", &format!("PR #{number} comment by {who}"), body, 4096);
    app.sync_draft();
    composer::insert_chip(&mut app.draft, &mut app.pastes, body, block);
    app.toast_as(Tone::Good, "Added to the message box");
}

fn small_button<R>(ui: &mut Ui, button: impl FnOnce(&mut Ui) -> R) -> R {
    let (slot, _) = ui.allocate_exact_size(egui::vec2(28.0, 18.0), Sense::hover());
    button(&mut ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(28.0)))))
}

fn menu_pick(ui: &mut Ui, glyph: &str, words: &str, why_not: Option<&str>) -> bool {
    let ink = if why_not.is_some() { p().faint } else { p().text };
    let response = ui.add_enabled_ui(why_not.is_none(), |ui| menu_item(ui, glyph, words, "", ink)).inner;
    match why_not {
        Some(why) => response.on_disabled_hover_text(why).clicked(),
        None => response.clicked(),
    }
}

struct Moment {
    at: Option<i64>,
    who: String,
    what: String,
    detail: String,
}

fn timeline(pull: &PullInfo) -> Vec<Moment> {
    use egui_commonmark::pulldown_cmark::{Event, Parser};
    let first = |text: &str| {
        let text = github::readable(text, 400);
        let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
        let plain: String = Parser::new(line).filter_map(|e| match e {
            Event::Text(words) | Event::Code(words) => Some(words.into_string()),
            _ => None,
        }).collect();
        github::one_line(if plain.is_empty() { line } else { &plain }, 120)
    };
    let event = |at, who: &str, what: String, detail: String| Moment { at, who: who.into(), what, detail };
    let mut events: Vec<Moment> = pull
        .commits
        .iter()
        .map(|c| event(c.at, &c.author, format!("pushed {}", &c.oid[..c.oid.len().min(7)]), c.subject.clone()))
        .collect();
    events.extend(pull.comments.iter().map(|c| event(c.created_at, &c.author, "commented".into(), first(&c.body))));
    events.extend(pull.pr.comments.iter().filter_map(|c| {
        let (who, _, text) = c.said.first()?;
        let place = if c.path.is_empty() { "reviewed".into() } else { format!("commented on {}", c.place()) };
        Some(event(c.times.first().copied().flatten(), who, place, first(text)))
    }));
    events.extend(pull.reviewers.iter().filter(|r| r.state == "APPROVED").map(|r| event(r.at, &r.login, "approved".into(), String::new())));
    let files = format!("{} file{}", pull.files, if pull.files == 1 { "" } else { "s" });
    events.push(event(pull.created, &pull.author, "opened this".into(), files));
    events.sort_by_key(|e| std::cmp::Reverse(e.at));
    events
}

fn timeline_tab(ui: &mut Ui, pull: &PullInfo) {
    let now = crate::core::unix_now();
    let events = timeline(pull);
    ui.label(RichText::new("Newest first").size(12.0).color(p().faint));
    ui.add_space(8.0);
    for (at, event) in events.iter().enumerate() {
        on_rail(ui, &event.who, at + 1 < events.len(), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(at) = event.at {
                        ui.label(RichText::new(history::age(now, at)).size(12.0).color(p().faint));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let line = format!("{} {}", github::one_line(&event.who, 40), event.what);
                        ui.add(egui::Label::new(RichText::new(line).size(12.5).color(p().text)).truncate());
                    });
                });
            });
            if !event.detail.is_empty() {
                ui.add(egui::Label::new(RichText::new(&event.detail).size(12.0).color(p().muted)).truncate());
            }
        });
    }
}

pub(super) fn pull_row(ui: &mut Ui, pull: &PullInfo, tag: impl FnOnce(&mut Ui)) -> bool {
    let space = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), PULL_ROW_HEIGHT));
    if !ui.is_rect_visible(space.expand(PULL_ROW_HEIGHT)) {
        ui.allocate_space(space.size());
        return false;
    }
    let (_, _, state) = status(&pull.pr);
    let (icon, color) = pull_mark(&pull.pr.state, pull.pr.draft);
    let title = github::one_line(&pull.pr.title, 256);
    let label = format!("#{} {title} by {}, {state}", pull.pr.number, pull.author);
    row_of(ui, PULL_ROW_HEIGHT, &label, false, 0.0, |ui| {
        ui.style_mut().interaction.selectable_labels = false;
        ui.label(ico(icon).color(color));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            tag(ui);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("−{}", pull.removed)).font(mono(11.5)).color(p().removed()));
                        ui.label(RichText::new(format!("+{}", pull.added)).font(mono(11.5)).color(p().added()));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(RichText::new(format!("#{}", pull.pr.number)).size(13.0).color(p().muted));
                            ui.add(egui::Label::new(RichText::new(&title).font(medium(14.0)).color(p().text)).truncate());
                        });
                    });
                });
                meta(ui, pull);
            });
        });
    })
    .on_hover_text(label)
    .clicked()
}

pub(super) fn pull_rows_loading(ui: &mut Ui, skeleton: Skeleton, fractions: &[f32]) {
    for &fraction in fractions {
        skeleton.row(ui, PULL_ROW_HEIGHT, 0.0, |ui| {
            skeleton.block(ui, 16.0, 16.0, 5.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(5.0);
                skeleton.label(ui, ui.available_width() * fraction, medium(14.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    skeleton.block(ui, 18.0, 18.0, 9.0);
                    skeleton.label(ui, 25.0, egui::FontId::proportional(12.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        skeleton.label(ui, 18.0, mono(11.5));
                        skeleton.label(ui, 18.0, mono(11.5));
                        skeleton.block(ui, 40.0, 17.0, 6.0);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            skeleton.label(ui, 44.0, egui::FontId::proportional(12.0));
                        });
                    });
                });
            });
        });
    }
}

fn pull_loading(ui: &mut Ui, asking: bool, box_height: f32) {
    let skeleton = Skeleton::new(ui, ui.id().with("pr-view-loading"));
    let height = (ui.available_height() - box_height.max(ASK)).max(50.0);
    egui::ScrollArea::vertical().id_salt("pull-detail-loading").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(6.0);
        skeleton.label(ui, ui.available_width() * 0.8, medium(16.0));
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
            skeleton.block(ui, 8.0, 8.0, 4.0);
            skeleton.label(ui, 34.0, egui::FontId::proportional(12.0));
            ui.add_space(4.0);
            skeleton.block(ui, 16.0, 16.0, 8.0);
            skeleton.label(ui, 46.0, egui::FontId::proportional(12.0));
            skeleton.label(ui, 71.0, egui::FontId::proportional(12.0));
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
            skeleton.label(ui, 96.0, mono(11.5));
            ui.add_space(6.0);
            for width in [34.0, 23.0, 21.0] {
                skeleton.label(ui, width, mono(11.5));
            }
        });
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(2.0, 4.0);
            for (_, name) in DETAIL_TABS {
                let size = ui.painter().layout_no_wrap(name.into(), medium(12.5), p().faint).size() + egui::vec2(16.0, 10.0);
                skeleton.block(ui, size.x, size.y, 7.0);
            }
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        section_head(ui, icon::TEXT_ALIGN_LEFT, "Description", 0, |_| {});
        for fraction in [0.91, 0.73, 0.54] {
            skeleton.label(ui, ui.available_width() * fraction, egui::TextStyle::Body.resolve(ui.style()));
        }
        section_end(ui);
        section_head(ui, icon::CHAT_CIRCLE_TEXT, "Comments", 0, |_| {});
        ui.horizontal(|ui| {
            skeleton.block(ui, 20.0, 20.0, 10.0);
            skeleton.label(ui, 68.0, medium(12.5));
        });
        skeleton.label(ui, ui.available_width() * 0.72, egui::TextStyle::Body.resolve(ui.style()));
        ui.add_space(8.0);
    });
    ui.add_space(4.0);
    compose_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut selected = asking;
        ui.add_enabled_ui(false, |ui| choice(ui, &mut selected, &[(false, "Comment"), (true, "Ask agent")]));
        ui.add_space(6.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), BOX_TEXT), Layout::left_to_right(Align::Center), |ui| {
            skeleton.label(ui, 112.0, egui::TextStyle::Body.resolve(ui.style()));
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                icon_button(ui, icon::ARROW_UP, if asking { "Ask" } else { "Post comment" }, false, false);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| skeleton.label(ui, 78.0, egui::FontId::proportional(12.0)));
            });
        });
    });
    ui.add_space(8.0);
}

fn guide(ui: &mut Ui, working: bool, text: &str) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        blot(ui, 24.0, if working { p().agent } else { p().muted });
        ui.add(egui::Label::new(RichText::new(text).color(if working { p().agent } else { p().muted })).wrap());
    });
}

impl Browser {
    pub(super) fn showing(&self, project: &str, url: &str) -> bool {
        let owned = self.owner.as_ref().is_some_and(|(id, thread)| id == project && thread.is_none());
        owned && self.open_url().is_some_and(|open| open.eq_ignore_ascii_case(url))
    }

    pub(super) fn belongs(&self, project: Option<String>, thread: &Option<String>) -> bool {
        self.owner.as_ref().is_some_and(|(id, of)| Some(id) == project.as_ref() && of == thread)
    }

    pub(super) fn open_url(&self) -> Option<String> {
        self.issue.as_ref().map(IssueView::url).or(self.detail.as_ref().and_then(|d| d.url.as_deref())).map(str::to_owned)
    }

    pub(super) fn close_open(&mut self) {
        (self.detail, self.issue) = (None, None);
    }

    pub(super) fn sync(&mut self, project: String, thread: Option<String>) {
        let owner = Some((project, thread));
        if owner != self.owner {
            let mut kept = std::mem::take(&mut self.kept);
            if let (Some((left, _)), Some(Ok(list))) = (&self.owner, self.list.take()) {
                kept.insert(left.clone(), list);
            }
            let list = owner.as_ref().and_then(|(project, _)| kept.remove(project)).map(Ok);
            *self = Self { owner, list, kept, limit: PULLS_PAGE, stale: true, ..Default::default() };
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, app: &mut App, branch: Option<&Pr>, links: &[String], loading: bool) {
        let (Some(project), Some(cwd)) = (app.git_project_id(), app.git_dir()) else {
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
            let back = detail.show(ui, app, Target { project: project.clone(), thread: app.thread.clone(), cwd });
            detail.keep_draft(app, &project);
            if back {
                self.detail = None;
                self.stale = true;
            }
            return;
        }
        let several = !app.project_repos().is_empty();
        if several && !app.repos.narrowed {
            if std::mem::take(&mut self.stale) {
                app.repos.pulls_at = None;
            }
            let mut picked = None;
            let height = ui.available_height() - PULLS_FOOT;
            egui::ScrollArea::vertical().id_salt("all-pulls").max_height(height).auto_shrink([false, false]).show(ui, |ui| inset(ui, |ui| picked = app.all_pulls(ui)));
            if let Some(counts) = app.repos.pull_counts() {
                pulls_foot(ui, counts);
            }
            if let Some((repo, url)) = picked {
                app.pick_repo(&repo);
                app.aim_browser(repo, &url);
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
        let found = self.list.as_ref().and_then(|r| r.as_ref().ok());
        let pulls = found.map(|f| f.pulls.as_slice()).unwrap_or_default();
        let height = ui.available_height() - if found.is_some() { PULLS_FOOT } else { 0.0 };
        let mut more = false;
        let mut picked = None;
        let mut refresh = false;
        egui::ScrollArea::vertical().id_salt(("pulls-panel", &self.owner)).max_height(height).auto_shrink([false, false]).show(ui, |ui| inset(ui, |ui| {
            if several {
                app.repo_picker(ui, true);
            }
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("This branch").font(medium(12.0)).color(p().muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let idle = self.listing.is_none();
                    refresh = reloading(ui, icon::ARROWS_CLOCKWISE, !idle, |ui| icon_button(ui, icon::ARROWS_CLOCKWISE, "Refresh pull requests", false, idle))
                        .on_hover_text("Refresh")
                        .clicked();
                });
            });
            if let Some(pr) = branch {
                if let Some(info) = pulls.iter().find(|p| p.pr.url == pr.url) {
                    if pull_row(ui, info, |_| {}) {
                        picked = Some(pr.url.clone());
                    }
                } else if ui.add(egui::Button::new(format!("#{} {}", pr.number, pr.title)).truncate()).clicked() {
                    picked = Some(pr.url.clone());
                }
                app.pr_rows(ui, pr, true);
            } else {
                row_note(ui, RichText::new(if app.pulls_loading() { "Reading checks…" } else { "No pull request for this branch." }));
            }
            if !links.is_empty() || loading {
                row_heading(ui, "In this thread");
            }
            let home = app.home_repo().or_else(|| pulls.first().map(|p| p.pr.url.clone())).or_else(|| branch.map(|pr| pr.url.clone()));
            for link in links {
                if let Some(info) = pulls.iter().find(|p| p.pr.url == *link) {
                    if pull_row(ui, info, |_| {}) {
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
            row_heading(ui, "Open");
            match &self.list {
                None => {
                    let skeleton = Skeleton::new(ui, ui.id().with("pr-list-loading"));
                    pull_rows_loading(ui, skeleton, &[0.76, 0.64, 0.82]);
                    row_heading(ui, "Merged and closed");
                    pull_rows_loading(ui, skeleton, &[0.68, 0.55]);
                }
                Some(Err(e)) => {
                    refresh |= error_state(ui, "Could not load pull requests", e, Some("Try again"));
                }
                Some(Ok(found)) => {
                    let others = pulls.iter().filter(|p| branch.is_none_or(|pr| pr.url != p.pr.url));
                    let mut open = 0;
                    for p in others.clone().filter(|p| p.pr.state == "OPEN") {
                        open += 1;
                        if pull_row(ui, p, |_| {}) {
                            picked = Some(p.pr.url.clone());
                        }
                    }
                    if open == 0 {
                        row_note(ui, RichText::new("No other open pull requests."));
                    }
                    row_heading(ui, "Merged and closed");
                    let mut closed = others.filter(|p| p.pr.state != "OPEN").peekable();
                    if closed.peek().is_none() {
                        row_note(ui, RichText::new("None yet."));
                    }
                    for p in closed {
                        if pull_row(ui, p, |_| {}) {
                            picked = Some(p.pr.url.clone());
                        }
                    }
                    more = found.more && more_pulls(ui) && self.listing.is_none();
                }
            }
        }));
        if let Some(found) = found {
            pulls_foot(ui, (found.open, found.total, found.read_at));
        }
        if more {
            self.limit += MORE_PULLS;
            self.stale = true;
        }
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
        app.poll_branch(ui.ctx());
        if let Some(sub) = self.sub.clone() {
            if self.sub_header(ui, &sub) {
                self.sub = None;
                ui.ctx().request_repaint();
                return false;
            }
        } else if self.header(ui, app, &target) {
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
            app.relist_pulls();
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
            self.refreshing = false;
            self.checked = Some(Instant::now());
            match result {
                Ok(info) if self.url.as_ref().is_none_or(|url| url.eq_ignore_ascii_case(&info.pr.url)) => {
                    if self.check_logs_head.as_deref() != Some(&info.pr.head) {
                        self.check_logs.clear();
                        self.check_log_jobs.clear();
                        self.check_steps.forget();
                        self.check_logs_head = Some(info.pr.head.clone());
                    }
                    if self.confirm_merge.as_ref().is_some_and(|(_, head)| *head != info.pr.head) {
                        self.confirm_merge = None;
                        self.merge_error = Some("This pull request moved to a new commit. Confirm again for the latest commit.".into());
                    }
                    if self.pull.as_ref().is_some_and(|old| old.pr.url == info.pr.url && old.pr != info.pr) {
                        app.relist_pulls();
                    }
                    self.number = Some(info.pr.number);
                    self.url = Some(info.pr.url.clone());
                    self.pull = Some(Arc::new(info));
                    self.error = None;
                }
                Ok(_) => {
                    self.pull = None;
                    self.confirm_merge = None;
                    self.error = Some("This folder now points to a different repository.".into());
                }
                Err(e) => self.error = Some(e),
            }
        }
        if self.preview.is_none()
            && self.edit.is_none()
            && !self.ticking
            && self.loading.is_none()
            && self.checked.is_none_or(|at| self.error.is_none() && at.elapsed() > self.reload_every())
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
            pull_loading(ui, self.asking, self.box_height);
            return false;
        };
        let signed = app.signed_in();
        let session = app.core.pull_session(&target.project, &pull.pr.url);
        let (posted_comment, unsent, edited, edit_error, state) = {
            let mut s = session.lock().unwrap();
            if !std::mem::replace(&mut self.restored, true)
                && let Some((comment, replies)) = &s.draft
            {
                self.comment.clone_from(comment);
                self.replies.clone_from(replies);
            }
            (s.comment_posted.take(), s.unsent.take(), std::mem::take(&mut s.edited), s.edit_error.take(), s.clone())
        };
        if edited {
            self.ticking = false;
            app.toast_as(Tone::Good, "Saved to GitHub");
            self.loading = None;
            self.checked = None;
        }
        match edit_error {
            Some(failed) if failed.tick => {
                (self.ticking, self.checked) = (false, None);
                self.pull = Some(failed.original.clone());
                app.toast_as(Tone::Bad, format!("Could not save the checkbox: {}", github::one_line(&failed.error, 200)));
                ui.ctx().request_repaint();
            }
            Some(failed) => self.edit = Some(failed),
            None => {}
        }
        if let Some(question) = unsent
            && self.question.is_empty()
        {
            self.question = question;
        }
        if let Some((body, reply_to)) = posted_comment {
            app.toast_as(Tone::Good, "Comment posted");
            match reply_to {
                Some(id) => {
                    if self.replies.get(&id) == Some(&body) {
                        self.replies.remove(&id);
                        self.replying = self.replying.filter(|open| *open != id);
                    }
                }
                None => {
                    if self.comment == body {
                        self.comment.clear();
                    }
                    self.scroll_after = Some(pull.clone());
                }
            }
            (self.loading, self.checked) = (None, None);
        }
        self.poll_acts(ui, app, &pull, &session);
        if self.pending.is_some() {
            self.run_pending(ui.ctx(), app, &pull);
        }
        let busy = state.running.is_some() || state.posting;
        if let Some(sub) = self.sub.clone() {
            self.sub_view(ui, app, &target, &pull, &state, sub);
            self.dialogs(ui, app, target, &pull, &state);
            return false;
        }
        let mut start = self.command.take();
        if start.is_some() {
            (self.tab, self.asking, self.follow) = (DetailTab::Summary, true, true);
        }
        let height = (ui.available_height() - self.box_height.max(ASK)).max(50.0);
        let mut scroll = egui::ScrollArea::vertical().id_salt(("pull-detail", &pull.pr.url)).max_height(height).auto_shrink([false, false]);
        if std::mem::take(&mut self.to_top) {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let mut focus = false;
        scroll.show(ui, |ui| {
            page(ui, 10.0, |ui| {
                ui.add_space(6.0);
                self.head(ui, app, &target, &pull, &state);
                if let Some(error) = self.merge_error.clone() {
                    ui.add_space(6.0);
                    ui.colored_label(p().bad, error);
                    if ui.button("Refresh").clicked() {
                        self.merge_error = None;
                        self.checked = None;
                    }
                }
                ui.add_space(6.0);
                self.ticks = app.core.viewed(&target.project);
                self.detail_tabs(ui);
                ui.add_space(16.0);
                match self.tab {
                    DetailTab::Summary => focus |= self.summary_tab(ui, app, &target, &pull, &session, &state, busy, &mut start),
                    DetailTab::Timeline => timeline_tab(ui, &pull),
                    DetailTab::Code => {}
                }
            });
            if self.tab == DetailTab::Code {
                inset(ui, |ui| focus |= self.code_tab(ui, app, &target, &pull, &state));
            }
            ui.add_space(8.0);
        });
        let top = ui.cursor().top();
        page(ui, 0.0, |ui| self.compose_box(ui, app, &target, &pull, &state, signed, busy, focus, &mut start));
        let used = ui.cursor().top() - top;
        if (used - self.box_height).abs() > 0.5 {
            self.box_height = used;
            ui.ctx().request_repaint();
        }
        if let Some((action, question)) = start {
            (self.tab, self.asking, self.follow) = (DetailTab::Summary, true, true);
            let (by, model, effort) = {
                let st = app.core.lock();
                self.answers_with(&st, &target, &helper::available(&st.settings, signed))
            };
            let chosen = Some(if model == AUTO { helper::Choice::Provider(None) } else { helper::Choice::Model(by, model, effort) });
            app.core.answer_pull_with(target.clone(), pull.clone(), action, question, signed, chosen);
        }
        self.dialogs(ui, app, target, &pull, &state);
        false
    }

    fn keep_draft(&self, app: &App, project: &str) {
        if let Some(pull) = self.pull.as_ref().filter(|_| self.restored) {
            app.core.pull_session(project, &pull.pr.url).lock().unwrap().draft = Some((self.comment.clone(), self.replies.clone()));
        }
    }

    /// Back, and the one thing this pull request is waiting for. Returns true to go back.
    fn header(&mut self, ui: &mut Ui, app: &mut App, target: &Target) -> bool {
        let pull = self.pull.clone();
        let (mut back, mut menu) = (false, None);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let place = match self.url.as_deref().and_then(github::repo_of) {
                Some((_, owner, repo)) => format!("{owner}/{repo}"),
                None => "Back".into(),
            };
            let number = self.number.map(|n| format!("#{n}")).unwrap_or_default();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let more = icon_button(ui, icon::DOTS_THREE, "Pull request actions", false, true);
                egui::Popup::menu(&more).show(|ui| {
                    menu_list(ui);
                    if menu_item(ui, icon::ARROW_CLOCKWISE, "Refresh", "", p().text).clicked() {
                        menu = Some(Menu::Refresh);
                    }
                    if let Some(url) = &self.url
                        && menu_item(ui, icon::GITHUB_LOGO, "Open on GitHub", "", p().text).clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                    if pull.is_some() && menu_item(ui, icon::CHAT_CIRCLE, "Add comment", "", p().text).clicked() {
                        menu = Some(Menu::Comment);
                    }
                    if pull.as_ref().is_some_and(|p| !p.mine) && menu_item(ui, icon::SPARKLE, "Describe with AI", "", p().text).clicked() {
                        menu = Some(Menu::Describe);
                    }
                    if let Some(url) = &self.url
                        && menu_item(ui, icon::LINK, "Copy link", "", p().text).clicked()
                    {
                        ui.ctx().copy_text(url.clone());
                        app.toast_as(Tone::Good, "Copied the link");
                    }
                    let Some(pull) = pull.as_ref().filter(|p| p.pr.state == "OPEN") else { return };
                    if self.merge_job.is_none() && pull.pr.can_merge() && pull.standing.can_write && reviewing(pull).is_some_and(|given| given != "APPROVED") && menu_item(ui, icon::GIT_MERGE, "Merge", "", p().text).clicked() {
                        menu = Some(Menu::Merge);
                    }
                    if pull.standing.can_write {
                        let ask = submenu_button(icon::USERS, "Ask for a review");
                        ask.ui(ui, |ui| {
                            if let Some(who) = people_menu(ui, pull) {
                                menu = Some(Menu::Edit(PullEdit::AskReview(who)));
                            }
                        });
                    }
                    if pull.standing.can_edit {
                        let words = if pull.pr.draft { "Mark as ready" } else { "Turn into a draft" };
                        if menu_item(ui, icon::PENCIL_SIMPLE, words, "", p().text).clicked() {
                            menu = Some(Menu::Edit(PullEdit::Draft(!pull.pr.draft)));
                        }
                        ui.separator();
                        if menu_item(ui, icon::X_CIRCLE, "Close pull request", "", p().bad).clicked() {
                            menu = Some(Menu::Edit(PullEdit::Open(false)));
                        }
                    }
                });
                if self.refreshing {
                    turning(ui, icon::ARROW_CLOCKWISE, true, true, |ui| ui.add(egui::Label::new(ico(icon::ARROW_CLOCKWISE).size(14.0).color(p().muted)).selectable(false))).on_hover_text("Refreshing");
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let label = egui::Button::new((ico(icon::CARET_LEFT).size(14.0).color(p().muted), RichText::new(format!("{place} {number}")).size(12.5).color(p().muted).atom_shrink(true)))
                        .frame(false)
                        .truncate()
                        .min_size(egui::vec2(0.0, 28.0));
                    let response = ui.add(label);
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Back"));
                    back = response.on_hover_text("Back").clicked();
                });
            });
        });
        match menu {
            Some(Menu::Refresh) => {
                self.refreshing = true;
                self.checked = None;
                self.diff_head = None;
                self.diff = None;
                self.diff_job = None;
                self.commit = None;
                self.merged_files.clear();
                self.check_logs.clear();
                self.check_log_jobs.clear();
                self.check_steps.forget();
                self.check_logs_head = None;
            }
            Some(Menu::Comment) => (self.tab, self.asking, self.focus_box) = (DetailTab::Summary, false, true),
            Some(Menu::Describe) => self.command = Some((Action::Describe, String::new())),
            Some(Menu::Merge) => self.pending = Some(PullAct::Merge),
            Some(Menu::Edit(edit)) => {
                if let Some(pull) = pull {
                    app.core.act_on_pull(target.clone(), pull, edit);
                }
            }
            None => {}
        }
        back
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
        if self.confirm_merge.as_ref().is_some_and(|(number, _)| *number == pull.pr.number) {
            self.merge_dialog(ui.ctx(), app, &target, pull);
        }
    }

    fn merge_dialog(&mut self, ctx: &egui::Context, app: &mut App, target: &Target, pull: &Arc<PullInfo>) {
        let Some((number, head)) = self.confirm_merge.clone() else { return };
        let moved = head != pull.pr.head;
        let warning = branch_thread(app, pull).and_then(|t| merge_fix_warning(app, &t, pull.pr.number));
        let method = app.core.lock().settings.merge_method;
        let (mut go, mut cancel) = (false, false);
        let modal = dialog(ctx, egui::Id::new("merge-pull")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 80.0).clamp(160.0, 420.0));
            if moved {
                ui.colored_label(p().warn, "This pull request moved to a new commit. Confirm again for the latest commit.");
            } else {
                let short = &head[..head.len().min(7)];
                ui.add(egui::Label::new(RichText::new(format!("{} #{number} into {} at {short}?", method.action(), github::one_line(&pull.pr.base, 40))).font(medium(15.0)).color(p().text)).wrap());
                if let Some(warning) = warning {
                    ui.add(egui::Label::new(RichText::new(warning).color(p().warn)).wrap());
                }
            }
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !moved {
                    go = ui.add(primary_button("Confirm merge")).clicked();
                }
                cancel = ui.button("Cancel").clicked();
            });
        });
        if go {
            self.confirm_merge = None;
            let (cwd, url, job_head) = (target.cwd.clone(), pull.pr.url.clone(), head.clone());
            self.merge_job = Some((number, head, spawn_job(ctx, move || crate::git::merge_pr(&cwd, &url, &job_head, method))));
        } else if cancel || modal.should_close() {
            self.confirm_merge = None;
        }
    }

    fn detail_tabs(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(2.0, 4.0);
            let highlight = ui.painter().add(egui::Shape::Noop);
            for (at, (tab, name)) in DETAIL_TABS.into_iter().enumerate() {
                let active = self.tab == tab;
                let on = motion_linear(ui.ctx(), ui.id().with(("pull-tab", name)), active, BASE);
                let galley = ui.painter().layout_no_wrap(name.into(), medium(12.5), p().faint.lerp_to_gamma(p().text, on));
                let (rect, resp) = ui.allocate_exact_size(galley.size() + egui::vec2(16.0, 10.0), Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                if active {
                    let pill = glide(ui, ui.id().with("pull-tab-pill"), at, rect);
                    ui.painter().set(highlight, egui::Shape::rect_filled(pill, 7, p().tint));
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 7, p().wash);
                }
                ui.painter().galley(rect.center() - galley.size() / 2.0, galley, p().faint);
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, active, name));
                if resp.clicked() {
                    self.tab = tab;
                }
            }
            ui.add_space(8.0);
            if self.tab == DetailTab::Code {
                let files = self.shown_diff().map_or(0, |data| data.0.len());
                if files > 0 {
                    let seen = self.shown_diff().map_or(0, |data| data.0.iter().filter(|f| self.ticks.contains_key(&f.viewed)).count());
                    ui.label(viewed_count(seen, files));
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn answers_with(&self, st: &crate::state::State, target: &Target, allowed: &[Provider]) -> (Provider, String, String) {
        if let Some(choice) = &self.choice {
            return choice.clone();
        }
        let Some(by) = st.settings.pr_provider.filter(|by| allowed.contains(by)) else {
            return (allowed.first().copied().unwrap_or(Provider::Claude), AUTO.into(), "high".into());
        };
        let prefs = st.settings.prefs(by);
        let t = target.thread.as_deref().and_then(|id| st.thread(id)).filter(|t| t.provider == by);
        let (model, effort) = t.map_or((&prefs.model, Some(&prefs.effort)), |t| (&t.model, t.run_effort()));
        let model = if matches!(model.as_str(), "" | "default") { crate::core::usual_model(st, by) } else { model.clone() };
        let effort = st.fit_effort(by, &model, effort.map_or("", String::as_str));
        (by, model, effort)
    }

    fn compose_box(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session, signed: [bool; Provider::ALL.len()], busy: bool, focus: bool, start: &mut Option<(Action, String)>) {
        if focus {
            self.asking = true;
        }
        ui.add_space(4.0);
        if !self.asking
            && let Some((body, None, error)) = &state.comment_error
        {
            ui.add(egui::Label::new(RichText::new(error).color(p().bad)).wrap());
            if !self.comment.contains(body.as_str()) && ui.button("Reopen comment").clicked() {
                add_to_draft(&mut self.comment, body);
            }
        }
        let frame = compose_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            choice(ui, &mut self.asking, &[(false, "Comment"), (true, "Ask agent")]);
            ui.add_space(6.0);
            if self.asking {
                let id = egui::Id::new(("pr-ask", &pull.pr.url));
                let ready = !busy && !self.question.trim().is_empty();
                let mut ask = !composer::ime_composing_for(ui, id)
                    && ui.memory(|m| m.has_focus(id))
                    && ui.input_mut(|i| !i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, Key::Enter));
                let edit = egui::ScrollArea::vertical().id_salt("pr-ask-scroll").max_height(120.0).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.question)
                            .id(id)
                            .hint_text("Ask about this PR…")
                            .frame(Frame::NONE)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                }).inner;
                if self.question.is_empty() {
                    self.finding = None;
                }
                if focus {
                    edit.request_focus();
                }
                ui.add_space(8.0);
                let (allowed, mut choice) = {
                    let st = app.core.lock();
                    let allowed = helper::available(&st.settings, signed);
                    (allowed.clone(), self.answers_with(&st, target, &allowed))
                };
                let before = choice.clone();
                let one_line = ui.available_width() >= 300.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for action in [Action::Explain, Action::Review] {
                        let button = egui::Button::new(RichText::new(action.label()).size(12.0).color(p().muted))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0, p().line))
                            .corner_radius(13)
                            .min_size(egui::vec2(0.0, 26.0));
                        let response = ui.add_enabled(!busy, button);
                        if response.clicked() && !response.double_clicked() {
                            *start = Some((action, String::new()));
                            self.to_top = true;
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ask |= icon_button(ui, icon::ARROW_UP, "Ask", ready, ready).on_hover_text("Ask").clicked();
                        if one_line {
                            ui.push_id("pr-model", |ui| app.pick_from(ui, &mut choice, Approve::Hidden, &allowed));
                        }
                    });
                });
                if !one_line {
                    ui.push_id("pr-model", |ui| app.pick_from(ui, &mut choice, Approve::Hidden, &allowed));
                }
                if choice != before {
                    let mut settings = app.core.lock().settings.clone();
                    settings.pr_provider = (choice.1 != AUTO).then_some(choice.0);
                    app.core.save_settings(settings);
                    self.choice = Some(choice);
                }
                if ask && ready {
                    *start = Some((Action::Ask(self.finding.take()), std::mem::take(&mut self.question)));
                    self.to_top = true;
                }
            } else {
                self.comment_field(ui, app, target, pull, state);
            }
        });
        app.hot.insert("pr-composer", frame.response.rect);
        ui.add_space(8.0);
    }

    fn comment_field(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session) {
        let posting = state.posting;
        let id = egui::Id::new(("pr-comment", &pull.pr.url));
        let ready = !posting && !self.comment.trim().is_empty();
        let mut send = ready && ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter));
        ui.data_mut(|d| d.insert_temp(egui::Id::new(COMMENT_BOX), id));
        self.refs.keys(ui, app, id, &mut self.comment, &target.cwd);
        let edit = egui::ScrollArea::vertical().id_salt("pr-comment-scroll").max_height(120.0).show(ui, |ui| {
            ui.add_enabled(
                !posting,
                egui::TextEdit::multiline(&mut self.comment)
                    .id(id)
                    .hint_text("Write a comment…")
                    .frame(Frame::NONE)
                    .desired_rows(3)
                    .min_size(egui::vec2(0.0, BOX_TEXT))
                    .desired_width(f32::INFINITY),
            )
        }).inner;
        if std::mem::take(&mut self.focus_box) {
            edit.request_focus();
        }
        self.refs.popup(ui, app, &edit, &mut self.comment, &target.cwd);
        if edit.changed() {
            self.adjusted = false;
        }
        if self.adjusted {
            ui.add(egui::Label::new(RichText::new("Text adjusted for mentions, hidden comments or length. Check it, then send again.").size(12.0).color(p().warn)).wrap());
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = icon_button(ui, icon::ARROW_UP, "Post comment", ready, ready).on_hover_text("Post comment  ⌘↵");
                send |= button.clicked() && !button.double_clicked() && !button.triple_clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let words = if posting { "Sending to GitHub…" } else { "Posts to GitHub" };
                    ui.add(egui::Label::new(RichText::new(words).size(12.0).color(p().faint)).truncate());
                });
            });
        });
        if send {
            self.send_comment(app, target, pull);
        }
    }

    fn give_verdict(&mut self, app: &mut App, target: &Target, pull: &Arc<PullInfo>, approve: bool) {
        let written = !self.comment.trim().is_empty();
        if !approve && !written {
            (self.asking, self.focus_box) = (false, true);
            return app.toast("Write what should change, then press Request changes");
        }
        if written && self.asking {
            (self.asking, self.focus_box) = (false, true);
            return app.toast(format!("This comment goes with it. Press {} again to send both", if approve { "Approve" } else { "Request changes" }));
        }
        if written {
            match ready_to_post(&mut self.comment, &mut self.hold_until) {
                Some(true) => self.adjusted = false,
                Some(false) => {
                    self.adjusted = true;
                    return;
                }
                None => return,
            }
        }
        let body = if written { self.comment.clone() } else { String::new() };
        app.core.act_on_pull(target.clone(), pull.clone(), if approve { PullEdit::Approve(body) } else { PullEdit::AskChanges(body) });
    }

    fn send_comment(&mut self, app: &mut App, target: &Target, pull: &Arc<PullInfo>) {
        match ready_to_post(&mut self.comment, &mut self.hold_until) {
            Some(true) => {
                self.adjusted = false;
                app.core.post_pull_comment(target.clone(), pull.clone(), self.comment.clone(), None);
            }
            Some(false) => self.adjusted = true,
            None => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn summary_tab(
        &mut self,
        ui: &mut Ui,
        app: &mut App,
        target: &Target,
        pull: &Arc<PullInfo>,
        session: &Arc<Mutex<Session>>,
        state: &Session,
        busy: bool,
        start: &mut Option<(Action, String)>,
    ) -> bool {
        let mut focus = false;
        let mut focus_edit = false;
        section_head(ui, icon::TEXT_ALIGN_LEFT, "Description", 0, |ui| {
            if pull.mine && self.edit.is_none() {
                let edit = ui.add_enabled(!busy, egui::Button::new(ico(icon::PENCIL_SIMPLE).size(13.0).color(p().muted)).frame_when_inactive(false));
                edit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !busy, "Edit description"));
                if edit.on_hover_text("Edit description").clicked() {
                    self.edit = Some(helper::Edit { original: pull.clone(), title: pull.pr.title.clone(), body: pull.body.clone(), error: String::new(), tick: false });
                    focus_edit = true;
                }
            }
        });
        if let Some(edit) = &mut self.edit {
            let id = egui::Id::new(("pr-description", &pull.pr.url));
            self.refs.keys(ui, app, id, &mut edit.body, &target.cwd);
            let escape = app.escape_text_edit.is_some_and(|focused| focused == id || focused == id.with("title"))
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
            ui.add(egui::TextEdit::singleline(&mut edit.title).id(id.with("title")).hint_text("Title").margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY));
            egui::ScrollArea::vertical().id_salt(id.with("scroll")).max_height(260.0).show(ui, |ui| {
                let body = ui.add(egui::TextEdit::multiline(&mut edit.body).id(id).hint_text("Description").margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY).desired_rows(8));
                if focus_edit {
                    body.request_focus();
                }
                self.refs.popup(ui, app, &body, &mut edit.body, &target.cwd);
            });
            if !edit.error.is_empty() {
                ui.add(egui::Label::new(RichText::new(&edit.error).color(p().bad)).wrap());
            }
            let close = ui.horizontal_wrapped(|ui| {
                let save = ui.add_enabled(!busy && !edit.title.trim().is_empty(), primary_button("Save"));
                let cancel = ui.button("Cancel").clicked();
                let write = ui.add_enabled(!busy, egui::Button::new((ico(icon::SPARKLE).size(13.0), "Write with AI"))).clicked();
                if write {
                    *start = Some((Action::Describe, String::new()));
                }
                escape || cancel || write || save.clicked() && !save.double_clicked() && app.core.post_pull_edit(target.clone(), edit.clone())
            }).inner;
            if close {
                self.edit = None;
            }
        } else {
            let body = github::readable(&pull.body, 16_000);
            if body.is_empty() {
                ui.label(RichText::new("No description.").color(p().muted));
            } else {
                let cut = pull.body.len() > 16_000;
                let saving = self.ticking && state.ticks.is_some();
                let tickable = pull.mine && state.running.is_none() && (!state.posting || saving) && github::ticked(&pull.body, &body, cut, 0).is_some();
                let mut clicked = None;
                rich_ticking(ui, &mut app.side_md, "pull-body", &body, tickable.then_some(&mut clicked));
                if let Some(next) = clicked.and_then(|at| github::ticked(&pull.body, &body, cut, at)) {
                    let edit = helper::Edit { original: pull.clone(), title: pull.pr.title.clone(), body: next.clone(), error: String::new(), tick: true };
                    if app.core.post_pull_edit(target.clone(), edit) {
                        self.ticking = true;
                        self.loading = None;
                        self.pull = Some(Arc::new(PullInfo { body: next, ..(**pull).clone() }));
                        ui.ctx().request_repaint();
                    }
                }
            }
        }
        section_end(ui);
        self.comments(ui, app, target, pull, state);
        section_end(ui);
        section_head(ui, icon::SPARKLE, "Agent answers", 0, |ui| audience(ui, icon::LOCK_SIMPLE, "Only you"));
        let newest = state.answers.iter().rposition(|a| a.action == Action::Review);
        let replaced = |index: usize, a: &Answer| a.action == Action::Review && a.head != pull.pr.head && Some(index) != newest;
        for (at, (index, answer)) in state.answers.iter().enumerate().filter(|(n, a)| !replaced(*n, a)).enumerate() {
            ui.push_id(index, |ui| {
                if at > 0 {
                    ui.separator();
                    ui.add_space(14.0);
                }
                if state.running.is_none() && state.error.is_none() && index + 1 == state.answers.len() && std::mem::take(&mut self.watching) {
                    ui.scroll_to_cursor(Some(Align::TOP));
                }
                let made = state.made.get(&index).map_or_else(
                    || answer.by.short_label().to_string(),
                    |(model, at)| {
                        let model = if matches!(model.as_str(), "" | "default") { answer.by.short_label().into() } else { crate::state::model_label(&app.core.lock(), model) };
                        format!("{} · {}", github::one_line(&model, 28), agents::short_age(crate::core::unix_now(), *at))
                    },
                );
                answer_head(ui, if answer.question.is_empty() { answer.action.label() } else { &answer.question }, answer.by, &made);
                ui.add_space(8.0);
                if answer.action == Action::Review {
                    focus |= self.review_answer(ui, ReviewCall { app, target, pull, session, state, index, busy, start });
                } else {
                    focus |= self.answer(ui, app, target, pull, state, index);
                }
            });
            ui.add_space(14.0);
        }
        if state.answers.is_empty() && state.running.is_none() {
            ui.add(egui::Label::new(RichText::new("Ask about this pull request below.").color(p().faint)).wrap());
        }
        if let Some(action) = state.running {
            let line = ui.scope(|ui| guide(ui, true, &format!("{} · Reading the diff…", action.label()))).response.rect;
            self.watching = self.follow || ui.is_rect_visible(line);
            if std::mem::take(&mut self.follow) {
                ui.scroll_to_cursor(Some(Align::BOTTOM));
            }
        }
        if let Some(error) = &state.error {
            ui.colored_label(p().bad, error);
        }
        if let Some((preview, error)) = &state.failed_post {
            ui.colored_label(p().bad, error);
            if ui.button("Reopen preview").clicked() {
                self.preview = Some(preview.clone());
            }
        }
        focus
    }

    fn comments(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session) {
        let now = crate::core::unix_now();
        let fixes = Fixes::read(app, pull);
        let said = conversation(pull);
        section_head(ui, icon::CHAT_CIRCLE, "Comments", said.len(), |_| {});
        if said.is_empty() {
            ui.label(RichText::new("No comments yet.").color(p().faint));
        }
        let age = |at: Option<i64>| at.map(|at| history::age(now, at));
        for (at, entry) in said.iter().enumerate() {
            let more = at + 1 < said.len();
            match *entry {
                Said::Note(n) => {
                    let c = &pull.comments[n];
                    let body = github::readable(&c.body, 4096);
                    on_rail(ui, &c.author, more, |ui| {
                        ui.horizontal(|ui| head_line(ui, &c.author, age(c.created_at), |ui| {
                            let more = small_button(ui, |ui| icon_button(ui, icon::DOTS_THREE, "Comment actions", false, true));
                            egui::Popup::menu(&more).show(|ui| {
                                menu_list(ui);
                                if menu_pick(ui, icon::CHAT_CIRCLE, "Add to chat", body.is_empty().then_some("Nothing to quote")) {
                                    add_to_chat(app, pull.pr.number, &c.author, &body);
                                }
                            });
                        }));
                        if !body.is_empty() {
                            rich(ui, &mut app.side_md, &format!("pull-comment-{n}"), &body);
                        }
                    });
                }
                Said::Review(n) => {
                    let c = &pull.pr.comments[n];
                    let Some((who, _, _)) = c.said.first() else { continue };
                    let texts: Vec<(usize, &str, String)> = c.said.iter().enumerate().map(|(i, (by, _, text))| (i, by.as_str(), github::readable(text, 1536))).filter(|(_, _, t)| !t.is_empty()).collect();
                    let quoted: Vec<String> = texts.iter().map(|(i, by, text)| if *i == 0 { text.clone() } else { format!("{by}: {text}") }).collect();
                    let resolved = match &state.acting {
                        Some(PullEdit::Resolve(id, done)) if *id == c.id => *done,
                        _ => c.resolved,
                    };
                    if resolved && !c.path.is_empty() {
                        on_rail(ui, who, more, |ui| {
                            ui.horizontal(|ui| {
                                head_line(ui, who, Some("Resolved".into()), |ui| {
                                    let waiting = state.posting;
                                    if c.can_resolve && small_button(ui, |ui| icon_button(ui, icon::ARROW_COUNTER_CLOCKWISE, "Open again", false, !waiting)).on_hover_text("Open again").clicked() {
                                        app.core.act_on_pull(target.clone(), pull.clone(), PullEdit::Resolve(c.id, false));
                                    }
                                    if small_button(ui, |ui| icon_button(ui, icon::EYE, "Show the comment", false, true)).on_hover_text("Show the comment").clicked() {
                                        self.sub = Some(Sub::Comment(c.id));
                                    }
                                });
                            });
                        });
                        continue;
                    }
                    on_rail(ui, who, more, |ui| {
                        let place = format!("{}\n{}", c.place(), quoted.join("\n\n"));
                        ui.horizontal(|ui| {
                            head_line(ui, who, age(c.times.first().copied().flatten()), |ui| {
                                self.comment_actions(ui, app, target, pull, state, &fixes, c, &place);
                            });
                        });
                        if c.path.is_empty() {
                            let (_, color, word) = review_word("CHANGES_REQUESTED");
                            ui.label(RichText::new(word).size(12.0).color(color));
                        }
                        for (i, by, text) in &texts {
                            if *i > 0 {
                                ui.add_space(4.0);
                                comment_head(ui, by, age(c.times.get(*i).copied().flatten()), |_| {});
                            }
                            rich(ui, &mut app.side_md, &format!("review-comment-{}-{i}", c.id), text);
                        }
                        if !c.path.is_empty() {
                            self.place_link(ui, c);
                        }
                        self.reply_box(ui, app, target, pull, state, c);
                    });
                }
                Said::Verdict(n) => {
                    let r = &pull.reviewers[n];
                    let (_, color, word) = review_word(&r.state);
                    let body = github::readable(&r.body, 4096);
                    on_rail(ui, &r.login, more, |ui| {
                        ui.horizontal(|ui| head_line(ui, &r.login, age(r.at), |_| {}));
                        ui.label(RichText::new(word).size(12.0).color(color));
                        if !body.is_empty() {
                            rich(ui, &mut app.side_md, &format!("pull-verdict-{n}"), &body);
                        }
                    });
                }
            }
        }
        if self.scroll_after.as_ref().is_some_and(|before| !Arc::ptr_eq(before, pull)) {
            self.scroll_after = None;
            ui.scroll_to_cursor(Some(Align::BOTTOM));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn comment_actions(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session, fixes: &Fixes, c: &github::Comment, quote: &str) {
        let open = pull.pr.state == "OPEN";
        let thread = !c.path.is_empty();
        let fixed = fixes.fixed(c.id);
        let fixing = fixes.comments.contains(&c.id);
        let more = small_button(ui, |ui| icon_button(ui, icon::DOTS_THREE, "Comment actions", false, true));
        egui::Popup::menu(&more).show(|ui| {
            menu_list(ui);
            if open && !c.answered && !fixed && !fixing {
                let who = fixes.thread.as_ref().map_or("an agent", |t| t.provider.short_label());
                if menu_pick(ui, icon::LIGHTNING, &format!("Fix with {who}"), fixes.held()) {
                    start_fix(ui.ctx(), app, pull, &Pr { checks: vec![], comments: vec![c.clone()], ..pull.pr.clone() });
                }
            }
            if thread && menu_pick(ui, icon::ARROW_BEND_UP_LEFT, "Reply", None) {
                self.replying = (self.replying != Some(c.id)).then_some(c.id);
            }
            if menu_pick(ui, icon::CHAT_CIRCLE, "Add to chat", None) {
                add_to_chat(app, pull.pr.number, &c.said[0].0, quote);
            }
            if open && thread && c.can_resolve {
                ui.separator();
                if menu_pick(ui, icon::CHECK, "Resolve", state.posting.then_some("Waiting for GitHub")) {
                    app.core.act_on_pull(target.clone(), pull.clone(), PullEdit::Resolve(c.id, true));
                }
            }
        });
        if c.answered || !open {
            return;
        }
        ui.spacing_mut().item_spacing.x = 6.0;
        if fixed {
            ui.label(RichText::new("Fixed").size(12.5).color(p().good));
            ui.label(ico(icon::CHECK).size(12.0).color(p().good));
        } else if fixing {
            ui.label(RichText::new("Fixing").size(12.5).color(p().running));
            spin(ui, 12.0, p().running);
        }
    }

    fn reply_box(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session, c: &github::Comment) {
        let failed = state.comment_error.as_ref().filter(|(_, to, _)| *to == Some(c.id));
        if self.replying != Some(c.id) {
            return;
        }
        ui.add_space(8.0);
        let id = egui::Id::new(("pr-inline-reply", c.id));
        let fresh = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or(id.with("open"), 0u64), c.id) != c.id);
        let mut send = false;
        compose_frame().inner_margin(Margin { left: 12, right: 6, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let draft = self.replies.entry(c.id).or_default();
                let ready = !state.posting && !draft.trim().is_empty();
                send = ready && !composer::ime_composing_for(ui, id) && ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| !i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, Key::Enter));
                let button = icon_button(ui, icon::ARROW_UP, "Send reply", ready, ready).on_hover_text("Posts to GitHub");
                send |= button.clicked() && !button.double_clicked() && !button.triple_clicked();
                let who = c.said.first().map_or("", |s| s.0.as_str());
                let edit = ui.add_enabled(
                    !state.posting,
                    egui::TextEdit::multiline(draft).id(id).hint_text(format!("Reply to {}", github::one_line(who, 40))).frame(Frame::NONE).desired_rows(1).desired_width(ui.available_width()),
                );
                if fresh {
                    edit.request_focus();
                }
            });
        });
        if let Some((_, _, error)) = failed {
            ui.add(egui::Label::new(RichText::new(error).size(12.0).color(p().bad)).wrap());
        }
        if send && let Some(draft) = self.replies.get_mut(&c.id) {
            match ready_to_post(draft, &mut self.hold_until) {
                Some(true) => {
                    app.core.post_pull_comment(target.clone(), pull.clone(), draft.clone(), Some(c.id));
                }
                Some(false) => app.toast_as(Tone::Warn, "Reply adjusted for mentions, hidden comments or length. Check it, then send again."),
                None => {}
            }
        }
    }

    /// Where a review comment sits in the code, which opens it. A review's own text has no line.
    fn place_link(&mut self, ui: &mut Ui, comment: &github::Comment) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if !comment.path.is_empty() {
                let place = egui::Button::new(RichText::new(comment.place()).font(mono(11.5)).color(p().muted)).frame(false).wrap();
                let response = ui.add(place).on_hover_text("Open the comment").on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    self.sub = Some(Sub::Comment(comment.id));
                }
            }
            if comment.answered {
                chip(ui, p().faint, if comment.resolved { "Resolved" } else { "Answered" });
            }
        });
    }

    fn shown_diff(&self) -> Option<ParsedDiff> {
        let diff = match &self.commit {
            Some(commit) => commit.diff.as_ref(),
            None => self.diff.as_ref(),
        };
        diff.and_then(|d| d.as_ref().ok()).cloned()
    }

    fn ensure_diff(&mut self, ui: &Ui, core: &Arc<Core>, target: &Target, pull: &Arc<PullInfo>) {
        if self.diff_head.as_deref() != Some(&pull.pr.head) {
            self.diff_head = Some(pull.pr.head.clone());
            self.diff = None;
            self.diff_job = None;
            self.merged_files.clear();
            self.toggled_files.clear();
            self.commit = None;
        }
        if let Some((head, result)) = self.diff_job.as_ref().and_then(|(h, j)| take(j).map(|r| (h.clone(), r))) {
            self.diff_job = None;
            if head == pull.pr.head {
                self.diff = Some(result);
                self.merged_files.clear();
            }
        }
        if self.diff.is_none() && self.diff_job.is_none() {
            let (cwd, pull, head) = (target.cwd.clone(), pull.clone(), pull.pr.head.clone());
            let (core, project) = (core.clone(), target.project.clone());
            self.diff_job = Some((head, spawn_job(ui.ctx(), move || {
                core.load_viewed(&project);
                load_diff(&cwd, &pull, None)
            })));
        }
    }

    fn cached_merged_files(
        &mut self,
        index: usize,
        answer: &Arc<Answer>,
        extra: Option<&Arc<helper::ReviewExtra>>,
    ) -> Arc<Vec<ReviewFile>> {
        let diff = self.diff.as_ref().and_then(|r| r.as_ref().ok()).cloned();
        let hit = self.merged_files.get(&index).is_some_and(|cached| {
            Arc::ptr_eq(&cached.answer, answer)
                && match (&cached.extra, extra) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
                && match (&cached.diff, &diff) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
        });
        if !hit {
            let loaded_diff = diff.as_ref().map(|d| d.0.as_slice());
            let files = Arc::new(merge_review_files(extra.map(Arc::as_ref), &answer.issues, loaded_diff));
            self.merged_files.insert(
                index,
                MergedFiles {
                    answer: answer.clone(),
                    extra: extra.cloned(),
                    diff,
                    files,
                },
            );
        }
        self.merged_files.get(&index).unwrap().files.clone()
    }

    fn commit_picker(&mut self, ui: &mut Ui, pull: &PullInfo) {
        if pull.commits.is_empty() {
            return;
        }
        let short = |oid: &str| oid[..oid.len().min(7)].to_string();
        let count = pull.commits.len();
        let current = self.commit.as_ref().map(|c| c.oid.clone());
        let mut picked = current.clone();
        let (title, extra) = match &current {
            Some(oid) => {
                let subject = pull.commits.iter().find(|c| c.oid == *oid).map_or("", |c| c.subject.as_str());
                (subject.to_string(), RichText::new(short(oid)).font(mono(11.5)).color(p().faint))
            }
            None => ("All commits".into(), RichText::new(count.to_string()).size(12.5).color(p().faint)),
        };
        let trigger = egui::Button::new((RichText::new(&title).size(13.0).color(p().text).atom_shrink(true), extra, ico(icon::CARET_DOWN).size(12.0).color(p().faint)))
            .truncate()
            .frame_when_inactive(false)
            .corner_radius(8)
            .min_size(egui::vec2(0.0, 28.0));
        let response = ui
            .scope(|ui| {
                ui.spacing_mut().button_padding.x = 8.0;
                ui.add(trigger)
            })
            .inner
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, format!("Commits shown: {title}")));
        egui::Popup::menu(&response).frame(egui::Frame::popup(&ui.ctx().global_style()).inner_margin(6)).show(|ui| {
            let width = (ui.ctx().content_rect().width() - 40.0).clamp(200.0, 380.0);
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                let total = if count == 1 { "1 commit".to_string() } else { format!("{count} commits") };
                if commit_row(ui, current.is_none(), "All commits", "", &total).clicked() {
                    picked = None;
                }
                ui.separator();
                let now = crate::core::unix_now();
                for commit in pull.commits.iter().rev() {
                    let age = commit.at.map(|at| compact_age(now, at)).unwrap_or_default();
                    let rest = [commit.author.as_str(), age.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                    let on = current.as_deref() == Some(commit.oid.as_str());
                    if commit_row(ui, on, &commit.subject, &short(&commit.oid), &rest).clicked() {
                        picked = Some(commit.oid.clone());
                    }
                }
            });
        });
        if picked != current {
            self.commit = picked.map(|oid| CommitDiff { oid, job: None, diff: None });
            self.toggled_files.clear();
        }
    }

    fn code_tab(&mut self, ui: &mut Ui, app: &App, target: &Target, pull: &Arc<PullInfo>, state: &Session) -> bool {
        let mut focus = false;
        self.ensure_diff(ui, &app.core, target, pull);
        self.commit_picker(ui, pull);
        if let Some(commit) = &mut self.commit {
            if let Some(result) = commit.job.as_ref().and_then(take) {
                commit.job = None;
                commit.diff = Some(result);
            }
            if commit.diff.is_none() && commit.job.is_none() {
                let (cwd, pull, oid) = (target.cwd.clone(), pull.clone(), commit.oid.clone());
                commit.job = Some(spawn_job(ui.ctx(), move || load_diff(&cwd, &pull, Some(&oid))));
            }
        }
        let loaded = match &self.commit {
            Some(commit) => commit.diff.clone(),
            None => self.diff.clone(),
        };
        let Some(diff) = loaded else {
            let skeleton = Skeleton::new(ui, ui.id().with("pr-diff-loading"));
            for (n, fraction) in [0.76, 0.57].into_iter().enumerate() {
                skeleton.row(ui, FILE_ROW_HEIGHT, 0.0, |ui| {
                    skeleton.block(ui, 16.0, 12.0, 4.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        skeleton.block(ui, 16.0, 16.0, 4.0);
                        skeleton.label(ui, 19.0, mono(11.5));
                        skeleton.label(ui, 19.0, mono(11.5));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            skeleton.label(ui, ui.available_width() * fraction, mono(12.0));
                        });
                    });
                });
                if n == 0 {
                    diff::diff_loading(ui, skeleton);
                }
            }
            return false;
        };
        let data = match diff {
            Ok(data) => data,
            Err(error) => {
                diff_unavailable(ui, pull, Some(&format!("Could not read the GitHub diff. {error}")));
                if ui.button("Try again").clicked() {
                    self.diff = None;
                    self.diff_job = None;
                    self.commit = None;
                    self.merged_files.clear();
                }
                return false;
            }
        };
        let files = &data.0;
        if data.1 {
            diff_unavailable(ui, pull, None);
            if files.is_empty() {
                return false;
            }
        }
        if files.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new("No changed files.").color(p().muted));
            return false;
        }
        let shown = self.commit.as_ref().map_or(pull.pr.head.as_str(), |c| c.oid.as_str());
        let store = egui::Id::new(("pr-diff", &pull.pr.url, shown));
        let whole = self.commit.is_none();
        let review = state.answers.iter().enumerate().rev().find(|(_, a)| whole && a.action == Action::Review && a.head == pull.pr.head);
        let quiet = app.core.lock().settings.diff_spacing;
        let mut mark_read = app.reading(ui) && diff::reading_key(ui, Key::V);
        for (idx, file) in files.iter().enumerate() {
            let viewed = self.ticks.contains_key(&file.viewed);
            let open = (!viewed && (files.len() <= 8 || idx == 0)) ^ self.toggled_files.contains(&file.path);
            let display = github::one_line(&file.path, 200);
            let mut mark = None;
            let row_resp = row_of(ui, FILE_ROW_HEIGHT, &display, false, 0.0, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                ui.label(ico(if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }).color(p().faint));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !file.viewed.is_empty() {
                        mark = Some(viewed_box(ui, viewed, &display, "Viewed"));
                    }
                    ui.label(RichText::new(format!("−{}", file.removed)).font(mono(11.5)).color(p().removed()));
                    ui.label(RichText::new(format!("+{}", file.added)).font(mono(11.5)).color(p().added()));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        path_label(ui, &display, mono(12.0), if viewed { p().faint } else { p().text });
                    });
                });
            })
            .on_hover_text(&display);
            ui.painter().hline(row_resp.rect.x_range(), row_resp.rect.bottom() + 1.0, Stroke::new(1.0, p().line));
            if mark.is_some_and(|mark| mark.clicked()) {
                app.core.set_viewed(&target.project, &file.viewed, !viewed);
                self.toggled_files.remove(&file.path);
            } else if row_resp.clicked() && !self.toggled_files.remove(&file.path) {
                self.toggled_files.insert(file.path.clone());
            }
            let slot = store.with((idx, "open-lines"));
            if !open {
                lines::Reader::close(ui, slot);
                continue;
            }
            ui.push_id(("pr-file", idx), |ui| {
                if let Some(note) = file.note {
                    ui.add(egui::Label::new(tag(note)).wrap());
                }
                let pair = pictures::pair(&target.cwd, &file.path, &file.blob, false).filter(|_| file.lines.is_empty());
                let Some(pair) = pair else {
                    let source = lines::Source::of(&target.cwd, file, false).filter(|_| !data.1);
                    let reader = lines::Reader::open(ui, slot, file.into(), source, quiet);
                    review::diff_rows(ui, store.with(idx), (&file.lines, &file.nums), Some(&reader), &HashMap::new());
                    return;
                };
                if !pictures::show(ui, &pair, ui.ctx().content_rect().height() - review::PAGE_EDGES) && ui.add(secondary_button("Open on GitHub")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(format!("{}/files", pull.pr.url)));
                }
            });
            if mark_read && !viewed && !file.viewed.is_empty() && review::being_read(ui, row_resp.rect.top()) {
                mark_read = false;
                app.core.set_viewed(&target.project, &file.viewed, true);
                self.toggled_files.remove(&file.path);
            }
            if let Some((answer_idx, answer)) = review {
                let dismissed = state.dismissed.get(&answer_idx);
                for (issue_idx, issue) in answer.issues.iter().enumerate().filter(|(n, i)| i.file == file.path && dismissed.is_none_or(|d| !d.contains(n))) {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(RichText::new(issue.severity.label()).font(medium(12.0)).color(review::severity_ink(issue.severity)));
                        ui.label(RichText::new(format!("line {} · from review", issue.line)).size(12.0).color(p().muted));
                        if let Some(word) = delta_word(issue.delta).filter(|_| answer.repeat) {
                            ui.label(RichText::new(word).font(medium(12.0)).color(p().faint));
                        }
                    });
                    ui.add(egui::Label::new(answer::styled(&github::clean_text(&issue.comment, 2000), 14.0, p().text, false)).wrap());
                    if ui.add(egui::Button::new(RichText::new("Ask about it").size(12.0).color(p().link)).frame(false)).clicked() {
                        self.finding = Some((answer_idx, issue_idx));
                        self.question = format!("How would I fix finding {} on line {}?", issue_idx + 1, issue.line);
                        focus = true;
                    }
                }
            }
            for c in pull.pr.comments.iter().filter(|c| whole && c.path == file.path) {
                let Some((who, _, _)) = c.said.first() else { continue };
                ui.add_space(6.0);
                comment_head(ui, who, None, |_| {});
                self.place_link(ui, c);
                for (_, _, text) in &c.said {
                    let clean = github::clean_text(text, 1536);
                    if !clean.is_empty() {
                        ui.add(egui::Label::new(RichText::new(clean).color(p().text)).wrap());
                    }
                }
            }
            ui.add_space(8.0);
        }
        focus
    }

    fn review_answer(&mut self, ui: &mut Ui, call: ReviewCall<'_>) -> bool {
        let index = call.index;
        let answer = &call.state.answers[index];
        let stale = answer.head != call.pull.pr.head;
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
                        if ui.add_enabled(!call.busy, btn).clicked() {
                            *call.start = Some((Action::Review, String::new()));
                        }
                    }));
                });
            return false;
        }
        self.ensure_diff(ui, &call.app.core, call.target, call.pull);
        match &self.diff {
            Some(Err(error)) => diff_unavailable(ui, call.pull, Some(&format!("Could not read the GitHub diff. {error}"))),
            Some(Ok(data)) if data.1 => diff_unavailable(ui, call.pull, None),
            None => { ui.label(tag("Loading full diff…")); }
            _ => {}
        }
        if answer.cut {
            ui.colored_label(p().warn, "The agent received only the first part of this diff.");
            ui.add_space(4.0);
        }
        if answer.skipped > 0 {
            ui.label(RichText::new(format!("Findings left out: {}", answer.skipped)).size(12.0).color(p().muted));
            ui.add_space(4.0);
        }
        let answer_arc = &call.state.answers[index];
        let extra_arc = call.state.review_extras.get(&index);
        let extra = extra_arc.map(Arc::as_ref);
        let dismissed = call.state.dismissed.get(&index);
        let files = self.cached_merged_files(index, answer_arc, extra_arc);
        let loaded = self.diff.as_ref().and_then(|d| d.as_ref().ok()).cloned();
        let visible_entries: Vec<(usize, Finding, review::FindingStatus)> = answer
            .issues
            .iter()
            .enumerate()
            .filter(|(i, _)| dismissed.is_none_or(|d| !d.contains(i)))
            .map(|(i, issue)| {
                let extra_issue = extra.and_then(|e| e.issues.get(i));
                let title = extra_issue.map(|e| e.title.clone()).unwrap_or_default();
                let suggestion = extra_issue.and_then(|e| e.suggestion.clone()).filter(|s| !s.is_empty());
                let status = delta_word(issue.delta).filter(|_| answer.repeat).map(|word| {
                    (word, issue.moved_from.filter(|_| issue.delta == Delta::Moved).map(|from| format!("Moved from line {from}")))
                });
                let finding = Finding {
                    path: issue.file.clone(),
                    line: issue.line,
                    new_side: !issue.deleted,
                    text: issue.code_line.clone(),
                    note: github::clean_text(&issue.comment, 2000),
                    severity: issue.severity,
                    title,
                    suggestion,
                    kept: None,
                    fixed: false,
                };
                (i, finding, status)
            })
            .collect();
        let summary_comments: Vec<Finding> = visible_entries.iter().map(|(_, f, _)| f.clone()).collect();
        let open_count = visible_entries.len();
        let fixed_count = answer.fixed.len();
        let summary_state = if answer.issues.is_empty() && fixed_count == 0 {
            Reviewed::Found(0)
        } else {
            Reviewed::Found(answer.issues.len().max(1))
        };
        let verdict = if open_count > 0 {
            None
        } else if !answer.issues.is_empty() {
            Some((p().muted, icon::MINUS_CIRCLE, "All findings dismissed"))
        } else if fixed_count > 0 {
            Some((p().good, icon::CHECK_CIRCLE, "All findings fixed"))
        } else {
            None
        };
        let summary_text = extra.map(|e| e.summary.as_str()).unwrap_or_default();
        let fix_target = branch_thread(call.app, call.pull);
        let active_fix = fix_target
            .as_ref()
            .and_then(|t| helper::active_fix_turn(&call.app.core.lock(), t, call.pull.pr.number));
        let active_ref = active_fix.as_ref().map(|(id, turn)| (id.as_str(), *turn));
        let (fix_enabled, fix_tip) = match &fix_target {
            _ if call.pull.pr.state != "OPEN" => (false, "This pull request is no longer open."),
            None if call.pull.pr.fork => (false, "This pull request comes from a fork. Start a thread from it to fix this."),
            None => (true, "Starts an agent on this branch. Leo commits the fix and you push it"),
            Some(t) if !crate::core::pulls::may_watch(t) => (false, "Leo does not run fixes in this kind of thread."),
            Some(t) if !call.app.core.lock().settings.prefs(t.provider).enabled => (false, "This provider is turned off in Settings."),
            Some(t) if !t.queue.is_empty() || t.resume_at.is_some() || call.app.core.lock().working(&t.id) => (false, "Waiting for the agent to finish"),
            Some(t) if t.uncommitted() => (false, "Commit or discard changes before fixing."),
            Some(_) if call.pull.pr.fork => (true, "Sends this to the branch's thread. This PR is from a fork, so you review, commit and push the fix"),
            Some(_) => (true, "Sends this to the branch's thread. Leo commits the fix and you push it"),
        };

        let mut focus = false;
        let mut actions = Vec::new();
        let items: Vec<review::CommentItem<'_>> = visible_entries
            .iter()
            .map(|(id, finding, status)| review::CommentItem {
                id: *id,
                finding,
                status: status.clone(),
                fix_enabled,
                fix_tip,
                fix: if call.state.sent_fix(index, *id, active_ref) {
                    review::FixState::Fixing
                } else if fix_target.as_ref().is_some_and(|t| call.state.fixed(index, *id, t, &call.pull.pr.head)) {
                    review::FixState::Fixed
                } else {
                    review::FixState::Open
                },
            })
            .collect();

        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            review::summary_card(ui, &review::SummaryView { state: summary_state, running: false, verdict, detail: "", summary: summary_text, files: &files, comments: &summary_comments });
            review::findings_list(ui, ui.id().with(("pr-findings", &call.pull.pr.url, index)), &items, &mut actions);
            if !files.is_empty() {
                let keys: Vec<_> = files.iter().map(|f| &f.viewed).filter(|key| !key.is_empty()).collect();
                ui.add_space(14.0);
                review::files_title(ui, keys.iter().filter(|key| self.ticks.contains_key(**key)).count(), keys.len());
                ui.add_space(8.0);
            }
            let quiet = call.app.core.lock().settings.diff_spacing;
            let mut mark_read = call.app.reading(ui) && diff::reading_key(ui, Key::V);
            for (at, file) in files.iter().enumerate() {
                let on_file: Vec<review::CommentItem<'_>> = items.iter().filter(|i| i.finding.path == file.path).cloned().collect();
                let full = loaded.as_ref().and_then(|d| d.0.get(at)).filter(|f| f.path == file.path && !f.lines.is_empty());
                let key = (index, file.path.clone());
                let open = self.open_files.get(&key).copied().unwrap_or(false);
                let card_id = ui.make_persistent_id(("pr-review-file", &call.pull.pr.url, index, &file.path));
                let here = self.review_scroll_to.take_if(|(at, path, _)| *at == index && *path == file.path).map(|(.., line)| line);
                let viewed = (!file.viewed.is_empty()).then(|| self.ticks.contains_key(&file.viewed));
                let mut card = review::FileCardState { open, scroll_to: here, full, cwd: &call.target.cwd, quiet, viewed, key: mark_read };
                review::file_diff_card(ui, card_id, file, &on_file, &mut card);
                mark_read = card.key;
                if card.viewed != viewed {
                    call.app.core.set_viewed(&call.target.project, &file.viewed, viewed == Some(false));
                }
                if let Some(line) = card.scroll_to {
                    self.review_scroll_to = Some((index, file.path.clone(), line));
                }
                if card.open != open {
                    self.open_files.insert(key, card.open);
                }
            }
            if !answer.fixed.is_empty() {
                let fixed_id = ui.make_persistent_id(("pr-review-fixed", &call.pull.pr.url, index));
                fixed_findings_card(ui, fixed_id, &answer.fixed, &mut self.fixed_open);
            }
            if !answer.issues.is_empty() {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(url) = call.state.posted.get(&index) {
                            ui.hyperlink_to("Posted on GitHub", url);
                        } else if !call.state.posting && ui.add(secondary_button("Post to GitHub")).clicked() {
                            let mut preview = Preview::new(call.pull.clone(), index, answer);
                            if let Some(dismissed) = dismissed {
                                for &d in dismissed {
                                    if let Some(slot) = preview.comments.get_mut(d) {
                                        slot.0 = false;
                                    }
                                }
                            }
                            self.preview = Some(preview);
                        }
                    });
                });
            }
        });

        for action in actions {
            match action {
                review::CardAction::Fix(_) | review::CardAction::FixAll => {
                    let wanted: Vec<usize> = match action {
                        review::CardAction::Fix(id) => vec![id],
                        _ => items.iter().filter(|i| i.fix == review::FixState::Open).map(|i| i.id).collect(),
                    };
                    let extra_of = |id: usize| extra.and_then(|e| e.issues.get(id));
                    if !fix_enabled {
                        continue;
                    }
                    let (mut text, mut ids) = (String::new(), vec![]);
                    for id in wanted {
                        let Some(issue) = answer.issues.get(id) else { continue };
                        let one = helper::pr_fix_text(issue, extra_of(id));
                        if !ids.is_empty() && text.len() + one.len() + 2 > github::FINDINGS_CAP {
                            break;
                        }
                        if !ids.is_empty() {
                            text.push_str("\n\n");
                        }
                        text.push_str(&one);
                        ids.push(id);
                    }
                    if ids.is_empty() {
                        continue;
                    }
                    let (session, core, ctx) = (call.session.clone(), call.app.core.clone(), ui.ctx().clone());
                    let started = move |thread: String| {
                        let turn = core.lock().thread(&thread).and_then(|t| t.harness.pull.fixing.as_ref().map(|f| f.turn));
                        if let Some(turn) = turn {
                            let mut session = session.lock().unwrap();
                            for id in ids {
                                session.record_sent_fix(index, id, thread.clone(), turn);
                            }
                        }
                        ctx.request_repaint();
                    };
                    if let Some(t) = &fix_target {
                        let (folder, thread) = (thread_dir(&call.app.core.lock(), t), t.id.clone());
                        call.app.core.fix_pull_finding(&t.id, &folder, &call.pull.pr, &text, move || started(thread));
                    } else {
                        let ask = issues::Ask { pull: call.pull.pr.clone(), work: issues::Work::Fix(Some((text, Box::new(started)))) };
                        call.app.start_asking(ui.ctx(), entry(call.pull), ask);
                    }
                }
                review::CardAction::OpenThread => {
                    if let Some(t) = &fix_target {
                        call.app.open_thread(t.project.clone(), t.id.clone());
                    }
                }
                review::CardAction::Ask(idx) => {
                    if let Some(issue) = answer.issues.get(idx) {
                        self.finding = Some((index, idx));
                        self.question = format!("How would I fix finding {} on line {}?", idx + 1, issue.line);
                        focus = true;
                    }
                }
                review::CardAction::Dismiss(idx) => {
                    call.app.core.dismiss_pr_finding(&call.target.project, &call.pull.pr.url, index, idx);
                }
                review::CardAction::Copy(text) => {
                    ui.ctx().copy_text(text);
                    call.app.toast_as(Tone::Good, "Copied suggestion");
                }
                review::CardAction::JumpFile(path, line) => {
                    self.open_files.insert((index, path.clone()), true);
                    self.review_scroll_to = Some((index, path, line));
                }
            }
        }
        focus
    }

    fn answer(&mut self, ui: &mut Ui, app: &mut App, target: &Target, pull: &Arc<PullInfo>, state: &Session, index: usize) -> bool {
        let answer = &state.answers[index];
        let stale = answer.head != pull.pr.head;
        if stale {
            ui.colored_label(p().warn, "This PR has new commits since this answer.");
        }
        if answer.cut {
            ui.colored_label(p().warn, "The agent received only the first part of this diff.");
        }
        if answer.skipped > 0 {
            ui.label(RichText::new(format!("Findings left out: {}", answer.skipped)).size(12.0).color(p().muted));
        }
        let text = github::clean_text(&answer.text, 32_000);
        let shaped = matches!(answer.action, Action::Explain | Action::Ask(_)) && {
            if answer.action == Action::Explain && !stale {
                self.ensure_diff(ui, &app.core, target, pull);
            }
            let diff = self.diff.as_ref().filter(|_| !stale).and_then(|d| d.as_ref().ok()).cloned();
            answer::show(ui, ui.id().with(("pull-answer", &pull.pr.url, index)), &text, diff.as_ref().map_or(&[], |d| &d.0))
        };
        if !shaped {
            inert(ui, &mut app.side_md, &format!("pull-answer-{index}"), &github::without_links(&text));
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if answer.action == Action::Describe && ui.button("Copy").clicked() {
                ui.ctx().copy_text(answer.text.clone());
            }
            if answer.action != Action::Describe {
                if let Some(url) = state.posted.get(&index).filter(|_| answer.action != Action::Review) {
                    ui.hyperlink_to("Posted on GitHub", url);
                } else if ui.button("Use as comment").clicked() {
                    add_to_draft(&mut self.comment, &github::post_text(&answer.text, 32_000));
                    (self.asking, self.focus_box) = (false, true);
                }
            } else if let Some(url) = state.posted.get(&index) {
                ui.hyperlink_to("Posted on GitHub", url);
            } else if !state.posting && ui.button("Preview post…").clicked() {
                self.preview = Some(Preview::new(pull.clone(), index, answer));
            }
        });
        false
    }
}

struct ReviewCall<'a> {
    app: &'a mut App,
    target: &'a Target,
    pull: &'a Arc<PullInfo>,
    session: &'a Arc<Mutex<Session>>,
    state: &'a Session,
    index: usize,
    busy: bool,
    start: &'a mut Option<(Action, String)>,
}

fn diff_line_pair(n: usize, text: &str) -> (usize, usize) {
    if text.starts_with("@@") {
        (0, 0)
    } else {
        match text.as_bytes().first() {
            Some(b'-') => (n, 0),
            Some(b'+') => (0, n),
            _ => (0, n),
        }
    }
}

fn merge_review_files(extra: Option<&helper::ReviewExtra>, issues: &[helper::Issue], loaded_diff: Option<&[FileChange]>) -> Vec<ReviewFile> {
    let mut files: Vec<ReviewFile> = extra.map(|e| e.files.clone()).unwrap_or_default();
    let mut full_paths = HashSet::new();
    if let Some(loaded) = loaded_diff {
        let mut stored: BTreeMap<_, _> = files.drain(..).map(|f| (f.path.clone(), f)).collect();
        for df in loaded {
            let mut file = stored.remove(&df.path).unwrap_or_else(|| ReviewFile { path: df.path.clone(), ..Default::default() });
            file.added = df.added;
            file.removed = df.removed;
            file.viewed.clone_from(&df.viewed);
            file.blob.clone_from(&df.blob);
            if !df.lines.is_empty() {
                full_paths.insert(df.path.as_str());
            }
            files.push(file);
        }
        files.extend(stored.into_values());
    }
    let stored_paths: HashSet<_> = files.iter().filter(|f| !f.lines.is_empty()).map(|f| f.path.clone()).collect();
    for issue in issues {
        let entry = match files.iter().position(|f| f.path == issue.file) {
            Some(at) => &mut files[at],
            None => {
                files.push(ReviewFile { path: issue.file.clone(), ..Default::default() });
                files.last_mut().unwrap()
            }
        };
        if full_paths.contains(entry.path.as_str()) || stored_paths.contains(&entry.path) {
            continue;
        }
        for (n, text) in &issue.lines {
            let pair = diff_line_pair(*n, text);
            if pair != (0, 0) && entry.nums.contains(&pair) {
                continue;
            }
            entry.lines.push(text.clone());
            entry.nums.push(pair);
        }
    }
    files
}

fn fixed_findings_card(ui: &mut Ui, id: egui::Id, fixed: &[helper::FixedIssue], open: &mut bool) {
    let openness = disclosure_openness(ui.ctx(), id, *open);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), Sense::click());
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
    let label = format!("{} fixed since the last review", fixed.len());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, *open, &label));
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect.shrink2(egui::vec2(0.0, 1.0)), 8, p().wash);
    }
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(4.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
    row.spacing_mut().item_spacing.x = 8.0;
    let (caret, _) = row.allocate_exact_size(egui::vec2(14.0, 18.0), Sense::hover());
    disclosure_caret(&mut row, caret, openness, p().faint, 12.0);
    row.label(ico(icon::CHECK_CIRCLE).size(14.0).color(p().good));
    row.add(egui::Label::new(RichText::new(label).size(13.0).color(p().muted)).truncate().selectable(false));
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *open = !*open;
    }
    disclosure_body(ui, id, *open, |ui| {
        Frame::new().inner_margin(Margin { left: 26, right: 0, top: 4, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            for item in fixed {
                ui.add(egui::Label::new(answer::styled(&github::clean_text(&item.comment, 2000), 13.0, p().muted, false)).wrap());
                ui.add(egui::Label::new(RichText::new(format!("{}:{}", item.file, item.line)).font(mono(12.0)).color(p().faint)).wrap());
                ui.add_space(8.0);
            }
        });
    });
}

fn delta_word(delta: Delta) -> Option<&'static str> {
    match delta {
        Delta::Plain => None,
        Delta::New => Some("New"),
        Delta::Back => Some("Back"),
        Delta::Moved => Some("Moved"),
    }
}

pub(super) fn rich(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, id: &str, text: &str) {
    rich_ticking(ui, cache, id, text, None);
}

fn rich_ticking(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, id: &str, text: &str, tick: Option<&mut Option<usize>>) {
    ui.scope(|ui| {
        ui.style_mut().text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
        super::thread::markdown_ticking(ui, cache, id, text, p().text, false, tick);
    });
    ui.ctx().output_mut(|out| {
        out.commands.retain(|command| !matches!(command, egui::OutputCommand::OpenUrl(open) if !(open.url.starts_with("https://") || open.url.starts_with("http://"))));
    });
}

fn inert(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, id: &str, text: &str) {
    let before = ui.ctx().output(|out| out.commands.len());
    rich(ui, cache, id, text);
    ui.ctx().output_mut(|out| {
        let added = out.commands.split_off(before.min(out.commands.len()));
        out.commands.extend(added.into_iter().filter(|command| !matches!(command, egui::OutputCommand::OpenUrl(_))));
    });
}

fn confirm(ctx: &egui::Context, preview: &mut Preview, answer: &Answer, cleaned: &mut bool) -> (bool, bool) {
    let (mut cancel, mut send) = (false, false);
    let pull = preview.pull.clone();
    let pr = &pull.pr;
    let (_, owner, repo) = github::repo_of(&pr.url).unwrap();
    let modal = dialog(ctx, egui::Id::new("post-pull")).show(ctx, |ui| {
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
    use crate::core::pr_helper::Severity;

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
    fn every_pull_request_is_listed_and_only_the_ones_on_screen_are_drawn() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.project = Some(project.clone());
        let pulls = (1..=180).map(|number| {
            let mut info = pull();
            (info.pr.number, info.pr.url) = (number, format!("https://github.com/team/repo/pull/{number}"));
            (info.pr.title, info.pr.branch, info.pr.base) = (format!("Change {number}"), format!("work-{number}"), "main".into());
            info.pr.state = ["MERGED", "CLOSED"][number as usize % 2].into();
            info
        });
        let mut browser = Browser::default();
        browser.sync(app.git_project_id().unwrap(), app.thread.clone());
        browser.list = Some(Ok(PullList { total: 420, open: 3, more: true, ..PullList::of(pulls.collect()) }));
        browser.stale = false;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut words = |scroll: f32| {
            let size = egui::vec2(420.0, 700.0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events: vec![
                    egui::Event::PointerMoved(egui::pos2(200.0, 400.0)),
                    egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -scroll), phase: egui::TouchPhase::Move, modifiers: Default::default() },
                ],
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| browser.show(ui, &mut app, None, &[], false));
            browser.listing = None;
            let found: Vec<String> = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect();
            (found, browser.limit)
        };
        words(0.0);
        let (top, limit) = words(0.0);
        assert_eq!(limit, PULLS_PAGE);
        assert!(top.iter().any(|w| w == "work-1 → main") && top.iter().any(|w| w == crate::theme::PULL_CLOSED), "{top:?}");
        assert!(top.iter().any(|w| w == "420 pull requests  ·  3 open  ·  synced just now"), "{top:?}");
        assert!(top.iter().filter(|w| w.starts_with("Change ")).count() < 16, "{top:?}");
        for _ in 0..40 {
            words(2000.0);
        }
        let (end, limit) = words(0.0);
        assert!(end.iter().any(|w| w == "Change 180"), "{end:?}");
        assert!(limit > PULLS_PAGE);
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
        app.signed_in = [true; Provider::ALL.len()];
        let info = Arc::new(pull());
        let session = core.pull_session(&project, &info.pr.url);
        let mut closed = pull();
        closed.pr.state = "MERGED".into();
        closed.pr.number = 43;
        closed.pr.title = "Fix sign-in on startup".into();
        closed.pr.url = "https://github.com/team/repo/pull/43".into();
        let mut browser = Browser::default();
        browser.sync(project.clone(), None);
        browser.list = Some(Ok(PullList::of(vec![pull(), closed])));
        browser.stale = false;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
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
            assert!(list.contains("Merged and closed") && list.contains("2 pull requests  ·  1 open  ·  synced just now"), "{list}");
            browser.detail = Some(Detail {
                pull: Some(info.clone()),
                url: Some(info.pr.url.clone()),
                checked: Some(Instant::now()),
                diff_head: Some(info.pr.head.clone()),
                diff: Some(Ok(Arc::new((vec![], false)))),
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
                detail.contains("Explain") && detail.contains("new commits") && detail.contains("https://example.org/pixel") && detail.contains("Ask"),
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
                    severity: Severity::High,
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
            session.lock().unwrap().review_extras.insert(
                0,
                Arc::new(helper::ReviewExtra {
                    summary: "One bug to fix before merging.".into(),
                    files: vec![ReviewFile {
                        path: "src/ui/an_unusually_long_path_that_needs_to_wrap_on_a_narrow_panel.rs".into(),
                        summary: "Starts background job".into(),
                        added: 1,
                        removed: 0,
                        lines: vec!["@@ -87,1 +87,1 @@".into(), "+start();".into()],
                        nums: vec![(0, 0), (0, 87)],
                        ..Default::default()
                    }],
                    issues: vec![helper::IssueExtra {
                        title: "Empty selection runs".into(),
                        suggestion: Some("if !selected.is_empty() { start(); }".into()),
                    }],
                }),
            );
            let finding = draw(&mut app, &mut browser, width);
            assert!(
                finding.contains("Needs attention, 1 high")
                    && !finding.contains("New")
                    && finding.contains("Starts background job")
                    && finding.contains("Empty selection runs")
                    && finding.contains("Suggested change")
                    && finding.contains("Copy")
                    && finding.contains("Fix")
                    && finding.contains("Ask")
                    && finding.contains("Dismiss")
                    && finding.contains("Post to GitHub"),
                "{finding}"
            );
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
        app.signed_in = [true; Provider::ALL.len()];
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
            ..Default::default()
        }];
        let info = Arc::new(info);
        let diff_raw = "diff --git a/src/upload.rs b/src/upload.rs\n--- a/src/upload.rs\n+++ b/src/upload.rs\n@@ -1,3 +1,4 @@\n fn send() {\n-    post();\n+    retry();\n+    ok();\n }\n";
        let mut parsed = crate::git::parse_diff(diff_raw);
        crate::viewed::stamp("repo", &mut parsed);
        let key = parsed[0].viewed.clone();
        let mut browser = Browser::default();
        browser.sync(project.clone(), None);
        let mut detail = Detail {
            number: Some(42),
            url: Some(info.pr.url.clone()),
            pull: Some(info.clone()),
            checked: Some(Instant::now()),
            diff_head: Some(info.pr.head.clone()),
            diff: Some(Ok(Arc::new((parsed, false)))),
            check_logs_head: Some(info.pr.head.clone()),
            check_logs: HashMap::from([("test\n".into(), Ok(CheckLog { log: "running 2 tests\nassertion failed: retries == 3".into(), seconds: Some(130), failed_steps: 1, ..Default::default() }))]),
            confirm_merge: Some((42, "abc".into())),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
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
            detail.tab = DetailTab::Summary;
            browser.detail = Some(detail);
            let summary = draw(&mut app, &mut browser, width);
            assert!(summary.contains("Uploads retry.") && !summary.contains('\u{1b}') && !summary.contains("<!--"), "{summary}");
            assert!(["sam", "Tests", "Fix all", "Description", "Comments", "Agent answers", "Comment", "Ask agent"].iter().all(|word| summary.contains(word)), "{summary}");
            browser.detail.as_mut().unwrap().asking = true;
            draw(&mut app, &mut browser, width);
            let asking = draw(&mut app, &mut browser, width);
            assert!(["Explain", "Review", "Auto"].iter().all(|word| asking.contains(word)), "{asking}");
            browser.detail.as_mut().unwrap().asking = false;
            let modal = draw(&mut app, &mut browser, width);
            assert!(modal.contains("Confirm merge"), "{modal}");
            detail = browser.detail.take().unwrap();

            detail.tab = DetailTab::Code;
            browser.detail = Some(detail);
            let code = draw(&mut app, &mut browser, width);
            assert!(code.contains("upload.rs") && code.contains("retry()") && code.contains("Check cancelled state.") && code.contains("0 of 1 viewed"), "{code}");
            detail = browser.detail.take().unwrap();

            core.set_viewed(&project, &key, true);
            browser.detail = Some(detail);
            let read = draw(&mut app, &mut browser, width);
            assert!(read.contains("All viewed") && !read.contains("retry()"), "{read}");
            detail = browser.detail.take().unwrap();
            core.set_viewed(&project, &key, false);

            detail.tab = DetailTab::Timeline;
            browser.detail = Some(detail);
            let timeline = draw(&mut app, &mut browser, width);
            assert!(timeline.contains("opened this") && timeline.contains("commented"), "{timeline}");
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
            assert!(comment.contains("#42") && comment.contains("retry();") && comment.contains("Check cancelled state.") && comment.contains("Post reply"), "{comment}");
            detail = browser.detail.take().unwrap();
            detail.sub = None;
        }
        detail.tab = DetailTab::Summary;
        detail.comment = "hello @team <!--no-->".into();
        let target = helper::Target { project: project.clone(), thread: None, cwd: dir.0.to_str().unwrap().into() };
        detail.send_comment(&mut app, &target, &info);
        assert!(detail.adjusted && !detail.comment.contains("<!--"), "{}", detail.comment);
        detail.send_comment(&mut app, &target, &info);
        assert!(!core.pull_session(&project, &info.pr.url).lock().unwrap().posting, "changed text is shown before anything is sent");
        browser.detail = Some(detail);
        draw(&mut app, &mut browser, 320.0);
        let box_ = draw(&mut app, &mut browser, 320.0);
        assert!(box_.contains("adjusted") && box_.contains("Posts to GitHub"), "{box_}");

        let session = core.pull_session(&project, &info.pr.url);
        let mut detail = browser.detail.take().unwrap();
        let cleaned = detail.comment.clone();
        detail.send_comment(&mut app, &target, &info);
        assert!(detail.comment == cleaned && !session.lock().unwrap().posting, "a double press sends nothing");
        detail.comment = "newer words".into();
        session.lock().unwrap().comment_posted = Some((cleaned, None));
        browser.detail = Some(detail);
        draw(&mut app, &mut browser, 320.0);
        assert_eq!(browser.detail.as_ref().unwrap().comment, "newer words");
        browser.sync(project.clone(), Some("other".into()));
        assert!(browser.detail.is_none());
        browser.sync(project.clone(), None);
        browser.detail = Some(Detail { number: Some(42), url: Some(info.pr.url.clone()), pull: Some(info.clone()), checked: Some(Instant::now()), ..Default::default() });
        draw(&mut app, &mut browser, 320.0);
        assert_eq!(browser.detail.as_ref().unwrap().comment, "newer words", "a draft survives switching threads");
        let mut draft = "newer words".to_string();
        add_to_draft(&mut draft, "the answer");
        add_to_draft(&mut draft, "the answer");
        assert_eq!(draft, "newer words\n\nthe answer");

        app.open_pull("https://github.com/team/repo/pull/99".into());
        assert!(app.editor.tab == changes::RightTab::Pulls && app.show_changes);
        assert_eq!(app.pull_browser.detail.unwrap().number, Some(99));
    }

    fn panel(ctx: &egui::Context, app: &mut App, browser: &mut Browser, events: Vec<egui::Event>) -> String {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 900.0))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| browser.show(ui, app, None, &[], false));
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn opened(dir: &crate::core::tests::TestDir, info: PullInfo, tab: DetailTab, diff: ParsedDiff) -> (App, Browser, egui::Context) {
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = crate::core::Core::new(store, || {});
        let mut app = App::new(core.clone(), lock, Default::default());
        let project = core.open_project(dir.0.to_str().unwrap());
        app.project = Some(project.clone());
        let mut browser = Browser::default();
        browser.sync(project, None);
        browser.detail = Some(Detail {
            number: Some(info.pr.number),
            url: Some(info.pr.url.clone()),
            diff_head: Some(info.pr.head.clone()),
            diff: Some(Ok(diff)),
            pull: Some(Arc::new(info)),
            checked: Some(Instant::now()),
            tab,
            ..Default::default()
        });
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        (app, browser, ctx)
    }

    #[test]
    fn a_description_is_edited_in_place_and_escape_cancels_only_from_inside_it() {
        let dir = crate::core::tests::TestDir::new();
        let mut info = pull();
        info.mine = true;
        info.body = "## Why\n\n- **retries**".into();
        let shown = Arc::new(info.clone());
        let (mut app, mut browser, ctx) = opened(&dir, info, DetailTab::Summary, Arc::new((vec![], false)));
        browser.detail.as_mut().unwrap().edit = Some(helper::Edit { original: shown.clone(), title: "Title".into(), body: shown.body.clone(), error: "GitHub said no".into(), tick: false });
        panel(&ctx, &mut app, &mut browser, vec![]);
        let text = panel(&ctx, &mut app, &mut browser, vec![]);
        assert!(["## Why", "**retries**", "Save", "Cancel", "GitHub said no"].iter().all(|word| text.contains(word)), "{text}");
        let escape = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        app.escape_text_edit = Some(egui::Id::new("another-box"));
        panel(&ctx, &mut app, &mut browser, vec![escape.clone()]);
        assert!(browser.detail.as_ref().unwrap().edit.is_some());
        app.escape_text_edit = Some(egui::Id::new(("pr-description", &shown.pr.url)));
        panel(&ctx, &mut app, &mut browser, vec![escape]);
        assert!(browser.detail.as_ref().unwrap().edit.is_none());
    }

    #[test]
    fn a_large_diff_shows_to_its_last_line_and_lays_out_only_what_is_near() {
        let mut raw = String::from("diff --git a/src/big.rs b/src/big.rs\n--- a/src/big.rs\n+++ b/src/big.rs\n@@ -1,50000 +1,50000 @@\n");
        for n in 0..50_000 {
            raw.push_str(&format!("-    let value_{n} = old_call({n});\n+    let value_{n} = new_call({n});\n context line {n}\n"));
        }
        let mut info = pull();
        (info.files, info.added, info.removed) = (1, 50_000, 50_000);
        let parse = Instant::now();
        let diff = parsed_diff(&raw, &info, true, "/no/such/folder");
        let parse = parse.elapsed();
        assert!(!diff.1 && diff.0[0].lines.len() == 150_001);
        info.files = 2;
        assert!(parsed_diff(&raw, &info, true, "/no/such/folder").1, "a file GitHub left out is reported");
        info.files = 1;
        let dir = crate::core::tests::TestDir::new();
        let (mut app, mut browser, ctx) = opened(&dir, info, DetailTab::Code, diff);
        panel(&ctx, &mut app, &mut browser, vec![]);
        let top = panel(&ctx, &mut app, &mut browser, vec![]);
        assert!(top.contains("value_0 = new_call(0)") && !top.contains("value_400 "), "{top}");
        let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -1.0e7), phase: egui::TouchPhase::Move, modifiers: Default::default() };
        panel(&ctx, &mut app, &mut browser, vec![egui::Event::PointerMoved(egui::pos2(200.0, 400.0)), wheel]);
        for _ in 0..60 {
            panel(&ctx, &mut app, &mut browser, vec![]);
        }
        let frames = Instant::now();
        for _ in 0..19 {
            panel(&ctx, &mut app, &mut browser, vec![]);
        }
        let end = panel(&ctx, &mut app, &mut browser, vec![]);
        let frame = frames.elapsed() / 20;
        eprintln!("150,001-line diff: parse {parse:?}, frame at the last line {frame:?}, {} texts laid out", end.lines().count());
        assert!(end.contains("context line 49999"), "{end}");
        assert!(end.lines().count() < 500, "{}", end.lines().count());
    }

    #[test]
    fn a_pull_requests_conversation_holds_everyone_oldest_first() {
        let mut info = pull();
        info.comments = vec![github::PullComment { author: "sam".into(), body: "Later".into(), created_at: Some(30) }];
        let said = |id, path: &str, who: &str, at| github::Comment { id, path: path.into(), line: None, answered: false, said: vec![(who.into(), true, "x".into())], times: vec![Some(at)], ..Default::default() };
        info.pr.comments = vec![said(1, "src/a.rs", "mira", 10), said(2, "", "noor", 20)];
        let verdict = |login: &str, state: &str, at| github::Reviewer { login: login.into(), state: state.into(), at: Some(at), ..Default::default() };
        info.reviewers = vec![verdict("noor", "CHANGES_REQUESTED", 20), verdict("lee", "APPROVED", 40), verdict("kai", "REQUESTED", 50), verdict("ash", "COMMENTED", 60)];
        info.reviewers.push(github::Reviewer { body: "Looks close".into(), ..verdict("bo", "COMMENTED", 70) });
        assert_eq!(conversation(&info), [Said::Review(0), Said::Review(1), Said::Note(0), Said::Verdict(1), Said::Verdict(4)]);
    }

    #[test]
    fn a_pull_request_finds_the_thread_that_works_on_its_branch() {
        let dir = crate::core::tests::TestDir::new();
        let mut info = pull();
        info.pr.branch = "topic".into();
        let (mut app, ..) = opened(&dir, info.clone(), DetailTab::Summary, Default::default());
        let project = app.project.clone().unwrap();
        let found = |app: &App| branch_thread(app, &info).map(|t| t.id);
        let there = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.core.edit(&there, |t| t.cwd = Some("/r/.leo/worktrees/fox".into()));
        assert_eq!(found(&app), None);
        app.core.update(|st| { st.worktree_branches.insert("/r/.leo/worktrees/fox".into(), "topic".into()); });
        assert_eq!(found(&app), Some(there.clone()));
        app.core.edit(&there, |t| t.walled = true);
        assert_eq!(found(&app), None);

        let folder = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.core.edit(&folder, |t| t.harness.from = Some(crate::state::BranchFrom { name: "topic".into(), pull: Some(42), fork: false, url: info.pr.url.clone(), ticket: String::new() }));
        assert_eq!(found(&app), None);
        app.editor.branch_root = app.git_dir();
        app.editor.branch = Some("topic".into());
        assert_eq!(found(&app), Some(folder));
        app.editor.branch = Some("main".into());
        assert_eq!(found(&app), None);
    }

    #[test]
    fn findings_states_render_repeat_first_clean_and_stale() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.project = Some(project.clone());
        app.signed_in = [true; Provider::ALL.len()];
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
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let draw = |app: &mut App, browser: &mut Browser, width: f32| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 4000.0))),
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

        let make_issue = |line, severity, delta, moved_from, comment: &str| helper::Issue {
            severity,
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
            severity: Severity::Medium,
            file: "tests.rs".into(),
            line: 112,
            comment: "Timing test".into(),
            deleted: false,
        };

        {
            let mut s = session.lock().unwrap();
            s.answers = vec![Arc::new(Answer {
                action: Action::Review,
                by: Provider::Codex,
                head: "abc".into(),
                cut: false,
                question: String::new(),
                text: String::new(),
                issues: vec![
                    make_issue(42, Severity::High, Delta::New, None, "New problem"),
                    make_issue(18, Severity::High, Delta::Back, None, "Returned problem"),
                    make_issue(94, Severity::Medium, Delta::Moved, Some(80), "Moved problem"),
                    make_issue(10, Severity::Low, Delta::Plain, None, "Minor note"),
                ],
                skipped: 0,
                repeat: true,
                fixed: vec![fixed_issue.clone()],
            })];
            s.review_extras.clear();
        }
        let repeat = draw(&mut app, &mut browser, 320.0);
        for expected in ["Needs attention, 2 high, 1 medium, 1 low", "New", "Back", "Moved", "Minor note", "Fix all 4", "1 fixed since the last review", "Post to GitHub"] {
            assert!(repeat.contains(expected), "missing {expected} in {repeat}");
        }
        assert!(!repeat.contains("Timing test"), "fixed findings should start collapsed");
        assert!(repeat.find("New problem") < repeat.find("Moved problem") && repeat.find("Moved problem") < repeat.find("Minor note"), "{repeat}");
        assert!(!repeat.contains("+send();"), "files start closed");

        browser.detail.as_mut().unwrap().fixed_open = true;
        browser.detail.as_mut().unwrap().open_files.insert((0, "upload.rs".into()), true);
        let _ = draw(&mut app, &mut browser, 320.0);
        let expanded = draw(&mut app, &mut browser, 320.0);
        assert!(expanded.contains("Timing test") && expanded.contains("+send();"), "{expanded}");

        {
            let mut s = session.lock().unwrap();
            s.answers = vec![Arc::new(Answer {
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
            s.review_extras.clear();
        }
        browser.detail.as_mut().unwrap().fixed_open = false;
        let clean = draw(&mut app, &mut browser, 320.0);
        assert!(clean.contains("All findings fixed") && clean.contains("1 fixed since"), "{clean}");

        {
            let mut s = session.lock().unwrap();
            s.answers = vec![Arc::new(Answer {
                action: Action::Review,
                by: Provider::Codex,
                head: "older".into(),
                cut: false,
                question: String::new(),
                text: String::new(),
                issues: vec![make_issue(1, Severity::High, Delta::New, None, "Old finding")],
                skipped: 0,
                repeat: false,
                fixed: vec![],
            })];
            s.review_extras.clear();
        }
        let stale = draw(&mut app, &mut browser, 320.0);
        assert!(stale.contains("New commits pushed") && stale.contains("Outdated") && stale.contains("Re-review"), "{stale}");

        session.lock().unwrap().answers.push(Arc::new(Answer { action: Action::Review, by: Provider::Codex, head: "abc".into(), cut: false, question: String::new(), text: String::new(), issues: vec![], skipped: 0, repeat: true, fixed: vec![] }));
        let newer = draw(&mut app, &mut browser, 320.0);
        assert!(newer.contains("No issues found") && !newer.contains("Outdated") && !newer.contains("Re-review"), "{newer}");
    }

    #[test]
    fn merge_review_files_combines_summary_diff_and_legacy_lines() {
        let extra = helper::ReviewExtra {
            summary: "Summary".into(),
            files: vec![ReviewFile {
                path: "a.rs".into(),
                summary: "Updates retries".into(),
                added: 1,
                removed: 1,
                ..Default::default()
            }],
            issues: vec![],
        };
        let loaded = vec![FileChange {
            path: "a.rs".into(),
            added: 2,
            removed: 1,
            lines: vec!["@@ -1,1 +1,2 @@".into(), "+retry();".into()],
            nums: vec![(0, 0), (0, 1)],
            ..Default::default()
        }];
        let merged = merge_review_files(Some(&extra), &[], Some(&loaded));
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].summary, "Updates retries");
        assert_eq!((merged[0].added, merged[0].removed), (2, 1));
        assert!(merged[0].lines.is_empty() && merged[0].nums.is_empty());

        let legacy_issues = vec![
            helper::Issue {
                severity: Severity::High,
                file: "b.rs".into(),
                line: 5,
                comment: "One".into(),
                deleted: false,
                lines: vec![(4, " keep".into()), (5, "+one".into())],
                code_line: "one".into(),
                delta: Delta::Plain,
                moved_from: None,
            },
            helper::Issue {
                severity: Severity::Medium,
                file: "b.rs".into(),
                line: 12,
                comment: "Two".into(),
                deleted: true,
                lines: vec![(12, "-two".into())],
                code_line: "two".into(),
                delta: Delta::Plain,
                moved_from: None,
            },
        ];
        let legacy_merged = merge_review_files(None, &legacy_issues, None);
        assert_eq!(legacy_merged.len(), 1);
        assert_eq!(legacy_merged[0].nums, vec![(0, 4), (0, 5), (12, 0)]);
    }

    #[test]
    fn the_page_lists_what_blocks_the_merge_and_follows_each_step() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        app.project = Some(project.clone());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let target = Target { project: project.clone(), cwd: dir.0.to_string_lossy().into_owned(), thread: None };
        let mut detail = Detail::default();
        let lint = crate::git::Check { name: "lint".into(), state: CheckState::Passed, link: "https://github.com/team/repo/actions/lint".into() };
        let step = |name: &str, state, link: &str| github::CheckStep { name: name.into(), state, seconds: Some(72), link: link.into() };
        let found = github::CheckSteps { steps: vec![step("cargo clippy", github::StepState::Passed, "https://github.com/team/repo/actions/lint#step:3:1"), step("Upload", github::StepState::Skipped, "")], ..Default::default() };
        detail.check_steps.read.insert(Steps::key(&lint), (Instant::now(), Ok(found)));
        let frame = |app: &mut App, info: &PullInfo, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(350.0, 900.0))), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                Frame::new().inner_margin(10).show(ui, |ui| detail.head(ui, app, &target, &Arc::new(info.clone()), &Session::default()));
                assert!(ui.min_rect().right() <= 351.0, "{:?}", ui.min_rect());
            });
            let texts: Vec<(String, egui::Pos2)> = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0)) } else { None }).collect();
            (texts, out.platform_output.commands)
        };
        let frame = std::cell::RefCell::new(frame);
        let frame = |app: &mut App, info: &PullInfo, events| (*frame.borrow_mut())(app, info, events);
        let look = |app: &mut App, info: &PullInfo| frame(app, info, vec![]).0.into_iter().map(|(text, _)| text).collect::<Vec<_>>().join("\n");
        let click = |app: &mut App, info: &PullInfo, word: &str| {
            let (texts, _) = frame(app, info, vec![]);
            let at = texts.iter().find(|(text, _)| text == word).unwrap_or_else(|| panic!("no {word} in {texts:?}")).1;
            let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(app, info, vec![egui::Event::PointerMoved(at)]);
            frame(app, info, vec![press(true)]);
            let commands = frame(app, info, vec![press(false)]).1;
            frame(app, info, vec![]);
            (frame(app, info, vec![]).0.into_iter().map(|(text, _)| text).collect::<Vec<_>>().join("\n"), commands)
        };
        let has = |text: &str, all: &[&str], none: &[&str]| {
            assert!(all.iter().all(|w| text.contains(w)) && !none.iter().any(|w| text.contains(w)), "{text}");
        };
        let check = |name: &str, state| crate::git::Check { name: name.into(), state, link: format!("https://github.com/team/repo/actions/{name}") };
        let mut info = pull();
        (info.mine, info.review_needed, info.merge_state) = (true, true, "BLOCKED".into());
        (info.pr.branch, info.pr.base) = ("sync".into(), "main".into());
        info.standing = github::Standing { id: "PR_1".into(), viewer: info.author.clone(), can_edit: true, can_write: true, can_update_branch: true, behind: 3, people: vec!["maya".into()] };
        info.pr.checks = vec![check("test", CheckState::Failed), check("lint", CheckState::Passed)];
        let said = |id, who: &str| github::Comment { id, path: "a.rs".into(), line: Some(1), said: vec![(who.into(), true, "x".into())], can_resolve: true, ..Default::default() };
        info.pr.comments = vec![said(7, "maya"), said(8, "theo")];
        let (tests, _) = click(&mut app, &info, "Tests");
        has(&tests, &["Fix all", "2 comments", "3 behind", "Approval", "Tests failed", "1 of 2", "test", "lint"], &["Merge", "Push"]);
        has(&tests, &[], &["cargo clippy", "Open on GitHub"]);
        let (steps, opened) = click(&mut app, &info, "lint");
        has(&steps, &["Fix all", "cargo clippy", "1m 12s", "Upload", "Skipped", "Open on GitHub"], &["Loading"]);
        assert!(opened.is_empty(), "{opened:?}");
        for (word, page) in [("cargo clippy", "https://github.com/team/repo/actions/lint#step:3:1"), ("Open on GitHub", "https://github.com/team/repo/actions/lint")] {
            let (_, opened) = click(&mut app, &info, word);
            assert!(matches!(opened.as_slice(), [egui::OutputCommand::OpenUrl(url)] if url.url == page), "{opened:?}");
        }
        has(&click(&mut app, &info, "lint").0, &["lint"], &["cargo clippy"]);
        click(&mut app, &info, "Tests");
        has(&click(&mut app, &info, "2 comments").0, &["2 comments open", "maya, theo", "Fix both"], &["Tests failed"]);
        click(&mut app, &info, "2 comments");
        has(&click(&mut app, &info, "3 behind").0, &["3 commits behind main", "Update"], &["Fix both"]);
        click(&mut app, &info, "3 behind");
        has(&click(&mut app, &info, "Approval").0, &["No one has approved", "Ask for a review", "maya"], &["Update"]);
        click(&mut app, &info, "Approval");

        let mut stuck = info.clone();
        (stuck.pr.conflicting, stuck.pr.checks, stuck.pr.comments) = (true, vec![], vec![]);
        for (pull, word) in [(&stuck, "Resolve conflicts"), (&info, "Fix all")] {
            click(&mut app, pull, word);
            let issues = app.issues.take().unwrap_or_else(|| panic!("{word} started nothing"));
            assert!(issues.starts(42), "{word}");
        }

        let id = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&id, |t| {
            (t.status, t.turn, t.harness.pull.number) = (Status::Running, 1, 42);
            t.harness.from = Some(crate::state::BranchFrom { name: "sync".into(), pull: Some(42), fork: false, url: info.pr.url.clone(), ticket: String::new() });
            t.worktree_pending = true;
            t.harness.pull.fixing = Some(crate::state::Fixing { turn: 1, from: Some("abc".into()), checks: true, comments: vec![7, 8], ..Default::default() });
        });
        has(&click(&mut app, &info, "Tests").0, &["Codex is fixing", "Codex is fixing the tests"], &["Fix all", "Push"]);
        click(&mut app, &info, "Tests");

        core.edit(&id, |t| {
            t.status = Status::Idle;
            t.harness.pull.fixing = None;
            t.harness.pull.committed = "abc".into();
            t.harness.pull.made = Some(crate::state::Made { commit: "d".repeat(40), checks: true, comments: vec![7, 8], files: 2 });
        });
        has(&click(&mut app, &info, "Tests").0, &["3 fixes ready", "Push", "Test fix ready", "2 files", "See change"], &["Fix all"]);
        click(&mut app, &info, "Tests");

        let mut ready = info.clone();
        ready.pr.checks.iter_mut().for_each(|c| c.state = CheckState::Passed);
        ready.pr.comments.clear();
        (ready.review_needed, ready.pr.clear) = (false, true);
        has(&look(&mut app, &ready), &["3 fixes ready", "Merge", "Push"], &["Fix all"]);

        info.pr.head = "def".into();
        info.pr.checks[0].state = CheckState::Pending;
        info.pr.comments.clear();
        (info.standing.behind, info.reviewers) = (0, vec![github::Reviewer { login: "maya".into(), state: "REQUESTED".into(), ..Default::default() }]);
        has(&click(&mut app, &info, "Approval").0, &["Tests running", "Waiting for maya"], &["Push", "Fix", "Ask for a review"]);
        click(&mut app, &info, "Approval");

        info.pr.checks[0].state = CheckState::Passed;
        (info.review_needed, info.pr.clear) = (false, true);
        has(&look(&mut app, &info), &["Ready to merge", "Merge"], &["Approval"]);
        info.pr.draft = true;
        has(&look(&mut app, &info), &["Draft", "Mark as ready"], &["Ready to merge"]);
        info.pr.draft = false;

        (info.mine, info.author, info.standing.viewer) = (false, "sam".into(), "maya".into());
        has(&look(&mut app, &info), &["sam wants your review", "Request changes", "Approve"], &["Merge"]);
        info.reviewers[0].state = "APPROVED".into();
        has(&look(&mut app, &info), &["Ready to merge", "Request changes", "Merge"], &["wants your", "Approve"]);
        info.pr.state = "CLOSED".into();
        has(&look(&mut app, &info), &["Closed without merging", "Reopen"], &["Merge\n"]);
        info.pr.state = "MERGED".into();
        has(&look(&mut app, &info), &["Merged into main"], &["Reopen"]);
    }

    fn git(cwd: &str, args: &[&str]) -> String {
        let out = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(cwd).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    struct RealPull {
        app: App,
        target: Target,
        info: PullInfo,
        detail: Detail,
        ctx: egui::Context,
        bare: String,
        seed: String,
        _dir: Arc<crate::core::tests::TestDir>,
    }

    impl Drop for RealPull {
        fn drop(&mut self) {
            self.app.core.shutdown();
        }
    }

    impl RealPull {
        fn new() -> Self {
            let dir = crate::core::tests::TestDir::new();
            std::fs::create_dir_all(dir.0.join("orbit")).unwrap();
            let at = |name: &str| dir.0.join(name).to_string_lossy().into_owned();
            let (bare, seed, repo) = (at("orbit/web.git"), at("seed"), at("repo"));
            git(&at(""), &["init", "-q", "--bare", "-b", "main", &bare]);
            git(&at(""), &["init", "-q", "-b", "main", &seed]);
            let core = Core::new(crate::store::Store::open(at("data").into()), || {});
            let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
            app.own_choice = Some((Provider::Claude, "claude-sonnet-5-6".into(), String::new()));
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            ctx.all_styles_mut(|s| s.animation_time = 0.0);
            let mut real = Self { app, target: Target { project: String::new(), cwd: repo.clone(), thread: None }, info: pull(), detail: Detail::default(), ctx, bare, seed, _dir: dir.clone() };
            real.write("hello", "main");
            git(&at(""), &["clone", "-q", &real.bare, &repo]);
            git(&real.seed, &["checkout", "-q", "-b", "topic"]);
            real.write("hello from BRANCH", "fix/uploads");
            git(&real.seed, &["checkout", "-q", "main"]);
            real.write("hello from MAIN", "main");
            crate::git::pull_worktree_tests::local_github(&repo, &dir.0);
            let project = core.open_project(&repo);
            (real.app.project, real.target.project) = (Some(project.clone()), project);
            let pr = &mut real.info.pr;
            (pr.url, pr.branch, pr.base) = ("https://github.com/orbit/web/pull/42".into(), "fix/uploads".into(), "main".into());
            pr.head = git(&real.bare, &["rev-parse", "fix/uploads"]);
            (real.info.mine, real.info.standing.can_write) = (true, true);
            real
        }

        fn write(&self, text: &str, to: &str) {
            std::fs::write(std::path::Path::new(&self.seed).join("greeting.txt"), text).unwrap();
            git(&self.seed, &["add", "."]);
            git(&self.seed, &["commit", "-q", "-m", text]);
            git(&self.seed, &["push", "-q", &self.bare, &format!("HEAD:{to}")]);
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            let Self { app, target, info, detail, ctx, .. } = self;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 900.0))), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                detail.head(ui, app, target, &Arc::new(info.clone()), &Session::default());
                app.issues_ui(ui.ctx());
            });
            out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0)) } else { None }).collect()
        }

        fn click(&mut self, word: &str) {
            let words = self.frame(vec![]);
            let pos = words.iter().find(|(text, _)| text == word).unwrap_or_else(|| panic!("no {word} in {words:?}")).1;
            let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for event in [egui::Event::PointerMoved(pos), press(true), press(false)] {
                self.frame(vec![event]);
            }
        }

        fn until(&mut self, what: &str, seconds: u64, done: impl Fn(&Thread) -> bool) -> Thread {
            let deadline = Instant::now() + std::time::Duration::from_secs(seconds);
            loop {
                let first = self.app.core.lock().threads.first().cloned();
                if let Some(t) = first.as_ref().filter(|t| done(t)) {
                    println!("{what}: {:#?}", t.items.iter().map(|i| format!("{:?} {} | {}", i.kind, i.text, i.detail.chars().take(160).collect::<String>())).collect::<Vec<_>>());
                    return t.clone();
                }
                assert!(Instant::now() < deadline, "{what}: {:?}", first.map(|t| (t.status, t.items.into_iter().map(|i| i.text).collect::<Vec<_>>())));
                std::thread::sleep(std::time::Duration::from_millis(50));
                self.frame(vec![]);
            }
        }
    }

    #[test]
    #[ignore]
    fn e2e_claude_resolves_conflicts_from_the_button_with_and_without_a_thread() {
        let mut real = RealPull::new();
        real.info.pr.conflicting = true;
        for (turn, word) in [(1, "MAIN"), (2, "AGAIN")] {
            if turn == 2 {
                real.write("hello from MAIN, AGAIN", "main");
            }
            real.click("Resolve conflicts");
            if let Some(issues) = &mut real.app.issues {
                let from = crate::state::BranchFrom { name: "fix/uploads".into(), pull: Some(42), fork: false, url: real.info.pr.url.clone(), ticket: String::new() };
                issues.answer(&real.ctx, github::Picked { title: "Greet".into(), block: String::new(), from, here: false });
            }
            let t = real.until("resolved", 240, |t| t.turn == turn && t.status == crate::state::Status::Idle);
            assert_eq!((real.app.core.lock().threads.len(), real.app.thread.as_ref()), (1, Some(&t.id)));
            let copy = t.cwd.clone().unwrap();
            let text = std::fs::read_to_string(std::path::Path::new(&copy).join("greeting.txt")).unwrap();
            assert!(text.contains("BRANCH") && text.contains(word) && !text.contains("<<<<"), "{text}");
            assert_eq!(git(&copy, &["status", "--porcelain"]), "");
            git(&copy, &["merge-base", "--is-ancestor", &git(&real.seed, &["rev-parse", "main"]), "HEAD"]);
            assert_eq!(git(&real.bare, &["rev-parse", "fix/uploads"]), real.info.pr.head, "only the person pushes");
        }
    }

    #[test]
    fn a_verdict_never_drops_or_hides_what_was_written() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let pull = Arc::new(pull());
        let target = Target { project: project.clone(), cwd: dir.0.to_string_lossy().into_owned(), thread: None };
        let session = core.pull_session(&project, &pull.pr.url);
        let mut detail = Detail { asking: true, ..Default::default() };
        detail.give_verdict(&mut app, &target, &pull, false);
        assert!(!session.lock().unwrap().posting && !detail.asking, "asking for changes needs words");
        (detail.asking, detail.comment) = (true, "Rename this".into());
        detail.give_verdict(&mut app, &target, &pull, true);
        assert!(!session.lock().unwrap().posting && !detail.asking, "a comment on the other tab is shown before it is sent");
        detail.give_verdict(&mut app, &target, &pull, true);
        let s = session.lock().unwrap();
        let sent = s.acting.clone().or_else(|| s.acted.clone().map(|(act, _)| act));
        assert_eq!(sent, Some(PullEdit::Approve("Rename this".into())));
    }

    #[test]
    fn merge_warning_shows_while_fix_is_preparing_running_or_uncommitted() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let project = core.open_project(dir.0.to_str().unwrap());
        let tid = core.new_thread(&project, Provider::Claude, "default", None);
        let app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());

        let t = core.lock().thread(&tid).unwrap().clone();
        assert_eq!(merge_fix_warning(&app, &t, 42), None);

        core.set_pull_preparing(&tid, true);
        let t = core.lock().thread(&tid).unwrap().clone();
        assert!(merge_fix_warning(&app, &t, 42).is_some_and(|w| w.contains("running")));
        core.set_pull_preparing(&tid, false);

        core.edit(&tid, |t| {
            t.status = Status::Running;
            t.turn = 3;
            t.harness.pull.number = 42;
            t.harness.pull.fixing = Some(crate::state::Fixing { turn: 3, from: None, ..Default::default() });
        });
        let t = core.lock().thread(&tid).unwrap().clone();
        assert!(merge_fix_warning(&app, &t, 42).is_some_and(|w| w.contains("running")));
        assert_eq!(merge_fix_warning(&app, &t, 99), None);

        core.edit(&tid, |t| {
            t.status = Status::Idle;
            t.harness.pull.fixing = Some(crate::state::Fixing { turn: 3, from: Some("abc".into()), ..Default::default() });
        });
        let t = core.lock().thread(&tid).unwrap().clone();
        assert!(merge_fix_warning(&app, &t, 42).is_some_and(|w| w.contains("not committed")));

        core.edit(&tid, |t| (t.harness.pull.fixing, t.harness.pull.made) = (None, Some(Default::default())));
        let t = core.lock().thread(&tid).unwrap().clone();
        assert!(merge_fix_warning(&app, &t, 42).is_some_and(|w| w.contains("not pushed")));
        assert_eq!(merge_fix_warning(&app, &t, 99), None);
    }

    #[test]
    fn merged_files_cache_reuses_entries_until_inputs_change() {
        let answer = Arc::new(Answer {
            action: Action::Review,
            by: Provider::Codex,
            head: "abc".into(),
            cut: false,
            question: String::new(),
            text: String::new(),
            issues: vec![],
            skipped: 0,
            repeat: false,
            fixed: vec![],
        });
        let diff1 = Arc::new((
            vec![FileChange {
                path: "a.rs".into(),
                added: 1,
                removed: 0,
                lines: vec!["@@ -1,0 +1,1 @@".into(), "+one".into()],
                nums: vec![(0, 0), (0, 1)],
                ..Default::default()
            }],
            false,
        ));
        let mut detail = Detail { diff: Some(Ok(diff1)), ..Default::default() };
        let first = detail.cached_merged_files(0, &answer, None);
        let second = detail.cached_merged_files(0, &answer, None);
        assert!(Arc::ptr_eq(&first, &second));

        let diff2 = Arc::new((
            vec![FileChange {
                path: "b.rs".into(),
                added: 1,
                removed: 0,
                lines: vec!["@@ -1,0 +1,1 @@".into(), "+two".into()],
                nums: vec![(0, 0), (0, 1)],
                ..Default::default()
            }],
            false,
        ));
        detail.diff = Some(Ok(diff2));
        let updated = detail.cached_merged_files(0, &answer, None);
        assert_eq!(updated[0].path, "b.rs");
    }
}

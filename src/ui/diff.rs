use super::*;
use crate::git::{Discarded, Move, Target};
use egui::collapsing_header::CollapsingState;
use egui::text::{LayoutJob, TextFormat};
use egui::{Rect, UiBuilder, pos2, vec2};
use std::ops::Range;

const LINE_LIMIT: usize = 600;
const SPLIT_MIN: f32 = 560.0;
pub(super) const SPLIT_EXPANDS_BELOW: f32 = 700.0;
const COLLAPSE: Duration = Duration::from_millis(260);

/// A review comment on one diff line; `line` is the new-side number, or the old-side one when `new_side` is false.
#[derive(Clone)]
pub(super) struct DiffNote {
    pub(super) path: String,
    pub(super) line: usize,
    new_side: bool,
    pub(super) text: String,
    pub(super) note: String,
    /// The reviewer and its card, for a comment an agent left.
    pub(super) by: Option<(Provider, String)>,
}

impl DiffNote {
    pub(super) fn from_review(f: crate::core::Finding, by: Provider, card: &str) -> Self {
        DiffNote { path: f.path, line: f.line, new_side: f.new_side, text: f.text, note: f.note, by: Some((by, card.to_string())) }
    }

    /// Where the comments a person dropped wait for the panel to tell the reviewer's card.
    pub(super) fn dropped(store: egui::Id) -> egui::Id {
        store.with("dropped")
    }

    pub(super) fn still_in<'a>(&self, files: impl IntoIterator<Item = &'a FileChange>) -> bool {
        files.into_iter().filter(|f| f.path == self.path).any(|f| {
            f.lines.iter().zip(&f.nums).any(|(l, &(old, new))| {
                self.line == if self.new_side { new } else { old } && l.get(1..).is_some_and(|t| t.trim() == self.text)
            })
        })
    }
}

#[derive(Clone, Default)]
pub(super) struct DiffDraft {
    path: String,
    staged: bool,
    idx: usize,
    note: String,
    fresh: bool,
}

#[derive(Clone, PartialEq)]
pub(super) struct Request {
    pub(super) action: Move,
    pub(super) target: Target,
    pub(super) thread: Option<String>,
    pub(super) owner: egui::Id,
}

impl Request {
    fn what(&self) -> String {
        let name = self.target.path.rsplit('/').next().unwrap_or(&self.target.path);
        if self.target.hunk.is_some() { format!("hunk in {name}") } else { name.to_string() }
    }
}

#[derive(Clone)]
pub(super) struct Undo {
    pub(super) request: Request,
    discarded: Discarded,
    tree: Option<(String, String)>,
}

#[derive(Clone)]
pub(super) enum Work {
    Review(Request),
    Undo(Undo),
}

type Outcome = Result<(Option<Discarded>, Option<(String, String)>), String>;

#[derive(Default)]
pub(super) struct Review {
    job: Option<(Work, Job<Outcome>)>,
    pub(super) confirm: Option<Request>,
    pub(super) error: Option<(egui::Id, String)>,
    pub(super) outdated: bool,
}

impl Review {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn leaving(&self, path: &str, staged: bool, hunk: &[u8]) -> bool {
        matches!(&self.job, Some((Work::Review(r), _))
            if r.action == Move::Discard && r.target.path == path && r.target.staged == staged && r.target.hunk.as_deref() == Some(hunk))
    }
}

pub(super) enum Ask {
    Run(Move, Option<Vec<u8>>),
    Confirm(Option<Vec<u8>>),
    Cancel,
}

pub(super) struct Hunks<'a> {
    pub(super) staged: bool,
    pub(super) split: bool,
    pub(super) ready: bool,
    pub(super) review: &'a Review,
    pub(super) asked: Option<Ask>,
    pub(super) hot: &'a mut HashMap<&'static str, egui::Rect>,
}

impl Hunks<'_> {
    fn confirming(&self, path: &str, hunk: Option<&[u8]>) -> bool {
        self.review.confirm.as_ref().is_some_and(|r| {
            r.target.path == path && r.target.staged == self.staged && r.target.hunk.as_deref() == hunk
        })
    }

    fn mark(&mut self, name: &'static str, response: &egui::Response) {
        self.hot.entry(name).or_insert(response.rect);
    }
}

impl App {
    pub(super) fn start_review(&mut self, ctx: &egui::Context, work: Work) -> bool {
        if self.review.job.is_some() || self.git_job.is_some() {
            return false;
        }
        let (core, run) = (self.core.clone(), work.clone());
        let collapse = ctx.global_style().animation_time > 0.0;
        let job = spawn_job(ctx, move || {
            let started = Instant::now();
            let request = match &run {
                Work::Review(r) => r,
                Work::Undo(u) => &u.request,
            };
            let thread = request.thread.as_deref();
            let path = &request.target.path;
            let result = match &run {
                Work::Review(r) => {
                    let as_left = thread
                        .filter(|_| r.action == Move::Discard)
                        .and_then(|id| Some((id, unchanged_since_turn(&core, id, &r.target)?)));
                    crate::git::review(&r.target, r.action).map(|discarded| {
                        let tree = as_left.zip(discarded.as_ref()).and_then(|((id, after), discarded)| {
                            let tree = crate::git::tree_without(&r.target.root, &after, path, discarded).ok()?;
                            move_tree(&core, id, path, &after, &tree);
                            Some((after, tree))
                        });
                        (discarded, tree)
                    })
                }
                Work::Undo(u) => crate::git::undo_discard(&u.request.target.root, path, &u.discarded).map(|()| {
                    if let Some((id, (before, after))) = thread.zip(u.tree.as_ref()) {
                        move_tree(&core, id, path, after, before);
                    }
                    (None, None)
                }),
            };
            if result.is_ok() && collapse && matches!(&run, Work::Review(r) if r.action == Move::Discard) {
                std::thread::sleep(COLLAPSE.saturating_sub(started.elapsed()));
            }
            result
        });
        self.review.job = Some((work, job));
        self.review.confirm = None;
        self.review.error = None;
        self.git_note = None;
        self.changes_at = None;
        true
    }

    pub(super) fn finish_review(&mut self) {
        let Some(result) = self.review.job.as_ref().and_then(|(_, slot)| slot.lock().unwrap_or_else(|e| e.into_inner()).take()) else { return };
        let Some((work, _)) = self.review.job.take() else { return };
        self.changes_at = None;
        self.review.outdated = true;
        match (work, result) {
            (Work::Review(request), Ok((discarded, tree))) => {
                if let Some(discarded) = discarded {
                    let text = format!("Discarded {}", request.what());
                    self.toast_with_action(text, "Undo", toast::ToastAction::UndoDiscard(Box::new(Undo { request, discarded, tree })));
                } else {
                    let done = if request.action == Move::Stage { "Staged" } else { "Unstaged" };
                    self.toast_as(toast::Tone::Good, format!("{done} {}", request.what()));
                }
            }
            (Work::Undo(undo), Ok(_)) => self.toast_as(toast::Tone::Good, format!("Restored {}", undo.request.what())),
            (Work::Review(request), Err(e)) => {
                let verb = match request.action {
                    Move::Stage => "stage",
                    Move::Unstage => "unstage",
                    Move::Discard => "discard",
                };
                self.review.error = Some((request.owner, format!("Could not {verb} {}. {e}", request.what())));
            }
            (Work::Undo(undo), Err(e)) => {
                self.toast_as(toast::Tone::Bad, format!("Could not undo — {}", undo.request.what()));
                self.review.error = Some((undo.request.owner, e));
            }
        }
    }
}

fn unchanged_since_turn(core: &Core, thread: &str, target: &Target) -> Option<String> {
    core.ensure_loaded(thread);
    let after = core.lock().thread(thread)?.change_trees.get(&target.path)?.1.clone();
    crate::git::reviewed_tree(&target.root, &after, &target.path).is_ok_and(|tree| tree == after).then_some(after)
}

fn move_tree(core: &Core, thread: &str, path: &str, from: &str, to: &str) {
    core.ensure_loaded(thread);
    core.edit(thread, |t| {
        if let Some(trees) = t.change_trees.get_mut(path).filter(|trees| trees.1 == from) {
            trees.1 = to.to_owned();
        }
    });
}

fn changed(old: &str, new: &str) -> Option<(Range<usize>, Range<usize>)> {
    let prefix: usize = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let suffix: usize = old[prefix..].chars().rev().zip(new[prefix..].chars().rev()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let shared = !old[..prefix].trim().is_empty() || !old[old.len() - suffix..].trim().is_empty();
    (shared && old != new).then_some((prefix..old.len() - suffix, prefix..new.len() - suffix))
}

fn pairs(lines: &[String], range: Range<usize>) -> Vec<(Option<usize>, Option<usize>)> {
    let mut out = Vec::new();
    let mut i = range.start;
    let run = |mut i: usize, sign: char| {
        while i < range.end && lines[i].starts_with(sign) {
            i += 1;
        }
        i
    };
    while i < range.end {
        let middle = run(i, '-');
        let end = run(middle, '+');
        if end == i {
            out.push((Some(i), Some(i)));
            i += 1;
            continue;
        }
        for k in 0..(middle - i).max(end - middle) {
            out.push(((i + k < middle).then_some(i + k), (middle + k < end).then_some(middle + k)));
        }
        i = end;
    }
    out
}

fn highlights(lines: &[String], pairs: &[(Option<usize>, Option<usize>)]) -> HashMap<usize, Range<usize>> {
    let mut out = HashMap::new();
    for &(old, new) in pairs {
        let (Some(old), Some(new)) = (old, new) else { continue };
        if old == new {
            continue;
        }
        if let Some((a, b)) = changed(lines[old].get(1..).unwrap_or(""), lines[new].get(1..).unwrap_or("")) {
            out.insert(old, a);
            out.insert(new, b);
        }
    }
    out
}

fn code(line: &str, color: Color32, mark: Option<Range<usize>>) -> LayoutJob {
    let format = TextFormat::simple(mono(12.0), color);
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let Some(mark) = mark.filter(|m| !m.is_empty() && line.get(m.clone()).is_some()) else {
        job.append(line, 0.0, format);
        return job;
    };
    let tint = if color == p().text { p().text.gamma_multiply(0.16) } else { p().wash };
    job.append(&line[..mark.start], 0.0, format.clone());
    job.append(&line[mark.clone()], 0.0, TextFormat { background: tint, ..format.clone() });
    job.append(&line[mark.end..], 0.0, format);
    job
}

fn chunks(lines: &[String]) -> Vec<Range<usize>> {
    let mut starts: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].starts_with("@@")).collect();
    if starts.first() != Some(&0) && !lines.is_empty() {
        starts.insert(0, 0);
    }
    let ends = starts.iter().skip(1).copied().chain([lines.len()]);
    starts.iter().copied().zip(ends).map(|(a, b)| a..b).collect()
}

struct Notes {
    store: egui::Id,
    notes: Vec<DiffNote>,
    draft: Option<DiffDraft>,
    staged: bool,
    commentable: bool,
    width: f32,
}

impl Notes {
    fn load(ui: &Ui, store: egui::Id, staged: bool, commentable: bool) -> Self {
        let notes = ui.data(|d| d.get_temp::<Vec<DiffNote>>(store)).unwrap_or_default();
        let draft = ui.data(|d| d.get_temp::<DiffDraft>(store.with("draft")));
        Notes { store, notes, draft, staged, commentable, width: ui.available_width() }
    }

    fn save(self, ui: &Ui) {
        ui.data_mut(|d| {
            d.insert_temp(self.store, self.notes);
            match self.draft {
                Some(draft) => {
                    d.insert_temp(self.store.with("draft"), draft);
                }
                None => {
                    d.remove::<DiffDraft>(self.store.with("draft"));
                }
            }
        });
    }

    fn line(file: &FileChange, idx: usize) -> (usize, bool) {
        let (old, new) = file.nums.get(idx).copied().unwrap_or((0, 0));
        if new > 0 { (new, true) } else { (old, false) }
    }

    fn add(&mut self, ui: &mut Ui, file: &FileChange, idx: usize, row: Rect, plus: Rect, cover: Color32) {
        let (number, _) = Self::line(file, idx);
        if !self.commentable || number == 0 || !ui.is_rect_visible(row) {
            return;
        }
        let hit = ui.interact(plus, ui.id().with(("add-note", idx)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if hit.hovered() || hit.has_focus() || ui.rect_contains_pointer(row) {
            let color = if hit.hovered() || hit.has_focus() { p().text } else { p().muted };
            ui.painter().rect_filled(plus, 4, cover);
            ui.painter().text(plus.center(), egui::Align2::CENTER_CENTER, icon::PLUS, icon_font(12.0), color);
        }
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Add comment on line {number}")));
        if hit.on_hover_text("Add comment").clicked() {
            self.draft = Some(DiffDraft { path: file.path.clone(), staged: self.staged, idx, note: String::new(), fresh: true });
        }
    }

    fn show(&mut self, ui: &mut Ui, file: &FileChange, idx: usize) {
        let (number, new_side) = Self::line(file, idx);
        let text = file.lines[idx].get(1..).unwrap_or("").trim().to_owned();
        let width = self.width;
        let mut remove = None;
        for (i, c) in self.notes.iter().enumerate() {
            if c.path != file.path || c.line != number || c.new_side != new_side || c.text != text {
                continue;
            }
            Frame::new().fill(p().raised).corner_radius(8).outer_margin(Margin::symmetric(8, 2)).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                ui.set_width(width - 40.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let delete = ui.add(egui::Button::new(ico(icon::X).color(p().muted)).frame(false).min_size(vec2(24.0, 24.0)));
                        let remove_label = if c.by.is_some() { "Drop this comment" } else { "Remove comment" };
                        delete.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, remove_label));
                        if delete.on_hover_text(remove_label).clicked() {
                            remove = Some(i);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            if let Some((by, _)) = &c.by {
                                ui.add(provider_logo(*by, 13.0));
                            }
                            ui.add(egui::Label::new(RichText::new(&c.note).size(12.0).color(p().text)).wrap());
                        });
                    });
                });
            });
        }
        if let Some(i) = remove {
            let note = self.notes.remove(i);
            if note.by.is_some() {
                let store = DiffNote::dropped(self.store);
                ui.data_mut(|d| d.get_temp_mut_or_default::<Vec<DiffNote>>(store).push(note));
            }
        }
        let staged = self.staged;
        let Some(d) = self.draft.as_mut().filter(|d| d.idx == idx && d.staged == staged && d.path == file.path) else { return };
        let mut done = None;
        Frame::new().fill(p().raised).corner_radius(8).outer_margin(Margin::symmetric(8, 2)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.set_width(width - 40.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut d.note)
                    .hint_text(RichText::new("Comment · Enter adds, Esc cancels").color(p().muted))
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(12, 8)),
            );
            if std::mem::take(&mut d.fresh) {
                edit.request_focus();
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                done = Some(true);
            }
        });
        if done.is_some() {
            let note = d.note.trim().to_string();
            if !note.is_empty() {
                self.notes.push(DiffNote { path: file.path.clone(), line: number, new_side, text, note, by: None });
            }
            self.draft = None;
        }
    }
}

fn number(ui: &Ui, right: f32, y: f32, value: usize) {
    if value > 0 {
        ui.painter().text(pos2(right, y), egui::Align2::RIGHT_CENTER, value.to_string(), mono(11.0), p().faint);
    }
}

fn gutter(file: &FileChange) -> f32 {
    let largest = file.nums.iter().map(|&(old, new)| old.max(new)).max().unwrap_or(0);
    largest.max(1).to_string().len() as f32 * 7.0 + 10.0
}

fn unified(ui: &mut Ui, file: &FileChange, range: Range<usize>, gutter: f32, notes: &mut Notes) {
    let marks = highlights(&file.lines, &pairs(&file.lines, range.clone()));
    for idx in range {
        let line = &file.lines[idx];
        let (fg, bg) = changes::diff_colors(line);
        let mark = marks.get(&idx).map(|m| m.start + 1..m.end + 1);
        let rect = Frame::new()
            .fill(bg)
            .inner_margin(Margin { left: (gutter * 2.0 + 12.0) as i8, right: 16, top: 2, bottom: 2 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(code(line, fg, mark)).extend());
            })
            .response
            .rect;
        let (old, new) = file.nums.get(idx).copied().unwrap_or((0, 0));
        number(ui, rect.left() + 4.0 + gutter, rect.center().y, old);
        number(ui, rect.left() + 4.0 + gutter * 2.0, rect.center().y, new);
        let plus = Rect::from_min_size(rect.left_top() + vec2(2.0, 0.0), vec2(20.0, rect.height()));
        notes.add(ui, file, idx, rect, plus, p().tint);
        notes.show(ui, file, idx);
    }
}

fn hatch(ui: &Ui, rect: Rect) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let mut x = rect.left() - rect.height();
    while x < rect.right() {
        painter.line_segment([pos2(x, rect.bottom()), pos2(x + rect.height(), rect.top())], Stroke::new(1.0, p().line));
        x += 7.0;
    }
}

fn split(ui: &mut Ui, file: &FileChange, range: Range<usize>, gutter: f32, notes: &mut Notes, view: Rect) {
    let pairs = pairs(&file.lines, range.clone());
    let marks = highlights(&file.lines, &pairs);
    let advance = ui.fonts_mut(|f| f.glyph_width(&mono(12.0), 'm'));
    let longest = file.lines[range]
        .iter()
        .map(|l| l.chars().skip(1).map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>())
        .max()
        .unwrap_or(0);
    let half = (view.width() / 2.0).floor();
    let text_width = half - gutter - 14.0;
    let overflow = (longest as f32 * advance + 8.0 - text_width).max(0.0);
    let offset = (view.left() - ui.cursor().left()).max(0.0);
    for (old, new) in pairs {
        let height = ui.fonts_mut(|f| f.row_height(&mono(12.0))) + 4.0;
        let (slot, _) = ui.allocate_exact_size(vec2(view.width() + overflow, height), Sense::hover());
        let row = Rect::from_min_size(pos2(view.left(), slot.top()), vec2(view.width(), height));
        for (side, idx) in [old, new].into_iter().enumerate() {
            let column = Rect::from_min_size(row.left_top() + vec2(half * side as f32, 0.0), vec2(half, height));
            let Some(idx) = idx else {
                hatch(ui, column);
                continue;
            };
            let line = &file.lines[idx];
            let (fg, bg) = changes::diff_colors(line);
            ui.painter().rect_filled(column, 0, bg);
            let numbers = file.nums.get(idx).copied().unwrap_or((0, 0));
            number(ui, column.left() + gutter, column.center().y, if side == 0 { numbers.0 } else { numbers.1 });
            if !ui.is_rect_visible(column) {
                continue;
            }
            let text = Rect::from_min_max(pos2(column.left() + gutter + 8.0, column.top()), pos2(column.right() - 6.0, column.bottom()));
            let galley = ui.fonts_mut(|f| f.layout_job(code(line.get(1..).unwrap_or(""), fg, marks.get(&idx).cloned())));
            ui.painter().with_clip_rect(text.intersect(ui.clip_rect())).galley(pos2(text.left() - offset, column.top() + 2.0), galley, fg);
            if side == 1 || line.starts_with('-') {
                let plus = Rect::from_min_size(column.left_top() + vec2(2.0, 0.0), vec2(20.0, height));
                notes.add(ui, file, idx, column, plus, p().tint);
            }
        }
        ui.painter().vline(row.left() + half, row.y_range(), Stroke::new(1.0, p().line));
        if let Some(idx) = old.filter(|&i| Some(i) != new) {
            notes.show(ui, file, idx);
        }
        if let Some(idx) = new {
            notes.show(ui, file, idx);
        }
    }
}

fn small_button(text: &str, color: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_owned()).size(12.0).color(color))
        .fill(p().raised)
        .stroke(Stroke::new(1.0, p().line))
        .corner_radius(8)
        .min_size(vec2(0.0, 24.0))
}

fn hunk_header(ui: &mut Ui, text: &str, file: &FileChange, hunk: &[u8], hunks: &mut Option<&mut Hunks>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, p().tint);
    let mut bar = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 4.0))).layout(Layout::right_to_left(Align::Center)));
    bar.spacing_mut().item_spacing.x = 6.0;
    bar.spacing_mut().button_padding = vec2(9.0, 2.0);
    if let Some(hunks) = hunks.as_deref_mut().filter(|_| file.live && !hunk.is_empty()) {
        let motion = if bar.style().animation_time == 0.0 { 0.0 } else { 0.14 };
        let hover = bar.rect_contains_pointer(rect);
        let lift = bar.ctx().animate_bool_with_time(bar.id().with(("hunk-hover", hunk)), hover, motion);
        bar.set_opacity(0.72 + 0.28 * lift);
        let discard = bar.add_enabled(hunks.ready, small_button("Discard", p().bad));
        hunks.mark("discard-hunk", &discard);
        if discard.clicked() {
            hunks.asked = Some(Ask::Confirm(Some(hunk.to_vec())));
        }
        let (label, action, name) = if hunks.staged {
            ("Unstage hunk", Move::Unstage, "unstage-hunk")
        } else {
            ("Stage hunk", Move::Stage, "stage-hunk")
        };
        let stage = bar.add_enabled(hunks.ready, small_button(label, p().good));
        hunks.mark(name, &stage);
        if stage.clicked() {
            hunks.asked = Some(Ask::Run(action, Some(hunk.to_vec())));
        }
    }
    bar.with_layout(Layout::left_to_right(Align::Center), |ui| {
        ui.add(egui::Label::new(RichText::new(text).font(mono(11.5)).color(p().faint)).truncate().show_tooltip_when_elided(false))
            .on_hover_text(text);
    });
}

fn confirm_strip(ui: &mut Ui, id: egui::Id, open: bool, question: &str, action: &str, hunk: Option<&[u8]>, hunks: &mut Hunks) {
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, false);
    state.set_open(open);
    let openness = state.openness(ui.ctx());
    state.show_body_unindented(ui, |ui| {
        ui.set_opacity(openness);
        Frame::new()
            .fill(p().bad.gamma_multiply(0.12))
            .corner_radius(10)
            .outer_margin(Margin::symmetric(8, 6))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.add(egui::Label::new(RichText::new(question).size(12.5).color(p().text)).wrap());
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = vec2(12.0, 4.0);
                    let cancel = ui.add(small_button("Cancel", p().text));
                    if cancel.clicked() {
                        hunks.asked = Some(Ask::Cancel);
                    }
                    let go = ui.add_enabled(hunks.ready, small_button(action, p().page).fill(p().danger).stroke(Stroke::NONE));
                    if open {
                        hunks.mark("confirm-discard", &go);
                    }
                    if go.clicked() {
                        hunks.asked = Some(Ask::Run(Move::Discard, hunk.map(<[u8]>::to_vec)));
                    }
                });
            });
    });
}

fn question(lines: &[String]) -> String {
    let count = |sign| lines.iter().filter(|l| l.starts_with(sign)).count();
    let parts: Vec<_> = [(count('+'), "added"), (count('-'), "removed")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
    let lines = if parts.last().is_some_and(|part| part.starts_with("1 ")) { "line" } else { "lines" };
    format!("Discard {} {lines}? You can undo this for 10 seconds.", parts.join(" and "))
}

fn file_actions(ui: &mut Ui, file: &FileChange, hunks: &mut Hunks) {
    let untracked = !hunks.staged && file.untracked;
    Frame::new().inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = vec2(10.0, 3.0);
            let (label, action, name) = if hunks.staged {
                ("Unstage file", Move::Unstage, "unstage-file")
            } else {
                ("Stage file", Move::Stage, "stage-file")
            };
            let stage = ui.add_enabled(hunks.ready, small_button(label, p().good));
            hunks.mark(name, &stage);
            if stage.clicked() {
                hunks.asked = Some(Ask::Run(action, None));
            }
            if untracked {
                let discard = ui.add_enabled(hunks.ready, small_button("Discard file", p().bad));
                hunks.mark("discard-file", &discard);
                if discard.clicked() {
                    hunks.asked = Some(Ask::Confirm(None));
                }
            }
        });
    });
    if untracked {
        let id = ui.id().with(("confirm-file", &file.path));
        let open = hunks.confirming(&file.path, None);
        confirm_strip(ui, id, open, "Delete this new file? You can undo this for 10 seconds.", "Delete file", None, hunks);
    }
}

pub(super) fn file_diff(ui: &mut Ui, file: &FileChange, store: egui::Id, commentable: bool) {
    diff_body(ui, file, store, commentable, None);
}

pub(super) fn diff_body(ui: &mut Ui, file: &FileChange, store: egui::Id, commentable: bool, mut hunks: Option<&mut Hunks>) {
    let staged = hunks.as_ref().is_some_and(|h| h.staged);
    let mut notes = Notes::load(ui, store, staged, commentable);
    let all = egui::Id::new(("diff-all", store, &file.path, staged));
    let limit = if ui.data(|d| d.get_temp::<bool>(all)).unwrap_or(false) { usize::MAX } else { LINE_LIMIT };
    let shown = file.lines.len().min(limit);
    let gutter = gutter(file);
    Frame::new().fill(p().page).stroke(Stroke::new(1.0, p().line)).corner_radius(10).inner_margin(Margin::symmetric(1, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        notes.width = width;
        let wants_split = hunks.as_ref().is_some_and(|h| h.split) && file.lines.first().is_some_and(|l| l.starts_with("@@"));
        if wants_split && width < SPLIT_MIN {
            Frame::new().inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
                ui.add(egui::Label::new(tag("Split needs a wider view")).wrap());
            });
        }
        if let Some(note) = file.note {
            Frame::new().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| ui.add(egui::Label::new(tag(note)).wrap()));
        }
        if let Some(hunks) = hunks.as_deref_mut()
            && file.live
            && (file.hunks.is_empty() || file.hunks.iter().any(Vec::is_empty))
        {
            file_actions(ui, file, hunks);
        }
        let mut hunk_index = 0;
        for (at, range) in chunks(&file.lines).into_iter().enumerate() {
            if range.start >= shown {
                break;
            }
            let header = file.lines[range.start].starts_with("@@");
            let complete = range.end <= shown;
            let body = range.start + usize::from(header)..range.end.min(shown);
            let hunk = if header {
                hunk_index += 1;
                file.hunks.get(hunk_index - 1).filter(|_| complete).map_or(&[][..], Vec::as_slice)
            } else {
                &[]
            };
            let id = ui.id().with(("hunk", &file.path, staged, at));
            let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, true);
            state.set_open(!hunks.as_ref().is_some_and(|h| !hunk.is_empty() && h.review.leaving(&file.path, staged, hunk)));
            let openness = state.openness(ui.ctx());
            state.show_body_unindented(ui, |ui| {
                ui.set_opacity(openness);
                ui.spacing_mut().item_spacing.y = 0.0;
                if header {
                    hunk_header(ui, &file.lines[range.start], file, hunk, &mut hunks);
                }
                if let Some(hunks) = hunks.as_deref_mut().filter(|_| !hunk.is_empty()) {
                    let open = hunks.confirming(&file.path, Some(hunk));
                    confirm_strip(ui, id.with("confirm"), open, &question(&file.lines[body.clone()]), "Discard hunk", Some(hunk), hunks);
                }
                let view = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 0.0));
                egui::ScrollArea::horizontal().id_salt(id).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if wants_split && width >= SPLIT_MIN {
                        split(ui, file, body.clone(), gutter, &mut notes, view);
                    } else {
                        unified(ui, file, body.clone(), gutter, &mut notes);
                    }
                });
            });
        }
        let total = if file.status == 'A' { file.lines.len().max(file.added) } else { file.lines.len() };
        if total > shown {
            let more = total - shown;
            let label = format!("{more} more line{}", if more == 1 { "" } else { "s" });
            Frame::new().inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
                if file.lines.len() > shown {
                    if ui.add(small_button(&format!("Show {label}"), p().text)).clicked() {
                        ui.data_mut(|d| d.insert_temp(all, true));
                    }
                } else {
                    ui.label(tag(&label));
                }
            });
        }
    });
    notes.save(ui);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_columns_pair_removed_with_added_and_mark_only_what_differs() {
        let lines: Vec<String> = ["@@ -1,3 +1,4 @@", " same", "-let a = 1;", "+let a = 2;", "+let b = 3;", " end"].map(str::to_owned).into();
        let columns = pairs(&lines, 1..6);
        assert_eq!(columns, [(Some(1), Some(1)), (Some(2), Some(3)), (None, Some(4)), (Some(5), Some(5))]);
        let marks = highlights(&lines, &columns);
        assert_eq!((marks.get(&2), marks.get(&3), marks.len()), (Some(&(8..9)), Some(&(8..9)), 2));
        assert_eq!(changed("é1", "é2"), Some((2..3, 2..3)));
        assert_eq!(changed("    abc", "    xyz"), None);
        assert_eq!(changed("aaa", "aaaa"), Some((3..3, 3..4)));
        assert_eq!(chunks(&lines).as_slice(), std::slice::from_ref(&(0..6)));
        assert_eq!(chunks(&["+new".to_owned()]).as_slice(), std::slice::from_ref(&(0..1)));
    }
}

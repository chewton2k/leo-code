use super::*;
use crate::git::{Discarded, Move, Target};
use egui::collapsing_header::CollapsingState;
use egui::text::{LayoutJob, TextFormat};
use egui::{Rect, pos2, vec2};
use std::ops::Range;

pub(super) const LINE_LIMIT: usize = 600;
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
    pub(super) by: Option<(Provider, String)>,
    seen_in: String,
    opened: bool,
}

impl DiffNote {
    pub(super) fn from_review(f: crate::core::Finding, by: Provider, card: &str) -> Self {
        DiffNote { path: f.path, line: f.line, new_side: f.new_side, text: f.text, note: f.note, by: Some((by, card.to_string())), seen_in: String::new(), opened: false }
    }

    pub(super) fn dropped(store: egui::Id) -> egui::Id {
        store.with("dropped")
    }

    pub(super) fn still_in<'a>(&self, files: impl IntoIterator<Item = &'a FileChange>) -> bool {
        files.into_iter().filter(|f| f.path == self.path).any(|f| {
            self.opened || !self.seen_in.is_empty() && f.viewed == self.seen_in || f.lines.iter().zip(&f.nums).any(|(l, &(old, new))| {
                self.line == if self.new_side { new } else { old } && l.get(1..).is_some_and(|t| t.trim() == self.text)
            })
        })
    }
}

#[derive(Clone, Default)]
pub(super) struct DiffDraft {
    path: String,
    staged: bool,
    at: (usize, bool),
    note: String,
    fresh: bool,
}

#[derive(Clone, PartialEq)]
pub(super) struct Request {
    pub(super) action: Move,
    pub(super) target: Target,
    pub(super) thread: Option<String>,
    pub(super) spacing: usize,
    pub(super) owner: egui::Id,
}

impl Request {
    fn undone(&self) -> String {
        let more = lines::includes(self.spacing);
        let what = if self.target.hunk.is_some() { self.what() } else { format!("changes to {}", self.what()) };
        if more.is_empty() { format!("Discarded {what}") } else { format!("Discarded {what}. {more}") }
    }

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
    pub(super) shipped: bool,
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
    pub(super) wrap: bool,
    pub(super) ready: bool,
    pub(super) navigate: bool,
    pub(super) review: &'a Review,
    pub(super) reader: Option<&'a lines::Reader>,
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
        (self.review.outdated, self.review.shipped) = (true, false);
        match (work, result) {
            (Work::Review(request), Ok((discarded, tree))) => {
                if let Some(discarded) = discarded {
                    let text = request.undone();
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

pub(super) fn pairs(lines: &[String], range: Range<usize>) -> Vec<(Option<usize>, Option<usize>)> {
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

pub(super) fn highlights(lines: &[String], pairs: &[(Option<usize>, Option<usize>)]) -> HashMap<usize, Range<usize>> {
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

pub(super) fn code(line: &str, color: Color32, mark: Option<Range<usize>>) -> LayoutJob {
    let format = TextFormat::simple(code_mono(12.0), color);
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

pub(super) fn chunks(lines: &[String]) -> Vec<Range<usize>> {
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
    opened: bool,
    width: f32,
}

impl Notes {
    fn load(ui: &Ui, store: egui::Id, staged: bool, commentable: bool) -> Self {
        let notes = ui.data(|d| d.get_temp::<Vec<DiffNote>>(store)).unwrap_or_default();
        let draft = ui.data(|d| d.get_temp::<DiffDraft>(store.with("draft")));
        Notes { store, notes, draft, staged, commentable, opened: false, width: ui.available_width() }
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
        let at = Self::line(file, idx);
        let number = at.0;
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
            self.draft = Some(DiffDraft { path: file.path.clone(), staged: self.staged, at, note: String::new(), fresh: true });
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
                        let remove_label = if c.by.is_some() { "Drop this comment" } else { "Remove comment" };
                        if close_button(ui, remove_label, true, 24.0).clicked() {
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
        let Some(d) = self.draft.as_mut().filter(|d| d.at == (number, new_side) && d.staged == staged && d.path == file.path) else { return };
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
                self.notes.push(DiffNote { path: file.path.clone(), line: number, new_side, text, note, by: None, seen_in: file.viewed.clone(), opened: self.opened });
            }
            self.draft = None;
        }
    }
}

pub(super) fn number(ui: &Ui, right: f32, y: f32, value: usize) {
    if value > 0 {
        ui.painter().text(pos2(right, y), egui::Align2::RIGHT_CENTER, value.to_string(), code_mono(11.0), p().faint);
    }
}

pub(super) fn gutter_width(nums: &[(usize, usize)]) -> f32 {
    let largest = nums.iter().map(|&(old, new)| old.max(new)).max().unwrap_or(0);
    largest.max(1).to_string().len() as f32 * (7.0 * code_size(11.0) / 11.0) + 10.0
}

fn gutter(file: &FileChange) -> f32 {
    gutter_width(&file.nums)
}

type Pairs<'a> = (&'a [(Option<usize>, Option<usize>)], &'a HashSet<usize>, &'a HashMap<usize, Range<usize>>);

pub(super) fn as_context(line: &str) -> String {
    format!(" {}", line.get(1..).unwrap_or(""))
}

fn longest(file: &FileChange, pairs: &[(Option<usize>, Option<usize>)]) -> usize {
    pairs
        .iter()
        .flat_map(|&(old, new)| old.into_iter().chain(new))
        .map(|idx| &file.lines[idx])
        .map(|l| l.chars().skip(1).map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>())
        .max()
        .unwrap_or(0)
}

fn unified(ui: &mut Ui, file: &FileChange, (pairs, joined, marks): Pairs<'_>, gutter: f32, wrap: bool, notes: &mut Notes) {
    let (row_height, advance) = ui.fonts_mut(|f| (f.row_height(&code_mono(12.0)), f.glyph_width(&code_mono(12.0), 'm')));
    let first_line = row_height / 2.0 + 2.0;
    let long = !wrap && pairs.len() > LINE_LIMIT;
    let mut height = None;
    if long {
        ui.allocate_space(vec2((longest(file, pairs) + 1) as f32 * advance + gutter * 2.0 + 28.0, 0.0));
    }
    for (idx, hidden) in lines::in_order(pairs, joined) {
        if let Some(height) = height.filter(|_| long)
            && !ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height)))
        {
            ui.allocate_space(vec2(0.0, height));
            ui.skip_ahead_auto_ids(1);
            if let Some(idx) = hidden {
                notes.show(ui, file, idx);
            }
            notes.show(ui, file, idx);
            continue;
        }
        let plain = hidden.map(|_| as_context(&file.lines[idx]));
        let line = plain.as_ref().unwrap_or(&file.lines[idx]);
        let (fg, bg) = changes::diff_colors(line);
        let mark = marks.get(&idx).map(|m| m.start + 1..m.end + 1);
        let rect = Frame::new()
            .fill(bg)
            .inner_margin(Margin { left: (gutter * 2.0 + 12.0) as i8, right: 16, top: 2, bottom: 2 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let label = egui::Label::new(code(line, fg, mark));
                ui.add(if wrap { label.wrap() } else { label.extend() });
            })
            .response
            .rect;
        height = Some(rect.height());
        let (old, new) = file.nums.get(idx).copied().unwrap_or((0, 0));
        let old = hidden.and_then(|idx| file.nums.get(idx)).map_or(old, |nums| nums.0);
        let y = rect.top() + first_line;
        number(ui, rect.left() + 4.0 + gutter, y, old);
        number(ui, rect.left() + 4.0 + gutter * 2.0, y, new);
        let plus = Rect::from_min_size(rect.left_top() + vec2(2.0, 0.0), vec2(20.0, first_line * 2.0));
        notes.add(ui, file, idx, rect, plus, p().tint);
        if let Some(idx) = hidden {
            notes.show(ui, file, idx);
        }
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

fn split(ui: &mut Ui, file: &FileChange, (pairs, joined, marks): Pairs<'_>, gutter: f32, wrap: bool, notes: &mut Notes, view: Rect) {
    let advance = ui.fonts_mut(|f| f.glyph_width(&code_mono(12.0), 'm'));
    let half = (view.width() / 2.0).floor();
    let text_width = half - gutter - 14.0;
    let overflow = if wrap { 0.0 } else { (longest(file, pairs) as f32 * advance + 8.0 - text_width).max(0.0) };
    let offset = (view.left() - ui.cursor().left()).max(0.0);
    let single = ui.fonts_mut(|f| f.row_height(&code_mono(12.0))) + 4.0;
    for &(old, new) in pairs {
        let same = new.is_some_and(|new| joined.contains(&new));
        let colors = |idx: usize| changes::diff_colors(if same { " " } else { &file.lines[idx] });
        let lay = |ui: &Ui, idx: usize| {
            let line = &file.lines[idx];
            let mut job = code(line.get(1..).unwrap_or(""), colors(idx).0, marks.get(&idx).cloned());
            if wrap {
                job.wrap.max_width = text_width;
            }
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let wrapped = [old, new].map(|idx| idx.filter(|_| wrap).map(|idx| lay(ui, idx)));
        let height = wrapped.iter().flatten().map(|g| g.size().y + 4.0).fold(single, f32::max);
        let (slot, _) = ui.allocate_exact_size(vec2(view.width() + overflow, height), Sense::hover());
        let row = Rect::from_min_size(pos2(view.left(), slot.top()), vec2(view.width(), height));
        let near = ui.is_rect_visible(row);
        for (side, idx) in [old, new].into_iter().enumerate().filter(|_| near) {
            let column = Rect::from_min_size(row.left_top() + vec2(half * side as f32, 0.0), vec2(half, height));
            let Some(idx) = idx else {
                hatch(ui, column);
                continue;
            };
            let line = &file.lines[idx];
            let (fg, bg) = colors(idx);
            ui.painter().rect_filled(column, 0, bg);
            let numbers = file.nums.get(idx).copied().unwrap_or((0, 0));
            number(ui, column.left() + gutter, column.top() + single / 2.0, if side == 0 { numbers.0 } else { numbers.1 });
            if !ui.is_rect_visible(column) {
                continue;
            }
            let text = Rect::from_min_max(pos2(column.left() + gutter + 8.0, column.top()), pos2(column.right() - 6.0, column.bottom()));
            let galley = wrapped[side].clone().unwrap_or_else(|| lay(ui, idx));
            ui.painter().with_clip_rect(text.intersect(ui.clip_rect())).galley(pos2(text.left() - offset, column.top() + 2.0), galley, fg);
            if side == 1 || line.starts_with('-') && !same {
                let plus = Rect::from_min_size(column.left_top() + vec2(2.0, 0.0), vec2(20.0, single));
                notes.add(ui, file, idx, column, plus, p().tint);
            }
        }
        if near {
            ui.painter().vline(row.left() + half, row.y_range(), Stroke::new(1.0, p().line));
        }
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

fn hunk_actions(ui: &mut Ui, file: &FileChange, hunk: &[u8], index: usize, count: usize, hidden: usize, hunks: &mut Hunks) {
    let more = lines::includes(hidden);
    let tip = |text: String| if more.is_empty() { text } else { format!("{text}. {more}") };
    Frame::new().inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (label, action, name) = if hunks.staged {
                ("Unstage", Move::Unstage, "unstage-hunk")
            } else {
                ("Stage", Move::Stage, "stage-hunk")
            };
            let stage = ui.add_enabled(hunks.ready, small_button(label, p().good)).on_hover_text(tip(format!("{label} hunk")));
            hunks.mark(name, &stage);
            if stage.clicked() {
                hunks.asked = Some(Ask::Run(action, Some(hunk.to_vec())));
            }
            let discard = ui.add_enabled(hunks.ready, small_button("Discard", p().bad)).on_hover_text(tip("Discard hunk".into()));
            hunks.mark("discard-hunk", &discard);
            if discard.clicked() {
                hunks.asked = Some(Ask::Confirm(Some(hunk.to_vec())));
            }
            let hint = format!("Hunk {index} of {count} · J K");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::Label::new(tag(&hint)).truncate()).on_hover_text("J: next hunk · K: previous hunk");
            });
        });
    });
    let id = ui.id().with(("confirm-hunk", index));
    let open = hunks.confirming(&file.path, Some(hunk));
    if open || CollapsingState::load(ui.ctx(), id).is_some() {
        let more = if more.is_empty() { more } else { format!("{more}. ") };
        let question = format!("Discard hunk {index}? {more}You can undo this for 10 seconds.");
        confirm_strip(ui, id, open, &question, "Discard hunk", Some(hunk), hunks);
    }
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

pub(super) fn reading_key(ui: &Ui, key: Key) -> bool {
    !ui.ctx().text_edit_focused() && !ui.ctx().any_popup_open() && ui.input(|i| i.modifiers.is_none())
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key))
}

pub(super) fn file_actions(ui: &mut Ui, file: &FileChange, hunks: &mut Hunks) -> bool {
    let mut focused = false;
    let (glyph, label, action, name) = if hunks.staged {
        (icon::MINUS, "Leave out of the commit", Move::Unstage, "unstage-file")
    } else {
        (icon::PLUS, "Include in the commit", Move::Stage, "stage-file")
    };
    if !hunks.staged {
        let can_discard = file.renamed_from.is_none();
        let discard = ui.add_enabled_ui(hunks.ready && can_discard, |ui| toggle_button(ui, icon::ARROW_COUNTER_CLOCKWISE, "Undo changes to this file", "", false)).inner
            .on_disabled_hover_text(if can_discard { "Waiting for Git" } else { "Whole-file discard is unavailable for renames" });
        hunks.mark("discard-file", &discard);
        if discard.clicked() {
            hunks.asked = Some(if file.untracked { Ask::Confirm(None) } else { Ask::Run(Move::Discard, None) });
        }
        focused |= discard.has_focus();
    }
    let stage = ui.add_enabled_ui(hunks.ready, |ui| toggle_button(ui, glyph, label, "", false)).inner;
    hunks.mark(name, &stage);
    if stage.clicked() {
        hunks.asked = Some(Ask::Run(action, None));
    }
    focused | stage.has_focus()
}

pub(super) fn file_confirmation(ui: &mut Ui, file: &FileChange, hunks: &mut Hunks) {
    let id = ui.id().with(("confirm-file", &file.path));
    let open = hunks.confirming(&file.path, None);
    if open || CollapsingState::load(ui.ctx(), id).is_some() {
        let (verb, action) = if file.untracked { ("Delete new file", "Delete file") } else { ("Discard changes to", "Discard file") };
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        confirm_strip(ui, id, open, &format!("{verb} {name}? You can undo this for 10 seconds."), action, None, hunks);
    }
}

fn diff_frame() -> Frame {
    Frame::new().fill(p().page).stroke(Stroke::new(1.0, p().line)).corner_radius(10).inner_margin(Margin::symmetric(1, 6))
}

const HUNK_MARGIN: Margin = Margin::symmetric(10, 4);

pub(super) fn diff_loading(ui: &mut Ui, skeleton: Skeleton) {
    diff_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        Frame::new().inner_margin(HUNK_MARGIN).show(ui, |ui| skeleton.label(ui, 104.0, code_mono(11.5)));
        let gutter = gutter_width(&[(10, 10)]);
        let left = gutter * 2.0 + 12.0;
        let height = ui.fonts_mut(|f| f.row_height(&code_mono(12.0))) + 4.0;
        for fraction in [0.62, 0.44, 0.78, 0.36, 0.53] {
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            let y = line.center().y;
            for n in [1.0, 2.0] {
                skeleton.paint(ui, Rect::from_center_size(pos2(line.left() + n * gutter, y), vec2(8.0, 6.0)), 3.0);
            }
            let content = line.with_min_x(line.left() + left).with_max_x(line.right() - 16.0);
            skeleton.paint(ui, Rect::from_min_size(pos2(content.left(), y - 4.0), vec2(content.width() * fraction, 8.0)), 4.0);
        }
    });
}

pub(super) fn file_diff(ui: &mut Ui, file: &FileChange, store: egui::Id, commentable: bool) {
    diff_body(ui, file, store, commentable, None);
}

fn plain_blocks(text: &[String]) -> Vec<lines::Block> {
    let hunk = |(at, range)| lines::Block::Hunk(lines::Hunk { at, range, pairs: vec![], joined: HashSet::new() });
    chunks(text).into_iter().enumerate().map(hunk).collect()
}

fn draw_lines(ui: &mut Ui, file: &FileChange, pairs: Pairs<'_>, gutter: f32, (side_by_side, wrap): (bool, bool), notes: &mut Notes, salt: egui::Id) {
    let view = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 0.0));
    egui::ScrollArea::horizontal().id_salt(salt).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if side_by_side {
            split(ui, file, pairs, gutter, wrap, notes, view);
        } else {
            unified(ui, file, pairs, gutter, wrap, notes);
        }
    });
}

fn fold_row(ui: &mut Ui) -> egui::Response {
    Frame::new().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let show = ui.add(small_button("Show", p().text));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(tag("Only spacing changed")).truncate());
                });
                show
            }).inner
        }).inner
    }).inner
}

pub(super) fn diff_body(ui: &mut Ui, file: &FileChange, store: egui::Id, commentable: bool, mut hunks: Option<&mut Hunks>) {
    let staged = hunks.as_ref().is_some_and(|h| h.staged);
    let mut notes = Notes::load(ui, store, staged, commentable);
    let all = egui::Id::new(("diff-all", store, &file.path, staged));
    let drawn = hunks.as_ref().and_then(|h| h.reader?.drawn.clone());
    let view = drawn.as_ref().map_or(file, |drawn| &drawn.file);
    let limit = if ui.data(|d| d.get_temp::<bool>(all)).unwrap_or(false) { usize::MAX } else { LINE_LIMIT };
    let shown = view.lines.len().min(limit);
    let gutter = gutter(view);
    diff_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        notes.width = width;
        let wrap = hunks.as_ref().is_some_and(|h| h.wrap);
        let wants_split = hunks.as_ref().is_some_and(|h| h.split) && file.lines.first().is_some_and(|l| l.starts_with("@@"));
        if wants_split && width < SPLIT_MIN {
            Frame::new().inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
                ui.add(egui::Label::new(tag("Split needs a wider view")).wrap());
            });
        }
        if let Some(note) = file.note {
            Frame::new().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| ui.add(egui::Label::new(tag(note)).wrap()));
        }
        let plain;
        let blocks = match &drawn {
            Some(drawn) => &drawn.blocks,
            None => {
                plain = plain_blocks(&file.lines);
                &plain
            }
        };
        let starts = |block: &lines::Block| match block {
            lines::Block::Hunk(hunk) => hunk.range.start,
            lines::Block::Around(range) => range.start,
            lines::Block::Fold { start, .. } => *start,
            lines::Block::Gap { .. } => 0,
        };
        let headed = |block: &&lines::Block| match block {
            lines::Block::Hunk(hunk) => view.lines[hunk.range.start].starts_with("@@"),
            lines::Block::Fold { at, .. } => at.is_some(),
            _ => false,
        };
        let count = blocks.iter().filter(|&block| starts(block) < shown).filter(headed).count();
        let active = all.with("active-hunk");
        let selected = ui.data(|d| d.get_temp::<usize>(active)).unwrap_or(1).clamp(1, count.max(1));
        let jump = if count > 1 && hunks.as_ref().is_some_and(|h| h.navigate)
            && !ui.ctx().text_edit_focused() && !ui.ctx().any_popup_open()
            && ui.input(|i| i.modifiers.is_none())
        {
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, Key::J) {
                    Some((selected + 1).min(count))
                } else if i.consume_key(egui::Modifiers::NONE, Key::K) {
                    Some(selected.saturating_sub(1).max(1))
                } else {
                    None
                }
            })
        } else {
            None
        };
        if let Some(jump) = jump {
            ui.data_mut(|d| d.insert_temp(active, jump));
        }
        let none = HashSet::new();
        for block in blocks.iter().filter(|&block| starts(block) < shown) {
            let (at, range) = match block {
                lines::Block::Hunk(hunk) => (hunk.at, hunk.range.clone()),
                lines::Block::Around(range) => {
                    let pairs: Vec<_> = (range.start..range.end.min(shown)).map(|idx| (Some(idx), Some(idx))).collect();
                    notes.opened = true;
                    draw_lines(ui, view, (&pairs, &none, &HashMap::new()), gutter, (wants_split && width >= SPLIT_MIN, wrap), &mut notes, all.with(("around", range.start)));
                    notes.opened = false;
                    continue;
                }
                &lines::Block::Gap { gap, left } => {
                    if view.lines.len() <= shown && ui.push_id(("gap", gap), |ui| lines::gap_row(ui, left)).inner
                        && let Some(reader) = hunks.as_ref().and_then(|h| h.reader)
                    {
                        reader.more(gap);
                        ui.ctx().request_repaint();
                    }
                    continue;
                }
                &lines::Block::Fold { at, .. } => {
                    let row = fold_row(ui);
                    if at.is_some_and(|at| jump == Some(at + 1)) {
                        row.scroll_to_me(Some(Align::TOP));
                    }
                    if row.clicked()
                        && let Some(reader) = hunks.as_ref().and_then(|h| h.reader)
                    {
                        reader.show(at);
                        ui.ctx().request_repaint();
                    }
                    continue;
                }
            };
            let header = view.lines[range.start].starts_with("@@");
            let complete = range.end <= shown;
            let body = range.start + usize::from(header)..range.end.min(shown);
            let hunk_index = if header { at + 1 } else { 0 };
            let hunk = file.hunks.get(at).filter(|_| complete && header).map_or(&[][..], Vec::as_slice);
            let kept = match (block, &drawn) {
                (lines::Block::Hunk(hunk), Some(drawn)) if complete => Some((&hunk.pairs[..], &hunk.joined, &drawn.marks)),
                _ => None,
            };
            let hidden = kept.map_or(0, |(_, joined, _)| joined.len());
            let id = ui.id().with(("hunk", &file.path, staged, at));
            let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, true);
            state.set_open(!hunks.as_ref().is_some_and(|h| !hunk.is_empty() && h.review.leaving(&file.path, staged, hunk)));
            let openness = state.openness(ui.ctx());
            state.show_body_unindented(ui, |ui| {
                ui.set_opacity(openness);
                ui.spacing_mut().item_spacing.y = 0.0;
                if header {
                    let text = &view.lines[range.start];
                    let color = if count > 1 && hunk_index == selected { p().text } else { p().faint };
                    let label = Frame::new().inner_margin(HUNK_MARGIN).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).font(code_mono(11.5)).color(color))
                            .truncate().sense(Sense::click())).on_hover_text(text)
                    }).inner;
                    if label.clicked() {
                        ui.data_mut(|d| d.insert_temp(active, hunk_index));
                    }
                    if jump == Some(hunk_index) {
                        label.scroll_to_me(Some(Align::TOP));
                    }
                }
                let side_by_side = wants_split && width >= SPLIT_MIN;
                if let Some(kept) = kept {
                    draw_lines(ui, view, kept, gutter, (side_by_side, wrap), &mut notes, id);
                } else {
                    let pairs = pairs(&view.lines, body.clone());
                    let marks = highlights(&view.lines, &pairs);
                    draw_lines(ui, view, (&pairs, &none, &marks), gutter, (side_by_side, wrap), &mut notes, id);
                }
                if let Some(hunks) = hunks.as_deref_mut().filter(|_| file.live && !hunk.is_empty()) {
                    hunk_actions(ui, file, hunk, hunk_index, count, hidden, hunks);
                }

            });
        }
        let total = if file.status == 'A' { view.lines.len().max(file.added) } else { view.lines.len() };
        if total > shown {
            let more = total - shown;
            let label = format!("{more} more line{}", if more == 1 { "" } else { "s" });
            Frame::new().inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
                if view.lines.len() > shown {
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

    #[test]
    fn a_comment_on_an_opened_line_stays_while_its_file_has_changes() {
        let file = |path: &str, viewed: &str| FileChange { path: path.into(), viewed: viewed.into(), lines: vec!["+new".into()], nums: vec![(0, 5)], ..Default::default() };
        let note = DiffNote { path: "a.rs".into(), line: 90, new_side: true, text: "far away".into(), note: "why?".into(), by: None, seen_in: "before".into(), opened: true };
        assert!(note.still_in(&[file("a.rs", "after staging")]));
        assert!(!note.still_in(&[file("b.rs", "before")]));
        assert!(!DiffNote { opened: false, ..note }.still_in(&[file("a.rs", "after staging")]));
    }

    #[test]
    fn wrapped_lines_stay_inside_the_panel_and_unwrapped_ones_keep_one_row() {
        let long = format!("+let words = \"{}\";", "alpha beta ".repeat(30));
        let file = FileChange {
            path: "a.rs".into(),
            status: 'M',
            lines: vec!["@@ -1,1 +1,2 @@".into(), "-short".into(), long.clone(), " end".into()],
            nums: vec![(0, 0), (1, 0), (0, 1), (2, 2)],
            ..Default::default()
        };
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for (width, split) in [(420.0, false), (760.0, true)] {
            for wrap in [true, false] {
                let review = Review::default();
                let mut hot = HashMap::new();
                let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 600.0));
                let mut hunks = Hunks { staged: false, split, wrap, navigate: false, ready: true, review: &review, reader: None, asked: None, hot: &mut hot };
                let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    ui.push_id((split, wrap), |ui| diff_body(ui, &file, egui::Id::new("wrap-test"), false, Some(&mut hunks)));
                });
                let shape = out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().contains("alpha") => Some(t),
                    _ => None,
                }).unwrap();
                let rect = shape.galley.rect.translate(shape.pos.to_vec2());
                assert_eq!((shape.galley.rows.len() > 1, rect.right() <= width), (wrap, wrap), "split {split}, {rect:?}");
            }
        }
    }

    #[test]
    fn a_long_diff_shown_whole_draws_only_what_is_near_and_reaches_its_end() {
        let count = 3000;
        let lines = std::iter::once(format!("@@ -0,0 +1,{count} @@")).chain((1..=count).map(|n| format!("+line number {n}"))).collect();
        let nums = (0..=count).map(|n| (0, n)).collect();
        let file = FileChange { path: "a.rs".into(), status: 'M', lines, nums, ..Default::default() };
        let store = egui::Id::new("long-test");
        for split in [false, true] {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(("diff-all", store, &file.path, false)), true));
            let frame = |events| {
                let mut hot = HashMap::new();
                let review = Review::default();
                let mut hunks = Hunks { staged: false, split, wrap: false, navigate: false, ready: true, review: &review, reader: None, asked: None, hot: &mut hot };
                let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(760.0, 600.0));
                let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| diff_body(ui, &file, store, true, Some(&mut hunks)));
                });
                let says = |word: &str| out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().trim_start_matches('+') == word));
                (out.shapes.iter().filter(|s| matches!(s.shape, egui::Shape::Text(_))).count(), says("line number 1"), says("line number 3000"))
            };
            frame(vec![]);
            let (texts, first, last) = frame(vec![]);
            assert!(texts < 300 && first && !last, "split {split}: {texts} {first} {last}");
            let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -1.0e7), phase: egui::TouchPhase::Move, modifiers: Default::default() };
            frame(vec![egui::Event::PointerMoved(pos2(200.0, 300.0)), wheel]);
            for _ in 0..60 {
                frame(vec![]);
            }
            let (texts, _, last) = frame(vec![]);
            assert!(texts < 300 && last, "split {split}: {texts} {last}");
        }
    }

    #[test]
    fn hunk_keys_move_only_when_not_typing_in_a_text_field() {
        let lines: Vec<String> = [
            "@@ -1,2 +1,2 @@",
            "-old1",
            "+new1",
            "@@ -10,2 +10,2 @@",
            "-old2",
            "+new2",
        ].map(str::to_owned).into();
        let file = FileChange {
            path: "a.rs".into(),
            status: 'M',
            lines,
            hunks: vec![b"@@ -1,2 +1,2 @@\n-old1\n+new1\n".to_vec(), b"@@ -10,2 +10,2 @@\n-old2\n+new2\n".to_vec()],
            live: true,
            ..Default::default()
        };
        let store = egui::Id::new("hunk-key-test");
        let active = egui::Id::new(("diff-all", store, &file.path, false)).with("active-hunk");
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let input_id = egui::Id::new("typing-box");
        let mut text = String::new();
        let press = |key| vec![egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }];
        let mut frame = |events, focus_text| {
            let mut hot = HashMap::new();
            let review = Review::default();
            let mut hunks = Hunks { staged: false, split: false, wrap: false, navigate: true, ready: true, review: &review, reader: None, asked: None, hot: &mut hot };
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                let edit = ui.add(egui::TextEdit::singleline(&mut text).id(input_id));
                if focus_text {
                    edit.request_focus();
                }
                diff_body(ui, &file, store, false, Some(&mut hunks));
            });
            out.textures_delta.clear();
            ctx.data(|d| d.get_temp::<usize>(active)).unwrap_or(1)
        };
        assert_eq!(frame(vec![], false), 1);
        assert_eq!(frame(press(Key::J), false), 2);
        assert_eq!(frame(press(Key::K), false), 1);
        assert_eq!(frame(vec![], true), 1);
        assert_eq!(frame(press(Key::J), true), 1);
        assert_eq!(frame(press(Key::K), true), 1);
    }
}

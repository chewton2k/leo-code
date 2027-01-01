use super::*;
use super::pr_helper::answer::styled;
use crate::core::{Finding, ReviewData, ReviewFile, Severity, count_words, severity_counts};
use egui::{pos2, vec2};

const MAX_PAGE_WIDTH: f32 = 920.0;

type FindingKey = (String, usize, String);
pub(super) type LineAt = (usize, bool);

pub(super) struct ReviewPage {
    pub(super) thread: String,
    pub(super) item: String,
    open_files: HashMap<String, bool>,
    sent: HashMap<FindingKey, u64>,
    scroll_to: Option<(String, LineAt)>,
    ticks: Option<Job<()>>,
}

impl ReviewPage {
    pub(super) fn new(thread: String, item: String) -> Self {
        Self {
            thread,
            item,
            open_files: HashMap::new(),
            sent: HashMap::new(),
            scroll_to: None,
            ticks: None,
        }
    }
}

pub(super) enum CardAction {
    Fix(usize),
    FixAll,
    Ask(usize),
    Dismiss(usize),
    Copy(String),
    JumpFile(String, LineAt),
    OpenThread,
}

pub(super) type FindingStatus = Option<(&'static str, Option<String>)>;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum FixState {
    Open,
    Fixing,
    Sent,
    Fixed,
}

#[derive(Clone)]
pub(super) struct CommentItem<'a> {
    pub(super) id: usize,
    pub(super) finding: &'a Finding,
    pub(super) status: FindingStatus,
    pub(super) fix_enabled: bool,
    pub(super) fix_tip: &'a str,
    pub(super) fix: FixState,
}

pub(super) const PAGE_EDGES: f32 = 200.0;

pub(super) struct FileCardState<'a> {
    pub(super) full: Option<&'a crate::git::FileChange>,
    pub(super) cwd: &'a str,
    pub(super) open: bool,
    pub(super) scroll_to: Option<LineAt>,
    pub(super) quiet: bool,
    pub(super) viewed: Option<bool>,
    pub(super) key: bool,
}

pub(super) struct SummaryView<'a> {
    pub(super) state: Reviewed,
    pub(super) running: bool,
    pub(super) verdict: Option<(Color32, &'static str, &'static str)>,
    pub(super) detail: &'a str,
    pub(super) summary: &'a str,
    pub(super) files: &'a [ReviewFile],
    pub(super) comments: &'a [Finding],
}

pub(super) fn severity_ink(severity: Severity) -> Color32 {
    match severity {
        Severity::Critical => p().bad,
        Severity::High => p().orange,
        Severity::Medium => p().warn,
        Severity::Low => p().link,
    }
}

pub(super) fn severity_count_chip(ui: &mut Ui, severity: Severity, count: usize) {
    let ink = severity_ink(severity);
    chip(ui, &format!("{count} {}", severity.label().to_lowercase()), ink, ink.gamma_multiply(0.12));
}

pub(super) fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn finding_key(f: &Finding) -> FindingKey {
    (f.path.clone(), f.line, f.note.clone())
}

fn ask_quote(f: &Finding) -> String {
    let mut q = format!("`{}:{}`", f.path, f.line);
    if !f.title.is_empty() {
        q.push_str(&format!(" — {}", f.title));
    }
    if !f.text.is_empty() {
        q.push_str(&format!("\n`{}`", f.text));
    }
    if !f.note.is_empty() {
        q.push_str(&format!("\n{}", f.note));
    }
    q
}

fn effective_files(data: &ReviewData) -> Vec<ReviewFile> {
    let mut files = data.files.clone();
    for c in &data.comments {
        if !files.iter().any(|f| f.path == c.path) {
            files.push(ReviewFile { path: c.path.clone(), ..Default::default() });
        }
    }
    files
}

fn row_of(nums: &[(usize, usize)], (line, new_side): LineAt) -> Option<usize> {
    nums.iter().position(|n| line > 0 && line == if new_side { n.1 } else { n.0 })
}

fn action_pill(ui: &mut Ui, glyph: &str, label: &str, fg: Color32, bg: Color32, border: Color32) -> egui::Response {
    let enabled = ui.is_enabled();
    let ink = if enabled { fg } else { fg.gamma_multiply(0.55) };
    let icon_g = ui.painter().layout_no_wrap(glyph.to_string(), icon_font(12.5), ink);
    let text_g = ui.painter().layout_no_wrap(label.to_string(), medium(12.0), ink);
    let gap = 5.0;
    let width = 9.0 + icon_g.size().x + gap + text_g.size().x + 9.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 26.0), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hov = motion_linear(ui.ctx(), resp.id.with("hov"), enabled && resp.hovered(), FAST);
    let fill = if bg == Color32::TRANSPARENT {
        p().wash.gamma_multiply(hov)
    } else if enabled {
        bg
    } else {
        bg.gamma_multiply(0.55)
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 7, fill);
    }
    let stroke = if enabled && resp.hovered() && bg != Color32::TRANSPARENT {
        Stroke::new(1.0, border)
    } else if resp.has_focus() {
        Stroke::new(2.0, p().text)
    } else {
        Stroke::NONE
    };
    if stroke != Stroke::NONE {
        ui.painter().rect_stroke(rect, 7, stroke, egui::StrokeKind::Inside);
    }
    let start_x = rect.center().x - (icon_g.size().x + gap + text_g.size().x) * 0.5;
    let icon_pos = pos2(start_x, rect.center().y - icon_g.mesh_bounds.center().y);
    let text_pos = pos2(start_x + icon_g.size().x + gap, rect.center().y - text_g.mesh_bounds.center().y);
    ui.painter().galley(icon_pos, icon_g, ink);
    ui.painter().galley(text_pos, text_g, ink);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub(super) fn files_title(ui: &mut Ui, seen: usize, files: usize) {
    ui.horizontal(|ui| {
        part_title(ui, "Files");
        if files > 0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(viewed_count(seen, files)));
        }
    });
}

pub(super) fn being_read(ui: &Ui, top: f32) -> bool {
    const SOME: f32 = 40.0;
    let view = ui.clip_rect();
    ui.cursor().top() > view.top() + SOME && top < view.bottom() - SOME
}

pub(super) fn part_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(strong(13.0)).color(p().text));
}

pub(super) fn summary_card(ui: &mut Ui, view: &SummaryView<'_>) {
    let counts = severity_counts(view.comments);
    let [critical, high, medium, _] = counts;
    let found = matches!(view.state, Reviewed::Found(_));
    let (color, mark, mut title) = match view.state {
        _ if view.verdict.is_some() => view.verdict.map(|(color, mark, title)| (color, mark, title.to_string())).unwrap(),
        Reviewed::Running if view.running => (p().running.gamma_multiply(breathe(ui.ctx())), icon::CIRCLE_DASHED, "Reviewing changes…".into()),
        Reviewed::Running => (p().muted, icon::MINUS_CIRCLE, "Review stopped".into()),
        Reviewed::Failed => (p().bad, icon::WARNING_CIRCLE, "Couldn’t finish review".into()),
        Reviewed::Found(0) => (p().good, icon::CHECK_CIRCLE, "No issues found".into()),
        Reviewed::Found(_) if critical + high > 0 => (p().bad, icon::WARNING_CIRCLE, "Needs attention".into()),
        Reviewed::Found(_) if medium > 0 => (p().warn, icon::WARNING, "Worth a look".into()),
        Reviewed::Found(_) => (p().good, icon::CHECK_CIRCLE, "Looks good".into()),
    };
    if found {
        for words in count_words(counts) {
            title.push_str(&format!(", {words}"));
        }
    }
    ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            ui.label(ico(mark).size(16.0).color(color));
            ui.label(RichText::new(title).font(strong(17.0)).color(p().text));
            if found && !view.files.is_empty() {
                ui.add(egui::Label::new(RichText::new(format!("{} file{}", view.files.len(), plural(view.files.len()))).size(13.0).color(p().faint)).extend());
                let counts = line_counts(view.files.iter().map(|f| f.added).sum(), view.files.iter().map(|f| f.removed).sum());
                ui.label(ui.painter().layout_job(counts));
            }
        });
        let body = match view.state {
            Reviewed::Failed => view.detail.trim(),
            Reviewed::Found(_) if !view.summary.is_empty() => view.summary,
            Reviewed::Found(n) if n > 0 && view.comments.is_empty() && view.verdict.is_none() => "All findings dismissed.",
            _ => "",
        };
        if !body.is_empty() {
            ui.add(egui::Label::new(styled(body, 13.0, p().muted, false)).selectable(true).wrap());
        }
        if view.state == Reviewed::Running && view.running {
            for file in view.files {
                ui.add(egui::Label::new(RichText::new(&file.path).font(code_mono(12.0)).color(p().muted)).truncate());
            }
        }
    });
}

fn flush_left(code: &str) -> impl Iterator<Item = &str> {
    let pad = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();
    let common = code.lines().filter(|l| !l.trim().is_empty()).map(pad).min().unwrap_or(0);
    code.lines().map(move |l| l.get(common..).unwrap_or_default())
}

fn suggestion_box(ui: &mut Ui, id: egui::Id, before: &str, after: &str, actions: &mut Vec<CardAction>) {
    Frame::new()
        .fill(p().code_bg)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Suggested change").size(12.0).color(p().faint));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let copy = action_pill(ui, icon::COPY, "Copy", p().muted, Color32::TRANSPARENT, Color32::TRANSPARENT);
                    if copy.on_hover_text("Copy suggested change").clicked() {
                        actions.push(CardAction::Copy(after.to_string()));
                    }
                });
            });
            ui.add_space(6.0);
            egui::ScrollArea::horizontal().id_salt(id).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().interact_size.y = 0.0;
                if !before.is_empty() {
                    for line in flush_left(before) {
                        Frame::new().fill(p().removed().gamma_multiply(0.10)).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(RichText::new("−").font(code_mono(11.5)).color(p().removed()));
                                ui.add(egui::Label::new(RichText::new(line).font(code_mono(11.5)).color(p().text)).extend());
                            });
                        });
                    }
                }
                for line in flush_left(after) {
                    Frame::new().fill(p().added().gamma_multiply(0.10)).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.label(RichText::new("+").font(code_mono(11.5)).color(p().added()));
                            ui.add(egui::Label::new(RichText::new(line).font(code_mono(11.5)).color(p().text)).extend());
                        });
                    });
                }
            });
        });
}

pub(super) fn findings_list(ui: &mut Ui, id: egui::Id, items: &[CommentItem<'_>], actions: &mut Vec<CardAction>) {
    if items.is_empty() {
        return;
    }
    let open = items.iter().filter(|i| i.fix == FixState::Open).count();
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.set_min_height(26.0);
        part_title(ui, "To look at");
        if open > 1 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if fix_button(ui, &format!("Fix all {open}"), true, &items[0]).clicked() {
                    actions.push(CardAction::FixAll);
                }
            });
        }
    });
    let mut sorted: Vec<&CommentItem<'_>> = items.iter().collect();
    sorted.sort_by_key(|i| i.finding.severity);
    for item in sorted {
        finding_card(ui, id.with(item.id), item, open == 1, actions);
    }
}

fn fix_button(ui: &mut Ui, label: &str, primary: bool, item: &CommentItem<'_>) -> egui::Response {
    let (ink, fill) = if primary { (p().on_accent, p().accent) } else { (p().text, p().tint) };
    ui.add_enabled_ui(item.fix_enabled, |ui| action_pill(ui, icon::LIGHTNING, label, ink, fill, p().line))
        .inner
        .on_hover_text(item.fix_tip)
        .on_disabled_hover_text(item.fix_tip)
}

fn place(ui: &mut Ui, finding: &Finding, actions: &mut Vec<CardAction>) {
    let text = RichText::new(format!("{}:{}", finding.path, finding.line)).font(mono(12.0)).color(p().faint);
    let shown = ui.add(egui::Label::new(text).truncate().selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
    if shown.on_hover_text("Show in the diff").clicked() {
        actions.push(CardAction::JumpFile(finding.path.clone(), (finding.line, finding.new_side)));
    }
}

fn finding_card(ui: &mut Ui, id: egui::Id, item: &CommentItem<'_>, only: bool, actions: &mut Vec<CardAction>) {
    let finding = item.finding;
    let ink = severity_ink(finding.severity);
    let width = ui.available_width();
    let frame = Frame::new().outer_margin(Margin { left: 0, right: 0, top: 4, bottom: 8 }).inner_margin(Margin { left: 14, right: 0, top: 2, bottom: 2 });
    let drawn = frame.show(ui, |ui| {
        ui.set_width((width - 14.0).max(40.0));
        ui.spacing_mut().item_spacing.y = 6.0;
        let (title, note) = if finding.title.is_empty() { (finding.note.as_str(), "") } else { (finding.title.as_str(), finding.note.as_str()) };
        let mut head = egui::text::LayoutJob::default();
        head.append(title, 0.0, egui::TextFormat::simple(strong(13.0), p().text));
        head.append(finding.severity.label(), 8.0, egui::TextFormat::simple(medium(12.0), ink));
        if let Some((word, _)) = &item.status {
            head.append(word, 8.0, egui::TextFormat::simple(medium(12.0), p().faint));
        }
        let place_w = ui.painter().layout_no_wrap(format!("{}:{}", finding.path, finding.line), mono(12.0), p().faint).size().x;
        let beside = place_w < ui.available_width() * 0.45;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let room = ui.available_width() - if beside { place_w + 12.0 } else { 0.0 };
            let label = ui.vertical(|ui| {
                ui.set_width(room);
                ui.add(egui::Label::new(head).selectable(true).wrap())
            }).inner;
            if let Some((_, Some(tip))) = &item.status {
                label.on_hover_text(tip);
            }
            if beside {
                place(ui, finding, actions);
            }
        });
        if !beside {
            place(ui, finding, actions);
        }
        if !note.is_empty() {
            ui.add(egui::Label::new(styled(note, 13.0, p().muted, false)).selectable(true).wrap());
        }
        if let Some(suggestion) = finding.suggestion.as_deref().filter(|s| !s.is_empty()) {
            let before = if finding.new_side { finding.text.as_str() } else { "" };
            suggestion_box(ui, id.with("sugg"), before, suggestion, actions);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            let (glyph, word, ink, rest, link) = match item.fix {
                FixState::Open => {
                    if fix_button(ui, "Fix", only, item).clicked() {
                        actions.push(CardAction::Fix(item.id));
                    }
                    for (glyph, label, action) in [(icon::CHAT_CIRCLE, "Ask", CardAction::Ask(item.id)), (icon::X, "Dismiss", CardAction::Dismiss(item.id))] {
                        if action_pill(ui, glyph, label, p().muted, Color32::TRANSPARENT, Color32::TRANSPARENT).clicked() {
                            actions.push(action);
                        }
                    }
                    return;
                }
                FixState::Sent => (icon::CHECK, "Sent to the agent", p().good, "", ""),
                FixState::Fixing => (icon::LIGHTNING, "Fixing", p().running, "In this branch’s thread.", "Open"),
                FixState::Fixed => (icon::CHECK_CIRCLE, "Fixed", p().good, "Look it over before you push.", "Open"),
            };
            ui.label(ico(glyph).size(13.0).color(ink));
            ui.label(RichText::new(word).font(medium(13.0)).color(ink));
            if !rest.is_empty() {
                ui.label(RichText::new(rest).size(12.5).color(p().faint));
                let open = ui.add(egui::Button::new(RichText::new(link).font(medium(12.5)).color(p().text)).frame_when_inactive(false));
                if open.on_hover_text("Open the thread").clicked() {
                    actions.push(CardAction::OpenThread);
                }
            }
        });
    });
    let card = drawn.response.rect;
    let bar = egui::Rect::from_min_max(card.left_top() + vec2(0.0, 4.0), pos2(card.left() + 2.0, card.bottom() - 8.0));
    ui.painter().rect_filled(bar, 0.0, if item.fix == FixState::Open { ink } else { p().line });
}

pub(super) fn diff_rows(ui: &mut Ui, id: egui::Id, (lines, nums): (&[String], &[(usize, usize)]), reader: Option<&lines::Reader>, bars: &HashMap<usize, Color32>) {
    let drawn = reader.and_then(|reader| reader.drawn.clone());
    let (lines, nums) = drawn.as_ref().map_or((lines, nums), |drawn| (&drawn.file.lines[..], &drawn.file.nums[..]));
    let count = drawn.as_ref().map_or(lines.len().min(nums.len()), |drawn| drawn.rows.len());
    if count == 0 {
        return;
    }
    if let (Some(reader), Some(drawn)) = (reader, &drawn)
        && drawn.hidden > 0
        && !matches!(drawn.rows.as_slice(), [lines::Row::Fold(_)])
    {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(8.0);
            ui.label(tag(&format!("{} hidden", lines::count(drawn.hidden))));
            if ui.add(egui::Button::new(RichText::new("Show").size(12.5).color(p().text)).frame_when_inactive(false)).clicked() {
                reader.show(None);
                ui.ctx().request_repaint();
            }
        });
    }
    let (height, advance) = row_size(ui);
    let key = id.with((nums.as_ptr() as usize, count, code_size(11.0).to_bits()));
    let (gutter, longest) = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(key, || {
        let columns = |line: &String| line.chars().map(|c| if c == '\t' { 4 } else if c.is_ascii() { 1 } else { 2 }).sum::<usize>();
        (diff::gutter_width(nums), lines.iter().map(columns).max().unwrap_or(0))
    }));
    let changed = |i: usize| lines[i].starts_with(['-', '+']);
    let width = ui.available_width().max(gutter * 2.0 + 26.0 + longest as f32 * advance);
    egui::ScrollArea::horizontal().id_salt(id.with("rows")).auto_shrink([false, true]).show(ui, |ui| {
        let top = ui.cursor().top();
        let offset = |y: f32| (((y - top) / height).max(0.0) as usize).min(count);
        let first = offset(ui.clip_rect().top()).saturating_sub(1);
        let last = (offset(ui.clip_rect().bottom()) + 2).min(count);
        let (area, _) = ui.allocate_exact_size(vec2(width, count as f32 * height), Sense::hover());
        if !ui.is_rect_visible(area) {
            return;
        }
        if let (Some(reader), Some(drawn)) = (reader, &drawn) {
            for (at, row) in drawn.rows.iter().enumerate().take(last).skip(first) {
                let rect = egui::Rect::from_min_size(pos2(area.left(), area.top() + at as f32 * height), vec2(area.width(), height));
                match *row {
                    lines::Row::Line { idx, old } => {
                        let line = old.map(|_| diff::as_context(&lines[idx]));
                        let bar = bars.get(&idx).or_else(|| bars.get(&old?));
                        let numbers = (old.map_or(nums[idx].0, |old| nums[old].0), nums[idx].1);
                        diff_row(ui, id.with(at), rect, gutter, line.as_ref().unwrap_or(&lines[idx]), numbers, drawn.marks.get(&idx).cloned(), bar);
                    }
                    lines::Row::Gap { gap, left } => {
                        let resp = ui.interact(rect, id.with(("gap", gap)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        lines::gap_paint(ui, rect, &lines::gap_words(left), &resp);
                        if resp.clicked() {
                            reader.more(gap);
                            ui.ctx().request_repaint();
                        }
                    }
                    lines::Row::Fold(hunk) => {
                        let resp = ui.interact(rect, id.with(("fold", hunk)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        lines::gap_paint(ui, rect, "Only spacing changed · Show", &resp);
                        if resp.clicked() {
                            reader.show(hunk);
                            ui.ctx().request_repaint();
                        }
                    }
                }
            }
            return;
        }
        let from = first - (0..first).rev().take(diff::LINE_LIMIT).take_while(|&i| changed(i)).count();
        let to = last + (last..count).take(diff::LINE_LIMIT).take_while(|&i| changed(i)).count();
        let split_run = from > 0 && changed(from - 1) && changed(from) || to < count && changed(to - 1) && changed(to);
        let marks = if split_run { HashMap::new() } else { diff::highlights(lines, &diff::pairs(lines, from..to)) };
        for idx in first..last {
            let rect = egui::Rect::from_min_size(pos2(area.left(), area.top() + idx as f32 * height), vec2(area.width(), height));
            diff_row(ui, id.with(idx), rect, gutter, &lines[idx], nums[idx], marks.get(&idx).cloned(), bars.get(&idx));
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn diff_row(ui: &mut Ui, id: egui::Id, rect: egui::Rect, gutter: f32, line: &str, (old, new): (usize, usize), mark: Option<std::ops::Range<usize>>, bar: Option<&Color32>) {
    let header = line.starts_with("@@");
    let (fg, bg) = if header { (p().faint, p().code_bg) } else { changes::diff_colors(line) };
    ui.painter().rect_filled(rect, 0, bg);
    if let Some(color) = bar {
        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 0, *color);
    }
    diff::number(ui, rect.left() + 6.0 + gutter, rect.center().y, old);
    diff::number(ui, rect.left() + 6.0 + gutter * 2.0, rect.center().y, new);
    let mut inner = rect;
    inner.min.x += if header { 8.0 } else { gutter * 2.0 + 18.0 };
    inner.min.y += 2.0;
    let mark = mark.map(|m| m.start + 1..m.end + 1);
    ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(inner)).add(egui::Label::new(diff::code(line, fg, mark)).extend());
}

fn row_size(ui: &Ui) -> (f32, f32) {
    ui.fonts_mut(|f| ((f.row_height(&code_mono(12.0)) + 5.0).ceil(), f.glyph_width(&code_mono(12.0), 'm')))
}

pub(super) fn file_diff_card(ui: &mut Ui, id: egui::Id, file: &ReviewFile, comments: &[CommentItem<'_>], state: &mut FileCardState<'_>) {
    let (lines, nums) = state.full.map_or((&file.lines, &file.nums), |full| (&full.lines, &full.nums));
    let pictures = pictures::pair(state.cwd, &file.path, &file.blob, false).filter(|_| lines.is_empty());
    let can_open = !lines.is_empty() || pictures.is_some();
    let open = state.open && can_open;
    let openness = disclosure_openness(ui.ctx(), id, open);
    let slot = id.with("open-lines");
    let reader = (openness > 0.0 && !lines.is_empty()).then(|| {
        lines::Reader::open(ui, slot, state.full.map_or_else(|| file.into(), Into::into), None, state.quiet)
    });
    if reader.is_none() {
        lines::Reader::close(ui, slot);
    }
    let drawn = reader.as_ref().and_then(|reader| reader.drawn.clone());
    let shown = drawn.as_ref().map_or(&nums[..], |drawn| &drawn.file.nums);
    ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let height = if file.summary.is_empty() { 36.0 } else { 54.0 };
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), if can_open { Sense::click() } else { Sense::hover() });
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
        let mut words = rect.shrink2(vec2(4.0, 8.0));
        if state.viewed.is_some() {
            words.max.x -= 30.0;
        }
        let text = ui.new_child(egui::UiBuilder::new().max_rect(words).layout(Layout::left_to_right(Align::Min)));
        if can_open {
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, &file.path));
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(rect.shrink2(vec2(0.0, 1.0)), 8, p().wash);
            }
            disclosure_caret(ui, egui::Rect::from_min_size(pos2(rect.left() + 4.0, rect.top() + 9.0), vec2(14.0, 18.0)), openness, p().faint, 12.0);
        }
        file_line(text, 22.0, &file.path, &file.summary, (file.added, file.removed), if state.viewed == Some(true) { p().faint } else { p().text });
        if let Some(on) = state.viewed {
            let at = egui::Rect::from_min_max(pos2(words.right(), rect.top() + 6.0), pos2(rect.right() - 4.0, rect.top() + 30.0));
            let mut side = ui.new_child(egui::UiBuilder::new().id_salt(id.with("viewed")).max_rect(at).layout(Layout::right_to_left(Align::Center)));
            if viewed_box(&mut side, on, &file.path, "Viewed").clicked() {
                (state.viewed, state.open) = (Some(!on), on && can_open);
            }
        }
        if can_open && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            state.open = !open;
        }
        if (openness >= 1.0 || !can_open)
            && let Some(at) = state.scroll_to.take()
        {
            let line = row_of(shown, at);
            let row = line.and_then(|line| drawn.as_ref().map_or(Some(line), |drawn| drawn.row(line)));
            if let Some(reader) = reader.as_ref().filter(|_| line.is_some() && row.is_none()) {
                reader.show(None);
                state.scroll_to = Some(at);
                ui.ctx().request_repaint();
            } else {
                let y = row.map_or(rect.top(), |row| ui.cursor().top() + 6.0 + row as f32 * row_size(ui).0);
                ui.scroll_to_rect(egui::Rect::from_min_size(pos2(rect.left(), y), vec2(1.0, 20.0)), Some(Align::Center));
            }
        }
        disclosure_body(ui, id, open, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(6.0);
            if let Some(pair) = &pictures {
                pictures::show(ui, pair, ui.ctx().content_rect().height() - PAGE_EDGES);
                ui.add_space(8.0);
                return;
            }
            let bars = comments
                .iter()
                .filter(|c| c.fix == FixState::Open)
                .filter_map(|c| Some((row_of(shown, (c.finding.line, c.finding.new_side))?, severity_ink(c.finding.severity))))
                .collect();
            diff_rows(ui, id, (lines, nums), reader.as_ref(), &bars);
            ui.add_space(8.0);
        });
        if state.key && open && state.viewed == Some(false) && being_read(ui, rect.top()) {
            (state.key, state.viewed, state.open) = (false, Some(true), false);
        }
    });
}

pub(super) fn file_line(mut ui: Ui, lead: f32, path: &str, about: &str, (added, removed): (usize, usize), ink: Color32) {
    ui.add_space(lead);
    ui.spacing_mut().item_spacing = vec2(10.0, 2.0);
    let counts = (added + removed > 0).then(|| ui.painter().layout_job(line_counts(added, removed)));
    let room = ui.available_width() - counts.as_ref().map_or(0.0, |c| c.size().x + 12.0);
    ui.vertical(|ui| {
        ui.set_width(room.max(20.0));
        ui.add(egui::Label::new(RichText::new(path).font(code_mono(12.0)).color(ink)).truncate().selectable(false));
        if !about.is_empty() {
            ui.add(egui::Label::new(RichText::new(about).size(12.5).color(p().faint)).truncate().selectable(false));
        }
    });
    if let Some(counts) = counts {
        ui.label(counts);
    }
}

impl App {
    pub(super) fn open_review(&mut self, thread: String, item: String) {
        self.show_agents = false;
        self.compare = None;
        self.captain_form = None;
        self.show_settings = false;
        self.find = None;
        self.review_page = Some(ReviewPage::new(thread, item));
    }

    pub(super) fn review_page(&mut self, ui: &mut Ui) {
        let Some((thread_id, item_id)) = self.review_page.as_ref().map(|r| (r.thread.clone(), r.item.clone())) else {
            return;
        };
        let snapshot = {
            let st = self.core.lock();
            st.thread(&thread_id).and_then(|t| {
                let item = t.items.iter().find(|i| i.id == item_id)?;
                let Kind::Review { by, state } = item.kind else { return None };
                let title = if t.title.is_empty() { "Thread".to_string() } else { t.title.clone() };
                let idle = !t.busy() && !self.in_side_chat;
                let missed = (t.last_turn_stopped || matches!(t.status, Status::Failed | Status::Cancelled)).then_some(t.turn);
                Some((title, t.provider, (idle, missed), by, state, item.detail.clone(), item.review(), t.project.clone()))
            })
        };
        let Some((thread_title, thread_provider, (idle, missed), by, state, detail, data, project)) = snapshot else {
            self.review_page = None;
            return;
        };
        if let Some(page) = self.review_page.as_mut().filter(|page| page.ticks.is_none()) {
            let (core, project) = (self.core.clone(), project.clone());
            page.ticks = Some(spawn_job(ui.ctx(), move || {
                core.load_viewed(&project);
            }));
        }
        let running = state == Reviewed::Running && self.core.reviewing(&item_id);
        let files = effective_files(&data);
        let cwd = self.git_dir().unwrap_or_default();
        let quiet = self.core.lock().settings.diff_spacing;

        let mut back = false;
        let header = Frame::new()
            .fill(p().page)
            .inner_margin(Margin::symmetric(20, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(26.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add_space(super::sidebar::under_toggle(ui));
                    if icon_button(ui, icon::CARET_LEFT, "Back to thread", false, true).on_hover_text("Back to thread (Esc)").clicked() {
                        back = true;
                    }
                    ui.label(RichText::new("Review").font(medium(14.0)).color(p().text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(by.short_label()).size(12.0).color(p().faint));
                        ui.add(provider_logo(by, 13.0));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(&thread_title).size(13.0).color(p().muted)).truncate());
                        });
                    });
                });
            });
        ui.painter().hline(header.response.rect.x_range(), header.response.rect.bottom(), Stroke::new(1.0, p().line));

        if back {
            self.review_page = None;
            return;
        }

        let mut actions = Vec::new();
        let sent = self.review_page.as_ref().map(|r| r.sent.clone()).unwrap_or_default();
        let items: Vec<CommentItem<'_>> = data
            .comments
            .iter()
            .enumerate()
            .map(|(id, finding)| CommentItem {
                id,
                finding,
                status: None,
                fix_enabled: idle,
                fix_tip: if idle { "Send this to the agent" } else { "Wait for the agent to finish" },
                fix: if sent.get(&finding_key(finding)).is_some_and(|turn| Some(*turn) != missed) { FixState::Sent } else { FixState::Open },
            })
            .collect();

        egui::ScrollArea::vertical()
            .id_salt(("review-page-scroll", &item_id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let total_w = ui.available_width();
                let gutter = 24.0;
                let col_w = (total_w - gutter * 2.0).clamp(240.0, MAX_PAGE_WIDTH);
                let pad_x = ((total_w - col_w) * 0.5).max(gutter);
                ui.add_space(20.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(pad_x);
                    ui.allocate_ui_with_layout(vec2(col_w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 0.0;

                        summary_card(ui, &SummaryView { state, running, verdict: None, detail: &detail, summary: &data.summary, files: &files, comments: &data.comments });
                        findings_list(ui, ui.id().with(("review-findings", &item_id)), &items, &mut actions);
                        if !matches!(state, Reviewed::Found(_)) || files.is_empty() {
                            return;
                        }
                        ui.add_space(14.0);
                        let ticks = self.core.viewed(&project);
                        let keys: Vec<_> = files.iter().map(|f| &f.viewed).filter(|key| !key.is_empty()).collect();
                        files_title(ui, keys.iter().filter(|key| ticks.contains_key(**key)).count(), keys.len());
                        ui.add_space(8.0);
                        let mut key = self.reading(ui) && diff::reading_key(ui, Key::V);
                        for file in &files {
                            let Some(page) = self.review_page.as_mut() else { break };
                            let on_file: Vec<CommentItem<'_>> = items.iter().filter(|i| i.finding.path == file.path).cloned().collect();
                            let card_id = ui.make_persistent_id(("review-file", &item_id, &file.path));
                            let open = page.open_files.get(&file.path).copied().unwrap_or(false);
                            let scroll_to = page.scroll_to.take_if(|(path, _)| *path == file.path).map(|(_, at)| at);
                            let viewed = (!file.viewed.is_empty()).then(|| ticks.contains_key(&file.viewed));
                            let mut card = FileCardState { open, scroll_to, full: None, cwd: &cwd, quiet, viewed, key };
                            file_diff_card(ui, card_id, file, &on_file, &mut card);
                            key = card.key;
                            if card.viewed != viewed {
                                self.core.set_viewed(&project, &file.viewed, viewed == Some(false));
                            }
                            page.scroll_to = card.scroll_to.map(|at| (file.path.clone(), at)).or(page.scroll_to.take());
                            if card.open != open {
                                page.open_files.insert(file.path.clone(), card.open);
                            }
                        }
                    });
                });
                ui.add_space(28.0);
            });

        for action in actions {
            match action {
                CardAction::Fix(_) | CardAction::FixAll => {
                    let wanted: Vec<&Finding> = items
                        .iter()
                        .filter(|i| i.fix == FixState::Open && (matches!(action, CardAction::FixAll) || matches!(action, CardAction::Fix(id) if id == i.id)))
                        .map(|i| i.finding)
                        .collect();
                    if idle && !wanted.is_empty() {
                        let message = wanted.iter().map(|f| f.fix_message()).collect::<Vec<_>>().join("\n\n");
                        self.core.send(&thread_id, &message);
                        let turn = self.core.lock().thread(&thread_id).map_or(0, |t| t.turn);
                        if let Some(page) = self.review_page.as_mut() {
                            page.sent.extend(wanted.iter().map(|f| (finding_key(f), turn)));
                        }
                        self.toast_as(Tone::Good, format!("Sent to {}", thread_provider.short_label()));
                    }
                }
                CardAction::Ask(idx) => {
                    if let Some(finding) = data.comments.get(idx) {
                        self.review_page = None;
                        self.quote(ui.ctx(), &ask_quote(finding));
                    }
                }
                CardAction::Dismiss(idx) => {
                    if let Some(finding) = data.comments.get(idx) {
                        self.core.drop_findings(&thread_id, &item_id, Some((&finding.path, finding.line, &finding.note)));
                    }
                }
                CardAction::Copy(text) => {
                    ui.ctx().copy_text(text);
                    self.toast_as(Tone::Good, "Copied suggestion");
                }
                CardAction::JumpFile(path, at) => {
                    if let Some(page) = self.review_page.as_mut() {
                        page.open_files.insert(path.clone(), true);
                        page.scroll_to = Some((path, at));
                    }
                }
                CardAction::OpenThread => self.review_page = None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suggestion_lines_up_with_the_line_it_replaces() {
        let lines = |code: &str| flush_left(code).map(str::to_string).collect::<Vec<_>>();
        assert_eq!(lines("    if a:\n        go()\n\n    end"), ["if a:", "    go()", "", "end"]);
        assert_eq!(lines("go()"), ["go()"]);
        assert_eq!(lines("    é\n  \n     x"), ["é", "", " x"]);
    }

    #[test]
    fn large_review_diff_shows_late_lines_and_findings_without_expanding() {
        let mut lines = vec!["@@ -1,700 +1,700 @@".to_string()];
        let mut nums = vec![(0, 0)];
        for n in 1..=700 {
            lines.push(format!("+line-{n}"));
            nums.push((0, n));
        }
        let file = ReviewFile {
            path: "big.rs".into(),
            summary: String::new(),
            added: 700,
            removed: 0,
            lines,
            nums,
            ..Default::default()
        };
        let finding = Finding {
            path: "big.rs".into(),
            line: 650,
            new_side: true,
            text: "line-650".into(),
            note: "Late finding on line 650".into(),
            severity: Severity::High,
            title: "Late bug".into(),
            suggestion: None,
        };
        let items = vec![CommentItem {
            id: 0,
            finding: &finding,
            status: None,
            fix_enabled: false,
            fix_tip: "",
            fix: FixState::Open,
        }];
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let id = egui::Id::new("big-review-card");
        let draw = |ctx: &egui::Context| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(480.0, 20000.0))),
                ..Default::default()
            };
            let mut state = FileCardState { open: true, scroll_to: Some((650, true)), full: None, cwd: "", quiet: false, viewed: None, key: false };
            let mut actions = Vec::new();
            let out = ctx.run_ui(input, |ui| {
                findings_list(ui, id, &items, &mut actions);
                file_diff_card(ui, id, &file, &items, &mut state);
            });
            assert!(state.scroll_to.is_none(), "an open file scrolls to the line once");
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        let expanded = draw(&ctx);
        assert!(expanded.contains("+line-650"));
        assert!(expanded.contains("Late finding on line 650"));
    }
}

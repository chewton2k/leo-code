use super::*;
use egui::text::{LayoutJob, TextFormat};

const HEADLINE: usize = 220;

#[derive(Debug, Default, PartialEq)]
struct Shape {
    headline: String,
    change: Option<(String, String)>,
    parts: Vec<(String, Vec<Line>)>,
}

#[derive(Debug, PartialEq)]
enum Line {
    Text(String),
    Bullet(usize, String),
    Step(String, String),
}

fn shape(text: &str) -> Option<Shape> {
    if text.contains("```") || text.contains("~~~") || text.lines().any(|l| l.trim_start().starts_with('|')) {
        return None;
    }
    let mut out = Shape { parts: vec![(String::new(), vec![])], ..Default::default() };
    let (mut before, mut after, mut joins) = (None, None, false);
    let bullet = |line: &str| ["- ", "* ", "• "].iter().find_map(|mark| line.strip_prefix(mark).map(|rest| rest.trim().to_string()));
    let step = |line: &str| {
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let rest = line[digits..].strip_prefix(['.', ')']).filter(|rest| digits > 0 && rest.starts_with(' '))?;
        Some((line[..digits].to_string(), rest.trim().to_string()))
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            joins = false;
            continue;
        }
        let title = Some(line.trim_start_matches('#')).filter(|rest| rest.len() < line.len() && rest.starts_with(' '));
        if out.headline.is_empty() {
            if bullet(line).is_some() || step(line).is_some() {
                return None;
            }
            out.headline = title.unwrap_or(line).trim().trim_matches('*').to_string();
            joins = true;
            continue;
        }
        if let Some(title) = title {
            out.parts.push((title.trim().trim_matches('*').trim_end_matches(':').to_string(), vec![]));
            joins = false;
            continue;
        }
        let side = |word: &str| {
            let bare = line.trim_start_matches('*');
            let rest = bare.get(..word.len()).filter(|start| start.eq_ignore_ascii_case(word)).map(|_| &bare[word.len()..])?;
            Some(rest.trim_start_matches('*').strip_prefix(':')?.trim_start_matches('*').trim().to_string())
        };
        if let Some(text) = side("before").filter(|_| before.is_none()) {
            (before, joins) = (Some(text), false);
            continue;
        }
        if let Some(text) = side("after").filter(|_| before.is_some() && after.is_none()) {
            (after, joins) = (Some(text), false);
            continue;
        }
        let lines = &mut out.parts.last_mut()?.1;
        if let Some(rest) = bullet(line) {
            let depth = (raw.len() - raw.trim_start().len()).div_ceil(3).min(2);
            lines.push(Line::Bullet(depth, rest));
        } else if let Some((n, rest)) = step(line) {
            lines.push(Line::Step(n, rest));
        } else if !joins {
            lines.push(Line::Text(line.into()));
        } else if let Some(Line::Text(last) | Line::Bullet(_, last) | Line::Step(_, last)) = lines.last_mut() {
            last.push(' ');
            last.push_str(line);
        } else {
            out.headline.push(' ');
            out.headline.push_str(line);
        }
        joins = true;
    }
    out.change = match (before, after) {
        (Some(before), Some(after)) => Some((before, after)),
        (Some(before), None) => {
            out.parts[0].1.push(Line::Text(format!("Before: {before}")));
            None
        }
        _ => None,
    };
    out.parts.retain(|(title, lines)| !title.is_empty() || !lines.is_empty());
    (!out.headline.is_empty() && out.headline.chars().count() <= HEADLINE).then_some(out)
}

pub(in crate::ui) fn styled(text: &str, size: f32, ink: Color32, bolds: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    let balanced = text.matches('`').count() % 2 == 0;
    for (n, part) in text.split(|c| balanced && c == '`').enumerate() {
        if n % 2 == 1 {
            job.append(part, 0.0, TextFormat { background: p().code_bg, ..TextFormat::simple(mono(size - 1.0), p().text) });
            continue;
        }
        let closed = bolds && part.matches("**").count() % 2 == 0;
        let mut rest = part;
        let mut bold = false;
        while let Some(at) = rest.find("**").filter(|_| closed) {
            append(&mut job, &rest[..at], size, bold, ink);
            (rest, bold) = (&rest[at + 2..], !bold);
        }
        append(&mut job, rest, size, bold, ink);
    }
    job
}

fn append(job: &mut LayoutJob, text: &str, size: f32, bold: bool, ink: Color32) {
    if !text.is_empty() {
        job.append(text, 0.0, if bold { TextFormat::simple(strong(size), p().text) } else { TextFormat::simple(egui::FontId::proportional(size), ink) });
    }
}

fn words(ui: &mut Ui, job: LayoutJob) {
    ui.add(egui::Label::new(job).selectable(true).wrap());
}

fn lead(text: &str) -> &str {
    text.split("**").nth(1).unwrap_or(text).trim_end_matches(['.', ':'])
}

fn file_step<'a>(text: &'a str, files: &[FileChange]) -> Option<(&'a str, &'a str, (usize, usize))> {
    let (path, rest) = text.trim_start_matches('*').strip_prefix('`')?.split_once('`')?;
    let named = path.contains('/') || path.rsplit_once('.').is_some_and(|(_, kind)| !kind.is_empty() && kind.chars().all(char::is_alphanumeric));
    if !named || path.contains(char::is_whitespace) || path.contains('(') {
        return None;
    }
    let counts = files.iter().find(|f| f.path == path).map_or((0, 0), |f| (f.added, f.removed));
    Some((path, rest.trim_start_matches(['*', ':', '.', ' ', '-', '–', '—']), counts))
}

pub(super) fn show(ui: &mut Ui, id: egui::Id, text: &str, files: &[FileChange]) -> bool {
    let Some(shape) = shape(text) else { return false };
    ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        let mut head = styled(&shape.headline.replace("**", ""), 17.0, p().text, true);
        for section in head.sections.iter_mut().filter(|s| s.format.font_id.family == egui::FontFamily::Proportional) {
            section.format.font_id = strong(17.0);
        }
        words(ui, head);
        let mut parts = shape.parts.iter().peekable();
        if let Some((_, lines)) = parts.next_if(|(title, _)| title.is_empty()) {
            body(ui, lines, files);
        }
        if let Some((before, after)) = &shape.change {
            ui.add_space(8.0);
            let side = |ui: &mut Ui, label: &str, text: &str, ink: Color32| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(label).size(12.0).color(p().faint));
                    words(ui, styled(text, 13.0, ink, true));
                });
            };
            if ui.available_width() >= 420.0 {
                ui.columns(2, |cols| {
                    side(&mut cols[0], "Before", before, p().muted);
                    side(&mut cols[1], "After", after, p().text);
                });
            } else {
                side(ui, "Before", before, p().muted);
                side(ui, "After", after, p().text);
            }
        }
        for (n, (title, lines)) in parts.enumerate() {
            ui.add_space(12.0);
            if !lines.is_empty() && ["terms", "words", "glossary"].contains(&title.to_lowercase().as_str()) {
                terms(ui, id.with(("terms", n)), lines, files);
                continue;
            }
            review::part_title(ui, title);
            body(ui, lines, files);
        }
    });
    true
}

fn terms(ui: &mut Ui, id: egui::Id, lines: &[Line], files: &[FileChange]) {
    let open = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    let openness = disclosure_openness(ui.ctx(), id, open);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::click());
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
    let title = format!("{} term{} explained", lines.len(), review::plural(lines.len()));
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, &title));
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect.shrink2(egui::vec2(0.0, 1.0)), 8, p().wash);
    }
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(4.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
    row.spacing_mut().item_spacing.x = 8.0;
    let (caret, _) = row.allocate_exact_size(egui::vec2(14.0, 18.0), Sense::hover());
    disclosure_caret(&mut row, caret, openness, p().faint, 12.0);
    row.label(RichText::new(title).size(13.0).color(p().muted));
    let named: Vec<&str> = lines.iter().map(|l| match l { Line::Text(t) | Line::Bullet(_, t) | Line::Step(_, t) => lead(t) }).collect();
    row.add(egui::Label::new(RichText::new(named.join(", ").replace('`', "")).size(12.5).color(p().faint)).truncate().selectable(false));
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    disclosure_body(ui, id, open, |ui| body(ui, lines, files));
}

fn body(ui: &mut Ui, lines: &[Line], files: &[FileChange]) {
    for line in lines {
        let (indent, mark, text) = match line {
            Line::Text(text) => {
                words(ui, styled(text, 13.0, p().muted, true));
                continue;
            }
            Line::Step(n, text) => {
                if let Some((path, about, counts)) = file_step(text, files) {
                    let height = if about.is_empty() { 34.0 } else { 52.0 };
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
                    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
                    ui.painter().text(rect.left_top() + egui::vec2(4.0, 9.0), egui::Align2::LEFT_TOP, n, egui::FontId::proportional(12.0), p().faint);
                    let row = ui.new_child(egui::UiBuilder::new().id_salt(path).max_rect(rect.shrink2(egui::vec2(4.0, 8.0))).layout(Layout::left_to_right(Align::Min)));
                    review::file_line(row, 14.0, path, &about.replace('`', ""), counts, p().text);
                    continue;
                }
                (0.0, n.as_str(), text)
            }
            Line::Bullet(depth, text) => (*depth as f32 * 16.0, "", text),
        };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(indent);
            let (slot, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::hover());
            if mark.is_empty() {
                ui.painter().circle_filled(egui::pos2(slot.left() + 6.0, slot.top() + 8.5), 3.0, p().text);
            } else {
                ui.painter().text(slot.left_top() + egui::vec2(2.0, 1.0), egui::Align2::LEFT_TOP, mark, egui::FontId::proportional(13.0), p().faint);
            }
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                words(ui, styled(text, 13.0, p().muted, true));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_structured_answer_is_split_into_parts_and_anything_else_is_left_to_markdown() {
        let text = "“View My Profile” now lands\non Preferences.\n\nFixes #398.\n\nBefore: Approved Reviews\n**After:** Preferences, `open`\n\n## Worth knowing\n- **Read once.** A changed address\n  won’t switch it.\n  - Nested\n\n## Read in this order\n1. `a/page.js`: Reads the address.\n2. Then the rest\n\n## Terms\n- **Route.** A page’s address.";
        let got = shape(text).unwrap();
        assert_eq!(got.headline, "“View My Profile” now lands on Preferences.");
        assert_eq!(got.change, Some(("Approved Reviews".into(), "Preferences, `open`".into())));
        let titles: Vec<&str> = got.parts.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(titles, ["", "Worth knowing", "Read in this order", "Terms"]);
        assert_eq!(got.parts[0].1, [Line::Text("Fixes #398.".into())]);
        assert_eq!(got.parts[1].1, [Line::Bullet(0, "**Read once.** A changed address won’t switch it.".into()), Line::Bullet(1, "Nested".into())]);
        assert_eq!(lead("**Route.** A page’s address."), "Route");
        let files = [FileChange { path: "a/page.js".into(), added: 5, removed: 3, ..Default::default() }];
        let Line::Step(n, step) = &got.parts[2].1[0] else { panic!("{:?}", got.parts[2]) };
        assert_eq!((n.as_str(), file_step(step, &files)), ("1", Some(("a/page.js", "Reads the address.", (5, 3)))));
        for step in ["Then the rest", "`open`: Reads it", "`git push`: Sends it"] {
            assert_eq!(file_step(step, &files), None, "{step}");
        }
        assert_eq!(shape("#398 is fixed.\n\n## Risks").unwrap(), Shape { headline: "#398 is fixed.".into(), parts: vec![("Risks".into(), vec![])], ..Default::default() });
        for other in ["- One\n- Two", "1. One\n2. Two", "Use this:\n~~~\nlet a;\n~~~"] {
            assert_eq!(shape(other), None, "{other}");
        }

        assert_eq!(shape("Use this:\n```\nlet a;\n```"), None);
        assert_eq!(shape(&"long ".repeat(60)), None);
        assert_eq!(shape("Yes.\nBefore: only one side").unwrap().parts[0].1, [Line::Text("Before: only one side".into())]);
        assert_eq!(styled("a **b** `c**`", 13.0, p().muted, true).text, "a b c**");
        assert_eq!(styled("f(**a) and `b`", 13.0, p().muted, false).text, "f(**a) and b");
        assert_eq!(styled("odd ** and `", 13.0, p().muted, true).text, "odd ** and `");
    }
}

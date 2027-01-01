use super::*;
use eframe::egui::{pos2, vec2, CornerRadius, Galley, Rect, Shape};

const SOURCE: usize = 16 * 1024;
const BIGGEST: f64 = 1e300;
const COLORS: usize = 8;
const ROWS: usize = 60;
const POINTS: usize = 400;
const WIDEST: f32 = 720.0;
const PLOT: f32 = 180.0;
const GAP: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Bar,
    Split,
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Count,
    Time,
    Bytes,
}

#[derive(Debug, PartialEq)]
struct Row {
    label: String,
    detail: String,
    shown: Vec<String>,
    values: Vec<Option<f64>>,
}

#[derive(Debug, PartialEq)]
pub(super) struct Chart {
    title: String,
    note: String,
    form: Form,
    unit: Unit,
    series: Vec<String>,
    rows: Vec<Row>,
}

fn unit_of(word: &str) -> Option<(f64, Unit)> {
    Some(match word {
        "k" | "K" => (1e3, Unit::Count),
        "M" => (1e6, Unit::Count),
        "B" => (1e9, Unit::Count),
        "T" => (1e12, Unit::Count),
        "KB" | "kB" | "KiB" => (1e3, Unit::Bytes),
        "MB" | "MiB" => (1e6, Unit::Bytes),
        "GB" | "GiB" => (1e9, Unit::Bytes),
        "TB" | "TiB" => (1e12, Unit::Bytes),
        "ms" => (1e-3, Unit::Time),
        "s" | "sec" | "secs" | "second" | "seconds" => (1.0, Unit::Time),
        "m" | "min" | "mins" | "minute" | "minutes" => (60.0, Unit::Time),
        "h" | "hr" | "hrs" | "hour" | "hours" => (3600.0, Unit::Time),
        "d" | "day" | "days" => (86400.0, Unit::Time),
        _ => return None,
    })
}

fn number(text: &str) -> Option<(f64, Unit)> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let (before, mut rest) = text.split_at(start);
    let point = before.ends_with('.');
    let sign = before.trim_end_matches(['$', '€', '£', '¥', '.', ' ']);
    let negative = sign.ends_with(['-', '−']);
    let (mut total, mut unit, mut first) = (0.0, Unit::Count, true);
    while rest.starts_with(|c: char| c.is_ascii_digit()) {
        let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',').unwrap_or(rest.len());
        let digits = rest[..end].trim_end_matches(['.', ',']);
        let whole = digits.split('.').next().unwrap_or(digits);
        let mut groups = whole.split(',');
        let lead = groups.next().unwrap_or_default();
        if lead.is_empty() || (whole.contains(',') && lead.len() > 3) || groups.any(|group| group.len() != 3) {
            return None;
        }
        let plain = digits.replace(',', "");
        let value: f64 = if point && first { format!(".{plain}") } else { plain }.parse().ok()?;
        rest = rest[digits.len()..].trim_start();
        let word = &rest[..rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len())];
        let (times, kind) = unit_of(word).unwrap_or((1.0, Unit::Count));
        if !first && (kind != Unit::Time || unit != Unit::Time) {
            return None;
        }
        total += value * times;
        unit = kind;
        first = false;
        if kind != Unit::Time {
            break;
        }
        rest = rest[word.len()..].trim_start();
    }
    if rest.contains(|c: char| c.is_ascii_digit()) || total > BIGGEST {
        return None;
    }
    Some((if negative { -total } else { total }, unit))
}

fn words(text: &str) -> String {
    text.replace("**", "").replace('`', "").trim().to_owned()
}

fn split_row(line: &str) -> Option<(&str, &str)> {
    let at = line.rfind(':')?;
    let (label, value) = (&line[..at], &line[at + 1..]);
    let clock = label.ends_with(|c: char| c.is_ascii_digit()) && value.starts_with(|c: char| c.is_ascii_digit());
    (!clock && !label.trim().is_empty() && !value.trim().is_empty()).then(|| (label.trim(), value.trim()))
}

fn cells(text: &str, count: usize) -> Option<Vec<&str>> {
    if count < 2 {
        return Some(vec![text]);
    }
    [", ", ","].into_iter().map(|mark| text.split(mark).map(str::trim).collect::<Vec<_>>()).find(|cells| cells.len() == count)
}

pub(super) fn parse(code: &str) -> Option<Chart> {
    if code.len() > SOURCE {
        return None;
    }
    let mut chart = Chart { title: String::new(), note: String::new(), form: Form::Bar, unit: Unit::Count, series: Vec::new(), rows: Vec::new() };
    let mut unit = None;
    for line in code.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let line = line.strip_prefix("- ").unwrap_or(line);
        if chart.rows.is_empty() && let Some((key, value)) = line.split_once(':') {
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "title" => {
                    chart.title = words(value);
                    continue;
                }
                "note" => {
                    chart.note = words(value);
                    continue;
                }
                "series" => {
                    chart.series = value.split(',').map(words).filter(|name| !name.is_empty()).collect();
                    continue;
                }
                "type" => {
                    chart.form = match value.to_ascii_lowercase().as_str() {
                        "bar" | "bars" => Form::Bar,
                        "split" | "stacked" | "pie" | "donut" => Form::Split,
                        "line" | "lines" | "area" => Form::Line,
                        _ => return None,
                    };
                    continue;
                }
                _ => {}
            }
        }
        let (line, detail) = line.split_once(" | ").unwrap_or((line, ""));
        let (label, value) = split_row(line)?;
        let shown: Vec<String> = cells(value, chart.series.len())?.into_iter().map(words).collect();
        let mut values = Vec::new();
        for text in &shown {
            let Some((value, kind)) = number(text) else {
                if text.contains(|c: char| c.is_ascii_digit()) {
                    return None;
                }
                values.push(None);
                continue;
            };
            if *unit.get_or_insert(kind) != kind {
                return None;
            }
            values.push(Some(value));
        }
        chart.rows.push(Row { label: words(label), detail: words(detail), shown, values });
    }
    chart.unit = unit?;
    let most = if chart.form == Form::Line { POINTS } else { ROWS };
    if chart.rows.len() > most || chart.series.len() > COLORS {
        return None;
    }
    if chart.form == Form::Split {
        let parts: Option<Vec<f64>> = chart.rows.iter().map(|row| row.values[0].filter(|value| *value >= 0.0)).collect();
        if chart.series.len() > 1 || parts?.iter().sum::<f64>() <= 0.0 {
            return None;
        }
        if chart.rows.len() > COLORS {
            chart.form = Form::Bar;
        }
    }
    Some(chart)
}

fn range(chart: &Chart) -> (f64, f64) {
    chart.rows.iter().flat_map(|row| row.values.iter().flatten()).fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), &value| (low.min(value), high.max(value)))
}

fn axis(low: f64, high: f64) -> (f64, f64, f64) {
    let low = if low >= 0.0 && low <= high * 0.6 { 0.0 } else { low };
    let high = if high <= 0.0 && high >= low * 0.6 { 0.0 } else { high };
    let span = if high > low { high - low } else { high.abs().max(1.0) };
    let rough = (span / 3.0).max(1.0 / BIGGEST);
    let size = 10f64.powf(rough.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().map(|n| n * size).find(|step| *step >= rough * 0.999).unwrap_or(rough);
    let bottom = (low / step + 1e-9).floor() * step;
    let top = ((high / step - 1e-9).ceil() * step).max(bottom + step);
    (bottom, top, step)
}

fn short(value: f64, step: f64, unit: Unit, like: &str) -> String {
    let scales: &[(f64, &str)] = match unit {
        Unit::Count => &[(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "k")],
        Unit::Bytes => &[(1e12, " TB"), (1e9, " GB"), (1e6, " MB"), (1e3, " KB")],
        Unit::Time => &[(3600.0, " h"), (60.0, " min"), (1.0, " s"), (1e-3, " ms")],
    };
    let (scale, mark) = scales.iter().copied().find(|(scale, _)| value.abs() >= *scale * 0.999).unwrap_or((1.0, ""));
    let places = (0..4).find(|places| {
        let fine = step / scale * 10f64.powi(*places);
        (fine - fine.round()).abs() < 1e-6
    }).unwrap_or(4) as usize;
    let digits = format!("{:.places$}", value.abs() / scale);
    let digits = if digits.contains('.') { digits.trim_end_matches('0').trim_end_matches('.') } else { &digits };
    let money = like.chars().find(|c| "$€£¥".contains(*c)).map(String::from).unwrap_or_default();
    let percent = if like.ends_with('%') { "%" } else { "" };
    format!("{}{money}{digits}{mark}{percent}", if value < 0.0 { "−" } else { "" })
}

fn line_of(ui: &Ui, text: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

fn hue(at: usize) -> Color32 {
    crate::theme::chart_hues(crate::theme::is_light())[at % COLORS]
}

fn swatch(ui: &Ui, center: egui::Pos2, at: usize) {
    ui.painter().rect_filled(Rect::from_center_size(center, vec2(10.0, 10.0)), 3, hue(at));
}

fn legend(ui: &mut Ui, series: &[String]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        for (at, name) in series.iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
            swatch(ui, rect.center(), at);
            ui.label(RichText::new(name).size(13.0).color(p().muted));
            ui.add_space(10.0);
        }
    });
    ui.add_space(6.0);
}

fn bars(ui: &mut Ui, chart: &Chart, width: f32) {
    let each = chart.series.len().max(1);
    let widest = |texts: &mut dyn Iterator<Item = &String>, font: egui::FontId| {
        texts.map(|text| ui.painter().layout_no_wrap(text.clone(), font.clone(), p().text).size().x).fold(0.0, f32::max)
    };
    let label_w = widest(&mut chart.rows.iter().map(|row| &row.label), reading(14.0)).min(width * 0.38).ceil();
    let value_w = widest(&mut chart.rows.iter().flat_map(|row| &row.shown), strong(13.5)).min(width * 0.3).ceil();
    let room = width - label_w - value_w - 24.0;
    let above = room < 110.0;
    let (left, track) = if above { (0.0, width) } else { (label_w + 12.0, room) };
    let (low, high) = range(chart);
    let (low, high) = (low.min(0.0), high.max(0.0));
    let long = |value: f64| if high > low { (value / (high - low)) as f32 * track } else { 0.0 };
    let zero = left - long(low);
    let thick = if each > 1 { 12.0 } else { 16.0 };
    for row in &chart.rows {
        let label = line_of(ui, &row.label, reading(14.0), p().text, if above { width - value_w - 12.0 } else { label_w });
        let detail = (!row.detail.is_empty()).then(|| ui.painter().layout(row.detail.clone(), reading(12.5), p().muted, width - left));
        let pitch = if above && each == 1 { 20.0 } else { 20.0 + if each > 1 { 0.0 } else { 6.0 } };
        let head = if above { 20.0 } else { 0.0 };
        let body = head + each as f32 * pitch;
        let height = body + detail.as_ref().map_or(0.0, |text| text.size().y + 4.0) + if each > 1 || above { 8.0 } else { 0.0 };
        let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let painter = ui.painter();
        let middle = if above { rect.top() + 10.0 } else { rect.top() + body * 0.5 };
        painter.galley(pos2(rect.left(), middle - label.size().y * 0.5), label.clone(), p().text);
        for (at, value) in row.values.iter().enumerate() {
            let y = rect.top() + head + (at as f32 + 0.5) * pitch;
            let end = zero + long(value.unwrap_or(0.0));
            if value.is_some_and(|value| value != 0.0) {
                let (from, to) = if end >= zero { (zero, end.max(zero + 2.0)) } else { (end.min(zero - 2.0), zero) };
                let bar = Rect::from_min_max(pos2(rect.left() + from, y - thick * 0.5), pos2(rect.left() + to, y + thick * 0.5));
                let round = if end >= zero { CornerRadius { ne: 4, se: 4, ..CornerRadius::ZERO } } else { CornerRadius { nw: 4, sw: 4, ..CornerRadius::ZERO } };
                painter.rect_filled(bar, round, hue(at));
            }
            let value = line_of(ui, &row.shown[at], strong(13.5), p().text, value_w);
            let y = if above && each == 1 { middle } else { y };
            if !above || each == 1 {
                painter.galley(pos2(rect.right() - value.size().x, y - value.size().y * 0.5), value, p().text);
            }
        }
        if low < 0.0 {
            painter.vline(rect.left() + zero, egui::Rangef::new(rect.top() + head, rect.top() + body), Stroke::new(1.0, p().line));
        }
        if let Some(detail) = detail {
            painter.galley(pos2(rect.left() + left, rect.top() + body + 1.0), detail, p().muted);
        }
        if label.elided || each > 1 || above {
            resp.on_hover_ui_at_pointer(|ui| numbers(ui, chart, row));
        }
    }
}

fn numbers(ui: &mut Ui, chart: &Chart, row: &Row) {
    ui.set_max_width(320.0);
    ui.label(RichText::new(&row.label).size(13.0).color(p().muted));
    for (at, text) in row.shown.iter().enumerate() {
        ui.horizontal(|ui| {
            if let Some(name) = chart.series.get(at) {
                let (rect, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
                swatch(ui, rect.center(), at);
                ui.label(RichText::new(name).size(13.0).color(p().muted));
            }
            ui.label(RichText::new(text).font(strong(13.5)).color(p().text));
        });
    }
}

fn split(ui: &mut Ui, chart: &Chart, width: f32) {
    let values: Vec<f64> = chart.rows.iter().map(|row| row.values[0].unwrap_or(0.0)).collect();
    let total: f64 = values.iter().sum();
    let filled = values.iter().filter(|value| **value > 0.0).count();
    let room = width - GAP * (filled - 1) as f32;
    let wide: Vec<f32> = values.iter().map(|value| if *value > 0.0 { ((*value / total) as f32 * room).max(3.0) } else { 0.0 }).collect();
    let shrink = room / wide.iter().sum::<f32>();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let mut x = rect.left();
    let last = values.iter().rposition(|value| *value > 0.0).unwrap_or(0);
    for (at, size) in wide.iter().enumerate().filter(|(_, size)| **size > 0.0) {
        let part = Rect::from_min_size(pos2(x, rect.top()), vec2(size * shrink, rect.height()));
        let (left, right) = (if x == rect.left() { 6 } else { 0 }, if at == last { 6 } else { 0 });
        ui.painter().rect_filled(part, CornerRadius { nw: left, sw: left, ne: right, se: right }, hue(at));
        x = part.right() + GAP;
        let share = values[at] / total * 100.0;
        let text = format!("{}: {} · {share:.0}% of all", chart.rows[at].label, chart.rows[at].shown[0]);
        ui.interact(part, ui.id().with(("part", at)), Sense::hover()).on_hover_text_at_pointer(text);
    }
    ui.add_space(6.0);
    for (at, row) in chart.rows.iter().enumerate() {
        let value = line_of(ui, &row.shown[0], strong(14.0), p().text, width * 0.4);
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = (width - value.size().x - 20.0 - 16.0).max(40.0);
        job.append(&row.label, 0.0, egui::TextFormat::simple(reading(14.0), p().text));
        if !row.detail.is_empty() {
            job.append(&format!(" · {}", row.detail), 0.0, egui::TextFormat::simple(reading(14.0), p().muted));
        }
        let label = ui.painter().layout_job(job);
        let (rect, _) = ui.allocate_exact_size(vec2(width, label.size().y + 14.0), Sense::hover());
        let line = label.rows.first().map_or(18.0, |row| row.height());
        let middle = rect.top() + 7.0 + line * 0.5;
        swatch(ui, pos2(rect.left() + 5.0, middle), at);
        ui.painter().galley(pos2(rect.left() + 20.0, rect.top() + 7.0), label, p().text);
        ui.painter().galley(pos2(rect.right() - value.size().x, middle - value.size().y * 0.5), value, p().text);
        if at + 1 < chart.rows.len() {
            ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p().line));
        }
    }
}

fn lines(ui: &mut Ui, chart: &Chart, width: f32) {
    let (low, high) = range(chart);
    let (bottom, top, step) = axis(low, high);
    let like = chart.rows.iter().flat_map(|row| &row.shown).find(|text| number(text).is_some()).map_or("", String::as_str);
    let ticks: Vec<f64> = (0..=((top - bottom) / step).round() as usize).map(|n| bottom + n as f64 * step).collect();
    let marks: Vec<Arc<Galley>> = ticks.iter().map(|tick| line_of(ui, &short(*tick, step, chart.unit, like), reading(12.0), p().faint, 90.0)).collect();
    let gutter = marks.iter().map(|mark| mark.size().x).fold(0.0, f32::max).ceil() + 10.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, PLOT + 24.0), Sense::hover());
    let plot = Rect::from_min_max(pos2(rect.left() + gutter, rect.top() + 8.0), pos2(rect.right() - 6.0, rect.top() + PLOT));
    let painter = ui.painter();
    let y = |value: f64| plot.bottom() - ((value - bottom) / (top - bottom)) as f32 * plot.height();
    let count = chart.rows.len();
    let gap = plot.width() / count.saturating_sub(1).max(1) as f32;
    let x = |at: usize| if count == 1 { plot.center().x } else { plot.left() + at as f32 * gap };
    for (tick, mark) in ticks.iter().zip(marks) {
        painter.hline(plot.left()..=rect.right(), y(*tick), Stroke::new(1.0, p().line));
        painter.galley(pos2(plot.left() - 10.0 - mark.size().x, y(*tick) - mark.size().y * 0.5), mark, p().faint);
    }
    let names: Vec<Arc<Galley>> = chart.rows.iter().map(|row| line_of(ui, &row.label, reading(12.0), p().faint, 120.0)).collect();
    let widest = names.iter().map(|name| name.size().x).fold(0.0, f32::max) + 16.0;
    let every = ((widest / gap).ceil() as usize).max(1);
    let mut free = f32::NEG_INFINITY;
    for (at, name) in names.into_iter().enumerate().filter(|(at, _)| at % every == 0) {
        let half = name.size().x * 0.5;
        let left = (x(at) - half).clamp(rect.left(), (rect.right() - name.size().x).max(rect.left()));
        if left < free {
            continue;
        }
        free = left + name.size().x + 12.0;
        painter.galley(pos2(left, plot.bottom() + 7.0), name, p().faint);
    }
    let near = resp.hover_pos().map(|at| (((at.x - plot.left()) / gap).round().max(0.0) as usize).min(count - 1));
    if let Some(at) = near {
        painter.vline(x(at), plot.y_range(), Stroke::new(1.0, p().faint));
    }
    for series in 0..chart.series.len().max(1) {
        let points: Vec<Option<egui::Pos2>> = chart.rows.iter().enumerate().map(|(at, row)| row.values[series].map(|value| pos2(x(at), y(value)))).collect();
        for run in points.split(Option::is_none).filter(|run| !run.is_empty()) {
            let run: Vec<egui::Pos2> = run.iter().flatten().copied().collect();
            if let [only] = run.as_slice() {
                painter.circle_filled(*only, 4.0, hue(series));
            } else {
                painter.add(Shape::line(run, Stroke::new(2.0, hue(series))));
            }
        }
        if let Some(point) = near.and_then(|at| points[at]) {
            painter.circle(point, 5.0, hue(series), Stroke::new(2.0, p().page));
        }
    }
    if let Some(at) = near {
        resp.on_hover_ui_at_pointer(|ui| numbers(ui, chart, &chart.rows[at]));
    }
}

fn spoken(chart: &Chart) -> String {
    let rows = chart.rows.iter().map(|row| format!("{}: {}", row.label, row.shown.join(", ")));
    [chart.title.clone(), chart.series.join(", ")].into_iter().filter(|text| !text.is_empty()).chain(rows).collect::<Vec<_>>().join("; ")
}

pub(super) fn show(ui: &mut Ui, chart: &Chart, code: &str, id: egui::Id) {
    let width = ui.available_width().min(WIDEST);
    let shown = ui.scope(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        if !chart.title.is_empty() || !chart.note.is_empty() {
            ui.allocate_ui(vec2(width - 34.0, 0.0), |ui| {
                if !chart.title.is_empty() {
                    ui.label(RichText::new(&chart.title).font(strong(15.0)).color(p().text));
                }
                if !chart.note.is_empty() {
                    ui.add_space(2.0);
                    ui.label(RichText::new(&chart.note).size(13.0).color(p().muted));
                }
            });
            ui.add_space(10.0);
        }
        if chart.series.len() > 1 {
            legend(ui, &chart.series);
        }
        match chart.form {
            Form::Bar => bars(ui, chart, width),
            Form::Split => split(ui, chart, width),
            Form::Line => lines(ui, chart, width),
        }
    }).response;
    shown.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, spoken(chart)));
    if !chart.title.is_empty() {
        super::thread::copy_button(ui, code.trim_end(), shown.rect, "Copy chart numbers", id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_as_people_write_them() {
        for (text, value, unit) in [
            ("18k", 18e3, Unit::Count), ("about 29k tokens", 29e3, Unit::Count), ("$0.0076", 0.0076, Unit::Count), ("$1,920", 1920.0, Unit::Count),
            ("46%", 46.0, Unit::Count), ("-12%", -12.0, Unit::Count), ("−$4.50", -4.5, Unit::Count), ("1.2M", 1.2e6, Unit::Count),
            ("110.5 MB", 110.5e6, Unit::Bytes), ("616 ms", 0.616, Unit::Time), ("1h 20m", 4800.0, Unit::Time), ("19.2 s", 19.2, Unit::Time),
            ("$.50", 0.5, Unit::Count), ("3 requests", 3.0, Unit::Count),
        ] {
            let (got, kind) = number(text).unwrap_or_else(|| panic!("{text} was not read"));
            assert!((got - value).abs() < 1e-9 * value.abs().max(1.0), "{text} read as {got}");
            assert_eq!(kind, unit, "{text}");
        }
        for text in ["n/a", "", "1/2", "10-20", "2026-01-01", "1e5", "1,5", "12 of 40", "v1.2.3", "1234,567"] {
            assert_eq!(number(text), None, "{text}");
        }
        assert_eq!(number(&format!("17{}", "0".repeat(307))), None, "too big to draw");
    }

    #[test]
    fn a_chart_is_read_from_its_lines() {
        let chart = parse("title: New chat: 70k\nnote: Tokens before you type\ntype: split\n\n- **Connectors**: 29k | names of `500` tools\nClaude Code: 18k\n").unwrap();
        assert_eq!((chart.title.as_str(), chart.form, chart.rows.len()), ("New chat: 70k", Form::Split, 2));
        assert_eq!((chart.rows[0].label.as_str(), chart.rows[0].detail.as_str(), chart.rows[0].values[0]), ("Connectors", "names of 500 tools", Some(29e3)));
        let chart = parse("type: line\nseries: Leo, T3\nMon: 1,200, 3\nTue: 4, n/a").unwrap();
        assert_eq!(chart.rows[0].values, [Some(1200.0), Some(3.0)]);
        assert_eq!(chart.rows[1].values, [Some(4.0), None]);
        assert!(parse("src: main.rs: 12").is_some_and(|chart| chart.rows[0].label == "src: main.rs"));
    }

    #[test]
    fn a_chart_that_would_mislead_stays_as_text() {
        let many = (0..ROWS + 1).map(|n| format!("row {n}: 1\n")).collect::<String>();
        for code in ["", "title: Nothing", "Start: 12:30", "a: 5 MB\nb: 3 s", "a: 1, 2", "type: split\na: -1\nb: 2", "type: split\na: 0", "type: split\na: n/a\nb: 1",
            "type: radar\na: 1", "series: A, B\na: 1", "just words", "a: 10-20", &many] {
            assert_eq!(parse(code), None, "{code}");
        }
        let nine = format!("type: split\n{}", &(0..9).map(|n| format!("row {n}: 1\n")).collect::<String>());
        assert_eq!(parse(&nine).unwrap().form, Form::Bar);
    }

    #[test]
    fn the_phone_reads_a_chart_the_same_way() {
        let script = include_str!("../remote/app.js");
        let start = script.find("const CHART_UNITS").unwrap();
        let end = script[start..].find("\nfunction chartAxis(").unwrap() + start;
        let runtime = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime).unwrap();
        let many = (0..ROWS + 1).map(|n| format!("row {n}: 1\n")).collect::<String>();
        let nine = format!("type: split\n{}", (0..9).map(|n| format!("row {n}: 1\n")).collect::<String>());
        for code in ["title: New chat: 70k\ntype: split\n- **Connectors**: 29k | `500` tools\nClaude Code: 18k", "type: line\nseries: Leo, T3\nMon: 1,200, 3\nTue: 4, n/a", "a: 5,6",
            "Type: Pie\na: about 3 MB\nb: 1.5 GB", "a: 1h 20m\nb: 616 ms", "a: −$4.50\nb: $.50", "src: main.rs: 12\nnote: 4", "a: 1,5", "a: 1234,567", "a: 1e5", "a: 10-20",
            "Start: 12:30", "a: 5 MB\nb: 3 s", "a: 1, 2", "type: split\na: -1\nb: 2", "type: split\na: 0", "type: split\na: n/a\nb: 1", "type: radar\na: 1", "series: A, B\na: 1",
            "just words", "", "title: Nothing", "a: 3 requests", "a: constructor\nb: 1 toString", "type: constructor\na: 1", &many, &nine] {
            let ours = parse(code).map(|chart| {
                let rows: Vec<String> = chart.rows.iter().map(|row| {
                    let values: Vec<String> = row.values.iter().map(|value| value.map_or("none".into(), |value| format!("{value:.4}"))).collect();
                    format!("{}|{}|{}|{}", row.label, row.detail, row.shown.join(";"), values.join(";"))
                }).collect();
                format!("{}|{}|{}|{}\n{}", chart.title, chart.note, format!("{:?}", chart.form).to_lowercase(), chart.series.join(";"), rows.join("\n"))
            }).unwrap_or_default();
            let call = format!(r#"(() => {{ const c = parseChart({}); return c ? [[c.title, c.note, c.type, c.series.join(";")].join("|"), ...c.rows.map((r) =>
                [r.label, r.detail, r.shown.join(";"), r.values.map((v) => v === null ? "none" : v.toFixed(4)).join(";")].join("|"))].join("\n") : ""; }})()"#, serde_json::to_string(code).unwrap());
            let theirs = context.with(|ctx| ctx.eval::<String, _>(format!("(() => {{ {}\nreturn {call}; }})()", &script[start..end])).unwrap());
            assert_eq!(ours, theirs, "{code}");
        }
    }

    #[test]
    fn the_axis_has_round_steps_around_the_data() {
        for (low, high) in [(3.0, 97.0), (880.0, 1000.0), (-40.0, 20.0), (5.0, 5.0), (0.0, 0.0), (0.0021, 0.0076), (-9.0, -1.0), (1e9, 7.3e9)] {
            let (bottom, top, step) = axis(low, high);
            let lines = (top - bottom) / step;
            assert!(bottom <= low + 1e-9 && top >= high - 1e-9 && (1.0..=5.01).contains(&lines), "{low}..{high}: {bottom}..{top} by {step}");
        }
        assert_eq!(short(2500.0, 2500.0, Unit::Count, "$9k"), "$2.5k");
        assert_eq!(short(0.0, 20.0, Unit::Count, "4%"), "0%");
        assert_eq!(short(90.0, 30.0, Unit::Time, "2 min"), "1.5 min");
    }

    #[test]
    fn huge_and_tiny_numbers_keep_their_shape() {
        let (huge, tiny) = ("0".repeat(299), "0".repeat(322));
        for (low, high) in [(-1e300, 1e300), (0.0, 1e300), (0.0, 5e-324)] {
            let (bottom, top, step) = axis(low, high);
            assert!(step > 0.0 && top > bottom && ((top - bottom) / step) < 6.0, "{low}..{high}: {bottom}..{top} by {step}");
        }
        for code in [format!("a: 9{huge}\nb: -9{huge}\nc: 45{}", &huge[1..]), format!("a: 0.{tiny}5\nb: -0.{tiny}5")] {
            for form in ["bar", "line"] {
                let chart = parse(&format!("type: {form}\n{code}")).unwrap();
                let ctx = egui::Context::default();
                crate::theme::install(&ctx);
                let output = ctx.run_ui(Default::default(), |ui| show(ui, &chart, &code, egui::Id::new("chart")));
                let bars: Vec<Rect> = output.shapes.iter().filter_map(|shape| match &shape.shape {
                    Shape::Rect(bar) if bar.fill == hue(0) => Some(bar.rect),
                    _ => None,
                }).collect();
                assert_eq!(bars.len(), if form == "bar" { chart.rows.len() } else { 0 });
                assert!(bars.iter().all(|bar| bar.is_finite() && bar.width() <= WIDEST), "{bars:?}");
                if let [all, _, half] = bars.as_slice() {
                    assert!((half.width() * 2.0 - all.width()).abs() < 1.0, "{bars:?}");
                }
            }
        }
    }

    #[test]
    fn every_form_draws_inside_its_width_at_any_size() {
        let charts = [
            "title: Bars\nA long label that does not fit anywhere near this: 12\nb: 3 | with a detail that wraps over several lines\nc: n/a\nd: 0",
            "type: split\nseries: One\na: 1\nb: 1000000\nc: 0", "type: line\nonly: 5", "type: line\nseries: A, B\na: 1, 2\nb: 3, n/a\nc: 2, 9",
            "series: Before, After\na: 5, -3\nb: 2, 9",
        ];
        for width in [140.0, 200.0, 360.0, 1200.0] {
            for code in charts {
                let ctx = egui::Context::default();
                crate::theme::install(&ctx);
                let chart = parse(code).unwrap();
                let _ = ctx.run_ui(Default::default(), |ui| {
                    ui.scope(|ui| {
                        ui.set_max_width(width);
                        show(ui, &chart, code, egui::Id::new("chart"));
                        assert!(ui.min_rect().width() <= width + 1.0, "{code} took {} of {width}", ui.min_rect().width());
                    });
                });
            }
        }
    }
}

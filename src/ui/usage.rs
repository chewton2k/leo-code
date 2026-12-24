use super::*;
use crate::machine::{EVERY, Sample};

const RING_PIXELS: usize = 24;
const SMALL: f32 = 12.0;
const TEXT: f32 = 13.0;
const MAX_COLUMNS: i64 = 48;
const RANGES: [(u32, &str); 4] = [(1, "1 min"), (5, "5 min"), (10, "10 min"), (30, "30 min")];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Metric {
    Cpu,
    Memory,
    Disk,
}

impl Metric {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Memory => "Memory",
            Self::Disk => "Disk",
        }
    }

    fn of(self, sample: &Sample) -> f32 {
        match self {
            Self::Cpu => sample.cpu,
            Self::Memory => sample.memory,
            Self::Disk => sample.disk,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Chart {
    pub open: Option<Metric>,
    minutes: u32,
}

impl Default for Chart {
    fn default() -> Self {
        Self { open: None, minutes: 5 }
    }
}

impl Chart {
    pub(super) fn toggle(&mut self, metric: Metric) {
        self.open = (self.open != Some(metric)).then_some(metric);
    }
}

fn lit_pixels(percent: f64) -> usize {
    (percent.clamp(0.0, 100.0) / 100.0 * RING_PIXELS as f64).round() as usize
}

pub(super) fn gauge(ui: &mut Ui, width: f32, metric: Metric, percent: f64, detail: &str, hint: &str, open: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 76.0), Sense::click());
    let title = metric.title();
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, format!("{title} {percent:.0}%. {hint}")));
    if open || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 10, if open { p().tint } else { p().wash });
    }
    let centre = egui::pos2(rect.center().x, rect.top() + 24.0);
    let lit = lit_pixels(percent);
    let color = usage_color(percent, p().link);
    for pixel in 0..RING_PIXELS {
        let angle = pixel as f32 / RING_PIXELS as f32 * std::f32::consts::TAU;
        let at = centre + egui::vec2(angle.sin(), -angle.cos()) * 19.0;
        ui.painter().rect_filled(egui::Rect::from_center_size(at, egui::Vec2::splat(4.0)), 0, if pixel < lit { color } else { p().line });
    }
    ui.painter().text(centre, egui::Align2::CENTER_CENTER, format!("{percent:.0}%"), medium(SMALL), p().text);
    ui.painter().text(egui::pos2(centre.x, rect.top() + 54.0), egui::Align2::CENTER_CENTER, title, medium(SMALL), if open { p().text } else { p().muted });
    ui.painter().text(egui::pos2(centre.x, rect.top() + 68.0), egui::Align2::CENTER_CENTER, detail, mono(SMALL), p().faint);
    response.on_hover_text(format!("{hint}\nClick for a graph over time"))
}

fn span(samples: &[Sample], now: i64, minutes: u32) -> i64 {
    let every = EVERY.as_secs() as i64;
    let recorded = samples.first().map_or(0, |first| now - first.at + every);
    recorded.clamp(every, i64::from(minutes) * 60)
}

fn buckets(samples: &[Sample], metric: Metric, now: i64, span: i64) -> Vec<Option<f32>> {
    let columns = (span / EVERY.as_secs() as i64).clamp(1, MAX_COLUMNS);
    let mut sums = vec![(0.0_f32, 0_u32); columns as usize];
    for sample in samples {
        let age = now - sample.at;
        if (0..span).contains(&age) {
            let column = ((span - 1 - age) * columns / span) as usize;
            sums[column].0 += metric.of(sample);
            sums[column].1 += 1;
        }
    }
    let mut values: Vec<_> = sums.into_iter().map(|(sum, count)| (count > 0).then_some(sum / count as f32)).collect();
    for i in 1..values.len().saturating_sub(1) {
        if values[i].is_none() && values[i + 1].is_some() {
            values[i] = values[i - 1];
        }
    }
    values
}

fn ago(seconds: i64) -> String {
    match (seconds / 60, seconds % 60) {
        (0, 0) => "now".into(),
        (0, s) => format!("{s} s ago"),
        (m, 0) => format!("{m} min ago"),
        (m, s) => format!("{m} min {s} s ago"),
    }
}

pub(super) fn graph(ui: &mut Ui, chart: &mut Chart, samples: &[Sample], now: i64) {
    let Some(metric) = chart.open else { return };
    ui.add_space(4.0);
    Frame::new().fill(p().page).corner_radius(12).inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let span = span(samples, now, chart.minutes);
        let columns = buckets(samples, metric, now, span);
        let latest = columns.iter().rev().find_map(|value| *value);
        let peak = columns.iter().flatten().copied().reduce(f32::max);
        let shown = latest.map_or_else(|| "–".into(), |value| format!("{value:.0}%"));
        let color = latest.map_or(p().faint, |value| usage_color(f64::from(value), p().link));
        ui.horizontal(|ui| {
            ui.label(RichText::new(metric.title()).font(medium(TEXT)).color(p().text));
            if let Some(peak) = peak {
                ui.label(RichText::new(format!("Highest {peak:.0}%")).size(SMALL).color(p().muted));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(&shown).font(medium(18.0)).color(color)));
        });
        plot(ui, metric, &columns, span);
        ui.horizontal(|ui| {
            ui.label(RichText::new(ago(span)).size(SMALL).color(p().faint));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new("now").size(SMALL).color(p().faint)));
        });
        ranges(ui, chart);
    });
}

fn plot(ui: &mut Ui, metric: Metric, columns: &[Option<f32>], span: i64) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 72.0), Sense::hover());
    let title = metric.title();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{title} over the last {}", ago(span))));
    let area = egui::Rect::from_min_max(rect.min + egui::vec2(4.0, 8.0), rect.max - egui::vec2(38.0, 8.0));
    let count = columns.len();
    let place = |column: usize, percent: f32| {
        let along = if count < 2 { 1.0 } else { column as f32 / (count - 1) as f32 };
        egui::pos2(area.left() + area.width() * along, area.bottom() - area.height() * percent.clamp(0.0, 100.0) / 100.0)
    };
    for percent in [0.0, 50.0, 100.0] {
        let level = place(0, percent).y;
        ui.painter().hline(rect.left()..=area.right() + 4.0, level, Stroke::new(1.0, p().line));
        ui.painter().text(egui::pos2(rect.right(), level), egui::Align2::RIGHT_CENTER, format!("{percent:.0}%"), medium(SMALL), p().faint);
    }
    let Some(latest) = columns.iter().rev().find_map(|value| *value) else { return };
    let color = usage_color(f64::from(latest), p().link);
    let mut start = 0;
    for run in columns.split(Option::is_none) {
        let mut points: Vec<_> = run.iter().flatten().enumerate().map(|(i, percent)| place(start + i, *percent)).collect();
        start += run.len() + 1;
        if count == 1 && let Some(end) = points.first().copied() {
            points.insert(0, egui::pos2(area.left(), end.y));
        }
        let mut fill = egui::Mesh::default();
        for point in &points {
            fill.colored_vertex(*point, color.gamma_multiply(0.32));
            fill.colored_vertex(egui::pos2(point.x, area.bottom()), color.gamma_multiply(0.03));
        }
        for i in 0..points.len().saturating_sub(1) as u32 {
            fill.add_triangle(i * 2, i * 2 + 1, i * 2 + 2);
            fill.add_triangle(i * 2 + 1, i * 2 + 3, i * 2 + 2);
        }
        ui.painter().add(egui::Shape::mesh(fill));
        ui.painter().line(points, Stroke::new(2.0, color));
    }
    let marker = |at: egui::Pos2| {
        ui.painter().circle(at, 3.5, color, Stroke::new(1.5, p().page));
    };
    let hovered = response.hover_pos().and_then(|at| {
        let along = ((at.x - area.left()) / area.width()).clamp(0.0, 1.0);
        let column = (along * count.saturating_sub(1) as f32).round() as usize;
        columns.get(column).copied().flatten().map(|percent| (column, percent))
    });
    if let Some((column, percent)) = hovered {
        let at = place(column, percent);
        ui.painter().vline(at.x, rect.y_range(), Stroke::new(1.0, p().muted));
        marker(at);
        let seconds = span * (count - column - 1) as i64 / count as i64;
        response.on_hover_text_at_pointer(format!("{percent:.0}%, {}", ago(seconds)));
    } else if let Some(column) = columns.iter().rposition(Option::is_some) {
        marker(place(column, latest));
    }
}

fn ranges(ui: &mut Ui, chart: &mut Chart) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.spacing_mut().button_padding.x = 0.0;
        let width = (ui.available_width() - 6.0 * (RANGES.len() - 1) as f32) / RANGES.len() as f32;
        for (minutes, label) in RANGES {
            let selected = chart.minutes == minutes;
            let text = RichText::new(label).font(medium(SMALL)).color(if selected { p().page } else { p().text });
            let button = egui::Button::new(text).fill(if selected { p().link } else { p().tint }).corner_radius(8);
            let response = ui.add_sized([width, 24.0], button);
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label));
            if response.clicked() {
                chart.minutes = minutes;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(at: i64, cpu: f32) -> Sample {
        Sample { at, cpu, memory: 50.0, disk: 90.0 }
    }

    #[test]
    fn samples_are_averaged_into_the_chosen_range() {
        let samples = [at(100, 99.0), at(942, 10.0), at(943, 30.0), at(1000, 80.0)];
        let one = buckets(&samples, Metric::Cpu, 1000, span(&samples, 1000, 1));
        assert_eq!((one.len(), one[0], one[19]), (20, Some(20.0), Some(80.0)));
        assert_eq!(buckets(&samples, Metric::Memory, 1000, 1800).len(), 48);
    }

    #[test]
    fn a_short_recording_fills_the_whole_width() {
        let samples = [at(970, 1.0), at(973, 2.0), at(976, 3.0), at(980, 4.0), at(982, 5.0)];
        assert_eq!(span(&samples, 982, 5), 15);
        let columns = buckets(&samples, Metric::Cpu, 982, 15);
        assert_eq!(columns.len(), 5);
        assert!(columns[0].is_some() && columns[4].is_some());
        assert_eq!(span(&[], 982, 5), 3);
    }

    #[test]
    fn a_ring_lights_pixels_in_proportion_and_a_second_click_closes_the_graph() {
        assert_eq!([0.0, 50.0, 100.0, 140.0].map(lit_pixels), [0, RING_PIXELS / 2, RING_PIXELS, RING_PIXELS]);
        let mut chart = Chart::default();
        chart.toggle(Metric::Cpu);
        chart.toggle(Metric::Disk);
        assert_eq!(chart.open, Some(Metric::Disk));
        chart.toggle(Metric::Disk);
        assert_eq!(chart.open, None);
    }
}

use super::*;
use crate::machine::{EVERY, Sample};

const RING_PIXELS: usize = 24;
const SMALL: f32 = 12.0;
const RANGES: [(u32, &str); 4] = [(1, "1m"), (5, "5m"), (10, "10m"), (30, "30m")];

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
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 90.0), Sense::click());
    let title = metric.title();
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, format!("{title} {percent:.0}%. {hint}")));
    if open || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 10, if open { p().tint } else { p().wash });
    }
    let centre = egui::pos2(rect.center().x, rect.top() + 29.0);
    let lit = lit_pixels(percent);
    let color = usage_color(percent, p().link);
    for pixel in 0..RING_PIXELS {
        let angle = pixel as f32 / RING_PIXELS as f32 * std::f32::consts::TAU;
        let at = centre + egui::vec2(angle.sin(), -angle.cos()) * 22.0;
        ui.painter().rect_filled(egui::Rect::from_center_size(at, egui::Vec2::splat(4.5)), 0, if pixel < lit { color } else { p().line });
    }
    ui.painter().text(centre, egui::Align2::CENTER_CENTER, format!("{percent:.0}%"), medium(SMALL), p().text);
    ui.painter().text(egui::pos2(centre.x, rect.top() + 65.0), egui::Align2::CENTER_CENTER, title, medium(SMALL), if open { p().text } else { p().muted });
    ui.painter().text(egui::pos2(centre.x, rect.top() + 80.0), egui::Align2::CENTER_CENTER, detail, mono(SMALL), p().faint);
    response.on_hover_text(format!("{hint}\nClick for a graph over time"))
}

fn buckets(samples: &[Sample], metric: Metric, now: i64, minutes: u32) -> Vec<Option<f32>> {
    let span = i64::from(minutes) * 60;
    let columns = (span / EVERY.as_secs() as i64).min(48) as usize;
    let mut sums = vec![(0.0_f32, 0_u32); columns];
    for sample in samples {
        let age = now - sample.at;
        if (0..span).contains(&age) {
            let column = ((span - 1 - age) * columns as i64 / span) as usize;
            sums[column].0 += metric.of(sample);
            sums[column].1 += 1;
        }
    }
    sums.into_iter().map(|(sum, count)| (count > 0).then(|| sum / count as f32)).collect()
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
    const BLOCK: f32 = 3.0;
    const ROWS: f32 = 14.0;
    let Some(metric) = chart.open else { return };
    ui.add_space(6.0);
    segmented(ui, &mut chart.minutes, &RANGES, Some("Time range"));
    let columns = buckets(samples, metric, now, chart.minutes);
    let latest = columns.iter().rev().find_map(|value| *value);
    let peak = columns.iter().flatten().copied().reduce(f32::max);
    let summary = match (latest, peak) {
        (Some(latest), Some(peak)) => format!("{} {latest:.0}% · peak {peak:.0}%", metric.title()),
        _ => format!("{}: no readings yet", metric.title()),
    };
    ui.label(RichText::new(&summary).size(SMALL).color(p().muted));
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), BLOCK * ROWS), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{summary}, last {} minutes", chart.minutes)));
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
    let step = rect.width() / columns.len() as f32;
    for (column, value) in columns.iter().enumerate() {
        let blocks = value.map_or(1.0, |percent| (percent / 100.0 * ROWS).ceil().clamp(1.0, ROWS));
        let color = value.map_or(p().line, |percent| usage_color(f64::from(percent), p().link));
        let left = rect.left() + column as f32 * step;
        for block in 0..blocks as usize {
            let bottom = rect.bottom() - block as f32 * BLOCK;
            let pixel = egui::Rect::from_min_max(egui::pos2(left, bottom - BLOCK + 1.0), egui::pos2(left + step - 1.5, bottom));
            ui.painter().rect_filled(pixel, 0, color);
        }
    }
    let hovered = response.hover_pos().and_then(|at| {
        let column = ((at.x - rect.left()) / step) as usize;
        let seconds = i64::from(chart.minutes) * 60 * (columns.len().checked_sub(column + 1)?) as i64 / columns.len() as i64;
        columns.get(column).copied().flatten().map(|percent| format!("{percent:.0}%, {}", ago(seconds)))
    });
    if let Some(text) = hovered {
        response.on_hover_text_at_pointer(text);
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} min ago", chart.minutes)).size(SMALL).color(p().faint));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new("now").size(SMALL).color(p().faint)));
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
        let one = buckets(&samples, Metric::Cpu, 1000, 1);
        assert_eq!((one.len(), one[0], one[19]), (20, Some(20.0), Some(80.0)));
        assert_eq!(one.iter().flatten().count(), 2);
        assert_eq!(buckets(&samples, Metric::Memory, 1000, 30).len(), 48);
        assert_eq!(buckets(&samples, Metric::Cpu, 1000, 30).iter().flatten().count(), 3);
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

use super::*;
use crate::usage_log::{Cost, Row, Tokens, cache_savings, cost};
use egui::{Align2, FontId, Pos2, Rect, Shape, pos2, vec2};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const HISTORY_DAYS: i64 = 90;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Range {
    Day,
    Week,
    #[default]
    Month,
    Quarter,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum By {
    #[default]
    Model,
    Time,
}

#[derive(Default)]
struct Loaded {
    rows: Option<Arc<Vec<Row>>>,
    loading: bool,
}

#[derive(Default)]
pub(super) struct Spend {
    shared: Arc<Mutex<Loaded>>,
    pub(super) stale: bool,
    pub(super) range: Range,
    pub(super) only: Option<Provider>,
    by: By,
}

impl Spend {
    pub(super) fn loading(&self) -> bool {
        self.shared.lock().unwrap().loading
    }

    #[cfg(test)]
    pub(super) fn set_rows(&mut self, rows: Vec<Row>) {
        self.shared.lock().unwrap().rows = Some(Arc::new(rows));
    }
}

#[derive(Clone, Copy, Default)]
struct Part {
    cost: f64,
    tokens: u64,
}

impl Part {
    fn value(&self, money: bool) -> f64 {
        if money { self.cost } else { self.tokens as f64 }
    }
}

struct Model {
    provider: usize,
    name: String,
    cost: Option<f64>,
    tokens: u64,
}

#[derive(Default)]
struct Summary {
    cost: Cost,
    tokens: Tokens,
    savings: f64,
    unpriced: u64,
    sessions: usize,
    providers: [(Part, usize); 3],
    buckets: Vec<[Part; 3]>,
    models: Vec<Model>,
}

fn index(provider: Provider) -> usize {
    Provider::ALL.iter().position(|p| *p == provider).unwrap_or(0)
}

fn summarize(rows: &[Row], only: Option<Provider>, first: i64, count: usize, bucket: impl Fn(i64) -> i64) -> Summary {
    let mut sum = Summary { buckets: vec![Default::default(); count], ..Default::default() };
    let mut sessions: [HashSet<&str>; 3] = Default::default();
    let mut models: HashMap<(usize, &str), (Option<f64>, u64)> = HashMap::new();
    for row in rows.iter().filter(|row| only.is_none_or(|p| p == row.provider)) {
        let at = bucket(row.hour) - first;
        if at < 0 || at >= count as i64 {
            continue;
        }
        let provider = index(row.provider);
        let total = row.tokens.total();
        let price = cost(&row.model, &row.tokens);
        let dollars = price.map_or(0.0, |c| c.total());
        match price {
            Some(c) => sum.cost += c,
            None => sum.unpriced = sum.unpriced.saturating_add(total),
        }
        sum.savings += cache_savings(&row.model, &row.tokens).unwrap_or(0.0);
        sum.tokens += row.tokens;
        sessions[provider].insert(&row.session);
        for part in [&mut sum.providers[provider].0, &mut sum.buckets[at as usize][provider]] {
            part.cost += dollars;
            part.tokens = part.tokens.saturating_add(total);
        }
        let model = models.entry((provider, &row.model)).or_insert((price.map(|_| 0.0), 0));
        model.0 = model.0.map(|spent| spent + dollars);
        model.1 = model.1.saturating_add(total);
    }
    for (provider, seen) in sessions.iter().enumerate() {
        sum.providers[provider].1 = seen.len();
        sum.sessions += seen.len();
    }
    sum.models = models.into_iter().map(|((provider, name), (cost, tokens))| Model { provider, name: name.to_string(), cost, tokens }).collect();
    sum
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn money(dollars: f64) -> String {
    let cents = (dollars.max(0.0) * 100.0).round() as u64;
    format!("${}.{:02}", grouped(cents / 100), cents % 100)
}

fn short(value: f64, money: bool) -> String {
    match (money, value) {
        (true, v) if v >= 1000.0 => format!("${:.1}k", v / 1000.0),
        (true, v) if v >= 10.0 || v == 0.0 => format!("${v:.0}"),
        (true, v) => format!("${v:.2}"),
        (false, v) => compact(v.round() as u64),
    }
}

fn nice(max: f64) -> f64 {
    if max <= 0.0 {
        return 1.0;
    }
    let step = 10f64.powf(max.log10().floor());
    step * [1.0, 2.0, 4.0, 5.0, 8.0, 10.0].into_iter().find(|m| step * m >= max).unwrap_or(10.0)
}

fn smooth(points: &[Pos2]) -> Vec<Pos2> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let slopes: Vec<f32> = points.windows(2).map(|w| (w[1].y - w[0].y) / (w[1].x - w[0].x).max(0.001)).collect();
    let mut tangents: Vec<f32> = (0..points.len())
        .map(|i| match (i.checked_sub(1).map(|j| slopes[j]), slopes.get(i)) {
            (Some(a), Some(&b)) if a * b > 0.0 => 2.0 * a * b / (a + b),
            (None, Some(&b)) => b,
            (Some(a), None) => a,
            _ => 0.0,
        })
        .collect();
    for (i, slope) in slopes.iter().enumerate() {
        for j in [i, i + 1] {
            if *slope == 0.0 {
                tangents[j] = 0.0;
            }
        }
    }
    let mut out = Vec::new();
    for (i, pair) in points.windows(2).enumerate() {
        let (a, b, run) = (pair[0], pair[1], pair[1].x - pair[0].x);
        let steps = (run / 4.0).ceil().clamp(1.0, 24.0) as usize;
        for step in 0..steps {
            let t = step as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            let y = (2.0 * t3 - 3.0 * t2 + 1.0) * a.y
                + (t3 - 2.0 * t2 + t) * run * tangents[i]
                + (-2.0 * t3 + 3.0 * t2) * b.y
                + (t3 - t2) * run * tangents[i + 1];
            out.push(pos2(a.x + run * t, y.clamp(a.y.min(b.y), a.y.max(b.y))));
        }
    }
    out.push(points[points.len() - 1]);
    out
}

fn day_name(day: i64) -> String {
    let (at, mut tm) = ((day * 86_400) as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    unsafe { libc::gmtime_r(&at, &mut tm) };
    format!("{} {}", MONTHS[tm.tm_mon.clamp(0, 11) as usize], tm.tm_mday)
}

fn hour_name(hour: i64) -> String {
    let (at, mut tm) = ((hour * 3600) as libc::time_t, unsafe { std::mem::zeroed::<libc::tm>() });
    unsafe { libc::localtime_r(&at, &mut tm) };
    crate::theme::format_time(tm.tm_hour, tm.tm_min, false)
}

fn series(provider: Provider) -> egui::Color32 {
    if provider == Provider::Codex { p().text } else { provider_color(provider) }
}

fn words(ui: &mut Ui, text: impl Into<String>, font: FontId, color: egui::Color32) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(text.into()).font(font).color(color)).truncate())
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(20.0);
    ui.separator();
    ui.add_space(14.0);
    ui.label(RichText::new(title).font(medium(14.0)).color(p().text));
    ui.add_space(10.0);
}

fn headline(ui: &mut Ui, sum: &Summary, money_view: bool, signed: [bool; 3]) {
    let total = if money_view { money(sum.cost.total()) } else { compact(sum.tokens.total()) };
    ui.label(RichText::new(total).font(medium(34.0)).color(p().text));
    let sessions = format!("{} {}", grouped(sum.sessions as u64), if sum.sessions == 1 { "session" } else { "sessions" });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if money_view {
            words(ui, format!("{sessions} · API estimate"), FontId::proportional(12.5), p().muted);
            let mut about = "What these tokens would cost at API list prices. Subscriptions bill differently.".to_string();
            if sum.unpriced > 0 {
                about.push_str(&format!("\n{} tokens have no public price and are left out.", compact(sum.unpriced)));
            }
            ui.label(RichText::new(icon::INFO).font(icon_font(13.0)).color(p().faint)).on_hover_text(about);
        } else {
            words(ui, sessions, FontId::proportional(12.5), p().muted);
        }
    });
    ui.add_space(18.0);
    let whole = if money_view { sum.cost.total() } else { sum.tokens.total() as f64 };
    for (n, provider) in Provider::ALL.into_iter().enumerate() {
        let (part, count) = sum.providers[n];
        if count == 0 && !signed[n] {
            continue;
        }
        let priced = count == 0 || sum.models.iter().any(|model| model.provider == n && model.cost.is_some());
        let spent = if priced { money(part.cost) } else { "—".to_string() };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, series(provider));
                ui.add(provider_logo(provider, 15.0));
                ui.label(RichText::new(super::limits::plan_name(provider)).font(medium(13.5)).color(p().text));
                ui.label(RichText::new(format!("{} {}", grouped(count as u64), if count == 1 { "session" } else { "sessions" })).size(11.5).color(p().faint));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let value = if money_view { spent.clone() } else { compact(part.tokens) };
                    ui.label(RichText::new(value).font(medium(13.5)).color(p().text));
                });
            });
            let share = if whole > 0.0 { 100.0 * part.value(money_view) / whole } else { 0.0 };
            let about = match (money_view, priced) {
                _ if count == 0 => "No use in this range".to_string(),
                (true, true) => format!("{share:.1}% of cost · {} tokens", compact(part.tokens)),
                (true, false) => format!("No public price · {} tokens", compact(part.tokens)),
                (false, true) => format!("{share:.1}% of tokens · {spent}"),
                (false, false) => format!("{share:.1}% of tokens · no public price"),
            };
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                words(ui, about, FontId::proportional(11.5), p().faint);
            });
        });
        ui.add_space(14.0);
    }
}

fn chart(ui: &mut Ui, sum: &Summary, money_view: bool, label: &dyn Fn(usize) -> String) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 220.0), Sense::hover());
    let plot = Rect::from_min_max(pos2(rect.left() + 46.0, rect.top() + 8.0), pos2(rect.right() - 6.0, rect.bottom() - 22.0));
    let painter = ui.painter();
    let count = sum.buckets.len();
    let top = nice(sum.buckets.iter().flatten().map(|part| part.value(money_view)).fold(0.0, f64::max));
    for step in 0..=4 {
        let y = plot.bottom() - plot.height() * step as f32 / 4.0;
        painter.hline(plot.x_range(), y, Stroke::new(1.0, p().line));
        painter.text(pos2(plot.left() - 8.0, y), Align2::RIGHT_CENTER, short(top * step as f64 / 4.0, money_view), FontId::proportional(10.5), p().faint);
    }
    let x = |n: usize| plot.left() + plot.width() * n as f32 / (count.max(2) - 1) as f32;
    let y = |value: f64| plot.bottom() - plot.height() * (value / top) as f32;
    let used: Vec<usize> = (0..3).filter(|n| sum.providers[*n].1 > 0).collect();
    for &n in &used {
        let color = series(Provider::ALL[n]);
        let points: Vec<Pos2> = sum.buckets.iter().enumerate().map(|(i, b)| pos2(x(i), y(b[n].value(money_view)))).collect();
        let line = smooth(&points);
        let mut fill = egui::Mesh::default();
        for (i, point) in line.iter().enumerate() {
            fill.colored_vertex(*point, color.gamma_multiply(0.16));
            fill.colored_vertex(pos2(point.x, plot.bottom()), egui::Color32::TRANSPARENT);
            if i > 0 {
                let at = 2 * i as u32;
                fill.add_triangle(at - 2, at - 1, at);
                fill.add_triangle(at - 1, at + 1, at);
            }
        }
        painter.add(Shape::mesh(fill));
        painter.add(Shape::line(line, Stroke::new(2.0, color)));
    }
    for (n, align) in [(0, Align2::LEFT_BOTTOM), (count / 2, Align2::CENTER_BOTTOM), (count.saturating_sub(1), Align2::RIGHT_BOTTOM)] {
        painter.text(pos2(x(n), rect.bottom()), align, label(n), FontId::proportional(10.5), p().faint);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Use over time"));
    let Some(at) = response.hover_pos().filter(|at| plot.expand(8.0).contains(*at)) else { return };
    let n = (((at.x - plot.left()) / plot.width()) * (count.max(2) - 1) as f32).round().clamp(0.0, (count - 1) as f32) as usize;
    painter.vline(x(n), plot.y_range(), Stroke::new(1.0, p().muted));
    for &provider in &used {
        painter.circle_filled(pos2(x(n), y(sum.buckets[n][provider].value(money_view))), 3.5, series(Provider::ALL[provider]));
    }
    let tip = egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), response.id, egui::PopupAnchor::Pointer).gap(14.0);
    tip.show(|ui| {
        ui.set_width(200.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.spacing_mut().interact_size.y = 18.0;
        ui.label(RichText::new(label(n)).size(12.0).color(p().faint));
        ui.add_space(4.0);
        let value = |part: f64| if money_view { money(part) } else { compact(part.round() as u64) };
        let line = |ui: &mut Ui, provider: Option<Provider>, name: &str, figure: String| {
            ui.horizontal(|ui| {
                if let Some(provider) = provider {
                    ui.add(provider_logo(provider, 13.0));
                }
                ui.label(RichText::new(name).size(12.0).color(p().muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(figure).size(12.0).color(p().text)));
            });
        };
        for &i in &used {
            let provider = Provider::ALL[i];
            let priced = sum.models.iter().any(|model| model.provider == i && model.cost.is_some());
            let figure = if money_view && !priced { "—".to_string() } else { value(sum.buckets[n][i].value(money_view)) };
            line(ui, Some(provider), super::limits::plan_name(provider), figure);
        }
        ui.separator();
        line(ui, None, "Total", value(sum.buckets[n].iter().map(|part| part.value(money_view)).sum()));
    });
}

fn totals(ui: &mut Ui, sum: &Summary) {
    let t = &sum.tokens;
    let stats = [
        ("Processed tokens", compact(t.total())),
        ("Cached input", compact(t.cache_read)),
        ("Uncached input", compact(t.input.saturating_add(t.cache_write))),
        ("Output", compact(t.output)),
        ("Cache savings", money(sum.savings)),
    ];
    let columns = ((ui.available_width() / 140.0) as usize).clamp(2, stats.len());
    let width = (ui.available_width() / columns as f32 - ui.spacing().item_spacing.x).max(1.0);
    for row in stats.chunks(columns) {
        ui.horizontal_top(|ui| {
            for (name, value) in row {
                ui.allocate_ui_with_layout(vec2(width, 44.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(width);
                    words(ui, *name, FontId::proportional(11.5), p().faint);
                    words(ui, value.clone(), medium(19.0), p().text);
                });
            }
        });
        ui.add_space(6.0);
    }
}

fn by_type(ui: &mut Ui, sum: &Summary, money_view: bool) {
    let t = &sum.tokens;
    let parts: Vec<(&str, f64)> = if money_view {
        vec![("Input", sum.cost.input), ("Cache read", sum.cost.cache_read), ("Cache write", sum.cost.cache_write), ("Output", sum.cost.output)]
    } else {
        let thinking = t.thinking.min(t.output);
        vec![("Input", t.input as f64), ("Cache read", t.cache_read as f64), ("Cache write", t.cache_write as f64), ("Thinking", thinking as f64), ("Other output", (t.output - thinking) as f64)]
    };
    let whole: f64 = parts.iter().map(|(_, v)| v).sum();
    let shade = |n: usize| p().text.gamma_multiply([0.9, 0.62, 0.42, 0.27, 0.15][n.min(4)]);
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width().min(640.0), 8.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(bar, 5, p().line);
    let mut left = bar.left();
    for (n, (_, value)) in parts.iter().enumerate() {
        let width = if whole > 0.0 { bar.width() * (*value / whole) as f32 } else { 0.0 };
        if width > 2.0 {
            painter.rect_filled(Rect::from_min_size(pos2(left, bar.top()), vec2(width - 2.0, bar.height())), 3, shade(n));
        }
        left += width;
    }
    ui.add_space(10.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (n, (name, value)) in parts.iter().enumerate() {
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
            ui.painter().rect_filled(Rect::from_center_size(dot.center(), vec2(8.0, 8.0)), 2, shade(n));
            ui.label(RichText::new(*name).size(12.0).color(p().muted));
            let figure = if money_view { money(*value) } else { compact(value.round() as u64) };
            ui.label(RichText::new(figure).size(12.0).color(p().text));
            ui.add_space(14.0);
        }
    });
}

struct Line {
    provider: Option<Provider>,
    name: String,
    cost: Option<f64>,
    tokens: u64,
}

fn table(ui: &mut Ui, first: &str, lines: &[Line], money_view: bool) {
    let whole: f64 = lines.iter().map(|l| if money_view { l.cost.unwrap_or(0.0) } else { l.tokens as f64 }).sum();
    let width = ui.available_width();
    let wide = width >= 460.0;
    let right = |rect: Rect, n: usize| rect.right() - n as f32 * if wide { 96.0 } else { 80.0 };
    let (head, _) = ui.allocate_exact_size(vec2(width, 22.0), Sense::hover());
    let painter = ui.painter();
    let small = FontId::proportional(11.0);
    painter.text(head.left_center(), Align2::LEFT_CENTER, "#", small.clone(), p().faint);
    painter.text(head.left_center() + vec2(28.0, 0.0), Align2::LEFT_CENTER, first, small.clone(), p().faint);
    let heads: &[&str] = if wide { &["Tokens", "Share", "Cost"] } else { &["Share", if money_view { "Cost" } else { "Tokens" }] };
    for (n, name) in heads.iter().enumerate() {
        painter.text(pos2(right(head, n), head.center().y), Align2::RIGHT_CENTER, name, small.clone(), p().faint);
    }
    for (at, line) in lines.iter().enumerate() {
        let (rect, response) = ui.allocate_exact_size(vec2(width, 40.0), Sense::hover());
        let value = if money_view { line.cost.unwrap_or(0.0) } else { line.tokens as f64 };
        let share = if whole > 0.0 { value / whole } else { 0.0 };
        let spent = line.cost.map_or_else(|| "—".to_string(), money);
        let tokens = compact(line.tokens);
        let share_text = format!("{:.1}%", share * 100.0);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{} {spent} {share_text} {tokens} tokens", line.name)));
        let painter = ui.painter();
        painter.hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
        let y = rect.center().y;
        painter.text(pos2(rect.left(), y), Align2::LEFT_CENTER, at + 1, FontId::proportional(11.5), p().faint);
        let mut name_left = rect.left() + 28.0;
        if let Some(provider) = line.provider {
            provider_logo(provider, 14.0).paint_at(ui, Rect::from_center_size(pos2(name_left + 7.0, y - 3.0), vec2(14.0, 14.0)));
            name_left += 22.0;
        }
        let edge = right(rect, heads.len()) - 8.0;
        let room = (edge - name_left).max(20.0);
        let mut job = egui::text::LayoutJob::simple_singleline(line.name.clone(), FontId::proportional(13.0), p().text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let painter = ui.painter();
        let galley = painter.layout_job(job);
        painter.galley(pos2(name_left, y - 3.0 - galley.size().y / 2.0), galley, p().text);
        let track = Rect::from_min_size(pos2(name_left, rect.bottom() - 9.0), vec2(room.min(220.0), 3.0));
        let color = line.provider.map_or(p().muted, series);
        painter.rect_filled(track.with_max_x(track.left() + track.width() * share as f32), 2, color);
        let cells: &[&str] = if wide { &[&tokens, &share_text, &spent] } else { &[&share_text, if money_view { &spent } else { &tokens }] };
        for (n, cell) in cells.iter().enumerate() {
            painter.text(pos2(right(rect, n), y), Align2::RIGHT_CENTER, cell, FontId::proportional(12.5), if n + 1 == cells.len() { p().text } else { p().muted });
        }
    }
}

impl App {
    fn load_spend(&mut self, ctx: &egui::Context) {
        if !std::mem::take(&mut self.spend.stale) || self.spend.loading() || cfg!(test) {
            return;
        }
        let Some(home) = std::env::var_os("HOME") else { return };
        self.spend.shared.lock().unwrap().loading = true;
        let (shared, core, ctx) = (self.spend.shared.clone(), self.core.clone(), ctx.clone());
        std::thread::spawn(move || {
            let since = crate::core::unix_now() - HISTORY_DAYS * 86_400;
            let rows = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::usage_log::scan(std::path::Path::new(&home), &core.store, since))).ok();
            let mut loaded = shared.lock().unwrap();
            loaded.loading = false;
            loaded.rows = Some(Arc::new(rows.unwrap_or_default()));
            drop(loaded);
            ctx.request_repaint();
        });
    }

    pub(super) fn spend_page(&mut self, ui: &mut Ui, money_view: bool) {
        self.load_spend(ui.ctx());
        let Some(rows) = self.spend.shared.lock().unwrap().rows.clone() else {
            ui.label(RichText::new("Reading this Mac's agent logs. The first time can take a minute.").size(12.5).color(p().muted));
            ui.add_space(10.0);
            skeleton_rows(ui, ui.id().with("spend-loading"), 4);
            return;
        };
        let now = crate::core::unix_now();
        let hourly = self.spend.range == Range::Day;
        let count: usize = match self.spend.range {
            Range::Day => 24,
            Range::Week => 7,
            Range::Month => 30,
            Range::Quarter => HISTORY_DAYS as usize,
        };
        let last = if hourly { now / 3600 } else { super::history::local_day(now) };
        let first = last - count as i64 + 1;
        let sum = summarize(&rows, self.spend.only, first, count, |hour| if hourly { hour } else { super::history::local_day(hour * 3600) });
        if sum.sessions == 0 {
            empty_state(ui, icon::CHART_BAR, "Nothing in this range", "No Claude, Codex or Antigravity use was found on this Mac.", None);
            return;
        }
        let only = self.spend.only;
        let signed = self.signed_in();
        let signed: [bool; 3] = std::array::from_fn(|n| signed[n] && only.is_none_or(|p| p == Provider::ALL[n]));
        let name = move |n: usize| if hourly { hour_name(first + n as i64) } else { day_name(first + n as i64) };
        let title = match (hourly, money_view) {
            (true, true) => "Hourly cost",
            (true, false) => "Hourly processed tokens",
            (false, true) => "Daily cost",
            (false, false) => "Daily processed tokens",
        };
        let graph = |ui: &mut Ui| {
            ui.label(RichText::new(title).font(medium(14.0)).color(p().text));
            ui.add_space(8.0);
            chart(ui, &sum, money_view, &name);
        };
        if ui.available_width() >= 720.0 {
            let width = ui.available_width();
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(280.0, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(280.0);
                    headline(ui, &sum, money_view, signed);
                });
                ui.add_space(32.0);
                ui.allocate_ui_with_layout(vec2(width - 312.0 - ui.spacing().item_spacing.x * 2.0, 0.0), Layout::top_down(Align::Min), graph);
            });
        } else {
            headline(ui, &sum, money_view, signed);
            ui.add_space(8.0);
            graph(ui);
        }
        section(ui, "Totals");
        totals(ui, &sum);
        section(ui, if money_view { "Cost by type" } else { "Tokens by type" });
        by_type(ui, &sum, money_view);
        ui.add_space(20.0);
        ui.separator();
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Breakdown").font(medium(14.0)).color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                choice(ui, &mut self.spend.by, &[(By::Model, "Model"), (By::Time, if hourly { "Hour" } else { "Day" })]);
            });
        });
        ui.add_space(8.0);
        let value = |l: &Line| if money_view { l.cost.unwrap_or(0.0) } else { l.tokens as f64 };
        let lines: Vec<Line> = match self.spend.by {
            By::Model => {
                let mut lines: Vec<Line> = sum.models.iter().map(|m| Line { provider: Some(Provider::ALL[m.provider]), name: m.name.clone(), cost: m.cost, tokens: m.tokens }).collect();
                lines.sort_by(|a, b| value(b).total_cmp(&value(a)).then_with(|| b.tokens.cmp(&a.tokens)).then_with(|| a.name.cmp(&b.name)));
                lines
            }
            By::Time => sum
                .buckets
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, parts)| parts.iter().any(|part| part.tokens > 0))
                .map(|(n, parts)| Line { provider: None, name: name(n), cost: Some(parts.iter().map(|p| p.cost).sum()), tokens: parts.iter().map(|p| p.tokens).sum() })
                .collect(),
        };
        let first_column = match self.spend.by {
            By::Model => "Model",
            By::Time if hourly => "Hour",
            By::Time => "Day",
        };
        table(ui, first_column, &lines, money_view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(provider: Provider, session: &str, hour: i64, model: &str, output: u64) -> Row {
        Row { provider, session: session.into(), hour, model: model.into(), tokens: Tokens { output, ..Default::default() } }
    }

    #[test]
    fn a_range_sums_cost_sessions_and_unpriced_tokens() {
        let rows = [
            row(Provider::Claude, "a", 100, "claude-opus-5-6", 1_000_000),
            row(Provider::Claude, "a", 101, "claude-opus-5-6", 1_000_000),
            row(Provider::Codex, "b", 101, "no-such-model", 500),
            row(Provider::Claude, "old", 1, "claude-opus-5-6", 9_000_000),
        ];
        let sum = summarize(&rows, None, 100, 24, |hour| hour);
        assert_eq!(money(sum.cost.total()), "$40.00");
        assert_eq!((sum.sessions, sum.unpriced, sum.tokens.total()), (2, 500, 2_000_500));
        assert_eq!(sum.buckets[1][index(Provider::Claude)].tokens, 1_000_000);
        assert_eq!(sum.models.iter().filter(|m| m.cost.is_none()).count(), 1);
        let only = summarize(&rows, Some(Provider::Codex), 100, 24, |hour| hour);
        assert_eq!((only.sessions, only.cost.total()), (1, 0.0));
    }

    #[test]
    fn cost_and_token_pages_render_narrow_and_wide() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let store = core.store.lock().unwrap();
        let mut app = App::new(core.clone(), store, Default::default());
        let hour = crate::core::unix_now() / 3600;
        app.spend.set_rows(vec![row(Provider::Claude, "a", hour, "claude-opus-5-6", 5_000), row(Provider::Agy, "b", hour - 30, "no-such-model", 700)]);
        for width in [340.0, 1100.0] {
            for money_view in [true, false] {
                let ctx = egui::Context::default();
                crate::theme::install(&ctx);
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1400.0))), ..Default::default() };
                let out = ctx.run_ui(input, |ui| app.spend_page(ui, money_view));
                assert!(out.shapes.iter().all(|shape| shape.clip_rect.is_finite()));
            }
        }
    }

    #[test]
    fn figures_read_like_money_and_axes_stay_round() {
        assert_eq!(money(10_207.333), "$10,207.33");
        assert_eq!(money(0.0), "$0.00");
        assert_eq!(grouped(2_221), "2,221");
        assert_eq!((nice(0.0), nice(73.0), nice(230.0)), (1.0, 80.0, 400.0));
        let curve = smooth(&[pos2(0.0, 10.0), pos2(10.0, 0.0), pos2(20.0, 10.0), pos2(30.0, 10.0)]);
        assert!(curve.iter().all(|point| (0.0..=10.0).contains(&point.y)));
    }
}

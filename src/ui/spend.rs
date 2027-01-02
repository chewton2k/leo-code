use super::*;
use crate::usage_log::{Cost, Row, Tokens, Used, session_cost};
use egui::{Align2, FontId, Pos2, Rect, Shape, pos2, vec2};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAY: i64 = 86_400;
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
    error: Option<String>,
}

impl Loaded {
    fn begin(&mut self, pending: &mut bool) -> bool {
        if self.loading || !std::mem::take(pending) {
            return false;
        }
        self.loading = true;
        self.error = None;
        true
    }

    fn finish(&mut self, result: Result<Vec<Row>, String>) {
        self.loading = false;
        match result {
            Ok(rows) => self.rows = Some(Arc::new(rows)),
            Err(error) => self.error = Some(error),
        }
    }
}

fn read_rows(scan: impl FnOnce() -> Result<Vec<Row>, String>) -> Result<Vec<Row>, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(scan))
        .unwrap_or_else(|_| Err("The log scan stopped unexpectedly.".into()))
}

#[derive(Default)]
pub(super) struct Spend {
    shared: Arc<Mutex<Loaded>>,
    pub(super) stale: bool,
    pub(super) range: Range,
    pub(super) only: Option<Provider>,
    by: By,
    summary: Option<CachedSummary>,
    asked: HashMap<String, [u64; 2]>,
    counted: Option<(String, [u64; 2], Arc<Vec<Row>>)>,
}

impl Spend {
    pub(super) fn loading(&self) -> bool {
        self.shared.lock().unwrap().loading
    }

    fn summary(&mut self, rows: Arc<Vec<Row>>, period: Period, now: i64) -> &Summary {
        let only = self.only;
        if self.summary.as_ref().is_none_or(|cached|
            cached.period != period || cached.only != only || !Arc::ptr_eq(&cached.rows, &rows)
                || now < cached.built_at || now >= cached.sum.expires
        ) {
            let sum = summarize(&rows, only, period, now);
            self.summary = Some(CachedSummary { rows, only, period, built_at: now, sum });
        }
        &self.summary.as_ref().unwrap().sum
    }

    #[cfg(test)]
    pub(super) fn set_rows(&mut self, rows: Vec<Row>) {
        self.shared.lock().unwrap().rows = Some(Arc::new(rows));
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Period {
    range: Range,
    first: i64,
    count: usize,
    offset: i64,
}

impl Period {
    fn new(range: Range, now: i64) -> Self {
        let (first, count) = match range {
            Range::Day => {
                let first = (now - DAY).div_euclid(3600);
                (first, (now.div_euclid(3600) - first + 1) as usize)
            }
            Range::Week | Range::Month | Range::Quarter => {
                let count = match range { Range::Week => 7, Range::Month => 30, _ => HISTORY_DAYS };
                (super::history::local_day(now) - count + 1, count as usize)
            }
        };
        Self { range, first, count, offset: crate::core::local_tm(now).tm_gmtoff }
    }

    fn hourly(self) -> bool {
        self.range == Range::Day
    }
}

fn history_start(now: i64) -> i64 {
    let mut tm = crate::core::local_tm(now);
    tm.tm_mday -= HISTORY_DAYS as i32 - 1;
    (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (0, 0, 0, -1);
    unsafe { libc::mktime(&mut tm) }
}

fn scan_logs(home: Option<std::ffi::OsString>, store: &crate::store::Store, now: i64) -> Result<Vec<Row>, String> {
    let home = home.filter(|value| !value.is_empty()).ok_or("The home folder is unavailable.")?;
    let home = std::path::Path::new(&home);
    let homes = crate::chats::Homes::for_home(home);
    crate::usage_log::scan(home, &homes, store, history_start(now) - 3600).map_err(|error| error.to_string())
}

struct CachedSummary {
    rows: Arc<Vec<Row>>,
    only: Option<Provider>,
    period: Period,
    built_at: i64,
    sum: Summary,
}

#[derive(Clone, Copy, Default)]
struct Part {
    cost: Option<f64>,
    tokens: u64,
    unpriced: bool,
}

impl Part {
    fn value(self, money: bool) -> f64 {
        if money { self.cost.unwrap_or(0.0) } else { self.tokens as f64 }
    }

    fn add(&mut self, other: Self) {
        if let Some(cost) = other.cost {
            *self.cost.get_or_insert(0.0) += cost;
        }
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.unpriced |= other.unpriced;
    }

    fn combine(parts: &[Self]) -> Self {
        parts.iter().fold(Self::default(), |mut total, part| {
            total.add(*part);
            total
        })
    }

    fn figure(self, money_view: bool) -> String {
        if money_view { estimate(self.cost, self.unpriced) } else { compact(self.tokens) }
    }
}

struct Model {
    provider: usize,
    name: String,
    part: Part,
}

#[derive(Default)]
struct Summary {
    cost: Cost,
    totals: Part,
    tokens: Tokens,
    savings: Part,
    unpriced: u64,
    sessions: usize,
    providers: [(Part, usize); Provider::ALL.len()],
    buckets: Vec<[Part; Provider::ALL.len()]>,
    models: Vec<Model>,
    expires: i64,
}

fn index(provider: Provider) -> usize {
    Provider::ALL.iter().position(|p| *p == provider).unwrap_or(0)
}

fn summarize(rows: &[Row], only: Option<Provider>, period: Period, now: i64) -> Summary {
    let mut sum = Summary { buckets: vec![Default::default(); period.count], expires: i64::MAX, ..Default::default() };
    let mut sessions: [HashSet<&str>; Provider::ALL.len()] = Default::default();
    let mut models: HashMap<(usize, &str), Part> = HashMap::new();
    let oldest = if period.hourly() { now - DAY } else { i64::MIN };
    for row in rows.iter().filter(|row| only.is_none_or(|p| p == row.provider)) {
        if row.at < oldest {
            continue;
        }
        if row.at > now {
            sum.expires = sum.expires.min(row.at);
            continue;
        }
        let bucket = if period.hourly() { row.at.div_euclid(3600) } else { super::history::local_day(row.at) };
        let at = bucket - period.first;
        if at < 0 || at >= period.count as i64 {
            continue;
        }
        if period.hourly() {
            sum.expires = sum.expires.min(row.at.saturating_add(DAY + 1));
        }
        let provider = index(row.provider);
        let tokens = row.tokens.total();
        let price = row.cost();
        let part = Part { cost: price.map(|cost| cost.total()), tokens, unpriced: price.is_none() };
        match price {
            Some(c) => sum.cost += c,
            None => sum.unpriced = sum.unpriced.saturating_add(tokens),
        }
        if row.tokens.cache_read > 0 {
            sum.savings.add(Part { cost: row.cache_savings(), ..part });
        }
        sum.tokens += row.tokens;
        sum.totals.add(part);
        sessions[provider].insert(&row.session);
        sum.providers[provider].0.add(part);
        sum.buckets[at as usize][provider].add(part);
        models.entry((provider, &row.model)).or_default().add(part);
    }
    for (provider, seen) in sessions.iter().enumerate() {
        sum.providers[provider].1 = seen.len();
        sum.sessions = sum.sessions.saturating_add(seen.len());
    }
    sum.models = models.into_iter().map(|((provider, name), part)| Model { provider, name: name.to_string(), part }).collect();
    sum
}

pub(super) fn grouped(n: u64) -> String {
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

const PRICE_TIP: &str = "What this would cost at API prices. Your plan may already cover it.";

pub(crate) fn used_lines(used: &Used) -> Vec<(&'static str, String, Option<String>)> {
    let line = |(n, name): (usize, &'static str)| {
        let (tokens, dollars) = used.priced[n].map_or((used.tokens[n], None), |(tokens, dollars)| (tokens, Some(dollars)));
        let price = dollars.map(|d| if d < 0.01 { "under $0.01".into() } else { format!("about {}", money(d)) });
        (used.tokens[n] > 0).then(|| (name, format!("{} tokens", compact(tokens)), price))
    };
    [(0, "Used"), (1, "Helpers")].into_iter().filter_map(line).collect()
}

fn estimate(cost: Option<f64>, unpriced: bool) -> String {
    match (cost, unpriced) {
        (None, true) => "Unavailable".into(),
        (Some(cost), true) => format!("{}*", money(cost)),
        (cost, false) => money(cost.unwrap_or(0.0)),
    }
}

fn tick(value: f64, money: bool, step: f64) -> String {
    if !money {
        return compact(value.round() as u64);
    }
    if value >= 1000.0 {
        return format!("${:.1}k", value / 1000.0);
    }
    if value >= 10.0 || value == 0.0 {
        return format!("${value:.0}");
    }
    let digits = (-step.log10().floor()).max(2.0) as usize;
    if digits > 4 { format!("${value:.1e}") } else { format!("${value:.digits$}") }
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
    let at = hour * 3600;
    let tm = crate::core::local_tm(at);
    let local_hour = |tm: libc::tm| (tm.tm_year, tm.tm_yday, tm.tm_hour, tm.tm_min);
    let repeated = [at - 3600, at + 3600].into_iter().any(|next| local_hour(crate::core::local_tm(next)) == local_hour(tm));
    format_hour(tm, repeated)
}

fn format_hour(tm: libc::tm, repeated: bool) -> String {
    let time = crate::theme::format_time(tm.tm_hour, tm.tm_min, false);
    if !repeated {
        return time;
    }
    let offset = tm.tm_gmtoff / 60;
    let sign = if offset < 0 { '−' } else { '+' };
    let minutes = offset.abs();
    format!("{time} UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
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

fn headline_loading(ui: &mut Ui, skeleton: Skeleton, money_view: bool, providers: [bool; Provider::ALL.len()]) {
    skeleton.label(ui, if money_view { 132.0 } else { 106.0 }, medium(34.0));
    ui.horizontal(|ui| skeleton.label(ui, if money_view { 142.0 } else { 62.0 }, FontId::proportional(12.5)));
    ui.add_space(18.0);
    for (n, provider) in Provider::ALL.into_iter().enumerate().filter(|(n, _)| providers[*n]) {
        provider_row(ui, |ui| {
            skeleton.block(ui, 8.0, 8.0, 4.0);
            skeleton.block(ui, 15.0, 15.0, 4.0);
            let name = super::limits::plan_name(provider);
            let width = ui.fonts_mut(|f| f.layout_no_wrap(name.into(), medium(13.5), p().text).size().x);
            skeleton.label(ui, width, medium(13.5));
            skeleton.label(ui, 48.0, FontId::proportional(11.5));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| skeleton.label(ui, 52.0, medium(13.5)));
        }, |ui| skeleton.label(ui, [132.0, 105.0, 118.0, 112.0][n], FontId::proportional(11.5)));
    }
}

fn provider_row(ui: &mut Ui, top: impl FnOnce(&mut Ui), bottom: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.set_min_height(16.0);
            top(ui);
        });
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            bottom(ui);
        });
    });
    ui.add_space(14.0);
}

fn headline(ui: &mut Ui, sum: &Summary, money_view: bool, signed: [bool; Provider::ALL.len()]) {
    let total = sum.totals.figure(money_view);
    ui.label(RichText::new(total).font(medium(34.0)).color(p().text));
    let sessions = format!("{} {}", grouped(sum.sessions as u64), if sum.sessions == 1 { "session" } else { "sessions" });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if money_view {
            let caption = match (sum.totals.cost, sum.totals.unpriced) {
                (Some(_), true) => "* Partial API estimates",
                (None, true) => "No public prices",
                (_, false) => "API estimate",
            };
            words(ui, format!("{sessions} · {caption}"), FontId::proportional(12.5), p().muted);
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
        let spent = part.figure(true);
        let priced = !part.unpriced || part.cost.is_some();
        provider_row(ui, |ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, series(provider));
            ui.add(provider_logo(provider, 15.0));
            ui.label(RichText::new(super::limits::plan_name(provider)).font(medium(13.5)).color(p().text));
            ui.label(RichText::new(format!("{} {}", grouped(count as u64), if count == 1 { "session" } else { "sessions" })).size(11.5).color(p().faint));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let value = if money_view { spent.clone() } else { compact(part.tokens) };
                ui.label(RichText::new(value).font(medium(13.5)).color(p().text));
            });
        }, |ui| {
            let share = if whole > 0.0 { 100.0 * part.value(money_view) / whole } else { 0.0 };
            let about = match (money_view, priced) {
                _ if count == 0 => "No use in this range".to_string(),
                (true, true) => format!("{share:.1}% of priced use · {} tokens", compact(part.tokens)),
                (true, false) => format!("No public price · {} tokens", compact(part.tokens)),
                (false, true) => format!("{share:.1}% of tokens · {spent}"),
                (false, false) => format!("{share:.1}% of tokens · no public price"),
            };
            words(ui, about, FontId::proportional(11.5), p().faint);
        });
    }
}

fn chart(ui: &mut Ui, sum: Option<&Summary>, money_view: bool, label: &dyn Fn(usize) -> String) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 220.0), Sense::hover());
    let plot = Rect::from_min_max(pos2(rect.left() + 46.0, rect.top() + 8.0), pos2(rect.right() - 6.0, rect.bottom() - 22.0));
    let painter = ui.painter();
    let Some(sum) = sum else {
        let skeleton = Skeleton::new(ui, ui.id().with("usage-chart"));
        for step in 0..=4 {
            let y = plot.bottom() - plot.height() * step as f32 / 4.0;
            skeleton.paint(ui, Rect::from_center_size(pos2(plot.left() - 20.0, y), vec2(24.0, 6.0)), 3.0);
            skeleton.paint(ui, Rect::from_min_size(pos2(plot.left(), y), vec2(plot.width(), 1.0)), 0.0);
        }
        for x in [plot.left() + 12.0, plot.center().x, plot.right() - 12.0] {
            skeleton.paint(ui, Rect::from_center_size(pos2(x, rect.bottom() - 5.0), vec2(24.0, 6.0)), 3.0);
        }
        if skeleton.visible() && plot.is_positive() {
            let samples = [0.16, 0.38, 0.32, 0.57, 0.45, 0.72, 0.64];
            let points: Vec<_> = samples.into_iter().enumerate().map(|(n, sample)| {
                pos2(plot.left() + plot.width() * n as f32 / (samples.len() - 1) as f32, plot.bottom() - plot.height() * sample)
            }).collect();
            painter.add(Shape::line(smooth(&points), Stroke::new(2.0, p().shimmer())));
        }
        return;
    };
    let count = sum.buckets.len();
    let top = nice(sum.buckets.iter().flatten().map(|part| part.value(money_view)).fold(0.0, f64::max));
    for step in 0..=4 {
        let y = plot.bottom() - plot.height() * step as f32 / 4.0;
        painter.hline(plot.x_range(), y, Stroke::new(1.0, p().line));
        painter.text(pos2(plot.left() - 8.0, y), Align2::RIGHT_CENTER, tick(top * step as f64 / 4.0, money_view, top / 4.0), FontId::proportional(10.5), p().faint);
    }
    let x = |n: usize| plot.left() + plot.width() * n as f32 / (count.max(2) - 1) as f32;
    let y = |value: f64| plot.bottom() - plot.height() * (value / top) as f32;
    let used: Vec<usize> = (0..Provider::ALL.len()).filter(|n| sum.providers[*n].1 > 0).collect();
    let plotted = |part: Part| !money_view || !part.unpriced || part.cost.is_some();
    for &n in &used {
        if money_view && sum.providers[n].0.cost.is_none() {
            continue;
        }
        let color = series(Provider::ALL[n]);
        let points: Vec<_> = sum.buckets.iter().enumerate().map(|(i, b)| {
            plotted(b[n]).then(|| pos2(x(i), y(b[n].value(money_view))))
        }).collect();
        for segment in points.split(Option::is_none).filter(|segment| !segment.is_empty()) {
            let points: Vec<_> = segment.iter().flatten().copied().collect();
            let line = smooth(&points);
            if line.len() == 1 {
                painter.circle_filled(line[0], 2.0, color);
                continue;
            }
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
    }
    for (n, align) in [(0, Align2::LEFT_BOTTOM), (count / 2, Align2::CENTER_BOTTOM), (count.saturating_sub(1), Align2::RIGHT_BOTTOM)] {
        painter.text(pos2(x(n), rect.bottom()), align, label(n), FontId::proportional(10.5), p().faint);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Use over time"));
    let Some(at) = response.hover_pos().filter(|at| plot.expand(8.0).contains(*at)) else { return };
    let n = (((at.x - plot.left()) / plot.width()) * (count.max(2) - 1) as f32).round().clamp(0.0, (count - 1) as f32) as usize;
    painter.vline(x(n), plot.y_range(), Stroke::new(1.0, p().muted));
    for &provider in &used {
        let part = sum.buckets[n][provider];
        if plotted(part) && (!money_view || sum.providers[provider].0.cost.is_some()) {
            painter.circle_filled(pos2(x(n), y(part.value(money_view))), 3.5, series(Provider::ALL[provider]));
        }
    }
    let tip = egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), response.id, egui::PopupAnchor::Pointer).gap(14.0);
    tip.show(|ui| {
        ui.set_width(200.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.spacing_mut().interact_size.y = 18.0;
        ui.label(RichText::new(label(n)).size(12.0).color(p().faint));
        ui.add_space(4.0);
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
            let figure = sum.buckets[n][i].figure(money_view);
            line(ui, Some(provider), super::limits::plan_name(provider), figure);
        }
        ui.separator();
        let total = Part::combine(&sum.buckets[n]);
        line(ui, None, "Total", total.figure(money_view));
        if money_view && total.unpriced && total.cost.is_some() {
            ui.label(RichText::new("* Partial API estimate").size(11.0).color(p().muted));
        }
    });
}

fn totals(ui: &mut Ui, sum: Option<&Summary>) {
    let skeleton = sum.is_none().then(|| Skeleton::new(ui, ui.id().with("usage-totals")));
    let empty = Summary::default();
    let sum = sum.unwrap_or(&empty);
    let t = &sum.tokens;
    let stats = [
        ("Processed tokens", compact(t.total())),
        ("Cached input", compact(t.cache_read)),
        ("Uncached input", compact(t.input.saturating_add(t.cache_write))),
        ("Output", compact(t.output)),
        ("Cache read discount", sum.savings.figure(true)),
    ];
    let columns = ((ui.available_width() / 140.0) as usize).clamp(2, stats.len());
    let width = (ui.available_width() / columns as f32 - ui.spacing().item_spacing.x).max(1.0);
    for row in stats.chunks(columns) {
        ui.horizontal_top(|ui| {
            for (name, value) in row {
                ui.allocate_ui_with_layout(vec2(width, 44.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(width);
                    words(ui, *name, FontId::proportional(11.5), p().faint);
                    if let Some(skeleton) = skeleton {
                        skeleton.label(ui, 54.0, medium(19.0));
                        return;
                    }
                    let response = words(ui, value.clone(), medium(19.0), p().text);
                    if *name == "Cache read discount" {
                        let detail = if sum.savings.unpriced { "Partial API estimate for cache reads with a public price." } else { "API price difference between cached and uncached input." };
                        response.on_hover_text(detail);
                    }
                });
            }
        });
        ui.add_space(6.0);
    }
}

fn by_type(ui: &mut Ui, sum: Option<&Summary>, money_view: bool) {
    let skeleton = sum.is_none().then(|| Skeleton::new(ui, ui.id().with("usage-types")));
    let empty = Summary::default();
    let sum = sum.unwrap_or(&empty);
    let t = &sum.tokens;
    let parts: Vec<(&str, f64)> = if money_view {
        vec![("Input", sum.cost.input), ("Cache read", sum.cost.cache_read), ("Cache write", sum.cost.cache_write), ("Output", sum.cost.output)]
    } else {
        let thinking = t.thinking.min(t.output);
        vec![("Input", t.input as f64), ("Cache read", t.cache_read as f64), ("Cache write", t.cache_write as f64), ("Thinking", thinking as f64), ("Other output", (t.output - thinking) as f64)]
    };
    let whole: f64 = parts.iter().map(|(_, v)| v).sum();
    let fractions = [0.23, 0.36, 0.15, 0.26, 0.18];
    let sample_total = fractions[..parts.len()].iter().sum::<f32>();
    let shade = |n: usize| p().text.gamma_multiply([0.9, 0.62, 0.42, 0.27, 0.15][n.min(4)]);
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width().min(640.0), 8.0), Sense::hover());
    let painter = ui.painter();
    if skeleton.is_none() {
        painter.rect_filled(bar, 5, p().line);
    }
    let mut left = bar.left();
    for (n, (_, value)) in parts.iter().enumerate() {
        let fraction = if skeleton.is_some() { fractions[n] / sample_total } else if whole > 0.0 { (*value / whole) as f32 } else { 0.0 };
        let width = bar.width() * fraction;
        if width > 2.0 {
            let segment = Rect::from_min_size(pos2(left, bar.top()), vec2(width - 2.0, bar.height()));
            if let Some(skeleton) = skeleton {
                skeleton.paint(ui, segment, 3.0);
            } else {
                painter.rect_filled(segment, 3, shade(n));
            }
        }
        left += width;
    }
    ui.add_space(10.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (n, (name, value)) in parts.iter().enumerate() {
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
            let mark = Rect::from_center_size(dot.center(), vec2(8.0, 8.0));
            if let Some(skeleton) = skeleton {
                skeleton.paint(ui, mark, 2.0);
            } else {
                ui.painter().rect_filled(mark, 2, shade(n));
            }
            ui.label(RichText::new(*name).size(12.0).color(p().muted));
            if let Some(skeleton) = skeleton {
                skeleton.label(ui, 34.0, FontId::proportional(12.0));
            } else {
                let figure = if money_view { estimate(sum.totals.cost.map(|_| *value), sum.totals.unpriced) } else { compact(value.round() as u64) };
                ui.label(RichText::new(figure).size(12.0).color(p().text));
            }
            ui.add_space(14.0);
        }
    });
}

struct Line {
    provider: Option<Provider>,
    name: String,
    part: Part,
}

fn table(ui: &mut Ui, first: &str, lines: Option<&[Line]>, money_view: bool) {
    let width = ui.available_width();
    let wide = width >= 460.0;
    let right = |rect: Rect, n: usize| rect.right() - n as f32 * if wide { 96.0 } else { 80.0 };
    let (head, _) = ui.allocate_exact_size(vec2(width, 22.0), Sense::hover());
    let painter = ui.painter();
    let small = FontId::proportional(11.0);
    painter.text(head.left_center(), Align2::LEFT_CENTER, "#", small.clone(), p().faint);
    painter.text(head.left_center() + vec2(28.0, 0.0), Align2::LEFT_CENTER, first, small.clone(), p().faint);
    let figure = if money_view { "Cost" } else { "Tokens" };
    let heads: &[&str] = if wide { &["Tokens", "Share", "Cost"] } else if width >= 320.0 { &["Share", figure] } else { &[figure] };
    for (n, name) in heads.iter().enumerate() {
        painter.text(pos2(right(head, n), head.center().y), Align2::RIGHT_CENTER, name, small.clone(), p().faint);
    }
    let Some(lines) = lines else {
        let skeleton = Skeleton::new(ui, ui.id().with("usage-breakdown"));
        for fraction in [0.7, 0.52, 0.63] {
            let (rect, _) = ui.allocate_exact_size(vec2(width, 40.0), Sense::hover());
            let y = rect.center().y;
            ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, p().line));
            let mark = |x, y, w, h| skeleton.paint(ui, Rect::from_min_size(pos2(x, y), vec2(w, h)), 3.0);
            mark(rect.left(), y - 3.0, 8.0, 6.0);
            let mut left = rect.left() + 28.0;
            if first == "Model" {
                mark(left, y - 10.0, 14.0, 14.0);
                left += 22.0;
            }
            let room = (right(rect, heads.len()) - 8.0 - left).max(1.0);
            mark(left, y - 7.0, room.min(220.0) * fraction, 8.0);
            mark(left, rect.bottom() - 9.0, room.min(220.0) * fraction, 3.0);
            for n in 0..heads.len() {
                mark(right(rect, n) - 35.0, y - 4.0, 35.0, 8.0);
            }
        }
        return;
    };
    let whole: f64 = lines.iter().map(|l| l.part.value(money_view)).sum();
    for (at, line) in lines.iter().enumerate() {
        let (rect, response) = ui.allocate_exact_size(vec2(width, 40.0), Sense::hover());
        let value = line.part.value(money_view);
        let share = if whole > 0.0 { value / whole } else { 0.0 };
        let spent = line.part.figure(true);
        let tokens = line.part.figure(false);
        let share_text = if money_view && line.part.cost.is_none() { "—".into() } else { format!("{:.1}%", share * 100.0) };
        let price_tip = if line.part.unpriced && line.part.cost.is_some() { " · Partial API estimate" } else { "" };
        let description = format!("{} · {spent}{price_tip} · {share_text} · {tokens} tokens", line.name);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &description));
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
        let room = (edge - name_left).max(1.0);
        let mut job = egui::text::LayoutJob::simple_singleline(line.name.clone(), FontId::proportional(13.0), p().text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let painter = ui.painter();
        let galley = painter.layout_job(job);
        if galley.elided || heads.len() == 1 || line.part.unpriced {
            response.on_hover_text(description);
        }
        painter.galley(pos2(name_left, y - 3.0 - galley.size().y / 2.0), galley, p().text);
        let track = Rect::from_min_size(pos2(name_left, rect.bottom() - 9.0), vec2(room.min(220.0), 3.0));
        let color = line.provider.map_or(p().muted, series);
        painter.rect_filled(track.with_max_x(track.left() + track.width() * share as f32), 2, color);
        let figure = if money_view { &spent } else { &tokens };
        let cells: &[&str] = if wide { &[&tokens, &share_text, &spent] } else if heads.len() == 2 { &[&share_text, figure] } else { &[figure] };
        for (n, cell) in cells.iter().enumerate() {
            painter.text(pos2(right(rect, n), y), Align2::RIGHT_CENTER, cell, FontId::proportional(12.5), if n + 1 == cells.len() { p().text } else { p().muted });
        }
    }
}

impl App {
    fn load_spend(&mut self, ctx: &egui::Context) {
        if cfg!(test) || !self.spend.shared.lock().unwrap().begin(&mut self.spend.stale) {
            return;
        }
        let (shared, core, ctx) = (self.spend.shared.clone(), self.core.clone(), ctx.clone());
        let worker = std::thread::Builder::new().spawn(move || {
            let rows = read_rows(|| scan_logs(std::env::var_os("HOME"), &core.store, crate::core::unix_now()));
            shared.lock().unwrap().finish(rows);
            ctx.request_repaint();
        });
        if let Err(error) = worker {
            self.spend.shared.lock().unwrap().finish(Err(error.to_string()));
        }
    }

    fn count_used(&mut self, ctx: &egui::Context, id: &str) -> Used {
        let (now, busy) = {
            let st = self.core.lock();
            let busy = st.thread(id).is_some_and(Thread::busy) || st.descendants(id).iter().any(|w| st.thread(w).is_some_and(Thread::busy));
            (st.used_tokens(id), busy)
        };
        let kept = self.core.used(id);
        let tokens = kept.filter(|_| busy).map_or(now, |kept| kept.tokens);
        let asked = self.spend.asked.get(id);
        if tokens != [0, 0] && (asked.is_none() || !busy && asked != Some(&tokens)) {
            self.spend.asked.insert(id.to_string(), tokens);
            self.spend.stale = true;
        }
        self.load_spend(ctx);
        let rows = self.spend.shared.lock().unwrap().rows.clone();
        let same = |rows: &Arc<Vec<Row>>| self.spend.counted.as_ref().is_some_and(|(of, at, seen)| of == id && *at == tokens && Arc::ptr_eq(seen, rows));
        let mut used = kept.unwrap_or_default();
        used.tokens = tokens;
        if let Some(rows) = rows.filter(|rows| !busy && !same(rows)) {
            let [own, helpers] = {
                let st = self.core.lock();
                let of = |ids: Vec<String>| ids.iter().filter_map(|id| st.thread(id)).flat_map(Thread::logged_sessions).collect::<Vec<_>>();
                [of(vec![id.to_string()]), of(st.descendants(id))]
            };
            let loading = self.spend.loading() || self.spend.stale;
            let fresh = [session_cost(&rows, &own, tokens[0]), session_cost(&rows, &helpers, tokens[1])];
            if !loading || fresh.iter().zip(tokens).all(|(priced, tokens)| tokens == 0 || priced.is_some()) {
                used.priced = fresh;
            }
            self.spend.counted = Some((id.to_string(), tokens, rows));
        }
        if kept != Some(used) {
            self.core.keep_used(id, used);
        }
        used
    }

    pub(super) fn used_rows(&mut self, ui: &mut Ui) {
        let Some(id) = self.focused.as_ref().map(|(_, t)| t.id.clone()) else { return };
        let used = self.count_used(ui.ctx(), &id);
        for (name, tokens, price) in used_lines(&used) {
            let whole = price.as_ref().map_or_else(|| tokens.clone(), |price| format!("{tokens} · {price}"));
            let row = super::widgets::row_of(ui, super::details::ROW, &format!("{name} {whole}"), false, 0.0, |ui| {
                ui.add(egui::Label::new(super::details::small(name)).selectable(false));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let width = ui.painter().layout_no_wrap(whole.clone(), FontId::proportional(12.0), p().faint).size().x;
                    let shown = if width <= ui.available_width() { &whole } else { &tokens };
                    ui.add(egui::Label::new(super::details::small(shown).color(p().faint)).truncate().selectable(false));
                });
            });
            self.hot.insert(if name == "Used" { "overview-used" } else { "overview-helpers" }, row.rect);
            if row.on_hover_text(price.map_or_else(|| "Open Usage".into(), |price| format!("{price}. {PRICE_TIP}"))).clicked() {
                self.open_usage();
                self.usage_window = Some(super::limits::UsageTab::Tokens);
            }
        }
    }

    pub(super) fn spend_page(&mut self, ui: &mut Ui, money_view: bool) {
        self.load_spend(ui.ctx());
        let (rows, error) = {
            let loaded = self.spend.shared.lock().unwrap();
            (loaded.rows.clone(), loaded.error.clone())
        };
        if let Some(error) = error
            && error_state(ui, "Could not read usage", &error, Some("Try again"))
        {
            self.spend.stale = true;
            ui.ctx().request_repaint();
        }
        let loading = rows.is_none() && self.spend.loading();
        if rows.is_none() && !loading {
            return;
        }
        let now = crate::core::unix_now();
        let period = Period::new(self.spend.range, now);
        let hourly = period.hourly();
        let first = period.first;
        let only = self.spend.only;
        let signed = self.signed_in();
        let signed: [bool; Provider::ALL.len()] = std::array::from_fn(|n| signed[n] && only.is_none_or(|p| p == Provider::ALL[n]));
        let mut by = self.spend.by;
        let sum = rows.map(|rows| self.spend.summary(rows, period, now));
        if sum.is_some_and(|sum| sum.sessions == 0) {
            empty_state(ui, icon::CHART_BAR, "Nothing in this range", "No Claude, Codex, Antigravity or Copilot use was found on this Mac.", None);
            return;
        }
        let headline = |ui: &mut Ui| {
            if let Some(sum) = sum {
                headline(ui, sum, money_view, signed);
            } else {
                let providers = if signed.contains(&true) { signed } else { std::array::from_fn(|n| n == only.map_or(0, index)) };
                headline_loading(ui, Skeleton::new(ui, ui.id().with("usage-headline")), money_view, providers);
            }
        };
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
            chart(ui, sum, money_view, &name);
        };
        if ui.available_width() >= 720.0 {
            let width = ui.available_width();
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(280.0, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(280.0);
                    headline(ui);
                });
                ui.add_space(32.0);
                ui.allocate_ui_with_layout(vec2(width - 312.0 - ui.spacing().item_spacing.x * 2.0, 0.0), Layout::top_down(Align::Min), graph);
            });
        } else {
            headline(ui);
            ui.add_space(8.0);
            graph(ui);
        }
        section(ui, "Totals");
        totals(ui, sum);
        section(ui, if money_view { "Cost by type" } else { "Tokens by type" });
        by_type(ui, sum, money_view);
        ui.add_space(20.0);
        ui.separator();
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Breakdown").font(medium(14.0)).color(p().text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                choice(ui, "Break down by", &mut by, &[(By::Model, "By model"), (By::Time, if hourly { "By hour" } else { "By day" })]);
            });
        });
        ui.add_space(8.0);
        let first_column = match by {
            By::Model => "Model",
            By::Time if hourly => "Hour",
            By::Time => "Day",
        };
        let value = |l: &Line| l.part.value(money_view);
        let lines: Option<Vec<Line>> = sum.map(|sum| match by {
            By::Model => {
                let mut lines: Vec<Line> = sum.models.iter().map(|m| Line { provider: Some(Provider::ALL[m.provider]), name: m.name.clone(), part: m.part }).collect();
                lines.sort_by(|a, b| value(b).total_cmp(&value(a)).then_with(|| b.part.tokens.cmp(&a.part.tokens)).then_with(|| a.name.cmp(&b.name)));
                lines
            }
            By::Time => sum
                .buckets
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, parts)| parts.iter().any(|part| part.tokens > 0))
                .map(|(n, parts)| Line { provider: None, name: name(n), part: Part::combine(parts) })
                .collect(),
        });
        table(ui, first_column, lines.as_deref(), money_view);
        self.spend.by = by;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(provider: Provider, session: &str, at: i64, model: &str, output: u64) -> Row {
        Row { provider, session: session.into(), at, model: model.into(), tokens: Tokens { output, ..Default::default() }, pricing: Default::default() }
    }

    #[test]
    fn the_overview_prices_a_thread_and_its_helpers_only_when_every_part_is_known() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(dir.0.to_str().unwrap());
        let id = app.core.new_thread(&project, Provider::Claude, "claude-opus-5-6", None);
        let ctx = egui::Context::default();
        assert!(used_lines(&app.count_used(&ctx, &id)).is_empty(), "nothing before the first reply");

        let helper = app.core.new_thread(&project, Provider::Codex, "default", Some(&id));
        app.core.edit(&id, |t| {
            t.hold_session("first".into(), 105);
            t.hold_session("second".into(), 205);
            t.usage.output = 2_000_000;
        });
        app.core.edit(&helper, |t| {
            t.hold_session("helper".into(), 105);
            t.usage.output = 1000;
        });
        let mut rows = vec![
            row(Provider::Claude, "first", 50, "claude-opus-5-6", 7_000_000),
            row(Provider::Claude, "first", 100, "claude-opus-5-6", 1_000_000),
            row(Provider::Claude, "other", 150, "claude-opus-5-6", 9_000_000),
        ];
        app.spend.set_rows(rows.clone());
        let used = app.count_used(&ctx, &id);
        assert_eq!((used.tokens, used.priced), ([2_000_000, 1000], [None, None]), "half of the work is missing from the logs");

        rows.push(row(Provider::Claude, "second", 200, "claude-opus-5-6", 1_000_000));
        rows.push(row(Provider::Codex, "helper", 200, "no-such-model", 1000));
        app.spend.stale = false;
        app.spend.set_rows(rows.clone());
        let used = app.count_used(&ctx, &id);
        let each = rows[1].cost().unwrap().output;
        assert_eq!(used.priced, [Some((2_000_000, each * 2.0)), None]);
        let lines = used_lines(&used);
        assert_eq!(lines[0], ("Used", "2.0M tokens".into(), Some(format!("about {}", money(each * 2.0)))));
        assert_eq!(lines[1], ("Helpers", "1.0k tokens".into(), None));

        app.core.edit(&id, |t| (t.status, t.usage.output) = (Status::Running, 2_500_000));
        assert_eq!(app.count_used(&ctx, &id), used, "the figures wait for the turn to end");
        assert_eq!(used_lines(&Used { tokens: [10, 0], priced: [Some((10, 0.001)), None] })[0].2.as_deref(), Some("under $0.01"));
    }

    #[test]
    fn a_range_sums_cost_sessions_and_unpriced_tokens() {
        let now = 124 * 3600 + 30 * 60;
        let rows = [
            row(Provider::Claude, "a", 100 * 3600 + 35 * 60, "claude-opus-5-6", 1_000_000),
            row(Provider::Claude, "a", 101 * 3600, "claude-opus-5-6", 1_000_000),
            row(Provider::Codex, "b", 101 * 3600, "no-such-model", 500),
            row(Provider::Claude, "old", 100 * 3600 + 25 * 60, "claude-opus-5-6", 9_000_000),
        ];
        let period = Period::new(Range::Day, now);
        assert_eq!((period.first, period.count), (100, 25));
        let sum = summarize(&rows, None, period, now);
        assert_eq!(money(sum.cost.total()), "$40.00");
        assert_eq!((sum.sessions, sum.unpriced, sum.tokens.total()), (2, 500, 2_000_500));
        assert_eq!(sum.buckets[1][index(Provider::Claude)].tokens, 1_000_000);
        assert_eq!(sum.models.iter().filter(|m| m.part.cost.is_none()).count(), 1);
        assert_eq!(sum.totals.figure(true), "$40.00*");
        assert_eq!(sum.buckets[1][index(Provider::Codex)].figure(true), "Unavailable");
        assert_eq!(Part::combine(&sum.buckets[1]).figure(true), "$20.00*");
        let only = summarize(&rows, Some(Provider::Codex), period, now);
        assert_eq!(only.sessions, 1);
        assert_eq!(only.totals.figure(true), "Unavailable");
    }

    #[test]
    fn cost_and_token_pages_render_narrow_and_wide() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let store = core.store.lock().unwrap();
        let mut app = App::new(core.clone(), store, Default::default());
        let now = crate::core::unix_now();
        app.spend.set_rows(vec![row(Provider::Claude, "a", now, "claude-opus-5-6", 5_000), row(Provider::Agy, "b", now - 30 * 3600, "no-such-model", 700)]);
        for width in [202.0, 340.0, 1100.0] {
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
    fn spend_skeleton_keeps_the_chart_and_section_positions() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let store = core.store.lock().unwrap();
        let mut app = App::new(core, store, Default::default());
        let now = crate::core::unix_now();
        app.spend.only = Some(Provider::Claude);
        for width in [340.0, 1100.0] {
            for money in [false, true] {
                let ctx = egui::Context::default();
                crate::theme::install(&ctx);
                ctx.all_styles_mut(|style| style.animation_time = 0.0);
                let draw = |app: &mut App| {
                    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1400.0))), ..Default::default() };
                    let out = ctx.run_ui(input, |ui| app.spend_page(ui, money));
                    let positions: HashMap<_, _> = out.shapes.iter().filter_map(|shape| match &shape.shape {
                        Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos)),
                        _ => None,
                    }).collect();
                    let placeholders = out.shapes.iter().filter(|shape| matches!(&shape.shape, Shape::Rect(rect) if rect.fill == p().tint)).count();
                    (positions, placeholders)
                };
                {
                    let mut loading = app.spend.shared.lock().unwrap();
                    (loading.rows, loading.loading) = (None, true);
                }
                let (skeleton, placeholders) = draw(&mut app);
                assert!(placeholders > 20);
                {
                    let mut loading = app.spend.shared.lock().unwrap();
                    loading.finish(Ok(vec![row(Provider::Claude, "a", now, "claude-opus-5-6", 5_000)]));
                }
                let (ready, _) = draw(&mut app);
                let below_legend = (width > 340.0).then_some("Breakdown");
                for label in [if money { "Daily cost" } else { "Daily processed tokens" }, "Totals"].into_iter().chain(below_legend) {
                    assert!((skeleton[label] - ready[label]).length() <= 2.0, "{width} {money} {label}: {:?} → {:?}", skeleton[label], ready[label]);
                }
            }
        }
    }

    #[test]
    fn a_queued_refresh_survives_failure_and_keeps_the_last_rows() {
        let dir = crate::core::tests::TestDir::new();
        let mut loaded = Loaded::default();
        let mut pending = true;
        assert!(loaded.begin(&mut pending));
        loaded.finish(Ok(vec![row(Provider::Codex, "first", 1, "gpt-6.2-sol", 3)]));
        pending = true;
        assert!(loaded.begin(&mut pending));
        pending = true;
        assert!(!loaded.begin(&mut pending));
        loaded.finish(read_rows(|| panic!("fixture panic")));
        assert_eq!(loaded.rows.as_ref().unwrap()[0].session, "first");
        assert!(loaded.error.is_some());
        assert!(pending);
        assert!(loaded.begin(&mut pending));
        loaded.finish(read_rows(|| scan_logs(None, &dir.core().store, 100)));
        assert_eq!(loaded.error.as_deref(), Some("The home folder is unavailable."));
        assert_eq!(loaded.rows.as_ref().unwrap()[0].session, "first");
        pending = true;
        assert!(loaded.begin(&mut pending));
        loaded.finish(Ok(Vec::new()));
        assert!(loaded.error.is_none());
        assert!(loaded.rows.as_ref().unwrap().is_empty());
    }

    #[test]
    fn a_summary_reuses_its_snapshot_until_the_filter_or_window_changes() {
        let now = 124 * 3600 + 30 * 60;
        let rows = Arc::new(vec![
            row(Provider::Claude, "first", now - DAY + 2, "claude-opus-5-6", u64::MAX),
            row(Provider::Codex, "second", now - DAY + 20, "gpt-6.2-sol", 3),
        ]);
        let mut spend = Spend::default();
        let period = Period::new(Range::Day, now);
        let first = spend.summary(rows.clone(), period, now);
        assert_eq!(first.totals.tokens, u64::MAX);
        assert_eq!(Part::combine(&first.buckets[0]).tokens, u64::MAX);
        spend.summary(rows.clone(), period, now + 1);
        assert_eq!(spend.summary.as_ref().unwrap().built_at, now);
        assert_eq!(spend.summary(rows.clone(), period, now + 3).totals.tokens, 3);
        spend.only = Some(Provider::Claude);
        assert_eq!(spend.summary(rows, period, now + 3).sessions, 0);
        let newer = Arc::new(vec![row(Provider::Claude, "new", now + 1, "claude-opus-5-6", 9)]);
        assert_eq!(spend.summary(newer, period, now + 3).totals.tokens, 9);
    }

    #[test]
    fn local_dates_and_repeat_hours_use_event_time() {
        use crate::github::parse_iso_utc;
        match std::env::var("LEO_TEST_USAGE_ZONE").as_deref() {
            Ok("Asia/Kolkata") => {
                let now = parse_iso_utc("2026-12-29T18:37:00Z").unwrap();
                let midnight = parse_iso_utc("2026-10-01T18:30:00Z").unwrap();
                assert_eq!(history_start(now), midnight);
                let rows = [
                    row(Provider::Claude, "outside", midnight - 60, "claude-opus-5-6", 99),
                    row(Provider::Claude, "inside", midnight + 60, "claude-opus-5-6", 10),
                ];
                let sum = summarize(&rows, None, Period::new(Range::Quarter, now), now);
                assert_eq!(sum.buckets[0][0].tokens, 10);
                assert_eq!(sum.sessions, 1);
            }
            Ok("America/New_York") => {
                let first = parse_iso_utc("2026-11-01T05:00:00Z").unwrap() / 3600;
                assert!(hour_name(first).ends_with("UTC−04:00"));
                assert!(hour_name(first + 1).ends_with("UTC−05:00"));
                assert!(!hour_name(first + 2).contains("UTC"));
            }
            _ => {
                for zone in ["Asia/Kolkata", "America/New_York"] {
                    let output = std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", "ui::spend::tests::local_dates_and_repeat_hours_use_event_time"])
                        .env("TZ", zone)
                        .env("LEO_TEST_USAGE_ZONE", zone)
                        .output().unwrap();
                    let report = String::from_utf8_lossy(&output.stdout);
                    assert!(output.status.success() && report.contains("1 passed"), "{zone}: {report}");
                }
            }
        }
    }

    #[test]
    fn figures_read_like_money_and_axes_stay_round() {
        assert_eq!(money(10_207.333), "$10,207.33");
        assert_eq!(money(0.0), "$0.00");
        assert_eq!(grouped(2_221), "2,221");
        assert_eq!((nice(0.0), nice(73.0), nice(230.0)), (1.0, 80.0, 400.0));
        let labels: HashSet<_> = (0..=4).map(|n| tick(f64::from(n) * 0.000025, true, 0.000025)).collect();
        assert_eq!(labels.len(), 5);
        let curve = smooth(&[pos2(0.0, 10.0), pos2(10.0, 0.0), pos2(20.0, 10.0), pos2(30.0, 10.0)]);
        assert!(curve.iter().all(|point| (0.0..=10.0).contains(&point.y)));
    }
}

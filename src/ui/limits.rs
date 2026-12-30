//! The usage icon at the foot of the sidebar and the window it opens.
use super::*;
use super::spend::Range;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum UsageTab {
    Cost,
    Tokens,
    #[default]
    Limits,
}

const TOP_THREADS: usize = 10;

type Window = (String, Option<f64>, Option<i64>);

fn shown_limits(st: &State, signed_in: [bool; 3]) -> Vec<(Provider, Vec<Window>)> {
    Provider::ALL
        .into_iter()
        .zip(signed_in)
        .map(|(provider, signed)| (provider, signed, plan_limits(st, provider)))
        .filter(|(_, signed, rows)| *signed || rows.iter().any(|(_, left, _)| left.is_some()))
        .map(|(provider, _, rows)| (provider, rows))
        .collect()
}

fn countdown(seconds: i64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds % 86_400 / 3600, seconds % 3600 / 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{}m", minutes.max(1))
    }
}

pub(super) fn plan_name(provider: Provider) -> &'static str {
    if provider == Provider::Agy { provider.label() } else { provider.short_label() }
}

fn reset_copy(left: f64, reset: Option<i64>, now: i64) -> String {
    let Some((at, wait)) = reset.map(|at| (at, at - now)).filter(|(_, wait)| *wait > 0) else { return String::new() };
    let used = (100.0 - left).round();
    let today = (wait < 86_400).then(|| clock(at));
    match (used > 0.0, today) {
        (true, Some(time)) => format!("+{used:.0}% in {} ({time})", countdown(wait)),
        (true, None) => format!("+{used:.0}% in {}", countdown(wait)),
        (false, Some(time)) => format!("Resets {time}"),
        (false, None) => format!("Resets in {}", countdown(wait)),
    }
}

fn pace_copy(left: f64, pace: f64) -> &'static str {
    match left - pace {
        over if over < -4.0 => "Ahead of pace",
        over if over > 4.0 => "Under pace",
        _ => "On pace",
    }
}

fn hatch(ui: &Ui, rect: egui::Rect, color: egui::Color32) {
    let paint = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let mut x = rect.left() - rect.height();
    let color = color.gamma_multiply(0.22);
    while x < rect.right() {
        paint.line_segment([egui::pos2(x, rect.bottom()), egui::pos2(x + rect.height(), rect.top())], Stroke::new(1.0, color));
        x += 7.0;
    }
}

fn limit_card(ui: &mut Ui, provider: Provider, window: &str, left: f64, reset: Option<i64>, now: i64) {
    let low = left <= LOW_PLAN_PERCENT;
    let pace = super::even_pace_left(window, reset, now);
    let words = pace.map(|pace| pace_copy(left, pace));
    let back = reset_copy(left, reset, now);
    let mut said = format!("{} {}: {left:.0}% left", plan_name(provider), plan_label(window));
    for more in [words.unwrap_or_default(), back.as_str()].into_iter().filter(|more| !more.is_empty()) {
        said.push_str(" · ");
        said.push_str(more);
    }
    let width = ui.available_width();
    let stacked = width < 460.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, if stacked { 128.0 } else { 94.0 }), Sense::hover());
    let paint = ui.painter();
    paint.rect(rect, 12, p().raised.gamma_multiply(0.45), Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
    let inside = rect.shrink2(egui::vec2(18.0, 16.0));
    paint.text(inside.left_top(), egui::Align2::LEFT_TOP, plan_label(window), egui::FontId::proportional(13.0), p().muted);
    let figure = paint.text(inside.left_top() + egui::vec2(0.0, 22.0), egui::Align2::LEFT_TOP, format!("{left:.0}%"), medium(31.0), if low { p().bad } else { p().text });
    let unit = paint.text(egui::pos2(figure.right() + 6.0, figure.bottom() - 6.0), egui::Align2::LEFT_BOTTOM, "left", egui::FontId::proportional(12.5), p().faint);
    if let Some(words) = words {
        let (glyph, color) = match words {
            "Ahead of pace" => (icon::TREND_UP, p().warn),
            "Under pace" => (icon::TREND_DOWN, p().good),
            _ => (icon::GAUGE, p().faint),
        };
        paint.text(egui::pos2(unit.right() + 6.0, unit.center().y), egui::Align2::LEFT_CENTER, glyph, icon_font(14.0), color);
    }
    let bar = if stacked {
        egui::Rect::from_min_max(egui::pos2(inside.left(), inside.bottom() - 30.0), inside.max)
    } else {
        egui::Rect::from_min_max(egui::pos2(inside.left() + 176.0, inside.center().y - 16.0), egui::pos2(inside.right(), inside.center().y + 16.0))
    };
    paint.rect_filled(bar, 7, p().tint.gamma_multiply(0.55));
    hatch(ui, bar.shrink(1.0), p().faint);
    let paint = ui.painter();
    if left > 0.0 {
        let fill = bar.with_max_x(bar.left() + bar.width() * (left.min(100.0) / 100.0) as f32);
        let color = if low { p().bad } else { provider_color(provider) };
        paint.rect_filled(fill, 7, color.lerp_to_gamma(p().page, 0.3));
    }
    let marker = pace.map(|pace| bar.left() + bar.width() * (pace / 100.0) as f32);
    if let Some(x) = marker {
        paint.vline(x, bar.y_range().expand(3.0), Stroke::new(2.0, p().text));
    }
    if let Some(wait) = reset.map(|at| at - now).filter(|wait| *wait > 0) {
        let label = paint.layout_no_wrap(countdown(wait), egui::FontId::proportional(11.5), p().text);
        let size = egui::vec2(label.size().x + 34.0, 22.0);
        let mut badge = egui::Rect::from_min_size(egui::pos2(bar.right() - size.x - 5.0, bar.center().y - 11.0), size);
        if let Some(x) = marker.filter(|x| badge.x_range().expand(4.0).contains(*x)) {
            badge = badge.translate(egui::vec2(x - 6.0 - badge.right(), 0.0));
        }
        paint.rect(badge, 6, p().page, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);
        paint.text(egui::pos2(badge.left() + 8.0, badge.center().y), egui::Align2::LEFT_CENTER, icon::ARROW_CLOCKWISE, icon_font(12.0), p().muted);
        paint.galley(egui::pos2(badge.left() + 26.0, badge.center().y - label.size().y / 2.0), label, p().text);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &said));
    response.on_hover_text(said.replace(" · ", "\n"));
}

fn standing(limits: &[(Provider, Vec<Window>)], now: i64) -> (&'static str, egui::Color32, String) {
    let mut worst: Option<(bool, f64, String)> = None;
    for (provider, rows) in limits {
        for (window, left, reset) in rows {
            let Some(left) = *left else { continue };
            let low = left <= LOW_PLAN_PERCENT;
            let ahead = super::even_pace_left(window, *reset, now).is_some_and(|pace| pace_copy(left, pace) == "Ahead of pace");
            if !(low || ahead) || worst.as_ref().is_some_and(|(was_low, was, _)| (*was_low, -was) >= (low, -left)) {
                continue;
            }
            let mut said = format!("{} {} has {left:.0}% left", plan_name(*provider), plan_label(window).to_lowercase());
            if let Some(wait) = reset.map(|at| at - now).filter(|wait| *wait > 0) {
                said.push_str(&format!(", resets in {}", countdown(wait)));
            }
            worst = Some((low, left, said));
        }
    }
    match worst {
        Some((true, _, said)) => (icon::WARNING, p().bad, said),
        Some((false, _, said)) => (icon::TREND_UP, p().warn, format!("{said}. Ahead of an even pace.")),
        None => (icon::CHECK_CIRCLE, p().good, "Every limit is on track".to_string()),
    }
}

fn provider_limits(ui: &mut Ui, provider: Provider, rows: &[Window], now: i64) {
    ui.horizontal(|ui| {
        ui.add(provider_logo(provider, 17.0));
        ui.label(RichText::new(plan_name(provider)).font(medium(15.0)).color(p().text));
    });
    ui.add_space(4.0);
    if rows.iter().all(|(_, left, _)| left.is_none()) {
        ui.label(RichText::new("No limits reported yet").size(12.0).color(p().muted));
    }
    for (window, left, reset) in rows {
        let Some(left) = *left else { continue };
        limit_card(ui, provider, window, left, *reset, now);
        ui.add_space(4.0);
    }
}

impl App {
    /// The one thing about plan use that stays in view.
    pub(super) fn usage_button(&mut self, ui: &mut Ui) {
        let signed_in = self.signed_in();
        let limits = shown_limits(&self.core.lock(), signed_in);
        let mut low = false;
        let mut lines = vec![];
        for (provider, rows) in &limits {
            for (window, left, _) in rows {
                low |= left.is_some_and(|n| n <= LOW_PLAN_PERCENT);
                let left = left.map_or_else(|| "unknown".into(), |n| format!("{n:.0}% left"));
                lines.push(format!("{} {}: {left}", plan_name(*provider), plan_label(window)));
            }
        }
        let tip = if lines.is_empty() { "Usage".to_string() } else { lines.join("\n") };
        let button = egui::Button::new(ico(icon::CHART_BAR).color(p().accent)).min_size(egui::vec2(30.0, 30.0)).frame_when_inactive(false);
        let response = ui.add(button);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if low { "Usage, a limit is nearly used up" } else { "Usage" }));
        self.hot.insert("usage", response.rect);
        if response.on_hover_text(tip).clicked() {
            self.open_usage();
        }
    }

    pub(super) fn open_usage(&mut self) {
        self.usage_window = Some(UsageTab::Limits);
        self.spend.stale = true;
        self.core.load_usage();
    }

    pub(super) fn usage_ui(&mut self, ctx: &egui::Context) {
        if self.usage_window.is_none() {
            return;
        }
        let screen = ctx.content_rect();
        let width = (screen.width() * 0.86).clamp(260.0, 1200.0).min(screen.width() - 16.0);
        let frame = Frame::new().fill(p().page).stroke(Stroke::new(1.0, p().line)).corner_radius(16).shadow(pop()).inner_margin(14);
        let shown = self.thread.clone();
        let mut tab = self.usage_window.unwrap_or_default();
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("usage-window")).frame(frame).show(ctx, |ui| {
            ui.set_width(width - 28.0);
            let wide = ui.available_width() >= 780.0;
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new("Usage").font(medium(14.0)).color(p().faint));
                ui.label(RichText::new("/").color(p().line));
                ui.scope(|ui| {
                    let widgets = &mut ui.visuals_mut().widgets;
                    widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                    widgets.inactive.bg_stroke = Stroke::NONE;
                    let only = self.spend.only.map_or("All providers", plan_name);
                    egui::ComboBox::from_id_salt("usage-provider").selected_text(RichText::new(only).font(medium(14.0)).color(p().text)).show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.spend.only, None, "All providers");
                        for provider in Provider::ALL {
                            ui.selectable_value(&mut self.spend.only, Some(provider), plan_name(provider));
                        }
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = toggle_button(ui, icon::X, "Close Usage", "", false).clicked();
                    if toggle_button(ui, icon::ARROW_CLOCKWISE, "Refresh usage", "", false).clicked() {
                        self.spend.stale = true;
                        self.core.load_usage();
                    }
                    if tab != UsageTab::Limits && self.spend.loading() {
                        ui.spinner();
                    }
                    if wide {
                        ui.add_space(8.0);
                        self.usage_tabs(ui, &mut tab);
                        if tab != UsageTab::Limits {
                            ui.add_space(8.0);
                            self.usage_range(ui);
                        }
                    }
                });
            });
            if !wide {
                ui.horizontal_wrapped(|ui| {
                    self.usage_tabs(ui, &mut tab);
                    if tab != UsageTab::Limits {
                        self.usage_range(ui);
                    }
                });
            }
            ui.separator();
            let tall = (screen.height() - if wide { 140.0 } else { 220.0 }).max(120.0);
            egui::ScrollArea::vertical().id_salt(("usage", tab as u8)).max_height(tall).min_scrolled_height(tall).auto_shrink([false, tab == UsageTab::Limits]).show(ui, |ui| {
                let room = ui.available_width();
                let column = (room - 24.0).min((room * 0.8).max(620.0)).min(if tab == UsageTab::Limits { 820.0 } else { 960.0 });
                let indent = (room - column) / 2.0;
                ui.horizontal_top(|ui| {
                    ui.add_space(indent);
                    ui.vertical(|ui| {
                        ui.set_width(column);
                        ui.add_space(18.0);
                        match tab {
                            UsageTab::Limits => self.usage_limits(ui),
                            UsageTab::Cost => self.spend_page(ui, true),
                            UsageTab::Tokens => {
                                self.spend_page(ui, false);
                                ui.add_space(20.0);
                                ui.separator();
                                ui.add_space(14.0);
                                ui.label(RichText::new("Threads in Leo").font(medium(14.0)).color(p().text));
                                ui.add_space(8.0);
                                self.thread_usage(ui);
                                ui.add_space(12.0);
                                self.usage_tokens(ui);
                            }
                        }
                        ui.add_space(16.0);
                    });
                });
            });
        });
        if close || modal.should_close() || self.thread != shown {
            self.usage_window = None;
        }
        ctx.request_repaint_after(Duration::from_secs(30));
    }

    fn usage_tabs(&mut self, ui: &mut Ui, tab: &mut UsageTab) {
        if choice(ui, tab, &[(UsageTab::Cost, "Cost"), (UsageTab::Tokens, "Tokens"), (UsageTab::Limits, "Limits")]) {
            self.usage_window = Some(*tab);
        }
    }

    fn usage_range(&mut self, ui: &mut Ui) {
        choice(ui, &mut self.spend.range, &[(Range::Day, "Past 24h"), (Range::Week, "7 days"), (Range::Month, "30 days"), (Range::Quarter, "90 days")]);
    }

    fn usage_limits(&mut self, ui: &mut Ui) {
        let signed_in = self.signed_in();
        let mut limits = shown_limits(&self.core.lock(), signed_in);
        limits.retain(|(provider, _)| self.spend.only.is_none_or(|only| only == *provider));
        if limits.is_empty() {
            ui.add(egui::Label::new(RichText::new("Sign in to a provider in Settings to see its limits.").color(p().muted)).wrap());
        }
        let now = crate::core::unix_now();
        if limits.iter().any(|(_, rows)| rows.iter().any(|(_, left, _)| left.is_some())) {
            let (glyph, color, said) = standing(&limits, now);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.label(RichText::new(glyph).font(icon_font(18.0)).color(color));
                ui.add(egui::Label::new(RichText::new(said).font(medium(15.0)).color(p().text)).wrap());
            });
            ui.add_space(22.0);
        }
        for (provider, rows) in limits {
            provider_limits(ui, provider, &rows, now);
            ui.add_space(22.0);
        }
        let (tracked, current) = {
            let st = self.core.lock();
            let tracked = Provider::ALL.into_iter().any(|provider| st.plan_use.week(provider).is_some_and(|week| week.reading.is_some()));
            let current = self.spend.only.or_else(|| st.threads.iter().find(|t| self.thread.as_ref() == Some(&t.id)).map(|t| t.provider));
            (tracked, current)
        };
        if tracked {
            ui.separator();
            ui.add_space(14.0);
            self.plan_use(ui, current);
        }
    }

    fn usage_tokens(&mut self, ui: &mut Ui) {
        let mut threads: Vec<(u64, String, String, Provider)> = vec![];
        for t in &self.core.lock().threads {
            let total = t.usage.input + t.usage.cached + t.usage.output;
            if total > 0 && self.spend.only.is_none_or(|only| only == t.provider) {
                threads.push((total, t.id.clone(), t.title.clone(), t.provider));
            }
        }
        threads.sort_by_key(|t| std::cmp::Reverse(t.0));
        ui.label(RichText::new("Threads that used the most").size(12.0).color(p().muted));
        ui.add_space(4.0);
        if threads.is_empty() {
            ui.label(RichText::new("Nothing yet.").color(p().muted));
        }
        for (total, id, title, provider) in threads.into_iter().take(TOP_THREADS) {
            let response = row(ui, &title, false, 0.0, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                ui.add(provider_logo(provider, 14.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(compact(total)).font(mono(11.0)).color(p().muted));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&title).color(p().text)).truncate());
                    });
                });
            });
            if response.clicked() {
                self.open_shared(&id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdowns_use_the_two_largest_units() {
        assert_eq!(countdown(6 * 86_400 + 17 * 3600), "6d 17h");
        assert_eq!(countdown(4 * 3600 + 57 * 60), "4h 57m");
        assert_eq!(countdown(20), "1m");
        let shown = shown_limits(&State::default(), [false, false, true]);
        assert_eq!(shown.iter().map(|(provider, _)| *provider).collect::<Vec<_>>(), [Provider::Agy]);
        let limits = vec![(Provider::Codex, vec![("5h".to_string(), Some(6.0), Some(3600)), ("7d".to_string(), Some(90.0), None)])];
        assert_eq!(standing(&limits, 0).2, "Codex session has 6% left, resets in 1h 0m");
        assert_eq!(standing(&[], 0).2, "Every limit is on track");
        assert_eq!(reset_copy(63.0, Some(5 * 86_400), 0), "+37% in 5d 0h");
        assert_eq!(reset_copy(100.0, Some(2 * 86_400), 0), "Resets in 2d 0h");
        assert_eq!(reset_copy(63.0, Some(10), 20), "");
        assert!(reset_copy(2.0, Some(6_060), 0).starts_with("+98% in 1h 41m ("));
        assert_eq!([pace_copy(2.0, 34.0), pace_copy(78.0, 80.0), pace_copy(90.0, 50.0)], ["Ahead of pace", "On pace", "Under pace"]);
    }
}

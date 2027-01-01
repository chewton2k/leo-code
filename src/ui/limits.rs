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

#[derive(Default)]
pub(super) struct LimitRequests([bool; Provider::ALL.len()]);

impl LimitRequests {
    fn update(&mut self, signed: [bool; Provider::ALL.len()], only: Option<Provider>, refresh: bool) -> [bool; Provider::ALL.len()] {
        let eligible = std::array::from_fn(|n| signed[n] && only.is_none_or(|provider| provider == Provider::ALL[n]));
        let previous = std::mem::replace(&mut self.0, eligible);
        std::array::from_fn(|n| eligible[n] && (refresh || !previous[n]))
    }
}

fn shown_limits(st: &State, signed_in: [bool; Provider::ALL.len()]) -> Vec<(Provider, Vec<Window>)> {
    Provider::ALL
        .into_iter()
        .zip(signed_in)
        .filter(|(_, signed)| *signed)
        .map(|(provider, _)| (provider, widgets::reported_plan_limits(st, provider)))
        .collect()
}

fn expired(reset: Option<i64>, now: i64) -> bool {
    reset.is_some_and(|at| at <= now)
}

fn weekly_provider(only: Option<Provider>, current: Option<Provider>, available: &[Provider]) -> Option<Provider> {
    match only {
        Some(provider) => available.contains(&provider).then_some(provider),
        None => current.filter(|provider| available.contains(provider)).or_else(|| available.first().copied()),
    }
}

pub(super) fn countdown(seconds: i64) -> String {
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

fn limit_card(ui: &mut Ui, provider: Provider, window: &str, left: f64, reset: Option<i64>, now: i64, used: bool) {
    let low = left <= LOW_PLAN_PERCENT;
    let pace = super::even_pace_left(window, reset, now);
    let words = pace.map(|pace| pace_copy(left, pace));
    let back = reset_copy(left, reset, now);
    let mut said = format!("{} {}: {}", plan_name(provider), plan_label(window), limit_words(left, used));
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
    let (figure, unit) = limit_figure(left, used);
    let figure = paint.text(inside.left_top() + egui::vec2(0.0, 22.0), egui::Align2::LEFT_TOP, format!("{figure:.0}%"), medium(31.0), if low { p().bad } else { p().text });
    let unit = paint.text(egui::pos2(figure.right() + 6.0, figure.bottom() - 6.0), egui::Align2::LEFT_BOTTOM, unit, egui::FontId::proportional(12.5), p().faint);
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
    let fill = limit_fill(left, used);
    if fill > 0.0 {
        let fill = bar.with_max_x(bar.left() + bar.width() * (fill.min(100.0) / 100.0) as f32);
        let color = if low { p().bad } else { provider_color(provider) };
        paint.rect_filled(fill, 7, color.lerp_to_gamma(p().page, 0.3));
    }
    let marker = pace.map(|pace| bar.left() + bar.width() * (limit_fill(pace, used) / 100.0) as f32);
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

fn standing(limits: &[(Provider, Vec<Window>)], now: i64, used: bool) -> (&'static str, egui::Color32, String) {
    let mut worst: Option<(bool, f64, String)> = None;
    let mut complete = !limits.is_empty();
    for (provider, rows) in limits {
        for (window, left, reset) in rows {
            let Some(left) = left.filter(|left| left.is_finite() && !expired(*reset, now)) else {
                complete = false;
                continue;
            };
            let low = left <= LOW_PLAN_PERCENT;
            let ahead = super::even_pace_left(window, *reset, now).is_some_and(|pace| pace_copy(left, pace) == "Ahead of pace");
            if !(low || ahead) || worst.as_ref().is_some_and(|(was_low, was, _)| (*was_low, -was) >= (low, -left)) {
                continue;
            }
            let mut said = format!("{} {} {}", plan_name(*provider), plan_label(window).to_lowercase(), limit_says(left, used));
            if let Some(wait) = reset.map(|at| at - now).filter(|wait| *wait > 0) {
                said.push_str(&format!(", resets in {}", countdown(wait)));
            }
            worst = Some((low, left, said));
        }
    }
    match worst {
        Some((true, _, said)) => (icon::WARNING, p().bad, said),
        Some((false, _, said)) => (icon::TREND_UP, p().warn, format!("{said}. Ahead of an even pace.")),
        None if complete => (icon::CHECK_CIRCLE, p().good, "Every limit is on track".to_string()),
        None => (icon::INFO, p().muted, "Some limits are unavailable or stale".to_string()),
    }
}

fn provider_limits(ui: &mut Ui, provider: Provider, rows: &[Window], now: i64, used: bool) {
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
        if expired(*reset, now) {
            ui.label(RichText::new(format!("{} · Stale · {} at last reading", plan_label(window), limit_words(left, used))).size(12.0).color(p().muted));
        } else {
            limit_card(ui, provider, window, left, *reset, now, used);
        }
        ui.add_space(4.0);
    }
}

impl App {
    /// The one thing about plan use that stays in view.
    pub(super) fn usage_button(&mut self, ui: &mut Ui) {
        let signed_in = self.signed_in();
        let (limits, used) = {
            let st = self.core.lock();
            (shown_limits(&st, signed_in), st.settings.limits_used)
        };
        let now = crate::core::unix_now();
        let mut low = false;
        let mut lines = vec![];
        for (provider, rows) in &limits {
            for (window, left, reset) in rows {
                let stale = expired(*reset, now);
                low |= !stale && left.is_some_and(|n| n <= LOW_PLAN_PERCENT);
                let left = if stale { "stale".into() } else { left.map_or_else(|| "unknown".into(), |n| limit_words(n, used)) };
                lines.push(format!("{} {}: {left}", plan_name(*provider), plan_label(window)));
            }
        }
        let name = if low { "Usage, a limit is nearly used up" } else { "Usage" };
        let mut response = toggle_button(ui, icon::CHART_BAR, name, "", self.usage_window.is_some());
        self.hot.insert("usage", response.rect);
        if !lines.is_empty() {
            response = response.on_hover_text(lines.join("\n"));
        }
        if response.clicked() {
            self.open_usage();
        }
    }

    pub(super) fn open_usage(&mut self) {
        self.usage_window = Some(UsageTab::Limits);
        self.spend.stale = true;
        self.usage_requests = LimitRequests::default();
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
        let mut refresh = false;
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
                        menu_list(ui);
                        menu_pick(ui, &mut self.spend.only, None, "All providers");
                        for provider in Provider::ALL {
                            if menu_choice(ui, Some(provider_logo(provider, 14.0).into()), plan_name(provider), "", self.spend.only == Some(provider)).clicked() {
                                self.spend.only = Some(provider);
                            }
                        }
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = toggle_button(ui, icon::X, "Close Usage", "", false).clicked();
                    let busy = self.spend.loading() || Provider::ALL.iter().any(|&provider| self.core.plan_fetching(provider) == Some(false));
                    if reloading(ui, icon::ARROW_CLOCKWISE, busy, |ui| toggle_button(ui, icon::ARROW_CLOCKWISE, "Refresh usage", "", false)).clicked() {
                        self.spend.stale = true;
                        refresh = true;
                    }
                    if tab != UsageTab::Limits && self.spend.loading() {
                        ui.add(egui::Spinner::new().size(14.0)).on_hover_text("Reading this Mac's agent logs. The first time can take a minute.");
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
            let signed = self.signed_in();
            let requests = self.usage_requests.update(signed, self.spend.only, refresh);
            self.core.load_usage(requests);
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
                                ui.label(RichText::new("Threads in Leo · All time").font(medium(14.0)).color(p().text));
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
        let (mut limits, used) = {
            let st = self.core.lock();
            (shown_limits(&st, signed_in), st.settings.limits_used)
        };
        limits.retain(|(provider, _)| self.spend.only.is_none_or(|only| only == *provider));
        if limits.is_empty() {
            ui.add(egui::Label::new(RichText::new("Sign in to a provider in Settings to see its limits.").color(p().muted)).wrap());
        }
        let now = crate::core::unix_now();
        if limits.iter().any(|(_, rows)| rows.iter().any(|(_, left, _)| left.is_some())) {
            let (glyph, color, said) = standing(&limits, now, used);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.label(RichText::new(glyph).font(icon_font(18.0)).color(color));
                ui.add(egui::Label::new(RichText::new(said).font(medium(15.0)).color(p().text)).wrap());
            });
            ui.add_space(22.0);
        }
        for (provider, rows) in limits {
            provider_limits(ui, provider, &rows, now, used);
            ui.add_space(22.0);
        }
        let available: Vec<_> = Provider::ALL.into_iter().zip(signed_in).filter_map(|(provider, signed)| signed.then_some(provider)).collect();
        let (tracked, current) = {
            let st = self.core.lock();
            let tracked = available.iter().any(|&provider| st.plan_use.week(provider).is_some_and(|week| week.reading.is_some()));
            let current = self.usage_provider.or_else(|| st.threads.iter().find(|t| self.thread.as_ref() == Some(&t.id)).map(|t| t.provider));
            (tracked, current)
        };
        if tracked
            && let Some(provider) = weekly_provider(self.spend.only, current, &available)
        {
            ui.separator();
            ui.add_space(14.0);
            self.plan_use(ui, provider, self.spend.only.is_none().then_some(available.as_slice()));
        }
    }

    fn usage_tokens(&mut self, ui: &mut Ui) {
        let mut threads: Vec<(u64, String, String, Provider)> = vec![];
        for t in &self.core.lock().threads {
            let total = t.usage.input.saturating_add(t.usage.cached).saturating_add(t.usage.output);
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
    fn an_open_window_fetches_limits_when_sign_in_arrives() {
        let mut requests = LimitRequests::default();
        assert_eq!(requests.update([false; Provider::ALL.len()], None, false), [false; Provider::ALL.len()]);
        assert_eq!(requests.update([true, false, false, false], None, false), [true, false, false, false]);
        assert_eq!(requests.update([true, true, false, false], None, false), [false, true, false, false]);
        assert_eq!(requests.update([true, true, false, false], None, false), [false; Provider::ALL.len()]);
        assert_eq!(requests.update([true, true, false, false], Some(Provider::Codex), true), [false, true, false, false]);
    }

    #[test]
    fn standing_requires_fresh_readings_from_signed_in_providers() {
        let mut st = State {
            claude_limits: vec![("5h".into(), 99.0, Some(21_000)), ("7d".into(), 99.0, Some(620_000))],
            agy_limits: vec![("5h".into(), 1.0, Some(21_000))],
            ..Default::default()
        };
        let mut limits = shown_limits(&st, [false, false, true, false]);
        assert_eq!(limits.len(), 1);
        assert_eq!(standing(&limits, 20_000, false).2, "Some limits are unavailable or stale");
        st.agy_limits.push(("7d".into(), 1.0, Some(620_000)));
        limits = shown_limits(&st, [false, false, true, false]);
        assert_eq!(standing(&limits, 20_000, false).2, "Every limit is on track");
        assert_eq!(standing(&limits, 21_000, false).2, "Some limits are unavailable or stale");
        assert_eq!(limits[0].1[0].1, Some(99.0));
        assert!(expired(limits[0].1[0].2, 21_000));
    }

    #[test]
    fn a_weekly_selection_cannot_override_the_provider_filter() {
        let available = [Provider::Claude, Provider::Codex];
        assert_eq!(weekly_provider(None, Some(Provider::Claude), &available), Some(Provider::Claude));
        assert_eq!(weekly_provider(Some(Provider::Codex), Some(Provider::Claude), &available), Some(Provider::Codex));
        assert_eq!(weekly_provider(Some(Provider::Agy), Some(Provider::Claude), &available), None);
    }

    #[test]
    fn token_thread_sections_render_only_the_selected_provider() {
        let dir = crate::core::tests::TestDir::new();
        let (core, codex) = crate::core::tests::thread(&dir);
        let project = core.lock().thread(&codex).unwrap().project.clone();
        let claude = core.new_thread(&project, Provider::Claude, "default", None);
        core.edit(&codex, |t| {
            t.title = "Codex activity".into();
            t.usage.input = u64::MAX;
            t.usage.cached = 200;
        });
        core.edit(&claude, |t| {
            t.title = "Claude activity".into();
            t.usage.output = 500;
        });
        let store = core.store.lock().unwrap();
        let mut app = App::new(core.clone(), store, Default::default());
        app.thread = Some(codex);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for (provider, shown, hidden) in [
            (Provider::Claude, "Claude activity", "Codex activity"),
            (Provider::Codex, "Codex activity", "Claude activity"),
        ] {
            app.spend.only = Some(provider);
            let frame = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.thread_usage(ui);
                app.usage_tokens(ui);
            });
            let has = |label| frame.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == label));
            assert!(has(shown));
            assert!(!has(hidden));
            assert_eq!(has("This thread"), provider == Provider::Codex);
        }
    }

    #[test]
    fn countdowns_use_the_two_largest_units() {
        assert_eq!(countdown(6 * 86_400 + 17 * 3600), "6d 17h");
        assert_eq!(countdown(4 * 3600 + 57 * 60), "4h 57m");
        assert_eq!(countdown(20), "1m");
        let shown = shown_limits(&State::default(), [false, false, true, false]);
        assert_eq!(shown.iter().map(|(provider, _)| *provider).collect::<Vec<_>>(), [Provider::Agy]);
        let limits = vec![(Provider::Codex, vec![("5h".to_string(), Some(6.0), Some(3600)), ("7d".to_string(), Some(90.0), None)])];
        assert_eq!(standing(&limits, 0, false).2, "Codex session has 6% left, resets in 1h 0m");
        let (_, ink, said) = standing(&limits, 0, true);
        assert_eq!((ink, said.as_str()), (p().bad, "Codex session is 94% used, resets in 1h 0m"));
        for left in [0.0, 0.4, 2.5, 37.5, 99.6, 100.0] {
            let ((was, _), (used, _)) = (limit_figure(left, false), limit_figure(left, true));
            assert_eq!(was + used, 100.0, "{left}");
        }
        assert_eq!([limit_fill(30.0, false), limit_fill(30.0, true)], [30.0, 70.0]);
        assert_eq!(standing(&[], 0, false).2, "Some limits are unavailable or stale");
        assert_eq!(reset_copy(63.0, Some(5 * 86_400), 0), "+37% in 5d 0h");
        assert_eq!(reset_copy(100.0, Some(2 * 86_400), 0), "Resets in 2d 0h");
        assert_eq!(reset_copy(63.0, Some(10), 20), "");
        assert!(reset_copy(2.0, Some(6_060), 0).starts_with("+98% in 1h 41m ("));
        assert_eq!([pace_copy(2.0, 34.0), pace_copy(78.0, 80.0), pace_copy(90.0, 50.0)], ["Ahead of pace", "On pace", "Under pace"]);
    }
}

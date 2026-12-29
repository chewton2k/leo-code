//! The usage icon at the foot of the sidebar and the window it opens.
use super::*;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum UsageTab {
    #[default]
    Limits,
    Tokens,
}

const TOP_THREADS: usize = 10;

type Window = (String, Option<f64>, Option<i64>);

fn shown_limits(st: &State, signed_in: [bool; 3]) -> Vec<(Provider, Vec<Window>)> {
    Provider::ALL
        .into_iter()
        .zip(signed_in)
        .filter(|(provider, _)| st.settings.prefs(*provider).enabled)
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

const LIMIT_LABELS: f32 = 190.0;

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
    Frame::new().stroke(Stroke::new(1.0, p().line)).corner_radius(10).inner_margin(Margin::symmetric(16, 14)).show(ui, |ui| {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::hover());
        let paint = ui.painter();
        let ink = if low { p().bad } else { p().text };
        paint.text(rect.left_top(), egui::Align2::LEFT_TOP, plan_label(window), egui::FontId::proportional(13.0), p().text);
        let mut at = rect.left_bottom();
        at.x = paint.text(at, egui::Align2::LEFT_BOTTOM, format!("{left:.0}%"), medium(28.0), ink).right() + 8.0;
        at.x = paint.text(at - egui::vec2(0.0, 4.0), egui::Align2::LEFT_BOTTOM, "left", egui::FontId::proportional(12.0), p().muted).right() + 8.0;
        if let Some(words) = words {
            let glyph = match words {
                "Ahead of pace" => icon::TREND_UP,
                "Under pace" => icon::TREND_DOWN,
                _ => icon::GAUGE,
            };
            paint.text(egui::pos2(at.x, rect.bottom() - 4.0), egui::Align2::LEFT_BOTTOM, glyph, icon_font(14.0), p().muted);
        }

        let track = egui::Rect::from_min_max(egui::pos2(rect.left() + LIMIT_LABELS.min(rect.width() / 2.0), rect.center().y - 16.0), egui::pos2(rect.right(), rect.center().y + 16.0));
        let hatch = paint.with_clip_rect(track.intersect(paint.clip_rect()));
        hatch.rect_filled(track, 6, p().wash);
        let mut x = track.left() - track.height();
        while x < track.right() {
            hatch.line_segment([egui::pos2(x, track.bottom()), egui::pos2(x + track.height(), track.top())], Stroke::new(1.0, p().faint.gamma_multiply(0.3)));
            x += 8.0;
        }
        if left > 0.0 {
            let fill = track.with_max_x(track.left() + track.width() * (left.min(100.0) / 100.0) as f32);
            paint.rect_filled(fill, 6, if low { p().bad } else { provider_color(provider) }.gamma_multiply(0.6));
        }
        if let Some(pace) = pace {
            let x = track.left() + track.width() * (pace / 100.0) as f32;
            paint.vline(x, track.y_range(), Stroke::new(2.0, p().text));
        }
        if let Some(wait) = reset.map(|at| at - now).filter(|wait| *wait > 0) {
            let glyph = paint.layout_no_wrap(icon::ARROW_CLOCKWISE.into(), icon_font(11.0), p().muted);
            let time = paint.layout_no_wrap(countdown(wait), egui::FontId::proportional(11.0), p().text);
            let size = egui::vec2(glyph.size().x + time.size().x + 18.0, 20.0);
            let chip = egui::Rect::from_min_size(egui::pos2(track.right() - size.x - 6.0, track.center().y - 10.0), size);
            paint.rect_filled(chip, 5, p().page);
            let glyph_at = egui::pos2(chip.left() + 6.0, chip.center().y - glyph.size().y / 2.0);
            let time_at = egui::pos2(glyph_at.x + glyph.size().x + 6.0, chip.center().y - time.size().y / 2.0);
            paint.galley(glyph_at, glyph, p().muted);
            paint.galley(time_at, time, p().text);
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &said));
        response.on_hover_text(said.replace(" · ", "\n"));
    });
}

fn provider_limits(ui: &mut Ui, provider: Provider, rows: &[Window], now: i64) {
    ui.horizontal(|ui| {
        ui.add(provider_logo(provider, 16.0));
        ui.label(RichText::new(plan_name(provider)).font(medium(14.0)).color(p().text));
    });
    if rows.iter().all(|(_, left, _)| left.is_none()) {
        ui.label(RichText::new("No limits reported yet").size(12.0).color(p().muted));
    }
    for (window, left, reset) in rows {
        let Some(left) = *left else { continue };
        ui.add_space(4.0);
        limit_card(ui, provider, window, left, *reset, now);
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
        self.core.load_usage();
    }

    pub(super) fn usage_ui(&mut self, ctx: &egui::Context) {
        if self.usage_window.is_none() {
            return;
        }
        let screen = ctx.content_rect();
        let width = (screen.width() * 0.84).clamp(260.0, 1120.0).min(screen.width() - 16.0);
        let frame = Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(16).shadow(pop()).inner_margin(16);
        let shown = self.thread.clone();
        let mut tab = self.usage_window.unwrap_or_default();
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("usage-window")).frame(frame).show(ctx, |ui| {
            ui.set_width(width - 32.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Usage").font(medium(17.0)).color(p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = toggle_button(ui, icon::X, "Close Usage", "", false).clicked();
                    if toggle_button(ui, icon::ARROW_CLOCKWISE, "Refresh usage", "", false).clicked() {
                        self.core.load_usage();
                    }
                    ui.add_space(8.0);
                    if choice(ui, &mut tab, &[(UsageTab::Limits, "Limits"), (UsageTab::Tokens, "Tokens")]) {
                        self.usage_window = Some(tab);
                    }
                });
            });
            ui.separator();
            let tall = (screen.height() - 160.0).max(120.0);
            egui::ScrollArea::vertical().id_salt(tab == UsageTab::Tokens).max_height(tall).min_scrolled_height(tall).auto_shrink(false).show(ui, |ui| {
                let column = ui.available_width().min(860.0);
                let indent = (ui.available_width() - column) / 2.0;
                ui.horizontal_top(|ui| {
                    ui.add_space(indent);
                    ui.vertical(|ui| {
                        ui.set_width(column);
                        ui.add_space(12.0);
                        if tab == UsageTab::Limits {
                            self.usage_limits(ui);
                        } else {
                            let provider = self.thread_usage(ui);
                            for (salt, title) in [("usage-daily-plan", "Daily plan usage"), ("usage-all-tokens", "All token usage")] {
                                let disc_id = ui.id().with(salt);
                                let open = ui.ctx().data(|d| d.get_temp::<bool>(disc_id)).unwrap_or(true);
                                let openness = disclosure_openness(ui.ctx(), disc_id, open);
                                let resp = row_of(ui, 28.0, title, false, 0.0, |ui| {
                                    let (caret_rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                                    disclosure_caret(ui, caret_rect, openness, p().faint, 12.0);
                                    ui.label(RichText::new(title).font(medium(13.0)).color(p().text));
                                });
                                let next_open = if resp.clicked() { !open } else { open };
                                if next_open != open {
                                    ui.ctx().data_mut(|d| d.insert_temp(disc_id, next_open));
                                }
                                disclosure_body(ui, disc_id, next_open, |ui| {
                                    if salt == "usage-daily-plan" {
                                        self.plan_use(ui, provider);
                                    } else {
                                        self.usage_tokens(ui);
                                    }
                                });
                            }
                        }
                    });
                });
            });
        });
        if close || modal.should_close() || self.thread != shown {
            self.usage_window = None;
        }
        ctx.request_repaint_after(Duration::from_secs(30));
    }

    fn usage_limits(&mut self, ui: &mut Ui) {
        let signed_in = self.signed_in();
        let limits = shown_limits(&self.core.lock(), signed_in);
        if limits.is_empty() {
            ui.add(egui::Label::new(RichText::new("Sign in to a provider in Settings to see its limits.").color(p().muted)).wrap());
        }
        let now = crate::core::unix_now();
        for (provider, rows) in limits {
            provider_limits(ui, provider, &rows, now);
            ui.add_space(8.0);
        }
    }

    fn usage_tokens(&mut self, ui: &mut Ui) {
        let mut sums = [0u64; 3];
        let mut threads: Vec<(u64, String, String, Provider)> = vec![];
        for t in &self.core.lock().threads {
            let used = &t.usage;
            sums[0] += used.input;
            sums[1] += used.cached;
            sums[2] += used.output;
            let total = used.input + used.cached + used.output;
            if total > 0 {
                threads.push((total, t.id.clone(), t.title.clone(), t.provider));
            }
        }
        threads.sort_by_key(|t| std::cmp::Reverse(t.0));
        for (name, value) in [("Input", sums[0]), ("Cache read", sums[1]), ("Output", sums[2])] {
            super::thread::usage_row(ui, name, &compact(value));
        }
        ui.add_space(16.0);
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
        ui.add_space(8.0);
        ui.label(RichText::new("Counted on this Mac. Dollar costs are not recorded.").size(12.0).color(p().faint));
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
        assert_eq!(reset_copy(63.0, Some(5 * 86_400), 0), "+37% in 5d 0h");
        assert_eq!(reset_copy(100.0, Some(2 * 86_400), 0), "Resets in 2d 0h");
        assert_eq!(reset_copy(63.0, Some(10), 20), "");
        assert!(reset_copy(2.0, Some(6_060), 0).starts_with("+98% in 1h 41m ("));
        assert_eq!([pace_copy(2.0, 34.0), pace_copy(78.0, 80.0), pace_copy(90.0, 50.0)], ["Ahead of pace", "On pace", "Under pace"]);
    }
}

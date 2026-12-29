//! The usage icon at the foot of the sidebar and the window it opens.
use super::*;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum UsageTab {
    #[default]
    Limits,
    Week,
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

/// Percent that would be left now if the allowance were spent evenly until it resets.
fn even_pace(window: &str, reset: Option<i64>, now: i64) -> Option<f64> {
    let length = match window {
        "5h" => 5 * 3600,
        "7d" => 7 * 86_400,
        _ => return None,
    };
    let left = reset? - now;
    (left > 0).then(|| 100.0 * left.min(length) as f64 / length as f64)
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

fn hue(provider: Provider) -> egui::Color32 {
    match provider {
        Provider::Claude => p().orange,
        Provider::Codex => p().muted,
        Provider::Agy => p().merged,
    }
}

fn card(ui: &mut Ui, provider: Provider, (window, left, reset): &Window, now: i64) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 92.0), Sense::hover());
    let name = plan_label(window);
    let resets = reset.filter(|at| *at > now).map(|at| countdown(at - now));
    let pace = even_pace(window, *reset, now);
    let low = left.is_some_and(|n| n <= LOW_PLAN_PERCENT);
    let fast = left.zip(pace).is_some_and(|(left, pace)| left + 5.0 < pace);
    let spoken = format!(
        "{} {name}: {}{}",
        provider.short_label(),
        left.map_or_else(|| "unknown".into(), |n| format!("{n:.0}% left")),
        resets.as_ref().map_or_else(String::new, |r| format!(", resets in {r}")),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
    let painter = ui.painter();
    painter.rect_filled(rect, 12, p().ground);
    painter.rect_stroke(rect, 12, Stroke::new(1.0, p().line), egui::StrokeKind::Inside);

    let x = rect.left() + 16.0;
    painter.text(egui::pos2(x, rect.top() + 20.0), egui::Align2::LEFT_CENTER, name, medium(13.0), p().muted);
    let number = left.map_or_else(|| "?".to_string(), |n| format!("{n:.0}%"));
    let ink = if low { p().bad } else { p().text };
    let big = painter.text(egui::pos2(x, rect.top() + 48.0), egui::Align2::LEFT_CENTER, number, medium(28.0), ink);
    painter.text(egui::pos2(big.right() + 6.0, rect.top() + 52.0), egui::Align2::LEFT_CENTER, "left", medium(12.0), p().faint);
    let (word, color) = match (left, pace) {
        (None, _) => ("after its next reply", p().faint),
        (Some(_), _) if low => ("nearly used up", p().bad),
        (Some(_), None) => ("", p().faint),
        (Some(_), Some(_)) if fast => ("running fast", p().warn),
        (Some(_), Some(_)) => ("on pace", p().good),
    };
    painter.text(egui::pos2(x, rect.top() + 74.0), egui::Align2::LEFT_CENTER, word, medium(12.0), color);

    let bar = egui::Rect::from_min_max(egui::pos2(rect.left() + 148.0, rect.center().y - 14.0), egui::pos2(rect.right() - 16.0, rect.center().y + 14.0));
    painter.rect_filled(bar, 7, p().tint);
    let end = bar.left() + bar.width() * (left.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0) as f32;
    if left.is_some() {
        let spent = bar.with_min_x(end);
        let hatch = painter.with_clip_rect(spent);
        let mut at = spent.left() - bar.height();
        while at < spent.right() {
            hatch.line_segment([egui::pos2(at, bar.bottom()), egui::pos2(at + bar.height(), bar.top())], Stroke::new(1.0, p().line));
            at += 7.0;
        }
        if end > bar.left() {
            let fill = if low { p().bad } else { hue(provider) };
            painter.rect_filled(bar.with_max_x(end.max(bar.left() + 8.0)), 7, fill.gamma_multiply(0.6));
        }
    }
    if let Some(pace) = pace {
        let mark = bar.left() + (bar.width() - 2.0) * (pace / 100.0) as f32;
        painter.rect_filled(egui::Rect::from_min_size(egui::pos2(mark, bar.top() - 3.0), egui::vec2(2.0, bar.height() + 6.0)), 1, p().text);
    }
    if let Some(resets) = resets {
        let glyph = painter.layout_no_wrap(icon::ARROW_CLOCKWISE.into(), icon_font(11.0), p().muted);
        let text = painter.layout_no_wrap(resets, mono(11.0), p().text);
        let width = glyph.size().x + text.size().x + 20.0;
        let chip = egui::Rect::from_min_max(egui::pos2(bar.right() - width - 4.0, bar.center().y - 10.0), egui::pos2(bar.right() - 4.0, bar.center().y + 10.0));
        painter.rect_filled(chip, 6, p().raised);
        let x = chip.left() + 8.0;
        let after = x + glyph.size().x + 4.0;
        painter.galley(egui::pos2(x, chip.center().y - glyph.size().y / 2.0), glyph, p().muted);
        painter.galley(egui::pos2(after, chip.center().y - text.size().y / 2.0), text, p().text);
    }
}

impl App {
    /// The one thing about plan use that stays in view: it turns red when a window is nearly spent.
    pub(super) fn usage_button(&mut self, ui: &mut Ui) {
        let signed_in = self.signed_in();
        let limits = shown_limits(&self.core.lock(), signed_in);
        let mut low = false;
        let mut lines = vec![];
        for (provider, rows) in &limits {
            for (window, left, _) in rows {
                low |= left.is_some_and(|n| n <= LOW_PLAN_PERCENT);
                let left = left.map_or_else(|| "unknown".into(), |n| format!("{n:.0}% left"));
                lines.push(format!("{} {}: {left}", provider.short_label(), plan_label(window)));
            }
        }
        let tip = if lines.is_empty() { "Usage".to_string() } else { lines.join("\n") };
        let ink = if low { p().bad } else { p().faint };
        let button = egui::Button::new(ico(icon::CHART_BAR).color(ink)).min_size(egui::vec2(30.0, 30.0)).frame_when_inactive(false);
        let response = ui.add(button);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if low { "Usage, a limit is nearly used up" } else { "Usage" }));
        self.hot.insert("usage", response.rect);
        if response.on_hover_text(tip).clicked() {
            self.usage_window = Some(UsageTab::Limits);
            self.core.load_usage();
        }
    }

    pub(super) fn usage_ui(&mut self, ctx: &egui::Context) {
        let Some(mut tab) = self.usage_window else { return };
        let screen = ctx.content_rect();
        let width = (screen.width() - 96.0).clamp(320.0, 720.0);
        let height = (screen.height() - 128.0).clamp(240.0, 640.0);
        let frame = Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(16).shadow(pop()).inner_margin(20);
        let shown = self.thread.clone();
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("usage-window")).frame(frame).show(ctx, |ui| {
            ui.set_width(width - 40.0);
            ui.set_height(height - 40.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Usage").font(medium(18.0)).color(p().text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (glyph, label) in [(icon::X, "Close"), (icon::ARROW_CLOCKWISE, "Refresh")] {
                        let button = egui::Button::new(ico(glyph).color(p().muted)).min_size(egui::vec2(30.0, 30.0)).frame_when_inactive(false);
                        let response = ui.add(button);
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                        if response.on_hover_text(label).clicked() {
                            if label == "Close" {
                                close = true;
                            } else {
                                self.core.load_usage();
                            }
                        }
                    }
                });
            });
            ui.add_space(12.0);
            segmented(ui, &mut tab, &[(UsageTab::Limits, "Limits"), (UsageTab::Week, "This week"), (UsageTab::Tokens, "Tokens")], None);
            ui.add_space(16.0);
            egui::ScrollArea::vertical().id_salt(("usage-window", tab as u8)).auto_shrink(false).show(ui, |ui| match tab {
                UsageTab::Limits => self.usage_limits(ui),
                UsageTab::Week => {
                    let current = self.thread.as_ref().and_then(|id| self.core.lock().thread(id).map(|t| t.provider));
                    self.plan_use(ui, current);
                }
                UsageTab::Tokens => self.usage_tokens(ui),
            });
        });
        close |= modal.should_close() || self.thread != shown;
        self.usage_window = (!close).then_some(tab);
        ctx.request_repaint_after(Duration::from_secs(30));
    }

    fn usage_limits(&mut self, ui: &mut Ui) {
        let signed_in = self.signed_in();
        let limits = shown_limits(&self.core.lock(), signed_in);
        if limits.is_empty() {
            ui.label(RichText::new("Sign in to a provider in Settings to see its limits.").color(p().muted));
        }
        let now = crate::core::unix_now();
        for (provider, rows) in limits {
            ui.horizontal(|ui| {
                ui.add(provider_logo(provider, 16.0));
                ui.label(RichText::new(provider.label()).font(medium(14.0)).color(p().text));
            });
            ui.add_space(4.0);
            for window in &rows {
                card(ui, provider, window, now);
                ui.add_space(4.0);
            }
            ui.add_space(12.0);
        }
        ui.label(RichText::new("The white line is where you would be if you spent the allowance evenly.").size(12.0).color(p().faint));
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
    fn pace_is_the_share_of_the_window_still_to_come() {
        let now = 1_000_000;
        assert_eq!(even_pace("5h", Some(now + 3600), now), Some(20.0));
        assert_eq!(even_pace("7d", Some(now + 30 * 86_400), now), Some(100.0));
        assert_eq!(even_pace("5h", Some(now - 1), now), None);
        assert_eq!(even_pace("plan", Some(now + 60), now), None);
        assert_eq!(countdown(6 * 86_400 + 17 * 3600), "6d 17h");
        assert_eq!(countdown(4 * 3600 + 57 * 60), "4h 57m");
        assert_eq!(countdown(20), "1m");
    }
}

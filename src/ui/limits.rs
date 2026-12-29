//! The usage icon at the foot of the sidebar and the window it opens.
use super::*;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum UsageTab {
    #[default]
    Limits,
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

fn provider_limits(ui: &mut Ui, provider: Provider, rows: &[Window], now: i64) {
    let low = rows.iter().any(|(_, left, _)| left.is_some_and(|left| left <= LOW_PLAN_PERCENT));
    let known: Vec<_> = rows.iter().filter(|(_, left, _)| left.is_some()).collect();
    let summary = known.iter().filter_map(|(window, left, _)| {
        let left = (*left)?;
        Some(match window.as_str() {
            "5h" => format!("{left:.0}% left"),
            "7d" => format!("week {left:.0}%"),
            _ => format!("{} {left:.0}%", plan_label(window)),
        })
    }).collect::<Vec<_>>().join(" · ");
    ui.horizontal(|ui| {
        ui.add(provider_logo(provider, 16.0));
        ui.label(RichText::new(provider.short_label()).font(medium(14.0)).color(p().text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let text = if summary.is_empty() { "No limits reported yet" } else { &summary };
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(if low { p().bad } else { p().muted })).truncate())
                .on_hover_text(text);
        });
    });
    if known.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let width = (ui.available_width() + gap) / known.len() as f32 - gap;
        for (window, left, reset) in known {
            let left = left.unwrap_or_default();
            let name = plan_label(window);
            let mut tip = format!("{name}: {left:.0}% left");
            if let Some(at) = reset.filter(|at| *at > now) {
                tip.push_str(&format!(" · Resets in {}", countdown(at - now)));
            }
            if let Some(pace) = even_pace(window, *reset, now) {
                tip.push_str(&format!(" · Even pace: {pace:.0}% left"));
            }
            let (rect, response) = ui.allocate_exact_size(egui::vec2(width.max(0.0), 5.0), Sense::hover());
            plan_bar(ui, rect, left);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &tip));
            response.on_hover_text(tip);
        }
    });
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
        let width = (screen.width() - 32.0).clamp(260.0, 430.0);
        let frame = Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(16).shadow(pop()).inner_margin(16);
        let shown = self.thread.clone();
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
                });
            });
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height((screen.height() - 120.0).max(120.0)).auto_shrink([false, true]).show(ui, |ui| {
                self.usage_limits(ui);
                ui.separator();
                let provider = self.thread_usage(ui);
                for (salt, title) in [("usage-daily-plan", "Daily plan usage"), ("usage-all-tokens", "All token usage")] {
                    let disc_id = ui.id().with(salt);
                    let open = ui.ctx().data(|d| d.get_temp::<bool>(disc_id)).unwrap_or(false);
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

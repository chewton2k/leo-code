use super::*;

const MAX_TOASTS: usize = 3;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    #[default]
    Info,
    Good,
    Ask,
    Warn,
    Bad,
}

impl Tone {
    fn look(self) -> (&'static str, egui::Color32) {
        match self {
            Self::Info => (icon::INFO, p().link),
            Self::Good => (icon::CHECK, p().good),
            Self::Ask => (icon::WARNING, p().warn),
            Self::Warn => (icon::WARNING, p().warn),
            Self::Bad => (icon::X, p().bad),
        }
    }
}

pub(super) struct Toast {
    pub(super) tone: Tone,
    provider: Option<Provider>,
    pub(super) text: String,
    pub(super) action: Option<(String, ToastAction)>,
    born: Instant,
    leaving: Option<Instant>,
}

pub(super) enum ToastAction {
    OpenThread(String),
    OpenRemoteThread { mac_id: String, thread_id: String },
    Restart(PathBuf), Unarchive(String),
    Unsettle(Vec<String>),
    Unsnooze(String, bool),
    PutLater(String, (String, crate::state::Later)),
    Refile(crate::core::folders::Refile),
    UndoMove(Box<crate::core::moves::Moved>),
    OpenProject(String),
    ShowImport,
    Pull(String),
    UndoDiscard(Box<diff::Undo>),
    Copy(String),
}

impl Toast {
    fn expires(&self) -> Option<Instant> {
        if self.tone == Tone::Bad {
            return None;
        }
        Some(self.born + Duration::from_millis(if self.action.is_some() { 10_000 } else { 4_000 }))
    }

    fn done(&self, now: Instant, animate: bool) -> bool {
        let out = if animate { Duration::from_secs_f32(BASE) } else { Duration::ZERO };
        let leave_at = self.leaving.or_else(|| self.expires());
        leave_at.is_some_and(|at| now >= at + out)
    }

    fn alpha(&self, ctx: &egui::Context, now: Instant) -> (f32, i8) {
        let animate = ctx.global_style().animation_time > 0.0;
        if !animate {
            let expired = self.leaving.or_else(|| self.expires()).is_some_and(|at| now >= at);
            return (if expired { 0.0 } else { 1.0 }, 0);
        }
        let enter = reveal(ctx, self.born, SLOW);
        let leave_at = self.leaving.or_else(|| self.expires());
        let exit = match leave_at {
            Some(at) if now >= at => {
                let t = ((now - at).as_secs_f32() / BASE).clamp(0.0, 1.0);
                if t < 1.0 {
                    ctx.request_repaint();
                }
                1.0 - egui::emath::easing::cubic_out(t)
            }
            Some(at) => {
                ctx.request_repaint_after(at - now);
                1.0
            }
            None => 1.0,
        };
        let opacity = (enter * exit).clamp(0.0, 1.0);
        let lift_y = ((1.0 - enter) * 14.0).round() as i8;
        (opacity, lift_y)
    }
}

pub(super) fn decimal_size(bytes: u64) -> String {
    if bytes >= 999_500_000 { format!("{:.1} GB", bytes as f64 / 1e9) } else { format!("{} MB", ((bytes as f64 / 1e6).round() as u64).max(1)) }
}

fn removed_text(copies: usize, bytes: u64, in_use: usize) -> String {
    let words = if copies == 1 { "copy" } else { "copies" };
    match (copies, in_use) {
        (0, 1) => "This copy is in use.".into(),
        (0, _) => "These copies are in use.".into(),
        (_, 0) if bytes == 0 => format!("Removed {copies} {words}"),
        (_, 0) => format!("Removed {copies} {words}, {}", decimal_size(bytes)),
        (_, 1) => format!("Removed {copies} {words}. 1 is in use."),
        _ => format!("Removed {copies} {words}. {in_use} are in use."),
    }
}

impl App {
    pub(super) fn toast(&mut self, text: impl Into<String>) {
        self.toast_as(Tone::Info, text);
    }

    pub(super) fn toast_as(&mut self, tone: Tone, text: impl Into<String>) {
        self.push_toast(Toast { tone, provider: None, text: text.into(), action: None, born: Instant::now(), leaving: None });
    }

    pub(super) fn toast_usage(&mut self, text: String, left: f64) {
        let lower = text.to_lowercase();
        let provider = Provider::ALL.into_iter().find(|p| lower.starts_with(p.name()));
        let tone = if left.round() <= 0.0 { Tone::Bad } else { Tone::Warn };
        self.push_toast(Toast { tone, provider, text, action: None, born: Instant::now(), leaving: None });
    }

    pub(super) fn show_settled_pulls(&mut self) {
        for (thread, number) in self.core.take_settled_pulls() {
            self.refresh_side();
            self.toast_with_action(format!("Merged #{number}. Thread settled."), "Keep open", ToastAction::Unsettle(vec![thread])).tone = Tone::Good;
        }
    }

    pub(super) fn show_cleanup_notes(&mut self) {
        use crate::core::copies::{CHANGED, CleanupNote};
        let (mut failed, mut kept, mut removed) = (vec![], false, vec![]);
        for note in self.core.take_cleanup_notes() {
            match note {
                CleanupNote::Failed(why, output) => failed.push((why, output)),
                CleanupNote::Kept => kept = true,
                CleanupNote::Removed { copies, bytes, in_use } => removed.push((copies, bytes, in_use)),
            }
        }
        if let Some((why, _)) = failed.first() {
            let what = if why.starts_with("timed out") { "took too long" } else { "failed" };
            let copies = if failed.len() > 1 { "copies were" } else { "copy was" };
            let text = format!("Clean-up command {what}. The {copies} removed anyway.");
            let error = failed.iter().map(|(why, output)| format!("{why}\n{output}").trim().to_string()).collect::<Vec<_>>().join("\n\n");
            self.toast_with_action(text, "Copy error", ToastAction::Copy(error)).tone = Tone::Warn;
        }
        if kept {
            self.toast_as(Tone::Warn, CHANGED);
        }
        for (copies, bytes, in_use) in removed {
            self.toast(removed_text(copies, bytes, in_use));
        }
    }

    pub(super) fn toast_quit_shortcut(&mut self) {
        let hint = if cfg!(target_os = "macos") {
            "Hold ⌘Q or press it twice quickly to quit"
        } else {
            "Hold Ctrl+Q or press it twice quickly to quit"
        };
        self.toasts.retain(|toast| toast.text != hint);
        self.toast(hint);
    }

    pub(super) fn toast_with_action(&mut self, text: impl Into<String>, label: impl Into<String>, action: ToastAction) -> &mut Toast {
        self.push_toast(Toast { tone: Tone::Info, provider: None, text: text.into(), action: Some((label.into(), action)), born: Instant::now(), leaving: None })
    }

    fn push_toast(&mut self, toast: Toast) -> &mut Toast {
        if self.toasts.len() >= MAX_TOASTS {
            let evict = self
                .toasts
                .iter()
                .position(|t| t.tone != Tone::Bad && !matches!(t.action, Some((_, ToastAction::UndoDiscard(_)))))
                .or_else(|| self.toasts.iter().position(|t| !matches!(t.action, Some((_, ToastAction::UndoDiscard(_))))))
                .unwrap_or(0);
            self.toasts.remove(evict);
        }
        self.toasts.push(toast);
        self.toasts.last_mut().expect("just pushed")
    }

    pub(super) fn draw_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let animate = ctx.global_style().animation_time > 0.0;
        let mut toasts = std::mem::take(&mut self.toasts);
        toasts.retain(|toast| {
            !toast.done(now, animate)
                && !matches!(&toast.action, Some((_, ToastAction::OpenThread(id))) if self.showing(id))
                && !matches!(
                    &toast.action,
                    Some((_, ToastAction::OpenRemoteThread { mac_id, thread_id }))
                        if self.thread_view_visible() && self.remote_ui.selected_thread() == Some((mac_id.as_str(), thread_id.as_str()))
                )
        });
        self.toasts = toasts;
        if self.toasts.is_empty() {
            return;
        }

        let content = ctx.content_rect();
        let overlay = ctx.viewport_rect().width() < changes::OVERLAY_BELOW;
        let remote_on = self.remote_open() && !self.page_open();
        let (panel, overview, terminal) = {
            let st = self.core.lock();
            let local = !remote_on && !self.page_open();
            let panel = if local && !self.editor.expanded && !overlay && self.show_changes { st.settings.changes_width.unwrap_or(360.0) } else { 0.0 };
            let overview = if panel == 0.0 && !self.page_open() && self.side.card { details::CARD_WIDTH } else { 0.0 };
            let terminal = if local && self.show_terminal { st.settings.terminal_height.unwrap_or(300.0) } else { 0.0 };
            (panel, overview, terminal)
        };
        let commit_box = self.hot.get("commit-box").or(self.hot.get("pr-composer")).filter(|_| panel == 0.0);
        let composer = commit_box.or(self.hot.get("composer")).copied();
        let (max_width, right_offset, bottom_offset) = place(content, composer, panel, overview, terminal);
        let mut clicked = None;
        let mut dismissed = None;
        egui::Area::new(egui::Id::new("toasts"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, [-right_offset, -bottom_offset])
            .constrain_to(content)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_width(max_width);
                ui.spacing_mut().item_spacing.y = 8.0;
                for (index, toast) in self.toasts.iter().enumerate() {
                    let (progress, lift_y) = toast.alpha(ctx, now);
                    ui.scope(|ui| {
                        ui.set_opacity(progress);
                        let (glyph, color) = toast.tone.look();
                        card(p().raised)
                            .corner_radius(12)
                            .stroke(Stroke::new(1.0, p().line))
                            .inner_margin(Margin::symmetric(12, 10))
                            .outer_margin(Margin { top: lift_y, bottom: 0, ..Margin::ZERO })
                            .shadow(pop())
                            .show(ui, |ui| {
                                ui.set_width(max_width - 26.0);
                                if let Some((label, ToastAction::Restart(_))) = &toast.action {
                                    ui.horizontal(|ui| {
                                        badge(ui, toast.provider, glyph, color);
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if close_button(ui, "Dismiss", false, 24.0).clicked() {
                                                dismissed = Some(index);
                                            }
                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                ui.add(egui::Label::new(RichText::new(&toast.text).font(medium(13.0)).color(p().text)).wrap());
                                            });
                                        });
                                    });
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(30.0);
                                        if ui.add(primary_button(label)).clicked() {
                                            clicked = Some(index);
                                        }
                                    });
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        ui.set_min_height(24.0);
                                        badge(ui, toast.provider, glyph, color);
                                        let action_w = toast.action.as_ref().map_or(0.0, |(label, _)| {
                                            ui.painter().layout_no_wrap(label.clone(), medium(12.0), p().text).size().x
                                                + 2.0 * ui.spacing().button_padding.x
                                                + 8.0
                                        });
                                        let controls_w = action_w + 24.0 + 8.0;
                                        let (title, detail) = toast.text.split_once(" — ").unwrap_or((&toast.text, ""));
                                        let text_max = (ui.available_width() - controls_w).max(40.0);
                                        ui.vertical(|ui| {
                                            ui.set_width(text_max);
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            if detail.is_empty() {
                                                ui.add_space(7.0);
                                            }
                                            wrapped(ui, title, medium(13.0), p().text, 3).on_hover_text(&toast.text);
                                            if !detail.is_empty() {
                                                wrapped(ui, detail, egui::FontId::proportional(12.0), p().faint, 4).on_hover_text(&toast.text);
                                            }
                                        });
                                        if let Some((label, action)) = &toast.action {
                                            let button = ui.add(secondary_button(label).min_size(egui::vec2(0.0, 24.0)));
                                            if matches!(action, ToastAction::UndoDiscard(_)) {
                                                self.hot.insert("undo-discard", button.rect);
                                            }
                                            if button.clicked() {
                                                clicked = Some(index);
                                            }
                                        }
                                        let close = close_button(ui, "Dismiss", false, 24.0);
                                        if close.clicked() {
                                            dismissed = Some(index);
                                        }
                                    });
                                }
                            });
                    });
                }
            });

        if let Some(index) = clicked {
            match self.toasts.remove(index).action {
                Some((_, ToastAction::OpenThread(id))) => self.reveal_thread(id),
                Some((_, ToastAction::OpenRemoteThread { mac_id, thread_id })) => {
                    self.open_remote_thread(mac_id, thread_id);
                    self.show_shortcuts = false;
                    self.close_palette();
                }
                Some((_, ToastAction::Restart(bundle))) => self.restart_into(ctx, bundle),
                Some((_, ToastAction::Unsettle(ids))) => { for id in ids { self.core.set_settled(&id, false); } }
                Some((_, ToastAction::Unsnooze(id, settled))) => {
                    self.core.undo_snooze(&id, settled);
                    self.pinned_at = Some((id, Instant::now()));
                }
                Some((_, ToastAction::PutLater(thread, later))) => self.core.put_later(&thread, later),
                Some((_, ToastAction::Refile(undo))) => self.core.undo_refile(undo),
                Some((_, ToastAction::UndoMove(moved))) => self.undo_move(&moved),
                Some((_, ToastAction::Unarchive(id))) => self.core.set_archived(&id, false),
                Some((_, ToastAction::OpenProject(id))) => self.select_project(id),
                Some((_, ToastAction::ShowImport)) => self.open_project(),
                Some((_, ToastAction::Pull(path))) => self.start_pull(ctx, path),
                Some((label, ToastAction::UndoDiscard(undo))) if !self.start_review(ctx, diff::Work::Undo((*undo).clone())) => {
                    let text = format!("Git is busy — {} is still discarded", undo.request.target.path);
                    self.toast_with_action(text, label, ToastAction::UndoDiscard(undo));
                }
                Some((_, ToastAction::UndoDiscard(_))) => {}
                Some((_, ToastAction::Copy(text))) => ctx.copy_text(text),
                None => {}
            }
            ctx.request_repaint();
        } else if let Some(index) = dismissed {
            if animate {
                self.toasts[index].leaving.get_or_insert(now);
            } else {
                self.toasts.remove(index);
            }
            ctx.request_repaint();
        }
    }
}

fn badge(ui: &mut Ui, provider: Option<Provider>, glyph: &str, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(22.0), Sense::hover());
    let Some(provider) = provider else {
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, icon_font(17.0), color);
        return;
    };
    provider_logo(provider, 16.0).paint_at(ui, egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(16.0)));
    let corner = rect.right_bottom() - egui::vec2(4.0, 4.0);
    ui.painter().circle_filled(corner, 5.5, p().raised);
    ui.painter().circle_filled(corner, 3.5, color);
}

fn wrapped(ui: &mut Ui, text: &str, font: egui::FontId, color: egui::Color32, rows: usize) -> egui::Response {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, ui.available_width());
    job.wrap.max_rows = rows;
    ui.add(egui::Label::new(job))
}

/// Width and offsets from the bottom right: the empty margin beside the composer when a toast fits there, else above it.
fn place(content: egui::Rect, composer: Option<egui::Rect>, panel: f32, card: f32, terminal: f32) -> (f32, f32, f32) {
    let widest = (content.width() - 32.0).clamp(160.0, 340.0);
    let highest = (content.height() - 120.0).max(16.0);
    let edge = panel + 16.0;
    let Some(composer) = composer else {
        return (widest, edge, (terminal + 16.0).min(highest));
    };
    let margin = content.right() - edge - composer.right() - 12.0;
    if margin >= 240.0 {
        return (widest.min(margin), edge, (content.bottom() - composer.bottom() + 12.0).clamp(16.0, highest));
    }
    let beside_card = if content.width() - card >= widest + 32.0 { card } else { 0.0 };
    (widest, edge + beside_card, (content.bottom() - composer.top() + 8.0).clamp(16.0, highest))
}

#[cfg(test)]
impl App {
    pub(super) fn shown_toast(&self, part: &str) -> bool {
        self.toasts.iter().any(|t| t.text.contains(part))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_copies_are_counted_in_words() {
        let said = [(4, 3_170_000_000, 0), (1, 640_200_000, 0), (3, 1, 1), (0, 0, 1), (2, 0, 2)].map(|(copies, bytes, in_use)| removed_text(copies, bytes, in_use));
        assert_eq!(said, ["Removed 4 copies, 3.2 GB", "Removed 1 copy, 640 MB", "Removed 3 copies. 1 is in use.", "This copy is in use.", "Removed 2 copies. 2 are in use."]);
        assert_eq!([0, 999_400_000, 999_600_000].map(decimal_size), ["1 MB", "999 MB", "1.0 GB"]);
    }

    #[test]
    fn action_extends_toast_lifetime_and_errors_stay() {
        let born = Instant::now();
        let mut toast = Toast { tone: Tone::Info, provider: None, text: String::new(), action: None, born, leaving: None };
        assert_eq!(toast.expires().unwrap() - born, Duration::from_millis(4000));
        assert!(!toast.done(born + Duration::from_millis(4100), true));
        assert!(toast.done(born + Duration::from_millis(4200), true));
        assert!(toast.done(born + Duration::from_millis(4000), false));

        toast.action = Some(("Open".into(), ToastAction::OpenThread("thread".into())));
        assert_eq!(toast.expires().unwrap() - born, Duration::from_secs(10));

        toast.tone = Tone::Bad;
        assert!(toast.expires().is_none());
    }

    #[test]
    fn action_toasts_are_capped_and_stay_compact() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        for i in 0..8 {
            app.toast_with_action(format!("Archived “Thread {i} with a reasonably long title”"), "Undo", ToastAction::Unarchive(format!("t{i}")));
        }
        assert_eq!(app.toasts.len(), MAX_TOASTS);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 780.0))),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| app.draw_toasts(ui.ctx()));
        for shape in &out.shapes {
            if let egui::Shape::Rect(r) = &shape.shape {
                assert!(r.rect.height() < 180.0, "toast rect stretched unexpectedly: {:?}", r.rect);
            }
        }
    }

    #[test]
    fn a_short_toast_sits_bottom_right_above_the_composer() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.toast("Copied path");
        app.toasts[0].born -= Duration::from_secs(1);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 780.0));
        let mut shown = Vec::new();
        for _ in 0..3 {
            app.hot.insert("composer", egui::Rect::from_min_max(egui::pos2(200.0, 600.0), egui::pos2(1000.0, 780.0)));
            let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| app.draw_toasts(ui.ctx()));
            fn cards(shape: &egui::Shape, found: &mut Vec<egui::Rect>) {
                match shape {
                    egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| cards(shape, found)),
                    egui::Shape::Rect(r) if r.fill == p().raised => found.push(r.rect),
                    _ => {}
                }
            }
            shown.clear();
            out.shapes.iter().for_each(|clipped| cards(&clipped.shape, &mut shown));
        }
        let card = shown[0];
        assert!(card.width() <= 340.0, "{card:?}");
        assert!(card.right() > 1100.0 && card.bottom() <= 600.0 && card.bottom() > 570.0, "{card:?}");
    }

    #[test]
    fn a_toast_uses_the_margin_beside_the_composer_and_goes_above_it_without_one() {
        let content = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1440.0, 900.0));
        let composer = |right| Some(egui::Rect::from_min_max(egui::pos2(300.0, 700.0), egui::pos2(right, 900.0)));
        let (width, right, bottom) = place(content, composer(1140.0), 0.0, 260.0, 0.0);
        assert!(content.right() - right - width >= 1140.0, "covers the composer: {width} {right}");
        assert_eq!(bottom, 16.0);
        let (_, _, bottom) = place(content, composer(1300.0), 0.0, 0.0, 0.0);
        assert_eq!(bottom, 208.0);
        assert_eq!(place(content, None, 0.0, 0.0, 300.0).2, 316.0);
    }
}

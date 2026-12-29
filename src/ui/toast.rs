use super::*;

const MAX_TOASTS: usize = 3;

#[derive(Default, Clone, Copy)]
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
            Self::Good => (icon::CHECK_CIRCLE, p().good),
            Self::Ask => (icon::BELL_RINGING, p().agent),
            Self::Warn => (icon::WARNING, p().warn),
            Self::Bad => (icon::WARNING_CIRCLE, p().bad),
        }
    }
}

pub(super) struct Toast {
    pub(super) tone: Tone,
    provider: Option<Provider>,
    text: String,
    action: Option<(String, ToastAction)>,
    born: Instant,
}

pub(super) enum ToastAction {
    OpenThread(String),
    OpenRemoteThread { mac_id: String, thread_id: String },
    Restart(PathBuf), Unarchive(String),
    OpenProject(String),
    ShowImport,
    UndoDiscard(Box<diff::Undo>),
}

impl Toast {
    fn expires(&self) -> Instant {
        self.born + Duration::from_millis(if self.action.is_some() { 10_000 } else { 3_500 })
    }
}

impl App {
    pub(super) fn toast(&mut self, text: impl Into<String>) {
        self.toast_as(Tone::Info, text);
    }

    pub(super) fn toast_as(&mut self, tone: Tone, text: impl Into<String>) {
        self.push_toast(Toast { tone, provider: None, text: text.into(), action: None, born: Instant::now() });
    }

    pub(super) fn toast_usage(&mut self, text: String) {
        let lower = text.to_lowercase();
        let provider = Provider::ALL.into_iter().find(|p| lower.starts_with(p.name()));
        let tone = if text.contains(" 0% left") { Tone::Bad } else { Tone::Warn };
        self.push_toast(Toast { tone, provider, text, action: None, born: Instant::now() });
    }

    pub(super) fn show_settled_pulls(&mut self) {
        for (thread, number) in self.core.take_settled_pulls() {
            self.refresh_side();
            self.toast_with_action(format!("Merged #{number}. Thread settled."), "Keep open", ToastAction::Unarchive(thread)).tone = Tone::Good;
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
        self.push_toast(Toast { tone: Tone::Info, provider: None, text: text.into(), action: Some((label.into(), action)), born: Instant::now() })
    }

    fn push_toast(&mut self, toast: Toast) -> &mut Toast {
        if self.toasts.len() >= MAX_TOASTS
            && let Some(oldest) = self.toasts.iter().position(|t| !matches!(t.action, Some((_, ToastAction::UndoDiscard(_)))))
        {
            self.toasts.remove(oldest);
        }
        self.toasts.push(toast);
        self.toasts.last_mut().expect("just pushed")
    }

    pub(super) fn draw_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let side = self.side_chat_on_screen();
        let mut toasts = std::mem::take(&mut self.toasts);
        toasts.retain(|toast| {
            toast.expires() > now
                && !matches!(&toast.action, Some((_, ToastAction::OpenThread(id))) if self.on_screen(id, side.as_deref()))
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

        let max_width = (ctx.content_rect().width() - 32.0).clamp(160.0, 440.0);
        let mut clicked = None;
        egui::Area::new(egui::Id::new("toasts"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 60.0])
            .constrain_to(ctx.content_rect().shrink(12.0))
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_max_width(max_width);
                ui.spacing_mut().item_spacing.y = 6.0;
                for (index, toast) in self.toasts.iter().enumerate() {
                    let progress = reveal(ctx, toast.born, 180);
                    ctx.request_repaint_after(toast.expires() - now);

                    let drop = (6.0 * progress).round() as i8;
                    ui.scope(|ui| {
                        ui.set_opacity(progress);
                        let (glyph, color) = toast.tone.look();
                        card(p().raised)
                            .stroke(Stroke::new(1.0, color.gamma_multiply(0.45)))
                            .inner_margin(Margin { left: 10, right: 14, top: 9, bottom: 9 })
                            .outer_margin(Margin { top: drop, bottom: (6 - drop).max(0), ..Margin::ZERO })
                            .shadow(pop())
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                    badge(ui, toast.provider, glyph, color);
                                    let button = if toast.action.is_some() { 96.0 } else { 0.0 };
                                    ui.vertical(|ui| {
                                        ui.set_max_width((max_width - 64.0 - button).max(96.0));
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        let (title, detail) = toast.text.split_once(" — ").unwrap_or((&toast.text, ""));
                                        if detail.is_empty() {
                                            ui.add_space(5.0);
                                        }
                                        ui.add(egui::Label::new(RichText::new(title).color(p().text)).truncate()).on_hover_text(&toast.text);
                                        if let Some(first) = detail.chars().next() {
                                            let detail = first.to_uppercase().chain(detail.chars().skip(1)).collect::<String>();
                                            ui.add(egui::Label::new(RichText::new(detail).size(12.0).color(p().faint)).truncate());
                                        }
                                    });
                                    if let Some((label, action)) = &toast.action {
                                        let button = ui.button(RichText::new(label).color(p().text));
                                        if matches!(action, ToastAction::UndoDiscard(_)) {
                                            self.hot.insert("undo-discard", button.rect);
                                        }
                                        if button.clicked() {
                                            clicked = Some(index);
                                        }
                                    }
                                });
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
                Some((_, ToastAction::Restart(bundle))) => self.restart_into(ctx, bundle), Some((_, ToastAction::Unarchive(id))) => self.core.set_archived(&id, false),
                Some((_, ToastAction::OpenProject(id))) => self.select_project(id),
                Some((_, ToastAction::ShowImport)) => self.open_project(),
                Some((label, ToastAction::UndoDiscard(undo))) if !self.start_review(ctx, diff::Work::Undo((*undo).clone())) => {
                    let text = format!("Git is busy — {} is still discarded", undo.request.target.path);
                    self.toast_with_action(text, label, ToastAction::UndoDiscard(undo));
                }
                Some((_, ToastAction::UndoDiscard(_))) => {}
                None => {}
            }
            ctx.request_repaint();
        }
    }
}

fn badge(ui: &mut Ui, provider: Option<Provider>, glyph: &str, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(30.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 15.0, color.gamma_multiply(0.16));
    let Some(provider) = provider else {
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, icon_font(17.0), color);
        return;
    };
    provider_logo(provider, 16.0).paint_at(ui, egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(16.0)));
    let corner = rect.right_bottom() - egui::vec2(4.0, 4.0);
    ui.painter().circle_filled(corner, 5.5, p().raised);
    ui.painter().circle_filled(corner, 3.5, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_extends_toast_lifetime() {
        let born = Instant::now();
        let mut toast = Toast { tone: Tone::Info, provider: None, text: String::new(), action: None, born };
        assert_eq!(toast.expires() - born, Duration::from_millis(3500));

        toast.action = Some(("Open".into(), ToastAction::OpenThread("thread".into())));
        assert_eq!(toast.expires() - born, Duration::from_secs(10));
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
    fn a_short_toast_is_only_as_wide_as_its_text_and_stays_off_the_composer() {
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
        assert!(card.width() < 200.0, "{card:?}");
        assert!((card.center().x - 600.0).abs() < 20.0 && card.bottom() < 200.0, "{card:?}");
    }
}

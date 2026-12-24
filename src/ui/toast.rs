use super::*;

const MAX_TOASTS: usize = 3;

pub(super) struct Toast {
    text: String,
    action: Option<(String, ToastAction)>,
    born: Instant,
}

pub(super) enum ToastAction {
    OpenThread(String),
    Restart(PathBuf), Unarchive(String),
    OpenProject(String),
    ShowImport,
}

impl Toast {
    fn expires(&self) -> Instant {
        self.born + Duration::from_millis(if self.action.is_some() { 10_000 } else { 3_500 })
    }
}

impl App {
    pub(super) fn toast(&mut self, text: impl Into<String>) {
        self.push_toast(Toast { text: text.into(), action: None, born: Instant::now() });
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

    pub(super) fn toast_with_action(&mut self, text: impl Into<String>, label: impl Into<String>, action: ToastAction) {
        self.push_toast(Toast { text: text.into(), action: Some((label.into(), action)), born: Instant::now() });
    }

    fn push_toast(&mut self, toast: Toast) {
        if self.toasts.len() >= MAX_TOASTS {
            let drain = self.toasts.len() + 1 - MAX_TOASTS;
            self.toasts.drain(..drain);
        }
        self.toasts.push(toast);
    }

    pub(super) fn draw_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let current = self.thread.as_ref().filter(|_| self.thread_view_visible());
        self.toasts.retain(|toast| {
            toast.expires() > now
                && !matches!(&toast.action, Some((_, ToastAction::OpenThread(id))) if current == Some(id))
        });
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
                        card(p().raised)
                            .inner_margin(Margin::symmetric(12, 8))
                            .outer_margin(Margin { top: drop, bottom: (6 - drop).max(0), ..Margin::ZERO })
                            .shadow(pop())
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let button = if toast.action.is_some() { 96.0 } else { 0.0 };
                                    ui.scope(|ui| {
                                        ui.set_max_width((max_width - 24.0 - button).max(96.0));
                                        ui.add(egui::Label::new(RichText::new(&toast.text).color(p().text)).truncate())
                                            .on_hover_text(&toast.text);
                                    });
                                    if let Some((label, _)) = &toast.action {
                                        ui.add_space(6.0);
                                        if ui.button(RichText::new(label).color(p().text)).clicked() {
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
                Some((_, ToastAction::OpenThread(id))) => {
                    let project = self.core.lock().thread(&id).map(|thread| thread.project.clone());
                    if let Some(project) = project {
                        self.open_thread(project, id);
                        self.show_shortcuts = false;
                    }
                }
                Some((_, ToastAction::Restart(bundle))) => self.restart_into(ctx, bundle), Some((_, ToastAction::Unarchive(id))) => self.core.set_archived(&id, false),
                Some((_, ToastAction::OpenProject(id))) => self.select_project(id),
                Some((_, ToastAction::ShowImport)) => self.open_project(),
                None => {}
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_extends_toast_lifetime() {
        let born = Instant::now();
        let mut toast = Toast { text: String::new(), action: None, born };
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

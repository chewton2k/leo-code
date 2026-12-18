use super::*;

const ENTRANCE: Duration = Duration::from_millis(180);

pub(super) struct Toast {
    text: String,
    action: Option<(String, ToastAction)>,
    born: Instant,
}

pub(super) enum ToastAction {
    OpenThread(String),
    Restart(PathBuf), Unarchive(String),
}

impl Toast {
    fn expires(&self) -> Instant {
        self.born + Duration::from_millis(if self.action.is_some() { 10_000 } else { 3_500 })
    }
}

impl App {
    pub(super) fn toast(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), action: None, born: Instant::now() });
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
        self.toasts.push(Toast { text: text.into(), action: Some((label.into(), action)), born: Instant::now() });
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

        let mut clicked = None;
        egui::Area::new(egui::Id::new("toasts"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -96.0])
            .default_size([ctx.content_rect().width().min(420.0), 0.0])
            .layout(Layout::top_down(Align::Center))
            .fade_in(false)
            .show(ctx, |ui| {
                for (index, toast) in self.toasts.iter().enumerate() {
                    let progress = if ui.style().animation_time == 0.0 {
                        1.0
                    } else {
                        egui::emath::easing::cubic_out((toast.born.elapsed().as_secs_f32() / ENTRANCE.as_secs_f32()).min(1.0))
                    };
                    if progress < 1.0 {
                        ctx.request_repaint();
                    }
                    ctx.request_repaint_after(toast.expires() - now);

                    let rise = (6.0 * progress).round() as i8;
                    ui.scope(|ui| {
                        ui.set_opacity(progress);
                        card(p().raised)
                            .outer_margin(Margin { top: 16 - rise, bottom: rise, ..Margin::ZERO })
                            .shadow(pop())
                            .show(ui, |ui| {
                                let text = egui::Label::new(RichText::new(&toast.text).color(p().text)).truncate();
                                if let Some((label, _)) = &toast.action {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.button(RichText::new(label).color(p().text)).clicked() {
                                            clicked = Some(index);
                                        }
                                        ui.add(text);
                                    });
                                } else {
                                    ui.add(text);
                                }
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
}

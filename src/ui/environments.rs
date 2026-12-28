use super::*;
use crate::remote::{Level, Reach};

#[derive(Default)]
pub(super) struct Panel {
    pairing: Option<Pairing>,
    open: Option<String>,
    removing: Option<String>,
}

struct Pairing {
    id: String,
    link: String,
    code: Option<qrcode::QrCode>,
    level: Level,
    plain: bool,
}

fn levels() -> [(Level, &'static str); 3] {
    Level::ALL.map(|level| (level, level.label()))
}

fn last_seen(seen: i64, now: i64) -> (bool, String) {
    if seen == 0 {
        return (false, "Not connected since the update".into());
    }
    let ago = now - seen;
    let text = match ago {
        ..30 => return (true, "Connected now".into()),
        30..3600 => format!("Last connected {} min ago", (ago / 60).max(1)),
        3600..172_800 => format!("Last connected {} h ago", ago / 3600),
        _ => format!("Last connected {} days ago", ago / 86_400),
    };
    (false, text)
}

fn device_icon(name: &str) -> &'static str {
    if name.starts_with("Mac") {
        icon::LAPTOP
    } else if name.starts_with("iPad") {
        icon::DEVICE_TABLET
    } else {
        icon::DEVICE_MOBILE
    }
}

fn identity(ui: &Ui, rect: egui::Rect, glyph: &str, name: &str, status: &str, dot: Option<Color32>, right: f32) {
    let painter = ui.painter();
    let tile = egui::Rect::from_center_size(egui::pos2(rect.left() + 18.0, rect.center().y), egui::Vec2::splat(36.0));
    painter.rect_filled(tile, 8, p().tint);
    painter.text(tile.center(), egui::Align2::CENTER_CENTER, glyph, crate::theme::icon_font(16.0), p().muted);
    let text = painter.with_clip_rect(rect.with_max_x(right));
    let x = tile.right() + 12.0;
    text.text(egui::pos2(x, rect.center().y - 9.0), egui::Align2::LEFT_CENTER, name, medium(14.0), p().text);
    let mut at = egui::pos2(x, rect.center().y + 10.0);
    if let Some(color) = dot {
        painter.circle_filled(at + egui::vec2(3.5, 0.0), 3.5, color);
        at.x += 14.0;
    }
    text.text(at, egui::Align2::LEFT_CENTER, status, egui::FontId::proportional(12.0), p().faint);
}

fn action_button(glyph: &str, text: &str, color: Color32) -> egui::Button<'static> {
    egui::Button::new((ico(glyph).color(color), RichText::new(text.to_string()).color(color))).corner_radius(8).min_size(egui::vec2(0.0, 32.0))
}

fn qr(ui: &mut Ui, code: &qrcode::QrCode) {
    const MODULE: f32 = 3.0;
    const QUIET: usize = 4;
    let width = code.width();
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat((width + 2 * QUIET) as f32 * MODULE), Sense::hover());
    ui.painter().rect_filled(rect, 8.0, crate::theme::QR_LIGHT);
    for (i, module) in code.to_colors().into_iter().enumerate() {
        if module == qrcode::Color::Dark {
            let at = rect.min + egui::vec2((i % width + QUIET) as f32, (i / width + QUIET) as f32) * MODULE;
            ui.painter().rect_filled(egui::Rect::from_min_size(at, egui::Vec2::splat(MODULE)), 0.0, crate::theme::QR_DARK);
        }
    }
}

impl App {
    pub(super) fn environments_page(&mut self, ui: &mut Ui) {
        let core = self.core.clone();
        let saved = core.lock().settings.clone();
        let mut next = saved.clone();
        let remote = core.remote.get();
        let reach = remote.map(|r| r.reach());
        let host = remote.and_then(|r| r.https_host());
        let devices = remote.map(|r| r.devices()).unwrap_or_default();
        let (dot, status) = match &reach {
            None => (p().bad, "Phone access is not running. Restart Leo Code.".to_string()),
            Some(Reach::Off) => (p().faint, "Not reachable from other devices".into()),
            Some(Reach::Starting(why)) => (p().warn, why.clone()),
            Some(Reach::SignIn(_)) => (p().warn, "Sign in to add this Mac to your tailnet".into()),
            Some(Reach::Listening(address)) => (p().good, host.as_deref().and_then(|h| h.split('.').next()).map_or_else(|| format!("Listening on {address}"), |name| format!("On your tailnet as {name}"))),
            Some(Reach::Failed(_)) => (p().bad, "Could not connect".into()),
        };
        let ready = matches!(reach, Some(Reach::Listening(_)));
        if !ready {
            self.close_pairing();
        }

        ui.add_space(20.0);
        quiet(ui, "Choose which devices can use this Mac.", p().muted);
        section(ui, "This Mac", |ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), Sense::hover());
            identity(ui, rect, icon::LAPTOP, &crate::machine::name(), &status, Some(dot), rect.right());
            if let Some(Reach::Failed(why)) = &reach {
                quiet(ui, why, p().bad);
                ui.add_space(10.0);
            }
            if let Some(Reach::SignIn(url)) = &reach {
                if ui.add(action_button(icon::ARROW_SQUARE_OUT, "Sign in to Tailscale", p().text)).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                ui.add_space(12.0);
            }
            setting(ui, false, |ui| label_with_note(ui, "Let other devices connect", "Over Tailscale only. Turning this off disconnects all of them."), |ui| {
                switch(ui, "Let other devices connect", &mut next.remote);
            });
            ui.add_enabled_ui(next.remote, |ui| {
                setting(ui, true, |ui| label_with_note(ui, "Stay reachable while plugged in", "Stops this Mac sleeping so paired devices can connect. Closing the lid still sleeps it."), |ui| {
                    switch(ui, "Stay reachable while plugged in", &mut next.stay_reachable);
                });
            });
        });

        ui.add_space(28.0);
        ui.horizontal(|ui| {
            let room = (ui.available_width() - 160.0).max(180.0);
            ui.vertical(|ui| {
                ui.set_width(room);
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(RichText::new("Devices that can use this Mac").font(medium(14.0)).color(p().text));
                quiet(ui, "Each has its own key, so you can remove one without the others.", p().faint);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = ui.add_enabled(ready, action_button(icon::PLUS, "Pair a device", p().text)).on_disabled_hover_text("Let other devices connect first");
                self.hot.insert("pair-device", button.rect);
                if button.clicked() {
                    self.start_pairing(Level::Send, false);
                }
            });
        });
        ui.add_space(10.0);
        settings_card(ui, |ui| {
            if devices.is_empty() {
                ui.add_space(14.0);
                quiet(ui, "No devices yet. Pair one to use this Mac from your phone.", p().muted);
                ui.add_space(14.0);
            }
            let now = crate::core::unix_now();
            for (i, device) in devices.iter().enumerate() {
                if i > 0 {
                    let r = ui.cursor();
                    ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                }
                let open = self.environments.open.as_ref() == Some(&device.id);
                let mut fold = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), egui::Id::new(("device", &device.id)), false);
                fold.set_open(open);
                let openness = fold.openness(ui.ctx());
                let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), Sense::click());
                response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, &device.name));
                let fill = row_fill(ui, &response, false);
                ui.painter().rect_filled(rect.expand2(egui::vec2(8.0, -4.0)), 8, fill);
                if response.has_focus() {
                    ui.painter().rect_stroke(rect.expand2(egui::vec2(8.0, -4.0)), 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                }
                let caret = egui::pos2(rect.right() - 8.0, rect.center().y);
                let glyph = ui.painter().layout_no_wrap(icon::CARET_DOWN.to_string(), crate::theme::icon_font(12.0), p().faint);
                let turned = egui::epaint::TextShape::new(caret - glyph.size() / 2.0, glyph, p().faint)
                    .with_angle_and_anchor(openness * std::f32::consts::PI, egui::Align2::CENTER_CENTER);
                ui.painter().add(turned);
                let level = ui.painter().text(caret - egui::vec2(20.0, 0.0), egui::Align2::RIGHT_CENTER, device.level.label(), medium(13.0), p().muted);
                let (connected, seen) = last_seen(device.seen, now);
                identity(ui, rect, device_icon(&device.name), &device.name, &seen, connected.then(|| p().good), level.left() - 12.0);
                if response.clicked() {
                    self.environments.open = (!open).then(|| device.id.clone());
                }
                fold.show_body_unindented(ui, |ui| {
                    ui.push_id(&device.id, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(40.0);
                            ui.vertical(|ui| {
                                ui.add_space(4.0);
                                let mut chosen = device.level;
                                if choice(ui, &mut chosen, &levels())
                                    && let Some(remote) = remote
                                    && let Err(why) = remote.set_level(&core, &device.id, chosen)
                                {
                                    self.toast_as(Tone::Bad, format!("Could not save the change: {why}"));
                                }
                                ui.add_space(8.0);
                                quiet(ui, device.level.note(), p().faint);
                                ui.add_space(12.0);
                                let remove = ui.add(action_button(icon::TRASH, "Remove", p().danger));
                                if remove.clicked() {
                                    self.environments.removing = Some(device.id.clone());
                                }
                                ui.add_space(14.0);
                            });
                        });
                    });
                });
            }
        });
        if !devices.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_secs(5));
        }
        if next != saved {
            core.save_settings(next);
        }
    }

    fn start_pairing(&mut self, level: Level, plain: bool) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        match remote.pair(&core, level, plain) {
            Ok((link, id)) => self.environments.pairing = Some(Pairing { code: qrcode::QrCode::new(&link).ok(), id, link, level, plain }),
            Err(why) => self.toast_as(Tone::Bad, format!("Could not make a link: {why}")),
        }
    }

    fn close_pairing(&mut self) {
        if self.environments.pairing.take().is_some()
            && let Some(remote) = self.core.remote.get()
        {
            remote.cancel_pairing();
        }
    }

    pub(super) fn leave_environments(&mut self) {
        self.close_pairing();
        self.environments.removing = None;
    }

    pub(super) fn environment_windows(&mut self, ctx: &egui::Context) {
        self.pairing_window(ctx);
        self.removal_window(ctx);
    }

    fn pairing_window(&mut self, ctx: &egui::Context) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let Some(pairing) = &self.environments.pairing else { return };
        if let Some(device) = remote.devices().into_iter().find(|d| d.id == pairing.id) {
            self.environments.pairing = None;
            self.toast_as(Tone::Good, format!("{} paired", device.name));
            return;
        }
        let left = remote.pairing_left(&pairing.id);
        let https = remote.https_host().is_some();
        let unattended = {
            let state = core.lock();
            state.settings.autonomous || state.projects.iter().any(|p| p.overrides.autonomous == Some(true))
        };
        let (mut level, mut plain) = (pairing.level, pairing.plain);
        let (mut cancel, mut renew, mut copied) = (false, false, false);
        let modal = dialog(ctx, egui::Id::new("pair-device")).show(ctx, |ui| {
            ui.set_width(440.0);
            let room = (ctx.content_rect().height() - 96.0).max(200.0);
            egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.label(RichText::new("Let a device use this Mac").font(medium(18.0)).color(p().text));
                quiet(ui, "Choose what it may do, then scan the code with your phone.", p().muted);
                ui.add_space(8.0);
                ui.label(RichText::new("It may").font(medium(13.0)).color(p().text));
                choice(ui, &mut level, &levels());
                quiet(ui, level.note(), p().faint);
                if unattended && level >= Level::Send {
                    quiet(ui, "Commands are set to Run freely here, so a message from this device is enough to run them.", p().warn);
                }
                ui.add_space(8.0);
                Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(16).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if left.is_none() {
                        quiet(ui, "This code expired.", p().muted);
                        renew = ui.add(action_button(icon::ARROW_COUNTER_CLOCKWISE, "New code", p().text)).clicked();
                        return;
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        if let Some(code) = &pairing.code {
                            qr(ui, code);
                        }
                        ui.vertical(|ui| {
                            quiet(ui, "Scan with the phone's camera. Tailscale must be on there too.", p().text);
                            ui.add_space(4.0);
                            copied = ui.add(action_button(icon::COPY, "Copy link", p().text)).clicked();
                            if https {
                                let other = if plain { "Use the https:// link" } else { "Use a plain http:// link" };
                                if ui.add(egui::Button::new(RichText::new(other).size(12.0).color(p().link)).frame(false)).on_hover_text("For when the https:// link will not open. A plain link cannot notify with the page closed.").clicked() {
                                    plain = !plain;
                                }
                            }
                        });
                    });
                });
                if let Some(left) = left {
                    ui.horizontal(|ui| {
                        if ui.style().animation_time > 0.0 {
                            ui.add(egui::Spinner::new().size(12.0).color(p().muted));
                        }
                        quiet(ui, "Waiting for the device", p().faint);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let seconds = left.as_secs();
                            quiet(ui, &format!("Expires in {}:{:02}", seconds / 60, seconds % 60), p().faint);
                        });
                    });
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                }
                ui.add_space(4.0);
                cancel = ui.add_sized([ui.available_width(), 36.0], egui::Button::new("Cancel").corner_radius(8)).clicked();
            });
        });
        if copied {
            ctx.copy_text(pairing.link.clone());
            self.toast_as(Tone::Good, "Pairing link copied");
        }
        if cancel || modal.should_close() {
            self.close_pairing();
            return;
        }
        let relink = renew || self.environments.pairing.as_ref().is_some_and(|p| p.plain != plain);
        if let Some(pairing) = &mut self.environments.pairing
            && pairing.level != level
        {
            pairing.level = level;
            if let Err(why) = remote.set_level(&core, &pairing.id, level) {
                self.toast_as(Tone::Bad, format!("Could not save the change: {why}"));
            }
        }
        if relink {
            self.start_pairing(level, plain);
        }
    }

    fn removal_window(&mut self, ctx: &egui::Context) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let Some(id) = &self.environments.removing else { return };
        let Some(device) = remote.devices().into_iter().find(|d| &d.id == id) else {
            self.environments.removing = None;
            return;
        };
        let (mut keep, mut remove) = (false, false);
        let modal = dialog(ctx, egui::Id::new("remove-device")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.add(egui::Label::new(RichText::new(format!("Remove {}?", device.name)).font(medium(16.0)).color(p().text)).wrap());
            quiet(ui, "It is signed out and gets no more notifications. Nothing on this Mac is deleted, and other devices stay connected.", p().muted);
            ui.add_space(10.0);
            ui.columns(2, |halves| {
                let size = egui::vec2(halves[0].available_width(), 36.0);
                keep = halves[0].add_sized(size, egui::Button::new("Keep it").corner_radius(8)).clicked();
                let verb = RichText::new(format!("Remove {}", device.name)).font(medium(14.0)).color(p().page);
                remove = halves[1].add_sized(size, egui::Button::new(verb).fill(p().danger).stroke(Stroke::NONE).corner_radius(8).truncate()).clicked();
            });
        });
        if remove {
            if let Err(why) = remote.remove_device(&core, &device.id) {
                self.toast_as(Tone::Bad, format!("Could not remove {}: {why}", device.name));
            }
            self.environments.removing = None;
        } else if keep || modal.should_close() {
            self.environments.removing = None;
        }
    }
}

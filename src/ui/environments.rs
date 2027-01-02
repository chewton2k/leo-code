use super::*;
use crate::remote::{Level, LinkedMac, MacState, PairError, Reach};

#[derive(Default)]
pub(super) struct Panel {
    pairing: Option<Pairing>,
    add_mac: Option<AddMac>,
    open_device: Option<String>,
    open_mac: Option<String>,
    removing_device: Option<String>,
    removing_mac: Option<String>,
    allowing_terminal: Option<String>,
    unlink_rx: Vec<mpsc::Receiver<(String, Result<(), String>)>>,
    last_refresh: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PairKind {
    Mac,
    Phone,
}

struct Pairing {
    kind: PairKind,
    id: String,
    value: String,
    code: Option<qrcode::QrCode>,
    level: Level,
    plain: bool,
}

enum AddStep {
    Find,
    Code { host: String, name: String, manual: bool, input: String, error: Option<String> },
    Joining { host: String, name: String, manual: bool, rx: mpsc::Receiver<Result<LinkedMac, PairError>> },
    Joined { mac: LinkedMac },
}

struct AddMac {
    step: AddStep,
}

fn levels() -> [(Level, &'static str); 3] {
    Level::ALL.map(|level| (level, level.label()))
}

fn pair_kinds() -> [(PairKind, &'static str); 2] {
    [(PairKind::Mac, "Another Mac"), (PairKind::Phone, "Phone or tablet")]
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

fn device_icon(is_mac: bool, name: &str) -> &'static str {
    if is_mac || name.starts_with("Mac") {
        icon::LAPTOP
    } else if name.starts_with("iPad") {
        icon::DEVICE_TABLET
    } else {
        icon::DEVICE_MOBILE
    }
}

fn format_code_input(raw: &str) -> (String, usize) {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .take(8)
        .collect();
    let len = cleaned.len();
    let formatted = if len > 4 { format!("{}-{}", &cleaned[..4], &cleaned[4..]) } else { cleaned };
    (formatted, len)
}

fn code_box(ui: &mut Ui, input: &mut String) -> egui::Response {
    let edit = egui::TextEdit::singleline(input).font(mono(26.0)).horizontal_align(Align::Center).frame(Frame::NONE).desired_width(ui.available_width());
    let response = ui.add(edit);
    if response.changed() {
        let (formatted, _) = format_code_input(input);
        let grew = formatted.len() > input.len();
        *input = formatted;
        if grew {
            super::composer::cursor_to_end(ui.ctx(), response.id, input);
        }
    }
    if input.is_empty() {
        ui.painter().text(response.rect.center(), egui::Align2::CENTER_CENTER, "XXXX-XXXX", mono(26.0), p().faint.gamma_multiply(0.5));
    }
    response
}

const PEER_HEIGHT: f32 = 56.0;

fn identity_tile(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 18.0), egui::Vec2::splat(36.0))
}

fn identity(ui: &Ui, rect: egui::Rect, glyph: &str, name: &str, status: &str, dot: Option<Color32>, right: f32) {
    let painter = ui.painter();
    let tile = identity_tile(rect);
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

fn opened_body(ui: &mut Ui, fold: egui::Id, key: &str, row: egui::Rect, open: bool, content: impl FnOnce(&mut Ui)) {
    disclosure_body(ui, fold, open, |ui| {
        ui.push_id(key, |ui| {
            let inset = identity_tile(row).right() + 12.0 - ui.max_rect().left();
            Frame::new().inner_margin(Margin { left: inset as i8, bottom: 8, ..Margin::ZERO }).show(ui, content);
        });
    });
}

fn row_setting(ui: &mut Ui, first: bool, label: &str, note: &str, control: impl FnOnce(&mut Ui)) {
    super::settings::setting_choice(
        ui,
        first,
        |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(label).color(p().text));
            quiet(ui, note, p().faint);
        },
        control,
    );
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
        self.poll_unlinks();
        let core = self.core.clone();
        let saved = core.lock().settings.clone();
        let mut next = saved.clone();
        let remote = core.remote.get();
        let reach = remote.map(|r| r.reach());
        let host = remote.and_then(|r| r.https_host());
        let devices = remote.map(|r| r.devices()).unwrap_or_default();
        let macs = remote.map(|r| r.linked_macs()).unwrap_or_default();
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
            self.environments.add_mac = None;
        }
        if ready
            && !macs.is_empty()
            && self.environments.last_refresh.is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
            && let Some(remote) = remote
        {
            self.environments.last_refresh = Some(Instant::now());
            remote.refresh_mac_statuses(&core);
        }

        section(ui, "This Mac", |ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), Sense::hover());
            identity(ui, rect, icon::LAPTOP, &crate::machine::name(), &status, Some(dot), rect.right());
            if matches!(reach, Some(Reach::Starting(_))) {
                let pos = egui::pos2(rect.right() - 18.0, rect.center().y - 6.0);
                let mut spin_ui = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(pos, egui::vec2(14.0, 14.0))));
                loading_spinner(&mut spin_ui, 12.0);
            }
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
            super::settings::switch_setting(ui, false, "Let other devices connect", "Over Tailscale only. Turning this off disconnects all of them.", &mut next.remote, super::settings::DEFAULTS.remote);
            ui.add_enabled_ui(next.remote, |ui| {
                if !next.remote {
                    ui.multiply_opacity(0.45);
                }
                super::settings::switch_setting(ui, false, "Stay reachable while plugged in", "Stops this Mac sleeping so paired devices can connect. Closing the lid still sleeps it.", &mut next.stay_reachable, super::settings::DEFAULTS.stay_reachable);
            });
        });

        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            settings_label(ui, "Other Macs");
            info(ui, "Links are one way. Each Mac decides what this Mac may do there.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = ui.add_enabled(ready, action_button(icon::PLUS, "Add a Mac", p().text)).on_disabled_hover_text("Let other devices connect first");
                self.hot.insert("add-mac", button.rect);
                if button.clicked() {
                    if let Some(remote) = remote {
                        remote.refresh_peers(&core);
                    }
                    self.environments.add_mac = Some(AddMac { step: AddStep::Find });
                }
            });
        });
        ui.add_space(8.0);
        if macs.is_empty() {
            ui.horizontal(|ui| {
                ui.label(ico(icon::LAPTOP).color(p().muted));
                quiet(ui, "No Macs linked yet. Link another Mac on your tailnet to view and drive its threads.", p().muted);
            });
        } else {
            settings_rows(ui, |ui| {
                let now = crate::core::unix_now();
                for (i, (mac, state)) in macs.iter().enumerate() {
                    if i > 0 {
                        let r = ui.cursor();
                        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                    }
                    let open = self.environments.open_mac.as_ref() == Some(&mac.id);
                    let fold_id = egui::Id::new(("linked-mac", &mac.id));
                    let openness = disclosure_openness(ui.ctx(), fold_id, open);
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), Sense::click());
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, &mac.name));
                    let fill = row_fill(ui, &response, false);
                    ui.painter().rect_filled(rect.expand2(egui::vec2(8.0, -4.0)), 8, fill);
                    if response.has_focus() {
                        ui.painter().rect_stroke(rect.expand2(egui::vec2(8.0, -4.0)), 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                    }
                    let caret = egui::pos2(rect.right() - 8.0, rect.center().y);
                    disclosure_caret(ui, egui::Rect::from_center_size(caret, egui::Vec2::splat(16.0)), openness, p().faint, 12.0);
                    let level = ui.painter().text(caret - egui::vec2(20.0, 0.0), egui::Align2::RIGHT_CENTER, mac.level.label(), medium(13.0), p().muted);
                    let (dot_color, line) = match state {
                        MacState::Checking => (p().warn, "Checking".to_string()),
                        MacState::Online if !mac.version.is_empty() => (p().good, format!("Online · v{}", mac.version)),
                        MacState::Online => (p().good, "Online".into()),
                        MacState::Offline(why) => (p().faint, format!("Offline · {why}")),
                    };
                    identity(ui, rect, icon::LAPTOP, &mac.name, &line, Some(dot_color), level.left() - 12.0);
                    self.hot.entry("env-mac").or_insert(rect);
                    let next_open = if response.clicked() {
                        self.environments.open_mac = (!open).then(|| mac.id.clone());
                        !open
                    } else {
                        open
                    };
                    opened_body(ui, fold_id, &mac.id, rect, next_open, |ui| {
                        let (_, seen) = last_seen(mac.seen, now);
                        let version = if mac.version.is_empty() { "version unknown".to_string() } else { format!("v{}", mac.version) };
                        row_setting(ui, true, "Connection", &format!("{} · {version} · {seen}", mac.host), |ui| {
                            if reloading(ui, icon::ARROW_COUNTER_CLOCKWISE, matches!(state, MacState::Checking), |ui| ui.add_enabled(ready, action_button(icon::ARROW_COUNTER_CLOCKWISE, "Check status", p().text))).clicked()
                                && let Some(remote) = remote
                            {
                                self.environments.last_refresh = Some(Instant::now());
                                remote.refresh_mac_statuses(&core);
                            }
                        });
                        let mut mac_notify = mac.notify;
                        row_setting(ui, false, "Notify me about it", "Approvals, finished and failed runs", |ui| {
                            switch(ui, "Notify me about it", &mut mac_notify);
                        });
                        if mac_notify != mac.notify
                            && let Some(remote) = remote
                            && let Err(why) = remote.set_mac_notify(&core, &mac.id, mac_notify)
                        {
                            self.toast_as(Tone::Bad, format!("Could not save the change: {why}"));
                        }
                        row_setting(ui, false, "Remove this Mac", "Its threads leave Leo here. Nothing on it is deleted.", |ui| {
                            if ui.add(action_button(icon::TRASH, "Remove", p().danger)).clicked() {
                                self.environments.removing_mac = Some(mac.id.clone());
                            }
                        });
                    });
                }
            });
        }

        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            settings_label(ui, "Paired devices");
            info(ui, "Each device has its own key, so you can remove one without affecting the others.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = ui.add_enabled(ready, action_button(icon::PLUS, "Pair a device", p().text)).on_disabled_hover_text("Let other devices connect first");
                self.hot.insert("pair-device", button.rect);
                if button.clicked() {
                    self.start_pairing(PairKind::Mac, Level::Send, false);
                }
            });
        });
        ui.add_space(8.0);
        if devices.is_empty() {
            ui.horizontal(|ui| {
                ui.label(ico(icon::DEVICE_MOBILE).color(p().muted));
                quiet(ui, "No devices paired yet. Pair a phone or another Mac to stay connected.", p().muted);
            });
        } else {
            settings_rows(ui, |ui| {
                let now = crate::core::unix_now();
                for (i, device) in devices.iter().enumerate() {
                    if i > 0 {
                        let r = ui.cursor();
                        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                    }
                    let open = self.environments.open_device.as_ref() == Some(&device.id);
                    let fold_id = egui::Id::new(("device", &device.id));
                    let openness = disclosure_openness(ui.ctx(), fold_id, open);
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), Sense::click());
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, &device.name));
                    let fill = row_fill(ui, &response, false);
                    ui.painter().rect_filled(rect.expand2(egui::vec2(8.0, -4.0)), 8, fill);
                    if response.has_focus() {
                        ui.painter().rect_stroke(rect.expand2(egui::vec2(8.0, -4.0)), 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                    }
                    let caret = egui::pos2(rect.right() - 8.0, rect.center().y);
                    disclosure_caret(ui, egui::Rect::from_center_size(caret, egui::Vec2::splat(16.0)), openness, p().faint, 12.0);
                    let level = ui.painter().text(caret - egui::vec2(20.0, 0.0), egui::Align2::RIGHT_CENTER, device.level.label(), medium(13.0), p().muted.gamma_multiply(1.0 - openness));
                    let (connected, seen) = last_seen(device.seen, now);
                    let kind_label = if device.is_mac() { format!("Mac · {seen}") } else { seen };
                    identity(ui, rect, device_icon(device.is_mac(), &device.name), &device.name, &kind_label, connected.then(|| p().good), level.left() - 12.0);
                    let next_open = if response.clicked() {
                        self.environments.open_device = (!open).then(|| device.id.clone());
                        !open
                    } else {
                        open
                    };
                    opened_body(ui, fold_id, &device.id, rect, next_open, |ui| {
                        let mut chosen = device.level;
                        row_setting(ui, true, "Access", device.level.note(), |ui| {
                            let button = drop_button(ui, &format!("Access for {}", device.name), RichText::new(chosen.label()).color(p().text));
                            egui::Popup::menu(&button).align(egui::RectAlign::BOTTOM_END).show(|ui| {
                                menu_list(ui);
                                for (level, label) in levels() {
                                    if menu_check(ui, label, level == device.level).on_hover_text(level.note()).clicked() {
                                        chosen = level;
                                    }
                                }
                            });
                        });
                        if chosen != device.level
                            && let Some(remote) = remote
                            && let Err(why) = remote.set_level(&core, &device.id, chosen)
                        {
                            self.toast_as(Tone::Bad, format!("Could not save the change: {why}"));
                        }
                        if !device.is_mac() && device.level == Level::Approve {
                            let mut terminal = device.terminal;
                            row_setting(ui, false, "Terminal", "Run any command on this Mac, as you", |ui| {
                                switch(ui, "Terminal", &mut terminal);
                                self.hot.insert("device-terminal", ui.min_rect());
                            });
                            if terminal && !device.terminal {
                                self.environments.allowing_terminal = Some(device.id.clone());
                            } else if !terminal && device.terminal
                                && let Some(remote) = remote
                                && let Err(why) = remote.set_terminal(&core, &device.id, false)
                            {
                                self.toast_as(Tone::Bad, format!("Could not save the change: {why}"));
                            }
                        }
                        row_setting(ui, false, "Remove this device", "It is signed out and has to pair again", |ui| {
                            if ui.add(action_button(icon::TRASH, "Remove", p().danger)).clicked() {
                                self.environments.removing_device = Some(device.id.clone());
                            }
                        });
                    });
                }
            });
        }
        if !devices.is_empty() || !macs.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_secs(5));
        }
        if next != saved {
            core.save_settings(next);
        }
    }

    fn poll_unlinks(&mut self) {
        let mut keep = Vec::new();
        let pending = std::mem::take(&mut self.environments.unlink_rx);
        for rx in pending {
            match rx.try_recv() {
                Ok((name, Ok(()))) => self.toast_as(Tone::Good, format!("{name} removed")),
                Ok((name, Err(_))) => self.toast_as(Tone::Warn, format!("{name} removed here. It was offline, so remove this Mac there too.")),
                Err(mpsc::TryRecvError::Empty) => keep.push(rx),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        self.environments.unlink_rx = keep;
    }

    fn start_pairing(&mut self, kind: PairKind, level: Level, plain: bool) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let made = match kind {
            PairKind::Mac => remote.pair_mac(&core, level).map(|(code, id)| (id, code, None)),
            PairKind::Phone => remote.pair(&core, level, plain).map(|(link, id)| {
                let code = qrcode::QrCode::new(&link).ok();
                (id, link, code)
            }),
        };
        match made {
            Ok((id, value, code)) => self.environments.pairing = Some(Pairing { kind, id, value, code, level, plain }),
            Err(why) => self.toast_as(Tone::Bad, format!("Could not start pairing: {why}")),
        }
    }

    fn close_pairing(&mut self) {
        if self.environments.pairing.take().is_some()
            && let Some(remote) = self.core.remote.get()
        {
            remote.cancel_pairing();
        }
    }

    pub(super) fn open_environment(&mut self, mac_id: &str) {
        self.settings_search.clear();
        self.settings_tab = ENVIRONMENTS_TAB;
        self.show_settings = true;
        self.environments.open_mac = Some(mac_id.to_string());
    }

    pub(super) fn leave_environments(&mut self) {
        self.close_pairing();
        self.environments.add_mac = None;
        self.environments.removing_device = None;
        self.environments.removing_mac = None;
        self.environments.allowing_terminal = None;
    }

    pub(super) fn environment_windows(&mut self, ctx: &egui::Context) {
        self.poll_unlinks();
        self.pairing_window(ctx);
        self.add_mac_window(ctx);
        self.removal_window(ctx);
        self.mac_removal_window(ctx);
        self.terminal_window(ctx);
    }

    fn terminal_window(&mut self, ctx: &egui::Context) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let Some(id) = &self.environments.allowing_terminal else { return };
        let Some(device) = remote.devices().into_iter().find(|d| &d.id == id && d.level == Level::Approve) else {
            self.environments.allowing_terminal = None;
            return;
        };
        let (mut cancel, mut allow) = (false, false);
        let modal = dialog(ctx, egui::Id::new("allow-terminal")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.add(egui::Label::new(RichText::new(format!("Let {} use terminals?", device.name)).font(medium(16.0)).color(p().text)).wrap());
            quiet(ui, "Anyone holding this phone could see every open terminal and run anything here, with no approval step.", p().muted);
            ui.add_space(10.0);
            ui.columns(2, |halves| {
                let size = egui::vec2(halves[0].available_width(), 36.0);
                cancel = halves[0].add_sized(size, egui::Button::new("Cancel").corner_radius(8)).clicked();
                let verb = RichText::new("Turn on").font(medium(14.0)).color(p().page);
                allow = halves[1].add_sized(size, egui::Button::new(verb).fill(p().danger).stroke(Stroke::NONE).corner_radius(8)).clicked();
            });
        });
        if allow {
            if let Err(why) = remote.set_terminal(&core, &device.id, true) {
                self.toast_as(Tone::Bad, format!("Could not save the change: {why}"));
            }
            self.environments.allowing_terminal = None;
        } else if cancel || modal.should_close() {
            self.environments.allowing_terminal = None;
        }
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
        let (left, tries_left, exhausted) = match pairing.kind {
            PairKind::Mac => {
                let status = remote.code_pairing_status(&pairing.id);
                (status.map(|(l, _)| l), status.map(|(_, t)| t), remote.code_pairing_exhausted(&pairing.id))
            }
            PairKind::Phone => (remote.pairing_left(&pairing.id), None, false),
        };
        let https = remote.https_host().is_some();
        let unattended = {
            let state = core.lock();
            state.settings.autonomous || state.projects.iter().any(|p| p.overrides.autonomous == Some(true)) || state.threads.iter().any(|t| state.freed(t))
        };
        let (mut kind, mut level, mut plain) = (pairing.kind, pairing.level, pairing.plain);
        let (mut cancel, mut renew, mut copied) = (false, false, false);
        let modal = dialog(ctx, egui::Id::new("pair-device")).show(ctx, |ui| {
            ui.set_width(440.0);
            let room = (ctx.content_rect().height() - 96.0).max(200.0);
            egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Pair a device").font(medium(18.0)).color(p().text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        cancel |= tip_icon_button(ui, icon::X, "Close", true).clicked();
                    });
                });
                let lead = match kind {
                    PairKind::Mac => "Enter the code on the other Mac.",
                    PairKind::Phone => "Scan the code with your phone.",
                };
                quiet(ui, lead, p().muted);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Device").font(medium(13.0)).color(p().text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        choice(ui, "Device", &mut kind, &pair_kinds());
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Access").font(medium(13.0)).color(p().text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        choice(ui, "Access", &mut level, &levels());
                    });
                });
                quiet(ui, level.note(), p().faint);
                if unattended && level >= Level::Send {
                    Frame::new()
                        .fill(p().warn.gamma_multiply(0.12))
                        .stroke(Stroke::new(1.0, p().warn.gamma_multiply(0.35)))
                        .corner_radius(8)
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            quiet(ui, "Commands are set to Run freely here, so a paired device that can send work can run commands.", p().warn);
                        });
                }
                ui.add_space(8.0);
                Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(20).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if left.is_none() {
                        let msg = if exhausted { "Too many wrong tries. Make a new code." } else { "This code expired." };
                        quiet(ui, msg, p().muted);
                        ui.add_space(6.0);
                        renew = reloading(ui, icon::ARROW_COUNTER_CLOCKWISE, false, |ui| ui.add(action_button(icon::ARROW_COUNTER_CLOCKWISE, "New code", p().text))).clicked();
                        return;
                    }
                    match kind {
                        PairKind::Mac => {
                            ui.vertical_centered(|ui| {
                                ui.add_space(8.0);
                                ui.label(RichText::new(&pairing.value).font(mono(30.0)).color(p().text));
                                ui.add_space(8.0);
                            });
                        }
                        PairKind::Phone => {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 16.0;
                                if let Some(code) = &pairing.code {
                                    qr(ui, code);
                                }
                                ui.vertical(|ui| {
                                    quiet(ui, "Scan with the phone's camera. Tailscale must be on there too.", p().text);
                                    ui.add_space(6.0);
                                    copied = ui.add(action_button(icon::COPY, "Copy link", p().text)).clicked();
                                    if https {
                                        let other = if plain { "Use the https:// link" } else { "Use a plain http:// link" };
                                        if ui.add(egui::Button::new(RichText::new(other).size(12.0).color(p().link)).frame(false)).on_hover_text("For when the https:// link will not open. A plain link cannot notify with the page closed.").clicked() {
                                            plain = !plain;
                                        }
                                    }
                                });
                            });
                        }
                    }
                });
                if let Some(left) = left {
                    ui.horizontal(|ui| {
                        loading_spinner(ui, 12.0);
                        let wait = match tries_left {
                            Some(t) if t < 5 => format!("Waiting · {t} tries left"),
                            _ => "Waiting for the device".into(),
                        };
                        quiet(ui, &wait, p().faint);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let seconds = left.as_secs();
                            quiet(ui, &format!("Expires in {}:{:02}", seconds / 60, seconds % 60), p().faint);
                        });
                    });
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                }
                ui.add_space(4.0);
                cancel |= ui.add_sized([ui.available_width(), 36.0], egui::Button::new("Cancel").corner_radius(8)).clicked();
            });
        });
        if copied && pairing.kind == PairKind::Phone {
            ctx.copy_text(pairing.value.clone());
            self.toast_as(Tone::Good, "Pairing link copied");
        }
        if cancel || leaves(&modal) {
            self.close_pairing();
            return;
        }
        let kind_changed = self.environments.pairing.as_ref().is_some_and(|p| p.kind != kind);
        let relink = renew || kind_changed || self.environments.pairing.as_ref().is_some_and(|p| p.plain != plain);
        if let Some(pairing) = &mut self.environments.pairing
            && pairing.level != level
        {
            pairing.level = level;
            if let Err(why) = remote.set_level(&core, &pairing.id, level) {
                self.toast_as(Tone::Bad, format!("Could not save the change: {why}"));
            }
        }
        if relink {
            self.start_pairing(kind, level, plain);
        }
    }

    fn add_mac_window(&mut self, ctx: &egui::Context) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        if let Some(add) = &mut self.environments.add_mac
            && let AddStep::Joining { host, name, manual, rx } = &add.step
        {
            match rx.try_recv() {
                Ok(Ok(mac)) => {
                    add.step = AddStep::Joined { mac };
                }
                Ok(Err(PairError::BadCode { message, tries_left })) => {
                    let display = if let Some(left) = tries_left
                        && left > 0
                    {
                        format!("{message} {left} tries left.")
                    } else {
                        message
                    };
                    add.step = AddStep::Code {
                        host: host.clone(),
                        name: name.clone(),
                        manual: *manual,
                        input: String::new(),
                        error: Some(display),
                    };
                }
                Ok(Err(PairError::Refused(msg) | PairError::Unreachable(msg) | PairError::Save(msg))) => {
                    add.step = AddStep::Code {
                        host: host.clone(),
                        name: name.clone(),
                        manual: *manual,
                        input: String::new(),
                        error: Some(msg),
                    };
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    add.step = AddStep::Code {
                        host: host.clone(),
                        name: name.clone(),
                        manual: *manual,
                        input: String::new(),
                        error: Some("Could not connect to that Mac.".into()),
                    };
                }
            }
        }

        let Some(add) = &mut self.environments.add_mac else { return };
        let (peers, peers_loading, peers_error) = remote.peers_snapshot();
        let mut close = false;
        let mut refresh_peers = false;
        let mut start_join: Option<(String, String, bool, String)> = None;
        let mut next_step: Option<AddStep> = None;

        let modal = dialog(ctx, egui::Id::new("add-mac")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            match &mut add.step {
                AddStep::Find => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Add a Mac").font(medium(18.0)).color(p().text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close |= tip_icon_button(ui, icon::X, "Close", true).clicked();
                        });
                    });
                    quiet(ui, "Open Settings → Environments → Pair a device on the other Mac.", p().muted);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("On your tailnet").font(medium(13.0)).color(p().text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if peers_loading {
                                loading_spinner(ui, 12.0);
                            } else if ui.add(egui::Button::new(RichText::new("Refresh").size(12.0).color(p().link)).frame(false)).clicked() {
                                refresh_peers = true;
                            }
                        });
                    });
                    Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(12).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if let Some(err) = &peers_error {
                            if error_state(ui, "Could not list Macs", err, Some("Try again")) {
                                refresh_peers = true;
                            }
                        } else if peers.is_empty() && peers_loading {
                            let skeleton = Skeleton::new(ui, ui.id().with("peers-loading"));
                            for fraction in [0.52, 0.43] {
                                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), PEER_HEIGHT), Sense::hover());
                                let tile = identity_tile(rect);
                                skeleton.paint(ui, tile, 8.0);
                                let x = tile.right() + 12.0;
                                let y = rect.center().y;
                                let width = (rect.right() - 28.0 - x).max(0.0);
                                let mark = |x, y, w, h| skeleton.paint(ui, egui::Rect::from_min_size(egui::pos2(x, y - h / 2.0), egui::vec2(w, h)), 4.0);
                                mark(x, y - 9.0, width * fraction, 9.0);
                                mark(x, y + 10.0, 7.0, 7.0);
                                mark(x + 14.0, y + 10.0, width.min(103.0), 7.0);
                                mark(rect.right() - 16.0, y, 8.0, 9.0);
                            }
                        }
                        for peer in &peers {
                            let label = crate::remote::envs_display_name(&peer.name);
                            let status = if peer.online { "Leo Code is running" } else { "Offline" };
                            let dot = if peer.online { p().good } else { p().faint };
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), PEER_HEIGHT), Sense::click());
                            let fill = row_fill(ui, &resp, false);
                            ui.painter().rect_filled(rect, 8, fill);
                            identity(ui, rect, icon::LAPTOP, &label, status, Some(dot), rect.right() - 28.0);
                            ui.painter().text(egui::pos2(rect.right() - 12.0, rect.center().y), egui::Align2::CENTER_CENTER, icon::CARET_RIGHT, crate::theme::icon_font(12.0), if resp.hovered() { p().text } else { p().faint });
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                next_step = Some(AddStep::Code {
                                    host: peer.name.clone(),
                                    name: label,
                                    manual: false,
                                    input: String::new(),
                                    error: None,
                                });
                            }
                        }
                        if !peers.is_empty() || peers_loading {
                            let r = ui.cursor();
                            ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                        }
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), PEER_HEIGHT), Sense::click());
                        let fill = row_fill(ui, &resp, false);
                        ui.painter().rect_filled(rect, 8, fill);
                        identity(ui, rect, icon::GLOBE, "Another address", "Type a Tailscale name", None, rect.right() - 28.0);
                        ui.painter().text(egui::pos2(rect.right() - 12.0, rect.center().y), egui::Align2::CENTER_CENTER, icon::CARET_RIGHT, crate::theme::icon_font(12.0), if resp.hovered() { p().text } else { p().faint });
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            next_step = Some(AddStep::Code {
                                host: String::new(),
                                name: String::new(),
                                manual: true,
                                input: String::new(),
                                error: None,
                            });
                        }
                    });
                    if peers_loading {
                        ctx.request_repaint_after(Duration::from_millis(100));
                    }
                    ui.add_space(4.0);
                    close |= ui.add_sized([ui.available_width(), 36.0], egui::Button::new("Cancel").corner_radius(8)).clicked();
                }
                AddStep::Code { host, name, manual, input, error } => {
                    let heading = if *manual || name.is_empty() { "Connect to a Mac".into() } else { format!("Code from {name}") };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(heading).font(medium(18.0)).color(p().text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close |= tip_icon_button(ui, icon::X, "Close", true).clicked();
                        });
                    });
                    quiet(ui, "Type the 8 characters shown on its screen. Expires in 10 minutes.", p().muted);
                    if *manual {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Tailscale name").font(medium(13.0)).color(p().text));
                        ui.add_sized(
                            [ui.available_width(), 36.0],
                            text_field(egui::TextEdit::singleline(host)).hint_text("leo-macbook-air"),
                        );
                    }
                    ui.add_space(6.0);
                    let border = if error.is_some() { p().danger } else { p().line };
                    let mut submitted = false;
                    Frame::new().fill(p().raised).stroke(Stroke::new(2.0, border)).corner_radius(12).inner_margin(Margin::symmetric(16, 14)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let response = code_box(ui, input);
                        if !*manual && ui.memory(|m| m.focused().is_none()) {
                            response.request_focus();
                        }
                        submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if response.changed() {
                            *error = None;
                        }
                    });
                    let (_, code_len) = format_code_input(input);
                    if let Some(err) = error {
                        quiet(ui, err, p().danger);
                    } else {
                        let who = if name.is_empty() { "The other Mac" } else { name.as_str() };
                        quiet(ui, &format!("{who} decides what this Mac may do there."), p().faint);
                    }
                    let ready = code_len == 8 && !host.trim().is_empty();
                    ui.add_space(6.0);
                    ui.columns(2, |halves| {
                        let size = egui::vec2(halves[0].available_width(), 36.0);
                        if halves[0].add_sized(size, egui::Button::new("Back").corner_radius(8)).clicked() {
                            next_step = Some(AddStep::Find);
                        }
                        let connect = halves[1].add_enabled_ui(ready, |ui| {
                            ui.add_sized(size, egui::Button::new(RichText::new("Connect").color(p().page)).fill(p().accent).stroke(Stroke::NONE).corner_radius(8))
                        }).inner;
                        if connect.clicked() || (ready && submitted) {
                            let target_host = host.trim().to_string();
                            let target_name = if name.is_empty() { crate::remote::envs_display_name(&target_host) } else { name.clone() };
                            start_join = Some((target_host, target_name, *manual, input.clone()));
                        }
                    });
                }
                AddStep::Joining { name, .. } => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(16.0);
                        loading_spinner(ui, 28.0);
                        ui.add_space(12.0);
                        ui.label(RichText::new("Connecting").font(medium(18.0)).color(p().text));
                        quiet(ui, &format!("Checking the code with {name}"), p().muted);
                        ui.add_space(16.0);
                    });
                }
                AddStep::Joined { mac } => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(12.0);
                        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(52.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 26.0, p().good.gamma_multiply(0.14));
                        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon::CHECK, crate::theme::icon_font(24.0), p().good);
                        ui.add_space(10.0);
                        ui.label(RichText::new(format!("{} is connected", mac.name)).font(medium(18.0)).color(p().text));
                        quiet(ui, &format!("Access level: {}.", mac.level.label()), p().muted);
                        ui.add_space(14.0);
                        if ui.add_sized([ui.available_width(), 36.0], egui::Button::new(RichText::new("Done").color(p().page)).fill(p().accent).stroke(Stroke::NONE).corner_radius(8)).clicked() {
                            close = true;
                        }
                    });
                }
            }
        });

        if refresh_peers {
            remote.refresh_peers(&core);
        }
        if let Some((host, name, manual, code)) = start_join {
            let (tx, rx) = mpsc::channel();
            let core_bg = core.clone();
            let (h, n) = (host.clone(), name.clone());
            std::thread::spawn(move || {
                let res = match core_bg.remote.get() {
                    Some(remote) => remote.pair_with_mac(&core_bg, &h, &n, &code),
                    None => Err(PairError::Unreachable("Phone access is not running.".into())),
                };
                let _ = tx.send(res);
            });
            add.step = AddStep::Joining { host, name, manual, rx };
        } else if let Some(step) = next_step {
            add.step = step;
        }
        if close || modal.should_close() {
            self.environments.add_mac = None;
        }
    }

    fn removal_window(&mut self, ctx: &egui::Context) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let Some(id) = &self.environments.removing_device else { return };
        let Some(device) = remote.devices().into_iter().find(|d| &d.id == id) else {
            self.environments.removing_device = None;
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
            self.environments.removing_device = None;
        } else if keep || modal.should_close() {
            self.environments.removing_device = None;
        }
    }

    fn mac_removal_window(&mut self, ctx: &egui::Context) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let Some(id) = &self.environments.removing_mac else { return };
        let Some((mac, _)) = remote.linked_macs().into_iter().find(|(m, _)| &m.id == id) else {
            self.environments.removing_mac = None;
            return;
        };
        let (mut keep, mut remove) = (false, false);
        let modal = dialog(ctx, egui::Id::new("remove-mac")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.add(egui::Label::new(RichText::new(format!("Remove {}?", mac.name)).font(medium(16.0)).color(p().text)).wrap());
            quiet(ui, &format!("This Mac deletes its key and asks {} to forget it. If {} is offline, remove this Mac there too.", mac.name, mac.name), p().muted);
            ui.add_space(10.0);
            ui.columns(2, |halves| {
                let size = egui::vec2(halves[0].available_width(), 36.0);
                keep = halves[0].add_sized(size, egui::Button::new("Keep it").corner_radius(8)).clicked();
                let verb = RichText::new(format!("Remove {}", mac.name)).font(medium(14.0)).color(p().page);
                remove = halves[1].add_sized(size, egui::Button::new(verb).fill(p().danger).stroke(Stroke::NONE).corner_radius(8).truncate()).clicked();
            });
        });
        if remove {
            match remote.remove_linked_mac(&core, &mac.id) {
                Ok(Some((name, host, key))) => {
                    self.on_remote_mac_removed(&mac.id);
                    let (tx, rx) = mpsc::channel();
                    let core_bg = core.clone();
                    std::thread::spawn(move || {
                        let res = match core_bg.remote.get() {
                            Some(remote) => remote.unlink_remote_mac(&host, &key),
                            None => Err("offline".into()),
                        };
                        let _ = tx.send((name, res));
                    });
                    self.environments.unlink_rx.push(rx);
                }
                Ok(None) => {}
                Err(why) => self.toast_as(Tone::Bad, format!("Could not remove {}: {why}", mac.name)),
            }
            self.environments.removing_mac = None;
        } else if keep || modal.should_close() {
            self.environments.removing_mac = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_typed_one_key_at_a_time_keeps_its_order() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut input = String::new();
        for key in [None, None].into_iter().chain("k7qfm3xd".chars().map(Some)) {
            let events = key.map(|c| egui::Event::Text(c.to_string())).into_iter().collect();
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| code_box(ui, &mut input).request_focus());
        }
        assert_eq!(input, "K7QF-M3XD");
    }
}

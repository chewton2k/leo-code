use super::*;
use crate::trackers::{self, Source, Tracker};
use std::sync::atomic::{AtomicBool, Ordering};

const LINEAR_KEYS: &str = "https://linear.app/settings/account/security";
const JIRA_TOKENS: &str = "https://id.atlassian.com/manage-profile/security/api-tokens";

#[derive(Default)]
pub(super) struct Tickets {
    open: Option<Source>,
    site: String,
    email: String,
    key: String,
    error: String,
    job: super::Trial<(), String>,
    leaving: Option<(Source, Job<Result<(), String>>)>,
    reveal: bool,
}

impl Tickets {
    fn show(&mut self, open: Option<Source>) {
        if let Some((stop, _)) = self.job.take() {
            stop.store(true, Ordering::SeqCst);
        }
        self.key.clear();
        self.error.clear();
        self.open = open;
    }
}

fn field(ui: &mut Ui, label: &str, hint: &str, value: &mut String, secret: bool, beside: bool) -> bool {
    let mut entered = false;
    let mut edit = |ui: &mut Ui, label: egui::Id| {
        let edit = egui::TextEdit::singleline(value).id(egui::Id::new(("tickets", hint, secret))).hint_text(hint.to_string()).password(secret);
        let response = ui.add(text_field(edit.desired_width(f32::INFINITY))).labelled_by(label);
        entered = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    };
    if beside {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let label = ui.allocate_ui_with_layout(egui::vec2(98.0, 34.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(98.0);
                ui.label(RichText::new(label).color(p().faint)).id
            }).inner;
            edit(ui, label);
        });
        ui.add_space(10.0);
    } else {
        let label = ui.label(RichText::new(label).size(13.0).color(p().faint)).id;
        ui.add_space(6.0);
        edit(ui, label);
    }
    entered
}

impl App {
    pub(super) fn open_tickets(&mut self) {
        self.open_connectors();
        self.tickets.reveal = true;
    }

    fn poll_tickets(&mut self) {
        if let Some(done) = self.tickets.job.as_ref().and_then(|(_, job)| job.lock().unwrap_or_else(|e| e.into_inner()).take()) {
            self.tickets.job = None;
            match done {
                Ok(()) => self.tickets.show(None),
                Err(why) => self.tickets.error = why,
            }
        }
        if let Some((source, done)) = self.tickets.leaving.as_ref().and_then(|(source, job)| Some((*source, job.lock().unwrap_or_else(|e| e.into_inner()).take()?))) {
            self.tickets.leaving = None;
            match done {
                Ok(()) => self.toast(format!("Disconnected {}", source.name())),
                Err(why) => self.toast_as(Tone::Bad, why),
            }
        }
    }

    pub(super) fn tickets_section(&mut self, ui: &mut Ui) {
        self.poll_tickets();
        let trackers = self.core.lock().settings.trackers.clone();
        ui.add_space(24.0);
        let title = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            settings_label(ui, "Tickets");
            info(ui, "Leo only reads them. Keys stay in your Mac's Keychain.");
        }).response;
        if std::mem::take(&mut self.tickets.reveal) {
            title.scroll_to_me(Some(Align::Min));
        }
        ui.add_space(8.0);
        settings_rows(ui, |ui| {
            for source in Source::ALL {
                self.ticket_row(ui, source, trackers.iter().find(|t| t.source == source));
            }
        });
    }

    fn ticket_row(&mut self, ui: &mut Ui, source: Source, tracker: Option<&Tracker>) {
        let open = self.tickets.open == Some(source);
        let refused = tracker.is_some_and(Tracker::refused);
        let (mut show, mut leave) = (None, false);
        let free = self.tickets.leaving.is_none();
        setting(
            ui,
            source == Source::ALL[0],
            |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add(tracker_logo(source, 20.0));
                if tracker.is_none() {
                    label_with_note(ui, source.name(), if source == Source::Jira { "Jira Cloud only" } else { "" });
                    return;
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    label_with_note(ui, source.name(), if source == Source::Jira { "Jira Cloud only" } else { "" });
                    match tracker {
                        Some(_) if refused => super::settings::quiet(ui, &source.needs_key(), p().warn),
                        Some(tracker) => super::settings::quiet(ui, &format!("Connected as {}", tracker.name), p().faint),
                        None => {}
                    }
                });
            },
            |ui| {
                let name = source.name();
                if tracker.is_some() {
                    leave = ui.add_enabled(free, secondary_button("Disconnect")).on_hover_text(format!("Disconnect {name}")).clicked();
                }
                if open {
                    if ui.add(secondary_button("Cancel")).clicked() {
                        show = Some(None);
                    }
                } else if tracker.is_none() || refused {
                    let label = if refused { "New key" } else { "Connect" };
                    if ui.add(secondary_button(label)).on_hover_text(format!("{label}: {name}")).clicked() {
                        show = Some(Some(source));
                    }
                }
            },
        );
        if let Some(open) = show {
            self.tickets.show(open);
        }
        if let Some(tracker) = tracker.filter(|_| leave) {
            if open {
                self.tickets.show(None);
            }
            let (core, tracker) = (self.core.clone(), tracker.clone());
            self.tickets.leaving = Some((source, spawn_job(ui.ctx(), move || trackers::disconnect(&core, &tracker))));
        }
        if open && self.tickets.open == Some(source) {
            self.ticket_form(ui, source);
        }
    }

    fn ticket_form(&mut self, ui: &mut Ui, source: Source) {
        let busy = self.tickets.job.is_some();
        let indent = if ui.available_width() < 440.0 { 0 } else { 36 };
        let mut go = false;
        Frame::new().inner_margin(Margin { left: indent, right: 0, top: 2, bottom: 18 }).show(ui, |ui| {
            ui.set_max_width(520.0);
            let form = &mut self.tickets;
            ui.add_enabled_ui(!busy, |ui| match source {
                Source::Linear => go |= field(ui, "API key", "lin_api_…", &mut form.key, true, false),
                Source::Jira => {
                    go |= field(ui, "Site", "campus.atlassian.net", &mut form.site, false, true);
                    go |= field(ui, "Email", "you@example.com", &mut form.email, false, true);
                    go |= field(ui, "API token", "", &mut form.key, true, true);
                }
            });
            if !form.error.is_empty() {
                ui.add_space(8.0);
                super::settings::quiet(ui, &form.error, p().bad);
            }
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                go |= ui.add_enabled(!busy, primary_button(if busy { "Connecting…" } else { "Connect" })).clicked();
                let (label, url) = if source == Source::Linear { ("Make a read-only key", LINEAR_KEYS) } else { ("Make a token", JIRA_TOKENS) };
                if icon_pill_button(ui, icon::ARROW_SQUARE_OUT, label, label).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            });
        });
        if go && !busy {
            self.tickets.error.clear();
            let stop = Arc::new(AtomicBool::new(false));
            let (core, stopped) = (self.core.clone(), stop.clone());
            let (site, email, key) = (self.tickets.site.clone(), self.tickets.email.clone(), self.tickets.key.clone());
            let job = spawn_job(ui.ctx(), move || trackers::connect(&core, source, &site, &email, &key, &stopped));
            self.tickets.job = Some((stop, job));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(app: &mut App, ctx: &egui::Context) -> String {
        let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0))), ..Default::default() };
        let _ = ctx.run_ui(input(), |ui| app.tickets_section(ui));
        let out = ctx.run_ui(input(), |ui| app.tickets_section(ui));
        out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_form_keeps_what_was_typed_after_an_error_and_never_shows_the_key() {
        let dir = crate::core::tests::TestDir::new();
        let core = dir.core();
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let text = shown(&mut app, &ctx);
        assert!(text.contains("Linear") && text.contains("Jira") && !text.contains("API key"), "{text}");
        app.tickets.show(Some(Source::Jira));
        (app.tickets.site, app.tickets.key) = ("campus.atlassian.net".into(), "secret-token".into());
        app.tickets.job = Some((Default::default(), Arc::new(Mutex::new(Some(Err("That token did not work".to_string()))))));
        let text = shown(&mut app, &ctx);
        assert!(text.contains("That token did not work") && text.contains("campus.atlassian.net") && !text.contains("secret-token"), "{text}");
        let stop = Arc::new(AtomicBool::new(false));
        app.tickets.job = Some((stop.clone(), Default::default()));
        assert!(shown(&mut app, &ctx).contains("Connecting…"));
        app.tickets.show(None);
        assert!(stop.load(Ordering::SeqCst) && app.tickets.key.is_empty() && app.tickets.job.is_none());
        core.update(|st| st.settings.trackers.push(Tracker { source: Source::Linear, secret: "none".into(), site: String::new(), cloud: String::new(), email: String::new(), name: "Sam".into() }));
        let text = shown(&mut app, &ctx);
        assert!(text.contains("Connected as Sam") && text.contains("Disconnect"), "{text}");
    }
}

use super::*;
use eframe::egui::KeyboardShortcut;

const OWN: [(&str, &str); 2] = [("MessageAnywhere", "New message from anywhere"), ("PictureAnywhere", "Picture of a window")];
const PICTURE: usize = 1;
const TAKEN: &str = "Another app uses this shortcut";

static ARRIVED: Mutex<Vec<Arrived>> = Mutex::new(Vec::new());

enum Arrived {
    Message,
    Picture(PathBuf),
    NoPicture(&'static str),
    NotAllowed,
}

fn arrive(ctx: &egui::Context, what: Arrived) {
    ARRIVED.lock().unwrap_or_else(|e| e.into_inner()).push(what);
    crate::mac::come_forward();
    ctx.request_repaint();
}

fn picture_of(window: u32) -> Arrived {
    if !crate::computer::may_record() {
        return Arrived::NotAllowed;
    }
    let Some(bytes) = crate::computer::window_picture(window) else { return Arrived::NoPicture("Couldn't take a picture of that window") };
    match crate::store::Store::save_attachment(&crate::store::Store::default_dir(), &bytes) {
        Ok(path) => Arrived::Picture(path),
        Err(err) => {
            eprintln!("leo: could not save the picture of a window: {err}");
            Arrived::NoPicture("Couldn't save the picture")
        }
    }
}

pub(super) fn watch(ctx: &egui::Context) {
    let ctx = ctx.clone();
    crate::mac::watch_hot_keys(move |at| {
        if at as usize != PICTURE {
            return arrive(&ctx, Arrived::Message);
        }
        match crate::mac::front_window() {
            Ok(window) => {
                let ctx = ctx.clone();
                std::thread::spawn(move || arrive(&ctx, picture_of(window)));
            }
            Err(why) => arrive(&ctx, Arrived::NoPicture(why)),
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hot {
    keys: KeyboardShortcut,
    code: u16,
}

impl Hot {
    fn read(saved: &str) -> Option<Self> {
        let (keys, code) = saved.split_once(' ')?;
        Some(Self { keys: keys::read(keys).filter(|keys| reaches_other_apps(*keys))?, code: code.parse().ok()? })
    }

    fn write(self) -> String {
        format!("{} {}", keys::write(self.keys), self.code)
    }

    fn native(self) -> (u32, u32) {
        let m = self.keys.modifiers;
        let held = [(m.command, 1u32 << 8), (m.shift, 1 << 9), (m.alt, 1 << 11), (m.ctrl, 1 << 12)];
        (self.code.into(), held.into_iter().filter(|(held, _)| *held).map(|(_, bit)| bit).sum())
    }
}

fn reaches_other_apps(keys: KeyboardShortcut) -> bool {
    let m = keys.modifiers;
    m.command || m.ctrl || m.alt
}

#[derive(Default)]
pub(super) struct Anywhere {
    pub(super) recording: Option<usize>,
    refused: Option<(usize, &'static str)>,
    set: [Option<Hot>; OWN.len()],
    held: [Option<Hot>; OWN.len()],
    taken: [bool; OWN.len()],
    not_allowed: bool,
}

impl Anywhere {
    pub(super) fn new(saved: &std::collections::BTreeMap<String, String>) -> Self {
        Self { set: OWN.map(|(name, _)| saved.get(name).and_then(|keys| Hot::read(keys))), ..Default::default() }
    }

    pub(super) fn stop_recording(&mut self) {
        (self.recording, self.refused) = (None, None);
    }

    pub(super) fn user_of(&self, wanted: KeyboardShortcut) -> Option<&'static str> {
        OWN.iter().zip(self.set).find(|(_, hot)| hot.is_some_and(|hot| hot.keys == wanted)).map(|((_, label), _)| *label)
    }

    pub(super) fn matches(&self, needle: &str) -> Vec<usize> {
        let keys = |at: usize| self.set[at].map(|hot| keys::show(hot.keys).to_lowercase()).unwrap_or_default();
        (0..OWN.len()).filter(|&at| OWN[at].1.to_lowercase().contains(needle) || keys(at).contains(needle)).collect()
    }

    pub(super) fn release(&mut self) {
        for at in 0..OWN.len() {
            crate::mac::hold_hot_key(at, None);
        }
        self.held = Default::default();
    }
}

impl App {
    pub(super) fn follow_anywhere(&mut self, ctx: &egui::Context) {
        let listed = self.records_shortcuts();
        if !listed {
            self.anywhere.stop_recording();
        }
        let recording = listed && (self.recording.is_some() || self.anywhere.recording.is_some()) && ctx.input(|i| i.focused);
        for at in 0..OWN.len() {
            let wanted = self.anywhere.set[at].filter(|_| !recording);
            if self.anywhere.held[at] != wanted {
                self.anywhere.taken[at] = !crate::mac::hold_hot_key(at, wanted.map(Hot::native));
                self.anywhere.held[at] = wanted;
            }
        }
        let arrived = std::mem::take(&mut *ARRIVED.lock().unwrap_or_else(|e| e.into_inner()));
        for what in arrived {
            self.arrived(what);
        }
    }

    fn arrived(&mut self, what: Arrived) {
        match what {
            Arrived::NoPicture(why) => return self.toast(why),
            Arrived::NotAllowed => return self.anywhere.not_allowed = true,
            Arrived::Message | Arrived::Picture(_) => {}
        }
        self.show_shortcuts = false;
        self.close_palette();
        match what {
            Arrived::Picture(path) => self.add_picture(path),
            _ => self.new_thread_on_show(),
        }
    }

    fn add_picture(&mut self, path: PathBuf) {
        self.clear_remote();
        (self.show_settings, self.show_agents, self.editor.expanded) = (false, false, false);
        (self.compare, self.captain_form, self.review_page) = (None, None, None);
        if self.draft_key().is_none() {
            self.ask_without_project();
        }
        let opening = self.opening.as_mut().and_then(|opening| {
            opening.focus = true;
            opening.to.thread.clone()
        });
        if let Some(owner) = opening.or_else(|| self.draft_key().map(str::to_owned)) {
            composer::add_image(&owner, path);
        }
        self.focus_composer = true;
        if self.question_waits() {
            self.toast_as(Tone::Good, "Picture added to your message");
        }
    }

    pub(super) fn recording_dialog(&mut self, ctx: &egui::Context) {
        let id = egui::Id::new("allow-screen-recording");
        if self.anywhere.not_allowed {
            let modal = dialog(ctx, id).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(220.0, 412.0));
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 5.0);
                ui.add(egui::Label::new(RichText::new("Allow Leo Code in Screen Recording, then reopen Leo.").font(medium(16.0)).color(p().text)).wrap());
                let note = "macOS asks again after each Leo update. If Leo Code is already on in the list, turn it off and on.";
                ui.add(egui::Label::new(RichText::new(note).color(p().muted)).wrap());
                ui.add_space(15.0);
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                    let open = ui.add(primary_button("Open System Settings").min_size(egui::vec2(0.0, 32.0)));
                    let later = ui.add(secondary_button("Not now").min_size(egui::vec2(0.0, 32.0)));
                    if !open.has_focus() && !later.has_focus() {
                        open.request_focus();
                    }
                    self.hot.insert("recording-open", open.rect);
                    self.hot.insert("recording-later", later.rect);
                    (open.clicked(), later.clicked())
                })
                .inner
            });
            let (open, later) = modal.inner;
            if open {
                std::thread::spawn(|| {
                    let _ = std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture").status();
                });
            }
            self.anywhere.not_allowed = !open && !later && !modal.should_close();
        }
        linger(ctx, id);
    }

    pub(super) fn record_anywhere(&mut self, ctx: &egui::Context) -> bool {
        let Some(at) = self.anywhere.recording.filter(|_| self.records_shortcuts()) else { return false };
        match take_press(ctx) {
            Some((Key::Escape, _, modifiers)) if !modifiers.any() => self.anywhere.stop_recording(),
            Some((key, physical, modifiers)) => {
                self.set_anywhere(at, keys::chord(modifiers, key), physical, |hot| crate::mac::hold_hot_key(at, Some(hot.native())));
            }
            None => {}
        }
        true
    }

    fn set_anywhere(&mut self, at: usize, wanted: KeyboardShortcut, physical: Option<Key>, hold: impl Fn(Hot) -> bool) {
        let hot = keys::key_code(physical.unwrap_or(wanted.logical_key)).map(|code| Hot { keys: wanted, code });
        let leo = self.keys.taken(wanted) || self.anywhere.user_of(wanted).is_some_and(|label| label != OWN[at].1);
        let refused = match hot {
            _ if !reaches_other_apps(wanted) => Some("Add ⌘, ⌃ or ⌥"),
            _ if leo => Some("Leo already uses this shortcut"),
            None => Some("Use another key"),
            Some(hot) => (!hold(hot)).then_some(TAKEN),
        };
        self.anywhere.recording = None;
        self.anywhere.refused = refused.map(|why| (at, why));
        self.anywhere.held[at] = hot.filter(|_| refused.is_none());
        if refused.is_none() {
            self.anywhere.taken[at] = false;
            self.save_anywhere(at, hot);
        }
    }

    fn save_anywhere(&mut self, at: usize, hot: Option<Hot>) {
        self.anywhere.set[at] = hot;
        let mut settings = self.core.lock().settings.clone();
        match hot {
            Some(hot) => settings.shortcuts.insert(OWN[at].0.into(), hot.write()),
            None => settings.shortcuts.remove(OWN[at].0),
        };
        self.core.save_settings(settings);
    }

    pub(super) fn anywhere_rows(&mut self, ui: &mut Ui, needle: &str) {
        let shown = self.anywhere.matches(needle);
        if shown.is_empty() {
            return;
        }
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            settings_label(ui, "In every app");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("Leo must be open").size(12.0).color(p().faint));
            });
        });
        ui.add_space(8.0);
        settings_rows(ui, |ui| {
            for (i, at) in shown.into_iter().enumerate() {
                if i > 0 {
                    let r = ui.cursor();
                    ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
                }
                self.anywhere_row(ui, at);
            }
        });
    }

    fn anywhere_row(&mut self, ui: &mut Ui, at: usize) {
        let (name, label) = OWN[at];
        let set = self.anywhere.set[at];
        let waiting = self.anywhere.recording == Some(at);
        let refused = self.anywhere.refused.filter(|(of, _)| *of == at).map(|(_, why)| why);
        let why = refused.or(self.anywhere.taken[at].then_some(TAKEN)).filter(|_| !waiting);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 40.0), Layout::right_to_left(Align::Center), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let target = match set {
                    Some(hot) if !waiting => {
                        let bg_idx = ui.painter().add(egui::Shape::Noop);
                        let target = ui.scope_builder(egui::UiBuilder::new().id_salt(name).sense(Sense::click()), |ui| {
                            for cap in keys::caps(&keys::show(hot.keys)).into_iter().rev() {
                                keycap(ui, cap);
                            }
                        });
                        let bg = row_fill(ui, &target.response, false);
                        ui.painter().set(bg_idx, egui::Shape::rect_filled(target.response.rect.expand2(egui::vec2(4.0, 3.0)), 6, bg));
                        target.response
                    }
                    _ => {
                        let (text, color) = if waiting { ("Press keys…", p().running) } else { ("Not set", p().muted) };
                        ui.add(egui::Button::new(RichText::new(text).color(color)))
                    }
                };
                target.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{label} shortcut")));
                let target = target.on_hover_text("Change this shortcut").on_hover_cursor(egui::CursorIcon::PointingHand);
                self.hot.insert(name, target.rect);
                if target.clicked() {
                    (self.recording, self.rebind_refused) = (None, None);
                    self.anywhere.refused = None;
                    self.anywhere.recording = (!waiting).then_some(at);
                }
                if set.is_some() && !waiting {
                    ui.add_space(8.0);
                    if reset_arrow(ui, label, true) {
                        self.anywhere.refused = None;
                        self.save_anywhere(at, None);
                    }
                }
                if let Some(why) = why {
                    ui.add_space(8.0);
                    ui.label(RichText::new(why).color(p().warn));
                }
            });
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(label).color(p().text)).wrap());
                if at == PICTURE {
                    info(ui, "macOS asks for Screen Recording the first time, and again after each Leo update.");
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Modifiers as M;

    fn app() -> (App, Arc<crate::core::tests::TestDir>) {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        (App::new(Core::new(store, || {}), lock, Default::default()), dir)
    }

    #[test]
    fn a_shortcut_for_every_app_starts_empty_is_saved_and_clears() {
        let (mut app, _dir) = app();
        assert_eq!(app.anywhere.set, [None; OWN.len()]);
        app.set_anywhere(0, keys::chord(M::CTRL | M::ALT, Key::N), Some(Key::N), |_| true);
        let saved = app.core.lock().settings.shortcuts.clone();
        assert_eq!(saved["MessageAnywhere"], "ctrl+alt+N 45");
        let hot = Anywhere::new(&saved).set[0].unwrap();
        assert_eq!((hot.native(), keys::show(hot.keys)), ((45, (1 << 12) + (1 << 11)), "⌃⌥N".into()));
        assert_eq!(Keys::new(&saved).label(Action::NewThread), "⌘N");
        app.save_anywhere(0, None);
        assert!(app.core.lock().settings.shortcuts.is_empty());
        for bad in ["", "N 45", "shift+N 45", "ctrl+N", "ctrl+Nope 3", "ctrl+N x"] {
            assert_eq!(Hot::read(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_key_is_held_by_its_place_on_the_keyboard_and_named_by_its_letter() {
        let (mut app, _dir) = app();
        app.set_anywhere(0, keys::chord(M::CTRL | M::ALT, Key::A), Some(Key::Q), |hot| hot.code == 12);
        assert_eq!(app.core.lock().settings.shortcuts["MessageAnywhere"], "ctrl+alt+A 12");
        for (key, code) in [(Key::Delete, 0x75), (Key::Backspace, 0x33), (Key::ArrowUp, 0x7E), (Key::Minus, 27), (Key::Quote, 39), (Key::Comma, 43), (Key::Space, 49), (Key::F5, 0x60), (Key::Num1, 18)] {
            assert_eq!(keys::key_code(key), Some(code), "{key:?}");
        }
    }

    #[test]
    fn refused_keys_say_why_and_keep_the_old_ones() {
        let (mut app, _dir) = app();
        app.set_anywhere(0, keys::chord(M::CTRL | M::ALT, Key::N), None, |_| true);
        for (modifiers, key, why) in [
            (M::NONE, Key::N, "Add ⌘, ⌃ or ⌥"),
            (M::SHIFT, Key::F5, "Add ⌘, ⌃ or ⌥"),
            (M::COMMAND, Key::K, "Leo already uses this shortcut"),
            (M::COMMAND, Key::Q, "Leo already uses this shortcut"),
            (M::CTRL, Key::C, "Leo already uses this shortcut"),
            (M::CTRL | M::ALT, Key::Insert, "Use another key"),
        ] {
            app.anywhere.recording = Some(0);
            app.set_anywhere(0, keys::chord(modifiers, key), None, |_| panic!("{why}"));
            assert_eq!((app.anywhere.refused, app.anywhere.recording), (Some((0, why)), None));
        }
        app.set_anywhere(0, keys::chord(M::COMMAND, Key::Space), None, |_| false);
        assert_eq!(app.anywhere.refused, Some((0, TAKEN)));
        assert_eq!(app.anywhere.held[0], None, "the old keys are registered again");
        assert_eq!(app.core.lock().settings.shortcuts["MessageAnywhere"], "ctrl+alt+N 45");
        app.set_anywhere(0, keys::chord(M::COMMAND | M::ALT, Key::N), None, |_| true);
        app.rebind(Action::Sidebar, keys::chord(M::COMMAND | M::ALT, Key::N));
        assert!(app.rebind_refused.unwrap().contains("New message from anywhere"));
    }

    #[test]
    fn a_message_from_anywhere_opens_the_new_page_and_keeps_an_unsent_draft() {
        let (mut app, dir) = app();
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let thread = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.open_thread(project.clone(), thread);
        app.sync_draft();
        app.draft = "in the thread".into();
        app.new_thread();
        app.sync_draft();
        app.draft = "not sent yet".into();
        (app.show_settings, app.show_shortcuts, app.focus_composer) = (true, true, false);
        app.arrived(Arrived::Message);
        app.sync_draft();
        assert!(!app.show_settings && !app.show_shortcuts && app.focus_composer && app.composing);
        assert_eq!((app.thread.as_ref(), app.project.as_ref()), (None, Some(&project)));
        assert_eq!(app.draft, "not sent yet");
    }

    #[test]
    fn a_picture_joins_the_draft_on_screen_and_closes_what_covers_it() {
        let (mut app, dir) = app();
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let thread = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.open_thread(project, thread.clone());
        app.sync_draft();
        app.draft = "look at this".into();
        (app.show_settings, app.show_shortcuts, app.focus_composer) = (true, true, false);
        app.arrived(Arrived::Picture("one.png".into()));
        app.arrived(Arrived::Picture("two.png".into()));
        app.sync_draft();
        assert!(!app.show_settings && !app.show_shortcuts && app.focus_composer);
        assert_eq!((app.thread.as_deref(), app.draft.as_str()), (Some(thread.as_str()), "look at this"));
        assert_eq!(composer::take_images(Some(&thread)), [PathBuf::from("one.png"), PathBuf::from("two.png")]);
        app.show_settings = true;
        app.arrived(Arrived::NoPicture("No window in front"));
        app.arrived(Arrived::NotAllowed);
        assert!(app.show_settings && app.anywhere.not_allowed);
        assert!(composer::take_images(Some(&thread)).is_empty(), "no empty picture is added");
    }

    #[test]
    fn each_shortcut_refuses_the_keys_of_the_other() {
        let (mut app, _dir) = app();
        app.set_anywhere(0, keys::chord(M::CTRL | M::ALT, Key::N), None, |_| true);
        app.set_anywhere(PICTURE, keys::chord(M::CTRL | M::ALT, Key::N), None, |_| true);
        assert_eq!(app.anywhere.refused, Some((PICTURE, "Leo already uses this shortcut")));
        app.set_anywhere(PICTURE, keys::chord(M::CTRL | M::ALT, Key::P), None, |_| true);
        assert_eq!(app.core.lock().settings.shortcuts["PictureAnywhere"], "ctrl+alt+P 35");
    }
}

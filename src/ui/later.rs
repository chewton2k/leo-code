use super::*;
use crate::core::snooze::{clock, long_label, on_day, short_label, times};
use crate::core::unix_now;

const HOLD: f64 = 0.4;
pub(crate) const DATED: i64 = 6 * 86_400;

pub(super) enum Pick {
    At(i64),
    Ask,
}

pub(super) struct PickTime {
    at: egui::Pos2,
    day: i32,
    time: String,
    shown: bool,
}

pub(super) type RowPlace = (egui::Id, usize, f32);

#[derive(Default)]
pub(super) struct Snoozing {
    ask: Option<(String, PickTime, Option<RowPlace>)>,
    pub(super) open_row: Option<RowPlace>,
    send: Option<(Option<String>, PickTime)>,
    pub(super) open_send: bool,
}

enum Sending {
    Now,
    At(i64, Option<Provider>),
    Ask,
}

pub(crate) fn date(at: i64) -> String {
    let tm = crate::core::local_tm(at);
    format!("{} {}", tm.tm_mday, schedules::MONTHS[tm.tm_mon as usize % 12])
}

pub(crate) fn evening(now: i64) -> (&'static str, &'static str, i64) {
    if now > on_day(now, 0, 21, 30) { (icon::SUN, "Tomorrow", on_day(now, 1, 9, 0)) } else { (icon::MOON, "Tonight", on_day(now, 0, 22, 0)) }
}

pub(crate) fn when(st: &State, t: &Thread, later: &Later, now: i64) -> (String, bool) {
    if let Some(why) = st.held(t, later, now) {
        return (why, true);
    }
    if later.at <= now {
        return ("Sends next".into(), false);
    }
    let at = if later.at - now > DATED { format!("{} {}", date(later.at), clock(later.at)) } else { long_label(now, later.at) };
    if later.reset_of.is_some() {
        return (format!("At reset {at}"), false);
    }
    let mut letters = at.chars();
    (letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect(), false)
}

pub(super) fn time_menu(ui: &mut Ui, times: &[(&str, i64)]) -> Option<Pick> {
    let mut picked = None;
    for &(name, at) in times {
        let glyph = match name {
            "In 1 hour" => icon::CLOCK,
            "Tonight" => icon::MOON,
            "Tomorrow morning" => icon::SUN,
            _ => icon::CALENDAR_BLANK,
        };
        if menu_item(ui, glyph, name, &clock(at), p().text).clicked() {
            picked = Some(Pick::At(at));
        }
    }
    if menu_item(ui, icon::CALENDAR_PLUS, "Pick a time…", "", p().text).clicked() {
        picked = Some(Pick::Ask);
    }
    picked
}

fn day_name(now: i64, ahead: i32) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let tm = crate::core::local_tm(on_day(now, ahead, 12, 0));
    match ahead {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        _ => format!("{} {} {}", ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][tm.tm_wday as usize % 7], tm.tm_mday, MONTHS[tm.tm_mon as usize % 12]),
    }
}

fn picked_at(now: i64, day: i32, time: &str) -> Result<i64, Option<&'static str>> {
    let (hour, min) = schedules::parse_time(time).ok_or(None)?;
    let at = on_day(now, day, hour.into(), min.into());
    if at > now { Ok(at) } else { Err(Some("Already passed")) }
}

impl PickTime {
    pub(super) fn new(at: egui::Pos2) -> Self {
        let now = unix_now();
        Self { at, day: i32::from(on_day(now, 0, 18, 0) <= now), time: format_time(18, 0, false), shown: false }
    }

    pub(super) fn show(&mut self, ui: &Ui) -> Option<Option<i64>> {
        let (ctx, id) = (ui.ctx().clone(), egui::Id::new("pick-time"));
        let fresh = !std::mem::replace(&mut self.shown, true);
        if fresh {
            egui::Popup::open_id(&ctx, id);
        }
        let now = unix_now();
        let mut answer = None;
        let shown = egui::Popup::new(id, ctx.clone(), self.at, ui.layer_id())
            .open_memory(None)
            .frame(Frame::popup(&ctx.global_style()).inner_margin(14))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(290.0);
                ui.spacing_mut().item_spacing.y = 12.0;
                let names = [0, 1, 2].map(|ahead| day_name(now, ahead));
                ui.vertical(|ui| {
                    egui::containers::menu::menu_style(ui.style_mut());
                    menu_rows(ui);
                    for (ahead, name) in (0..).zip(&names) {
                        menu_pick(ui, &mut self.day, ahead, name);
                    }
                });
                ui.horizontal(|ui| {
                    let field = text_field(egui::TextEdit::singleline(&mut self.time).id(id.with("time")).char_limit(8).desired_width(96.0));
                    let field = ui.add(field).on_hover_text("Time");
                    if fresh {
                        field.request_focus();
                    }
                    let at = picked_at(now, self.day, &self.time);
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let set = ui.add_enabled(at.is_ok(), primary_button("Set").min_size(egui::vec2(56.0, 32.0)));
                        if let Ok(at) = at && (set.clicked() || enter) {
                            answer = Some(at);
                        }
                        let (hint, ink) = match at {
                            Ok(_) => return,
                            Err(Some(why)) => (why.to_string(), p().warn),
                            Err(None) => (format!("Like {}", format_time(18, 30, false)), p().faint),
                        };
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(hint).size(13.0).color(ink)).truncate());
                        });
                    });
                });
            });
        if answer.is_some() {
            egui::Popup::close_id(&ctx, id);
        }
        (shown.is_none() || answer.is_some()).then_some(answer)
    }
}

impl App {
    pub(super) fn snooze_menu(&mut self, ui: &mut Ui, t: &Thread, row: Option<RowPlace>) {
        if t.snooze.is_some() {
            if menu_item(ui, icon::ALARM, "Wake now", "", p().text).clicked() {
                self.wake_thread(&t.id);
                ui.close();
            }
            return;
        }
        let (can, waits) = {
            let st = self.core.lock();
            (st.snoozable(t), st.needs_answer(&t.id))
        };
        if !can {
            return;
        }
        if waits {
            ui.add_enabled_ui(false, |ui| menu_item(ui, icon::CLOCK, "Snooze", "Answer it first", p().faint));
            return;
        }
        let at = ui.min_rect().left_bottom();
        let mut picked = None;
        let more = submenu_button(icon::CLOCK, "Snooze");
        more.ui(ui, |ui| {
            menu_rows(ui);
            ui.set_width(232.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            picked = time_menu(ui, &times(unix_now()));
        });
        let Some(picked) = picked else { return };
        egui::Popup::close_all(ui.ctx());
        match picked {
            Pick::At(until) => self.snooze_thread(ui.ctx(), &t.id, until, row),
            Pick::Ask => self.snoozing.ask = Some((t.id.clone(), PickTime::new(at), row)),
        }
        ui.ctx().request_repaint();
    }

    pub(super) fn snooze_card(&mut self, ui: &Ui) {
        let Some((thread, mut pick, row)) = self.snoozing.ask.take() else { return };
        match pick.show(ui) {
            None => self.snoozing.ask = Some((thread, pick, row)),
            Some(Some(until)) => self.snooze_thread(ui.ctx(), &thread, until, row),
            Some(None) => {}
        }
    }

    pub(super) fn later_blocked(&self) -> Option<&'static str> {
        if self.thread.is_none() && self.second.is_some() {
            Some("Not with Try two")
        } else if composer::is_leo_command(&self.draft) {
            Some("Commands run right away")
        } else if self.thread.as_ref().is_some_and(|id| self.links.contains_key(id)) {
            Some("Not with a linked issue")
        } else {
            None
        }
    }

    pub(super) fn send_menu(&mut self, ui: &mut Ui, t: Option<&Thread>, send: &egui::Response, can_send: bool) -> bool {
        let asked = self.in_beside == self.beside_active() && std::mem::take(&mut self.snoozing.open_send);
        self.pick_send_time(ui);
        if !can_send || t.is_some_and(|t| !self.core.lock().sends_later(t)) {
            return false;
        }
        let (ctx, id) = (ui.ctx().clone(), egui::Id::new(if self.in_beside { "send-later-beside" } else { "send-later" }));
        let held_id = id.with("held");
        let (now, pressed, down, since) = ui.input(|i| (i.time, i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.press_start_time()));
        let mut held = !pressed && ui.data(|d| d.get_temp::<bool>(held_id)).unwrap_or(false);
        let key = send.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, Key::F10));
        let mut open = asked || key || send.secondary_clicked();
        if let Some(since) = since.filter(|_| !held && down && send.is_pointer_button_down_on()) {
            let left = HOLD - (now - since);
            if left <= 0.0 {
                (held, open) = (true, true);
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(left));
            }
        }
        ui.data_mut(|d| d.insert_temp(held_id, held));
        let mut picked = None;
        egui::Popup::menu(send)
            .id(id)
            .open_memory(open.then_some(egui::SetOpenCommand::Bool(true)))
            .close_behavior(if held { egui::PopupCloseBehavior::IgnoreClicks } else { egui::PopupCloseBehavior::CloseOnClickOutside })
            .show(|ui| {
                menu_list(ui);
                ui.set_width(260.0);
                picked = self.send_times(ui, t);
            });
        let eaten = held && send.clicked();
        let Some(picked) = picked else { return eaten };
        egui::Popup::close_id(&ctx, id);
        match picked {
            Sending::Now if t.is_some_and(Thread::busy) => self.steer(),
            Sending::Now => self.send(),
            Sending::At(at, reset_of) => self.send_at(Some((at, reset_of))),
            Sending::Ask => {
                self.snoozing.ask = None;
                self.snoozing.send = Some((self.draft_key().map(str::to_owned), PickTime::new(send.rect.left_top())));
            }
        }
        ctx.request_repaint();
        true
    }

    fn send_times(&self, ui: &mut Ui, t: Option<&Thread>) -> Option<Sending> {
        let now = unix_now();
        let (provider, reset, enter) = {
            let st = self.core.lock();
            let provider = t.map_or_else(|| st.first_provider(self.provider, &self.model), |t| st.next_provider(t));
            (provider, st.reset_time(provider, now), st.settings.send_on_enter)
        };
        let busy = t.is_some_and(Thread::busy);
        let waits = busy && (composer::has_images(self.draft_key()) || self.draft.trim_start().starts_with('/'));
        let key = if busy { "" } else if enter { "↵" } else { "⌘↵" };
        let mut picked = None;
        if menu_item(ui, icon::ARROW_UP, if waits { "Queue" } else { "Send now" }, key, p().text).clicked() {
            picked = Some(Sending::Now);
        }
        let blocked = self.later_blocked();
        if let Some(why) = blocked {
            Frame::new().inner_margin(Margin { left: 32, right: 8, top: 5, bottom: 5 }).show(ui, |ui| {
                ui.label(RichText::new(why).size(12.0).color(p().faint));
            });
        }
        ui.add_enabled_ui(blocked.is_none(), |ui| {
            let ink = if blocked.is_none() { p().text } else { p().faint };
            let (glyph, name, at) = evening(now);
            if menu_item(ui, glyph, name, &clock(at), ink).clicked() {
                picked = Some(Sending::At(at, None));
            }
            let stamp = reset.map_or_else(|| "No time yet".into(), |at| if at - now > DATED { date(at) } else { short_label(now, at) });
            ui.add_enabled_ui(reset.is_some(), |ui| {
                if menu_item(ui, icon::ARROW_CLOCKWISE, "When my limit resets", &stamp, if reset.is_some() { ink } else { p().faint }).clicked()
                    && let Some(at) = reset
                {
                    picked = Some(Sending::At(at, Some(provider)));
                }
            });
            if menu_item(ui, icon::CALENDAR_BLANK, "Pick a time…", "", ink).clicked() {
                picked = Some(Sending::Ask);
            }
        });
        picked
    }

    fn pick_send_time(&mut self, ui: &Ui) {
        let Some((owner, mut pick)) = self.snoozing.send.take() else { return };
        if owner.as_deref() != self.draft_key() {
            if self.in_beside || owner.as_deref() == self.beside_on_screen() {
                self.snoozing.send = Some((owner, pick));
            }
            return;
        }
        match pick.show(ui) {
            None => self.snoozing.send = Some((owner, pick)),
            Some(Some(at)) => self.send_at(Some((at, None))),
            Some(None) => {}
        }
    }

    pub(super) fn waiting_messages(&mut self, ui: &mut Ui, t: &Thread, height: f32) {
        let now = unix_now();
        egui::ScrollArea::vertical().id_salt(("waiting", &t.id)).max_height(height).min_scrolled_height(0.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (index, later) in t.later.iter().enumerate() {
                let (words, held) = when(&self.core.lock(), t, later, now);
                ui.push_id(&later.id, |ui| {
                    if index > 0 || t.queue.is_empty() {
                        checks::hairline(ui);
                    }
                    let size = egui::vec2(ui.available_width(), 42.0);
                    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                        ui.set_min_size(size);
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if close_button(ui, "Remove this message", true, 24.0).clicked()
                            && let Some(later) = self.core.take_later(&t.id, &later.id)
                        {
                            self.toast_with_action("Removed", "Undo", ToastAction::PutLater(t.id.clone(), later));
                        }
                        if composer::queue_button(ui, egui::Button::new(ico(icon::PENCIL_SIMPLE).color(p().faint)), "Edit in the composer", None)
                            && let Some((_, later)) = self.core.take_later(&t.id, &later.id)
                        {
                            self.back_to_draft(&t.id, &later.text, later.images);
                        }
                        let mut send = egui::Atoms::new(ico(icon::ARROW_UP).color(p().muted));
                        if size.x >= 420.0 {
                            send.push_right(RichText::new("Send now").size(13.0).color(p().muted));
                        }
                        let send = egui::Button::new(send);
                        if composer::queue_button(ui, send, "Send now", None)
                            && let Err(Some(why)) = self.core.send_waiting_now(&t.id, &later.id)
                        {
                            self.toast_as(Tone::Warn, why);
                        }
                        let ink = if held { p().warn } else { p().faint };
                        ui.label(RichText::new(&words).size(13.0).color(ink));
                        if !later.images.is_empty() {
                            let count = later.images.len();
                            ui.label(RichText::new(format!("{count} image{}", if count == 1 { "" } else { "s" })).size(12.0).color(p().faint));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(ico(icon::CLOCK).color(if held { p().warn } else { p().muted }));
                            let shown = crate::github::shown(&later.text);
                            ui.add(egui::Label::new(RichText::new(shown.replace('\n', " ")).color(p().text)).truncate()).on_hover_text(shown.chars().take(600).collect::<String>());
                        });
                    });
                });
            }
            checks::hairline(ui);
        });
    }

    fn snooze_thread(&mut self, ctx: &egui::Context, id: &str, until: i64, row: Option<RowPlace>) {
        let Some((title, settled)) = self.core.lock().thread(id).map(|t| (t.title.clone(), t.settled)) else { return };
        if !self.core.snooze(id, until) {
            self.toast_as(Tone::Warn, "Answer it first, then snooze it");
            return;
        }
        if let Some((scope, index, height)) = row {
            mark_leaving(ctx, scope, index, title, height);
        }
        let text = format!("Snoozed until {}", long_label(unix_now(), until));
        self.toast_with_action(text, "Undo", ToastAction::Unsnooze(id.to_string(), settled));
    }

    pub(super) fn wake_thread(&mut self, id: &str) {
        self.core.unsnooze(id);
        self.pinned_at = Some((id.to_string(), Instant::now()));
    }

    pub(super) fn show_woken(&mut self, focused: bool, notify_enabled: bool) {
        for id in self.core.take_woken() {
            let found = {
                let st = self.core.lock();
                st.thread(&id).map(|t| (t.title.clone(), st.muted(t)))
            };
            let Some((title, muted)) = found else { continue };
            self.pinned_at = Some((id.clone(), Instant::now()));
            if focused && self.showing(&id) {
                self.clear_unread(&id);
            } else if muted {
                continue;
            } else if focused {
                self.toast_with_action(format!("“{title}” is back from snooze"), "Open", ToastAction::OpenThread(id));
            } else if notify_enabled {
                notify(Some(&id), &title, "Back from snooze");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_time_is_taken_only_when_it_is_still_ahead() {
        let now = on_day(1_767_200_000, 0, 14, 20);
        assert_eq!(picked_at(now, 0, "18:30"), Ok(on_day(now, 0, 18, 30)));
        assert_eq!(picked_at(now, 0, "14:20"), Err(Some("Already passed")));
        assert_eq!(picked_at(now, 1, "9:00 am"), Ok(on_day(now, 1, 9, 0)));
        assert_eq!(picked_at(now, 2, "soon"), Err(None));
        assert_eq!((day_name(now, 0), day_name(now, 1)), ("Today".into(), "Tomorrow".into()));
    }

    struct Desk {
        app: App,
        ctx: egui::Context,
        thread: String,
        send: egui::Rect,
        _dir: Arc<crate::core::tests::TestDir>,
    }

    fn desk() -> Desk {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let thread = app.core.new_thread(&project, Provider::Claude, "default", None);
        app.open_thread(project, thread.clone());
        app.sync_draft();
        app.draft = "run the tests".into();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        Desk { app, ctx, thread, send: egui::Rect::NOTHING, _dir: dir }
    }

    impl Desk {
        fn frame(&mut self, time: f64, events: Vec<egui::Event>) -> (bool, bool) {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
            let t = self.app.core.lock().thread(&self.thread).cloned();
            let (app, send) = (&mut self.app, &mut self.send);
            let mut seen = (false, false);
            let _ = self.ctx.run_ui(input, |ui| {
                let button = icon_button(ui, icon::ARROW_UP, "Send", true, true);
                *send = button.rect;
                seen = (button.clicked(), app.send_menu(ui, t.as_ref(), &button, true));
            });
            seen
        }

        fn mouse(&mut self, time: f64, button: egui::PointerButton, pressed: bool) -> (bool, bool) {
            let pos = self.send.center();
            self.frame(time, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE }])
        }

        fn open(&self) -> bool {
            egui::Popup::is_id_open(&self.ctx, egui::Id::new("send-later"))
        }
    }

    #[test]
    fn holding_send_opens_the_times_and_letting_go_sends_nothing() {
        let mut d = desk();
        d.frame(0.0, vec![]);
        d.frame(0.1, vec![]);
        d.mouse(1.0, egui::PointerButton::Primary, true);
        d.frame(1.2, vec![]);
        assert!(!d.open());
        d.frame(1.45, vec![]);
        assert!(d.open());
        let (clicked, eaten) = d.mouse(1.5, egui::PointerButton::Primary, false);
        assert!(!clicked || eaten);
        d.frame(1.6, vec![]);
        assert!(d.open(), "letting go leaves the menu there");
        d.mouse(3.0, egui::PointerButton::Primary, true);
        assert_eq!(d.mouse(3.1, egui::PointerButton::Primary, false), (true, false), "a normal click still sends");
        d.frame(3.2, vec![]);
        d.mouse(4.0, egui::PointerButton::Secondary, true);
        d.mouse(4.1, egui::PointerButton::Secondary, false);
        assert!(d.open());
    }

    #[test]
    fn a_picked_time_takes_the_draft_and_its_pictures_and_editing_gives_them_back() {
        let mut d = desk();
        let shot = PathBuf::from(d._dir.file("shot.png", b"image"));
        composer::add_image(&d.thread, shot.clone());
        let at = unix_now() + 3600;
        d.app.send_at(Some((unix_now() - 1, None)));
        assert_eq!((d.app.draft.as_str(), d.app.toasts.len()), ("run the tests", 1));
        d.app.send_at(Some((at, None)));
        assert!(d.app.draft.is_empty() && !composer::has_images(Some(&d.thread)));
        let waiting = d.app.core.lock().thread(&d.thread).unwrap().later[0].clone();
        assert_eq!((waiting.text.as_str(), waiting.at, &waiting.images), ("run the tests", at, &vec![shot.to_string_lossy().into_owned()]));
        assert_eq!(d.app.core.lock().thread(&d.thread).unwrap().turn, 0, "nothing was sent");
        d.app.draft = "already here".into();
        let (_, taken) = d.app.core.take_later(&d.thread, &waiting.id).unwrap();
        d.app.back_to_draft(&d.thread.clone(), &taken.text, taken.images);
        assert_eq!(d.app.draft, "run the tests\nalready here");
        assert_eq!(composer::take_images(Some(&d.thread)), [shot]);
    }

    #[test]
    fn a_full_thread_keeps_the_draft_and_its_pictures() {
        let mut d = desk();
        for n in 0..10 {
            d.app.core.send_later(&d.thread, &format!("message {n}"), vec![], unix_now() + 600, None).unwrap();
        }
        let shot = PathBuf::from(d._dir.file("shot.png", b"image"));
        composer::add_image(&d.thread, shot.clone());
        d.app.send_at(Some((unix_now() + 600, None)));
        assert_eq!(d.app.draft, "run the tests");
        assert_eq!(composer::take_images(Some(&d.thread)), [shot]);
        assert_eq!(d.app.toasts.last().unwrap().text, crate::core::later::FULL);
    }

    #[test]
    fn the_evening_becomes_the_next_morning_and_a_waiting_row_says_when() {
        let noon = on_day(1_767_200_000, 0, 14, 20);
        assert_eq!(evening(noon).2, on_day(noon, 0, 22, 0));
        assert_eq!(evening(on_day(noon, 0, 21, 45)).2, on_day(noon, 1, 9, 0));
        let d = desk();
        let st = d.app.core.lock();
        let t = st.thread(&d.thread).unwrap();
        let says = |at, reset_of| when(&st, t, &Later { at, reset_of, ..Default::default() }, noon).0;
        let ten = clock(on_day(noon, 0, 22, 0));
        assert_eq!(says(on_day(noon, 0, 22, 0), None), format!("Tonight {ten}"));
        assert_eq!(says(on_day(noon, 1, 22, 0), None), format!("Tomorrow {ten}"));
        assert_eq!(says(on_day(noon, 0, 22, 0), Some(Provider::Claude)), format!("At reset tonight {ten}"));
        assert_eq!(says(noon - 5, None), "Sends next");
        assert_eq!(says(noon - 2 * 86_400, None).split(' ').next(), Some("Missed"));
    }
}

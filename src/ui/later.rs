use super::*;
use crate::core::snooze::{clock, long_label, on_day, times};
use crate::core::unix_now;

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
                full_choice(ui, &mut self.day, &[(0, names[0].as_str()), (1, names[1].as_str()), (2, names[2].as_str())]);
                ui.horizontal(|ui| {
                    let field = text_field(egui::TextEdit::singleline(&mut self.time)).id(id.with("time")).char_limit(8).desired_width(72.0);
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
        let more = egui::containers::menu::SubMenuButton::from_button(egui::Button::new((ico(icon::CLOCK).size(14.0), "Snooze")).right_text(ico(icon::CARET_RIGHT).size(12.0)));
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
        self.core.wake(id);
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
            if focused && self.on_screen(&id, None) {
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
}

use super::*;
use egui::{Event, MouseWheelUnit, PointerButton, TouchPhase};

const KEPT: usize = 50;
const SWIPE: f32 = 100.0;
const GESTURE_GAP: f64 = 0.25;

#[derive(Clone, Default, PartialEq)]
pub(super) struct Place {
    project: Option<String>,
    thread: Option<String>,
    composing: bool,
    agents: bool,
    history: bool,
    settings: Option<usize>,
    review: Option<(String, String)>,
    remote: Option<(String, String)>,
}

#[derive(Default)]
pub(super) struct Nav {
    past: Vec<Place>,
    ahead: Vec<Place>,
    here: Option<Place>,
    landing: bool,
    across: f32,
    down: f32,
    spent: bool,
    wheeled_at: f64,
}

impl Nav {
    fn record(&mut self, place: Place) {
        if std::mem::take(&mut self.landing) || self.here.is_none() {
            self.here = Some(place);
            return;
        }
        if self.here.as_ref() == Some(&place) {
            return;
        }
        self.past.extend(self.here.replace(place));
        if self.past.len() > KEPT {
            self.past.remove(0);
        }
        self.ahead.clear();
    }

    fn swipe(&mut self, now: f64, delta: egui::Vec2, scrolled: bool) -> Option<bool> {
        if now - self.wheeled_at > GESTURE_GAP {
            (self.across, self.down, self.spent) = (0.0, 0.0, false);
        }
        self.wheeled_at = now;
        self.spent |= scrolled;
        self.across += delta.x;
        self.down += delta.y.abs();
        if self.spent || self.across.abs() < SWIPE || self.across.abs() < 2.0 * self.down {
            return None;
        }
        self.spent = true;
        Some(self.across > 0.0)
    }
}

impl App {
    fn place(&self) -> Place {
        let review = self.review_page.as_ref().map(|r| (r.thread.clone(), r.item.clone()));
        Place {
            project: self.project.clone(),
            thread: self.thread.clone(),
            composing: self.composing,
            agents: self.show_agents,
            history: self.show_agents && self.history,
            settings: self.show_settings.then_some(self.settings_tab),
            review,
            remote: self.remote_ui.selected_thread().map(|(mac, thread)| (mac.to_string(), thread.to_string())),
        }
    }

    fn still_there(&self, place: &Place) -> bool {
        let st = self.core.lock();
        place.project.as_deref().is_none_or(|id| id.is_empty() || st.project(id).is_some()) && place.thread.as_deref().is_none_or(|id| st.thread(id).is_some())
    }

    pub(super) fn go_back(&mut self, back: bool) {
        loop {
            let from = if back { &mut self.nav.past } else { &mut self.nav.ahead };
            let Some(place) = from.pop() else { return };
            if !self.still_there(&place) || self.nav.here.as_ref() == Some(&place) {
                continue;
            }
            let left = self.nav.here.replace(place.clone());
            if back { &mut self.nav.ahead } else { &mut self.nav.past }.extend(left);
            self.nav.landing = true;
            self.show_place(place);
            return;
        }
    }

    fn show_place(&mut self, place: Place) {
        self.clear_remote();
        (self.compare, self.captain_form, self.review_page) = (None, None, None);
        match (place.remote, place.project, place.thread) {
            (Some((mac, thread)), ..) => self.open_remote_thread(mac, thread),
            (None, Some(project), Some(thread)) => self.open_thread(project, thread),
            (None, Some(project), None) => self.select_project(project),
            (None, None, _) => (self.project, self.thread) = (None, None),
        }
        self.composing = place.composing;
        if let Some((thread, item)) = place.review {
            self.open_review(thread, item);
        }
        (self.show_agents, self.history) = (place.agents, place.history);
        if place.agents {
            self.core.set_focus(None);
            self.shown = None;
        }
        self.show_settings = place.settings.is_some();
        self.settings_tab = place.settings.unwrap_or(self.settings_tab);
    }

    pub(super) fn navigate(&mut self, ctx: &egui::Context) {
        if self.opening.is_none() {
            let place = self.place();
            self.nav.record(place);
        }
        let covered = self.palette.is_some() || self.usage_window.is_some() || self.import.is_some() || self.issues.is_some() || self.media_viewer.is_some() || self.show_shortcuts;
        if covered {
            return;
        }
        let (now, button, wheel, left) = ctx.input(|i| {
            let button = [(PointerButton::Extra1, true), (PointerButton::Extra2, false)].into_iter().find(|(b, _)| i.pointer.button_pressed(*b)).map(|(_, back)| back);
            let wheel = i.events.iter().fold(None, |sum: Option<egui::Vec2>, event| match event {
                Event::MouseWheel { unit: MouseWheelUnit::Point, delta, phase: TouchPhase::Start | TouchPhase::Move, .. } => Some(sum.unwrap_or_default() + *delta),
                _ => sum,
            });
            (i.time, button, wheel, i.smooth_scroll_delta().x)
        });
        let swiped = wheel.and_then(|delta| self.nav.swipe(now, delta, delta.x.abs() > 0.5 && left == 0.0));
        if let Some(back) = button.or(swiped) {
            self.go_back(back);
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_and_forward_walk_the_pages_that_were_open() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let first = app.core.new_thread(&project, Provider::Claude, "default", None);
        let second = app.core.new_thread(&project, Provider::Claude, "default", None);
        let ctx = egui::Context::default();
        app.open_thread(project.clone(), first.clone());
        app.navigate(&ctx);
        app.open_thread(project.clone(), second.clone());
        app.navigate(&ctx);
        app.show_settings = true;
        app.navigate(&ctx);
        app.go_back(true);
        assert!(!app.show_settings && app.thread.as_ref() == Some(&second));
        app.navigate(&ctx);
        app.go_back(true);
        app.navigate(&ctx);
        assert_eq!(app.thread.as_ref(), Some(&first));
        app.go_back(false);
        app.navigate(&ctx);
        assert_eq!(app.thread.as_ref(), Some(&second));
        app.go_back(false);
        assert!(app.show_settings);
        let global = app.core.new_thread("", Provider::Claude, "default", None);
        app.open_thread(String::new(), global.clone());
        app.navigate(&ctx);
        app.open_thread(project.clone(), first.clone());
        app.navigate(&ctx);
        app.go_back(true);
        assert_eq!(app.thread.as_ref(), Some(&global));
    }

    #[test]
    fn a_swipe_counts_once_and_not_while_something_scrolls_sideways() {
        let mut nav = Nav::default();
        let right = egui::vec2(40.0, 2.0);
        let steps: Vec<_> = (0..8).map(|n| nav.swipe(10.0 + f64::from(n) * 0.01, right, false)).collect();
        assert_eq!(steps.iter().flatten().collect::<Vec<_>>(), [&true]);
        assert_eq!(nav.swipe(11.0, egui::vec2(-150.0, 0.0), false), Some(false));
        assert_eq!(nav.swipe(12.0, egui::vec2(60.0, 0.0), true), None);
        assert_eq!(nav.swipe(12.1, egui::vec2(160.0, 0.0), false), None);
        assert_eq!(nav.swipe(13.0, egui::vec2(120.0, 400.0), false), None);
    }
}

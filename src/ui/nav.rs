use super::*;
use egui::{Event, MouseWheelUnit, PointerButton, TouchPhase};

const KEPT: usize = 50;
const SWIPE: f32 = 160.0;
const SETTLE: f32 = 16.0;
const MOMENTUM: f64 = 0.1;
const STALE: f64 = 2.0;
const ARROW: f32 = 20.0;

#[derive(Clone, Default, PartialEq)]
pub(super) struct Place {
    project: Option<String>,
    thread: Option<String>,
    composing: bool,
    agents: bool,
    overview: Overview,
    opened: Option<(String, String)>,
    settings: Option<usize>,
    review: Option<(String, String)>,
    remote: Option<(String, String)>,
    panel: Option<changes::RightTab>,
    reading: Option<String>,
}

#[derive(Default)]
pub(super) struct Nav {
    past: Vec<Place>,
    ahead: Vec<Place>,
    here: Option<Place>,
    landing: bool,
    swipe: Swipe,
    arrow_back: bool,
}

#[derive(Default)]
struct Swipe {
    across: f32,
    down: f32,
    spent: bool,
    touched_at: f64,
    lifted_at: f64,
}

impl Swipe {
    fn wheel(&mut self, now: f64, phase: TouchPhase, delta: egui::Vec2, scrolled: bool) -> Option<bool> {
        self.touched_at = now;
        if phase == TouchPhase::Start {
            (self.across, self.down) = (0.0, 0.0);
            self.spent = now - self.lifted_at < MOMENTUM;
        }
        self.spent |= scrolled;
        self.across += delta.x;
        self.down += delta.y.abs();
        self.spent |= self.across.abs() + self.down >= SETTLE && self.across.abs() < 2.0 * self.down;
        if !matches!(phase, TouchPhase::End | TouchPhase::Cancel) {
            return None;
        }
        let back = (phase == TouchPhase::End && !self.spent && self.across.abs() >= SWIPE).then_some(self.across > 0.0);
        (self.spent, self.lifted_at) = (true, now);
        back
    }

    fn pull(&self, now: f64) -> Option<(bool, f32)> {
        let live = !self.spent && self.across.abs() >= SETTLE && now - self.touched_at < STALE;
        live.then(|| (self.across > 0.0, (self.across.abs() / SWIPE).min(1.0)))
    }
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
}

impl App {
    fn place(&self) -> Place {
        let panel = (self.show_changes && self.editor.expanded && self.editor.tab != changes::RightTab::Beside).then_some(self.editor.tab);
        let review = self.review_page.as_ref().map(|r| (r.thread.clone(), r.item.clone()));
        Place {
            project: self.project.clone(),
            thread: self.thread.clone(),
            composing: self.composing,
            agents: self.show_agents,
            overview: if self.show_agents { self.overview } else { Overview::Agents },
            opened: self.lists.opened.clone().filter(|_| self.listing()),
            settings: self.show_settings.then_some(self.settings_tab),
            review,
            remote: self.remote_ui.selected_thread().map(|(mac, thread)| (mac.to_string(), thread.to_string())),
            panel,
            reading: self.pull_browser.open_url().filter(|_| panel == Some(changes::RightTab::Pulls)),
        }
    }

    fn still_there(&self, place: &Place) -> bool {
        let st = self.core.lock();
        place.project.as_deref().is_none_or(|id| id.is_empty() || st.project(id).is_some()) && place.thread.as_deref().is_none_or(|id| st.thread(id).is_some())
    }

    fn choosing_panel(&self) -> bool {
        self.show_changes && self.editor.expanded && self.editor.tab == changes::RightTab::Launcher
            && !self.show_settings && !self.page_open() && self.remote_ui.selected_thread().is_none()
    }

    pub(super) fn go_back(&mut self, back: bool) {
        if back && self.choosing_panel()
            && let Some(here) = self.nav.here.clone().filter(|here| self.still_there(here))
        {
            self.nav.landing = true;
            return self.show_place(here);
        }
        loop {
            let from = if back { &mut self.nav.past } else { &mut self.nav.ahead };
            let Some(mut place) = from.pop() else { return };
            if let Some(id) = &place.thread
                && let Some(project) = self.core.lock().thread(id).map(|t| t.project.clone())
            {
                place.project = Some(project);
            }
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
        self.editor.expanded = place.panel.is_some();
        if let Some(tab) = place.panel {
            if tab == changes::RightTab::Pulls && (place.reading != self.pull_browser.open_url() || !self.pull_browser.belongs(self.git_project_id(), &self.thread)) {
                match place.reading {
                    Some(url) => self.open_issue(url),
                    None => self.pull_browser.close_open(),
                }
            }
            self.editor.tab = tab;
            self.set_panel(true);
        }
        self.composing = place.composing;
        if let Some((thread, item)) = place.review {
            self.open_review(thread, item);
        }
        (self.show_agents, self.overview, self.lists.opened) = (place.agents, place.overview, place.opened);
        if place.agents {
            self.core.set_focus(None);
            self.shown = None;
        }
        self.show_settings = place.settings.is_some();
        self.settings_tab = place.settings.unwrap_or(self.settings_tab);
    }

    pub(super) fn navigate(&mut self, ctx: &egui::Context, stage: egui::Rect) {
        if self.opening.is_none() && !self.choosing_panel() {
            let place = self.place();
            self.nav.record(place);
        }
        let covered = self.palette.is_some() || self.usage_window.is_some() || self.import.is_some() || self.issues.is_some() || self.media_viewer.is_some() || self.sketch.is_some() || drawing::is_big(ctx) || self.show_shortcuts;
        if covered {
            return;
        }
        let (now, button, wheel, left) = ctx.input(|i| {
            let button = [(PointerButton::Extra1, true), (PointerButton::Extra2, false)].into_iter().find(|(b, _)| i.pointer.button_pressed(*b)).map(|(_, back)| back);
            let wheel: Vec<_> = i.events.iter().filter_map(|event| match event {
                Event::MouseWheel { unit: MouseWheelUnit::Point, delta, phase, .. } => Some((*phase, *delta)),
                _ => None,
            }).collect();
            (i.time, button, wheel, i.smooth_scroll_delta().x)
        });
        let lifting = wheel.iter().any(|(phase, _)| matches!(phase, TouchPhase::End | TouchPhase::Cancel));
        let mut swiped = None;
        let swipes = self.core.lock().settings.swipe_back;
        self.nav.swipe.spent |= !swipes;
        for (phase, delta) in wheel.into_iter().filter(|_| swipes) {
            let scrolled = !lifting && phase == TouchPhase::Move && delta.x.abs() > 0.5 && left == 0.0;
            swiped = self.nav.swipe.wheel(now, phase, delta, scrolled).or(swiped);
        }
        if let Some(back) = button.or(swiped) {
            self.go_back(back);
            ctx.request_repaint();
        }
        self.swipe_arrow(ctx, stage, now);
    }

    fn swipe_arrow(&mut self, ctx: &egui::Context, stage: egui::Rect, now: f64) {
        let pull = self.nav.swipe.pull(now).filter(|(back, _)| !if *back { &self.nav.past } else { &self.nav.ahead }.is_empty());
        if let Some((back, _)) = pull {
            self.nav.arrow_back = back;
        }
        let shown = ctx.animate_value_with_time(egui::Id::new("swipe-arrow"), pull.map_or(0.0, |(_, far)| far), 0.08);
        if shown <= 0.01 {
            return;
        }
        let back = self.nav.arrow_back;
        let toward = if back { 1.0 } else { -1.0 };
        let edge = if back { stage.left() } else { stage.right() };
        let center = egui::pos2(edge + toward * egui::lerp(-ARROW..=ARROW + 12.0, shown), stage.center().y);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("swipe-arrow"))).with_clip_rect(stage);
        let armed = shown >= 0.99;
        painter.circle(center, ARROW, p().raised, Stroke::new(1.0, if armed { p().muted } else { p().line }));
        let stroke = Stroke::new(1.8, if armed { p().text } else { p().muted });
        let tip = center - egui::vec2(7.0 * toward, 0.0);
        painter.line_segment([tip, center + egui::vec2(7.0 * toward, 0.0)], stroke);
        for side in [-5.0, 5.0] {
            painter.line_segment([tip, tip + egui::vec2(5.0 * toward, side)], stroke);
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
        app.navigate(&ctx, egui::Rect::ZERO);
        app.open_thread(project.clone(), second.clone());
        app.navigate(&ctx, egui::Rect::ZERO);
        app.show_settings = true;
        app.navigate(&ctx, egui::Rect::ZERO);
        app.go_back(true);
        assert!(!app.show_settings && app.thread.as_ref() == Some(&second));
        app.navigate(&ctx, egui::Rect::ZERO);
        app.go_back(true);
        app.navigate(&ctx, egui::Rect::ZERO);
        assert_eq!(app.thread.as_ref(), Some(&first));
        app.go_back(false);
        app.navigate(&ctx, egui::Rect::ZERO);
        assert_eq!(app.thread.as_ref(), Some(&second));
        app.go_back(false);
        assert!(app.show_settings);
        let global = app.core.new_thread("", Provider::Claude, "default", None);
        app.open_thread(String::new(), global.clone());
        app.navigate(&ctx, egui::Rect::ZERO);
        app.open_thread(project.clone(), first.clone());
        app.navigate(&ctx, egui::Rect::ZERO);
        app.go_back(true);
        assert_eq!(app.thread.as_ref(), Some(&global));
    }

    #[test]
    fn back_finds_a_moved_thread_in_its_new_project() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let [campus, notes] = ["campus", "notes"].map(|name| {
            let path = dir.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            app.core.open_project(&path.to_string_lossy())
        });
        let moved = app.core.new_thread(&campus, Provider::Claude, "default", None);
        let other = app.core.new_thread(&campus, Provider::Claude, "default", None);
        let ctx = egui::Context::default();
        for id in [&moved, &other] {
            app.open_thread(campus.clone(), id.clone());
            app.navigate(&ctx, egui::Rect::ZERO);
        }
        assert!(app.core.move_thread(&moved, &notes).is_ok());
        app.go_back(true);
        assert_eq!((app.thread, app.project), (Some(moved), Some(notes)));
    }

    #[test]
    fn back_walks_the_full_screen_panel_before_leaving_it() {
        use changes::RightTab::{GitHistory, Launcher, Pulls};
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let old = app.core.new_thread(&project, Provider::Claude, "default", None);
        let ctx = egui::Context::default();
        let see = |app: &mut App| app.navigate(&ctx, egui::Rect::ZERO);
        let url = "https://github.com/team/repo/pull/42".to_string();
        app.open_thread(project.clone(), old.clone());
        see(&mut app);
        app.select_project(project.clone());
        see(&mut app);
        (app.show_changes, app.editor.expanded, app.editor.tab) = (true, true, Pulls);
        see(&mut app);
        app.open_pull(url.clone());
        see(&mut app);
        app.editor.tab = Launcher;
        see(&mut app);
        app.go_back(true);
        see(&mut app);
        assert_eq!((app.editor.tab, app.pull_browser.open_url()), (Pulls, Some(url.clone())));
        app.editor.tab = Launcher;
        see(&mut app);
        app.editor.tab = GitHistory;
        see(&mut app);
        app.thread = Some(old.clone());
        app.open_pull(url.clone());
        (app.thread, app.editor.tab) = (None, GitHistory);
        assert!(!app.pull_browser.belongs(Some(project.clone()), &None));
        let mut step = |back: bool| {
            app.go_back(back);
            see(&mut app);
            (app.thread.clone(), app.editor.expanded.then_some(app.editor.tab), app.pull_browser.open_url())
        };
        assert_eq!(step(true), (None, Some(Pulls), Some(url.clone())));
        assert_eq!(step(true), (None, Some(Pulls), None));
        assert_eq!(step(true), (None, None, None));
        assert_eq!(step(true), (Some(old), None, None));
        step(false);
        step(false);
        assert_eq!(step(false), (None, Some(Pulls), Some(url)));
        assert_eq!(step(false).1, Some(GitHistory));
        app.show_settings = true;
        see(&mut app);
        app.show_settings = false;
        see(&mut app);
        app.go_back(true);
        assert!(app.show_settings && app.editor.expanded);
    }

    #[test]
    fn a_switched_off_swipe_stays_put_and_mouse_buttons_still_go_back() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let first = app.core.new_thread(&project, Provider::Claude, "default", None);
        let second = app.core.new_thread(&project, Provider::Claude, "default", None);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 10.0;
        let mut frame = |app: &mut App, events: Vec<Event>| {
            time += 1.0;
            let _ = ctx.run_ui(egui::RawInput { time: Some(time), events, ..Default::default() }, |ui| app.navigate(ui.ctx(), egui::Rect::ZERO));
        };
        let wheel = |phase, x| Event::MouseWheel { unit: MouseWheelUnit::Point, delta: egui::vec2(x, 0.0), phase, modifiers: Default::default() };
        let pull = || vec![wheel(TouchPhase::Start, 0.0), wheel(TouchPhase::Move, 200.0)];
        app.open_thread(project.clone(), first.clone());
        frame(&mut app, vec![]);
        app.open_thread(project.clone(), second.clone());
        frame(&mut app, vec![]);
        frame(&mut app, pull());
        app.core.update(|st| st.settings.swipe_back = false);
        frame(&mut app, vec![wheel(TouchPhase::End, 0.0)]);
        assert!(app.thread.as_ref() == Some(&second) && app.nav.swipe.pull(14.0).is_none());
        frame(&mut app, pull().into_iter().chain([wheel(TouchPhase::End, 0.0)]).collect());
        assert_eq!(app.thread.as_ref(), Some(&second));
        let press = |pressed| Event::PointerButton { pos: egui::Pos2::ZERO, button: PointerButton::Extra1, pressed, modifiers: Default::default() };
        frame(&mut app, vec![press(true), press(false)]);
        assert_eq!(app.thread.as_ref(), Some(&first));
        app.go_back(false);
        app.core.update(|st| st.settings.swipe_back = true);
        frame(&mut app, pull().into_iter().chain([wheel(TouchPhase::End, 0.0)]).collect());
        assert_eq!(app.thread.as_ref(), Some(&first));
    }

    #[test]
    fn a_swipe_goes_on_lift_and_never_from_scrolling_or_momentum() {
        let mut swipe = Swipe::default();
        let right = egui::vec2(60.0, 2.0);
        let mut gesture = |start: f64, delta: egui::Vec2, moves: u32, scrolled: bool| {
            swipe.wheel(start, TouchPhase::Start, egui::Vec2::ZERO, false);
            for n in 1..=moves {
                assert_eq!(swipe.wheel(start + f64::from(n) * 0.01, TouchPhase::Move, delta, scrolled), None);
            }
            (swipe.pull(start + 0.1), swipe.wheel(start + 0.2, TouchPhase::End, egui::Vec2::ZERO, false))
        };
        assert_eq!(gesture(10.0, right, 4, false), (Some((true, 1.0)), Some(true)));
        assert_eq!(gesture(10.25, right, 4, false), (None, None));
        assert_eq!(gesture(11.0, -right, 3, false), (Some((false, 1.0)), Some(false)));
        assert_eq!(gesture(12.0, right, 2, false), (Some((true, 0.75)), None));
        assert_eq!(gesture(13.0, right, 4, true), (None, None));
        assert_eq!(gesture(14.0, egui::vec2(30.0, 100.0), 8, false), (None, None));
    }
}

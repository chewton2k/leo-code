use super::changes::RightTab;
use super::*;
use egui::Event;

type Jump = (Option<(String, u8)>, Option<(String, f64)>);

type RepoOf = (Option<String>, Job<Option<String>>, Option<String>);

pub(super) struct Beside {
    pub(super) thread: String,
    shown: Option<(u64, Thread)>,
    md: egui_commonmark::CommonMarkCache,
    focus: bool,
    caret: bool,
    step: Option<bool>,
    find: Option<thread::Find>,
    press: Option<egui::Pos2>,
    jump: Jump,
    active: bool,
    stop: bool,
    focused: Option<egui::Id>,
    area: egui::Rect,
    layer: egui::LayerId,
    repo: Option<RepoOf>,
}

impl Beside {
    fn new(thread: String, active: bool) -> Self {
        Beside {
            thread,
            shown: None,
            md: Default::default(),
            focus: active,
            caret: false,
            step: None,
            find: None,
            press: None,
            jump: Default::default(),
            active,
            stop: false,
            focused: None,
            area: egui::Rect::NOTHING,
            layer: egui::LayerId::background(),
            repo: None,
        }
    }
}

pub(super) struct HeldKeys {
    events: Vec<Event>,
    dropped: Vec<egui::DroppedFile>,
    hovered: Vec<egui::HoveredFile>,
}

pub(super) fn hold_keys(ctx: &egui::Context) -> HeldKeys {
    ctx.input_mut(|i| {
        let (events, rest) = std::mem::take(&mut i.events).into_iter().partition(|event| matches!(event, Event::Key { .. } | Event::Text(_) | Event::Paste(_) | Event::Ime(_)));
        i.events = rest;
        HeldKeys { events, dropped: std::mem::take(&mut i.raw.dropped_files), hovered: std::mem::take(&mut i.raw.hovered_files) }
    })
}

pub(super) fn give_back(ctx: &egui::Context, held: Option<HeldKeys>) {
    let Some(HeldKeys { events, dropped, hovered }) = held else { return };
    ctx.input_mut(|i| {
        i.events.extend(events);
        (i.raw.dropped_files, i.raw.hovered_files) = (dropped, hovered);
    });
}

fn swap_jump(ctx: &egui::Context, kept: &mut Jump) {
    let (jump, hit) = (egui::Id::new(thread::FIND_JUMP), egui::Id::new(thread::FIND_HIT));
    ctx.data_mut(|d| {
        let mine = std::mem::replace(kept, (d.remove_temp(jump), d.remove_temp(hit)));
        if let Some(at) = mine.0 {
            d.insert_temp(jump, at);
        }
        if let Some(at) = mine.1 {
            d.insert_temp(hit, at);
        }
    });
}

pub(super) fn can_open(t: &Thread) -> bool {
    !t.is_side_chat() && !t.archived
}

impl App {
    pub(super) fn beside_on_screen(&self) -> Option<&str> {
        self.beside.as_ref().filter(|_| self.panel_showing() && self.editor.tab == RightTab::Beside && !self.remote_open()).map(|beside| beside.thread.as_str())
    }

    pub(super) fn beside_active(&self) -> bool {
        self.beside.as_ref().is_some_and(|beside| beside.active) && self.beside_on_screen().is_some() && !self.terminal_focused()
    }

    pub(super) fn chat_open(&self, id: &str) -> bool {
        self.thread.as_deref() == Some(id) || self.beside_on_screen() == Some(id)
    }

    pub(super) fn beside_tab(&self) -> Option<(String, String)> {
        let beside = self.beside.as_ref()?;
        self.core.lock().thread(&beside.thread).map(|t| (crate::github::one_line(&t.title, 80), face(t).0))
    }

    pub(super) fn open_beside(&mut self, id: &str) {
        if self.remote_open() || self.page_open() || self.picked_thread().is_none() {
            self.reveal_thread(id.to_owned());
            return;
        }
        if self.picked_thread() == Some(id) {
            self.toast("Already open on the left");
            return;
        }
        match &mut self.beside {
            Some(beside) if beside.thread == id => (beside.focus, beside.active) = (true, true),
            _ => self.beside = Some(Beside::new(id.to_owned(), true)),
        }
        self.editor.expanded = false;
        self.editor.tab = RightTab::Beside;
        self.set_panel(true);
    }

    fn make_main(&mut self) {
        let Some(beside) = self.beside.take() else { return };
        let Some(project) = self.core.lock().thread(&beside.thread).map(|t| t.project.clone()) else { return };
        let left = self.thread.replace(beside.thread);
        (self.project, self.composing, self.opening, self.find_next) = (Some(project), false, None, None);
        self.focus_composer = true;
        self.beside = left.map(|id| Beside::new(id, false));
    }

    pub(super) fn follow_beside(&mut self, ctx: &egui::Context, stop: bool) -> bool {
        let stays = self.beside.as_ref().is_some_and(|beside| self.thread.as_ref() != Some(&beside.thread) && self.core.lock().thread(&beside.thread).is_some_and(can_open));
        if !stays {
            self.beside = None;
            if self.editor.tab == RightTab::Beside || self.editor.opened.contains(&RightTab::Beside) {
                self.close_surface(RightTab::Beside);
                self.show_changes &= !self.editor.opened.is_empty();
            }
            return stop;
        }
        let on_screen = self.beside_on_screen().is_some();
        let Some(beside) = &mut self.beside else { return stop };
        beside.active &= on_screen;
        let pressed = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten());
        let focused = ctx.memory(|m| m.focused());
        let moved = focused.filter(|_| !beside.focus && focused != beside.focused);
        beside.focused = focused;
        let at = match pressed {
            Some(pos) => Some((ctx.layer_id_at(pos).unwrap_or_else(egui::LayerId::background), pos)),
            None => moved.and_then(|id| ctx.read_response(id)).map(|response| (response.layer_id, response.rect.center())),
        };
        if let Some((layer, pos)) = at.filter(|_| on_screen) {
            if layer == beside.layer {
                beside.active = if pressed.is_some() { beside.area.contains(pos) } else { beside.area.x_range().contains(pos.x) };
            } else if layer.order == egui::Order::Background {
                beside.active = false;
            }
        }
        let active = self.beside_active();
        if let Some(beside) = &mut self.beside {
            beside.stop = stop && active;
        }
        stop && !active
    }

    fn swap_beside(&mut self) {
        let Some(beside) = &mut self.beside else { return };
        std::mem::swap(&mut self.focused, &mut beside.shown);
        std::mem::swap(&mut self.md, &mut beside.md);
        std::mem::swap(&mut self.focus_composer, &mut beside.focus);
        std::mem::swap(&mut self.caret_at_end, &mut beside.caret);
        std::mem::swap(&mut self.prompt_step, &mut beside.step);
        std::mem::swap(&mut self.find, &mut beside.find);
        std::mem::swap(&mut self.selection_press, &mut beside.press);
        self.in_beside = !self.in_beside;
    }

    pub(super) fn with_beside(&mut self, run: impl FnOnce(&mut Self)) {
        let Some(id) = self.beside.as_ref().map(|beside| beside.thread.clone()) else { return };
        let (left, tab, typing) = (self.thread.clone(), self.editor.tab, self.terminal_text.is_some());
        self.as_thread(&id, |app| {
            app.swap_beside();
            run(app);
            app.swap_beside();
        });
        if self.thread != left {
            self.focus_composer = true;
            if let Some(beside) = &mut self.beside {
                beside.focus = false;
            }
        } else if self.editor.tab != tab || self.review_page.is_some() || self.terminal_text.is_some() && !typing {
            self.make_main();
        }
    }

    pub(super) fn with_chat_in_use(&mut self, run: impl FnOnce(&mut Self)) {
        if self.beside_active() { self.with_beside(run) } else { run(self) }
    }

    fn beside_in_use(&self) -> Option<&str> {
        self.beside.as_ref().filter(|_| self.beside_active()).map(|beside| beside.thread.as_str())
    }

    pub(super) fn draft_in_use(&self) -> &str {
        match self.beside_in_use() {
            Some(id) => self.draft_for(id).map_or("", |(text, _)| text.as_str()),
            None => &self.draft,
        }
    }

    pub(super) fn dir_in_use(&self) -> Option<String> {
        match self.beside_in_use() {
            Some(id) => self.dir_of_thread(id),
            None => self.work_dir(),
        }
    }

    pub(super) fn focus_draft(&mut self, owner: &str) {
        if owner.starts_with("side:") {
            self.side_focus_composer = true;
        } else if self.beside_on_screen() == Some(owner) && let Some(beside) = &mut self.beside {
            (beside.focus, beside.active) = (true, true);
        } else {
            self.focus_composer = true;
        }
    }

    pub(super) fn beside_shortcut(&mut self, ui: &Ui) -> bool {
        if !self.beside_active() {
            return false;
        }
        let ctx = ui.ctx();
        let mut answered = false;
        self.with_beside(|app| {
            answered = app.approval_shortcut(ui);
            if answered {
                return;
            }
            let Some(id) = app.thread.clone() else { return };
            let (busy, queued, queues) = {
                let st = app.core.lock();
                let t = st.thread(&id);
                (t.is_some_and(Thread::busy), t.and_then(|t| t.queue.first().cloned()), st.settings.send_on_enter && st.settings.steer_mid_turn)
            };
            if app.keys.consume(ctx, Action::SendQueued)
                && let Some(text) = queued
                && let Err(Some(why)) = app.core.send_queued_now(&id, 0, &text)
            {
                app.toast_as(Tone::Warn, why);
            }
            for (action, back) in [(Action::PrevPrompt, true), (Action::NextPrompt, false)] {
                if app.keys.consume(ctx, action) {
                    app.prompt_step = Some(back);
                }
            }
            let here = ctx.memory(|m| m.focused()).is_none_or(|focused| focused == composer::draft_id().with(&id));
            if here && ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::Enter))) {
                if busy && !queues {
                    app.steer();
                } else {
                    app.send();
                }
            }
        });
        answered
    }

    pub(super) fn beside_content(&mut self, ui: &mut Ui) {
        let Some(id) = self.beside.as_ref().map(|beside| beside.thread.clone()).filter(|id| self.thread.as_ref() != Some(id)) else { return };
        let (ctx, left) = (ui.ctx().clone(), self.thread.clone());
        self.load_transcript(&ctx, &id);
        let active = self.beside_active();
        let Some(beside) = &mut self.beside else { return };
        (beside.area, beside.layer) = (ui.max_rect(), ui.layer_id());
        let (line, rests, turn) = {
            let mut st = self.core.lock();
            let Some(t) = st.threads.iter_mut().find(|t| t.id == id) else { return };
            match &mut beside.shown {
                Some((rev, f)) if f.id == t.id && *rev == t.rev && f.loaded == t.loaded => {}
                Some((rev, f)) => {
                    t.copy_into(f);
                    *rev = t.rev;
                }
                None => beside.shown = Some((t.rev, t.clone())),
            }
            let Some(t) = st.thread(&id) else { return };
            let line = match popout::line_of(&st, t) {
                popout::Line::Quiet(_) if t.snooze.is_some() => popout::Line::Quiet("Snoozed"),
                popout::Line::Quiet(_) if t.settled => popout::Line::Quiet("Settled"),
                line => line,
            };
            (line, t.loaded && !t.busy(), t.turn)
        };
        if rests && ui.input(|i| i.focused) {
            self.read_turn(&id, turn);
        }
        let mut swap = false;
        Frame::new().inner_margin(Margin { left: 16, right: 16, top: 0, bottom: 4 }).show(ui, |ui| {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                let button = egui::Button::new((ico(icon::ARROWS_LEFT_RIGHT).color(p().muted), RichText::new("Open as main").color(p().text))).frame_when_inactive(false);
                let button = ui.add(button);
                button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Open as main"));
                self.hot.insert("beside-main", button.rect);
                swap = button.on_hover_text("Swap the two chats").clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| popout::line_words(ui, &line));
            });
        });
        ui.separator();
        if swap {
            self.make_main();
            self.editor.expanded = false;
        } else {
            let held = (!active).then(|| hold_keys(&ctx));
            self.with_beside(|app| app.beside_chat(ui));
            give_back(&ctx, held);
        }
        if self.thread != left {
            self.hold_view(&ctx);
            self.sync_draft();
        }
    }

    fn beside_homes(&mut self, ctx: &egui::Context) -> Vec<String> {
        let (dir, mut homes) = (self.git_dir(), self.repo_urls());
        let Some(beside) = &mut self.beside else { return homes };
        if beside.repo.as_ref().is_none_or(|(of, ..)| *of != dir) {
            let cwd = dir.clone();
            beside.repo = Some((dir, spawn_job(ctx, move || crate::git::repo_url(&cwd?)), None));
        }
        if let Some((_, job, url)) = &mut beside.repo {
            if let Some(found) = details::take(job) {
                *url = found.map(crate::github::known);
            }
            homes.extend(url.clone());
        }
        homes
    }

    fn beside_chat(&mut self, ui: &mut Ui) {
        let Some(shown) = self.focused.take() else { return };
        let (ctx, t) = (ui.ctx().clone(), &shown.1);
        let shared = thread::overlaps(&self.core.lock(), &t.id);
        let shared = std::mem::replace(&mut self.overlaps, shared);
        let stop = self.beside.as_mut().is_some_and(|beside| std::mem::take(&mut beside.stop));
        let room = ui.available_height();
        egui::Panel::bottom("beside-composer").frame(Frame::new().inner_margin(Margin::symmetric(14, 0))).show_separator_line(false).show(ui, |ui| {
            ui.set_max_height(room);
            column_beside(ui, 0.0, |ui| {
                self.rule_offer_card(ui, Some(t));
                self.composer(ui, Some(t), stop);
            });
        });
        if let Some(beside) = &mut self.beside {
            swap_jump(&ctx, &mut beside.jump);
        }
        let homes = self.beside_homes(&ctx);
        let mut link = None;
        let (scroll, _) = thread::transcript_area(ui, ("beside-transcript", &t.id), true, |ui| {
            Frame::new().inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                column_beside(ui, 0.0, |ui| {
                    let start = ctx.output(|o| o.commands.len());
                    if !t.loaded {
                        thread::transcript_loading(ui, ui.id().with(("beside-loading", &t.id)), !t.is_worker());
                    } else if !t.items.is_empty() || t.busy() {
                        self.transcript(ui, t);
                    }
                    link = thread::take_repo_link(&ctx, start, &homes);
                });
            });
        });
        if let Some(beside) = &mut self.beside {
            swap_jump(&ctx, &mut beside.jump);
        }
        let mut offset = scroll.state.offset;
        if let Some((shift, shifted)) = ui.data_mut(|d| d.remove_temp::<(f32, bool)>(egui::Id::new((thread::SCROLL_SHIFT, &t.id)))) {
            let mut state = scroll.state;
            state.offset.y += shift;
            offset = state.offset;
            state.store(&ctx, scroll.id);
            if shifted {
                ctx.request_discard("rows above the view beside changed height");
            }
            ctx.request_repaint();
        }
        let stuck = scroll.content_size.y - scroll.inner_rect.height() - scroll.state.offset.y <= 0.5;
        ui.data_mut(|d| {
            d.insert_temp(egui::Id::new(("transcript-scroll-offset", &t.id)), offset);
            d.insert_temp(egui::Id::new((thread::SCROLL_STUCK, &t.id)), stuck);
        });
        if self.selection_bar.as_ref().is_some_and(|bar| bar.thread == t.id && (offset - bar.scroll).length() > 0.5) {
            self.selection_bar = None;
        }
        self.overlaps = shared;
        self.focused = Some(shown);
        match link {
            Some(entry) if entry.pull => self.open_pull(entry.url),
            Some(entry) => self.open_issue(entry.url),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;

    const SCREEN: egui::Vec2 = egui::vec2(1300.0, 800.0);
    const PANEL: f32 = 460.0;
    const ON_LEFT: egui::Pos2 = egui::pos2(300.0, 300.0);
    const ON_RIGHT: egui::Pos2 = egui::pos2(1000.0, 300.0);

    struct Pair {
        app: App,
        ctx: egui::Context,
        left: String,
        right: String,
        seen: Vec<(String, egui::Pos2)>,
    }

    impl Pair {
        fn new() -> Self {
            Self::of([Provider::Claude, Provider::Codex])
        }

        fn of(providers: [Provider; 2]) -> Self {
            let dir = TestDir::new();
            let core = dir.core();
            let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
            core.update(|st| {
                (st.settings.send_on_enter, st.settings.steer_mid_turn) = (true, false);
                for prefs in [&mut st.settings.claude, &mut st.settings.codex, &mut st.settings.agy, &mut st.settings.copilot] {
                    prefs.enabled = true;
                }
            });
            let project = core.open_project(&dir.0.to_string_lossy());
            let [left, right] = providers.map(|provider| core.new_thread(&project, provider, "default", None));
            for id in [&left, &right] {
                core.edit(id, |t| {
                    t.status = Status::Running;
                    t.items.push(Item::new(Kind::User, format!("asked in {id}")));
                });
            }
            app.open_thread(project, left.clone());
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            ctx.enable_accesskit();
            let mut pair = Pair { app, ctx, left, right, seen: vec![] };
            pair.rest();
            let right = pair.right.clone();
            pair.app.open_beside(&right);
            pair.rest();
            pair
        }

        fn frame(&mut self, events: Vec<Event>) {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN);
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                let ctx = ui.ctx().clone();
                app.hold_view(&ctx);
                app.sync_draft();
                let stop = app.shortcuts(ui);
                app.hold_view(&ctx);
                app.sync_draft();
                let stop = app.follow_beside(&ctx, stop);
                if app.show_changes {
                    egui::Panel::right("side").exact_size(PANEL).show(ui, |ui| app.changes_content(ui));
                }
                let held = app.beside_active().then(|| hold_keys(&ctx));
                egui::CentralPanel::default().show(ui, |ui| app.main(ui, stop));
                give_back(&ctx, held);
            });
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            let at = |b: egui::accesskit::Rect| egui::pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0);
            self.seen = nodes.iter().filter_map(|(_, n)| Some((n.label().or(n.value())?.to_string(), at(n.bounds()?)))).collect();
        }

        fn rest(&mut self) {
            for _ in 0..4 {
                self.frame(vec![]);
            }
        }

        fn click(&mut self, pos: egui::Pos2) {
            let button = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.rest();
        }

        fn write(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.into())]);
            self.rest();
        }

        fn key(&mut self, key: Key, modifiers: egui::Modifiers) {
            self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
            self.rest();
        }

        fn draft(&self, id: &str) -> String {
            self.app.drafts.get(&Some(id.to_owned())).map(|(text, _)| text.clone()).unwrap_or_default()
        }

        fn queue(&self, id: &str) -> Vec<String> {
            self.app.core.lock().thread(id).unwrap().queue.clone()
        }

        fn ask(&mut self) {
            for id in [&self.left, &self.right] {
                self.app.core.edit(id, |t| {
                    t.provider = Provider::Claude;
                    t.status = Status::WaitingApproval;
                    t.items.push(Item { id: format!("ask-{id}"), detail: "ls".into(), ..Item::new(Kind::Approval { request: "r".into(), answer: None }, "Run a command") });
                });
            }
            self.rest();
        }

        fn waits(&self, id: &str) -> bool {
            composer::pending_approval(self.app.core.lock().thread(id).unwrap()).is_some()
        }

        fn settles(&self, id: &str) -> bool {
            let started = Instant::now();
            while self.waits(id) && started.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            !self.waits(id)
        }
    }

    #[test]
    fn a_message_goes_to_the_chat_it_was_written_in() {
        for providers in [[Provider::Claude, Provider::Codex], [Provider::Agy, Provider::Copilot]] {
            let mut pair = Pair::of(providers);
            let (left, right) = (pair.left.clone(), pair.right.clone());
            pair.write("for the right");
            assert_eq!((pair.app.draft.as_str(), pair.draft(&right)), ("", "for the right".into()));
            pair.key(Key::Enter, egui::Modifiers::NONE);
            assert_eq!((pair.queue(&left), pair.queue(&right)), (vec![], vec!["for the right".to_string()]));
            pair.click(ON_LEFT);
            pair.write("for the left");
            assert_eq!((pair.app.draft.as_str(), pair.draft(&right)), ("for the left", String::new()));
            pair.key(Key::Enter, egui::Modifiers::NONE);
            assert_eq!((pair.queue(&left), pair.queue(&right)), (vec!["for the left".to_string()], vec!["for the right".to_string()]));
            assert_eq!(pair.app.thread.as_ref(), Some(&left));
        }
    }

    #[test]
    fn typing_with_nothing_focused_goes_to_the_side_clicked_last() {
        let mut pair = Pair::new();
        let right = pair.right.clone();
        for (pos, on_right) in [(ON_LEFT, false), (ON_RIGHT, true)] {
            pair.click(pos);
            pair.ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            pair.rest();
            assert_eq!(pair.app.beside_active(), on_right);
            pair.write("x");
            assert_eq!(pair.draft(&right).contains('x'), on_right);
            assert_eq!(pair.app.draft, "x");
        }
    }

    #[test]
    fn the_approval_shortcut_answers_only_the_side_in_use() {
        for (pos, answered_right) in [(ON_RIGHT, true), (ON_LEFT, false)] {
            let mut pair = Pair::new();
            pair.ask();
            pair.click(pos);
            let (left, right) = (pair.left.clone(), pair.right.clone());
            let (used, other) = if answered_right { (&right, &left) } else { (&left, &right) };
            assert_eq!(pair.seen.iter().filter(|(label, _)| label == "Allow   ⌘↵").count(), 1, "{:?}", pair.seen);
            pair.key(Key::Enter, egui::Modifiers::COMMAND);
            assert!(pair.settles(used));
            pair.rest();
            assert!(pair.waits(other));
        }
    }

    #[test]
    fn open_as_main_swaps_the_chats_and_their_drafts() {
        let mut pair = Pair::new();
        let (left, right) = (pair.left.clone(), pair.right.clone());
        pair.write("right words");
        pair.click(ON_LEFT);
        pair.write("left words");
        let swap = pair.app.hot["beside-main"].center();
        pair.click(swap);
        assert_eq!(pair.app.thread.as_ref(), Some(&right));
        assert_eq!(pair.app.beside_on_screen(), Some(left.as_str()));
        assert_eq!((pair.app.draft.as_str(), pair.draft(&left)), ("right words", "left words".into()));
    }

    #[test]
    fn choosing_the_right_chat_on_the_left_closes_it() {
        let mut pair = Pair::new();
        let (right, project) = (pair.right.clone(), pair.app.project.clone().unwrap());
        pair.write("kept");
        pair.app.open_thread(project, right.clone());
        pair.rest();
        assert!(pair.app.beside.is_none() && !pair.app.show_changes);
        assert_eq!((pair.app.thread.as_ref(), pair.app.draft.as_str()), (Some(&right), "kept"));
        pair.app.open_beside(&right);
        assert!(pair.app.beside.is_none());
        assert!(pair.app.toasts.iter().any(|toast| toast.text == "Already open on the left"));
    }

    #[test]
    fn a_pull_request_link_in_the_right_chat_opens_in_leo() {
        let mut pair = Pair::new();
        let (left, right, dir) = (pair.left.clone(), pair.right.clone(), pair.app.work_dir().unwrap());
        for args in [&["init", "-q"][..], &["remote", "add", "origin", "https://github.com/orbit/web.git"]] {
            assert!(std::process::Command::new("git").args(args).current_dir(&dir).status().unwrap().success());
        }
        pair.app.beside.as_mut().unwrap().repo = None;
        let started = Instant::now();
        while pair.app.beside.as_ref().unwrap().repo.as_ref().is_none_or(|(.., url)| url.is_none()) && started.elapsed() < Duration::from_secs(10) {
            pair.frame(vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        for (link, name, opens) in [("https://github.com/other/repo/pull/7", "theirs", false), ("https://github.com/orbit/web/pull/7", "ours", true)] {
            pair.app.core.edit(&right, |t| t.items.push(Item { done: true, ..Item::new(Kind::Assistant, format!("[{name}]({link})")) }));
            pair.rest();
            let at = pair.seen.iter().find(|(label, _)| label.ends_with(name)).unwrap_or_else(|| panic!("{:?}", pair.seen)).1;
            pair.click(at);
            assert_eq!(pair.app.editor.tab == RightTab::Pulls, opens, "{link}");
        }
        assert_eq!((pair.app.thread.as_ref(), pair.app.beside.as_ref().map(|b| &b.thread)), (Some(&right), Some(&left)));
    }

    #[test]
    fn an_archived_chat_leaves_the_panel_and_keeps_its_draft() {
        let mut pair = Pair::new();
        let right = pair.right.clone();
        pair.write("kept");
        pair.app.core.edit(&right, |t| t.archived = true);
        pair.rest();
        assert!(pair.app.beside.is_none() && !pair.app.editor.opened.contains(&RightTab::Beside));
        assert_eq!(pair.draft(&right), "kept");
    }

    #[test]
    fn both_chats_count_as_on_screen_and_stay_loaded() {
        let mut pair = Pair::new();
        let (left, right) = (pair.left.clone(), pair.right.clone());
        assert!(pair.app.showing(&left) && pair.app.showing(&right));
        pair.app.keep_loaded();
        for id in [&left, &right] {
            pair.app.core.edit(id, |t| t.status = Status::Idle);
        }
        pair.app.core.collect_garbage(Duration::ZERO);
        assert!(pair.app.core.lock().thread(&right).unwrap().loaded);
        pair.app.editor.tab = RightTab::Launcher;
        assert!(!pair.app.showing(&right) && !pair.app.beside_active());
        pair.app.beside = None;
        pair.app.keep_loaded();
        pair.app.core.collect_garbage(Duration::ZERO);
        assert!(!pair.app.core.lock().thread(&right).unwrap().loaded);
    }

    #[test]
    fn acting_as_another_thread_leaves_the_side_chat_box_alone() {
        let mut pair = Pair::new();
        let (left, right) = (pair.left.clone(), pair.right.clone());
        let choice = (Provider::Codex, "picked".to_string(), String::new());
        (pair.app.side_draft, pair.app.side_choice) = ("side words".into(), Some(choice.clone()));
        pair.app.as_thread(&right, |app| {
            app.draft = "hello".into();
            app.send();
        });
        assert_eq!(pair.queue(&right), ["hello"]);
        assert_eq!((pair.app.side_draft.as_str(), pair.app.side_draft_owner.as_ref()), ("side words", Some(&left)));
        assert!(pair.app.side_choice == Some(choice));
    }

    #[test]
    fn the_palette_and_a_finished_drawing_follow_the_chat_in_use() {
        for (pos, on_right) in [(ON_RIGHT, true), (ON_LEFT, false)] {
            let mut pair = Pair::new();
            let (left, right) = (pair.left.clone(), pair.right.clone());
            pair.click(pos);
            pair.app.palette_insert_for_test("@a.rs");
            let drafts = [pair.app.draft.clone(), pair.draft(&right)];
            assert_eq!(drafts, if on_right { ["", "@a.rs"] } else { ["@a.rs", ""] });
            assert!(pair.app.palette_labels_for_test().iter().any(|label| label == "Send later…"));
            pair.rest();
            pair.app.focus_draft(if on_right { &right } else { &left });
            assert_eq!((pair.app.beside.as_ref().unwrap().focus, pair.app.focus_composer), (on_right, !on_right));
        }
    }

    #[test]
    fn keys_held_from_one_side_come_back() {
        let ctx = egui::Context::default();
        let events = vec![Event::Text("a".into()), Event::Copy, Event::Paste("b".into())];
        let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            let held = hold_keys(ui.ctx());
            assert_eq!(ui.input(|i| i.events.clone()), [Event::Copy]);
            give_back(ui.ctx(), Some(held));
            assert_eq!(ui.input(|i| i.events.len()), 3);
        });
        out.textures_delta.clear();
    }
}

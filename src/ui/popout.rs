use super::*;
use egui::epaint::textures::TexturesDelta;
use egui::{ViewportBuilder, ViewportCommand, ViewportId, ViewportInfo, WindowLevel};
use std::sync::MutexGuard;

type Pastes = HashMap<String, String>;

const SIZE: egui::Vec2 = egui::vec2(330.0, 360.0);
const SMALLEST: egui::Vec2 = egui::vec2(280.0, 240.0);
const MARGIN: f32 = 16.0;
const HEAD: f32 = 56.0;
const BESIDE_CLOSE: f32 = 26.0;
const TEXT: f32 = 12.5;
const REFRESH: Duration = Duration::from_millis(100);
const NOTE_STAYS: Duration = Duration::from_secs(4);

fn window() -> ViewportId {
    ViewportId::from_hash_of("popout")
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SendBy {
    Enter,
    Command,
    Button,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Open,
    Pin,
    Send(SendBy),
}

#[derive(Default)]
struct Card {
    draft: String,
    pastes: Pastes,
    edited: bool,
    attached: usize,
    note: Option<(String, Option<Instant>)>,
    asks: Vec<Ask>,
    drawn: bool,
    md: egui_commonmark::CommonMarkCache,
}

fn open_card(card: &Mutex<Card>) -> MutexGuard<'_, Card> {
    card.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) struct Popout {
    thread: String,
    card: Arc<Mutex<Card>>,
    at: Option<egui::Pos2>,
    moved_to: Option<(f32, f32)>,
    size: egui::Vec2,
    focused: bool,
    visible: bool,
    acted: bool,
    revision: u64,
    drew: Option<(u64, u64, bool)>,
    opened: Instant,
}

impl Popout {
    fn follow(&mut self, info: &ViewportInfo, zoom: f32) -> bool {
        let before = (self.focused, self.visible, self.size);
        self.size = info.inner_rect.map_or(self.size, |inner| inner.size());
        self.focused = info.focused.unwrap_or(false);
        self.visible = info.visible() != Some(false);
        if let Some(outer) = info.outer_rect.filter(|_| self.visible) {
            self.moved_to = Some((outer.min.x * zoom, outer.min.y * zoom));
        }
        before != (self.focused, self.visible, self.size)
    }
}

pub(super) fn can_pop(t: &Thread) -> bool {
    !t.is_side_chat() && !t.archived && !t.settled && t.snooze.is_none()
}

fn spot(saved: Option<(f32, f32)>, screens: &[[f64; 4]], size: egui::Vec2) -> Option<(f32, f32)> {
    let areas: Vec<egui::Rect> =
        screens.iter().map(|[x, y, width, height]| egui::Rect::from_min_size(egui::pos2(*x as f32, *y as f32), egui::vec2(*width as f32, *height as f32))).collect();
    let reachable = |at: egui::Pos2| areas.iter().any(|area| area.expand(1.0).contains_rect(egui::Rect::from_min_size(at, egui::vec2(size.x, HEAD))));
    saved.filter(|(x, y)| reachable(egui::pos2(*x, *y))).or_else(|| areas.first().map(|home| (home.right() - size.x - MARGIN, home.top() + MARGIN)))
}

fn allowed(event: &egui::Event) -> bool {
    let egui::Event::Key { key, modifiers, .. } = event else { return true };
    let edits = matches!(
        key,
        Key::A | Key::C | Key::V | Key::X | Key::Y | Key::Z | Key::Enter | Key::Backspace | Key::Delete | Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown
    );
    *key != Key::Escape && (!modifiers.command || edits)
}

fn steers(by: SendBy, draft: &str, send_on_enter: bool, steer_mid_turn: bool) -> bool {
    match by {
        SendBy::Button => steer_mid_turn,
        SendBy::Enter => send_on_enter && steer_mid_turn && !draft.trim_start().starts_with('/'),
        SendBy::Command => !(send_on_enter && steer_mid_turn),
    }
}

#[derive(Default)]
pub(super) struct KeepTextures {
    hidden: bool,
    missed: TexturesDelta,
}

impl egui::Plugin for KeepTextures {
    fn debug_name(&self) -> &'static str {
        "KeepTextures"
    }

    fn input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        self.hidden = input.viewport().visible() == Some(false);
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        if self.hidden {
            self.missed.append(std::mem::take(&mut output.textures_delta));
        } else if !self.missed.is_empty() {
            let newer = std::mem::replace(&mut output.textures_delta, std::mem::take(&mut self.missed));
            output.textures_delta.append(newer);
        }
    }
}

impl App {
    pub(super) fn popped(&self, id: &str) -> bool {
        self.popout.as_ref().is_some_and(|popout| popout.visible && popout.thread == id)
    }

    pub(super) fn in_use(&self, front: bool) -> bool {
        front || self.popout.as_ref().is_some_and(|popout| popout.focused)
    }

    pub(super) fn acted_in_popout(&mut self) -> bool {
        self.popout.as_mut().is_some_and(|popout| std::mem::take(&mut popout.acted))
    }

    pub(super) fn has_popout(&self) -> bool {
        self.popout.is_some()
    }

    fn other_chats(&self) -> [Option<&str>; 2] {
        [self.popout.as_ref().map(|popout| popout.thread.as_str()), self.beside.as_ref().map(|beside| beside.thread.as_str())]
    }

    pub(super) fn other_drafts(&self) -> [Option<(&String, &Pastes)>; 2] {
        self.other_chats().map(|id| self.draft_for(id?))
    }

    pub(super) fn keep_loaded(&self) {
        self.core.set_kept(self.other_chats().into_iter().flatten().map(str::to_owned).collect());
    }

    pub(super) fn read_turn(&mut self, id: &str, turn: u64) {
        if self.seen_turn.get(id) != Some(&turn) {
            self.seen_turn.insert(id.to_owned(), turn);
            self.clear_unread(id);
        }
    }

    pub(super) fn pop_out(&mut self, ctx: &egui::Context, id: &str) {
        if self.popout.as_ref().is_some_and(|popout| popout.thread == id) {
            ctx.send_viewport_cmd_to(window(), ViewportCommand::Focus);
            return;
        }
        if !self.core.lock().thread(id).is_some_and(can_pop) {
            return;
        }
        self.put_popout_away();
        ctx.add_plugin(KeepTextures::default());
        crate::mac::ready_for_popout();
        let zoom = ctx.zoom_factor();
        let saved = self.core.lock().settings.popout_pos;
        self.popout = Some(Popout {
            thread: id.to_owned(),
            card: Arc::default(),
            at: spot(saved, &crate::mac::screens(), SIZE * zoom).map(|(x, y)| egui::pos2(x / zoom, y / zoom)),
            moved_to: None,
            size: SIZE,
            focused: false,
            visible: true,
            acted: false,
            revision: 0,
            drew: None,
            opened: Instant::now(),
        });
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    pub(super) fn put_popout_away(&mut self) {
        self.take_popout_draft();
        let Some(popout) = self.popout.take() else { return };
        let settings = self.core.lock().settings.clone();
        if popout.moved_to.is_some() && popout.moved_to != settings.popout_pos {
            self.core.save_settings(Settings { popout_pos: popout.moved_to, ..settings });
        }
    }

    pub(super) fn draft_for(&self, id: &str) -> Option<(&String, &Pastes)> {
        if self.draft_owner.as_deref() == Some(id) {
            return Some((&self.draft, &self.pastes));
        }
        self.drafts.get(&Some(id.to_owned())).map(|(text, pastes)| (text, pastes))
    }

    pub(super) fn take_popout_draft(&mut self) {
        let Some(popout) = &self.popout else { return };
        let (text, pastes) = {
            let mut card = open_card(&popout.card);
            if !std::mem::take(&mut card.edited) {
                return;
            }
            (card.draft.clone(), card.pastes.clone())
        };
        if self.draft_owner.as_ref() == Some(&popout.thread) {
            (self.draft, self.pastes) = (text, pastes);
        } else {
            self.drafts.insert(Some(popout.thread.clone()), (text, pastes));
        }
    }

    pub(super) fn popout_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.take_popout_draft();
        let closing = raw.viewport().close_requested();
        if closing {
            self.put_popout_away();
        }
        let Some(popout) = &mut self.popout else {
            raw.events.clear();
            ctx.request_repaint_of(ViewportId::ROOT);
            return;
        };
        popout.acted |= !raw.events.is_empty();
        raw.events.retain(allowed);
        if popout.follow(raw.viewport(), ctx.zoom_factor()) {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        let (id, card) = (popout.thread.clone(), popout.card.clone());
        let attached = composer::images().get(&id).map_or(0, Vec::len) + usize::from(self.links.contains_key(&id));
        let mut card = open_card(&card);
        card.attached = attached;
        match self.draft_for(&id) {
            Some((text, pastes)) => {
                if card.draft != *text {
                    card.draft.clone_from(text);
                }
                if card.pastes != *pastes {
                    card.pastes.clone_from(pastes);
                }
            }
            None => {
                card.draft.clear();
                card.pastes.clear();
            }
        }
    }

    pub(super) fn run_popout(&mut self, ctx: &egui::Context) {
        let Some(popout) = &mut self.popout else { return };
        let (id, card) = (popout.thread.clone(), popout.card.clone());
        if let Some(info) = ctx.input(|i| i.raw.viewports.get(&window()).cloned()) {
            popout.follow(&info, ctx.zoom_factor());
        }
        let asks = std::mem::take(&mut open_card(&card).asks);
        for ask in asks {
            match ask {
                Ask::Open => {
                    crate::mac::come_forward();
                    self.reveal_thread(id.clone());
                }
                Ask::Pin => {
                    let settings = self.core.lock().settings.clone();
                    let popout_pinned = !settings.popout_pinned;
                    self.core.save_settings(Settings { popout_pinned, ..settings });
                    let words = if popout_pinned { "Stays on top of other windows" } else { "Goes behind other windows" };
                    open_card(&card).note = Some((words.into(), Some(Instant::now() + NOTE_STAYS)));
                }
                Ask::Send(by) => {
                    let note = self.send_from_popout(&id, by);
                    open_card(&card).note = note.map(|words| (words, None));
                }
            }
            ctx.request_repaint_of(window());
        }
        let found = {
            let st = self.core.lock();
            st.thread(&id).filter(|t| can_pop(t)).map(|t| (crate::github::one_line(&t.title, 80), st.settings.popout_pinned, t.loaded && !t.busy(), t.turn))
        };
        let Some((title, pinned, rests, turn)) = found else {
            self.put_popout_away();
            return;
        };
        self.load_transcript(ctx, &id);
        if rests && self.popout.as_ref().is_some_and(|popout| popout.focused && popout.visible) {
            self.read_turn(&id, turn);
        }
        self.tick_drafts(ctx);
        let Some(popout) = &mut self.popout else { return };
        let mut builder = ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(SIZE)
            .with_min_inner_size(SMALLEST)
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_minimize_button(false)
            .with_maximize_button(false)
            .with_window_level(if pinned { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
        if let Some(at) = popout.at {
            builder = builder.with_position(at);
        }
        let (core, shown, drawing) = (self.core.clone(), id.clone(), card.clone());
        ctx.show_viewport_deferred(window(), builder, move |ui, _| draw(ui, &core, &shown, &mut open_card(&drawing)));
        if !open_card(&card).drawn {
            if popout.opened.elapsed() < Duration::from_secs(2) {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            return;
        }
        let (zoom, edge) = (f64::from(ctx.zoom_factor()), p().edge());
        crate::mac::dress_popout(pinned, 16.0 * zoom, f64::from(HEAD) * zoom - 14.0, [edge.r(), edge.g(), edge.b()]);
        let revision = self.core.revision();
        if popout.revision != revision {
            popout.revision = revision;
            let now = {
                let st = self.core.lock();
                (st.thread(&id).map_or(0, |t| t.rev), st.asking_worker(&id).map_or(0, |worker| worker.rev), crate::theme::is_light())
            };
            if popout.drew.replace(now) != Some(now) {
                ctx.request_repaint_after_for(REFRESH, window());
            }
        }
    }

    fn send_from_popout(&mut self, id: &str, by: SendBy) -> Option<String> {
        let earlier = std::mem::take(&mut self.toasts);
        self.as_thread(id, |app| {
            let (busy, send_on_enter, steer_mid_turn) = {
                let st = app.core.lock();
                (st.thread(id).is_some_and(Thread::busy), st.settings.send_on_enter, st.settings.steer_mid_turn)
            };
            if busy && steers(by, &app.draft, send_on_enter, steer_mid_turn) {
                app.steer();
            } else {
                app.send();
            }
        });
        let told = std::mem::replace(&mut self.toasts, earlier);
        let kept = self.draft_for(id).is_some_and(|(text, _)| !text.trim().is_empty()) || composer::has_images(Some(id));
        if !kept {
            self.toasts.extend(told);
            return None;
        }
        let (text, pastes) = self.draft_for(id).map(|(text, pastes)| (text.clone(), pastes.clone())).unwrap_or_default();
        if !self.desk.found(id, &text, &pastes).is_empty() {
            return Some("This looks like a secret key. Open Leo to remove it or keep it.".into());
        }
        told.into_iter().next_back().map(|toast| toast.text)
    }

    pub(super) fn as_thread(&mut self, id: &str, run: impl FnOnce(&mut Self)) {
        let Some(project) = self.core.lock().thread(id).map(|t| t.project.clone()) else { return };
        let owner = Some(id.to_owned());
        let left = self.view();
        let remote = self.remote_ui.selected.take();
        let (focus, caret) = (self.focus_composer, self.caret_at_end);
        let held = (self.draft_owner != owner).then(|| {
            let (draft, pastes) = self.drafts.remove(&owner).unwrap_or_default();
            (std::mem::replace(&mut self.draft, draft), std::mem::replace(&mut self.pastes, pastes), std::mem::replace(&mut self.draft_owner, owner.clone()))
        });
        let side_chips = self.side_drafts.remove(id).unwrap_or_default();
        let side = (
            std::mem::replace(&mut self.side_draft, side_chips.0),
            std::mem::replace(&mut self.side_pastes, side_chips.1),
            std::mem::replace(&mut self.side_draft_owner, owner.clone()),
            self.side_choice.take(),
        );
        (self.project, self.thread, self.composing) = (Some(project), owner.clone(), false);
        run(self);
        let text = std::mem::replace(&mut self.side_draft, side.0);
        let chips = std::mem::replace(&mut self.side_pastes, side.1);
        if let Some(to) = std::mem::replace(&mut self.side_draft_owner, side.2).filter(|_| !text.is_empty()) {
            self.side_drafts.insert(to, (text, chips));
        }
        self.side_choice = side.3;
        let went = (self.thread != owner).then(|| self.view());
        if let Some((draft, pastes, draft_owner)) = held {
            let (text, chips, to) = (std::mem::replace(&mut self.draft, draft), std::mem::replace(&mut self.pastes, pastes), std::mem::replace(&mut self.draft_owner, draft_owner));
            if !text.is_empty() {
                self.drafts.insert(to, (text, chips));
            }
        }
        match went {
            Some(went) => self.show_view(went),
            None => {
                self.show_view(left);
                self.remote_ui.selected = remote;
                (self.focus_composer, self.caret_at_end) = (focus, caret);
            }
        }
    }
}

pub(super) enum Line {
    Needs,
    Failed(String),
    Working(String),
    Quiet(&'static str),
}

struct Seen {
    title: String,
    face: (String, String),
    provider: Provider,
    line: Line,
    mine: Option<String>,
    reply: Option<String>,
    mine_last: bool,
    asks: Option<(Thread, Item)>,
    question: Option<String>,
    queued: usize,
    loaded: bool,
    busy: bool,
    send_on_enter: bool,
    pinned: bool,
}

fn step_of(t: &Thread) -> String {
    if t.status == Status::Stopping {
        return "Stopping".into();
    }
    if t.overload.waiting.is_some() {
        return format!("Waiting for {}", t.provider.short_label());
    }
    let tool = t.items.iter().rev().take_while(|item| item.kind != Kind::User).find(|item| item.kind == Kind::Tool && !item.done);
    tool.map_or_else(|| "Working".into(), |tool| super::thread::working_step(tool.text.lines().next().unwrap_or("")))
}

fn asker_of<'a>(st: &'a State, t: &'a Thread) -> &'a Thread {
    let own = composer::pending_approval(t).is_some() || composer::pending_question(t).is_some();
    if own { t } else { st.asking_worker(&t.id).unwrap_or(t) }
}

pub(super) fn line_of(st: &State, t: &Thread) -> Line {
    let spoke = |item: &Item| match item.kind {
        Kind::User => item.detail != crate::core::AUTO_DETAIL,
        Kind::Assistant => !item.text.trim().is_empty(),
        _ => false,
    };
    if asker_of(st, t).status == Status::WaitingApproval {
        Line::Needs
    } else if t.status == Status::Failed {
        let why = composer::failure_notice(t).and_then(|notice| notice.text.lines().next()).unwrap_or("Stopped with an error");
        Line::Failed(why.to_owned())
    } else if t.busy() {
        Line::Working(step_of(t))
    } else if t.status == Status::Cancelled || t.last_turn_stopped {
        Line::Quiet("Stopped")
    } else if t.turn == 0 && t.final_text.is_none() && !t.items.iter().any(spoke) {
        Line::Quiet("No messages yet")
    } else {
        Line::Quiet("Finished")
    }
}

fn look_at(st: &State, id: &str) -> Option<Seen> {
    let t = st.thread(id)?;
    let asker = asker_of(st, t);
    let question = (asker.status == Status::WaitingApproval).then(|| composer::pending_question(asker)).flatten();
    let question = question.and_then(|(_, asked)| asked.first().map(|first| first.question.clone()));
    let asks = composer::pending_approval(asker).filter(|_| question.is_none()).map(|item| (asker.list_entry(), item.clone()));
    let mine = t.items.iter().rposition(|item| item.kind == Kind::User && item.detail != crate::core::AUTO_DETAIL);
    let reply = t.items.iter().rposition(|item| item.kind == Kind::Assistant && !item.text.trim().is_empty());
    Some(Seen {
        title: crate::github::one_line(&t.title, 200),
        face: face(t),
        provider: t.provider,
        line: line_of(st, t),
        mine: mine.map(|at| composer::fold_data(&t.items[at].text, &mut Pastes::new())),
        reply: reply.map(|at| t.items[at].text.clone()).or_else(|| t.final_text.clone().filter(|_| !t.loaded)),
        mine_last: mine > reply,
        asks,
        question,
        queued: t.queue.len(),
        loaded: t.loaded,
        busy: t.busy(),
        send_on_enter: st.settings.send_on_enter,
        pinned: st.settings.popout_pinned,
    })
}

fn draw(ui: &mut Ui, core: &Arc<Core>, id: &str, card: &mut Card) {
    let ctx = ui.ctx().clone();
    if ctx.input(|i| i.raw.viewports.get(&ViewportId::ROOT).is_some_and(|main| main.visible() == Some(false))) {
        let (theme, reduce_motion) = {
            let st = core.lock();
            (st.settings.theme.clone(), st.settings.reduce_motion)
        };
        crate::theme::follow_system(&ctx, &theme, reduce_motion);
    }
    if !std::mem::replace(&mut card.drawn, true) {
        ctx.request_repaint_of(ViewportId::ROOT);
    }
    let seen = look_at(&core.lock(), id);
    let Some(seen) = seen else { return };
    let asked = card.asks.len();
    let margin = Margin { left: 16, right: 16, top: 0, bottom: 16 };
    egui::CentralPanel::default().frame(Frame::new().fill(p().ground).inner_margin(margin)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        crate::theme::read_regular(ui);
        ui.style_mut().text_styles.insert(egui::TextStyle::Body, crate::theme::reading(TEXT));
        head(ui, &seen, &mut card.asks);
        if seen.question.is_none() {
            egui::Panel::bottom("popout-reply").frame(Frame::NONE).show_separator_line(false).show(ui, |ui| reply_box(ui, id, &seen, card));
        }
        words(ui, core, id, &seen, &mut card.md);
    });
    if card.asks.len() > asked {
        ctx.request_repaint_of(ViewportId::ROOT);
    }
}

fn head(ui: &mut Ui, seen: &Seen, asks: &mut Vec<Ask>) {
    let bar = ui.ctx().content_rect().with_max_y(ui.max_rect().top() + HEAD);
    if ui.interact(bar, ui.id().with("popout-bar"), Sense::click_and_drag()).drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), HEAD), Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (glyph, words) = if seen.pinned { (icon::PUSH_PIN, "Stays on top") } else { (icon::PUSH_PIN_SLASH, "Normal window") };
        if icon_button(ui, glyph, words, false, true).on_hover_text(words).clicked() {
            asks.push(Ask::Pin);
        }
        if matches!(seen.line, Line::Needs | Line::Failed(_)) && ui.add(secondary_button("Open")).on_hover_text("Open in Leo").clicked() {
            asks.push(Ask::Open);
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if cfg!(target_os = "macos") {
                ui.add_space(BESIDE_CLOSE);
            }
            agent_mark(ui, &seen.face, seen.provider, None);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().button_padding = egui::Vec2::ZERO;
                ui.spacing_mut().interact_size.y = 17.0;
                let title = egui::Button::new(RichText::new(&seen.title).font(medium(TEXT)).color(p().text)).frame(false).truncate();
                if ui.add(title).on_hover_text("Open in Leo").clicked() {
                    asks.push(Ask::Open);
                }
                ui.style_mut().text_styles.insert(egui::TextStyle::Body, crate::theme::reading(11.5));
                ui.horizontal(|ui| line_words(ui, &seen.line));
            });
        });
    });
}

pub(super) fn line_words(ui: &mut Ui, line: &Line) {
    let (words, color) = match line {
        Line::Needs => ("Needs you", p().warn),
        Line::Failed(why) => (why.as_str(), p().bad),
        Line::Working(step) => {
            blot(ui, 12.0, p().running);
            (step.as_str(), p().running)
        }
        Line::Quiet(words) => (*words, p().faint),
    };
    ui.add(egui::Label::new(RichText::new(words).color(color)).truncate());
}

fn words(ui: &mut Ui, core: &Arc<Core>, id: &str, seen: &Seen, md: &mut egui_commonmark::CommonMarkCache) {
    let room = ui.available_height() * 0.5;
    egui::ScrollArea::vertical().id_salt(("popout-words", id)).auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.style_mut().interaction.selectable_labels = true;
        ui.spacing_mut().item_spacing.y = 8.0;
        let mine = |ui: &mut Ui| {
            let Some(text) = &seen.mine else { return };
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                super::thread::prompt_bubble().show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(crate::github::one_line(text, 200)).color(p().text)).truncate());
                });
            });
        };
        if !seen.mine_last {
            mine(ui);
        }
        if let Some(reply) = &seen.reply {
            ui.scope(|ui| super::thread::markdown(ui, md, "popout-reply-text", reply, p().text, false));
        }
        if seen.mine_last {
            mine(ui);
        }
        if let Some(question) = &seen.question {
            ui.add(egui::Label::new(RichText::new(question).font(medium(TEXT)).color(p().text)).wrap());
        }
        if let Some((asker, item)) = &seen.asks {
            super::thread::approval_card(ui, core, asker, item, None, false, room);
        }
        ui.add_space(4.0);
    });
}

fn reply_box(ui: &mut Ui, id: &str, seen: &Seen, card: &mut Card) {
    let edit_id = egui::Id::new("popout-draft").with(id);
    let before = (card.draft.clone(), card.pastes.len());
    if composer::typing(ui) && ui.memory(|m| m.focused().is_none()) {
        ui.memory_mut(|m| m.request_focus(edit_id));
    }
    let focused = ui.memory(|m| m.has_focus(edit_id));
    let composing = composer::ime_composing_for(ui, edit_id);
    let mut by = None;
    if !composing {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter)) {
            by = Some(SendBy::Command);
        }
        if focused && (seen.busy || seen.send_on_enter) && ui.input_mut(|i| composer::consume_bare(i, Key::Enter)) {
            by = Some(SendBy::Enter);
        }
    }
    if focused {
        composer::fold_pastes(ui, &mut card.pastes);
    }
    composer::handle_chip_keys(ui, edit_id, &mut card.draft, &mut card.pastes, composing);
    ui.add_space(12.0);
    Frame::new().stroke(Stroke::new(1.0, p().edge())).corner_radius(10).inner_margin(Margin { left: 12, right: 6, top: 6, bottom: 6 }).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let width = (ui.available_width() - 34.0).max(40.0);
            ui.allocate_ui(egui::vec2(width, 28.0), |ui| {
                ui.set_width(width);
                let Card { draft, pastes, .. } = &mut *card;
                let pastes = &*pastes;
                let air = ((28.0 - ui.fonts_mut(|f| f.row_height(&writing(13.0)))) / 2.0).round() as i8;
                let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
                    let mut job = composer::draft_layout(text.as_str(), pastes, &HashSet::new(), false, p().text, width);
                    job.keep_trailing_whitespace = true;
                    job.sections.iter_mut().for_each(|part| part.format.font_id.size = 13.0);
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                egui::ScrollArea::vertical().id_salt(("popout-draft", id)).max_height(96.0).min_scrolled_height(28.0).show(ui, |ui| {
                    let edit = egui::TextEdit::multiline(draft)
                        .id(edit_id)
                        .hint_text(RichText::new("Reply").font(writing(13.0)).color(p().faint))
                        .font(writing(13.0))
                        .layouter(&mut layouter)
                        .desired_rows(1)
                        .margin(Margin::symmetric(0, air))
                        .frame(Frame::NONE)
                        .desired_width(f32::INFINITY);
                    ui.add(edit);
                });
            });
            let ready = seen.loaded && (!card.draft.trim().is_empty() || card.attached > 0);
            let send = icon_button(ui, icon::ARROW_UP, "Send", true, ready).on_hover_text("Send").on_disabled_hover_text("Write a message to send");
            if send.clicked() {
                by = Some(SendBy::Button);
            }
            if let Some(by) = by.filter(|_| ready) {
                card.asks.push(Ask::Send(by));
            }
        });
    });
    if before != (card.draft.clone(), card.pastes.len()) {
        card.edited = true;
        card.note = None;
        ui.ctx().request_repaint_of(ViewportId::ROOT);
    }
    let now = Instant::now();
    match &card.note {
        Some((_, Some(until))) if *until <= now => card.note = None,
        Some((_, Some(until))) => ui.ctx().request_repaint_after(*until - now),
        _ => {}
    }
    let mut notes = Vec::new();
    notes.extend(card.note.as_ref().map(|(words, _)| words.clone()));
    match card.attached {
        0 => {}
        1 => notes.push("1 attachment".into()),
        n => notes.push(format!("{n} attachments")),
    }
    match seen.queued {
        0 => {}
        1 => notes.push("Queued".into()),
        n => notes.push(format!("{n} queued")),
    }
    for note in notes {
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(note).size(11.5).color(p().faint)).wrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;

    struct Desk {
        app: App,
        ctx: egui::Context,
        main: String,
        popped: String,
        seen: Vec<(String, egui::Pos2)>,
    }

    fn desk() -> Desk {
        let dir = TestDir::new();
        let core = dir.core();
        let mut app = App::new(core.clone(), core.store.lock().unwrap(), Default::default());
        let project = app.core.open_project(&dir.0.to_string_lossy());
        let [main, popped] = [(); 2].map(|_| app.core.new_thread(&project, Provider::Claude, "default", None));
        app.open_thread(project, main.clone());
        app.sync_draft();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        ctx.set_embed_viewports(false);
        app.pop_out(&ctx, &popped);
        Desk { app, ctx, main, popped, seen: vec![] }
    }

    impl Desk {
        fn small(&mut self, events: Vec<egui::Event>) {
            self.small_as(events, ViewportInfo { focused: Some(true), ..Default::default() });
        }

        fn small_as(&mut self, events: Vec<egui::Event>, info: ViewportInfo) {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE);
            let viewports = [(ViewportId::ROOT, ViewportInfo::default()), (window(), info)].into_iter().collect();
            let mut raw = egui::RawInput { viewport_id: window(), viewports, screen_rect: Some(screen), events, focused: true, ..Default::default() };
            let card = self.app.popout.as_ref().map(|popout| popout.card.clone()).unwrap_or_default();
            eframe::App::raw_input_hook(&mut self.app, &self.ctx, &mut raw);
            let (core, id) = (self.app.core.clone(), self.popped.clone());
            let mut out = self.ctx.run_ui(raw, |ui| draw(ui, &core, &id, &mut open_card(&card)));
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            let at = |b: egui::accesskit::Rect| egui::pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0);
            self.seen = nodes.iter().filter_map(|(_, n)| Some((n.label().or(n.value())?.to_string(), at(n.bounds()?)))).collect();
        }

        fn main(&mut self) {
            let mut raw = egui::RawInput::default();
            eframe::App::raw_input_hook(&mut self.app, &self.ctx, &mut raw);
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(raw, |ui| app.run_popout(ui.ctx()));
            out.textures_delta.clear();
        }

        fn type_in(&mut self, text: &str) {
            self.small(vec![]);
            self.small(vec![egui::Event::Text(text.into())]);
            self.small(vec![egui::Event::Text("!".into())]);
        }

        fn sees(&self, words: &str) -> bool {
            self.seen.iter().any(|(label, _)| label == words)
        }

        fn press(&mut self, label: &str) {
            self.small(vec![]);
            self.small(vec![]);
            self.small(vec![]);
            let pos = self.seen.iter().find(|(seen, _)| seen == label).unwrap_or_else(|| panic!("no {label} in {:?}", self.seen)).1;
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.small(vec![egui::Event::PointerMoved(pos)]);
            self.small(vec![button(true)]);
            self.small(vec![button(false)]);
        }

        fn draft_of(&self, id: &str) -> String {
            self.app.draft_for(id).map(|(text, _)| text.clone()).unwrap_or_default()
        }

        fn queue(&self, id: &str) -> Vec<String> {
            self.app.core.lock().thread(id).unwrap().queue.clone()
        }
    }

    fn enter(modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    #[test]
    fn the_big_window_keeps_its_own_focus_while_the_small_one_draws() {
        let mut desk = desk();
        let (id, mut text) = (egui::Id::new("big-window-text"), String::new());
        let mut out = desk.ctx.run_ui(Default::default(), |ui| ui.add(egui::TextEdit::singleline(&mut text).id(id)).request_focus());
        out.textures_delta.clear();
        desk.small(vec![]);
        desk.small(vec![]);
        assert_eq!(main_focus(&desk.ctx), Some(id));
        let escape = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let mut raw = egui::RawInput { events: vec![escape], ..Default::default() };
        eframe::App::raw_input_hook(&mut desk.app, &desk.ctx, &mut raw);
        assert_eq!(desk.app.escape_text_edit, Some(id), "Escape would otherwise stop the running turn");
    }

    #[test]
    fn what_is_typed_in_the_small_window_is_the_threads_one_draft() {
        let mut desk = desk();
        desk.app.draft = "left alone".into();
        desk.type_in("half a thought");
        assert_eq!(desk.app.draft, "left alone");
        desk.main();
        let popped = desk.popped.clone();
        let typed = desk.draft_of(&popped);
        assert!(typed.contains("half a thought"), "{typed}");
        let project = desk.app.project.clone().unwrap();
        desk.app.open_thread(project, popped);
        desk.app.sync_draft();
        assert_eq!(desk.app.draft, typed);
        desk.app.draft.push_str(" from the big window");
        desk.small(vec![]);
        let card = desk.app.popout.as_ref().unwrap().card.clone();
        assert_eq!(open_card(&card).draft, desk.app.draft);
    }

    #[test]
    fn closing_either_way_or_quitting_keeps_the_draft_on_disk() {
        for way in ["button", "settled", "quit", "replaced"] {
            let mut desk = desk();
            desk.type_in(way);
            match way {
                "button" => {
                    desk.small_as(vec![], ViewportInfo { events: vec![egui::ViewportEvent::Close], ..Default::default() });
                }
                "settled" => {
                    let popped = desk.popped.clone();
                    desk.app.core.edit(&popped, |t| t.settled = true);
                    desk.main();
                }
                "replaced" => {
                    let (ctx, main) = (desk.ctx.clone(), desk.main.clone());
                    desk.app.pop_out(&ctx, &main);
                    assert_eq!(desk.app.popout.as_ref().unwrap().thread, main);
                }
                _ => desk.app.put_popout_away(),
            }
            if way != "replaced" {
                assert!(!desk.app.has_popout(), "{way}");
            }
            desk.app.save_drafts();
            desk.app.core.store.flush();
            let saved = desk.app.core.store.load_message_drafts();
            assert!(saved.iter().any(|draft| draft.key == desk.popped && draft.text.contains(way)), "{way}");
        }
    }

    #[test]
    fn a_draft_typed_while_the_main_window_is_covered_is_saved() {
        let mut desk = desk();
        desk.main();
        desk.type_in("covered");
        desk.main();
        std::thread::sleep(Duration::from_millis(1_050));
        desk.main();
        desk.app.core.store.flush();
        let saved = desk.app.core.store.load_message_drafts();
        assert!(saved.iter().any(|draft| draft.key == desk.popped && draft.text.contains("covered")));
    }

    #[test]
    fn a_reply_goes_to_the_popped_thread_and_leaves_the_open_one_alone() {
        let mut desk = desk();
        let (main, popped) = (desk.main.clone(), desk.popped.clone());
        desk.app.core.update(|st| (st.settings.steer_mid_turn, st.settings.send_on_enter) = (false, true));
        desk.app.core.edit(&popped, |t| t.status = Status::Running);
        desk.app.draft = "for the open thread".into();
        desk.type_in("for the small one");
        desk.small(vec![enter(egui::Modifiers::NONE)]);
        desk.main();
        assert_eq!(desk.queue(&popped).len(), 1);
        assert!(desk.queue(&popped)[0].contains("for the small one"));
        assert!(desk.queue(&main).is_empty());
        assert_eq!(desk.app.thread.as_deref(), Some(main.as_str()));
        assert_eq!(desk.app.draft, "for the open thread");
        assert_eq!(desk.draft_of(&popped), "");
        desk.small(vec![]);
        desk.small(vec![]);
        assert!(desk.sees("Queued"), "{:?}", desk.seen);
    }

    #[test]
    fn a_message_that_cannot_be_sent_stays_and_says_why() {
        let mut desk = desk();
        desk.app.core.update(|st| st.settings.claude.enabled = false);
        desk.type_in("hello");
        desk.press("Send");
        desk.main();
        let popped = desk.popped.clone();
        assert!(desk.draft_of(&popped).contains("hello"));
        assert!(desk.app.toasts.is_empty());
        desk.small(vec![]);
        desk.small(vec![]);
        assert!(desk.sees("Enable the provider in Settings before sending."), "{:?}", desk.seen);
    }

    #[test]
    fn a_secret_key_is_held_in_the_small_window_too() {
        let mut desk = desk();
        desk.type_in(&format!("use ghp_{} ", "a1B2c3D4e5F6".repeat(3)));
        desk.press("Send");
        desk.main();
        let card = desk.app.popout.as_ref().unwrap().card.clone();
        assert!(open_card(&card).note.as_ref().is_some_and(|(note, _)| note.starts_with("This looks like a secret key")));
        let st = desk.app.core.lock();
        let t = st.thread(&desk.popped).unwrap();
        assert!(t.queue.is_empty() && t.items.is_empty());
    }

    #[test]
    fn an_approval_has_the_same_words_and_no_shortcut() {
        for provider in Provider::ALL {
            let mut desk = desk();
            let popped = desk.popped.clone();
            desk.app.core.edit(&popped, |t| {
                t.provider = provider;
                t.status = Status::WaitingApproval;
                t.items.push(Item { id: "ask".into(), detail: "rm -rf build".into(), ..Item::new(Kind::Approval { request: "r".into(), answer: None }, "Run a command") });
            });
            desk.small(vec![]);
            desk.small(vec![]);
            for words in ["Needs you", "rm -rf build", "Allow", "Deny"] {
                assert!(desk.sees(words), "{words} in {:?}", desk.seen);
            }
            assert!(desk.sees(&format!("{} wants to run a command", provider.short_label())), "{:?}", desk.seen);
            desk.small(vec![enter(egui::Modifiers::COMMAND)]);
            desk.main();
            std::thread::sleep(Duration::from_millis(30));
            assert!(pending(&desk), "⌘↵ must not answer from the small window");
        }
    }

    fn pending(desk: &Desk) -> bool {
        composer::pending_approval(desk.app.core.lock().thread(&desk.popped).unwrap()).is_some()
    }

    #[test]
    fn deny_in_the_small_window_answers_that_thread() {
        let mut desk = desk();
        let (main, popped) = (desk.main.clone(), desk.popped.clone());
        for id in [&main, &popped] {
            desk.app.core.edit(id, |t| {
                t.status = Status::WaitingApproval;
                t.items.push(Item { id: "ask".into(), detail: "ls".into(), ..Item::new(Kind::Approval { request: "r".into(), answer: None }, "Run a command") });
            });
        }
        desk.press("Deny");
        let waited = Instant::now();
        while pending(&desk) && waited.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let st = desk.app.core.lock();
        assert!(matches!(st.thread(&popped).unwrap().items[0].kind, Kind::Approval { answer: Some(false), .. }));
        assert!(matches!(st.thread(&main).unwrap().items[0].kind, Kind::Approval { answer: None, .. }));
    }

    #[test]
    fn one_answer_for_on_screen_and_in_use() {
        let mut desk = desk();
        let popped = desk.popped.clone();
        desk.app.show_settings = true;
        desk.small(vec![]);
        assert!(desk.app.showing(&popped) && desk.app.in_use(false));
        desk.small_as(vec![], ViewportInfo { focused: Some(false), ..Default::default() });
        assert!(desk.app.showing(&popped) && !desk.app.in_use(false) && desk.app.in_use(true));
        desk.small_as(vec![], ViewportInfo { focused: Some(false), minimized: Some(false), occluded: Some(true), ..Default::default() });
        assert!(!desk.app.showing(&popped));
        desk.app.put_popout_away();
        assert!(!desk.app.in_use(false));
    }

    #[test]
    fn a_finished_turn_is_read_only_once_the_small_window_is_in_front() {
        let mut desk = desk();
        let popped = desk.popped.clone();
        desk.app.core.edit(&popped, |t| (t.turn, t.unread) = (1, true));
        desk.small_as(vec![], ViewportInfo { focused: Some(false), ..Default::default() });
        desk.main();
        assert!(desk.app.core.lock().thread(&popped).unwrap().unread);
        desk.small(vec![]);
        desk.main();
        assert!(!desk.app.core.lock().thread(&popped).unwrap().unread);
    }

    #[test]
    fn only_editing_keys_reach_the_small_window() {
        let key = |key, modifiers| allowed(&egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
        for passes in [Key::A, Key::C, Key::V, Key::X, Key::Z, Key::Enter, Key::ArrowLeft, Key::Backspace] {
            assert!(key(passes, egui::Modifiers::COMMAND), "{passes:?}");
        }
        for stays_out in [Key::Num0, Key::Num1, Key::Plus, Key::Equals, Key::Minus, Key::K, Key::N, Key::Q, Key::W, Key::Comma] {
            assert!(!key(stays_out, egui::Modifiers::COMMAND), "{stays_out:?}");
        }
        assert!(!key(Key::Escape, egui::Modifiers::NONE));
        assert!(key(Key::K, egui::Modifiers::NONE) && key(Key::Tab, egui::Modifiers::NONE));
    }

    #[test]
    fn sending_follows_the_same_setting_as_the_main_window() {
        assert!(steers(SendBy::Enter, "go", true, true) && !steers(SendBy::Enter, "/compact", true, true));
        assert!(!steers(SendBy::Enter, "go", false, true) && !steers(SendBy::Enter, "go", true, false));
        assert!(!steers(SendBy::Command, "go", true, true) && steers(SendBy::Command, "go", false, true));
        assert!(steers(SendBy::Button, "go", false, true) && !steers(SendBy::Button, "go", true, false));
    }

    #[test]
    fn the_window_opens_where_it_was_unless_that_screen_is_gone() {
        let screens = [[0.0, 25.0, 1440.0, 875.0], [1440.0, 0.0, 1920.0, 1080.0]];
        let size = egui::vec2(290.0, 320.0);
        assert_eq!(spot(None, &screens, size), Some((1134.0, 41.0)));
        assert_eq!(spot(Some((2000.0, 300.0)), &screens, size), Some((2000.0, 300.0)));
        assert_eq!(spot(Some((2000.0, 300.0)), &screens[..1], size), Some((1134.0, 41.0)));
        assert_eq!(spot(Some((-280.0, 300.0)), &screens, size), Some((1134.0, 41.0)));
        assert_eq!(spot(Some((9.0, 9.0)), &[], size), None);
    }

    #[test]
    fn a_picture_loaded_while_a_window_is_covered_reaches_the_next_visible_one() {
        let ctx = egui::Context::default();
        ctx.add_plugin(KeepTextures::default());
        let _ = ctx.run_ui(Default::default(), |_| {}).textures_delta;
        let covered = ViewportInfo { minimized: Some(false), occluded: Some(true), ..Default::default() };
        let raw = egui::RawInput { viewports: [(ViewportId::ROOT, covered)].into_iter().collect(), ..Default::default() };
        let mut picture = None;
        let mut out = ctx.run_ui(raw, |ui| {
            picture.get_or_insert_with(|| ui.ctx().load_texture("late", egui::ColorImage::example(), Default::default()));
        });
        let id = picture.as_ref().unwrap().id();
        assert!(!out.textures_delta.set.iter().any(|(set, _)| *set == id));
        out.textures_delta.clear();
        let mut out = ctx.run_ui(Default::default(), |_| {});
        assert!(out.textures_delta.set.iter().any(|(set, _)| *set == id));
        out.textures_delta.clear();
    }

    #[test]
    fn the_line_says_how_the_thread_is_doing() {
        let desk = desk();
        let id = desk.popped.clone();
        let line = |edit: fn(&mut Thread)| {
            desk.app.core.edit(&id, edit);
            match look_at(&desk.app.core.lock(), &id).unwrap().line {
                Line::Needs => "needs".to_string(),
                Line::Failed(why) => format!("failed {why}"),
                Line::Working(step) => format!("working {step}"),
                Line::Quiet(words) => words.to_string(),
            }
        };
        assert_eq!(line(|_| {}), "No messages yet");
        assert_eq!(line(|t| (t.status, t.turn) = (Status::Running, 1)), "working Working");
        assert_eq!(line(|t| t.items.push(Item { done: false, ..Item::new(Kind::Tool, "Edit profile.js") })), "working Editing profile.js");
        assert_eq!(line(|t| t.status = Status::Stopping), "working Stopping");
        assert_eq!(line(|t| t.status = Status::Idle), "Finished");
        assert_eq!(line(|t| {
            t.status = Status::Failed;
            t.items.push(Item::new(Kind::Notice, "Could not reach Claude\nmore"));
        }), "failed Could not reach Claude");
    }
}

use super::*;

#[derive(Clone, Debug)]
pub(super) struct Probe {
    pub(super) thread: String,
    pub(super) anchor: egui::Rect,
    pub(super) scroll: egui::Vec2,
}

#[derive(Default)]
struct SelectionCapture {
    pending: Option<Probe>,
    active: Option<Probe>,
    capturing: bool,
    composing: bool,
    captured: Option<(Probe, String)>,
}

impl egui::Plugin for SelectionCapture {
    fn debug_name(&self) -> &'static str {
        "SelectionCapture"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.capturing = false;
        for event in &input.events {
            match event {
                egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => self.composing = !text.is_empty(),
                egui::Event::Ime(egui::ImeEvent::Commit(_)) => self.composing = false,
                _ => {}
            }
        }
        let Some(req) = self.pending.take() else { return };
        if ctx.memory(|m| m.focused()).is_some() || input.events.iter().any(|e| matches!(e, egui::Event::Copy | egui::Event::Cut)) {
            return;
        }
        self.capturing = true;
        self.active = Some(req);
        input.events.push(egui::Event::Copy);
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        if !self.capturing {
            return;
        }
        self.capturing = false;
        let Some(req) = self.active.take() else { return };
        let mut found = None;
        output.platform_output.commands.retain(|cmd| match cmd {
            egui::OutputCommand::CopyText(text) if found.is_none() => {
                found = Some(text.clone());
                false
            }
            _ => true,
        });
        let typing = ctx.memory(|m| m.focused()).is_some();
        if let Some(text) = found.filter(|t| !typing && !t.trim().is_empty()) {
            self.captured = Some((req, text));
            ctx.request_repaint();
        }
    }
}

pub(super) fn install(ctx: &egui::Context) {
    ctx.add_plugin(SelectionCapture::default());
}

pub(super) fn has_selection(ctx: &egui::Context) -> bool {
    ctx.plugin::<egui::text_selection::LabelSelectionState>().lock().has_selection()
}

pub(super) fn clear_selection(ctx: &egui::Context) {
    ctx.plugin::<egui::text_selection::LabelSelectionState>().lock().clear_selection();
}

pub(super) fn arm(ctx: &egui::Context, probe: Probe) {
    let Some(plugin) = ctx.plugin_opt::<SelectionCapture>() else { return };
    if plugin.lock().composing {
        return;
    }
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    plugin.lock().pending = Some(probe);
    ctx.request_repaint();
}

pub(super) fn take_captured(ctx: &egui::Context) -> Option<(Probe, String)> {
    ctx.plugin_opt::<SelectionCapture>()?.lock().captured.take()
}

pub(super) struct SelectionBar {
    pub(super) thread: String,
    pub(super) text: String,
    pub(super) anchor: egui::Rect,
    pub(super) scroll: egui::Vec2,
    pub(super) opened: Instant,
    pub(super) rect: Option<egui::Rect>,
    pub(super) pressing: bool,
}

impl SelectionBar {
    pub(super) fn new(probe: Probe, text: String) -> Self {
        SelectionBar {
            thread: probe.thread,
            text,
            anchor: probe.anchor,
            scroll: probe.scroll,
            opened: Instant::now(),
            rect: None,
            pressing: false,
        }
    }
}

pub(super) enum SelectionAction {
    Cite(String),
    SideChat(String),
}

fn floating_bar(ctx: &egui::Context, id: &str, anchor: egui::Rect, bounds: egui::Rect, room: f32, opened: Instant, contents: impl FnOnce(&mut Ui)) -> egui::Rect {
    let progress = reveal(ctx, opened, BASE);
    let below = anchor.top() < bounds.top() + room;
    let base_y = if below { anchor.bottom() + 8.0 } else { anchor.top() - 8.0 };
    let offset_y = if below { (1.0 - progress) * -6.0 } else { (1.0 - progress) * 6.0 };
    let pivot = if below { egui::Align2::CENTER_TOP } else { egui::Align2::CENTER_BOTTOM };
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Foreground)
        .pivot(pivot)
        .fixed_pos(egui::pos2(anchor.center().x, base_y + offset_y))
        .constrain_to(bounds)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_opacity(progress);
            Frame::new()
                .fill(p().raised)
                .stroke(Stroke::new(1.0, p().line))
                .shadow(pop())
                .corner_radius(10)
                .inner_margin(Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        contents(ui);
                    });
                });
        })
        .response
        .rect
}

impl App {
    pub(super) fn terminal_bar_ui(&mut self, ctx: &egui::Context) {
        let hidden = self.show_settings || self.remote_open() || self.draft_key().is_none() || ctx.memory(|m| m.top_modal_layer().is_some());
        let (now, mut added, mut button) = (ctx.cumulative_frame_nr(), None, None);
        for terminal in self.drawer_shells.picking().chain(self.shells.picking()) {
            let Some(picked) = terminal.picked.as_mut().filter(|picked| picked.frame == now && !hidden) else {
                terminal.picked = None;
                continue;
            };
            let Some(anchor) = picked.anchor else {
                picked.bar = None;
                continue;
            };
            let mut clicked = false;
            picked.bar = Some(floating_bar(ctx, "terminal-bar", anchor, picked.pane, 44.0, picked.opened, |ui| {
                let add = ui.add(
                    egui::Button::new((ico(icon::CHAT_CIRCLE).size(13.0).color(p().muted), RichText::new("Add to message").font(medium(12.5)).color(p().text)))
                        .frame_when_inactive(false)
                        .min_size(egui::vec2(0.0, 26.0)),
                );
                add.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Add to message"));
                button = Some(add.rect);
                clicked = add.clicked();
            }));
            if clicked {
                added = Some((std::mem::take(&mut picked.text), picked.clipped));
                terminal.unpick();
            }
        }
        if let Some(rect) = button {
            self.hot.insert("terminal-add", rect);
        }
        if let Some((text, clipped)) = added {
            self.add_terminal_text(ctx, &text, clipped);
        }
    }

    fn add_terminal_text(&mut self, ctx: &egui::Context, text: &str, clipped: bool) {
        self.sync_draft();
        let count = text.lines().count();
        let lines = if count == 1 { "1 line".to_string() } else { format!("{} lines", spend::grouped(count as u64)) };
        let label = format!("Terminal · {}{lines}", if clipped { "last " } else { "" });
        let full = text.lines().map(|line| format!("> {line}")).collect::<Vec<_>>().join("\n");
        if self.side_box_last(ctx) {
            self.add_to_side_chat(ctx, &label, full);
        } else {
            let edit_id = composer::draft_id().with(self.draft_key().unwrap_or_default());
            let at = self.cursor(ctx, edit_id);
            let at = composer::place_chip(&mut self.draft, &mut self.pastes, at, &label, full);
            composer::cursor_to(ctx, edit_id, at);
            self.focus_composer = true;
            if self.question_waits() {
                self.toast_as(Tone::Good, "Added to your message");
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn question_waits(&self) -> bool {
        let st = self.core.lock();
        let Some(t) = self.thread.as_deref().and_then(|id| st.thread(id)) else { return false };
        let asks = |t: &Thread| t.status == Status::WaitingApproval && composer::pending_question(t).is_some();
        asks(t) || composer::pending_approval(t).is_none() && st.asking_worker(&t.id).is_some_and(asks)
    }

    pub(super) fn dismiss_selection_bar(&mut self, ctx: &egui::Context) -> bool {
        if self.selection_bar.take().is_some() {
            clear_selection(ctx);
            return true;
        }
        false
    }

    pub(super) fn selection_bar_ui(&mut self, ctx: &egui::Context) {
        if let Some((probe, text)) = take_captured(ctx)
            && self.chat_open(&probe.thread)
        {
            self.selection_bar = Some(SelectionBar::new(probe, text));
        }
        if self.show_settings || self.page_open() {
            self.selection_bar = None;
            return;
        }
        if self.selection_bar.as_ref().is_some_and(|bar| !self.chat_open(&bar.thread)) {
            self.selection_bar = None;
            return;
        }
        let Some(bar) = self.selection_bar.as_mut() else { return };
        let on_left = self.thread.as_deref() == Some(bar.thread.as_str());
        let (pressed, released, pointer_pos) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released(), i.pointer.interact_pos()));
        if pressed {
            let inside = pointer_pos.is_some_and(|pos| bar.rect.is_some_and(|r| r.contains(pos)));
            if inside {
                bar.pressing = true;
            } else {
                self.selection_bar = None;
                return;
            }
        }
        if !bar.pressing && !has_selection(ctx) {
            self.selection_bar = None;
            return;
        }
        let can_side_chat = on_left && self.core.lock().thread(&bar.thread).is_some_and(|t| !t.project.is_empty());
        let viewport = ctx.content_rect();
        let text = bar.text.clone();
        let mut action = None;
        let mut cite_rect = None;
        let mut side_rect = None;
        let rect = floating_bar(ctx, "selection-bar", bar.anchor, viewport.shrink(8.0), 84.0, bar.opened, |ui| {
            let cite = ui.add(
                egui::Button::new((ico(icon::QUOTES).size(13.0).color(p().muted), RichText::new("Cite").font(medium(12.5)).color(p().text)))
                    .frame_when_inactive(false)
                    .min_size(egui::vec2(0.0, 26.0)),
            );
            cite.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Cite"));
            cite_rect = Some(cite.rect);
            if cite.clicked() {
                action = Some(SelectionAction::Cite(text.clone()));
            }
            if can_side_chat {
                let (sep, _) = ui.allocate_exact_size(egui::vec2(1.0, 16.0), Sense::hover());
                ui.painter().vline(sep.center().x, sep.y_range(), Stroke::new(1.0, p().line));
                let side = ui.add(
                    egui::Button::new((
                        ico(icon::CHAT_CIRCLE_TEXT).size(13.0).color(p().muted),
                        RichText::new("Ask in side chat").font(medium(12.5)).color(p().text),
                    ))
                    .frame_when_inactive(false)
                    .min_size(egui::vec2(0.0, 26.0)),
                );
                side.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Ask in side chat"));
                side_rect = Some(side.rect);
                if side.clicked() {
                    action = Some(SelectionAction::SideChat(text.clone()));
                }
            }
        });
        if let Some(r) = cite_rect {
            self.hot.insert("selection-cite", r);
        }
        if let Some(r) = side_rect {
            self.hot.insert("selection-side-chat", r);
        }
        bar.rect = Some(rect);
        if released {
            bar.pressing = false;
        }
        if let Some(action) = action {
            self.selection_bar = None;
            clear_selection(ctx);
            match action {
                SelectionAction::Cite(text) if on_left => self.quote(ctx, &text),
                SelectionAction::Cite(text) => self.with_beside(|app| app.quote(ctx, &text)),
                SelectionAction::SideChat(text) => self.ask_in_side_chat(ctx, &text),
            }
        }
    }
}

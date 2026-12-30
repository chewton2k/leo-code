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

impl App {
    pub(super) fn dismiss_selection_bar(&mut self, ctx: &egui::Context) -> bool {
        if self.selection_bar.take().is_some() {
            clear_selection(ctx);
            return true;
        }
        false
    }

    pub(super) fn selection_bar_ui(&mut self, ctx: &egui::Context) {
        if let Some((probe, text)) = take_captured(ctx)
            && self.thread.as_deref() == Some(probe.thread.as_str())
        {
            self.selection_bar = Some(SelectionBar::new(probe, text));
        }
        if self.show_settings || self.page_open() {
            self.selection_bar = None;
            return;
        }
        let Some(bar) = self.selection_bar.as_mut() else { return };
        if self.thread.as_deref() != Some(bar.thread.as_str()) {
            self.selection_bar = None;
            return;
        }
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
        let can_side_chat = self.core.lock().thread(&bar.thread).is_some_and(|t| !t.project.is_empty());
        let viewport = ctx.content_rect();
        let progress = reveal(ctx, bar.opened, BASE);
        let below = bar.anchor.top() < viewport.top() + 92.0;
        let base_y = if below { bar.anchor.bottom() + 8.0 } else { bar.anchor.top() - 8.0 };
        let offset_y = if below { (1.0 - progress) * -6.0 } else { (1.0 - progress) * 6.0 };
        let pos = egui::pos2(bar.anchor.center().x, base_y + offset_y);
        let pivot = if below { egui::Align2::CENTER_TOP } else { egui::Align2::CENTER_BOTTOM };
        let text = bar.text.clone();
        let mut action = None;
        let mut cite_rect = None;
        let mut side_rect = None;
        let resp = egui::Area::new(egui::Id::new("selection-bar"))
            .order(egui::Order::Foreground)
            .pivot(pivot)
            .fixed_pos(pos)
            .constrain_to(viewport.shrink(8.0))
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
                    });
            });
        if let Some(r) = cite_rect {
            self.hot.insert("selection-cite", r);
        }
        if let Some(r) = side_rect {
            self.hot.insert("selection-side-chat", r);
        }
        bar.rect = Some(resp.response.rect);
        if released {
            bar.pressing = false;
        }
        if let Some(action) = action {
            self.selection_bar = None;
            clear_selection(ctx);
            match action {
                SelectionAction::Cite(text) => self.quote(ctx, &text),
                SelectionAction::SideChat(text) => self.ask_in_side_chat(ctx, &text),
            }
        }
    }
}

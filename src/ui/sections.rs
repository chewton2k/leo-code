use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Section {
    Workspace,
    Git,
    Agent,
    Resources,
}

const ALL: [Section; 4] = [Section::Git, Section::Agent, Section::Workspace, Section::Resources];

impl Section {
    fn key(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Git => "git",
            Self::Agent => "agent",
            Self::Resources => "resources",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Workspace => "Workspace",
            Self::Git => "Git",
            Self::Agent => "Agent",
            Self::Resources => "Resources",
        }
    }
}

fn ordered(saved: &[String]) -> Vec<Section> {
    let mut order = Vec::new();
    for section in saved.iter().filter_map(|key| ALL.into_iter().find(|section| section.key() == key)).chain(ALL) {
        if !order.contains(&section) {
            order.push(section);
        }
    }
    order
}

fn moved(order: &mut Vec<Section>, section: Section, to: usize) -> bool {
    let Some(from) = order.iter().position(|other| *other == section) else { return false };
    let to = to.min(order.len() - 1);
    if from == to {
        return false;
    }
    order.remove(from);
    order.insert(to, section);
    true
}

fn drop_place(order: &[Section], centres: &[(Section, f32)], dragged: Section, card: egui::Rangef) -> Option<usize> {
    let from = order.iter().position(|other| *other == dragged)?;
    let passed = centres.iter().filter_map(|&(section, centre)| {
        let at = order.iter().position(|other| *other == section)?;
        ((at < from && card.min < centre) || (at > from && card.max > centre)).then_some(at)
    });
    passed.max_by_key(|at| at.abs_diff(from))
}

impl App {
    pub(super) fn panel_sections(&mut self, ui: &mut Ui) {
        Frame::new()
            .fill(p().raised)
            .stroke(Stroke::new(1.0, p().line))
            .shadow(lift())
            .corner_radius(14)
            .inner_margin(Margin::symmetric(6, 8))
            .show(ui, |ui| self.overview_rows(ui));
    }

    fn overview_rows(&mut self, ui: &mut Ui) {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 3.0;
        let mut order = self.side.order.clone().unwrap_or_else(|| ordered(&self.core.lock().settings.panel_order));
        let mut centres = Vec::new();
        let (mut dragged, mut released, mut step) = (None, false, None);
        let origin = ui.cursor().top();
        let grab_id = egui::Id::new("panel-section-grab");
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let mut floating = None;
        // Sections glide within one thread; opening another puts them straight in their places.
        let thread = self.focused.as_ref().map(|(_, t)| t.id.clone());
        for section in order.clone() {
            let no_project = self.focused.as_ref().is_some_and(|(_, t)| t.project.is_empty());
            if section == Section::Agent && self.focused.is_none() || section == Section::Git && (no_project || self.side.dir.is_none()) {
                continue;
            }
            let id = egui::Id::new(("panel-section", section.key()));
            let lifted = ui.ctx().is_being_dragged(id);
            let mut grip = egui::Rect::NOTHING;
            if matches!(section, Section::Workspace) && !centres.is_empty() {
                ui.separator();
            }
            let slot = ui.cursor().top() - origin;
            let held = pointer.filter(|_| lifted).map(|at| at.y - origin - ui.data(|d| d.get_temp::<f32>(grab_id)).unwrap_or_default());
            let glide = if held.is_some() { 0.0 } else { ui.style().animation_time };
            let shown = ui.ctx().animate_value_with_time(id.with(("top", &thread)), held.unwrap_or(slot), glide);
            let layer = if lifted { egui::LayerId::new(egui::Order::Tooltip, id.with("layer")) } else { ui.layer_id() };
            let offset = egui::emath::TSTransform::from_translation(egui::vec2(0.0, shown - slot));
            let mut body = |ui: &mut Ui| {
                let mut frame = Frame::new().inner_margin(Margin { left: 20, right: 4, top: 2, bottom: 2 });
                if lifted {
                    frame = frame.fill(p().raised).corner_radius(8).shadow(pop());
                }
                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(24.0);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    grip = egui::Rect::from_min_size(ui.cursor().min - egui::vec2(20.0, 0.0), egui::vec2(20.0, 24.0));
                    match section {
                        Section::Workspace => self.folder_rows(ui),
                        Section::Git => self.git_rows(ui),
                        Section::Agent => self.agent_rows(ui),
                        Section::Resources => self.resource_rows(ui),
                    }
                })
                .response
                .rect
            };
            let rect = if lifted {
                let response = ui.scope_builder(egui::UiBuilder::new().layer_id(layer), &mut body);
                ui.ctx().transform_layer_shapes(layer, offset);
                response.inner
            } else {
                ui.with_visual_transform(offset, &mut body).inner
            };
            if lifted {
                floating = Some(egui::Rangef::new(origin + shown, origin + shown + rect.height()));
            }
            let handle = ui.interact(grip, id, Sense::click_and_drag()).on_hover_and_drag_cursor(egui::CursorIcon::Grab);
            let title = section.title();
            handle.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Move the {title} section")));
            if ui.rect_contains_pointer(rect) || lifted || handle.has_focus() {
                let ink = if handle.hovered() || lifted || handle.has_focus() { p().text } else { p().muted };
                ui.painter().text(grip.center(), egui::Align2::CENTER_CENTER, icon::DOTS_SIX_VERTICAL, icon_font(17.0), ink);
            }
            if handle.has_focus() {
                ui.painter().rect_stroke(grip, 5, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
            }
            if handle.drag_started()
                && let Some(at) = pointer
            {
                ui.data_mut(|d| d.insert_temp(grab_id, at.y - rect.top()));
            }
            if handle.dragged() {
                dragged = Some(section);
            }
            released |= handle.drag_stopped();
            if handle.has_focus() {
                ui.memory_mut(|memory| memory.set_focus_lock_filter(id, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
                let by = ui.input(|i| i32::from(i.key_pressed(Key::ArrowDown)) - i32::from(i.key_pressed(Key::ArrowUp)));
                if by != 0 {
                    step = Some((section, by));
                }
            }
            centres.push((section, rect.center().y));
        }
        if let Some(section) = dragged {
            let place = floating.and_then(|card| drop_place(&order, &centres, section, card));
            if place.is_some_and(|to| moved(&mut order, section, to)) {
                ui.ctx().request_repaint();
            }
            self.side.order = Some(order.clone());
        }
        if let Some((section, by)) = step
            && let Some(from) = order.iter().position(|other| *other == section)
            && moved(&mut order, section, from.saturating_add_signed(by as isize))
        {
            released = true;
            ui.ctx().request_repaint();
        }
        if released {
            self.side.order = None;
            let keys: Vec<String> = order.iter().map(|section| section.key().to_string()).collect();
            self.core.update(|st| st.settings.panel_order = keys);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Section::*;
    use super::*;

    #[test]
    fn a_saved_order_survives_unknown_and_missing_names() {
        let saved = ["git", "gone", "git", "resources"].map(String::from);
        assert_eq!(ordered(&saved), [Git, Resources, Agent, Workspace]);
        assert_eq!(ordered(&[]), ALL);
    }

    #[test]
    fn a_dragged_section_follows_the_pointer_and_is_saved_where_it_lands() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 900.0)));
            let input = egui::RawInput { screen_rect: screen, time: Some(time), events, ..Default::default() };
            let _ = ctx.run_ui(input, |ui| app.panel_sections(ui));
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        let grip = ctx.read_response(egui::Id::new(("panel-section", "workspace"))).unwrap().rect.center();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut app, vec![egui::Event::PointerMoved(grip), button(grip, true)]);
        let far = grip + egui::vec2(0.0, 700.0);
        for step in 1..=10 {
            frame(&mut app, vec![egui::Event::PointerMoved(grip.lerp(far, step as f32 / 10.0))]);
        }
        assert_eq!(app.side.order.as_ref().and_then(|order| order.last()), Some(&Workspace));
        assert!(app.core.lock().settings.panel_order.is_empty());
        frame(&mut app, vec![button(far, false)]);
        frame(&mut app, vec![]);
        assert!(app.side.order.is_none());
        assert_eq!(app.core.lock().settings.panel_order.last().map(String::as_str), Some("workspace"));
    }

    #[test]
    fn dragging_past_a_sections_middle_takes_its_place() {
        let mut order = vec![Workspace, Git, Agent, Resources];
        let centres = [(Workspace, 100.0), (Git, 300.0), (Resources, 500.0)];
        let card = |top: f32| egui::Rangef::new(top, top + 150.0);
        assert_eq!(drop_place(&order, &centres, Workspace, card(140.0)), None);
        assert_eq!(drop_place(&order, &centres, Workspace, card(360.0)), Some(3));
        assert_eq!(drop_place(&order, &centres, Resources, card(90.0)), Some(0));
        assert!(moved(&mut order, Workspace, 1));
        assert_eq!(order, [Git, Workspace, Agent, Resources]);
        assert!(!moved(&mut order, Resources, 9));
    }
}

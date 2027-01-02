use super::*;
use super::overview::Part;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Section {
    Workspace,
    Git,
    Agent,
    Resources,
    Task,
}

const ALL: [Section; 5] = [Section::Workspace, Section::Git, Section::Agent, Section::Resources, Section::Task];

impl Section {
    fn key(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Git => "git",
            Self::Agent => "agent",
            Self::Resources => "resources",
            Self::Task => "task",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Workspace => "Workspace",
            Self::Git => "Git",
            Self::Agent => "Agent",
            Self::Resources => "Resources",
            Self::Task => "This task",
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
    fn agent_heading(&self) -> Option<(crate::state::Provider, String)> {
        let thread = &self.focused.as_ref()?.1;
        Some((thread.provider, model_label(&self.core.lock(), &thread.model)))
    }

    fn section_shown(&self, section: Section) -> bool {
        let parts: &[Part] = match section {
            Section::Workspace => &[Part::Folder, Part::Terminal, Part::Servers, Part::Schedules],
            Section::Git => &[Part::Branch, Part::Changes],
            Section::Agent => &[Part::Agent, Part::Limits, Part::SideChats, Part::Cost],
            Section::Resources => &[Part::Machine],
            Section::Task => &[Part::Task],
        };
        parts.iter().any(|part| self.shows(*part))
    }

    pub(super) fn panel_sections(&mut self, ui: &mut Ui, flat: bool) {
        let mut order = self.side.order.clone().unwrap_or_else(|| ordered(&self.core.lock().settings.panel_order));
        let mut centres = Vec::new();
        let (mut dragged, mut released, mut step) = (None, false, None);
        let origin = ui.cursor().top();
        let grab_id = egui::Id::new("panel-section-grab");
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let mut floating = None;
        let sheet = ui.painter().add(egui::Shape::Noop);
        let top = ui.cursor().min;
        self.overview_heading(ui);
        let mut covered = egui::Rect::from_min_max(top, egui::pos2(ui.max_rect().right(), ui.cursor().top()));
        // Sections glide within one thread; opening another puts them straight in their places.
        let (now, moved_at) = (ui.input(|i| i.time), egui::Id::new("panel-section-moved"));
        let gliding = self.side.order.is_some() || ui.data(|d| d.get_temp::<f64>(moved_at)).is_some_and(|at| now - at < f64::from(ui.style().animation_time) + 0.1);
        let thread = self.focused.as_ref().map(|(_, t)| t.id.clone());
        let task = self.task_steps();
        let several = self.picks_repo();
        for section in order.clone() {
            let no_project = self.focused.as_ref().is_some_and(|(_, t)| t.project.is_empty());
            if section == Section::Agent && self.focused.is_none()
                || section == Section::Workspace && self.focused.is_none() && self.project.as_deref() == Some("")
                || section == Section::Git && (no_project || self.side.dir.is_none())
                || section == Section::Task && task.is_empty()
                || !self.section_shown(section)
            {
                continue;
            }
            let id = egui::Id::new(("panel-section", section.key()));
            let lifted = ui.ctx().is_being_dragged(id);
            let mut grip = egui::Rect::NOTHING;
            let slot = ui.cursor().top() - origin;
            let held = pointer.filter(|_| lifted).map(|at| at.y - origin - ui.data(|d| d.get_temp::<f32>(grab_id)).unwrap_or_default());
            let glide = if held.is_some() || !gliding { 0.0 } else { ui.style().animation_time };
            let target = held.unwrap_or(slot);
            let eased = ui.ctx().animate_value_with_time(id.with(("top", &thread)), target, glide);
            let shown = if glide > 0.0 { eased } else { target };
            let layer = if lifted { egui::LayerId::new(egui::Order::Tooltip, id.with("layer")) } else { ui.layer_id() };
            let offset = egui::emath::TSTransform::from_translation(egui::vec2(0.0, shown - slot));
            let card = Frame::new().stroke(Stroke::new(1.0, Color32::TRANSPARENT)).corner_radius(14).inner_margin(Margin::symmetric(6, 4));
            let card = if lifted { card.fill(p().raised).stroke(Stroke::new(1.0, p().link)).shadow(pop()) } else { card };
            let mut body = |ui: &mut Ui| card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = if flat { 6.0 } else { 1.0 };
                    let titled = matches!(section, Section::Git | Section::Agent | Section::Task);
                    let (header, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), if titled { 18.0 } else { 0.0 }), Sense::hover());
                    let start = header.left_center() + egui::vec2(8.0, 0.0);
                    let open = section != Section::Task || !self.core.lock().settings.task_collapsed;
                    if section == Section::Task {
                        let title = ui.painter().text(start, egui::Align2::LEFT_CENTER, section.title(), medium(12.0), p().faint);
                        let turn = disclosure_openness(ui.ctx(), id, open);
                        let caret = egui::Rect::from_center_size(egui::pos2(title.right() + 12.0, header.center().y), egui::Vec2::splat(14.0));
                        disclosure_caret(ui, caret, turn, p().faint, 11.0);
                        let toggle = ui.interact(title.union(caret), id.with("collapse"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        toggle.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::CollapsingHeader, true, section.title()));
                        if toggle.clicked() {
                            self.core.update(|st| st.settings.task_collapsed = open);
                        }
                    } else if section == Section::Git {
                        ui.painter().text(start, egui::Align2::LEFT_CENTER, if several { "Repos" } else { section.title() }, medium(12.0), p().faint);
                    } else if section == Section::Agent && let Some((provider, label)) = self.agent_heading() {
                        ui.put(egui::Rect::from_center_size(start + egui::vec2(7.0, 0.0), egui::Vec2::splat(14.0)), provider_logo(provider, 14.0));
                        let room = (header.width() - 60.0).max(1.0);
                        let galley = egui::WidgetText::from(RichText::new(format!("{} · {label}", provider.spoken())).font(medium(12.0)).color(p().muted))
                            .into_galley(ui, Some(egui::TextWrapMode::Truncate), room, medium(12.0));
                        ui.painter().galley(start + egui::vec2(21.0, -galley.size().y / 2.0), galley, p().muted);
                    }
                    if !lifted && !(flat && centres.is_empty()) {
                        ui.painter().hline(header.x_range().shrink(8.0), header.top() - 8.0, Stroke::new(1.0, p().line));
                    }
                    let (at, tall) = if titled { (header.right_center() - egui::vec2(16.0, 0.0), 18.0) } else { (header.center() - egui::vec2(0.0, 2.0), 10.0) };
                    grip = egui::Rect::from_center_size(at, egui::vec2(24.0, tall));
                    ui.add_space(if titled { 6.0 } else { 0.0 });
                    match section {
                        Section::Workspace => self.folder_rows(ui),
                        Section::Git => self.git_rows(ui),
                        Section::Agent => self.agent_rows(ui),
                        Section::Resources => self.resource_rows(ui),
                        Section::Task => self.task_rows(ui, &task, open),
                    }
                })
                .response
                .rect;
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
                let (glyph, size) = if grip.height() < 14.0 { (icon::DOTS_SIX, 14.0) } else { (icon::DOTS_SIX_VERTICAL, 17.0) };
                ui.painter().text(grip.center(), egui::Align2::CENTER_CENTER, glyph, icon_font(size), ink);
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
            covered = covered.union(rect);
        }
        if let Some(line) = self.setup_line(ui) {
            covered = covered.union(line);
        }
        if covered.is_positive() && !flat {
            ui.painter().set(sheet, egui::Shape::Vec(vec![
                lift().as_shape(covered, 14).into(),
                egui::Shape::rect_filled(covered, 14, p().raised),
                egui::Shape::rect_stroke(covered, 14, Stroke::new(1.0, p().line), egui::StrokeKind::Inside),
            ]));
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
        if dragged.is_some() || released {
            ui.data_mut(|d| d.insert_temp(moved_at, now));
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
        assert_eq!(ordered(&saved), [Git, Resources, Workspace, Agent, Task]);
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
        let time = std::cell::Cell::new(0.0);
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            time.set(time.get() + 0.05);
            let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 900.0)));
            let input = egui::RawInput { screen_rect: screen, time: Some(time.get()), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| app.panel_sections(ui, false));
            out.shapes.iter().find_map(|s| text_top(&s.shape, "Reading machine load…")).unwrap()
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        let grip = ctx.read_response(egui::Id::new(("panel-section", "resources"))).unwrap().rect.center();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut app, vec![egui::Event::PointerMoved(grip), button(grip, true)]);
        let far = grip + egui::vec2(0.0, -200.0);
        for step in 1..=10 {
            frame(&mut app, vec![egui::Event::PointerMoved(grip.lerp(far, step as f32 / 10.0))]);
        }
        assert_eq!(app.side.order.as_ref().map(|order| &order[..2]), Some(&[Resources, Workspace][..]));
        assert!(app.core.lock().settings.panel_order.is_empty());
        time.set(time.get() + 2.0);
        frame(&mut app, vec![button(far, false)]);
        let gliding = frame(&mut app, vec![]);
        let landed = (0..10).map(|_| frame(&mut app, vec![])).last().unwrap();
        assert!((gliding - landed).abs() > 20.0, "{gliding} {landed}");
        assert!(app.side.order.is_none());
        assert_eq!(app.core.lock().settings.panel_order[..2], ["resources", "workspace"]);
    }

    fn text_top(shape: &egui::Shape, words: &str) -> Option<f32> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == words => Some(t.pos.y),
            egui::Shape::Vec(all) => all.iter().find_map(|s| text_top(s, words)),
            _ => None,
        }
    }

    #[test]
    fn a_section_that_appears_pushes_the_next_one_down_at_once() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut time = 0.0;
        let mut load_top = |app: &mut App| {
            time += 0.016;
            let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 900.0)));
            let input = egui::RawInput { screen_rect: screen, time: Some(time), ..Default::default() };
            let out = ctx.run_ui(input, |ui| app.panel_sections(ui, false));
            out.shapes.iter().find_map(|s| text_top(&s.shape, "Reading machine load…")).unwrap()
        };
        load_top(&mut app);
        let before = load_top(&mut app);
        app.side.dir = Some(dir.0.to_string_lossy().into_owned());
        let first = load_top(&mut app);
        let settled = (0..40).map(|_| load_top(&mut app)).last().unwrap();
        assert!(settled > before + 20.0, "{before} {settled}");
        assert_eq!(first, settled);
    }

    #[test]
    fn dragging_past_a_sections_middle_takes_its_place() {
        let mut order = ALL.to_vec();
        let centres = [(Workspace, 100.0), (Git, 300.0), (Resources, 500.0)];
        let card = |top: f32| egui::Rangef::new(top, top + 150.0);
        assert_eq!(drop_place(&order, &centres, Workspace, card(140.0)), None);
        assert_eq!(drop_place(&order, &centres, Workspace, card(360.0)), Some(3));
        assert_eq!(drop_place(&order, &centres, Resources, card(90.0)), Some(0));
        assert!(moved(&mut order, Workspace, 1));
        assert_eq!(order, [Git, Workspace, Agent, Resources, Task]);
        assert!(!moved(&mut order, Task, 9));
    }
}

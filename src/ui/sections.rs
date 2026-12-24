use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Section {
    Workspace,
    Git,
    Agent,
    Resources,
}

const ALL: [Section; 4] = [Section::Workspace, Section::Git, Section::Agent, Section::Resources];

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

fn drop_place(order: &[Section], centres: &[(Section, f32)], dragged: Section, pointer: f32) -> Option<usize> {
    let from = order.iter().position(|other| *other == dragged)?;
    let passed = centres.iter().filter_map(|&(section, centre)| {
        let at = order.iter().position(|other| *other == section)?;
        ((at < from && pointer < centre) || (at > from && pointer > centre)).then_some(at)
    });
    passed.max_by_key(|at| at.abs_diff(from))
}

impl App {
    pub(super) fn panel_sections(&mut self, ui: &mut Ui) {
        let mut order = self.side.order.clone().unwrap_or_else(|| ordered(&self.core.lock().settings.panel_order));
        let mut centres = Vec::new();
        let (mut dragged, mut released, mut step) = (None, false, None);
        for section in order.clone() {
            if section == Section::Agent && self.focused.is_none() {
                continue;
            }
            let id = egui::Id::new(("panel-section", section.key()));
            let lifted = ui.ctx().is_being_dragged(id);
            let mut grip = egui::Rect::NOTHING;
            let edge = if lifted { p().link } else { p().line };
            let rect = Frame::new()
                .fill(p().raised)
                .stroke(Stroke::new(1.0, edge))
                .shadow(lift())
                .corner_radius(14)
                .inner_margin(Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let (header, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 18.0), Sense::hover());
                    ui.painter().text(header.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, section.title(), medium(12.0), p().faint);
                    grip = egui::Rect::from_center_size(header.right_center() - egui::vec2(16.0, 0.0), egui::vec2(24.0, 18.0));
                    match section {
                        Section::Workspace => self.folder_rows(ui),
                        Section::Git => self.git_rows(ui),
                        Section::Agent => self.agent_rows(ui),
                        Section::Resources => self.resource_rows(ui),
                    }
                })
                .response
                .rect;
            let handle = ui.interact(grip, id, Sense::click_and_drag()).on_hover_and_drag_cursor(egui::CursorIcon::Grab);
            let title = section.title();
            handle.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Move the {title} section")));
            if ui.rect_contains_pointer(rect) || lifted || handle.has_focus() {
                let ink = if handle.hovered() || lifted || handle.has_focus() { p().text } else { p().muted };
                ui.painter().text(grip.center(), egui::Align2::CENTER_CENTER, icon::DOTS_SIX_VERTICAL, icon_font(17.0), ink);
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
            let place = ui.input(|i| i.pointer.interact_pos()).and_then(|at| drop_place(&order, &centres, section, at.y));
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
        assert_eq!(ordered(&saved), [Git, Resources, Workspace, Agent]);
        assert_eq!(ordered(&[]), ALL);
    }

    #[test]
    fn dragging_past_a_sections_middle_takes_its_place() {
        let mut order = ALL.to_vec();
        let centres = [(Workspace, 100.0), (Git, 300.0), (Resources, 500.0)];
        assert_eq!(drop_place(&order, &centres, Workspace, 290.0), None);
        assert_eq!(drop_place(&order, &centres, Workspace, 510.0), Some(3));
        assert_eq!(drop_place(&order, &centres, Resources, 90.0), Some(0));
        assert!(moved(&mut order, Workspace, 1));
        assert_eq!(order, [Git, Workspace, Agent, Resources]);
        assert!(!moved(&mut order, Resources, 9));
    }
}

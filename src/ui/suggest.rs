use super::*;

const CAP_NEEDS: f32 = 240.0;

impl App {
    pub(super) fn next_message(&mut self, ui: &Ui, t: &Thread, edit_id: egui::Id, composing: bool) -> Option<String> {
        if !self.core.lock().settings.suggest_next {
            return None;
        }
        if !self.draft.is_empty() || composer::has_images(Some(&t.id)) {
            self.core.hide_suggestion(t);
            return None;
        }
        let text = self.core.suggestion(t).filter(|_| !composing)?;
        let escaping = self.escape_text_edit == Some(edit_id);
        if escaping && self.find.is_none() && !egui::Popup::is_any_open(ui.ctx()) && ui.input_mut(|i| composer::consume_bare(i, Key::Escape)) {
            self.core.hide_suggestion(t);
            ui.memory_mut(|m| m.request_focus(edit_id));
            return None;
        }
        if !ui.memory(|m| m.has_focus(edit_id)) {
            return Some(text);
        }
        let (take, back) = ui.input_mut(|i| (composer::consume_bare(i, Key::Tab), i.consume_key(egui::Modifiers::SHIFT, Key::Tab)));
        if take {
            super::drafts::remember_undo(ui.ctx(), edit_id, "", &text, text.chars().count());
            self.draft = text;
            self.core.hide_suggestion(t);
            return None;
        }
        if back {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::Previous));
        }
        Some(text)
    }
}

pub(super) fn show(ui: &mut Ui, edit_id: egui::Id, edited: &egui::widgets::text_edit::TextEditOutput, text: &str) {
    let response = &edited.response.response;
    let (at, width) = (edited.galley_pos, response.rect.right() - edited.galley_pos.x);
    let cap = width >= CAP_NEEDS;
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), writing(14.0), p().faint);
    job.wrap = egui::text::TextWrapping::truncate_at_width((width - if cap { 48.0 } else { 0.0 }).max(0.0));
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    ui.painter().galley(at, galley, p().faint);
    if cap {
        let spot = egui::Rect::from_min_size(at + egui::vec2(size.x + 9.0, 0.0), egui::vec2(39.0, size.y));
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(spot).layout(Layout::left_to_right(Align::Center)));
        keycap(&mut side, "Tab");
    }
    response.widget_info(|| egui::WidgetInfo::text_edit(true, "", "", format!("Suggested: {text}. Press Tab to use it")));
    if ui.memory(|m| m.has_focus(edit_id)) {
        let keep_tab = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(edit_id, keep_tab));
    }
}

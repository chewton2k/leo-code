use super::*;
use crate::github;
use std::collections::BTreeSet;

pub(super) const HEIGHT: f32 = 32.0;
const PAD: f32 = 10.0;
const GAP: f32 = 7.0;
const ICON: f32 = 15.0;
const CHIP: f32 = 18.0;

pub(super) enum Piece {
    Icon(&'static str, Color32),
    Words(String),
    Project(Box<Project>),
    Agent(Provider),
    Faces(Vec<(String, Option<String>)>),
    Chip(String, Color32),
    Tag(String, Color32),
}

fn laid(ui: &Ui, words: &str, font: egui::FontId, ink: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

pub(super) fn chip(ui: &Ui, left: f32, y: f32, name: &str, ink: Color32, most: f32) -> Option<egui::Rect> {
    let galley = laid(ui, name, medium(11.5), ink, 150.0);
    let rect = egui::Rect::from_min_size(egui::pos2(left, y - CHIP / 2.0), egui::vec2(galley.size().x + 16.0, CHIP));
    if rect.width() > most {
        return None;
    }
    ui.painter().rect_filled(rect, CHIP / 2.0, ink.gamma_multiply(0.17));
    ui.painter().galley(egui::pos2(left + 8.0, y - galley.size().y / 2.0), galley, ink);
    Some(rect)
}

impl Piece {
    fn said(&self) -> Option<String> {
        match self {
            Piece::Icon(..) => None,
            Piece::Words(words) | Piece::Chip(words, _) | Piece::Tag(words, _) => Some(words.clone()),
            Piece::Project(project) => Some(project.name.clone()),
            Piece::Agent(provider) => Some(provider.label().to_owned()),
            Piece::Faces(faces) => Some(faces.iter().map(|(login, _)| login.as_str()).collect::<Vec<_>>().join(", ")),
        }
    }

    fn width(&self, ui: &Ui) -> f32 {
        match self {
            Piece::Icon(..) | Piece::Tag(..) => ICON,
            Piece::Words(words) => laid(ui, words, medium(13.0), p().text, 150.0).size().x,
            Piece::Project(_) | Piece::Agent(_) => 16.0,
            Piece::Faces(faces) => 16.0 + 11.0 * faces.len().saturating_sub(1) as f32,
            Piece::Chip(name, ink) => laid(ui, name, medium(11.5), *ink, 150.0).size().x + 16.0,
        }
    }

    fn paint(&self, app: &mut App, ui: &mut Ui, left: f32, y: f32) {
        let square = |x: f32| egui::Rect::from_min_size(egui::pos2(x, y - 8.0), egui::Vec2::splat(16.0));
        match self {
            Piece::Icon(glyph, ink) => centered_icon(ui, egui::pos2(left + ICON / 2.0, y), glyph, ICON, *ink),
            Piece::Tag(_, ink) => centered_icon(ui, egui::pos2(left + ICON / 2.0, y), icon::TAG, ICON, *ink),
            Piece::Words(words) => {
                let galley = laid(ui, words, medium(13.0), p().text, 150.0);
                ui.painter().galley(egui::pos2(left, y - galley.size().y / 2.0), galley, p().text);
            }
            Piece::Project(project) => {
                app.project_badge(&mut ui.new_child(egui::UiBuilder::new().max_rect(square(left))), project, 16.0, Sense::hover());
            }
            Piece::Agent(provider) => provider_logo(*provider, 16.0).paint_at(ui, square(left)),
            Piece::Faces(faces) => {
                for (at, (login, face)) in faces.iter().enumerate().rev() {
                    let rect = square(left + 11.0 * at as f32);
                    ui.painter().circle_filled(rect.center(), 9.5, p().page);
                    person(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect)), login, face.as_deref(), 16.0);
                }
            }
            Piece::Chip(name, ink) => {
                chip(ui, left, y, name, *ink, f32::INFINITY);
            }
        }
    }
}

fn centered_icon(ui: &Ui, center: egui::Pos2, glyph: &str, size: f32, ink: Color32) {
    let galley = ui.painter().layout_no_wrap(glyph.to_owned(), icon_font(size), ink);
    ui.painter().galley(egui::pos2(center.x - galley.size().x / 2.0, center.y - galley.mesh_bounds.center().y), galley, ink);
}

pub(super) struct Name<'a> {
    pub label: &'a str,
    pub hint: &'a str,
    pub drops: bool,
}

pub(super) fn names(ui: &mut Ui, id: egui::Id, hint: &str, open: bool, mut rows: impl FnMut(&mut Ui, &str)) {
    let mut query: String = if open { String::new() } else { ui.data(|d| d.get_temp(id)).unwrap_or_default() };
    let field = menu_search(ui, &mut query, hint);
    if open {
        field.request_focus();
    }
    menu_scroll(ui, |ui| rows(ui, query.trim().to_lowercase().as_str()));
    ui.data_mut(|d| d.insert_temp(id, query));
}

pub(super) fn flip(set: &mut BTreeSet<String>, value: &str) {
    if !set.remove(value) {
        set.insert(value.to_owned());
    }
}

impl App {
    pub(super) fn filter_button(&mut self, ui: &mut Ui, name: Name, pieces: &[Piece]) -> egui::Response {
        let widths: Vec<f32> = pieces.iter().map(|piece| piece.width(ui)).collect();
        let caret = if name.drops { GAP + 11.0 } else { 0.0 };
        let width = widths.iter().sum::<f32>() + GAP * widths.len().saturating_sub(1) as f32 + caret + 2.0 * PAD;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width.max(HEIGHT), HEIGHT), Sense::click());
        response.widget_info(|| {
            let mut said: Vec<String> = pieces.iter().filter_map(Piece::said).filter(|said| said != name.label).collect();
            said.dedup();
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, response.enabled(), name.label);
            info.current_text_value = (!said.is_empty()).then(|| said.join(" "));
            info
        });
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
        let fill = if open { p().wash } else { row_fill(ui, &response, false) };
        ui.painter().rect_filled(rect, 8, fill);
        let edge = if response.has_focus() { Stroke::new(2.0, p().text) } else { Stroke::new(1.0, p().edge()) };
        ui.painter().rect_stroke(rect, 8, edge, egui::StrokeKind::Inside);
        let y = rect.center().y;
        let mut left = rect.left() + (rect.width() - width) / 2.0 + PAD;
        for (piece, width) in pieces.iter().zip(widths) {
            piece.paint(self, ui, left, y);
            left += width + GAP;
        }
        if name.drops {
            centered_icon(ui, egui::pos2(rect.right() - PAD - 5.5, y), icon::CARET_DOWN, 11.0, p().faint);
        }
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if open { response } else { response.on_hover_text(name.hint) }
    }
}

pub(super) fn words(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(github::one_line(text, 60)).size(13.0).color(p().text)).truncate().selectable(false));
}

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};
use std::sync::Arc;

pub const BG0: Color32 = Color32::from_rgb(0x0f, 0x0f, 0x10);
pub const BG: Color32 = Color32::from_rgb(0x14, 0x14, 0x15);
pub const CARD: Color32 = Color32::from_rgb(0x19, 0x19, 0x1b);
pub const RAISED: Color32 = Color32::from_rgb(0x23, 0x23, 0x25);
pub const T1: Color32 = Color32::from_rgb(0xed, 0xed, 0xed);
/// Reading text in the transcript: brighter than T2, quieter than headings.
pub const BODY: Color32 = Color32::from_rgb(0xd4, 0xd4, 0xd8);
pub const T2: Color32 = Color32::from_rgb(0xa1, 0xa1, 0xa6);
pub const T3: Color32 = Color32::from_rgb(0x85, 0x85, 0x8b);
pub const ACCENT: Color32 = Color32::from_rgb(0xe8, 0xa3, 0x3d);
pub const POS: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x8a);
pub const NEG: Color32 = Color32::from_rgb(0xe5, 0x48, 0x4d);
pub const LINE: Color32 = Color32::from_rgba_premultiplied(19, 19, 19, 20);

pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

pub fn ico(glyph: &str) -> egui::RichText {
    egui::RichText::new(glyph).font(FontId::new(15.0, FontFamily::Name("icons".into())))
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        ("inter", &include_bytes!("../assets/fonts/Inter-Regular.ttf")[..]),
        ("inter-medium", &include_bytes!("../assets/fonts/Inter-Medium.ttf")[..]),
        ("jbmono", &include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")[..]),
    ] {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "inter".into());
    // Icons get their own family: Phosphor maps letters too, and Inter has its own private-use glyphs.
    fonts.font_data.insert("phosphor".into(), Arc::new(egui_phosphor::Variant::Regular.font_data()));
    fonts.families.insert(FontFamily::Name("icons".into()), vec!["phosphor".into()]);
    fonts.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "jbmono".into());
    let mut med = vec!["inter-medium".to_string()];
    med.extend(fonts.families[&FontFamily::Proportional].iter().skip(1).cloned());
    fonts.families.insert(FontFamily::Name("medium".into()), med);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Heading, FontId::new(14.0, FontFamily::Name("medium".into()))),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.interact_size.y = 28.0;
        let v = &mut s.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.extreme_bg_color = BG0;
        v.code_bg_color = RAISED;
        v.faint_bg_color = CARD;
        v.override_text_color = None;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = Color32::from_rgba_unmultiplied(0xe8, 0xa3, 0x3d, 60);
        v.selection.stroke = Stroke::new(1.0, T1);
        v.window_stroke = Stroke::new(1.0, LINE);
        let r = CornerRadius::same(8);
        for w in
            [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open]
        {
            w.corner_radius = r;
            w.bg_stroke = Stroke::new(1.0, LINE);
        }
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, T2);
        v.widgets.noninteractive.bg_fill = BG;
        v.widgets.inactive.bg_fill = RAISED;
        v.widgets.inactive.weak_bg_fill = RAISED;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, T1);
        v.widgets.hovered.bg_fill = Color32::from_rgb(0x2b, 0x2b, 0x2e);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x2b, 0x2b, 0x2e);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0, T1);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(237, 237, 237, 40));
        v.widgets.active.bg_fill = Color32::from_rgb(0x30, 0x30, 0x33);
        v.widgets.active.weak_bg_fill = Color32::from_rgb(0x30, 0x30, 0x33);
        v.widgets.active.fg_stroke = Stroke::new(1.0, T1);
        // focus ring: 2px off-white, per validator
        v.widgets.active.bg_stroke = Stroke::new(2.0, T1);
        v.text_cursor.stroke = Stroke::new(2.0, T1);
    });
}

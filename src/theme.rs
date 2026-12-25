//! leo's look, shared with leo notes: warm paper-dark, paper-light or night grounds, ink as the
//! accent, a signature blue for "an agent is doing this right now", and vivid colours for git state.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke, TextStyle};
use eframe::egui::epaint::text::VariationCoords;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

pub const TILES: [Color32; 6] = [
    Color32::from_rgb(0x3b, 0x6f, 0xd8),
    Color32::from_rgb(0x2e, 0x8b, 0x57),
    Color32::from_rgb(0x8a, 0x55, 0xc9),
    Color32::from_rgb(0xc2, 0x55, 0x6b),
    Color32::from_rgb(0xb8, 0x72, 0x1d),
    Color32::from_rgb(0x1f, 0x86, 0x8c),
];

pub struct Palette {
    /// Window ground: sidebar, panels, drawers.
    pub ground: Color32,
    /// The main page behind the transcript.
    pub page: Color32,
    /// Lifted things: cards, composer, menus.
    pub raised: Color32,
    /// Hover and selected-row fill, user messages.
    pub tint: Color32,
    /// Hover wash for rows and menu items.
    pub wash: Color32,
    pub code_bg: Color32,
    pub terminal_bg: Color32,
    /// Ink: body text and the accent.
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub line: Color32,
    /// "An agent is acting right now." Never decoration.
    pub agent: Color32,
    pub accent: Color32,
    pub prompt: Color32,
    pub good: Color32,
    pub bad: Color32,
    pub danger: Color32,
    pub link: Color32,
    pub merged: Color32,
    pub warn: Color32,
    pub orange: Color32,
    pub shadow: Color32,
    dark: bool,
    pub sky: Color32,
}

const NIGHT: Palette = Palette {
    sky: Color32::from_rgb(176, 192, 228),
    ground: Color32::from_rgb(0x08, 0x09, 0x0d),
    page: Color32::from_rgb(0x0b, 0x0c, 0x11),
    raised: Color32::from_rgb(0x17, 0x1a, 0x23),
    tint: Color32::from_rgb(0x1e, 0x21, 0x2b),
    wash: Color32::from_rgba_unmultiplied_const(238, 240, 246, 17),
    code_bg: Color32::from_rgb(0x14, 0x17, 0x20),
    terminal_bg: Color32::from_rgb(0x08, 0x09, 0x0d),
    text: Color32::from_rgb(0xee, 0xf0, 0xf6),
    muted: Color32::from_rgb(0xb7, 0xbc, 0xcb),
    faint: Color32::from_rgb(0x99, 0x9f, 0xb0),
    line: Color32::from_rgb(0x25, 0x29, 0x36),
    agent: Color32::from_rgb(0x79, 0xc0, 0xff),
    accent: Color32::from_rgb(0xe6, 0xe8, 0xf0),
    prompt: Color32::from_rgb(0x1e, 0x21, 0x2b),
    good: Color32::from_rgb(0x3f, 0xb9, 0x50),
    bad: Color32::from_rgb(0xf8, 0x51, 0x49),
    danger: Color32::from_rgb(0xff, 0x6b, 0x61),
    link: Color32::from_rgb(0x58, 0xa6, 0xff),
    merged: Color32::from_rgb(0xb0, 0x83, 0xff),
    warn: Color32::from_rgb(0xe3, 0xb3, 0x41),
    orange: Color32::from_rgb(0xf0, 0x88, 0x3e),
    shadow: Color32::from_black_alpha(150),
    dark: true,
};

const LIGHT: Palette = Palette {
    sky: Color32::from_rgb(79, 63, 27),
    ground: Color32::from_rgb(0xf0, 0xee, 0xe8),
    page: Color32::from_rgb(0xfa, 0xf9, 0xf6),
    raised: Color32::from_rgb(0xff, 0xff, 0xff),
    tint: Color32::from_rgb(0xec, 0xe9, 0xe2),
    wash: Color32::from_rgba_unmultiplied_const(28, 28, 26, 13),
    code_bg: Color32::from_rgb(0xf1, 0xef, 0xea),
    terminal_bg: Color32::from_rgb(0xf4, 0xf2, 0xec),
    text: Color32::from_rgb(0x1c, 0x1c, 0x1a),
    muted: Color32::from_rgb(0x4a, 0x49, 0x45),
    faint: Color32::from_rgb(0x5d, 0x5c, 0x57),
    line: Color32::from_rgb(0xdc, 0xd9, 0xd1),
    agent: Color32::from_rgb(0x09, 0x69, 0xda),
    accent: Color32::from_rgb(0x54, 0x47, 0x38),
    prompt: Color32::from_rgb(0xec, 0xe6, 0xdc),
    good: Color32::from_rgb(0x1a, 0x7f, 0x37),
    bad: Color32::from_rgb(0xcf, 0x22, 0x2e),
    danger: Color32::from_rgb(0xbd, 0x2e, 0x27),
    link: Color32::from_rgb(0x09, 0x69, 0xda),
    merged: Color32::from_rgb(0x82, 0x50, 0xdf),
    warn: Color32::from_rgb(0x9a, 0x67, 0x00),
    orange: Color32::from_rgb(0xbc, 0x4c, 0x00),
    // Warm shadow, rgba(60, 50, 35, .2)
    shadow: Color32::from_rgba_premultiplied(12, 10, 7, 51),
    dark: false,
};

static IS_LIGHT: AtomicBool = AtomicBool::new(false);

pub const TRANSCRIPT_FONTS: [(&str, &str); 3] = [("inter", "Inter"), ("instrument", "Instrument"), ("newsreader", "Newsreader")];
pub const DEFAULT_CHAT_WIDTH: f32 = 760.0;
pub const DEFAULT_TRANSCRIPT_SIZE: f32 = 14.0;
pub const WIDE_CHAT: f32 = 4000.0;

static FONT: AtomicU8 = AtomicU8::new(0);
static SIZE: AtomicU32 = AtomicU32::new(DEFAULT_TRANSCRIPT_SIZE.to_bits());
static CHAT_WIDTH: AtomicU32 = AtomicU32::new(DEFAULT_CHAT_WIDTH.to_bits());

pub fn set_reading(font: &str, size: f32, chat_width: f32) {
    let font = TRANSCRIPT_FONTS.iter().position(|(key, _)| *key == font).unwrap_or(0);
    FONT.store(font as u8, Ordering::Relaxed);
    SIZE.store(size.clamp(12.0, 20.0).to_bits(), Ordering::Relaxed);
    CHAT_WIDTH.store(chat_width.max(480.0).to_bits(), Ordering::Relaxed);
}

pub fn chat_width() -> f32 {
    f32::from_bits(CHAT_WIDTH.load(Ordering::Relaxed))
}

/// The palette for the current appearance.
pub const QR_LIGHT: Color32 = Color32::WHITE;
pub const QR_DARK: Color32 = Color32::BLACK;

pub fn p() -> &'static Palette {
    palette(IS_LIGHT.load(Ordering::Relaxed))
}

pub fn palette(light: bool) -> &'static Palette {
    if light { &LIGHT } else { &NIGHT }
}

impl Palette {
    /// The chosen option on a `tint` track: lighter than the track in both appearances.
    pub fn pill(&self) -> Color32 {
        if self.dark { self.soft() } else { self.raised }
    }

    /// Ink at a low alpha, for pressed and selected fills.
    pub fn soft(&self) -> Color32 {
        let c = self.accent;
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), if self.dark { 33 } else { 27 })
    }
}

/// Rest shadow for cards and the composer: tone and shadow instead of outlines.
pub fn lift() -> Shadow {
    Shadow { offset: [0, 2], blur: 8, spread: 0, color: p().shadow }
}

/// Pop shadow for menus, popovers and toasts.
pub fn pop() -> Shadow {
    Shadow { offset: [0, 12], blur: 32, spread: 0, color: p().shadow }
}

/// Cards, banners and chips share one padding (16 x 12) and one radius (14).
pub fn card(fill: Color32) -> egui::Frame {
    egui::Frame::new().fill(fill).corner_radius(14).inner_margin(egui::Margin::symmetric(16, 12))
}

/// Menu rows: min height 34, padding 10, radius 8. egui resets menu padding, so call this inside the menu.
pub fn menu_rows(ui: &mut egui::Ui) {
    let s = ui.style_mut();
    s.spacing.button_padding = egui::vec2(10.0, 6.0);
    s.spacing.interact_size.y = 34.0;
    for w in [&mut s.visuals.widgets.inactive, &mut s.visuals.widgets.hovered, &mut s.visuals.widgets.active, &mut s.visuals.widgets.open] {
        w.corner_radius = CornerRadius::same(8);
    }
}

pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// What a person writes: their messages and thread titles.
pub fn writing(size: f32) -> FontId {
    prose(size)
}

/// The agents' voice: their replies, like notes from a colleague.
pub fn voice(size: f32) -> FontId {
    prose(size)
}

fn prose(size: f32) -> FontId {
    let scale = f32::from_bits(SIZE.load(Ordering::Relaxed)) / DEFAULT_TRANSCRIPT_SIZE;
    prose_in(TRANSCRIPT_FONTS[usize::from(FONT.load(Ordering::Relaxed))].0, size * scale)
}

pub fn prose_in(font: &str, size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(if font == "inter" { "reading".into() } else { font.into() }))
}

fn reading(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("reading".into()))
}

pub fn read_regular(ui: &mut egui::Ui) {
    for (style, font) in &mut ui.style_mut().text_styles {
        if matches!(style, TextStyle::Small | TextStyle::Body | TextStyle::Button) {
            font.family = reading(font.size).family;
        }
    }
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

/// A provider's own mark, only where it identifies that provider (leo notes' rule).
pub fn provider_logo(provider: crate::state::Provider, size: f32) -> egui::Image<'static> {
    let img = match provider {
        crate::state::Provider::Claude => egui::Image::new(egui::include_image!("../assets/claude.svg")),
        crate::state::Provider::Codex => egui::Image::new(egui::include_image!("../assets/openai.svg")).tint(p().text),
        crate::state::Provider::Agy => egui::Image::new(egui::include_image!("../assets/agy.svg")).tint(p().text),
    };
    img.fit_to_exact_size(egui::vec2(size, size))
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn ico(glyph: &str) -> egui::RichText {
    egui::RichText::new(glyph).font(icon_font(15.0))
}

pub fn prose_code(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("prose-code".into()))
}

fn taller_lines(mut font: Vec<u8>) -> Vec<u8> {
    let read = |font: &[u8], at: usize, len: usize| font.get(at..at + len).map(|bytes| bytes.iter().fold(0usize, |n, &b| n << 8 | usize::from(b)));
    let hhea = (0..read(&font, 4, 2).unwrap_or(0))
        .map(|table| 12 + 16 * table)
        .find(|&record| font.get(record..record + 4) == Some(b"hhea"))
        .and_then(|record| read(&font, record + 8, 4));
    if let Some(hhea) = hhea.filter(|&at| at + 10 <= font.len()) {
        font[hhea + 4..hhea + 6].copy_from_slice(&2196_i16.to_be_bytes());
        font[hhea + 8..hhea + 10].copy_from_slice(&120_i16.to_be_bytes());
    }
    font
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        ("inter", &include_bytes!("../assets/fonts/Inter-Regular.ttf")[..]),
        ("inter-medium", &include_bytes!("../assets/fonts/Inter-Medium.ttf")[..]),
        ("jbmono", &include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")[..]),
        ("leo-agent", &include_bytes!("../assets/fonts/LeoAgent.ttf")[..]),
    ] {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    // Icons get their own family: Phosphor maps letters too, and Inter has its own private-use glyphs.
    fonts.font_data.insert("phosphor".into(), Arc::new(egui_phosphor::Variant::Regular.font_data()));
    // leo-agent redraws Phosphor's robot, so it has to come first.
    fonts.families.insert(FontFamily::Name("icons".into()), vec!["leo-agent".into(), "phosphor".into()]);
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "inter".into());
    fonts.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "jbmono".into());
    let mut prose_code = fonts.families[&FontFamily::Monospace].clone();
    if let Ok(data) = std::fs::read("/System/Library/Fonts/SFNSMono.ttf") {
        for (name, bytes) in [("sf-mono", data.clone()), ("sf-mono-prose", taller_lines(data))] {
            let mut face = FontData::from_owned(bytes);
            face.tweak.coords = VariationCoords::new([(b"wght", 400.0)]);
            fonts.font_data.insert(name.into(), Arc::new(face));
        }
        fonts.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "sf-mono".into());
        prose_code.insert(0, "sf-mono-prose".into());
    }
    fonts.families.insert(FontFamily::Name("prose-code".into()), prose_code);
    if let Ok(data) = std::fs::read("/System/Library/Fonts/Apple Symbols.ttf") {
        fonts.font_data.insert("apple-symbols".into(), Arc::new(FontData::from_owned(data)));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().push("apple-symbols".into());
    }
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().push("phosphor".into());
    fonts.families.insert(FontFamily::Name("reading".into()), fonts.families[&FontFamily::Proportional].clone());
    for (family, bytes) in [
        ("instrument", &include_bytes!("../assets/fonts/InstrumentSans-Regular.ttf")[..]),
        ("newsreader", &include_bytes!("../assets/fonts/Newsreader-Regular.ttf")[..]),
    ] {
        fonts.font_data.insert(family.into(), Arc::new(FontData::from_static(bytes)));
        let mut faces = fonts.families[&FontFamily::Proportional].clone();
        faces.insert(0, family.into());
        fonts.families.insert(FontFamily::Name(family.into()), faces);
    }
    let mut medium = fonts.families[&FontFamily::Proportional].clone();
    medium.insert(0, "inter-medium".into());
    fonts.families.insert(FontFamily::Proportional, medium.clone());
    fonts.families.insert(FontFamily::Name("medium".into()), medium);
    ctx.set_fonts(fonts);
    egui_extras::install_image_loaders(ctx);
    // A thread opens at its end, and each pass there measures rows the last one could only estimate.
    ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(4).unwrap());
    apply(ctx, ctx.system_theme() == Some(egui::Theme::Light));
}

/// Switch palettes when the system appearance changes; cheap to call every frame.
pub fn follow_system(ctx: &egui::Context, choice: &str, reduce_motion: bool) {
    let env = std::env::var("LEO_THEME").ok();
    let light = match env.as_deref().unwrap_or(choice) {
        "light" => true,
        "dark" => false,
        _ => ctx.system_theme() == Some(egui::Theme::Light),
    };
    if light != IS_LIGHT.load(Ordering::Relaxed) {
        apply(ctx, light);
    }
    let duration = if reduce_motion { 0.0 } else { 0.15 };
    if ctx.global_style().animation_time != duration {
        ctx.all_styles_mut(|s| s.animation_time = duration);
    }
}

fn apply(ctx: &egui::Context, light: bool) {
    IS_LIGHT.store(light, Ordering::Relaxed);
    let c = p();
    ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Heading, medium(15.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.interact_size.y = 28.0;
        s.animation_time = 0.15;
        // A selectable label senses clicks for text selection and sits above the row it is drawn in,
        // so clicking a row's text did nothing. The transcript turns selection back on for itself.
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        *v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
        v.interact_cursor = Some(egui::CursorIcon::PointingHand);
        v.panel_fill = c.page;
        v.window_fill = c.raised;
        v.extreme_bg_color = c.ground;
        v.code_bg_color = c.code_bg;
        v.faint_bg_color = c.tint;
        v.hyperlink_color = c.link;
        v.selection.bg_fill = c.soft();
        v.selection.stroke = Stroke::new(1.0, c.text);
        v.window_stroke = Stroke::NONE;
        v.window_shadow = pop();
        v.popup_shadow = pop();
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(10);
        for w in
            [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open]
        {
            w.corner_radius = CornerRadius::same(8);
            w.bg_stroke = Stroke::NONE;
            w.fg_stroke = Stroke::new(1.0, c.text);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, c.muted);
        v.widgets.noninteractive.bg_fill = c.page;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c.line);
        v.widgets.inactive.bg_fill = c.tint;
        v.widgets.inactive.weak_bg_fill = c.tint;
        v.widgets.hovered.bg_fill = c.raised;
        v.widgets.hovered.weak_bg_fill = c.wash;
        v.widgets.active.bg_fill = c.soft();
        v.widgets.active.weak_bg_fill = c.soft();
        v.widgets.active.bg_stroke = Stroke::new(2.0, c.text);
        v.widgets.open.weak_bg_fill = c.raised;
        v.text_cursor.stroke = Stroke::new(2.0, c.text);
        // A blinking caret repaints every 0.5 s, which keeps macOS from reclaiming ~157 MB of GPU memory it frees once the GPU idles.
        v.text_cursor.blink = false;
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn taller_lines_changes_only_the_line_metrics() {
        let font = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf").to_vec();
        let tall = super::taller_lines(font.clone());
        assert_eq!(tall.len(), font.len());
        let changed: Vec<usize> = (0..font.len()).filter(|&i| font[i] != tall[i]).collect();
        assert!(!changed.is_empty() && changed.len() <= 4 && changed[changed.len() - 1] - changed[0] < 6, "{changed:?}");
        assert_eq!(super::taller_lines(b"not a font".to_vec()), b"not a font");
    }
}

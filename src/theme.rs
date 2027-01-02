//! leo's look, shared with leo notes: warm paper-dark, paper-light or night grounds, ink as the
//! accent, a signature blue for "an agent is doing this right now", and vivid colours for git state.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke, TextStyle};
use eframe::egui::epaint::text::VariationCoords;
use egui_phosphor::regular as icon;
use std::sync::{Arc, LazyLock};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

pub const FAST: f32 = 0.12;
pub const BASE: f32 = 0.18;
pub const SLOW: f32 = 0.24;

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
    pub on_accent: Color32,
    pub prompt: Color32,
    pub good: Color32,
    pub bad: Color32,
    pub danger: Color32,
    pub link: Color32,
    pub merged: Color32,
    pub warn: Color32,
    pub orange: Color32,
    pub running: Color32,
    pub shadow: Color32,
    dark: bool,
    pub sky: Color32,
}

const NIGHT: Palette = Palette {
    sky: Color32::from_rgb(0xc4, 0xc4, 0xc4),
    ground: Color32::from_rgb(0x09, 0x09, 0x09),
    page: Color32::from_rgb(0x0e, 0x0e, 0x0e),
    raised: Color32::from_rgb(0x19, 0x19, 0x19),
    tint: Color32::from_rgb(0x23, 0x23, 0x23),
    wash: Color32::from_rgba_unmultiplied_const(240, 240, 240, 17),
    code_bg: Color32::from_rgb(0x16, 0x16, 0x16),
    terminal_bg: Color32::from_rgb(0x09, 0x09, 0x09),
    text: Color32::from_rgb(0xef, 0xef, 0xef),
    muted: Color32::from_rgb(0xbd, 0xbd, 0xbd),
    faint: Color32::from_rgb(0x9e, 0x9e, 0x9e),
    line: Color32::from_rgb(0x2b, 0x2b, 0x2b),
    agent: Color32::from_rgb(0xe8, 0xe8, 0xe8),
    accent: Color32::from_rgb(0xe8, 0xe8, 0xe8),
    on_accent: Color32::from_rgb(0x0e, 0x0e, 0x0e),
    prompt: Color32::from_rgb(0x23, 0x23, 0x23),
    good: Color32::from_rgb(0x3f, 0xb9, 0x50),
    bad: Color32::from_rgb(0xf8, 0x51, 0x49),
    danger: Color32::from_rgb(0xff, 0x6b, 0x61),
    link: Color32::from_rgb(0xdc, 0xdc, 0xdc),
    merged: Color32::from_rgb(0xb0, 0x83, 0xff),
    warn: Color32::from_rgb(0xe3, 0xb3, 0x41),
    orange: Color32::from_rgb(0xf0, 0x88, 0x3e),
    running: Color32::from_rgb(0x58, 0xa6, 0xff),
    shadow: Color32::from_black_alpha(150),
    dark: true,
};

const LIGHT: Palette = Palette {
    sky: Color32::from_rgb(0x45, 0x45, 0x45),
    ground: Color32::from_rgb(0xef, 0xef, 0xef),
    page: Color32::from_rgb(0xfa, 0xfa, 0xfa),
    raised: Color32::from_rgb(0xff, 0xff, 0xff),
    tint: Color32::from_rgb(0xeb, 0xeb, 0xeb),
    wash: Color32::from_rgba_unmultiplied_const(0, 0, 0, 13),
    code_bg: Color32::from_rgb(0xf1, 0xf1, 0xf1),
    terminal_bg: Color32::from_rgb(0xf4, 0xf4, 0xf4),
    text: Color32::from_rgb(0x1b, 0x1b, 0x1b),
    muted: Color32::from_rgb(0x49, 0x49, 0x49),
    faint: Color32::from_rgb(0x5c, 0x5c, 0x5c),
    line: Color32::from_rgb(0xda, 0xda, 0xda),
    agent: Color32::from_rgb(0x26, 0x26, 0x26),
    accent: Color32::from_rgb(0x2e, 0x2e, 0x2e),
    on_accent: Color32::from_rgb(0xfa, 0xfa, 0xfa),
    prompt: Color32::from_rgb(0xe9, 0xe9, 0xe9),
    good: Color32::from_rgb(0x1a, 0x7f, 0x37),
    bad: Color32::from_rgb(0xcf, 0x22, 0x2e),
    danger: Color32::from_rgb(0xbd, 0x2e, 0x27),
    link: Color32::from_rgb(0x26, 0x26, 0x26),
    merged: Color32::from_rgb(0x82, 0x50, 0xdf),
    warn: Color32::from_rgb(0x9a, 0x67, 0x00),
    orange: Color32::from_rgb(0xbc, 0x4c, 0x00),
    running: Color32::from_rgb(0x09, 0x69, 0xda),
    shadow: Color32::from_black_alpha(46),
    dark: false,
};

pub struct Accent {
    pub id: &'static str,
    pub label: &'static str,
    dark: Color32,
    on_dark: Color32,
    light: Color32,
    on_light: Color32,
}

impl Accent {
    pub const fn color(&self, light: bool) -> Color32 {
        if light { self.light } else { self.dark }
    }

    #[cfg(test)]
    pub const fn on_color(&self, light: bool) -> Color32 {
        if light { self.on_light } else { self.on_dark }
    }
}

pub const ACCENTS: [Accent; 6] = [
    Accent {
        id: "default",
        label: "Default",
        dark: Color32::from_rgb(0xe8, 0xe8, 0xe8),
        on_dark: Color32::from_rgb(0x0e, 0x0e, 0x0e),
        light: Color32::from_rgb(0x2e, 0x2e, 0x2e),
        on_light: Color32::from_rgb(0xfa, 0xfa, 0xfa),
    },
    Accent {
        id: "blue",
        label: "Blue",
        dark: Color32::from_rgb(0x93, 0xa8, 0xff),
        on_dark: Color32::from_rgb(0x08, 0x13, 0x1f),
        light: Color32::from_rgb(0x1d, 0x5f, 0xa8),
        on_light: Color32::from_rgb(0xfa, 0xf9, 0xf6),
    },
    Accent {
        id: "green",
        label: "Green",
        dark: Color32::from_rgb(0x7f, 0xd1, 0xa0),
        on_dark: Color32::from_rgb(0x08, 0x17, 0x0f),
        light: Color32::from_rgb(0x1f, 0x6e, 0x43),
        on_light: Color32::from_rgb(0xfa, 0xf9, 0xf6),
    },
    Accent {
        id: "violet",
        label: "Violet",
        dark: Color32::from_rgb(0xb7, 0x9c, 0xff),
        on_dark: Color32::from_rgb(0x14, 0x0d, 0x26),
        light: Color32::from_rgb(0x66, 0x43, 0xb5),
        on_light: Color32::from_rgb(0xfa, 0xf9, 0xf6),
    },
    Accent {
        id: "amber",
        label: "Amber",
        dark: Color32::from_rgb(0xe8, 0xb4, 0x5a),
        on_dark: Color32::from_rgb(0x1d, 0x14, 0x05),
        light: Color32::from_rgb(0x8a, 0x54, 0x00),
        on_light: Color32::from_rgb(0xfa, 0xf9, 0xf6),
    },
    Accent {
        id: "rose",
        label: "Rose",
        dark: Color32::from_rgb(0xf0, 0x9a, 0xb0),
        on_dark: Color32::from_rgb(0x22, 0x0b, 0x12),
        light: Color32::from_rgb(0xa8, 0x38, 0x58),
        on_light: Color32::from_rgb(0xfa, 0xf9, 0xf6),
    },
];

const fn with_accent(mut base: Palette, accent: Color32, on_accent: Color32) -> Palette {
    base.accent = accent;
    base.on_accent = on_accent;
    base
}

const NIGHTS: [Palette; 6] = [
    with_accent(NIGHT, ACCENTS[0].dark, ACCENTS[0].on_dark),
    with_accent(NIGHT, ACCENTS[1].dark, ACCENTS[1].on_dark),
    with_accent(NIGHT, ACCENTS[2].dark, ACCENTS[2].on_dark),
    with_accent(NIGHT, ACCENTS[3].dark, ACCENTS[3].on_dark),
    with_accent(NIGHT, ACCENTS[4].dark, ACCENTS[4].on_dark),
    with_accent(NIGHT, ACCENTS[5].dark, ACCENTS[5].on_dark),
];

const LIGHTS: [Palette; 6] = [
    with_accent(LIGHT, ACCENTS[0].light, ACCENTS[0].on_light),
    with_accent(LIGHT, ACCENTS[1].light, ACCENTS[1].on_light),
    with_accent(LIGHT, ACCENTS[2].light, ACCENTS[2].on_light),
    with_accent(LIGHT, ACCENTS[3].light, ACCENTS[3].on_light),
    with_accent(LIGHT, ACCENTS[4].light, ACCENTS[4].on_light),
    with_accent(LIGHT, ACCENTS[5].light, ACCENTS[5].on_light),
];

pub const CHAT_SIZES: [f32; 9] = [12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 18.0, 20.0, 24.0];
pub const CODE_SIZES: [f32; 10] = [10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 18.0, 20.0, 22.0];
pub const DEFAULT_CODE_SIZE: f32 = 13.0;
pub const INTERFACE_FONTS: [(&str, &str); 4] = [("sf", "SF Pro"), ("inter", "Inter"), ("helvetica", "Helvetica Neue"), ("avenir", "Avenir Next")];
pub const CODE_FONTS: [(&str, &str); 3] = [("sf-mono", "SF Mono"), ("menlo", "Menlo"), ("jbmono", "JetBrains Mono")];

static IS_LIGHT: AtomicBool = AtomicBool::new(false);
static ACCENT: AtomicU8 = AtomicU8::new(0);
static APPLIED_ACCENT: AtomicU8 = AtomicU8::new(0);
static CODE_SIZE: AtomicU32 = AtomicU32::new(DEFAULT_CODE_SIZE.to_bits());
static FONTS: AtomicU8 = AtomicU8::new(0);
static CLOCK_24H: AtomicBool = AtomicBool::new(false);
static DIFF_BLUE: AtomicBool = AtomicBool::new(false);

pub const TRANSCRIPT_FONTS: [(&str, &str); 3] = [("inter", "Same as interface"), ("instrument", "Instrument"), ("newsreader", "Newsreader")];
pub const DEFAULT_CHAT_WIDTH: f32 = 760.0;
pub const DEFAULT_TRANSCRIPT_SIZE: f32 = 14.0;
pub const TRANSCRIPT_SIZES: std::ops::RangeInclusive<f32> = 11.0..=24.0;
pub const WIDE_CHAT: f32 = 4000.0;
pub const CHAT_WIDTHS: [(f32, &str); 4] = [(640.0, "Compact"), (DEFAULT_CHAT_WIDTH, "Comfortable"), (960.0, "Wide"), (WIDE_CHAT, "Full width")];

static FONT: AtomicU8 = AtomicU8::new(0);
static SIZE: AtomicU32 = AtomicU32::new(DEFAULT_TRANSCRIPT_SIZE.to_bits());
static CHAT_WIDTH: AtomicU32 = AtomicU32::new(DEFAULT_CHAT_WIDTH.to_bits());

pub fn reading_key() -> (u8, u8, u32) {
    (FONTS.load(Ordering::Relaxed), FONT.load(Ordering::Relaxed), SIZE.load(Ordering::Relaxed))
}

pub fn accent_id(saved: &str) -> &'static str {
    ACCENTS.iter().find(|a| a.id == saved).unwrap_or(&ACCENTS[0]).id
}

pub fn set_accent(saved: &str) {
    let idx = ACCENTS.iter().position(|a| a.id == saved).unwrap_or(0);
    ACCENT.store(idx as u8, Ordering::Relaxed);
}

pub fn is_light() -> bool {
    IS_LIGHT.load(Ordering::Relaxed)
}

pub fn code_points(saved: &str) -> f32 {
    match saved {
        "small" => 12.0,
        "large" => 15.0,
        _ => saved.parse().ok().filter(|size| CODE_SIZES.contains(size)).unwrap_or(DEFAULT_CODE_SIZE),
    }
}

pub fn set_code_size(saved: &str) {
    CODE_SIZE.store(code_points(saved).to_bits(), Ordering::Relaxed);
}

pub fn code_size(base: f32) -> f32 {
    (base + f32::from_bits(CODE_SIZE.load(Ordering::Relaxed)) - DEFAULT_CODE_SIZE).max(8.0)
}

pub fn set_fonts(ctx: &egui::Context, interface: &str, code: &str) {
    let at = |list: &[(&str, &str)], saved: &str| list.iter().position(|(key, _)| *key == saved).unwrap_or(0);
    let (interface, code) = (at(&INTERFACE_FONTS, interface), at(&CODE_FONTS, code));
    let picked = (interface * CODE_FONTS.len() + code) as u8;
    if FONTS.swap(picked, Ordering::Relaxed) != picked {
        ctx.set_fonts(fonts(INTERFACE_FONTS[interface].0, CODE_FONTS[code].0));
    }
}

pub fn code_mono(base: f32) -> FontId {
    mono(code_size(base))
}

pub fn set_clock_24h(on: bool) {
    CLOCK_24H.store(on, Ordering::Relaxed);
}

pub fn set_diff_blue(on: bool) {
    DIFF_BLUE.store(on, Ordering::Relaxed);
}

pub fn clock_24h() -> bool {
    CLOCK_24H.load(Ordering::Relaxed)
}

pub fn format_time_in(hour: i32, min: i32, upper: bool, is_24h: bool) -> String {
    if is_24h {
        format!("{hour:02}:{min:02}")
    } else {
        let h = if hour % 12 == 0 { 12 } else { hour % 12 };
        let half = match (hour < 12, upper) {
            (true, false) => "am",
            (false, false) => "pm",
            (true, true) => "AM",
            (false, true) => "PM",
        };
        format!("{h}:{min:02} {half}")
    }
}

pub fn format_time(hour: i32, min: i32, upper: bool) -> String {
    format_time_in(hour, min, upper, clock_24h())
}

pub fn set_reading(font: &str, size: f32, chat_width: f32) {
    let font = TRANSCRIPT_FONTS.iter().position(|(key, _)| *key == font).unwrap_or(0);
    FONT.store(font as u8, Ordering::Relaxed);
    SIZE.store(size.clamp(*TRANSCRIPT_SIZES.start(), *TRANSCRIPT_SIZES.end()).to_bits(), Ordering::Relaxed);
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
    let idx = usize::from(ACCENT.load(Ordering::Relaxed)).min(ACCENTS.len() - 1);
    if light { &LIGHTS[idx] } else { &NIGHTS[idx] }
}

impl Palette {
    pub fn change_colors(&self, blue: bool) -> (Color32, Color32) {
        match (blue, self.dark) {
            (false, _) => (self.good, self.bad),
            (true, true) => (self.running, self.orange),
            (true, false) => (Color32::from_rgb(0x05, 0x50, 0xae), Color32::from_rgb(0x95, 0x38, 0x00)),
        }
    }

    pub fn added(&self) -> Color32 {
        self.change_colors(DIFF_BLUE.load(Ordering::Relaxed)).0
    }

    pub fn removed(&self) -> Color32 {
        self.change_colors(DIFF_BLUE.load(Ordering::Relaxed)).1
    }

    /// The chosen option on a `tint` track: lighter than the track in both appearances.
    pub fn knob(&self) -> Color32 {
        Color32::WHITE
    }

    pub fn keyword(&self) -> Color32 {
        if self.dark { ACCENTS[0].dark } else { ACCENTS[0].light }
    }

    /// Ink at a low alpha, for pressed and selected fills.
    pub fn soft(&self) -> Color32 {
        let c = self.accent;
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), if self.dark { 33 } else { 27 })
    }

    pub fn edge(&self) -> Color32 {
        self.line.lerp_to_gamma(self.text, 0.06)
    }

    pub fn selected(&self) -> Color32 {
        if self.dark { self.tint.lerp_to_gamma(self.text, 0.13) } else { self.raised }
    }

    pub fn find_highlight(&self, current: bool) -> (Color32, Stroke) {
        if self.dark {
            (Color32::from_white_alpha(if current { 70 } else { 38 }), if current { Stroke::new(1.0, Color32::from_white_alpha(165)) } else { Stroke::NONE })
        } else {
            (Color32::from_black_alpha(if current { 44 } else { 24 }), if current { Stroke::new(1.0, Color32::from_black_alpha(115)) } else { Stroke::NONE })
        }
    }

    pub fn shimmer(&self) -> Color32 {
        if self.dark {
            self.tint.lerp_to_gamma(self.text, 0.08)
        } else {
            self.tint.lerp_to_gamma(self.raised, 0.65)
        }
    }

    pub fn danger_wash(&self) -> Color32 {
        self.bad.gamma_multiply(0.15)
    }

    pub fn brighten(&self, color: Color32, amount: f32) -> Color32 {
        if amount <= 0.0 {
            return color;
        }
        let lum = 0.2126 * f32::from(color.r()) + 0.7152 * f32::from(color.g()) + 0.0722 * f32::from(color.b());
        if !self.dark && lum > 190.0 {
            color.lerp_to_gamma(self.line, (amount * 0.65).clamp(0.0, 1.0))
        } else {
            let factor = 1.0 + 0.2 * amount.clamp(0.0, 1.0);
            let scale = |v: u8| (f32::from(v) * factor).round().min(255.0) as u8;
            Color32::from_rgba_unmultiplied(scale(color.r()), scale(color.g()), scale(color.b()), color.a())
        }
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

pub const MENU_ROW: f32 = 28.0;

/// Menu rows: height 28, padding 8, radius 6. egui resets menu padding, so call this inside the menu.
pub fn menu_rows(ui: &mut egui::Ui) {
    let s = ui.style_mut();
    s.spacing.button_padding = egui::vec2(8.0, 4.0);
    s.spacing.interact_size.y = MENU_ROW;
    s.spacing.item_spacing.y = 0.0;
    s.spacing.icon_spacing = 9.0;
    s.spacing.scroll.bar_width = 6.0;
    s.spacing.scroll.interact_handle_opacity = 0.6;
    for w in [&mut s.visuals.widgets.inactive, &mut s.visuals.widgets.hovered, &mut s.visuals.widgets.active, &mut s.visuals.widgets.open] {
        w.corner_radius = CornerRadius::same(6);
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
    FontId::new(size, FontFamily::Name(if font == "inter" { "prose".into() } else { font.into() }))
}

pub fn reading(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("reading".into()))
}

pub fn read_regular(ui: &mut egui::Ui) {
    for (style, font) in &mut ui.style_mut().text_styles {
        if matches!(style, TextStyle::Small | TextStyle::Body | TextStyle::Button) {
            font.family = reading(font.size).family;
        }
    }
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

pub const INKS: [(&str, Color32); 6] = [
    ("Blue", Color32::from_rgb(0x2f, 0x7c, 0xf6)),
    ("Red", Color32::from_rgb(0xf0, 0x34, 0x2c)),
    ("Amber", Color32::from_rgb(0xf5, 0xa5, 0x24)),
    ("Green", Color32::from_rgb(0x2f, 0xb4, 0x57)),
    ("White", Color32::WHITE),
    ("Black", Color32::BLACK),
];

pub fn marks(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("marks".into()))
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

/// GitHub's hues, one kept per name, so people are told apart before their name is read.
pub fn author_color(name: &str) -> Color32 {
    let at = name.bytes().fold(0u32, |hash, byte| hash.wrapping_mul(31).wrapping_add(u32::from(byte))) % 8;
    author_hues(is_light())[at as usize]
}

pub fn author_hues(light: bool) -> [Color32; 8] {
    const DARK: [u32; 8] = [0x58a6ff, 0x3fb950, 0xbc8cff, 0xf0883e, 0xf778ba, 0xd29922, 0x39c5cf, 0xff7b72];
    const LIGHT: [u32; 8] = [0x0969da, 0x1a7f37, 0x8250df, 0xbc4c00, 0xbf3989, 0x9a6700, 0x1b7c83, 0xcf222e];
    solid(if light { LIGHT } else { DARK })
}

pub fn chart_hues(light: bool) -> [Color32; 8] {
    const DARK: [u32; 8] = [0x388bfd, 0xdb6d28, 0xa371f7, 0x2ea043, 0xdb61a2, 0xbb8009, 0x1a9ba8, 0xe5534b];
    const LIGHT: [u32; 8] = [0x0969da, 0xbc4c00, 0x8250df, 0x1a7f37, 0xbf3989, 0x9a6700, 0x0087a8, 0xcf222e];
    solid(if light { LIGHT } else { DARK })
}

fn solid(hues: [u32; 8]) -> [Color32; 8] {
    hues.map(|color| {
        let [_, r, g, b] = color.to_be_bytes();
        Color32::from_rgb(r, g, b)
    })
}

pub fn tint_colors(at: u8) -> (Color32, Color32) {
    const DARK: [(u32, u32); 5] = [(0x4a3a1c, 0xf0c56b), (0x4b2430, 0xf29bb0), (0x35295a, 0xb9a5f7), (0x173f46, 0x7fd3df), (0x1f4128, 0x8fd9a0)];
    const LIGHT: [(u32, u32); 5] = [(0xf6e5bd, 0x7a5200), (0xfadbe2, 0x97304c), (0xe4dcfb, 0x5a3fb0), (0xcfecf0, 0x135d69), (0xd5eeda, 0x1f6b33)];
    let (fill, ink) = if p().dark { DARK } else { LIGHT }[usize::from(at) % 5];
    let color = |hex: u32| {
        let [_, r, g, b] = hex.to_be_bytes();
        Color32::from_rgb(r, g, b)
    };
    (color(fill), color(ink))
}

pub fn label_color([r, g, b]: [u8; 3]) -> Color32 {
    readable_ink(Color32::from_rgb(r, g, b), p().dark)
}

fn readable_ink(ink: Color32, dark: bool) -> Color32 {
    let end = if dark { Color32::WHITE } else { Color32::BLACK };
    let reads = |c: &Color32| {
        let bright = 0.299 * f32::from(c.r()) + 0.587 * f32::from(c.g()) + 0.114 * f32::from(c.b());
        if dark { bright >= 150.0 } else { bright <= 105.0 }
    };
    (0..10).map(|step| ink.lerp_to_gamma(end, step as f32 / 10.0)).find(reads).unwrap_or(end)
}

pub fn provider_color(provider: crate::state::Provider) -> Color32 {
    let (dark, light) = match provider {
        crate::state::Provider::Claude => (0xc97355, 0xc96442),
        crate::state::Provider::Codex => (0xa6a6a6, 0x575757),
        crate::state::Provider::Copilot => (0xe6edf3, 0x24292f),
        crate::state::Provider::Agy => (0x8476d8, 0x5b63d3),
    };
    let [_, r, g, b] = u32::to_be_bytes(if p().dark { dark } else { light });
    Color32::from_rgb(r, g, b)
}

/// A provider's own mark, only where it identifies that provider (leo notes' rule).
pub fn provider_logo(provider: crate::state::Provider, size: f32) -> egui::Image<'static> {
    let img = match provider {
        crate::state::Provider::Claude => egui::Image::new(egui::include_image!("../assets/claude.svg")),
        crate::state::Provider::Codex => egui::Image::new(egui::include_image!("../assets/openai.svg")).tint(p().text),
        crate::state::Provider::Copilot => egui::Image::new(egui::include_image!("../assets/copilot.svg")).tint(p().text),
        crate::state::Provider::Agy => egui::Image::new(egui::include_image!("../assets/agy.svg")),
    };
    img.fit_to_exact_size(egui::vec2(size, size))
}

pub fn tracker_logo(source: crate::trackers::Source, size: f32) -> egui::Image<'static> {
    let img = match source {
        crate::trackers::Source::Linear => egui::Image::new(egui::include_image!("../assets/linear.svg")).tint(p().text),
        crate::trackers::Source::Jira => egui::Image::new(egui::include_image!("../assets/jira.svg")),
    };
    img.fit_to_exact_size(egui::vec2(size, size)).alt_text(source.name())
}

const TOOL_LOGOS: [(&str, egui::ImageSource<'static>, bool); 9] = [
    ("linear", egui::include_image!("../assets/linear.svg"), true),
    ("atlassian", egui::include_image!("../assets/jira.svg"), false),
    ("figma", egui::include_image!("../assets/tools/figma.svg"), false),
    ("sentry", egui::include_image!("../assets/tools/sentry.svg"), true),
    ("notion", egui::include_image!("../assets/tools/notion.svg"), true),
    ("context7", egui::include_image!("../assets/tools/context7.svg"), false),
    ("supabase", egui::include_image!("../assets/tools/supabase.svg"), false),
    ("postgres", egui::include_image!("../assets/tools/postgresql.svg"), false),
    ("googledrive", egui::include_image!("../assets/tools/googledrive.svg"), false),
];

const TOOL_GLYPHS: [(&str, &str); 9] = [
    ("github", icon::GITHUB_LOGO),
    ("gitlab", icon::GITLAB_LOGO_SIMPLE),
    ("slack", icon::SLACK_LOGO),
    ("stripe", icon::STRIPE_LOGO),
    ("discord", icon::DISCORD_LOGO),
    ("telegram", icon::TELEGRAM_LOGO),
    ("gmail", icon::ENVELOPE_SIMPLE),
    ("browser", icon::BROWSER),
    ("playwright", icon::BROWSER),
];

pub fn tool_logo(ui: &mut egui::Ui, name: &str, at: &str, size: f32) -> egui::Response {
    let known: String = format!("{name} {at}").chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    if let Some((_, image, tinted)) = TOOL_LOGOS.iter().find(|(word, ..)| known.contains(word)) {
        let image = egui::Image::new(image.clone()).fit_to_exact_size(egui::Vec2::splat(size));
        return ui.add(if *tinted { image.tint(p().text) } else { image });
    }
    let plain = if at.starts_with("http") { icon::GLOBE } else { icon::TERMINAL_WINDOW };
    let (glyph, ink) = TOOL_GLYPHS.iter().find(|(word, _)| known.contains(word)).map_or((plain, p().muted), |(_, glyph)| (*glyph, p().text));
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, icon_font(size), ink);
    response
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

const MONO_PROSE: [(usize, i16); 2] = [(4, 2196), (8, 120)];
const TEXT_PROSE: [(usize, i16); 2] = [(4, 2438), (6, -890)];
const TTC_TEXT: [(usize, i16); 3] = [(4, 967), (6, -211), (8, 0)];
const TTC_PROSE: [(usize, i16); 3] = [(4, 1190), (6, -435), (8, 0)];

const WORLD_FONTS: [(&str, &str, f32); 2] = [
    ("hiragino", "/System/Library/Fonts/Hiragino Sans GB.ttc", 0.25),
    ("arial-unicode", "/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0.0),
];

fn mapped(path: &'static str, metrics: &'static [(usize, i16)]) -> Option<&'static [u8]> {
    type Maps = std::collections::HashMap<(&'static str, &'static [(usize, i16)]), &'static [u8]>;
    static MAPS: LazyLock<std::sync::Mutex<Maps>> = LazyLock::new(Default::default);
    let mut maps = MAPS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(data) = maps.get(&(path, metrics)) {
        return Some(data);
    }
    let file = std::fs::File::open(path).ok()?;
    let mut data = unsafe { memmap2::MmapOptions::new().map_copy(&file) }.ok()?;
    line_metrics(&mut data, metrics);
    let data: &[u8] = Box::leak(Box::new(data));
    maps.insert((path, metrics), data);
    Some(data)
}

fn line_metrics(font: &mut [u8], fields: &[(usize, i16)]) {
    write_table(font, b"hhea", fields);
}

fn write_table(font: &mut [u8], name: &[u8; 4], fields: &[(usize, i16)]) {
    let read = |font: &[u8], at: usize, len: usize| font.get(at..at + len).map(|bytes| bytes.iter().fold(0usize, |n, &b| n << 8 | usize::from(b)));
    let faces: Vec<usize> = if font.starts_with(b"ttcf") {
        (0..read(font, 8, 4).unwrap_or(0).min(64)).filter_map(|face| read(font, 12 + 4 * face, 4)).collect()
    } else {
        vec![0]
    };
    for face in faces {
        let table = (0..read(font, face + 4, 2).unwrap_or(0))
            .map(|table| face + 12 + 16 * table)
            .find(|&record| font.get(record..record + 4) == Some(name))
            .and_then(|record| read(font, record + 8, 4));
        for &(at, value) in fields {
            if let Some(field) = table.and_then(|table| font.get_mut(table + at..table + at + 2)) {
                field.copy_from_slice(&value.to_be_bytes());
            }
        }
    }
}

pub const PULL_CLOSED: &str = "\u{f8a1}";
pub const PULL_DRAFT: &str = "\u{f8a2}";

pub const INTER: [&[u8]; 2] = [include_bytes!("../assets/fonts/Inter-Regular.ttf"), include_bytes!("../assets/fonts/Inter-Medium.ttf")];

fn interface_faces(interface: &str) -> Option<[FontData; 4]> {
    let collection = |path, indexes: [u32; 4]| {
        let (even, tall) = (mapped(path, &TTC_TEXT)?, mapped(path, &TTC_PROSE)?);
        Some([(even, indexes[0]), (even, indexes[1]), (even, indexes[2]), (tall, indexes[3])].map(|(bytes, index)| FontData { index, ..FontData::from_static(bytes) }))
    };
    let picked = match interface {
        "inter" => {
            static TALL: LazyLock<Vec<u8>> = LazyLock::new(|| {
                let mut tall = INTER[0].to_vec();
                write_table(&mut tall, b"OS/2", &TEXT_PROSE.map(|(at, value)| (at + 64, value)));
                tall
            });
            Some([INTER[0], INTER[1], INTER[1], TALL.as_slice()].map(FontData::from_static))
        }
        "helvetica" => collection("/System/Library/Fonts/HelveticaNeue.ttc", [0, 10, 1, 0]),
        "avenir" => collection("/System/Library/Fonts/Avenir Next.ttc", [7, 5, 2, 7]),
        _ => None,
    };
    picked.or_else(|| {
        let path = "/System/Library/Fonts/SFNS.ttf";
        let (regular, tall) = (mapped(path, &[])?, mapped(path, &TEXT_PROSE)?);
        Some([(regular, 460.0), (regular, 520.0), (regular, 640.0), (tall, 400.0)].map(|(bytes, weight)| {
            let mut face = FontData::from_static(bytes);
            face.tweak.coords = VariationCoords::new([(b"opsz", 17.0), (b"wght", weight)]);
            face.tweak.hinting = Some(false);
            face
        }))
    })
}

pub fn install(ctx: &egui::Context) {
    FONTS.store(0, Ordering::Relaxed);
    ctx.set_fonts(fonts(INTERFACE_FONTS[0].0, CODE_FONTS[0].0));
    egui_extras::install_image_loaders(ctx);
    // A thread opens at its end, and each pass there measures rows the last one could only estimate.
    ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(4).unwrap());
    apply(ctx, ctx.system_theme() == Some(egui::Theme::Light));
}

fn fonts(interface: &str, code: &str) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        ("inter", INTER[0]),
        ("inter-medium", INTER[1]),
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
    let both = |path, prose| Some([mapped(path, &[])?, mapped(path, prose)?]);
    if let Some([regular, tall]) = both("/System/Library/Fonts/SFNSMono.ttf", &MONO_PROSE) {
        for (name, bytes) in [("sf-mono", regular), ("sf-mono-prose", tall)] {
            let mut face = FontData::from_static(bytes);
            face.tweak.coords = VariationCoords::new([(b"wght", 400.0)]);
            fonts.font_data.insert(name.into(), Arc::new(face));
        }
        fonts.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "sf-mono".into());
        prose_code.insert(0, "sf-mono-prose".into());
    }
    if code == "jbmono" {
        for faces in [fonts.families.get_mut(&FontFamily::Monospace).unwrap(), &mut prose_code] {
            faces.insert(0, "jbmono".into());
        }
    } else if code == "menlo" && let Some(data) = mapped("/System/Library/Fonts/Menlo.ttc", &[]) {
        fonts.font_data.insert("menlo".into(), Arc::new(FontData::from_static(data)));
        for faces in [fonts.families.get_mut(&FontFamily::Monospace).unwrap(), &mut prose_code] {
            faces.insert(0, "menlo".into());
        }
    }
    fonts.families.insert(FontFamily::Name("prose-code".into()), prose_code);
    if let Some(data) = mapped("/System/Library/Fonts/Apple Symbols.ttf", &[]) {
        fonts.font_data.insert("apple-symbols".into(), Arc::new(FontData::from_static(data)));
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().push("apple-symbols".into());
    }
    for (name, path, lower) in WORLD_FONTS {
        if let Some(data) = mapped(path, &[]) {
            let mut face = FontData::from_static(data);
            face.tweak.y_offset_factor = lower;
            fonts.font_data.insert(name.into(), Arc::new(face));
            for faces in fonts.families.values_mut().filter(|faces| faces[0] != "leo-agent") {
                faces.push(name.into());
            }
        }
    }
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().push("phosphor".into());
    let system = interface_faces(interface);
    let faced = system.is_some();
    if let Some(faces) = system {
        for (name, face) in ["ui", "ui-medium", "ui-strong", "ui-prose"].into_iter().zip(faces) {
            fonts.font_data.insert(name.into(), Arc::new(face));
        }
        fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "ui".into());
    }
    let mut prose_text = fonts.families[&FontFamily::Proportional].clone();
    if faced {
        prose_text.insert(0, "ui-prose".into());
    }
    fonts.families.insert(FontFamily::Name("prose".into()), prose_text);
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
    if faced {
        medium.insert(0, "ui-medium".into());
    }
    let mut marks = medium.clone();
    marks.insert(0, "inter-medium".into());
    fonts.families.insert(FontFamily::Name("marks".into()), marks);
    let mut strong = medium.clone();
    if faced {
        strong.insert(0, "ui-strong".into());
    }
    fonts.families.insert(FontFamily::Name("strong".into()), strong);
    fonts.families.insert(FontFamily::Proportional, medium.clone());
    fonts.families.insert(FontFamily::Name("medium".into()), medium);
    fonts
}

/// Switch palettes when the system appearance changes; cheap to call every frame.
pub fn follow_system(ctx: &egui::Context, choice: &str, reduce_motion: bool) {
    let env = std::env::var("LEO_THEME").ok();
    let light = match env.as_deref().unwrap_or(choice) {
        "light" => true,
        "dark" => false,
        _ => ctx.system_theme() == Some(egui::Theme::Light),
    };
    let accent = ACCENT.load(Ordering::Relaxed);
    if light != IS_LIGHT.load(Ordering::Relaxed) || accent != APPLIED_ACCENT.load(Ordering::Relaxed) {
        apply(ctx, light);
    }
    let duration = if reduce_motion { 0.0 } else { BASE };
    if ctx.global_style().animation_time != duration {
        ctx.all_styles_mut(|s| s.animation_time = duration);
    }
}

fn apply(ctx: &egui::Context, light: bool) {
    IS_LIGHT.store(light, Ordering::Relaxed);
    APPLIED_ACCENT.store(ACCENT.load(Ordering::Relaxed), Ordering::Relaxed);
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
        s.spacing.menu_margin = egui::Margin::same(5);
        s.animation_time = BASE;
        // A selectable label senses clicks for text selection and sits above the row it is drawn in,
        // so clicking a row's text did nothing. The transcript turns selection back on for itself.
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        *v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
        v.interact_cursor = Some(egui::CursorIcon::PointingHand);
        v.panel_fill = c.page;
        v.window_fill = c.page;
        v.extreme_bg_color = c.ground;
        v.code_bg_color = c.code_bg;
        v.faint_bg_color = c.tint;
        v.hyperlink_color = c.link;
        v.selection.bg_fill = c.soft();
        v.selection.stroke = Stroke::new(1.0, c.text);
        v.window_stroke = Stroke::new(1.0, c.edge());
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
    fn contrast(a: super::Color32, b: super::Color32) -> f64 {
        let lum = |c: super::Color32| {
            let chan = |v: u8| {
                let s = v as f64 / 255.0;
                if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * chan(c.r()) + 0.7152 * chan(c.g()) + 0.0722 * chan(c.b())
        };
        let (la, lb) = (lum(a), lum(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn line_metrics_changes_only_the_line_metrics() {
        let font = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf").to_vec();
        let mut tall = font.clone();
        super::line_metrics(&mut tall, &super::MONO_PROSE);
        assert_eq!(tall.len(), font.len());
        let changed: Vec<usize> = (0..font.len()).filter(|&i| font[i] != tall[i]).collect();
        assert!(!changed.is_empty() && changed.len() <= 4 && changed[changed.len() - 1] - changed[0] < 6, "{changed:?}");
        let mut other = *b"not a font";
        super::line_metrics(&mut other, &super::MONO_PROSE);
        assert_eq!(&other, b"not a font");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_taller_copy_leaves_the_system_font_as_it_is() {
        let path = "/System/Library/Fonts/SFNS.ttf";
        let tall = super::mapped(path, &super::TEXT_PROSE).unwrap();
        let plain = super::mapped(path, &[]).unwrap();
        assert!(plain == std::fs::read(path).unwrap());
        assert_eq!(plain.len(), tall.len());
        assert!((1..=4).contains(&plain.iter().zip(tall).filter(|(a, b)| a != b).count()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn text_in_other_scripts_has_its_letters() {
        use eframe::egui;
        let ctx = egui::Context::default();
        super::install(&ctx);
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        ctx.fonts_mut(|fonts| {
            for font in [super::medium(14.0), super::strong(14.0), egui::FontId::proportional(14.0), egui::FontId::monospace(14.0), super::prose_code(14.0), egui::FontId::new(14.0, egui::FontFamily::Name("prose".into()))] {
                for text in ["日本語", "汉字", "漢字", "한국어", "עברית", "العربية", "ไทย", "हिन्दी", "Ελληνικά", "Кириллица", "Tiếng Việt"] {
                    assert!(text.chars().all(|c| fonts.has_glyph(&font, c)), "{text} in {font:?}");
                }
            }
        });
    }

    #[test]
    fn every_font_on_offer_draws_and_rows_keep_their_height() {
        use eframe::egui;
        let rows = |interface: &str, code: &str| {
            let ctx = egui::Context::default();
            ctx.set_fonts(super::fonts(interface, code));
            ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
            ctx.fonts_mut(|fonts| {
                [super::medium(14.0), super::strong(14.0), egui::FontId::new(14.0, egui::FontFamily::Name("prose".into())), egui::FontId::monospace(14.0), super::prose_code(14.0)].map(|font| {
                    let mut drawn = |text: &str| fonts.layout_no_wrap(text.into(), font.clone(), egui::Color32::WHITE).rows[0].glyphs.iter().map(|g| (g.uv_rect.min, g.uv_rect.max)).collect::<Vec<_>>();
                    let unknown = drawn("\u{10fffe}")[0];
                    for c in "Leo0O1l—“é”".chars() {
                        let glyph = drawn(&c.to_string())[0];
                        assert!(glyph != unknown && glyph.0 != glyph.1, "{c} {interface} {code} {font:?}");
                    }
                    (fonts.row_height(&font), fonts.glyph_width(&font, 'm'))
                })
            })
        };
        let usual = rows("sf", "sf-mono");
        for (interface, _) in super::INTERFACE_FONTS {
            let drawn = rows(interface, "sf-mono");
            for at in 0..3 {
                assert!((drawn[at].0 - usual[at].0).abs() <= 1.0, "{interface}: {} {}", drawn[at].0, usual[at].0);
            }
        }
        if cfg!(target_os = "macos") {
            assert_ne!(rows("helvetica", "sf-mono")[0].1, usual[0].1);
            assert_ne!(rows("sf", "menlo")[3], usual[3]);
        }
    }

    #[test]
    fn accents_fall_back_keep_status_colors_and_stay_readable() {
        assert_eq!(super::accent_id("blue"), "blue");
        assert_eq!(super::accent_id("neon"), "default");
        assert_eq!(["small", "medium", "large", "16", "huge", "900"].map(super::code_points), [12.0, 13.0, 15.0, 16.0, 13.0, 13.0]);
        let ratio = contrast;
        for (i, a) in super::ACCENTS.iter().enumerate() {
            assert!(ratio(a.color(false), a.on_color(false)) >= 4.5, "dark {}", a.id);
            assert!(ratio(a.color(true), a.on_color(true)) >= 4.5, "light {}", a.id);
            assert!(ratio(a.color(true), super::LIGHT.page) >= 4.5, "light page {}", a.id);
            assert_eq!(super::NIGHTS[i].agent, super::NIGHT.agent);
            assert_eq!(super::NIGHTS[i].good, super::NIGHT.good);
            assert_eq!(super::NIGHTS[i].bad, super::NIGHT.bad);
            assert_eq!(super::NIGHTS[i].warn, super::NIGHT.warn);
            assert_eq!(super::LIGHTS[i].agent, super::LIGHT.agent);
            assert_eq!(super::LIGHTS[i].good, super::LIGHT.good);
            assert_eq!(super::LIGHTS[i].bad, super::LIGHT.bad);
            assert_eq!(super::LIGHTS[i].warn, super::LIGHT.warn);
        }
    }

    #[test]
    fn blue_and_orange_changes_read_on_their_washes_and_leave_statuses_alone() {
        for palette in [&super::NIGHT, &super::LIGHT] {
            assert_eq!(palette.change_colors(false), (palette.good, palette.bad));
            let (added, removed) = palette.change_colors(true);
            assert!(added.b() > added.r() && removed.r() > removed.b());
            for color in [added, removed] {
                for ground in [palette.page, palette.ground, palette.raised, palette.code_bg] {
                    let wash = ground.lerp_to_gamma(color, 0.16);
                    assert!(contrast(color, wash) >= 4.5 && contrast(palette.text, wash) >= 4.5, "{color:?} on {ground:?}");
                }
            }
        }
    }

    #[test]
    fn a_label_reads_on_either_page() {
        use super::{Color32, readable_ink};
        assert_eq!(readable_ink(Color32::from_rgb(0x39, 0xd9, 0x65), true), Color32::from_rgb(0x39, 0xd9, 0x65));
        assert!(readable_ink(Color32::from_rgb(0x03, 0x66, 0xd6), true).r() > 0x03);
        assert!(readable_ink(Color32::from_rgb(0xff, 0xff, 0xff), false).r() < 0x80);
    }

    #[test]
    fn format_time_handles_both_clocks() {
        assert_eq!(super::format_time_in(0, 5, false, false), "12:05 am");
        assert_eq!(super::format_time_in(12, 0, true, false), "12:00 PM");
        assert_eq!(super::format_time_in(15, 7, false, false), "3:07 pm");
        assert_eq!(super::format_time_in(0, 5, false, true), "00:05");
        assert_eq!(super::format_time_in(6, 2, true, true), "06:02");
        assert_eq!(super::format_time_in(15, 7, false, true), "15:07");
    }
}

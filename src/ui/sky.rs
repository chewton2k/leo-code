use crate::theme::p;
use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, Ui, pos2, vec2};

pub(super) const SCENES: [(&str, &str); 4] = [("none", "Off"), ("constellation", "Constellation"), ("galaxy", "Galaxy"), ("moonrise", "Moonrise")];

const CELL: f32 = 2.0;
const SCALE: f64 = 1.5;
const STEP: usize = 32;
const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

pub(super) fn active(scene: &str) -> bool {
    SCENES.iter().skip(1).any(|(id, _)| *id == scene)
}

pub(super) fn paint(ui: &mut Ui, rect: Rect, scene: &str, veil: Option<(f32, f32)>) {
    if !p().is_dark() || !active(scene) || rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let cells = |length: f32| (length / CELL / STEP as f32).ceil() as usize * STEP;
    let size = [cells(rect.width()), cells(rect.height())];
    let id = egui::Id::new("sky");
    let cached = ui.data(|d| d.get_temp::<(String, [usize; 2], TextureHandle)>(id));
    let texture = match cached {
        Some((name, at, texture)) if name == scene && at == size => texture,
        _ => {
            let texture = ui.ctx().load_texture("sky", render(scene, size), TextureOptions::NEAREST);
            ui.data_mut(|d| d.insert_temp(id, (scene.to_string(), size, texture.clone())));
            texture
        }
    };
    let painter = ui.painter().with_clip_rect(rect);
    let image = vec2(size[0] as f32, size[1] as f32) * CELL;
    let target = Rect::from_min_size(pos2(rect.left(), rect.bottom() - image.y), image);
    painter.image(texture.id(), target, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    if let Some((centre, width)) = veil {
        paint_veil(&painter, rect, centre, width);
    }
}

pub(super) fn thumbnail(ui: &mut Ui, rect: Rect, scene: &str) {
    ui.painter().rect_filled(rect, 8, crate::theme::palette(false, active(scene)).page);
    if !active(scene) {
        return;
    }
    let id = egui::Id::new(("sky-thumbnail", scene));
    let texture = ui.data(|d| d.get_temp::<TextureHandle>(id)).unwrap_or_else(|| {
        let texture = ui.ctx().load_texture("sky-thumbnail", render(scene, [224, 128]), TextureOptions::LINEAR);
        ui.data_mut(|d| d.insert_temp(id, texture.clone()));
        texture
    });
    ui.painter().image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
}

fn paint_veil(painter: &egui::Painter, rect: Rect, centre: f32, width: f32) {
    let page = p().page;
    let solid = Color32::from_rgba_unmultiplied(page.r(), page.g(), page.b(), 178);
    let half = (width / 2.0).min(rect.width() / 2.0);
    let fade = 90.0;
    let stops = [
        (centre - half - fade, Color32::TRANSPARENT),
        (centre - half, solid),
        (centre + half, solid),
        (centre + half + fade, Color32::TRANSPARENT),
    ];
    let mut mesh = egui::Mesh::default();
    for (x, color) in stops {
        mesh.colored_vertex(pos2(x, rect.top()), color);
        mesh.colored_vertex(pos2(x, rect.bottom()), color);
    }
    for i in 0..stops.len() as u32 - 1 {
        let a = i * 2;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    painter.add(mesh);
}

fn hash(x: i64, y: i64) -> f64 {
    let mut n = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    n = (n ^ (n >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    n = (n ^ (n >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((n ^ (n >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

fn noise(x: f64, y: f64) -> f64 {
    let (i, j) = (x.floor(), y.floor());
    let (f, g) = (x - i, y - j);
    let (u, v) = (f * f * (3.0 - 2.0 * f), g * g * (3.0 - 2.0 * g));
    let (i, j) = (i as i64, j as i64);
    hash(i, j) * (1.0 - u) * (1.0 - v) + hash(i + 1, j) * u * (1.0 - v) + hash(i, j + 1) * (1.0 - u) * v + hash(i + 1, j + 1) * u * v
}

fn fbm(x: f64, y: f64) -> f64 {
    noise(x, y) * 0.55 + noise(x * 2.1, y * 2.1) * 0.3 + noise(x * 4.3, y * 4.3) * 0.15
}

struct Canvas {
    width: usize,
    height: usize,
    alpha: Vec<u8>,
}

impl Canvas {
    fn set(&mut self, x: i64, y: i64, alpha: f64) {
        if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
            let cell = &mut self.alpha[y as usize * self.width + x as usize];
            *cell = (*cell).max((alpha.clamp(0.0, 1.0) * 255.0) as u8);
        }
    }

    fn dot(&mut self, x: f64, y: f64, alpha: f64) {
        self.set((x * SCALE).round() as i64, (y * SCALE).round() as i64, alpha);
    }

    fn star(&mut self, x: f64, y: f64, size: f64) {
        let (x, y, size) = ((x * SCALE).round() as i64, (y * SCALE).round() as i64, (size * SCALE).round() as i64);
        for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            self.set(x + i, y + j, 1.0);
        }
        for k in 1..=size {
            let alpha = 1.0 - k as f64 / (size + 1) as f64;
            for (i, j) in [(k, 0), (-k, 0), (0, k), (0, -k)] {
                self.set(x + i, y + j, alpha);
            }
        }
        if size > 1 {
            for (i, j) in [(1, 1), (-1, 1), (1, -1), (-1, -1)] {
                self.set(x + i, y + j, 0.45);
            }
        }
    }

    fn stars(&mut self, w: f64, h: f64, seed: i64, keep: impl Fn(f64, f64) -> bool) {
        for y in 0..h as i64 {
            for x in 0..w as i64 {
                if hash(x + seed, y + seed * 3) > 0.995 && keep(x as f64, y as f64) {
                    self.dot(x as f64, y as f64, 0.18 + 0.55 * hash(y, x) * (y as f64 / h));
                }
            }
        }
    }

    fn dither(&mut self, value: impl Fn(f64, f64) -> f64) {
        for y in 0..self.height {
            for x in 0..self.width {
                let v = value(x as f64 / SCALE, y as f64 / SCALE);
                if v > (f64::from(BAYER[(y & 3) * 4 + (x & 3)]) + 0.5) / 16.0 {
                    let alpha = if v > 0.8 { 0.88 } else if v > 0.45 { 0.6 } else { 0.4 };
                    self.set(x as i64, y as i64, alpha);
                }
            }
        }
    }
}

fn render(scene: &str, [width, height]: [usize; 2]) -> ColorImage {
    let mut canvas = Canvas { width, height, alpha: vec![0; width * height] };
    let (w, h) = (width as f64 / SCALE, height as f64 / SCALE);
    match scene {
        "galaxy" => galaxy(&mut canvas, w, h),
        "moonrise" => moonrise(&mut canvas, w, h),
        _ => constellation(&mut canvas, w, h),
    }
    let pixels = canvas.alpha.iter().map(|&a| Color32::from_rgba_unmultiplied(176, 192, 228, a)).collect();
    ColorImage::new([width, height], pixels)
}

fn constellation(canvas: &mut Canvas, w: f64, h: f64) {
    const STARS: [(f64, f64, f64); 9] = [
        (0.80, 0.88, 4.0),
        (0.77, 0.62, 2.0),
        (0.67, 0.46, 3.0),
        (0.72, 0.22, 2.0),
        (0.87, 0.06, 1.0),
        (0.96, 0.18, 2.0),
        (0.34, 0.40, 3.0),
        (0.34, 0.70, 2.0),
        (0.02, 0.68, 3.0),
    ];
    const LINES: [(usize, usize); 10] = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (2, 6), (6, 8), (8, 7), (7, 0), (6, 7)];
    let (left, box_width, top, box_height) = (w * 0.05, (w * 0.52).min(156.0), h * 0.57, h * 0.27);
    canvas.dither(|x, y| {
        let band = (-((y - (h * 0.8 - (x - w * 0.4) * 0.28)) / (h * 0.11)).powi(2)).exp();
        ((fbm(x / 17.0, y / 17.0) - 0.34) * 1.5).clamp(0.0, 1.0) * band * 0.75
    });
    canvas.stars(w, h, 7, |_, _| true);
    let at = |i: usize| (left + STARS[i].0 * box_width, top + STARS[i].1 * box_height);
    for (a, b) in LINES {
        let ((x1, y1), (x2, y2)) = (at(a), at(b));
        let length = (x2 - x1).hypot(y2 - y1);
        let mut k = 4.0;
        while k < length - 3.0 {
            canvas.dot(x1 + (x2 - x1) * k / length, y1 + (y2 - y1) * k / length, 0.6);
            k += 2.5;
        }
    }
    for (i, star) in STARS.iter().enumerate() {
        let (x, y) = at(i);
        canvas.star(x, y, star.2);
    }
}

fn galaxy(canvas: &mut Canvas, w: f64, h: f64) {
    let (cx, cy, radius) = (w * 0.37, h * 0.72, (w * 0.21).min(64.0));
    let (sin, cos) = (-0.32f64).sin_cos();
    canvas.dither(|x, y| {
        let (dx, dy) = (x - cx, y - cy);
        let (u, v) = (dx * cos - dy * sin, (dx * sin + dy * cos) * 2.1);
        let r = u.hypot(v);
        let arm = (0.5 + 0.5 * (2.0 * v.atan2(u) - 7.5 * (r + 7.0).ln()).cos()).clamp(0.0, 1.0).powf(3.5);
        let disc = (-r / radius).exp() * (0.07 + 1.5 * arm * (r / 9.0).clamp(0.0, 1.0)) * (0.45 + 1.1 * fbm(x / 4.0, y / 4.0));
        (disc + 0.95 * (-r * r / 34.0).exp()).clamp(0.0, 1.0)
    });
    canvas.stars(w, h, 4, |_, _| true);
    canvas.star(w * 0.09, h * 0.62, 2.0);
    canvas.star(w * 0.62, h * 0.84, 1.0);
}

fn moonrise(canvas: &mut Canvas, w: f64, h: f64) {
    let (cx, cy, radius, horizon) = (w * 0.36, h * 0.66, (w * 0.1).min(28.0), h * 0.755);
    canvas.dither(|x, y| {
        if y < horizon {
            let distance = (x - cx).hypot(y - cy);
            if distance < radius {
                let lit = (1.05 - (x - cx + radius * 0.35).hypot(y - cy + radius * 0.35) / (radius * 2.6)).clamp(0.0, 1.0);
                return (lit - 0.5 * ((fbm(x / 4.5, y / 4.5) - 0.56) * 3.0).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            }
            return 0.42 * (-(distance - radius) / 9.0).exp();
        }
        if y - horizon < 1.0 {
            return 0.5;
        }
        let depth = (y - horizon) / (h - horizon);
        let near = (1.0 - (x - cx).abs() / (radius * (0.7 + depth * 1.9))).clamp(0.0, 1.0);
        let wave = noise(x / (4.0 + depth * 9.0), y / 1.3);
        ((wave - 0.46) * 3.0).clamp(0.0, 1.0) * near * (1.0 - depth * 0.45) + ((noise(x / 11.0, y / 1.6) - 0.62) * 1.4).clamp(0.0, 1.0) * 0.3
    });
    canvas.stars(w, horizon - 4.0, 2, |x, y| (x - cx).hypot(y - cy) > radius + 6.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sky_draws_something_distinct_and_leaves_most_of_the_page_clear() {
        let skies: Vec<ColorImage> = SCENES.iter().skip(1).map(|(id, _)| render(id, [320, 256])).collect();
        for sky in &skies {
            let lit = sky.pixels.iter().filter(|c| c.a() > 0).count();
            assert!(lit > 300 && lit < sky.pixels.len() / 2, "{lit} lit cells");
        }
        assert!(skies[0] != skies[1] && skies[1] != skies[2] && skies[0] != skies[2]);
        assert!(!active("none") && !active("aurora") && active("galaxy"));
    }
}

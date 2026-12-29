use crate::theme::p;
use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, Ui, pos2, vec2};

pub(super) const SCENES: [(&str, &str); 6] = [
    ("constellation", "Constellation"),
    ("galaxy", "Galaxy"),
    ("moonrise", "Moonrise"),
    ("bamboo", "Bamboo forest"),
    ("temple", "Temple"),
    ("none", "None"),
];

pub(super) const STRENGTHS: [(&str, &str); 3] = [("subtle", "Subtle"), ("normal", "Normal"), ("bright", "Bright")];

const CELL: f32 = 2.0;
const SOLID_INK: f32 = 0.65;
const SCALE: f64 = 1.5;
const STEP: usize = 32;
const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

pub(crate) fn scene(saved: &str) -> &'static str {
    SCENES.iter().find(|(id, _)| *id == saved).unwrap_or(&SCENES[0]).0
}

pub(crate) fn strength(saved: &str) -> &'static str {
    STRENGTHS.iter().find(|(id, _)| *id == saved).unwrap_or(&STRENGTHS[1]).0
}

fn strength_scale(saved: &str) -> f32 {
    match strength(saved) {
        "subtle" => 0.55,
        "bright" => 1.65,
        _ => 1.0,
    }
}

fn apply_strength(mut image: ColorImage, scale: f32) -> ColorImage {
    if (scale - 1.0).abs() > f32::EPSILON {
        for pixel in &mut image.pixels {
            let a = (f32::from(pixel.a()) * scale).round().clamp(0.0, 255.0) as u8;
            *pixel = Color32::from_white_alpha(a);
        }
    }
    image
}

pub(super) fn paint(ui: &mut Ui, rect: Rect, scene: &str, saved_strength: &str, veil: Option<(f32, f32)>) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let scene = self::scene(scene);
    if scene == "none" {
        return;
    }
    let saved_strength = self::strength(saved_strength);
    let cells = |length: f32| (length / CELL / STEP as f32).ceil() as usize * STEP;
    let size = [cells(rect.width()), cells(rect.height())];
    let id = egui::Id::new("sky");
    let cached = ui.data(|d| d.get_temp::<(String, String, [usize; 2], TextureHandle)>(id));
    let texture = match cached {
        Some((name, level, at, texture)) if name == scene && level == saved_strength && at == size => texture,
        _ => {
            let image = apply_strength(render(scene, size), strength_scale(saved_strength));
            let texture = ui.ctx().load_texture("sky", image, TextureOptions::NEAREST);
            ui.data_mut(|d| d.insert_temp(id, (scene.to_string(), saved_strength.to_string(), size, texture.clone())));
            texture
        }
    };
    let painter = ui.painter().with_clip_rect(rect);
    let image = vec2(size[0] as f32, size[1] as f32) * CELL;
    let target = Rect::from_min_size(pos2(rect.left(), rect.bottom() - image.y), image);
    painter.image(texture.id(), target, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), p().sky);
    if let Some((centre, width)) = veil {
        paint_veil(&painter, rect, centre, width);
    }
}

pub(super) fn thumbnail(ui: &mut Ui, rect: Rect, scene: &str) {
    ui.painter().rect_filled(rect, 8, p().page);
    if scene == "none" {
        let stroke = egui::Stroke::new(1.0, p().line);
        let dash = 5.0;
        let gap = 4.0;
        let inset = rect.shrink(6.0);
        let painter = ui.painter();
        let draw_dashed = |a: egui::Pos2, b: egui::Pos2| {
            let dir = b - a;
            let len = dir.length();
            if len <= 0.0 {
                return;
            }
            let unit = dir / len;
            let mut t = 0.0;
            while t < len {
                let end = (t + dash).min(len);
                painter.line_segment([a + unit * t, a + unit * end], stroke);
                t += dash + gap;
            }
        };
        draw_dashed(inset.left_top(), inset.right_top());
        draw_dashed(inset.right_top(), inset.right_bottom());
        draw_dashed(inset.right_bottom(), inset.left_bottom());
        draw_dashed(inset.left_bottom(), inset.left_top());
        return;
    }
    let id = egui::Id::new(("sky-thumbnail", scene));
    let texture = ui.data(|d| d.get_temp::<TextureHandle>(id)).unwrap_or_else(|| {
        let texture = ui.ctx().load_texture("sky-thumbnail", render(scene, [224, 128]), TextureOptions::LINEAR);
        ui.data_mut(|d| d.insert_temp(id, texture.clone()));
        texture
    });
    ui.painter().image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), p().sky);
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

    fn put(&mut self, x: i64, y: i64, alpha: f64) {
        if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
            self.alpha[y as usize * self.width + x as usize] = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }

    fn fill(&mut self, left: i64, top: i64, right: i64, bottom: i64, alpha: f64) {
        for y in top.max(0)..bottom.min(self.height as i64) {
            for x in left.max(0)..right.min(self.width as i64) {
                self.put(x, y, alpha);
            }
        }
    }

    fn span(&mut self, centre: i64, half: i64, top: i64, bottom: i64, alpha: f64) {
        self.fill(centre - half, top, centre + half + 1, bottom, alpha);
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

pub(crate) fn render(scene: &str, [width, height]: [usize; 2]) -> ColorImage {
    let mut canvas = Canvas { width, height, alpha: vec![0; width * height] };
    let (w, h) = (width as f64 / SCALE, height as f64 / SCALE);
    match scene {
        "galaxy" => galaxy(&mut canvas, w, h),
        "moonrise" => moonrise(&mut canvas, w, h),
        "bamboo" => bamboo(&mut canvas, w, h),
        "temple" => temple(&mut canvas),
        "none" => {}
        _ => constellation(&mut canvas, w, h),
    }
    let pixels = canvas.alpha.iter().map(|&a| Color32::from_white_alpha(a)).collect();
    let image = ColorImage::new([width, height], pixels);
    if matches!(scene, "bamboo" | "temple") { apply_strength(image, SOLID_INK) } else { image }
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

fn bamboo(canvas: &mut Canvas, w: f64, h: f64) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    canvas.dither(|x, y| ((fbm(x / 22.0, y / 9.0) - 0.3) * 1.3).clamp(0.0, 1.0) * ((y - h * 0.78) / (h * 0.22)).clamp(0.0, 1.0) * 0.5);
    const STALKS: [(f64, f64, f64, f64); 8] = [
        (0.035, 3.6, 0.5, 0.0),
        (0.09, 1.8, 0.26, 0.03),
        (0.15, 2.8, 0.4, -0.02),
        (0.23, 1.2, 0.18, 0.015),
        (0.77, 1.2, 0.18, -0.015),
        (0.84, 3.2, 0.46, 0.025),
        (0.90, 1.8, 0.26, -0.025),
        (0.965, 4.0, 0.54, 0.0),
    ];
    let step = 1.0 / SCALE;
    let blade = |canvas: &mut Canvas, x: f64, y: f64, dx: f64, dy: f64, len: f64, ink: f64| {
        let m = dx.hypot(dy);
        if m <= 0.0 {
            return;
        }
        let mut t = 0.0;
        while t < len {
            let f = t / len;
            let half = (std::f64::consts::PI * (f * 0.92 + 0.05).min(1.0)).sin().powf(1.4) * 1.05;
            let px = x + dx / m * t;
            let py = y + dy / m * t + f * f * len * 0.22;
            let mut d = -half;
            while d <= half {
                canvas.dot(px - dy / m * d, py + dx / m * d, ink * if d < 0.0 { 1.15 } else { 0.8 });
                d += 0.5;
            }
            t += 0.45;
        }
    };
    const LEAVES: [(f64, f64); 4] = [(1.0, 0.15), (0.85, 0.75), (0.35, 1.0), (1.0, -0.3)];
    for (n, (px, wide, ink, lean)) in STALKS.iter().enumerate() {
        let ni = n as i64;
        let base = w * px;
        let joint = 19.0 + hash(ni, 3) * 9.0;
        let top = h * (0.01 + hash(ni, 7) * 0.14);
        let at = |y: f64| base + lean * (h - y);
        let mut y = top;
        while y < h {
            let gap = ((h - y) + hash(ni, 1) * joint) % joint;
            if gap >= 0.9 {
                let node = gap < 1.9;
                let half = wide / 2.0 + if node { 0.5 } else { 0.0 };
                let mut d = -half;
                while d <= half {
                    let shade = if node {
                        ink + 0.22
                    } else if d < -half * 0.3 {
                        ink * 1.15
                    } else if d > half * 0.4 {
                        ink * 0.6
                    } else {
                        ink * 0.9
                    };
                    canvas.dot(at(y) + d, y, shade);
                    d += step;
                }
            }
            y += step;
        }
        let mut y = top + joint * 0.3;
        let mut k = 0i64;
        while y < h * 0.55 {
            let side = if (k + ni) % 2 != 0 { 1.0 } else { -1.0 };
            let sx = at(y);
            let reach = 5.0 + hash(ni, k) * 5.0;
            let tx = sx + side * reach;
            let ty = y - reach * 0.45;
            let mut t = 0.0;
            while t <= 1.0 {
                canvas.dot(sx + (tx - sx) * t, y + (ty - y) * t, ink * 0.9);
                t += 0.06;
            }
            let count = 3 + usize::from(hash(k, ni) > 0.5);
            for (i, &(dx, dy)) in LEAVES.iter().take(count).enumerate() {
                blade(canvas, tx, ty, side * dx, dy, 8.0 + hash(ni + i as i64, k) * 7.0, ink * 1.05);
            }
            y += joint * 0.85;
            k += 1;
        }
    }
    canvas.stars(w, h * 0.9, 11, |x, _| x > w * 0.3 && x < w * 0.7);
}

fn temple(canvas: &mut Canvas) {
    let (width, height) = (canvas.width as f64, canvas.height as f64);
    let (columns, rows) = (canvas.width as i64, canvas.height as i64);
    let scale = (width / 590.0).min(height / 450.0).max(0.42);
    let cells = |length: f64| (length * scale).round() as i64;
    let ground = rows - cells(30.0);

    let (moon_x, moon_y, radius) = ((width * 0.6) as i64, (height * 0.2) as i64, cells(22.0).max(5));
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy <= radius * radius + radius * 4 / 5 {
                canvas.put(moon_x + dx, moon_y + dy, 0.62);
            }
        }
    }
    for i in 0..columns * rows / 3400 {
        let (x, y) = ((hash(i, 1) * width) as i64, (hash(i, 2) * height * 0.55) as i64);
        if ((x - moon_x) as f64).hypot((y - moon_y) as f64) <= radius as f64 * 2.2 {
            continue;
        }
        canvas.put(x, y, 0.4 + 0.3 * hash(i, 3));
        if i % 17 == 0 {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                canvas.put(x + dx, y + dy, 0.3);
            }
            canvas.put(x, y, 0.95);
        }
    }

    for x in 0..columns {
        let from_peak = x as f64 - width * 0.34;
        let slope = from_peak.abs() / (250.0 * scale);
        if slope < 1.0 {
            let high = 150.0 * scale;
            let top = ground - (high * (1.0 - slope).powf(1.5) * 1.12).min(high * 0.9).round() as i64;
            canvas.fill(x, top, x + 1, ground, 0.13);
            let tooth = ((from_peak / (21.0 * scale)).rem_euclid(2.0) - 1.0).abs();
            canvas.fill(x, top, x + 1, ground - (high * (0.6 + 0.08 * tooth)).round() as i64, 0.3);
        }
        let turn = x as f64 / width * std::f64::consts::TAU;
        let hill = 30.0 + 16.0 * (turn * 1.6 + 0.6).cos() + 7.0 * (turn * 3.7).cos();
        canvas.fill(x, ground - cells(hill), x + 1, ground, 0.22);
    }
    canvas.fill(0, ground, columns, rows, 0.26);
    canvas.fill(0, ground, columns, ground + 1, 0.55);

    let pagoda = (width * 0.82).round() as i64;
    let mut y = ground - cells(9.0);
    canvas.span(pagoda, cells(46.0), y, ground, 0.5);
    canvas.span(pagoda, cells(46.0), y, y + 1, 0.85);
    for (tier, (half, tall, eave)) in [(27.0, 30.0, 54.0), (22.0, 21.0, 45.0), (17.0, 18.0, 36.0), (13.0, 16.0, 28.0)].into_iter().enumerate() {
        let top = y - cells(tall);
        canvas.span(pagoda, cells(half), top, y, 0.4);
        if tier == 0 {
            canvas.span(pagoda, cells(6.0), y - cells(19.0), y, 1.0);
            for side in [-1, 1] {
                canvas.span(pagoda + side * cells(17.0), cells(3.0), y - cells(19.0), y - cells(10.0), 0.78);
            }
        } else {
            canvas.span(pagoda, cells(3.0), top + cells(tall * 0.42), y - cells(tall * 0.12), 0.92);
        }
        let reach = cells(eave);
        for dx in -reach..=reach {
            let out = dx.abs() as f64 / reach as f64;
            let crest = top - cells(13.0 * (1.0 - out).powi(2) + 3.0 + 7.0 * out.powi(3));
            canvas.fill(pagoda + dx, crest, pagoda + dx + 1, top - cells(7.0 * out.powi(3)) + 1, 0.64);
            canvas.put(pagoda + dx, crest, 0.95);
        }
        y = top - cells(9.0);
    }
    let tip = y - cells(34.0);
    canvas.span(pagoda, cells(0.8), tip, y + cells(3.0), 0.8);
    for ring in 0..4 {
        let at = y - cells(4.0 + 7.0 * f64::from(ring));
        canvas.span(pagoda, cells(7.0 - f64::from(ring)), at, at + cells(2.0).max(1), 0.85);
    }
    canvas.span(pagoda, cells(2.0), tip - cells(4.0), tip, 0.95);

    let gate = (width * 0.15).round() as i64;
    let tall = cells(84.0);
    for side in [-1, 1] {
        let post = gate + side * cells(30.0);
        canvas.span(post, cells(3.2), ground - tall, ground, 0.62);
        canvas.span(post, cells(5.5), ground - cells(6.0), ground, 0.8);
    }
    canvas.span(gate, cells(42.0), ground - cells(66.0), ground - cells(60.0), 0.62);
    canvas.span(gate, cells(3.5), ground - tall, ground - cells(66.0), 0.62);
    let reach = cells(50.0);
    for dx in -reach..=reach {
        let under = ground - tall - cells(7.0 * (dx.abs() as f64 / reach as f64).powi(3));
        canvas.fill(gate + dx, under - cells(9.0), gate + dx + 1, under + 1, 0.62);
        canvas.fill(gate + dx, under - cells(9.0), gate + dx + 1, under - cells(5.0), 0.9);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sky_draws_something_distinct_and_leaves_most_of_the_page_clear() {
        let drawn: Vec<&str> = SCENES.iter().map(|(id, _)| *id).filter(|id| *id != "none").collect();
        for size in [[320, 256], [160, 400], [640, 160], [160, 640]] {
            let skies: Vec<ColorImage> = drawn.iter().map(|id| render(id, size)).collect();
            for (id, sky) in drawn.iter().zip(&skies) {
                let lit = sky.pixels.iter().filter(|c| c.a() > 0).count();
                assert!(lit > 100 && lit < sky.pixels.len() / 2, "{id} at {size:?}: {lit}/{} lit cells", sky.pixels.len());
            }
            for i in 0..skies.len() {
                for j in i + 1..skies.len() {
                    assert!(skies[i] != skies[j], "{} matched {} at {size:?}", drawn[i], drawn[j]);
                }
            }
        }
        assert!(render("none", [320, 256]).pixels.iter().all(|c| c.a() == 0));
        assert_eq!([scene("none"), scene("bamboo"), scene("temple"), scene("aurora"), scene("galaxy")], ["none", "bamboo", "temple", "constellation", "galaxy"]);
        assert_eq!([strength("subtle"), strength("normal"), strength("bright"), strength("loud")], ["subtle", "normal", "bright", "normal"]);
        let base = render("constellation", [160, 128]);
        let sum = |img: &ColorImage| img.pixels.iter().map(|c| u64::from(c.a())).sum::<u64>();
        let subtle = apply_strength(base.clone(), strength_scale("subtle"));
        let normal = apply_strength(base.clone(), strength_scale("normal"));
        let bright = apply_strength(base.clone(), strength_scale("bright"));
        assert_eq!(normal, base);
        assert!(sum(&subtle) < sum(&normal) && sum(&normal) < sum(&bright));
    }
}

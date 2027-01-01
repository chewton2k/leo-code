use crate::theme::p;
use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, Ui, pos2, vec2};

pub(super) const SCENES: [(&str, &str); 9] = [
    ("constellation", "Constellation"),
    ("galaxy", "Galaxy"),
    ("moonrise", "Moonrise"),
    ("bamboo", "Bamboo forest"),
    ("peaks", "Mountain lake"),
    ("planet", "Ringed planet"),
    ("lighthouse", "Lighthouse"),
    ("reef", "Deep sea"),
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
        "peaks" => peaks(&mut canvas),
        "planet" => planet(&mut canvas),
        "lighthouse" => lighthouse(&mut canvas),
        "reef" => reef(&mut canvas),
        "none" => {}
        _ => constellation(&mut canvas, w, h),
    }
    let pixels = canvas.alpha.iter().map(|&a| Color32::from_white_alpha(a)).collect();
    let image = ColorImage::new([width, height], pixels);
    if matches!(scene, "bamboo" | "peaks" | "planet" | "lighthouse" | "reef") { apply_strength(image, SOLID_INK) } else { image }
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

const LEVELS: [f64; 6] = [0.0, 0.16, 0.3, 0.46, 0.66, 0.92];

fn tone(canvas: &mut Canvas, x: i64, y: i64, value: f64) {
    if x < 0 || y < 0 {
        return;
    }
    let step = value.clamp(0.0, 1.0) * (LEVELS.len() - 1) as f64;
    let over = f64::from(BAYER[((y & 3) * 4 + (x & 3)) as usize] + 1) / 17.0;
    let level = (step.floor() as usize + usize::from(step.fract() > over)).min(LEVELS.len() - 1);
    canvas.put(x, y, LEVELS[level]);
}

fn night(canvas: &mut Canvas, seed: i64, bottom: f64) {
    let (columns, rows) = (canvas.width as i64, canvas.height as i64);
    for i in 0..columns * rows / 2600 {
        let (x, y) = ((hash(i, seed) * columns as f64) as i64, (hash(i, seed + 1).powf(1.3) * rows as f64 * bottom) as i64);
        canvas.put(x, y, 0.3 + 0.4 * hash(i, seed + 2));
        if i % 19 == 3 {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                canvas.put(x + dx, y + dy, 0.35);
            }
            canvas.put(x, y, 0.95);
        }
    }
}

fn unit(canvas: &Canvas) -> f64 {
    (canvas.width as f64 / 590.0).min(canvas.height as f64 / 450.0).max(0.42)
}

fn peaks(canvas: &mut Canvas) {
    let (columns, rows) = (canvas.width as i64, canvas.height as i64);
    let (w, u) = (columns as f64, unit(canvas));
    let shore = rows - (92.0 * u) as i64;
    night(canvas, 21, 0.62);
    type Range = (&'static [(f64, f64, f64)], f64, f64);
    const RANGES: [Range; 2] = [
        (&[(0.06, 96.0, 0.9), (0.27, 132.0, 1.0), (0.47, 84.0, 0.8), (0.63, 118.0, 0.95), (0.99, 104.0, 0.8)], 0.17, 0.3),
        (&[(-0.04, 74.0, 0.7), (0.15, 58.0, 0.6), (0.83, 158.0, 1.05), (0.70, 62.0, 0.7), (0.97, 96.0, 0.8)], 0.3, 0.52),
    ];
    for (n, (summits, dark, light)) in RANGES.iter().enumerate() {
        for x in 0..columns {
            let rough = (fbm(x as f64 / (26.0 * u), n as f64 * 9.0) - 0.5) * 34.0 * u + (noise(x as f64 / (5.0 * u), 3.0) - 0.5) * 7.0 * u;
            let (high, from, tall) = summits
                .iter()
                .map(|&(at, tall, slope)| (tall * u - (x as f64 - at * w).abs() * slope, x as f64 - at * w, tall * u))
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap();
            let high = high + rough * (1.0 - high / (tall * 1.15)).clamp(0.12, 1.0);
            let top = high.round() as i64;
            for up in 0..top.max(0) {
                let depth = (top - up) as f64;
                let spine = (noise(depth / (15.0 * u), tall + n as f64) - 0.42) * (depth * 0.62).min(34.0 * u) + (noise(depth / (4.0 * u), tall) - 0.5) * 4.0 * u;
                let rib = fbm(from / (13.0 * u) + depth / (46.0 * u), depth / (40.0 * u) + tall) + 0.07 * (from + spine).signum();
                let lit = if from < spine { rib < 0.6 } else { rib < 0.33 };
                let snow = up as f64 > tall * 0.56 + (noise(x as f64 / (6.0 * u), 8.0) - 0.5) * 34.0 * u;
                let value = match (snow, lit) {
                    (true, true) => 0.92,
                    (true, false) => light * 0.9,
                    (false, true) => light * 0.82,
                    (false, false) => *dark,
                };
                tone(canvas, x, shore - 1 - up, value * if snow { 1.0 } else { 0.55 + 0.45 * (up as f64 / (40.0 * u)).min(1.0) });
            }
        }
    }
    for y in shore..rows {
        let down = y - shore;
        for x in 0..columns {
            let sway = ((noise(y as f64 / 2.0, x as f64 / 70.0) - 0.5) * 7.0 * (down as f64 / (30.0 * u)).min(1.4)).round() as i64;
            let from = shore - 1 - (down as f64 * 1.5) as i64;
            let source = (x + sway).clamp(0, columns - 1);
            let above = if from >= 0 { f64::from(canvas.alpha[from as usize * canvas.width + source as usize]) / 255.0 } else { 0.0 };
            let ripple = noise(x as f64 / (16.0 * u), y as f64 / 1.4);
            let fade = 1.0 - down as f64 / (100.0 * u);
            if ripple > 0.72 {
                canvas.put(x, y, 0.3 * fade);
            } else if (y & 1 == 0 || ripple > 0.45) && from > shore - (150.0 * u) as i64 {
                canvas.put(x, y, above * 0.5 * fade);
            }
        }
    }
    for x in 0..columns {
        let bank = (fbm(x as f64 / (20.0 * u), 40.0) * 5.0 * u) as i64;
        canvas.fill(x, shore - bank, x + 1, shore, 0.14);
        canvas.put(x, shore, 0.5);
    }
}

fn planet(canvas: &mut Canvas) {
    let (columns, rows) = (canvas.width as i64, canvas.height as i64);
    let u = unit(canvas);
    night(canvas, 51, 1.0);
    let (cx, cy, r) = (columns as f64 * 0.74, rows as f64 - 168.0 * u, 62.0 * u);
    let (sin, cos) = (-0.42f64).sin_cos();
    let flat = 0.27;
    let reach = (r * 2.5) as i64;
    let (ix, iy) = (cx as i64, cy as i64);
    for dy in -reach..=reach {
        for dx in -reach..=reach {
            let (x, y) = (ix + dx, iy + dy);
            let (fx, fy) = (dx as f64, dy as f64);
            let (a, b) = (fx * cos - fy * sin, fx * sin + fy * cos);
            let ring = a.hypot(b / flat) / r;
            let ball = fx.hypot(fy) / r;
            let band = match ring {
                v if (1.28..1.5).contains(&v) => 0.4,
                v if (1.5..1.86).contains(&v) => 0.8,
                v if (1.94..2.2).contains(&v) => 0.56,
                v if (2.27..2.33).contains(&v) => 0.34,
                _ => 0.0,
            };
            let front = b > 0.0;
            if band > 0.0 && (front || ball > 1.0) {
                let shadow = !front && a > 0.0 && (b / flat).abs() < r * 1.9 && (a - (b / flat).abs() * 0.9).abs() < r * 0.52;
                let grain = (noise(ring * 46.0, 2.0) - 0.5) * 0.22;
                tone(canvas, x, y, if shadow { 0.1 } else { band + grain });
            } else if ball <= 1.0 {
                let light = ((-fx * 0.62 - fy * 0.5) / r + (1.0 - ball * ball).max(0.0).sqrt() * 0.62).clamp(0.0, 1.0);
                let belt = (b / r * 9.0 + (fbm(a / (34.0 * u), b / (5.0 * u)) - 0.5) * 1.6).sin() * 0.11;
                let cast = ring < 1.28 && ring > 1.04 && !front;
                tone(canvas, x, y, 0.1 + (light * 0.92 + belt) * if cast { 0.5 } else { 1.0 });
            }
        }
    }
    for (x, y, size) in [(0.47, 250.0, 9.0), (0.93, 62.0, 5.0), (0.16, 128.0, 4.0)] {
        let (mx, my, r) = (columns as f64 * x, rows as f64 - y * u, size * u);
        for dy in -(r as i64)..=r as i64 {
            for dx in -(r as i64)..=r as i64 {
                let (fx, fy) = (dx as f64, dy as f64);
                if fx.hypot(fy) <= r {
                    let pit = ((noise(fx / (2.4 * u) + size, fy / (2.4 * u)) - 0.62) * 1.6).max(0.0);
                    tone(canvas, mx as i64 + dx, my as i64 + dy, (0.62 - (fx + fy) / r * 0.42 - pit).max(0.12));
                }
            }
        }
    }
}

fn lighthouse(canvas: &mut Canvas) {
    let (columns, rows) = (canvas.width as i64, canvas.height as i64);
    let u = unit(canvas);
    let c = |v: f64| (v * u).round() as i64;
    let sea = rows - c(96.0);
    night(canvas, 71, 0.72);
    let tower = (columns as f64 * 0.9) as i64;
    let cliff = sea - c(34.0);
    let lamp = cliff - c(96.0);
    for y in 0..sea {
        for x in 0..columns {
            let (dx, dy) = ((x - tower) as f64, (y - lamp) as f64);
            for (side, tilt, strength) in [(-1.0, 0.1, 0.62), (1.0, 0.06, 0.4)] {
                let along = dx * side;
                if along > 6.0 * u {
                    let off = (dy + along * tilt).abs() / (3.0 * u + along * 0.085);
                    if off < 1.0 {
                        let fade = (1.0 - along / (470.0 * u)).max(0.0);
                        let v = strength * fade * (1.0 - off * off * 0.7);
                        if v > (f64::from(BAYER[((y & 3) * 4 + (x & 3)) as usize]) + 0.5) / 16.0 {
                            canvas.set(x, y, 0.2 + 0.35 * v);
                        }
                    }
                }
            }
        }
    }
    for y in sea..rows {
        let down = (y - sea) as f64 / (rows - sea) as f64;
        for x in 0..columns {
            let wave = noise(x as f64 / ((9.0 + 22.0 * down) * u), (y as f64 + (x as f64 / (40.0 * u)).sin() * 2.0) / (1.3 + 2.6 * down));
            let glint = (1.0 - ((x - tower) as f64 + 150.0 * u).abs() / ((120.0 + 90.0 * down) * u)).max(0.0);
            let v = (wave - 0.6) * 1.8 + glint * (wave - 0.36) * 0.9;
            canvas.put(x, y, if v > 0.42 { 0.66 } else if v > 0.2 { 0.34 } else if v > 0.06 { 0.18 } else { 0.05 });
        }
    }
    canvas.fill(0, sea, columns, sea + 1, 0.34);
    for x in 0..columns {
        let from = (x - tower) as f64 / u;
        let edge = if from < 0.0 { (from + 58.0) / 22.0 } else { 1.0 };
        let rough = (fbm(x as f64 / (9.0 * u), 5.0) - 0.5) * 13.0;
        let high = (34.0 + rough * 0.55 + from.max(0.0) * 0.07) * edge.clamp(0.0, 1.0).powf(0.6);
        if high <= 0.5 {
            continue;
        }
        let top = sea - c(high);
        let foot = sea + c(5.0 + rough * 0.4 * edge.min(1.0));
        for y in top..foot {
            let crack = fbm(x as f64 / (7.0 * u) + (y - top) as f64 / (24.0 * u), y as f64 / (15.0 * u));
            tone(canvas, x, y, if y < top + c(2.0).max(1) { 0.6 } else { 0.16 + ((crack - 0.42) * 1.5).clamp(0.0, 0.32) });
        }
        if hash(x / 3, 9) > 0.35 {
            canvas.put(x, foot, 0.78);
        }
    }
    let base = sea - c(33.0);
    let tall = base - (lamp + c(9.0));
    for up in 0..tall {
        let half = (11.0 - 4.4 * up as f64 / tall as f64) * u;
        let band = (up as f64 / tall as f64 * 5.0) as i64 % 2 == 1;
        for dx in -(half as i64)..=half as i64 {
            let round = dx as f64 / half;
            tone(canvas, tower + dx, base - up, (if band { 0.36 } else { 0.9 }) * (1.0 - 0.5 * ((round + 0.35).max(0.0))));
        }
    }
    for up in [0.3, 0.66] {
        canvas.span(tower, c(1.2), base - (tall as f64 * up) as i64 - c(6.0), base - (tall as f64 * up) as i64, 0.05);
    }
    canvas.span(tower, c(3.0), base - c(11.0), base, 0.05);
    let deck = lamp + c(9.0);
    canvas.span(tower, c(10.0), deck - c(2.0).max(1), deck, 0.8);
    canvas.span(tower, c(5.5), lamp - c(7.0), deck - c(2.0), 0.34);
    canvas.span(tower, c(4.0), lamp - c(5.0), lamp + c(5.0), 1.0);
    for up in 0..c(9.0) {
        canvas.span(tower, c(7.5 * (1.0 - up as f64 / c(9.0) as f64)), lamp - c(7.0) - up, lamp - c(7.0) - up + 1, 0.62);
    }
    canvas.fill(tower, lamp - c(21.0), tower + 1, lamp - c(15.0), 0.7);
    let house = tower + c(33.0);
    canvas.span(house, c(13.0), base - c(13.0), base, 0.34);
    for up in 0..c(9.0) {
        canvas.span(house, c(16.0 - 9.0 * up as f64 / c(9.0) as f64), base - c(13.0) - up, base - c(13.0) - up + 1, 0.56);
    }
    for side in [-1, 1] {
        canvas.span(house + side * c(6.0), c(1.8), base - c(9.0), base - c(4.0), 0.95);
    }
    canvas.span(house + c(8.0), c(1.4), base - c(27.0), base - c(20.0), 0.5);
    for row in canvas.alpha.chunks_mut(canvas.width) {
        row.reverse();
    }
}

fn reef(canvas: &mut Canvas) {
    let (columns, rows) = (canvas.width as i64, canvas.height as i64);
    let (w, u) = (columns as f64, unit(canvas));
    let c = |v: f64| (v * u).round() as i64;
    let h = rows as f64;
    for y in 0..rows {
        for x in 0..columns {
            let slant = (x as f64 + y as f64 * 0.42) / (30.0 * u);
            let ray = ((noise(slant, 1.0) - 0.55) * 2.6).clamp(0.0, 1.0) * (1.0 - y as f64 / (h * 0.66)).max(0.0) * 0.42;
            if ray > (f64::from(BAYER[((y & 3) * 4 + (x & 3)) as usize]) + 0.5) / 16.0 {
                canvas.put(x, y, 0.2);
            }
        }
    }
    for i in 0..columns * rows / 5200 {
        canvas.put((hash(i, 131) * w) as i64, (hash(i, 132) * h) as i64, 0.2 + 0.3 * hash(i, 133));
    }
    for (at, tall, seed) in [(0.03, 150.0, 1), (0.065, 104.0, 2), (0.11, 70.0, 3), (0.70, 54.0, 4), (0.90, 92.0, 5), (0.945, 148.0, 6), (0.985, 112.0, 7)] {
        let foot = rows - c(24.0);
        for up in 0..c(tall) {
            let t = up as f64 / (tall * u);
            let sway = ((up as f64 / (23.0 * u) + seed as f64).sin() * 6.0 * t + t * 5.0) * u;
            let x = (at * w + sway) as i64;
            canvas.fill(x, foot - up, x + c(2.0).max(1), foot - up + 1, 0.3);
            let leaf = c(17.0).max(4);
            if up % leaf == 0 && t > 0.06 {
                let side = if up / leaf % 2 == 0 { 1 } else { -1 };
                let long = 24.0 * u * (1.0 - t * 0.45);
                for k in 0..long as i64 {
                    let f = k as f64 / long;
                    let half = ((f * std::f64::consts::PI).sin() * 2.6 * u) as i64;
                    let y = foot - up - ((f * 1.5).sin() * 15.0 * u) as i64;
                    canvas.fill(x + side * (k as f64 * 0.8) as i64, y - half, x + side * (k as f64 * 0.8) as i64 + 1, y + half + 1, 0.34);
                    canvas.put(x + side * (k as f64 * 0.8) as i64, y, 0.5);
                }
            }
        }
    }
    for x in 0..columns {
        let top = rows - c(26.0 + 9.0 * fbm(x as f64 / (60.0 * u), 12.0) + 5.0 * (x as f64 / w * 9.0).sin());
        for y in top..rows {
            tone(canvas, x, y, if y == top { 0.5 } else { 0.2 + 0.12 * (noise(x as f64 / (7.0 * u), y as f64 / 1.6) - 0.3) });
        }
    }
    for (at, up, size, seed) in [(0.79, 196.0, 34.0, 1i64), (0.52, 262.0, 17.0, 2), (0.20, 168.0, 22.0, 3), (0.925, 300.0, 12.0, 4)] {
        let (x, y, r) = ((at * w) as i64, rows - c(up), size * u);
        for strand in 0..7i64 {
            let root = (strand - 3) as f64 * r * 0.26;
            let long = r * (2.1 + 1.3 * hash(strand, seed));
            for k in 0..long as i64 {
                let t = k as f64 / long;
                let sway = ((k as f64 / (r * 0.42) + strand as f64 * 0.8 + seed as f64).sin() * r * 0.13) * t.sqrt();
                let inner = (2..5).contains(&strand);
                if inner || k % 3 != 2 {
                    let px = x + (root * (1.0 - 0.25 * t) + sway) as i64;
                    canvas.put(px, y + k, (if inner { 0.62 } else { 0.42 }) * (1.0 - t * 0.75));
                    if inner && t < 0.6 && size > 15.0 {
                        canvas.put(px + 1, y + k, 0.34 * (1.0 - t));
                    }
                }
            }
        }
        for dy in -(r as i64)..=(r * 0.3) as i64 {
            for dx in -(r as i64)..=r as i64 {
                let (fx, fy) = (dx as f64 / r, dy as f64 / (r * 0.86));
                let skirt = 0.22 + 0.07 * (fx * 15.0).cos();
                let inside = if fy <= 0.0 { fx.hypot(fy) <= 1.0 } else { fx.abs() <= 1.0 - fy * 0.4 && fy <= skirt };
                if inside {
                    let rim = (fx.hypot(fy.min(0.0)) - 0.55).max(0.0) * 1.1;
                    let heart = (0.5 - (fx * 1.3).hypot((fy + 0.36) * 1.5)).max(0.0) * 1.3;
                    let shine = if (fx + 0.45).hypot(fy + 0.55) < 0.17 { 0.5 } else { 0.0 };
                    tone(canvas, x + dx, y + dy, 0.3 + rim + heart + shine);
                }
            }
        }
    }
    for i in 0..11i64 {
        let (x, y, r) = ((w * (0.655 + 0.012 * (i as f64 * 1.9).sin())) as i64, rows - c(54.0 + i as f64 * 17.0), c(3.4 - i as f64 * 0.2).max(1));
        for a in 0..24 {
            let (s, k) = (f64::from(a) / 24.0 * std::f64::consts::TAU).sin_cos();
            canvas.put(x + (k * r as f64).round() as i64, y + (s * r as f64).round() as i64, 0.6);
        }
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
        assert_eq!([scene("none"), scene("bamboo"), scene("temple"), scene("aurora"), scene("galaxy")], ["none", "bamboo", "constellation", "constellation", "galaxy"]);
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

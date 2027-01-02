use super::*;
use crate::store::Store;
use eframe::egui::{ColorImage, Event, Id, Modifiers, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2, emath::Rot2, pos2, vec2};
use std::fmt::Write;

pub(super) const THROW_AWAY: &str = "throw-away-marks";
const PIXELS_MAX: u64 = 40_000_000;
const SHOWN_SIDE: u32 = 2560;
const SMALL: f32 = 480.0;
const LINE: f32 = 4.0;
const LETTERS: f32 = 20.0;
const LONGEST: usize = 80;
const REACH: f32 = 8.0;
const RED: usize = 1;
const ARROW_ROOM: f32 = 52.0;
const NAMED_FROM: f32 = 700.0;
const TOOLS: [(Tool, &str, &str, &str); 4] = [
    (Tool::Draw, icon::PENCIL_SIMPLE, "Draw", "draw-pen"),
    (Tool::Arrow, icon::ARROW_UP_RIGHT, "Arrow", "draw-arrow"),
    (Tool::Text, icon::TEXT_T, "Text", "draw-text"),
    (Tool::Erase, icon::ERASER, "Erase", "draw-erase"),
];

type Marks = Vec<Arc<Mark>>;
type Saved = Option<Vec<(PathBuf, PathBuf)>>;

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Draw,
    Arrow,
    Text,
    Erase,
}

#[derive(Clone, Copy, PartialEq)]
enum Goal {
    Replace,
    Copy,
    Page,
}

#[derive(Clone, Debug, PartialEq)]
enum Form {
    Line(Vec<Pos2>),
    Arrow([Pos2; 2]),
    Words { text: String, at: Pos2, rise: f32, span: Vec2 },
}

#[derive(Clone, Debug, PartialEq)]
struct Mark {
    ink: usize,
    size: f32,
    form: Form,
}

enum View {
    Waiting,
    Loading(Job<(Option<ColorImage>, Option<Vec2>)>),
    Ready(Option<TextureHandle>, Option<Vec2>),
}

struct Sheet {
    path: PathBuf,
    view: View,
    marks: Marks,
    before: Vec<Marks>,
    after: Vec<Marks>,
}

struct Typed {
    text: String,
    at: Pos2,
    size: f32,
    edits: Option<usize>,
}

pub(super) struct Sketch {
    owner: String,
    goal: Goal,
    sheets: Vec<Sheet>,
    at: usize,
    tool: Tool,
    ink: usize,
    live: Vec<Pos2>,
    typed: Option<Typed>,
    asking: bool,
    saving: Option<Job<Saved>>,
}

fn guarded<T>(run: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).ok()
}

fn curve(points: &[Pos2]) -> Vec<Pos2> {
    let [first, .., last] = points else { return points.to_vec() };
    let mut out = vec![*first];
    let mut from = *first;
    for (i, bend) in points.iter().enumerate().take(points.len() - 1).skip(1) {
        let to = if i + 2 == points.len() { *last } else { bend.lerp(points[i + 1], 0.5) };
        out.extend((1..=4).map(|step| {
            let t = step as f32 / 4.0;
            from.lerp(*bend, t).lerp(bend.lerp(to, t), t)
        }));
        from = to;
    }
    if points.len() == 2 {
        out.push(*last);
    }
    out
}

fn gap(at: Pos2, from: Pos2, to: Pos2) -> f32 {
    let along = to - from;
    let length = along.length_sq();
    let t = if length > 0.0 { ((at - from).dot(along) / length).clamp(0.0, 1.0) } else { 0.0 };
    at.distance(from + along * t)
}

impl Mark {
    fn lines(&self) -> Vec<Vec<Pos2>> {
        match &self.form {
            Form::Line(points) => vec![points.clone()],
            Form::Arrow([tail, head]) => {
                let back = (*tail - *head).normalized() * self.size * 4.5;
                let barb = |turn: f32| vec![*head + Rot2::from_angle(turn) * back, *head];
                vec![vec![*tail, *head], barb(0.5), barb(-0.5)]
            }
            Form::Words { .. } => vec![],
        }
    }

    fn touches(&self, from: Pos2, to: Pos2, reach: f32) -> bool {
        let lines = self.lines();
        let steps = (from.distance(to) / reach).ceil().clamp(1.0, 2000.0) as usize;
        (0..=steps).map(|step| from.lerp(to, step as f32 / steps as f32)).any(|at| match &self.form {
            Form::Words { at: corner, span, .. } => Rect::from_min_size(*corner, *span).expand(reach).contains(at),
            _ => lines.iter().any(|line| (0..line.len()).any(|i| gap(at, line[i.saturating_sub(1)], line[i]) <= self.size / 2.0 + reach)),
        })
    }

    fn paint(&self, painter: &Painter, corner: Pos2, scale: f32) {
        let color = INKS[self.ink].1;
        let width = self.size * scale;
        let lines: Vec<Vec<Pos2>> = self.lines().into_iter().map(|line| line.into_iter().map(|at| corner + at.to_vec2() * scale).collect()).collect();
        let layers = halo(self.ink).map(|halo| (halo, width + 2.0)).into_iter().chain([(color, width)]);
        for (color, width) in layers {
            for line in &lines {
                painter.line(line.clone(), Stroke::new(width, color));
                for end in line.first().into_iter().chain(line.last()) {
                    painter.circle_filled(*end, width / 2.0, color);
                }
            }
        }
        if let Form::Words { text, at, .. } = &self.form {
            let galley = painter.layout_no_wrap(text.clone(), marks(width), color);
            let at = corner + at.to_vec2() * scale;
            if let Some(halo) = halo(self.ink) {
                for turn in 0..8 {
                    painter.galley_with_override_text_color(at + Vec2::angled(turn as f32 * std::f32::consts::FRAC_PI_4), galley.clone(), halo);
                }
            }
            painter.galley(at, galley, color);
        }
    }

    fn svg(&self, out: &mut String) {
        let color = drawing::hex(INKS[self.ink].1);
        let size = self.size;
        match &self.form {
            Form::Line(points) if points.len() == 1 => {
                let _ = write!(out, r#"<circle cx="{}" cy="{}" r="{}" fill="{color}"/>"#, points[0].x, points[0].y, size / 2.0);
            }
            Form::Words { text, at, rise, .. } => {
                let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                let (x, y) = (at.x, at.y + rise);
                let _ = write!(out, r#"<text xml:space="preserve" x="{x}" y="{y}" font-family="Inter" font-weight="500" font-size="{size}" fill="{color}">{text}</text>"#);
            }
            Form::Line(_) | Form::Arrow(_) => {
                out.push_str("<path d=\"");
                for line in self.lines() {
                    for (i, at) in line.iter().enumerate() {
                        let _ = write!(out, "{}{} {}", if i == 0 { 'M' } else { 'L' }, at.x, at.y);
                    }
                }
                let _ = write!(out, r#"" fill="none" stroke="{color}" stroke-width="{size}" stroke-linecap="round" stroke-linejoin="round"/>"#);
            }
        }
    }
}

fn halo(ink: usize) -> Option<Color32> {
    match INKS[ink].1 {
        Color32::WHITE => Some(Color32::BLACK),
        Color32::BLACK => Some(Color32::WHITE),
        _ => None,
    }
}

fn measure(ctx: &egui::Context, text: &str, size: f32) -> (f32, Vec2) {
    let galley = ctx.fonts_mut(|fonts| fonts.layout_no_wrap(text.to_owned(), marks(LETTERS), Color32::WHITE));
    let rise = galley.rows.first().map_or(0.0, |row| row.pos.y + row.row.glyphs.first().map_or(0.0, |glyph| glyph.pos.y));
    (rise * size / LETTERS, galley.size() * size / LETTERS)
}

impl Sheet {
    fn new(path: PathBuf) -> Self {
        Self { path, view: View::Waiting, marks: vec![], before: vec![], after: vec![] }
    }

    fn change(&mut self, marks: Marks) {
        self.before.push(std::mem::replace(&mut self.marks, marks));
        self.after.clear();
    }

    fn add(&mut self, mark: Mark) {
        let mut marks = self.marks.clone();
        marks.push(Arc::new(mark));
        self.change(marks);
    }

    fn erase(&mut self, from: Pos2, to: Pos2, reach: f32) {
        let left: Marks = self.marks.iter().filter(|mark| !mark.touches(from, to, reach)).cloned().collect();
        if left.len() < self.marks.len() {
            self.change(left);
        }
    }

    fn undo(&mut self) {
        if let Some(marks) = self.before.pop() {
            self.after.push(std::mem::replace(&mut self.marks, marks));
        }
    }

    fn redo(&mut self) {
        if let Some(marks) = self.after.pop() {
            self.before.push(std::mem::replace(&mut self.marks, marks));
        }
    }

    fn full(&self) -> Option<Vec2> {
        match self.view {
            View::Ready(Some(_), full) => full,
            _ => None,
        }
    }
}

fn full(path: &Path) -> Option<(image::RgbaImage, Option<Vec<u8>>)> {
    let _decoding = composer::DECODING.lock().unwrap_or_else(|e| e.into_inner());
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(PIXELS_MAX * 8);
    let (image, colors) = composer::upright(composer::picture_bytes(path)?, limits, PIXELS_MAX)?;
    Some((image.into_rgba8(), colors))
}

fn open(path: &Path) -> (Option<ColorImage>, Option<Vec2>) {
    let Some((image, _)) = full(path) else { return (composer::decode_preview(path, 640), None) };
    let size = vec2(image.width() as f32, image.height() as f32);
    let image = if image.width().max(image.height()) > SHOWN_SIDE {
        image::DynamicImage::ImageRgba8(image).thumbnail(SHOWN_SIDE, SHOWN_SIDE).into_rgba8()
    } else {
        image
    };
    (Some(ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw())), Some(size))
}

fn burn(path: &Path, marks: &[Arc<Mark>]) -> Option<Vec<u8>> {
    use image::ImageEncoder;
    use resvg::{tiny_skia, usvg};
    let (mut image, colors) = full(path)?;
    let (width, height) = image.dimensions();
    let mut svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">"#);
    for mark in marks {
        mark.svg(&mut svg);
    }
    svg.push_str("</svg>");
    let tree = usvg::Tree::from_str(&svg, &drawing::letters(!svg.is_ascii())).ok()?;
    for pixel in image.pixels_mut().filter(|pixel| pixel.0[3] < 255) {
        let [r, g, b, a] = pixel.0;
        let color = tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
        pixel.0 = [color.red(), color.green(), color.blue(), a];
    }
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut tiny_skia::PixmapMut::from_bytes(&mut image, width, height)?);
    for pixel in image.pixels_mut().filter(|pixel| (1..255).contains(&pixel.0[3])) {
        let [r, g, b, a] = pixel.0;
        let color = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, a)?.demultiply();
        pixel.0 = [color.red(), color.green(), color.blue(), a];
    }
    let mut out = vec![];
    let mut encoder = image::codecs::png::PngEncoder::new(&mut out);
    if let Some(colors) = colors {
        let _ = encoder.set_icc_profile(colors);
    }
    encoder.write_image(image.as_raw(), width, height, image::ExtendedColorType::Rgba8).ok()?;
    Some(out)
}

fn save(dir: &Path, work: Vec<(PathBuf, Marks)>) -> Saved {
    let mut made: Vec<(PathBuf, PathBuf)> = vec![];
    for (path, marks) in work {
        match burn(&path, &marks).and_then(|png| Store::save_attachment(dir, &png).ok()) {
            Some(new) => made.push((path, new)),
            None => {
                for (_, new) in &made {
                    let _ = std::fs::remove_file(new);
                }
                return None;
            }
        }
    }
    Some(made)
}

fn round_button(ui: &Ui, center: Pos2, glyph: &str, label: &str, enabled: bool) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(Rect::from_center_size(center, Vec2::splat(36.0)), ui.id().with(label), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let (fill, _) = press_fx(ui, &resp, p().raised);
    let stroke = if resp.has_focus() { Stroke::new(2.0, p().text) } else { Stroke::new(1.0, p().line) };
    ui.painter().circle(center, 18.0, fill, stroke);
    ui.painter().text(center, egui::Align2::CENTER_CENTER, glyph, icon_font(15.0), if enabled { p().text } else { p().faint.gamma_multiply(0.5) });
    resp.on_hover_text(label).clicked()
}

impl Sketch {
    fn new(owner: String, paths: Vec<PathBuf>, at: usize, goal: Goal) -> Self {
        let sheets = paths.into_iter().map(Sheet::new).collect();
        Self { owner, goal, sheets, at, tool: Tool::Draw, ink: RED, live: vec![], typed: None, asking: false, saving: None }
    }

    fn marked(&self) -> bool {
        self.sheets.iter().any(|sheet| !sheet.marks.is_empty())
    }

    fn place(&mut self, ctx: &egui::Context) {
        let Some(typed) = self.typed.take() else { return };
        let sheet = &mut self.sheets[self.at];
        let Some(full) = sheet.full() else { return };
        let text: String = typed.text.trim().chars().filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}')).take(LONGEST).collect();
        let mark = (!text.is_empty()).then(|| {
            let (_, span) = measure(ctx, &text, typed.size);
            let size = typed.size * (full.x / span.x.max(1.0)).min(1.0);
            let (rise, span) = measure(ctx, &text, size);
            let at = typed.at.min((full - span).to_pos2()).max(Pos2::ZERO);
            Arc::new(Mark { ink: self.ink, size, form: Form::Words { text, at, rise, span } })
        });
        let mut marks = sheet.marks.clone();
        match (typed.edits, mark) {
            (Some(at), Some(mark)) => marks[at] = mark,
            (Some(at), None) => {
                marks.remove(at);
            }
            (None, Some(mark)) => marks.push(mark),
            (None, None) => {}
        }
        if marks != sheet.marks {
            sheet.change(marks);
        }
    }

    fn turn(&mut self, ctx: &egui::Context, step: isize) {
        let next = self.at.saturating_add_signed(step).min(self.sheets.len() - 1);
        if next != self.at {
            self.place(ctx);
            self.live.clear();
            self.at = next;
        }
    }

    fn write_at(&mut self, ctx: &egui::Context, at: Pos2, fit: f32) {
        self.place(ctx);
        let found = self.sheets[self.at].marks.iter().enumerate().rev().find_map(|(i, mark)| match &mark.form {
            Form::Words { text, at: corner, span, .. } if Rect::from_min_size(*corner, *span).contains(at) => Some((i, mark.ink, mark.size, text.clone(), *corner)),
            _ => None,
        });
        self.typed = Some(match found {
            Some((i, ink, size, text, at)) => {
                self.ink = ink;
                Typed { text, at, size, edits: Some(i) }
            }
            None => {
                let size = LETTERS / fit;
                let (_, span) = measure(ctx, "x", size);
                Typed { text: String::new(), at: pos2(at.x, (at.y - span.y / 2.0).max(0.0)), size, edits: None }
            }
        });
    }

    fn finish(&mut self, ctx: &egui::Context, fit: f32) {
        let live = std::mem::take(&mut self.live);
        let mark = |form| Mark { ink: self.ink, size: LINE / fit, form };
        match (self.tool, live.as_slice()) {
            (Tool::Draw, [_, ..]) => {
                let mark = mark(Form::Line(curve(&live)));
                self.sheets[self.at].add(mark);
            }
            (Tool::Arrow, [tail, head]) if tail.distance(*head) > 6.0 / fit => {
                let mark = mark(Form::Arrow([*tail, *head]));
                self.sheets[self.at].add(mark);
            }
            (Tool::Text, [at, ..]) => self.write_at(ctx, *at, fit),
            _ => {}
        }
    }

    fn bar(&mut self, ui: &mut Ui, hot: &mut HashMap<&'static str, Rect>) -> bool {
        let room = ui.available_width();
        let named = room >= NAMED_FROM;
        let (wide, dot) = if room < 480.0 { (28.0, 20.0) } else { (32.0, 26.0) };
        let width_id = Id::new("draw-bar-width");
        let known = ui.data(|d| d.get_temp::<f32>(width_id)).unwrap_or(0.0);
        let saving = self.saving.is_some();
        let mut done = false;
        let row = vec2(room, 46.0);
        ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_size(row);
            ui.add_space(((room - known) / 2.0).max(0.0));
            let frame = Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).shadow(pop()).corner_radius(12).inner_margin(Margin::symmetric(8, 6));
            let shown = frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if saving {
                        ui.disable();
                    }
                    let button = |glyph: &str, name: &str, ink: Color32| {
                        let button = if named { egui::Button::new((ico(glyph).color(ink), RichText::new(name).font(medium(13.0)).color(ink))) } else { egui::Button::new(ico(glyph).color(ink)) };
                        button.min_size(vec2(wide, 32.0))
                    };
                    let line = |ui: &mut Ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(11.0, 20.0), Sense::hover());
                        ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(1.0, p().line));
                    };
                    for (tool, glyph, name, spot) in TOOLS {
                        let on = self.tool == tool;
                        let resp = ui.add(button(glyph, name, if on { p().text } else { p().muted }).selected(on).frame_when_inactive(on)).on_hover_text(name);
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, !saving, on, name));
                        hot.insert(spot, resp.rect);
                        if resp.clicked() {
                            self.place(ui.ctx());
                            self.tool = tool;
                        }
                    }
                    line(ui);
                    for (at, (name, color)) in INKS.into_iter().enumerate() {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(dot), Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, !saving, self.ink == at, name));
                        ui.painter().rect_filled(rect, 8, row_fill(ui, &resp, self.ink == at));
                        ui.painter().circle(rect.center(), 7.0, color, Stroke::new(1.0, p().faint));
                        if resp.has_focus() {
                            ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                        }
                        if resp.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            self.ink = at;
                        }
                    }
                    line(ui);
                    let can_undo = self.typed.is_some() || !self.sheets[self.at].before.is_empty();
                    let undo = ui.add_enabled(can_undo, button(icon::ARROW_U_UP_LEFT, "Undo", p().muted).frame_when_inactive(false)).on_hover_text("Undo");
                    undo.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, can_undo, "Undo"));
                    hot.insert("draw-undo", undo.rect);
                    if undo.clicked() {
                        self.place(ui.ctx());
                        self.sheets[self.at].undo();
                    }
                    ui.add_space(6.0);
                    let finish = ui.add(primary_button(if saving { "Saving…" } else { "Done" }).min_size(vec2(76.0, 32.0)));
                    hot.insert("draw-done", finish.rect);
                    done = finish.clicked();
                });
            });
            let width = shown.response.rect.width();
            if (width - known).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(width_id, width));
                ui.ctx().request_discard("the drawing bar is centered");
            }
        });
        done
    }

    fn load(&mut self, ctx: &egui::Context) {
        let sheet = &mut self.sheets[self.at];
        if matches!(sheet.view, View::Waiting) {
            let path = sheet.path.clone();
            sheet.view = View::Loading(spawn_job(ctx, move || guarded(|| open(&path)).unwrap_or((None, None))));
        }
        if let View::Loading(job) = &sheet.view
            && let Some((image, full)) = details::take(job)
        {
            sheet.view = View::Ready(image.map(|image| ctx.load_texture("drawn-on", image, TextureOptions::LINEAR)), full);
        }
    }

    fn stage(&mut self, ui: &mut Ui, height: f32, quiet: bool, hot: &mut HashMap<&'static str, Rect>) {
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let several = self.sheets.len() > 1;
        let inner = area.shrink2(vec2(if several { ARROW_ROOM.min(area.width() / 4.0) } else { 0.0 }, 0.0));
        let shown = match &self.sheets[self.at].view {
            View::Ready(Some(texture), full) => Some((egui::load::SizedTexture::from_handle(texture), *full)),
            View::Ready(None, _) => {
                ui.painter().text(inner.center(), egui::Align2::CENTER_CENTER, "Preview unavailable", egui::FontId::proportional(14.0), p().muted);
                None
            }
            View::Waiting | View::Loading(_) => {
                let width = inner.width().min(inner.height() * 1.6);
                Skeleton::new(ui, ui.id().with(("draw-loading", self.at))).paint(ui, Rect::from_center_size(inner.center(), vec2(width, width / 1.6)), 8.0);
                None
            }
        };
        if let Some((texture, full)) = shown {
            let size = full.unwrap_or(texture.size);
            let fit = (inner.size() / size).min_elem().min((SMALL / size.max_elem()).max(1.0));
            let rect = Rect::from_center_size(inner.center(), size * fit);
            egui::Image::from_texture(texture).paint_at(ui, rect);
            if full.is_some() {
                hot.insert("draw-canvas", rect);
                self.canvas(ui, rect, fit, quiet);
            }
        }
        if several {
            let middle = area.center().y;
            if round_button(ui, pos2(area.left() + 18.0, middle), icon::CARET_LEFT, "Previous picture", self.at > 0 && !quiet) {
                self.turn(ui.ctx(), -1);
            }
            if round_button(ui, pos2(area.right() - 18.0, middle), icon::CARET_RIGHT, "Next picture", self.at + 1 < self.sheets.len() && !quiet) {
                self.turn(ui.ctx(), 1);
            }
        }
    }

    fn canvas(&mut self, ui: &mut Ui, rect: Rect, fit: f32, quiet: bool) {
        let ctx = ui.ctx().clone();
        let cursor = if self.tool == Tool::Text { egui::CursorIcon::Text } else { egui::CursorIcon::Crosshair };
        let resp = ui.interact(rect, ui.id().with("draw-canvas"), Sense::click_and_drag()).on_hover_cursor(cursor);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, !quiet, "Picture to draw on"));
        let on_picture = |at: Pos2| ((rect.clamp(at) - rect.min) / fit).to_pos2();
        let (down, released, origin, moves) = ui.input(|i| {
            let moves: Vec<Pos2> = i.events.iter().filter_map(|event| if let Event::PointerMoved(at) = event { Some(*at) } else { None }).collect();
            (i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.press_origin(), moves)
        });
        let held = resp.is_pointer_button_down_on() && down;
        if quiet {
            self.live.clear();
        } else {
            if self.live.is_empty() {
                let pressed = if held { origin.or(resp.interact_pointer_pos()) } else { resp.interact_pointer_pos().filter(|_| resp.clicked() && released) };
                if let Some(at) = pressed.map(on_picture) {
                    self.live.push(at);
                    if self.tool == Tool::Erase {
                        self.sheets[self.at].erase(at, at, REACH / fit);
                    }
                }
            } else {
                for at in moves.into_iter().map(on_picture) {
                    let last = self.live[self.live.len() - 1];
                    match self.tool {
                        Tool::Draw if last.distance(at) > 2.0 / fit => self.live.push(at),
                        Tool::Arrow => {
                            self.live.truncate(1);
                            self.live.push(at);
                        }
                        Tool::Erase => {
                            self.sheets[self.at].erase(last, at, REACH / fit);
                            self.live = vec![at];
                        }
                        Tool::Draw | Tool::Text => {}
                    }
                }
            }
            if !held && !self.live.is_empty() {
                self.finish(&ctx, fit);
            }
        }
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let hidden = self.typed.as_ref().and_then(|typed| typed.edits);
        for (i, mark) in self.sheets[self.at].marks.iter().enumerate() {
            if hidden != Some(i) {
                mark.paint(&painter, rect.min, fit);
            }
        }
        let form = match (self.tool, self.live.as_slice()) {
            (Tool::Draw, [_, ..]) => Some(Form::Line(curve(&self.live))),
            (Tool::Arrow, [tail, head]) if tail != head => Some(Form::Arrow([*tail, *head])),
            _ => None,
        };
        if let Some(form) = form {
            Mark { ink: self.ink, size: LINE / fit, form }.paint(&painter, rect.min, fit);
        }
        self.type_on(ui, rect, fit, quiet);
    }

    fn type_on(&mut self, ui: &mut Ui, rect: Rect, fit: f32, quiet: bool) {
        let Some(typed) = &mut self.typed else { return };
        let font = marks(typed.size * fit);
        let row = ui.fonts_mut(|fonts| fonts.row_height(&font));
        let at = rect.min + typed.at.to_vec2() * fit;
        let left = at.x.min(rect.right() - 160.0).max(rect.left());
        let spot = Rect::from_min_size(pos2(left, at.y), vec2((rect.right() - left).max(160.0), row));
        let back = halo(self.ink).map_or(Color32::TRANSPARENT, |halo| halo.gamma_multiply(0.6));
        ui.painter().rect(spot.expand(3.0), 4, back, Stroke::new(1.0, INKS[self.ink].1), egui::StrokeKind::Outside);
        let edit = egui::TextEdit::singleline(&mut typed.text)
            .id(Id::new("draw-words"))
            .hint_text("Type, then Return")
            .font(font)
            .text_color(INKS[self.ink].1)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .char_limit(LONGEST)
            .desired_width(f32::INFINITY);
        let resp = ui.new_child(egui::UiBuilder::new().max_rect(spot)).put(spot, edit);
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            self.place(ui.ctx());
        } else if !quiet && ui.memory(|m| m.focused().is_none()) {
            resp.request_focus();
        }
    }
}

impl App {
    pub(super) fn may_draw(&self) -> bool {
        !self.remote_open() && self.draft_key().is_some()
    }

    pub(super) fn draw_on(&mut self, ctx: &egui::Context, owner: &str, path: &Path) {
        let paths = composer::images().get(owner).cloned().unwrap_or_default();
        if let Some(at) = paths.iter().position(|other| other == path) {
            self.open_sketch(ctx, Sketch::new(owner.to_owned(), paths, at, Goal::Replace));
        }
    }

    pub(super) fn draw_copy(&mut self, ctx: &egui::Context, owner: Option<String>, path: PathBuf) {
        if let Some(owner) = owner.or_else(|| self.draft_key().map(str::to_owned)) {
            self.open_sketch(ctx, Sketch::new(owner, vec![path], 0, Goal::Copy));
        }
    }

    pub(super) fn draw_page(&mut self, ctx: &egui::Context, path: PathBuf) {
        match self.draft_key().map(str::to_owned) {
            Some(owner) if self.sketch.is_none() => self.open_sketch(ctx, Sketch::new(owner, vec![path], 0, Goal::Page)),
            _ => drop(std::fs::remove_file(path)),
        }
    }

    fn open_sketch(&mut self, ctx: &egui::Context, sketch: Sketch) {
        ctx.memory_mut(|memory| {
            if let Some(focused) = memory.focused() {
                memory.surrender_focus(focused);
            }
        });
        self.sketch = Some(sketch);
        ctx.request_repaint();
    }

    pub(super) fn sketch_ui(&mut self, ctx: &egui::Context) {
        let Some(mut sketch) = self.sketch.take() else { return };
        (self.focus_composer, self.side_focus_composer) = (false, false);
        let leaving = self.leaving.is_some();
        if self.sketch_frame(ctx, &mut sketch, leaving) {
            self.focus_draft(&sketch.owner);
            ctx.request_repaint();
        } else {
            self.sketch = Some(sketch);
        }
        if !leaving {
            self.escape_text_edit = None;
            ctx.input_mut(|i| {
                let kept = |event: &Event| !matches!(event, Event::Key { .. } | Event::Text(_) | Event::Paste(_) | Event::Copy | Event::Cut | Event::Ime(_));
                i.events.retain(kept);
                i.raw.events.retain(kept);
            });
        }
    }

    fn sketch_frame(&mut self, ctx: &egui::Context, sketch: &mut Sketch, leaving: bool) -> bool {
        if let Some(saved) = sketch.saving.as_ref().and_then(details::take) {
            sketch.saving = None;
            match saved {
                Some(made) => {
                    self.put_back(sketch, made);
                    return true;
                }
                None => self.toast_as(Tone::Bad, "Couldn’t save your marks"),
            }
        }
        sketch.load(ctx);
        let quiet = leaving || sketch.asking || sketch.saving.is_some();
        let mut close = false;
        if !quiet {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) && sketch.typed.take().is_none() {
                close = sketch.live.is_empty();
            }
            if sketch.typed.is_none() {
                let command = Modifiers::COMMAND;
                let (redo, undo) = ctx.input_mut(|i| (i.consume_key(command | Modifiers::SHIFT, Key::Z), i.consume_key(command, Key::Z)));
                if redo {
                    sketch.sheets[sketch.at].redo();
                } else if undo {
                    sketch.sheets[sketch.at].undo();
                }
                let (back, on) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowLeft), i.consume_key(Modifiers::NONE, Key::ArrowRight)));
                if back != on {
                    sketch.turn(ctx, if back { -1 } else { 1 });
                }
            }
        }
        let mut done = false;
        let hot = &mut self.hot;
        let size = ctx.content_rect().size() - Vec2::splat(32.0);
        egui::Modal::new(Id::new("draw-on-picture")).backdrop_color(p().ground.gamma_multiply(0.94)).frame(Frame::NONE).show(ctx, |ui| {
            ui.set_width(size.x.max(100.0));
            ui.spacing_mut().item_spacing.y = 0.0;
            let sheet = &sketch.sheets[sketch.at];
            let row = vec2(ui.available_width(), 28.0);
            ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_size(row);
                let cross = close_button(ui, "Close", false, 28.0);
                hot.insert("draw-close", cross.rect);
                close |= cross.clicked() && !quiet;
                if cfg!(target_os = "macos") && ui.add(secondary_button("Open in Preview")).clicked() {
                    composer::open_in_preview(&sheet.path);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if cfg!(target_os = "macos") {
                        ui.add_space(72.0);
                    }
                    let name = composer::picture_name(&sheet.path);
                    let count = if sketch.sheets.len() > 1 { format!("{} of {} · ", sketch.at + 1, sketch.sheets.len()) } else { String::new() };
                    ui.add(egui::Label::new(RichText::new(format!("{count}{name}")).color(p().muted)).truncate());
                });
            });
            ui.add_space(8.0);
            if sheet.full().is_some() {
                done = sketch.bar(ui, hot) && !quiet;
            } else {
                ui.add_space(46.0);
            }
            ui.add_space(12.0);
            sketch.stage(ui, (size.y - 126.0).max(40.0), quiet, hot);
            ui.add_space(12.0);
            let (dots, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            let count = sketch.sheets.len();
            for at in (0..count).filter(|_| count > 1) {
                let x = dots.center().x + (at as f32 - (count - 1) as f32 / 2.0) * 14.0;
                ui.painter().circle_filled(pos2(x, dots.center().y), 3.0, if at == sketch.at { p().text } else { p().faint.gamma_multiply(0.5) });
            }
        });
        if close {
            sketch.place(ctx);
            if sketch.marked() {
                sketch.asking = true;
            } else {
                self.forget_page(sketch);
                return true;
            }
        }
        if done {
            sketch.place(ctx);
            let work: Vec<(PathBuf, Marks)> = sketch.sheets.iter().filter(|sheet| !sheet.marks.is_empty()).map(|sheet| (sheet.path.clone(), sheet.marks.clone())).collect();
            if work.is_empty() {
                if sketch.goal == Goal::Page {
                    composer::paste_file(sketch.owner.clone(), sketch.sheets[0].path.clone());
                }
                return true;
            }
            let dir = self.core.store.dir().to_path_buf();
            sketch.saving = Some(spawn_job(ctx, move || guarded(|| save(&dir, work)).flatten()));
        }
        sketch.asking && self.throw_away(ctx, sketch)
    }

    fn throw_away(&mut self, ctx: &egui::Context, sketch: &mut Sketch) -> bool {
        let modal = dialog(ctx, Id::new(THROW_AWAY)).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(220.0, 340.0));
            ui.add(egui::Label::new(RichText::new("Throw away your marks?").font(medium(16.0)).color(p().text)).wrap());
            ui.add_space(20.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let keep = ui.add(primary_button("Keep drawing").min_size(vec2(0.0, 32.0)));
                let toss = ui.add(secondary_button("Throw away").min_size(vec2(0.0, 32.0)));
                if !keep.has_focus() && !toss.has_focus() {
                    keep.request_focus();
                }
                self.hot.insert("draw-keep", keep.rect);
                self.hot.insert("draw-toss", toss.rect);
                (keep.clicked(), toss.clicked())
            })
            .inner
        });
        let (keep, toss) = modal.inner;
        if toss {
            self.forget_page(sketch);
        } else if keep || modal.should_close() {
            sketch.asking = false;
        }
        toss
    }

    fn forget_page(&self, sketch: &Sketch) {
        if sketch.goal == Goal::Page {
            let _ = std::fs::remove_file(&sketch.sheets[0].path);
        }
    }

    fn put_back(&mut self, sketch: &Sketch, made: Vec<(PathBuf, PathBuf)>) {
        for (old, new) in made {
            for full in self.pastes.values_mut().chain(self.side_pastes.values_mut()).filter(|full| Path::new(full) == old) {
                *full = new.to_string_lossy().into_owned();
            }
            if sketch.goal != Goal::Replace {
                composer::paste_file(sketch.owner.clone(), new);
                continue;
            }
            let mut images = composer::images();
            match images.get_mut(&sketch.owner).and_then(|paths| paths.iter_mut().find(|path| **path == old)) {
                Some(path) => *path = new,
                None => drop(std::fs::remove_file(new)),
            }
        }
        self.forget_page(sketch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> Arc<crate::core::tests::TestDir> {
        let dir = crate::core::tests::TestDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        dir
    }

    fn picture(path: &Path, width: u32, height: u32) {
        image::RgbaImage::from_pixel(width, height, image::Rgba([90, 90, 90, 255])).save(path).unwrap();
    }

    fn line(ink: usize, from: Pos2, to: Pos2) -> Mark {
        Mark { ink, size: 10.0, form: Form::Line(curve(&[from, to])) }
    }

    fn rgba(ink: usize) -> [u8; 4] {
        INKS[ink].1.to_array()
    }

    struct Desk {
        app: App,
        ctx: egui::Context,
        thread: String,
        pointer: Pos2,
        dir: Arc<crate::core::tests::TestDir>,
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            composer::take_images(Some(&self.thread));
        }
    }

    impl Desk {
        fn new(pictures: usize) -> Self {
            let dir = room();
            let store = Store::open(dir.0.clone());
            let lock = store.lock().unwrap();
            let mut app = App::new(Core::new(store, || {}), lock, Default::default());
            let project = app.core.open_project(&dir.0.to_string_lossy());
            let thread = app.core.new_thread(&project, Provider::Claude, "default", None);
            app.core.edit(&thread, |t| t.status = Status::Running);
            app.open_thread(project, thread.clone());
            app.sync_draft();
            for i in 0..pictures {
                let path = dir.0.join(format!("{i}.png"));
                picture(&path, 300, 120);
                composer::add_image(&thread, path);
            }
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            Self { app, ctx, thread, pointer: Pos2::ZERO, dir }
        }

        fn frame(&mut self, events: Vec<Event>) {
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
            let mut input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            eframe::App::raw_input_hook(&mut self.app, &self.ctx, &mut input);
            let app = &mut self.app;
            let _ = self.ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest()));
        }

        fn press(&mut self, key: Key, modifiers: Modifiers) {
            self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
            self.frame(vec![]);
        }

        fn until(&mut self, ready: impl Fn(&App) -> bool) {
            for _ in 0..500 {
                self.frame(vec![]);
                if ready(&self.app) {
                    self.frame(vec![]);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("never ready");
        }

        fn open(&mut self, at: usize) {
            let path = self.paths()[at].clone();
            let (ctx, thread) = (self.ctx.clone(), self.thread.clone());
            self.app.draw_on(&ctx, &thread, &path);
            self.until(|app| app.sketch.as_ref().is_some_and(|sketch| sketch.sheets[sketch.at].full().is_some()));
        }

        fn button(&mut self, pressed: bool) {
            let pos = self.pointer;
            self.frame(vec![Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }

        fn go(&mut self, to: Pos2) {
            self.pointer = to;
            self.frame(vec![Event::PointerMoved(to)]);
        }

        fn drag(&mut self, from: Vec2, to: Vec2) {
            let canvas = self.app.hot["draw-canvas"];
            self.go(canvas.min + canvas.size() * from);
            self.button(true);
            self.go(canvas.min + canvas.size() * (from + to) / 2.0);
            self.go(canvas.min + canvas.size() * to);
            self.button(false);
            self.frame(vec![]);
        }

        fn click(&mut self, name: &str) {
            let at = self.app.hot[name].center();
            self.go(at);
            self.button(true);
            self.button(false);
            self.frame(vec![]);
        }

        fn marks(&self) -> usize {
            let sketch = self.app.sketch.as_ref().unwrap();
            sketch.sheets[sketch.at].marks.len()
        }

        fn paths(&self) -> Vec<PathBuf> {
            composer::images().get(&self.thread).cloned().unwrap_or_default()
        }

        fn queue(&self) -> Vec<String> {
            self.app.core.lock().thread(&self.thread).unwrap().queue.clone()
        }
    }

    #[test]
    fn clicking_to_type_leaves_the_picture_where_it_was() {
        let mut desk = Desk::new(1);
        desk.open(0);
        let before = desk.app.hot["draw-canvas"];
        desk.click("draw-text");
        for spot in [vec2(0.5, 0.05), vec2(0.3, 0.9)] {
            desk.go(before.min + before.size() * spot);
            desk.button(true);
            desk.button(false);
            desk.frame(vec![]);
            desk.frame(vec![]);
            assert!(desk.app.sketch.as_ref().unwrap().typed.is_some());
            assert_eq!(desk.app.hot["draw-canvas"], before);
        }
    }

    #[test]
    fn a_mark_is_burned_in_at_the_right_place_and_the_original_stays() {
        let dir = room();
        let path = dir.0.join("wide.png");
        picture(&path, 300, 120);
        let original = std::fs::read(&path).unwrap();
        let arrow = Mark { ink: 0, size: 6.0, form: Form::Arrow([pos2(20.0, 100.0), pos2(120.0, 100.0)]) };
        let dot = Mark { ink: 3, size: 10.0, form: Form::Line(curve(&[pos2(280.0, 20.0)])) };
        let out = burn(&path, &[Arc::new(line(1, pos2(50.0, 40.0), pos2(250.0, 40.0))), Arc::new(arrow), Arc::new(dot)]).unwrap();
        let out = image::load_from_memory(&out).unwrap().into_rgba8();
        assert_eq!(out.dimensions(), (300, 120));
        assert_eq!(out.get_pixel(150, 40).0, rgba(1));
        assert_eq!(out.get_pixel(150, 60).0, [90, 90, 90, 255]);
        assert_eq!(out.get_pixel(40, 40).0, [90, 90, 90, 255]);
        assert_eq!(out.get_pixel(60, 100).0, rgba(0));
        assert_eq!(out.get_pixel(280, 20).0, rgba(3));
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn an_arrow_head_grows_with_the_line_and_not_the_length() {
        let barb = |size: f32, length: f32| {
            let lines = Mark { ink: 0, size, form: Form::Arrow([Pos2::ZERO, pos2(length, 0.0)]) }.lines();
            lines[1][0].distance(lines[1][1])
        };
        assert!((barb(4.0, 100.0) - barb(4.0, 900.0)).abs() < 0.01);
        assert!((barb(8.0, 100.0) - 2.0 * barb(4.0, 100.0)).abs() < 0.01);
    }

    #[test]
    fn typed_words_with_markup_are_drawn() {
        let dir = room();
        let path = dir.0.join("words.png");
        picture(&path, 300, 120);
        let words = |text: &str| {
            let form = Form::Words { text: text.into(), at: pos2(10.0, 30.0), rise: 38.0, span: vec2(200.0, 48.0) };
            let out = burn(&path, &[Arc::new(Mark { ink: 1, size: 40.0, form })]).unwrap();
            let out = image::load_from_memory(&out).unwrap().into_rgba8();
            out.enumerate_pixels().filter(|(_, _, pixel)| pixel.0 == rgba(1)).map(|(x, y, _)| (x, y)).collect::<Vec<_>>()
        };
        let (short, long) = (words("<"), words("<&\"</text>"));
        assert!(!short.is_empty() && long.len() > short.len());
        assert!(long.iter().all(|(x, y)| *x >= 8 && (28..82).contains(y)), "{long:?}");
    }

    #[test]
    fn a_turned_photo_comes_out_the_right_way_up() {
        use image::ImageEncoder;
        let dir = room();
        let path = dir.0.join("phone.jpg");
        let photo = image::RgbImage::from_fn(64, 32, |x, _| image::Rgb(if x < 32 { [220, 20, 20] } else { [20, 20, 220] }));
        let mut bytes = vec![];
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95);
        encoder.set_exif_metadata(vec![0x49, 0x49, 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        encoder.write_image(photo.as_raw(), 64, 32, image::ExtendedColorType::Rgb8).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(open(&path).1, Some(vec2(32.0, 64.0)));
        assert_eq!(composer::upright_size(&bytes), Some([32, 64]));
        assert_eq!(composer::decode_preview(&path, 640).unwrap().size, [32, 64]);
        let out = burn(&path, &[Arc::new(line(3, pos2(4.0, 32.0), pos2(28.0, 32.0)))]).unwrap();
        let out = image::load_from_memory(&out).unwrap().into_rgba8();
        assert_eq!(out.dimensions(), (32, 64));
        assert!(out.get_pixel(16, 8).0[0] > 150 && out.get_pixel(16, 56).0[2] > 150);
        assert_eq!(out.get_pixel(16, 32).0, rgba(3));
    }

    #[test]
    fn a_picture_that_cannot_be_drawn_on_is_only_shown() {
        let dir = room();
        let path = dir.0.join("moving.gif");
        std::fs::write(&path, b"GIF89a\x01\x00\x01\x00\x00\x00\x00;").unwrap();
        let (image, size) = open(&path);
        assert!(image.is_none() && size.is_none());
        let still = dir.0.join("still.png");
        picture(&still, 300, 120);
        let read = |most| composer::upright(std::fs::read(&still).unwrap(), image::Limits::default(), most).is_some();
        assert!(read(36_000) && !read(35_999));
    }

    #[test]
    fn erase_undo_and_redo_keep_their_order() {
        let mut sheet = Sheet::new("a.png".into());
        let (top, low) = (line(0, pos2(0.0, 10.0), pos2(100.0, 10.0)), line(1, pos2(0.0, 80.0), pos2(100.0, 80.0)));
        sheet.add(top.clone());
        sheet.add(low.clone());
        sheet.erase(pos2(50.0, 40.0), pos2(50.0, 45.0), 8.0);
        assert_eq!((sheet.marks.len(), sheet.before.len()), (2, 2));
        sheet.erase(pos2(50.0, -40.0), pos2(50.0, 40.0), 8.0);
        assert_eq!(sheet.marks, [Arc::new(low.clone())]);
        sheet.undo();
        assert_eq!(sheet.marks, [Arc::new(top.clone()), Arc::new(low)]);
        sheet.undo();
        assert_eq!(sheet.marks, [Arc::new(top.clone())]);
        sheet.redo();
        sheet.redo();
        assert_eq!(sheet.marks.len(), 1);
        assert_ne!(sheet.marks, [Arc::new(top.clone())]);
        sheet.undo();
        sheet.add(top);
        sheet.redo();
        assert_eq!(sheet.marks.len(), 3);
    }

    #[test]
    fn done_puts_the_marked_picture_in_the_same_place() {
        let mut desk = Desk::new(3);
        let before = desk.paths();
        let original = std::fs::read(&before[1]).unwrap();
        desk.open(1);
        desk.drag(vec2(0.2, 0.5), vec2(0.8, 0.5));
        assert_eq!(desk.marks(), 1);
        desk.press(Key::Z, Modifiers::COMMAND);
        assert_eq!(desk.marks(), 0);
        desk.press(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(desk.marks(), 1);
        desk.click("draw-done");
        desk.until(|app| app.sketch.is_none());
        let after = desk.paths();
        assert_eq!((after.len(), &after[0], &after[2]), (3, &before[0], &before[2]));
        assert_ne!(after[1], before[1]);
        assert!(after[1].starts_with(desk.dir.0.join("attachments")));
        let out = image::open(&after[1]).unwrap().into_rgba8();
        assert_eq!((out.dimensions(), out.get_pixel(150, 60).0), ((300, 120), rgba(RED)));
        assert_eq!(std::fs::read(&before[1]).unwrap(), original);
    }

    #[test]
    fn done_without_marks_changes_nothing() {
        let mut desk = Desk::new(1);
        let before = desk.paths();
        desk.open(0);
        desk.click("draw-done");
        assert!(desk.app.sketch.is_none());
        assert_eq!(desk.paths(), before);
    }

    #[test]
    fn a_picture_removed_while_saving_is_not_put_back() {
        let mut desk = Desk::new(2);
        let before = desk.paths();
        let sketch = Sketch::new(desk.thread.clone(), before.clone(), 0, Goal::Replace);
        let made = save(&desk.dir.0, vec![(before[0].clone(), vec![Arc::new(line(1, pos2(10.0, 10.0), pos2(90.0, 10.0)))])]).unwrap();
        let new = made[0].1.clone();
        assert!(new.exists());
        composer::images().get_mut(&desk.thread).unwrap().remove(0);
        desk.app.put_back(&sketch, made);
        assert_eq!(desk.paths(), before[1..].to_vec());
        assert!(!new.exists() && before[0].exists());
    }

    #[test]
    fn a_failed_save_keeps_the_marks() {
        let mut desk = Desk::new(1);
        let before = desk.paths();
        desk.open(0);
        desk.drag(vec2(0.2, 0.5), vec2(0.8, 0.5));
        std::fs::remove_file(&before[0]).unwrap();
        desk.click("draw-done");
        desk.until(|app| app.sketch.as_ref().is_some_and(|sketch| sketch.saving.is_none()));
        assert_eq!((desk.marks(), desk.paths()), (1, before));
        assert!(desk.app.shown_toast("Couldn’t save your marks"));
    }

    #[test]
    fn no_key_reaches_the_message_while_drawing() {
        let mut desk = Desk::new(1);
        desk.app.draft = "hello".into();
        desk.open(0);
        desk.press(Key::Enter, Modifiers::NONE);
        desk.press(Key::Enter, Modifiers::COMMAND);
        desk.frame(vec![Event::Text("x".into())]);
        assert!(desk.queue().is_empty());
        assert_eq!((desk.app.draft.as_str(), desk.marks()), ("hello", 0));

        desk.click("draw-text");
        desk.drag(vec2(0.2, 0.5), vec2(0.2, 0.5));
        desk.frame(vec![]);
        desk.frame(vec![Event::Text("look <here>".into())]);
        desk.press(Key::Enter, Modifiers::NONE);
        assert_eq!(desk.marks(), 1);
        assert!(desk.queue().is_empty() && desk.app.draft == "hello");

        desk.press(Key::Escape, Modifiers::NONE);
        assert!(desk.app.sketch.as_ref().unwrap().asking);
        desk.press(Key::Escape, Modifiers::NONE);
        assert!(!desk.app.sketch.as_ref().unwrap().asking);
        desk.press(Key::Z, Modifiers::COMMAND);
        desk.press(Key::Escape, Modifiers::NONE);
        assert!(desk.app.sketch.is_none());
        assert!(desk.queue().is_empty());

        desk.frame(vec![]);
        desk.frame(vec![]);
        desk.press(Key::Enter, Modifiers::NONE);
        assert_eq!(desk.queue(), ["hello"]);
    }
}

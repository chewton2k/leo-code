use super::*;
use eframe::egui::{ColorImage, Id, Rect, TextureHandle, TextureOptions, Vec2};

const SOURCE: usize = 16 * 1024;
const PIXELS: f32 = 2048.0 * 2048.0;
const SIDE: f32 = 8192.0;
const KEPT_BYTES: usize = 64 * 1024 * 1024;
const KEPT: usize = 400;
const AT_ONCE: usize = 2;
const STUCK: usize = 4;
const DASHES: f32 = 500_000.0;
const PATIENCE: Duration = Duration::from_secs(10);
const STACK: usize = 8 * 1024 * 1024;
const FORMULA: f32 = 21.0;
const PADDING: f32 = 14.0;
const TALLEST: f32 = 1400.0;
const WIDEST_FORMULA: f32 = 20_000.0;
const WIDE_LETTERS: &str = "/System/Library/Fonts/Supplemental/Arial Unicode.ttf";
const MEMORY: usize = 128 * 1024 * 1024;
const PELE: &str = include_str!("../../vendor/pele/pele.js");

const MISTAKE: &str = "This diagram has a mistake, so here is its code.";
const TOO_BIG: &str = "This diagram is too big to draw, so here is its code.";
const FAILED: &str = "This diagram can't be drawn, so here is its code.";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Subject {
    Diagram,
    Formula,
}

pub(super) enum Shown {
    Drawn,
    Code { again: bool, note: &'static str },
}

#[derive(Clone)]
struct Drawn {
    image: Arc<ColorImage>,
    texture: TextureHandle,
    size: Vec2,
}

enum Look {
    Wait(Option<Vec2>),
    Ready(Drawn),
    No(&'static str),
}

type Outcome = Result<(ColorImage, Vec2), &'static str>;

enum State {
    Idle,
    Working(std::thread::JoinHandle<Outcome>, Instant),
    Ready(Drawn),
    No(&'static str),
}

struct Entry {
    state: State,
    size: Option<Vec2>,
    seen: u64,
}

impl Entry {
    fn bytes(&self) -> usize {
        match &self.state {
            State::Ready(drawn) => drawn.image.pixels.len() * 4,
            _ => 0,
        }
    }
}

type Drawings = Arc<Mutex<HashMap<(Subject, String, bool), Entry>>>;

pub(super) fn subject(mark: &str) -> Option<Subject> {
    match mark.to_ascii_lowercase().as_str() {
        "mermaid" => Some(Subject::Diagram),
        "math" => Some(Subject::Formula),
        _ => None,
    }
}

fn look(ctx: &egui::Context, subject: Subject, source: &str) -> Look {
    if source.len() > SOURCE {
        return Look::No(TOO_BIG);
    }
    let drawings = ctx.data_mut(|data| data.get_temp_mut_or_default::<Drawings>(Id::new("drawings")).clone());
    let mut all = drawings.lock().unwrap_or_else(|e| e.into_inner());
    let frame = ctx.cumulative_frame_nr();
    let busy = all.values().filter(|entry| matches!(&entry.state, State::Working(_, since) if since.elapsed() < PATIENCE)).count();
    let stuck = all.values().filter(|entry| matches!(&entry.state, State::Working(_, since) if since.elapsed() >= PATIENCE)).count();
    let entry = all.entry((subject, source.to_owned(), is_light())).or_insert(Entry { state: State::Idle, size: None, seen: frame });
    entry.seen = frame;
    if matches!(entry.state, State::Idle) && busy < AT_ONCE && stuck < STUCK {
        entry.state = start(subject, source.to_owned(), Inks::new(is_light()));
        ctx.request_repaint();
    }
    let look = match &entry.state {
        State::Working(_, since) if since.elapsed() >= PATIENCE => Look::No(FAILED),
        State::Idle if stuck >= STUCK => Look::No(FAILED),
        State::Idle | State::Working(..) => Look::Wait(entry.size),
        State::Ready(drawn) => {
            entry.size = Some(drawn.size);
            Look::Ready(drawn.clone())
        }
        State::No(note) => Look::No(note),
    };
    evict(&mut all, frame, KEPT_BYTES);
    look
}

fn evict<K: std::hash::Hash + Eq>(all: &mut HashMap<K, Entry>, frame: u64, cap: usize) {
    if all.len() > KEPT {
        all.retain(|_, entry| entry.seen + 1 >= frame || matches!(entry.state, State::Working(..)));
    }
    let mut total: usize = all.values().map(Entry::bytes).sum();
    if total <= cap {
        return;
    }
    let mut unseen: Vec<&mut Entry> = all.values_mut().filter(|entry| entry.seen + 1 < frame && entry.bytes() > 0).collect();
    unseen.sort_by_key(|entry| entry.seen);
    for entry in unseen {
        if total <= cap {
            break;
        }
        total -= entry.bytes();
        entry.state = State::Idle;
    }
}

pub(super) fn collect(ctx: &egui::Context) {
    let Some(drawings) = ctx.data(|data| data.get_temp::<Drawings>(Id::new("drawings"))) else { return };
    let mut all = drawings.lock().unwrap_or_else(|e| e.into_inner());
    for entry in all.values_mut() {
        let State::Working(job, since) = &entry.state else { continue };
        if !job.is_finished() {
            ctx.request_repaint_after(if since.elapsed() < PATIENCE { Duration::from_millis(50) } else { Duration::from_secs(1) });
            continue;
        }
        let State::Working(job, _) = std::mem::replace(&mut entry.state, State::Idle) else { unreachable!() };
        entry.state = match job.join().unwrap_or(Err(FAILED)) {
            Ok((image, size)) => {
                let image = Arc::new(image);
                let texture = ctx.load_texture("drawing", image.clone(), TextureOptions::LINEAR);
                State::Ready(Drawn { image, texture, size })
            }
            Err(note) => State::No(note),
        };
    }
    evict(&mut all, ctx.cumulative_frame_nr(), KEPT_BYTES);
}

fn start(subject: Subject, source: String, inks: Inks) -> State {
    let since = Instant::now();
    let spawned = std::thread::Builder::new().name("drawing".into()).stack_size(STACK).spawn(move || {
        let outcome = std::panic::catch_unwind(|| draw(subject, &source, &inks)).unwrap_or(Err(FAILED));
        if since.elapsed() >= PATIENCE { Err(FAILED) } else { outcome }
    });
    match spawned {
        Ok(job) => State::Working(job, since),
        Err(_) => State::No(FAILED),
    }
}

fn draw(subject: Subject, source: &str, inks: &Inks) -> Outcome {
    let (svg, scale) = match subject {
        Subject::Diagram => (diagram(source, inks)?, 2.0),
        Subject::Formula => (formula(source, inks)?, 3.0),
    };
    let (image, size) = raster(&svg, scale, !source.is_ascii())?;
    if subject == Subject::Formula && (size.x > WIDEST_FORMULA || size.y > TALLEST) {
        return Err(FAILED);
    }
    Ok((image, size))
}

pub(crate) fn diagram_svg(source: &str, light: bool) -> Result<String, &'static str> {
    if source.len() > SOURCE {
        return Err(TOO_BIG);
    }
    let (source, inks) = (source.to_owned(), Inks::new(light));
    std::thread::Builder::new().name("drawing".into()).stack_size(STACK).spawn(move || diagram(&source, &inks))
        .ok().and_then(|job| job.join().ok()).unwrap_or(Err(FAILED))
}

fn diagram(source: &str, inks: &Inks) -> Result<String, &'static str> {
    let runtime = rquickjs::Runtime::new().map_err(|_| FAILED)?;
    runtime.set_memory_limit(MEMORY);
    runtime.set_max_stack_size(STACK / 2);
    let deadline = Instant::now() + PATIENCE;
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
    let context = rquickjs::Context::full(&runtime).map_err(|_| FAILED)?;
    let drawn: String = context.with(|ctx| {
        ctx.eval::<(), _>(PELE)?;
        let draw: rquickjs::Function = ctx.eval(include_str!("diagram.js"))?;
        draw.call((source, serde_json::json!(inks.vars).to_string(), rquickjs::Function::new(ctx.clone(), letter_widths()?)?))
    }).map_err(|_: rquickjs::Error| FAILED)?;
    match drawn.as_str() {
        svg if svg.starts_with('<') => Ok(inks.recolor(svg)),
        "syntax" | "semantic" | "unsupported-diagram" => Err(MISTAKE),
        "limit" => Err(TOO_BIG),
        _ => Err(FAILED),
    }
}

fn letter_widths() -> rquickjs::Result<impl Fn(String, f64, u32) -> f64> {
    let [regular, medium] = INTER.map(|face| ttf_parser::Face::parse(face, 0).ok());
    let (regular, medium) = regular.zip(medium).ok_or(rquickjs::Error::Unknown)?;
    Ok(move |text: String, size: f64, style: u32| {
        let face = if style & 1 == 1 { &medium } else { &regular };
        let wide = f64::from(face.units_per_em());
        let units: f64 = text.chars().map(|letter| face.glyph_index(letter).and_then(|glyph| face.glyph_hor_advance(glyph)).map_or(wide, f64::from)).sum();
        units / wide * size
    })
}

fn formula(source: &str, inks: &Inks) -> Result<String, &'static str> {
    let nodes = ratex_parser::parse(source).map_err(|_| FAILED)?;
    let ink = ratex_types::Color::parse(&inks.text).ok_or(FAILED)?;
    let boxes = ratex_layout::layout(&nodes, &ratex_layout::LayoutOptions::default().with_color(ink));
    ratex_layout::validate_layout(&boxes).map_err(|_| FAILED)?;
    let list = ratex_layout::to_display_list(&boxes);
    let options = ratex_svg::SvgOptions { font_size: f64::from(FORMULA), padding: 2.0, embed_glyphs: true, ..Default::default() };
    Ok(ratex_svg::render_to_svg(&list, &options))
}

pub(super) fn letters(wide_letters: bool) -> resvg::usvg::Options<'static> {
    use resvg::usvg;
    let mut options = usvg::Options {
        font_family: "Inter".into(),
        image_href_resolver: usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) },
        ..Default::default()
    };
    let fonts = options.fontdb_mut();
    for face in INTER {
        fonts.load_font_data(face.to_vec());
    }
    if wide_letters {
        if let Some(emoji) = egui::FontDefinitions::default().font_data.get("NotoEmoji-Regular") {
            fonts.load_font_data(emoji.font.to_vec());
        }
        if let Ok(letters) = std::fs::read(WIDE_LETTERS) {
            fonts.load_font_data(letters);
        }
    }
    fonts.set_serif_family("Inter");
    fonts.set_sans_serif_family("Inter");
    fonts.set_monospace_family("Inter");
    options
}

fn dashes(group: &resvg::usvg::Group) -> f32 {
    use resvg::usvg::Node;
    group.children().iter().map(|node| match node {
        Node::Group(group) => dashes(group),
        Node::Text(text) => dashes(text.flattened()),
        Node::Path(path) => path.stroke().and_then(|stroke| stroke.dasharray()).map_or(0.0, |dash| {
            let length: f32 = path.data().points().windows(2).map(|pair| pair[0].distance(pair[1])).sum();
            length / dash.iter().sum::<f32>() * dash.len() as f32
        }),
        Node::Image(_) => 0.0,
    }).sum()
}

fn raster(svg: &str, scale: f32, wide_letters: bool) -> Outcome {
    use resvg::{tiny_skia, usvg};
    let options = letters(wide_letters);
    let tree = usvg::Tree::from_str(svg, &options).map_err(|_| FAILED)?;
    if dashes(tree.root()) > DASHES {
        return Err(TOO_BIG);
    }
    let (width, height) = (tree.size().width(), tree.size().height());
    let scale = scale.min((PIXELS / (width * height)).sqrt()).min(SIDE / width.max(height));
    let side = |length: f32| (length * scale).floor().clamp(1.0, SIDE) as u32;
    let mut pixels = tiny_skia::Pixmap::new(side(width), side(height)).ok_or(FAILED)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixels.as_mut());
    let image = ColorImage::from_rgba_premultiplied([pixels.width() as usize, pixels.height() as usize], pixels.data());
    Ok((image, egui::vec2(width, height)))
}

pub(super) fn hex(color: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

fn rgb(color: &str) -> Option<[u8; 3]> {
    let color = color.to_ascii_lowercase();
    let parts = |name: &str| -> Option<[f32; 3]> {
        let inside = color.strip_prefix(name)?.split_once('(')?.1.strip_suffix(')')?;
        let mut parts = inside.split([',', ' ', '/']).filter(|part| !part.is_empty())
            .map(|part| part.trim_end_matches(|c: char| c == '%' || c.is_ascii_alphabetic()).parse::<f32>().ok());
        Some([parts.next()??, parts.next()??, parts.next()??])
    };
    if let Some([hue, strength, light]) = parts("hsl") {
        let (strength, light) = (strength / 100.0, light / 100.0);
        let spread = strength * light.min(1.0 - light);
        return Some([0.0, 8.0, 4.0].map(|offset| {
            let at = (offset + hue / 30.0).rem_euclid(12.0);
            ((light - spread * (at - 3.0).min(9.0 - at).clamp(-1.0, 1.0)) * 255.0).round() as u8
        }));
    }
    if let Some(parts) = parts("rgb") {
        return Some(parts.map(|part| part.round() as u8));
    }
    let color = ratex_types::Color::parse(&color)?;
    Some([color.r, color.g, color.b].map(|part| (part * 255.0).round() as u8))
}

fn hue(color: [u8; 3]) -> Option<f32> {
    let [most, least] = [color.iter().max()?, color.iter().min()?];
    (most - least > 16).then(|| egui::ecolor::Hsva::from_srgb(color).h)
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Words,
    Line,
    Fill,
}

const DIM: f32 = 0.45;

struct Inks {
    page: String,
    text: String,
    line: String,
    fill: String,
    vars: HashMap<String, String>,
    hues: [(f32, String, String); 8],
    series: [(String, String); 8],
}

impl Inks {
    fn new(light: bool) -> Self {
        let colors = palette(light);
        let mix = |color: Color32, much: f32| hex(colors.page.lerp_to_gamma(color, much));
        let (text, line, fill) = (hex(colors.text), hex(colors.faint), hex(colors.tint));
        let hues = author_hues(light).map(|color| (hue([color.r(), color.g(), color.b()]).unwrap_or_default(), hex(color), mix(color, 0.25)));
        let mut vars: HashMap<String, String> = [
            ("bg", hex(colors.page)),
            ("fg", text.clone()),
            ("fg-on-light", text.clone()),
            ("fg-on-dark", text.clone()),
            ("muted", line.clone()),
            ("line", line.clone()),
            ("surface", fill.clone()),
            ("surface-alt", mix(colors.tint, 0.5)),
            ("border", mix(colors.faint, 0.5)),
            ("accent", mix(chart_hues(light)[0], DIM)),
            ("critical", mix(colors.bad, DIM)),
            ("radius", "6px".into()),
            ("font", "Inter, -apple-system, sans-serif".into()),
            ("font-mono", "Inter, -apple-system, sans-serif".into()),
            ("title-weight", "500".into()),
            ("heading-weight", "500".into()),
            ("bold-weight", "500".into()),
        ].map(|(name, value)| (format!("--pele-{name}"), value)).into();
        let series = chart_hues(light).map(|color| (mix(color, DIM), hex(color)));
        vars.extend(series.iter().enumerate().map(|(at, (dim, _))| (format!("--pele-series-{}", at + 1), dim.clone())));
        Self { page: hex(colors.page), text, line, fill, vars, hues, series }
    }

    fn swap(&self, color: &str, role: Role) -> String {
        let color = color.trim();
        if role == Role::Words && color == self.page {
            return self.text.clone();
        }
        if role == Role::Line
            && let Some((_, bright)) = self.series.iter().find(|(dim, _)| dim == color)
        {
            return bright.clone();
        }
        let ours = || self.vars.values().chain(self.hues.iter().flat_map(|hue| [&hue.1, &hue.2])).chain(self.series.iter().map(|hue| &hue.1)).any(|own| own == color);
        if color.is_empty() || matches!(color, "none" | "transparent" | "currentColor") || color.starts_with("url(") || ours() {
            return color.to_owned();
        }
        if role == Role::Words {
            return self.text.clone();
        }
        let Some(hue) = rgb(color).and_then(hue) else {
            return if role == Role::Fill { self.fill.clone() } else { self.line.clone() };
        };
        let apart = |other: f32| (other - hue).abs().min(1.0 - (other - hue).abs());
        let near = self.hues.iter().min_by(|a, b| apart(a.0).total_cmp(&apart(b.0))).unwrap_or(&self.hues[0]);
        if role == Role::Fill { near.2.clone() } else { near.1.clone() }
    }

    fn recolor(&self, svg: &str) -> String {
        let mut out = String::with_capacity(svg.len() + 64);
        for (index, part) in svg.split('<').enumerate() {
            if index == 0 {
                continue;
            }
            out.push('<');
            let (mut tag, text) = part.split_at(part.find('>').unwrap_or(part.len()));
            let words = tag.starts_with("text") || tag.starts_with("tspan") || tag.starts_with("g ") && tag.contains("text-anchor");
            while let Some((at, name)) = [" fill=\"", " stroke=\""].into_iter().filter_map(|name| Some((tag.find(name)?, name))).min() {
                let from = at + name.len();
                let to = tag[from..].find('"').map_or(tag.len(), |length| from + length);
                let role = if words { Role::Words } else if name == " fill=\"" { Role::Fill } else { Role::Line };
                out.push_str(&tag[..from]);
                out.push_str(&self.swap(&tag[from..to], role));
                tag = &tag[to..];
            }
            out.push_str(tag);
            out.push_str(text);
        }
        out
    }
}

pub(super) fn show(ui: &mut Ui, subject: Subject, source: &str, id: Id) -> Shown {
    let as_code = id.with("as-code");
    if ui.data(|data| data.get_temp(as_code)).unwrap_or(false) {
        return Shown::Code { again: true, note: "" };
    }
    let (size, drawn) = match look(ui.ctx(), subject, source) {
        Look::Wait(None) => return Shown::Code { again: false, note: "" },
        Look::No(note) => return Shown::Code { again: false, note: if subject == Subject::Diagram { note } else { "" } },
        Look::Wait(Some(size)) => (size, None),
        Look::Ready(drawn) => (drawn.size, Some(drawn)),
    };
    let room = ui.available_width();
    let paint = |ui: &Ui, area: Rect, size: Vec2| {
        if let Some(drawn) = &drawn {
            egui::Image::from_texture(&drawn.texture).paint_at(ui, Rect::from_center_size(area.center(), size));
        }
    };
    if subject == Subject::Formula {
        let size = size * (egui::TextStyle::Body.resolve(ui.style()).size / DEFAULT_TRANSCRIPT_SIZE);
        let area = egui::ScrollArea::horizontal().id_salt(id.with("formula")).min_scrolled_width(0.0).show(ui, |ui| {
            let (area, response) = ui.allocate_exact_size(egui::vec2(room.max(size.x), size.y + 2.0 * PADDING), Sense::hover());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, format!("Formula: {source}")));
            paint(ui, area, size);
        }).inner_rect;
        thread::copy_button(ui, source, area, "Copy formula", id);
        return Shown::Drawn;
    }
    let size = size * (room / size.x).min(TALLEST / size.y).min(1.0);
    let (area, response) = ui.allocate_exact_size(egui::vec2(room, size.y + 2.0 * PADDING), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Open the diagram"));
    paint(ui, area, size);
    if response.has_focus() {
        ui.painter().rect_stroke(area, 7, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    let mut open = response.on_hover_cursor(egui::CursorIcon::ZoomIn).clicked();
    let mut right = area.right();
    open |= thread::corner_button(ui, area, &mut right, icon::ARROWS_OUT_SIMPLE, "Open big", false, true, id.with("big")).on_hover_text("Open big").clicked();
    if let Some(drawn) = &drawn {
        let copied = just_copied(ui.ctx(), id);
        let (glyph, label) = if copied { (icon::CHECK, "Copied") } else { (icon::COPY, "Copy picture") };
        if thread::corner_button(ui, area, &mut right, glyph, label, true, true, id.with("copy")).clicked() {
            copy(ui.ctx(), drawn, id);
        }
    }
    if thread::corner_button(ui, area, &mut right, icon::CODE, "Code", true, true, id.with("code")).clicked() {
        ui.data_mut(|data| data.insert_temp(as_code, true));
    }
    if open {
        ui.memory_mut(|memory| {
            if let Some(focused) = memory.focused() {
                memory.surrender_focus(focused);
            }
        });
        ui.data_mut(|data| data.insert_temp(big_id(), source.to_owned()));
    }
    Shown::Drawn
}

pub(super) fn show_again(ui: &Ui, area: Rect, right: &mut f32, id: Id) {
    if thread::corner_button(ui, area, right, icon::TREE_STRUCTURE, "Diagram", true, true, id.with("drawn")).clicked() {
        ui.data_mut(|data| data.remove::<bool>(id.with("as-code")));
    }
}

fn copy(ctx: &egui::Context, drawn: &Drawn, id: Id) {
    let mut image = drawn.image.as_ref().clone();
    for pixel in &mut image.pixels {
        *pixel = p().page.blend(*pixel);
    }
    ctx.copy_image(image);
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|data| data.insert_temp(id.with("copied"), now));
}

fn just_copied(ctx: &egui::Context, id: Id) -> bool {
    let now = ctx.input(|i| i.time);
    let left = ctx.data(|data| data.get_temp::<f64>(id.with("copied"))).map_or(0.0, |at| at + 1.2 - now);
    if left > 0.0 {
        ctx.request_repaint_after(Duration::from_secs_f64(left));
    }
    left > 0.0
}

fn big_id() -> Id {
    Id::new("drawing-big")
}

pub(super) fn is_big(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<String>(big_id())).is_some()
}

pub(super) fn big(ctx: &egui::Context) {
    let Some(source) = ctx.data(|data| data.get_temp::<String>(big_id())) else { return };
    let look = look(ctx, Subject::Diagram, &source);
    let mut close = matches!(look, Look::No(_)) || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
    let modal = egui::Modal::new(big_id())
        .backdrop_color(p().ground.gamma_multiply(0.94))
        .frame(Frame::NONE)
        .show(ctx, |ui| {
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 48.0).max(100.0));
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close |= close_button(ui, "Close", false, 28.0).clicked();
                    let label = if just_copied(ctx, big_id()) { "Copied" } else { "Copy picture" };
                    if let Look::Ready(drawn) = &look && ui.add(secondary_button(label)).clicked() {
                        copy(ctx, drawn, big_id());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new("Diagram").font(medium(15.0)).color(p().text)).truncate());
                    });
                });
            });
            ui.add_space(12.0);
            let room = egui::vec2(ui.available_width(), (size.y - 150.0).max(40.0));
            egui::ScrollArea::both().id_salt("drawing-big").max_height(room.y).min_scrolled_height(room.y).auto_shrink(false).show(ui, |ui| {
                let Look::Ready(drawn) = &look else {
                    ui.allocate_space(room);
                    return;
                };
                let inner = room - egui::Vec2::splat(ui.spacing().scroll.allocated_width() + 1.0);
                let drawn_size = drawn.size * (inner / drawn.size).min_elem().clamp(1.0, 1.5);
                let (area, _) = ui.allocate_exact_size(drawn_size.max(inner), Sense::hover());
                egui::Image::from_texture(&drawn.texture).paint_at(ui, Rect::from_center_size(area.center(), drawn_size));
            });
            ui.add_space(8.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Esc to close").size(12.0).color(p().faint)));
        });
    close |= modal.backdrop_response.clicked();
    if close {
        ctx.data_mut(|data| data.remove::<String>(big_id()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [&str; 10] = [
        "graph LR\n  A[Read] --> B{Ten?}\n  B -->|Yes| C[Rate]\n  style A fill:#f9f,stroke:#333,color:#000\n",
        "flowchart TD\n  subgraph Mac\n    UI[Window] --> Core[(State)]\n  end\n  Core -.-> Agy\n  classDef hot fill:#ffdddd,stroke:#f00\n  class UI hot\n",
        "sequenceDiagram\n  participant U as You\n  participant L as Leo\n  U->>L: Fix it\n  activate L\n  L-->>U: Done\n  deactivate L\n  Note over U,L: Checks run\n",
        "classDiagram\n  class Thread {\n    +String id\n    +send(text)\n  }\n  Thread \"1\" --> \"*\" Item : holds\n",
        "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Working : send\n  Working --> [*]\n",
        "erDiagram\n  COURSE ||--o{ REVIEW : has\n  REVIEW {\n    int stars PK\n  }\n",
        "gantt\n  title Plan\n  dateFormat YYYY-MM-DD\n  section Build\n  Sidebar :a1, 2026-01-01, 3d\n  section Check\n  Review :crit, 2026-01-05, 2d\n",
        "pie title Tokens\n  \"Claude\" : 60\n  \"Codex\" : 30\n  \"Antigravity\" : 10\n",
        "gitGraph\n  commit\n  branch fix\n  commit\n  checkout main\n  merge fix\n",
        "mindmap\n  root((Leo))\n    Chats\n    Checks\n",
    ];

    #[test]
    fn timed_out_drawings_give_their_slots_back_and_offscreen_results_are_counted() {
        let ctx = egui::Context::default();
        let drawings = Drawings::default();
        ctx.data_mut(|data| data.insert_temp(Id::new("drawings"), drawings.clone()));
        let key = |name: &str| (Subject::Diagram, name.to_owned(), is_light());
        let entry = |state| Entry { state, size: None, seen: 0 };
        let release = Arc::new(std::sync::Barrier::new(STUCK + 1));
        let hang = |name: &str| {
            let release = release.clone();
            let slow = std::thread::spawn(move || {
                release.wait();
                Err(FAILED)
            });
            drawings.lock().unwrap().insert(key(name), entry(State::Working(slow, Instant::now() - PATIENCE)));
        };
        let settle = || {
            let until = Instant::now() + Duration::from_secs(30);
            while drawings.lock().unwrap().values().any(|entry| matches!(entry.state, State::Working(..))) {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
                collect(&ctx);
            }
        };
        let image = std::thread::spawn(|| Ok((ColorImage::from_rgba_unmultiplied([1, 1], &[0; 4]), Vec2::splat(1.0))));
        drawings.lock().unwrap().insert(key("away"), entry(State::Working(image, Instant::now())));
        for at in 0..AT_ONCE {
            hang(&format!("slow {at}"));
        }
        assert!(matches!(look(&ctx, Subject::Diagram, "slow 0"), Look::No(FAILED)));
        assert!(matches!(look(&ctx, Subject::Diagram, "next"), Look::Wait(None)));
        assert!(matches!(drawings.lock().unwrap()[&key("next")].state, State::Working(..)), "two that hang leave room for the next");
        for at in AT_ONCE..STUCK {
            hang(&format!("slow {at}"));
        }
        assert!(matches!(look(&ctx, Subject::Diagram, "one more"), Look::No(FAILED)));
        assert!(matches!(drawings.lock().unwrap()[&key("one more")].state, State::Idle), "hung drawings cannot pile up");
        release.wait();
        settle();
        assert_eq!(drawings.lock().unwrap()[&key("away")].bytes(), 4);
        assert!(matches!(look(&ctx, Subject::Diagram, "one more"), Look::Wait(None)));
        settle();
    }

    #[test]
    fn lines_of_endless_tiny_dashes_are_refused() {
        let svg = diagram("graph LR\n A --> B\n linkStyle 0 stroke-dasharray:0.001\n", &Inks::new(false)).unwrap();
        assert!(!svg.contains("0.001"), "{svg}");
        let svg = diagram("graph LR\n A --> B\n linkStyle 0 stroke-dasharray:7 3\n", &Inks::new(false)).unwrap();
        assert!(svg.contains("stroke-dasharray=\"7 3\""), "{svg}");
        let line = |dash: &str| format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="2000" height="20"><path d="M0 9L2000 9" stroke="#fff" stroke-dasharray="{dash}"/></svg>"##);
        assert_eq!(raster(&line("0.003"), 1.0, false).err(), Some(TOO_BIG));
        assert!(raster(&line("7 3"), 1.0, false).is_ok());
    }

    #[test]
    fn every_kind_of_diagram_is_drawn_in_the_colors_of_the_app() {
        for light in [false, true] {
            let inks = Inks::new(light);
            for source in KINDS {
                let svg = diagram(source, &inks).unwrap_or_else(|note| panic!("{note}\n{source}"));
                for (name, role) in [(" fill=\"", Role::Fill), (" stroke=\"", Role::Line)] {
                    for color in svg.split(name).skip(1).filter_map(|rest| rest.split('"').next()) {
                        let known = inks.swap(color, role) == color;
                        assert!(known, "{color} in\n{source}");
                    }
                }
                let (image, size) = raster(&svg, 2.0, false).unwrap();
                assert!(size.x > 20.0 && size.y > 20.0);
                assert!(image.pixels.iter().any(|pixel| pixel.a() == 255), "{source}");
                assert_eq!(image.pixels[0], Color32::TRANSPARENT, "{source}");
            }
        }
    }

    #[test]
    fn colors_written_in_a_diagram_become_the_nearest_of_ours() {
        let inks = Inks::new(false);
        let near = |color: &str| inks.hues.iter().position(|hue| hue.1 == inks.swap(color, Role::Line));
        assert_eq!(near("#ff0000"), near("hsl(0, 100%, 50%)"));
        assert_eq!(near("red"), near("rgb(255, 0, 0)"));
        assert_ne!(near("red"), near("#0000ff"));
        assert_eq!(inks.swap("#f00", Role::Fill), inks.hues[near("red").unwrap()].2);
        assert_eq!(inks.swap("#ffffff", Role::Fill), inks.fill);
        assert_eq!(inks.swap("black", Role::Line), inks.line);
        assert_eq!(inks.swap("#123456", Role::Words), inks.text);
        assert_eq!(inks.swap("url(file:///etc/passwd)", Role::Fill), "url(file:///etc/passwd)");
    }

    #[test]
    fn mistakes_and_hostile_sources_leave_the_code() {
        let inks = Inks::new(false);
        for source in ["not a diagram", "graph LR\n A -->\n {{{"] {
            assert_eq!(draw(Subject::Diagram, source, &inks).err(), Some(MISTAKE), "{source}");
        }
        assert!(draw(Subject::Formula, r"\frac{1}{", &inks).is_err());
        assert!(draw(Subject::Formula, r"\def\a{\a\a}\a", &inks).is_err());
        assert!(draw(Subject::Formula, r"\rule{99999999em}{99999999em}", &inks).is_err());
        let huge = r#"<svg xmlns="http://www.w3.org/2000/svg" width="900000" height="90000"><rect width="9" height="9"/></svg>"#;
        assert!(raster(huge, 2.0, false).unwrap().0.pixels.len() as f32 <= PIXELS);
        let ctx = egui::Context::default();
        assert!(matches!(look(&ctx, Subject::Diagram, &"a".repeat(SOURCE + 1)), Look::No(TOO_BIG)));
    }

    #[test]
    fn formulas_follow_the_text_color() {
        let dark = draw(Subject::Formula, r"x=\frac{-b\pm\sqrt{b^2-4ac}}{2a}", &Inks::new(false)).unwrap();
        let light = draw(Subject::Formula, r"x=\frac{-b\pm\sqrt{b^2-4ac}}{2a}", &Inks::new(true)).unwrap();
        assert_eq!(dark.1, light.1);
        assert!(dark.0.pixels.contains(&palette(false).text));
        assert!(light.0.pixels.contains(&palette(true).text));
    }
}

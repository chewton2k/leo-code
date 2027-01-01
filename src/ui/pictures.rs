use super::composer::{FILE_CAP, ImagePreview, decode_bytes};
use super::media::{Card, PREVIEW_BYTES, Source, evict, is_page};
use super::*;
use crate::git::{FileBytes, version_bytes, versions};
use eframe::egui::{Rect, Vec2, vec2};
use std::path::Path;

const TEXTURE_MAX: u32 = 2048;
const PIXELS_MAX: u32 = 12_000;
const WIDEST: f32 = 1040.0;
const CAPTION: f32 = 28.0;
const GAP: f32 = 14.0;
const SLIDE_FROM: f32 = 600.0;
const GROW_MOST: f32 = 4.0;
const PLAIN: Vec2 = vec2(640.0, 400.0);

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Version {
    cwd: String,
    pub(super) path: String,
    id: String,
    disk: bool,
}

pub(super) type Pair = [Option<Version>; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Fine,
    Lfs,
    Bad,
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Facts {
    bytes: u64,
    pixels: Option<[u32; 2]>,
    look: Look,
}

struct Side {
    card: Card,
    facts: Arc<Mutex<Option<Facts>>>,
}

#[derive(Default)]
struct Shelf {
    sides: HashMap<Version, Side>,
    open: Option<(Vec<(String, Source)>, usize)>,
}

#[derive(Clone)]
struct Shown {
    facts: Option<Facts>,
    texture: Option<egui::TextureHandle>,
}

pub(super) fn pair(cwd: &str, path: &str, blob: &str, disk: bool) -> Option<Pair> {
    if is_page(Path::new(path)) != Some(false) {
        return None;
    }
    let [before, after] = versions(blob)?;
    let version = |id: Option<&str>, disk| id.map(|id| Version { cwd: cwd.to_owned(), path: path.to_owned(), id: id.to_owned(), disk });
    let pair = [version(before, false), version(after, disk)];
    pair.iter().any(Option::is_some).then_some(pair)
}

impl Version {
    fn read(&self) -> Option<FileBytes> {
        version_bytes(&self.cwd, &self.path, &self.id, self.disk, FILE_CAP)
    }

    fn load(&self, tell: impl FnOnce(Facts)) -> Option<egui::ColorImage> {
        let found = self.read();
        let facts = Facts::of(found.as_ref());
        tell(facts);
        found.filter(|_| facts.look == Look::Fine).and_then(|found| decode_bytes(found.bytes, TEXTURE_MAX))
    }

    pub(super) fn picture(&self) -> Option<egui::ColorImage> {
        self.load(|_| {})
    }
}

impl Facts {
    fn of(found: Option<&FileBytes>) -> Self {
        let Some(found) = found else { return Self { bytes: 0, pixels: None, look: Look::Missing } };
        let reader = image::ImageReader::new(std::io::Cursor::new(&found.bytes)).with_guessed_format().ok();
        let pixels = reader.and_then(|reader| reader.into_dimensions().ok()).map(|(width, height)| [width, height]);
        let look = if found.bytes.starts_with(b"version https://git-lfs.github.com/spec/v1") {
            Look::Lfs
        } else if found.size > FILE_CAP || pixels.is_none_or(|size| size.iter().any(|&n| n == 0 || n > PIXELS_MAX)) {
            Look::Bad
        } else {
            Look::Fine
        };
        Self { bytes: found.size, pixels, look }
    }

    fn weight(&self) -> String {
        match self.bytes as f64 / 1024.0 {
            kb if kb < 1000.0 => format!("{} KB", kb.ceil()),
            kb if kb < 10_240.0 => format!("{:.1} MB", kb / 1024.0),
            kb => format!("{:.0} MB", kb / 1024.0),
        }
    }

    fn words(&self) -> String {
        match (self.look, self.pixels) {
            (Look::Lfs | Look::Missing, _) => String::new(),
            (_, Some([width, height])) => format!("{width} × {height} · {}", self.weight()),
            (_, None) => self.weight(),
        }
    }
}

impl Shelf {
    fn side(&mut self, ctx: &egui::Context, version: &Version, visible: bool) -> Shown {
        let frame = ctx.cumulative_frame_nr();
        if visible && !self.sides.contains_key(version) {
            self.sides.retain(|_, side| side.card.seen + 1 >= frame || side.card.bytes() > 0);
        }
        let side = self.sides.entry(version.clone()).or_insert_with(|| Side { card: Card::empty(frame), facts: Arc::default() });
        if let Some(ImagePreview::Loading(job)) = &side.card.preview
            && let Some(image) = details::take(job)
        {
            if image.is_none()
                && let Some(facts) = side.facts.lock().unwrap().as_mut().filter(|facts| facts.look == Look::Fine)
            {
                facts.look = Look::Bad;
            }
            side.card.preview = Some(ImagePreview::Ready(image.map(|image| ctx.load_texture("compared", image, egui::TextureOptions::LINEAR))));
        }
        if visible {
            side.card.seen = frame;
            if side.card.preview.is_none() {
                let (version, facts, repaint) = (version.clone(), side.facts.clone(), ctx.clone());
                side.card.preview = Some(ImagePreview::Loading(spawn_job(ctx, move || {
                    version.load(|found| {
                        *facts.lock().unwrap() = Some(found);
                        repaint.request_repaint();
                    })
                })));
            }
        }
        let texture = match &side.card.preview {
            Some(ImagePreview::Ready(Some(texture))) => Some(texture.clone()),
            _ => None,
        };
        Shown { facts: *side.facts.lock().unwrap(), texture }
    }
}

fn shelf(ctx: &egui::Context) -> Arc<Mutex<Shelf>> {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Shelf>>>(egui::Id::new("pictures")).clone())
}

pub(super) fn opened(ctx: &egui::Context) -> Option<(Vec<(String, Source)>, usize)> {
    shelf(ctx).lock().unwrap().open.take()
}

pub(super) fn free_memory<'a>(ctx: &egui::Context, chat: impl Iterator<Item = &'a mut Card>) {
    let shelf = shelf(ctx);
    let mut shelf = shelf.lock().unwrap();
    let mut cards: Vec<&mut Card> = chat.collect();
    cards.extend(shelf.sides.values_mut().map(|side| &mut side.card));
    evict(cards, ctx.cumulative_frame_nr(), PREVIEW_BYTES);
}

impl Shown {
    fn look(&self) -> Look {
        self.facts.map_or(Look::Fine, |facts| facts.look)
    }

    fn size(&self) -> Option<Vec2> {
        if self.look() != Look::Fine {
            return Some(PLAIN);
        }
        self.facts?.pixels.map(|[width, height]| vec2(width as f32, height as f32))
    }

    fn paint(&self, ui: &Ui, rect: Rect) {
        let words = match self.look() {
            Look::Fine => None,
            Look::Lfs => Some("Stored in Git LFS"),
            Look::Bad | Look::Missing => Some("Can't show this picture"),
        };
        if let Some(words) = words {
            ui.painter().rect_filled(rect, 8, p().code_bg);
            ui.painter().with_clip_rect(rect).text(rect.center(), egui::Align2::CENTER_CENTER, words, egui::FontId::proportional(14.0), p().muted);
        } else if let Some(texture) = &self.texture {
            ui.painter().rect_filled(rect, 8, p().tint);
            egui::Image::from_texture(texture).corner_radius(8).paint_at(ui, rect);
        } else {
            Skeleton::new(ui, ui.id().with("picture-loading")).paint(ui, rect, 8.0);
        }
    }
}

fn scale(room: Vec2, size: Vec2) -> f32 {
    (room.x / size.x).min(room.y / size.y).clamp(0.0, GROW_MOST)
}

fn stacked(room: Vec2, size: Vec2) -> (bool, f32) {
    let beside = scale(vec2((room.x - GAP) / 2.0, room.y - CAPTION), size);
    let above = scale(vec2(room.x, (room.y - GAP) / 2.0 - CAPTION), size);
    (above >= beside, above.max(beside))
}

pub(super) fn show(ui: &mut Ui, pair: &Pair, height: f32) -> bool {
    let room = vec2(ui.available_width(), height.max(240.0));
    let visible = ui.is_rect_visible(Rect::from_min_size(ui.next_widget_position(), room));
    let shelf = shelf(ui.ctx());
    let shown = {
        let mut shelf = shelf.lock().unwrap();
        pair.each_ref().map(|version| version.as_ref().map(|version| shelf.side(ui.ctx(), version, visible)))
    };
    if shown.iter().flatten().any(|side| side.look() == Look::Missing) {
        ui.add(egui::Label::new(RichText::new("This picture is not on this Mac").color(p().muted)).wrap());
        return false;
    }
    let known = shown.iter().flatten().find_map(Shown::size).unwrap_or(PLAIN);
    let sizes = shown.each_ref().map(|side| side.as_ref().and_then(Shown::size).unwrap_or(known));
    let mut open = None;
    match &shown {
        [Some(before), Some(after)] => {
            let most = sizes[0].max(sizes[1]);
            let both_fine = before.look() == Look::Fine && after.look() == Look::Fine;
            let choice = egui::Id::new("picture-slide");
            let mut slide = ui.data(|d| d.get_temp::<bool>(choice)).unwrap_or(room.x >= SLIDE_FROM);
            if both_fine {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if segmented(ui, &mut slide, &[(true, "Slide"), (false, "Both")], Some("How to compare")) {
                        ui.data_mut(|d| d.insert_temp(choice, slide));
                    }
                    if slide && let (Some(old), Some(new)) = (before.facts, after.facts) {
                        let after = if old.pixels == new.pixels { new.weight() } else { new.words() };
                        ui.add(egui::Label::new(RichText::new(format!("{} → {after}", old.words())).size(13.0).color(p().faint)).truncate());
                    }
                });
                ui.add_space(8.0);
            }
            let room = room - vec2(0.0, 50.0);
            if slide && both_fine {
                let room = vec2(room.x.min(WIDEST), room.y - CAPTION);
                compare(ui, [before, after], sizes, scale(room, most), most);
            } else {
                let (stack, scale) = stacked(room, most);
                let width = if stack { room.x } else { (room.x - GAP) / 2.0 };
                let mut both = |ui: &mut Ui| {
                    ui.spacing_mut().item_spacing = vec2(GAP, GAP);
                    for (at, side) in [before, after].into_iter().enumerate() {
                        if half(ui, at, side, sizes[at] * scale, width) {
                            open = Some(at);
                        }
                    }
                };
                if stack {
                    ui.vertical(&mut both);
                } else {
                    ui.horizontal_top(&mut both);
                }
            }
        }
        _ => {
            for (at, side) in shown.iter().enumerate() {
                let room = vec2(room.x.min(WIDEST), room.y - CAPTION);
                if let Some(side) = side
                    && half(ui, at, side, sizes[at] * scale(room, sizes[at]), room.x)
                {
                    open = Some(0);
                }
            }
        }
    }
    if let Some(at) = open {
        ui.memory_mut(|memory| {
            if let Some(focused) = memory.focused() {
                memory.surrender_focus(focused);
            }
        });
        let files = ["Before", "After"].into_iter().zip(pair).filter_map(|(name, version)| Some((name.to_owned(), Source::Version(version.clone()?)))).collect();
        shelf.lock().unwrap().open = Some((files, at));
        ui.ctx().request_repaint();
    }
    true
}

fn half(ui: &mut Ui, at: usize, side: &Shown, size: Vec2, width: f32) -> bool {
    let name = ["Before", "After"][at];
    ui.allocate_ui_with_layout(vec2(width, CAPTION + size.y), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
        ui.push_id(name, |ui| {
            ui.allocate_ui_with_layout(vec2(width, CAPTION), Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new(name).color(p().text));
                if let Some(facts) = side.facts {
                    ui.add(egui::Label::new(RichText::new(facts.words()).size(13.0).color(p().faint)).truncate());
                }
            });
            let can_open = side.texture.is_some();
            let (rect, resp) = ui.allocate_exact_size(size, if can_open { Sense::click() } else { Sense::hover() });
            side.paint(ui, rect);
            if !can_open {
                return false;
            }
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Open {name}")));
            if resp.has_focus() {
                ui.painter().rect_stroke(rect, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
            }
            resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
        }).inner
    }).inner
}

fn compare(ui: &mut Ui, [before, after]: [&Shown; 2], sizes: [Vec2; 2], scale: f32, most: Vec2) {
    let area = most * scale;
    ui.allocate_ui_with_layout(vec2(area.x, CAPTION), Layout::left_to_right(Align::Center), |ui| {
        ui.set_width(area.x);
        ui.label(RichText::new("Before").color(p().text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new("After").color(p().text)));
    });
    let (rect, resp) = ui.allocate_exact_size(area, Sense::click_and_drag());
    let place = |size: Vec2| Rect::from_min_size(rect.min, size * scale);
    if before.texture.is_none() || after.texture.is_none() {
        Skeleton::new(ui, ui.id().with("compare-loading")).paint(ui, rect, 8.0);
        return;
    }
    let mut at = ui.data(|d| d.get_temp::<f32>(resp.id)).unwrap_or(0.5);
    if let Some(pointer) = resp.interact_pointer_pos() {
        at = (pointer.x - rect.left()) / rect.width();
    }
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        at += ui.input(|i| i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32) * 0.05;
    }
    at = at.clamp(0.0, 1.0);
    ui.data_mut(|d| d.insert_temp(resp.id, at));
    resp.widget_info(|| egui::WidgetInfo::slider(true, f64::from(at * 100.0).round(), "Compare before and after"));
    let line = rect.left() + rect.width() * at;
    ui.painter().rect_filled(rect, 8, p().tint);
    after.paint(ui, place(sizes[1]));
    let mut left = ui.new_child(egui::UiBuilder::new().id_salt("before").max_rect(rect));
    left.set_clip_rect(Rect::from_min_max(rect.min, egui::pos2(line, rect.bottom())).intersect(ui.clip_rect()));
    left.painter().rect_filled(rect, 8, p().tint);
    before.paint(&left, place(sizes[0]));
    let painter = ui.painter().with_clip_rect(rect.expand2(vec2(16.0, 0.0)));
    painter.vline(line, rect.y_range(), Stroke::new(2.0, p().raised));
    let middle = egui::pos2(line, rect.center().y);
    let ring = if resp.has_focus() { p().text } else { p().line };
    painter.circle(middle, 15.0, p().raised, Stroke::new(1.0, ring));
    painter.text(middle, egui::Align2::CENTER_CENTER, icon::ARROWS_LEFT_RIGHT, egui::FontId::proportional(16.0), p().text);
    resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(id: &str) -> Version {
        Version { cwd: "/nowhere".into(), path: "a.png".into(), id: id.into(), disk: false }
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(vec![]);
        image::RgbaImage::new(width, height).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn only_a_picture_with_known_versions_is_compared() {
        assert!(pair("/p", "a.png", "1111111..2222222", true).is_some());
        let [before, after] = pair("/p", "a.JPG", "0000000..2222222", true).unwrap();
        assert!(before.is_none() && after.unwrap().disk);
        for (path, blob) in [("a.svg", "1111111..2222222"), ("a.gif", "1111111..2222222"), ("a.png", "deleted"), ("a.png", ""), ("a.png", "..2222222"), ("a.png", "--help1..2222222"), ("a.png", "0000000..0000000")] {
            assert!(pair("/p", path, blob, true).is_none(), "{path} {blob}");
        }
    }

    #[test]
    fn a_pointer_a_damaged_and_a_huge_picture_are_told_apart() {
        let look = |bytes: Vec<u8>, size: u64| Facts::of(Some(&FileBytes { size, bytes }));
        let fine = look(png(40, 30), 900);
        assert_eq!((fine.look, fine.pixels, fine.words().as_str()), (Look::Fine, Some([40, 30]), "40 × 30 · 1 KB"));
        assert_eq!(look(b"version https://git-lfs.github.com/spec/v1\noid sha256:1\n".to_vec(), 130).look, Look::Lfs);
        let damaged = look(b"not a picture".to_vec(), 13);
        assert_eq!((damaged.look, damaged.words().as_str()), (Look::Bad, "1 KB"));
        let huge = look(png(40, 30), 61 * 1024 * 1024);
        assert_eq!((huge.look, huge.words().as_str()), (Look::Bad, "40 × 30 · 61 MB"));
        assert_eq!(look(png(PIXELS_MAX + 1, 1), 900).look, Look::Bad);
        assert_eq!(Facts::of(None).look, Look::Missing);
    }

    #[test]
    fn two_pictures_stack_when_that_makes_them_larger() {
        let wide = vec2(1200.0, 750.0);
        assert!(stacked(vec2(360.0, 700.0), wide).0);
        assert!(!stacked(vec2(1100.0, 600.0), wide).0);
        let (stack, scale) = stacked(vec2(900.0, 600.0), vec2(16.0, 16.0));
        assert!(!stack || scale == GROW_MOST);
        assert!(scale <= GROW_MOST);
    }

    #[test]
    fn a_narrow_panel_shows_both_pictures_and_a_wide_one_slides() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let sides = [version("1111111"), version("2222222")];
        for side in &sides {
            let image = egui::ColorImage::filled([120, 75], Color32::WHITE);
            let texture = ctx.load_texture("t", image, egui::TextureOptions::LINEAR);
            let mut card = Card::empty(0);
            card.preview = Some(ImagePreview::Ready(Some(texture)));
            let facts = Facts { bytes: 86_016, pixels: Some([1200, 750]), look: Look::Fine };
            shelf(&ctx).lock().unwrap().sides.insert(side.clone(), Side { card, facts: Arc::new(Mutex::new(Some(facts))) });
        }
        let pair = sides.map(Some);
        let draw = |width: f32, events| {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 700.0));
            let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                assert!(show(ui, &pair, 680.0));
                assert!(screen.expand(1.0).contains_rect(ui.min_rect()), "{:?}", ui.min_rect());
            });
            out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            }).collect::<Vec<_>>()
        };
        draw(360.0, vec![]);
        assert!(!draw(360.0, vec![]).iter().any(|text| text == icon::ARROWS_LEFT_RIGHT), "a narrow panel shows both");
        draw(900.0, vec![]);
        let wide = draw(900.0, vec![]);
        assert!(wide.iter().any(|text| text == icon::ARROWS_LEFT_RIGHT) && wide.iter().any(|text| text == "1200 × 750 · 84 KB → 84 KB"), "{wide:?}");
    }
}

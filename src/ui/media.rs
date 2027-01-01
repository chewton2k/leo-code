use super::composer::{ImagePreview, decode_preview};
use super::*;
use eframe::egui::{RichText, Sense, Ui};
use std::path::{Path, PathBuf};

const PICTURE_MAX: u32 = 1120;
pub(crate) const PAGE_CAP: u64 = 5 * 1024 * 1024;
const CARDS_PER_REPLY: usize = 8;
pub(super) const PREVIEW_BYTES: usize = 64 * 1024 * 1024;
const CARD_HEIGHT: f32 = 180.0;
const THUMBNAIL_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub(super) enum Source {
    File(PathBuf),
    Version(pictures::Version),
}

impl Source {
    fn path(&self) -> &Path {
        match self {
            Source::File(path) => path,
            Source::Version(version) => Path::new(&version.path),
        }
    }
}

pub(super) struct Viewer {
    files: Vec<(String, Source)>,
    index: usize,
    preview: ImagePreview,
}

impl Viewer {
    fn new(ctx: &egui::Context, files: Vec<(String, Source)>, index: usize) -> Self {
        let source = files[index].1.clone();
        let load = move || match source {
            Source::File(path) => picture(&path),
            Source::Version(version) => version.picture(),
        };
        Self { files, index, preview: ImagePreview::Loading(spawn_job(ctx, load)) }
    }
}

pub(super) struct Card {
    early: bool,
    pub(super) preview: Option<ImagePreview>,
    height: f32,
    pub(super) seen: u64,
}

impl Card {
    pub(super) fn empty(seen: u64) -> Self {
        Self { early: false, preview: None, height: CARD_HEIGHT, seen }
    }

    pub(super) fn bytes(&self) -> usize {
        match &self.preview {
            Some(ImagePreview::Ready(Some(texture))) => texture.byte_size(),
            _ => 0,
        }
    }
}

pub(super) fn evict(mut cards: Vec<&mut Card>, frame: u64, cap: usize) {
    let mut total: usize = cards.iter().map(|card| card.bytes()).sum();
    if total <= cap {
        return;
    }
    cards.retain(|card| card.seen + 1 < frame && card.bytes() > 0);
    cards.sort_by_key(|card| card.seen);
    for card in cards {
        if total <= cap {
            break;
        }
        total -= card.bytes();
        card.preview = None;
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Part<'a> {
    Text(&'a str),
    File { name: &'a str, target: &'a str },
}

pub(super) fn parts(text: &str, live: bool) -> Vec<Part<'_>> {
    parts_with(text, live, |path| is_page(path).is_some())
}

pub(crate) fn file_refs(text: &str) -> Vec<(&str, &str)> {
    parts_with(text, false, is_phone_media)
        .into_iter()
        .filter_map(|part| match part {
            Part::File { name, target } => Some((name, target)),
            Part::Text(_) => None,
        })
        .collect()
}

fn parts_with<'a>(text: &'a str, live: bool, allow: impl Fn(&Path) -> bool) -> Vec<Part<'a>> {
    let (mut parts, mut cards) = (Vec::new(), 0);
    let (mut at, mut rest, mut fence) = (0, 0, None);
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let fenced = fence.is_some();
        if thread::code_fence(line, &mut fence) || fenced || cards == CARDS_PER_REPLY || (live && !line.ends_with('\n')) {
            continue;
        }
        let Some(file) = file_line(line, &allow) else { continue };
        if !text[rest..start].trim().is_empty() {
            parts.push(Part::Text(&text[rest..start]));
        }
        parts.push(file);
        cards += 1;
        rest = at;
    }
    if !text[rest..].trim().is_empty() {
        parts.push(Part::Text(&text[rest..]));
    }
    parts
}

fn file_line(line: &str, allow: impl Fn(&Path) -> bool) -> Option<Part<'_>> {
    if line.starts_with("    ") || line.starts_with('\t') {
        return None;
    }
    let line = line.trim();
    let (name, target) = line.strip_prefix('!').unwrap_or(line).strip_prefix('[')?.strip_suffix(')')?.split_once("](")?;
    let target = target.strip_prefix('<').and_then(|t| t.strip_suffix('>')).unwrap_or(target);
    let target = target.strip_prefix("file://").unwrap_or(target);
    let local = !name.contains(']') && !target.contains("](") && !target.contains("://");
    (local && allow(Path::new(target))).then_some(Part::File { name, target })
}

fn is_phone_media(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "html")
    )
}

pub(super) fn is_page(path: &Path) -> Option<bool> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" => Some(false),
        "html" | "htm" => Some(true),
        _ => None,
    }
}

pub(crate) fn resolve(target: &str, cwd: &str) -> PathBuf {
    let target = target.replace("%20", " ");
    match target.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest),
        None => Path::new(cwd).join(target),
    }
}

pub(super) fn openable(path: &Path) -> Option<(PathBuf, bool)> {
    let real = path.canonicalize().ok().filter(|real| real.is_file())?;
    let page = is_page(&real)?;
    (is_page(path) == Some(page)).then_some((real, page))
}

fn picture(path: &Path) -> Option<egui::ColorImage> {
    let (real, page) = openable(path)?;
    if !page {
        return decode_preview(&real, PICTURE_MAX);
    }
    static DRAWING: Mutex<()> = Mutex::new(());
    let _drawing = DRAWING.lock().ok()?;
    if real.metadata().ok()?.len() > PAGE_CAP {
        return None;
    }
    let out = std::env::temp_dir().join(format!("leo-thumb-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&out).ok()?;
    let image = thumbnail(&real, &out);
    let _ = std::fs::remove_dir_all(&out);
    image
}

fn thumbnail(page: &Path, out: &Path) -> Option<egui::ColorImage> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut child = std::process::Command::new("/usr/bin/qlmanage")
        .args(["-t", "-s", "1280", "-o"])
        .arg(out)
        .arg(page)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if started.elapsed() > THUMBNAIL_WAIT {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let square = decode_preview(&out.join(format!("{}.png", page.file_name()?.to_str()?)), PICTURE_MAX)?;
    let [width, height] = square.size;
    Some(square.region_by_pixels([0, 0], [width, height.min(width * 5 / 8)]))
}

pub(super) fn open_file(path: PathBuf) {
    std::thread::spawn(move || {
        let Some((real, page)) = openable(&path) else { return };
        let mut open = std::process::Command::new("open");
        if !page {
            open.args(["-a", "Preview"]);
        }
        if page {
            open.arg("-a").arg(crate::mac::default_browser().unwrap_or_else(|| "Safari".into()));
        }
        let _ = open.arg(real).status();
    });
}

impl App {
    pub(super) fn media_viewer_ui(&mut self, ctx: &egui::Context) {
        pictures::free_memory(ctx, self.shown_files.values_mut());
        let asked = pictures::opened(ctx).map(|(files, index)| Viewer::new(ctx, files, index));
        let Some(mut viewer) = asked.or_else(|| self.media_viewer.take()) else { return };
        if let ImagePreview::Loading(job) = &viewer.preview {
            let result = job.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(image) = result {
                viewer.preview = ImagePreview::Ready(image.map(|image| ctx.load_texture("media-viewer", image, egui::TextureOptions::LINEAR)));
            }
        }
        let mut step = 0isize;
        let mut close = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) { step = -1; }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) { step = 1; }
        let modal = egui::Modal::new(egui::Id::new("media-viewer"))
            .backdrop_color(p().ground.gamma_multiply(0.94))
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let size = ctx.content_rect().size();
                ui.set_width((size.x - 48.0).clamp(100.0, 1100.0));
                let (name, source) = &viewer.files[viewer.index];
                let path = source.path();
                let file = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                let count = format!("{} of {}", viewer.index + 1, viewer.files.len());
                let detail = if name == file.as_ref() { count } else { format!("{file} · {count}") };
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close |= close_button(ui, "Close", false, 28.0).clicked();
                        let action = if is_page(path) == Some(true) { "Open in browser" } else { "Open in Preview" };
                        if matches!(source, Source::File(_)) && ui.add(secondary_button(action)).clicked() {
                            open_file(path.to_owned());
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(name).font(medium(15.0)).color(p().text)).truncate());
                            ui.add(egui::Label::new(RichText::new(detail).color(p().muted)).truncate());
                        });
                    });
                });
                ui.add_space(12.0);
                let row = egui::vec2(ui.available_width(), (size.y - 180.0).max(40.0));
                ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                    let several = viewer.files.len() > 1;
                    if several && icon_button(ui, icon::CARET_LEFT, "Previous", false, viewer.index > 0).clicked() {
                        step = -1;
                    }
                    let arrow = if several { 36.0 } else { 0.0 };
                    let (area, _) = ui.allocate_exact_size(egui::vec2((ui.available_width() - arrow).max(1.0), row.y), Sense::hover());
                    let note = |words: &str| {
                        ui.painter().text(area.center(), egui::Align2::CENTER_CENTER, words, egui::FontId::proportional(14.0), p().muted);
                    };
                    match &viewer.preview {
                        ImagePreview::Loading(_) => {
                            let width = area.width().min(area.height() * 1.6);
                            let rect = egui::Rect::from_center_size(area.center(), egui::vec2(width, width / 1.6));
                            Skeleton::new(ui, ui.id().with(("media-viewer-loading", path))).paint(ui, rect, 12.0);
                        }
                        ImagePreview::Ready(None) => note("No preview for this file"),
                        ImagePreview::Ready(Some(texture)) => {
                            let full = texture.size_vec2();
                            let fit = (area.width() / full.x).min(area.height() / full.y).min(1.0);
                            egui::Image::from_texture(texture).corner_radius(12).paint_at(ui, egui::Rect::from_center_size(area.center(), full * fit));
                        }
                    }
                    if several && icon_button(ui, icon::CARET_RIGHT, "Next", false, viewer.index + 1 < viewer.files.len()).clicked() {
                        step = 1;
                    }
                });
                ui.add_space(8.0);
                let hint = if viewer.files.len() > 1 { "← → to move between pictures · Esc to close" } else { "Esc to close" };
                ui.vertical_centered(|ui| ui.label(RichText::new(hint).size(12.0).color(p().faint)));
            });
        close |= modal.backdrop_response.clicked();
        if !close {
            let next = (viewer.index as isize + step).clamp(0, viewer.files.len() as isize - 1) as usize;
            if next != viewer.index { viewer = Viewer::new(ctx, viewer.files, next); }
            self.media_viewer = Some(viewer);
        }
    }

    pub(super) fn file_card(&mut self, ui: &mut Ui, item: &str, name: &str, path: &Path, busy: bool, gallery: &[(String, PathBuf)]) {
        let key = (item.to_owned(), path.to_owned());
        if !busy && self.shown_files.get(&key).is_some_and(|card| card.early) {
            self.shown_files.remove(&key);
        }
        let frame = ui.ctx().cumulative_frame_nr();
        let load = |ctx: &egui::Context| {
            let path = path.to_owned();
            ImagePreview::Loading(spawn_job(ctx, move || picture(&path)))
        };
        let shown = self.shown_files.entry(key).or_insert_with(|| Card { early: busy, preview: Some(load(ui.ctx())), height: CARD_HEIGHT, seen: frame });
        let area = egui::Rect::from_min_size(ui.next_widget_position(), egui::vec2(ui.available_width().min(560.0), shown.height));
        if ui.is_rect_visible(area) {
            shown.seen = frame;
            if shown.preview.is_none() {
                shown.preview = Some(load(ui.ctx()));
            }
        }
        if let Some(ImagePreview::Loading(job)) = &shown.preview {
            let loaded = job.lock().unwrap().take();
            if let Some(image) = loaded {
                shown.preview = Some(ImagePreview::Ready(image.map(|image| ui.ctx().load_texture(name, image, egui::TextureOptions::LINEAR))));
            }
        }
        let Some(shown) = self.shown_files.get_mut(&(item.to_owned(), path.to_owned())) else { return };
        let file = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        let label = if name.is_empty() || name == file { file.to_string() } else { format!("{name} · {file}") };
        let label = label.as_str();
        let action = if is_page(path) == Some(true) { "Open in browser" } else { "Open in Preview" };
        let mut previewed = false;
        let mut enlarge = false;
        card(p().tint).show(ui, |ui| {
            ui.set_width(ui.available_width().min(560.0));
            let mut open = false;
            match &shown.preview {
                None => {
                    ui.allocate_space(egui::vec2(ui.available_width(), shown.height));
                }
                Some(ImagePreview::Loading(_)) => {
                    skeleton_bar(ui, ui.id().with(("media-loading", path)), ui.available_width(), shown.height.max(40.0));
                }
                Some(ImagePreview::Ready(Some(texture))) => {
                    let image = egui::Image::from_texture(egui::load::SizedTexture::from_handle(texture))
                        .fit_to_original_size(1.0)
                        .max_size(egui::vec2(ui.available_width(), 360.0))
                        .corner_radius(8)
                        .sense(Sense::click());
                    let response = ui.add(image);
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                    enlarge = response.clicked();
                    shown.height = response.rect.height();
                }
                Some(ImagePreview::Ready(None)) => {
                    ui.label(RichText::new("No preview for this file").color(p().muted));
                }
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    open |= ui.small_button(action).clicked();
                    if is_page(path) == Some(true) {
                        previewed = ui.small_button("Preview").clicked();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(label).color(p().muted)).truncate()).on_hover_text(path.to_string_lossy());
                    });
                });
            });
            if open {
                open_file(path.to_owned());
            }
        });
        if enlarge && let Some(index) = gallery.iter().position(|(_, file)| file == path) {
            ui.memory_mut(|memory| {
                if let Some(focused) = memory.focused() {
                    memory.surrender_focus(focused);
                }
            });
            let files = gallery.iter().map(|(name, path)| (name.clone(), Source::File(path.clone()))).collect();
            self.media_viewer = Some(Viewer::new(ui.ctx(), files, index));
        }
        if previewed {
            self.preview_file(path.to_owned());
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_off_screen_give_their_memory_back_oldest_first() {
        let ctx = egui::Context::default();
        let card = |seen| {
            let image = egui::ColorImage::filled([8, 8], egui::Color32::BLACK);
            let texture = ctx.load_texture("t", image, egui::TextureOptions::LINEAR);
            Card { early: false, preview: Some(ImagePreview::Ready(Some(texture))), height: 8.0, seen }
        };
        let mut cards = HashMap::from([("old", card(1)), ("newer", card(5)), ("shown", card(20))]);
        let one = cards["old"].bytes();
        evict(cards.values_mut().collect(), 20, 2 * one);
        assert!(cards["old"].preview.is_none() && cards["newer"].preview.is_some() && cards["shown"].preview.is_some());
        evict(cards.values_mut().collect(), 20, 0);
        assert!(cards["newer"].preview.is_none() && cards["shown"].preview.is_some(), "what is on screen stays");
        assert_eq!(cards["old"].height, 8.0);
    }

    #[test]
    fn only_a_local_picture_or_page_alone_on_its_line_becomes_a_card() {
        let text = "Before\n![home](/tmp/a.png)\n[mockup](<file:///tmp/my page.html>)\nAfter [inline](/tmp/b.png)\n```\n![code](/tmp/c.png)\n```\n";
        let found = parts(text, false);
        assert_eq!(found[0], Part::Text("Before\n"));
        assert_eq!(found[1], Part::File { name: "home", target: "/tmp/a.png" });
        assert_eq!(found[2], Part::File { name: "mockup", target: "/tmp/my page.html" });
        assert!(matches!(found[3], Part::Text(rest) if rest.contains("inline") && rest.contains("code")));
        assert_eq!(found.len(), 4);
        for line in ["![web](https://example.com/a.png)", "[source](src/main.rs)", "[a](x.png) and [b](y.png)", "    ![indented](/tmp/a.png)", "- [ ] task"] {
            assert_eq!(parts(line, false), [Part::Text(line)], "{line}");
        }
        assert_eq!(parts("![a](/tmp/a.png)", true), [Part::Text("![a](/tmp/a.png)")], "still arriving");
        assert_eq!(parts("![a](/tmp/a.png)\nmore", true)[0], Part::File { name: "a", target: "/tmp/a.png" });
        let many = "![a](/tmp/a.png)\n".repeat(30);
        assert_eq!(parts(&many, false).iter().filter(|p| matches!(p, Part::File { .. })).count(), CARDS_PER_REPLY);
        assert_eq!(resolve("shots/a%20b.png", "/work"), Path::new("/work/shots/a b.png"));
        assert_eq!(resolve("/abs.png", "/work"), Path::new("/abs.png"));
    }

    #[test]
    fn a_link_cannot_open_anything_but_a_real_picture_or_page() {
        let dir = crate::core::tests::TestDir::new();
        let (script, page) = (dir.0.join("run.command"), dir.0.join("page.html"));
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(&script, "echo").unwrap();
        std::os::unix::fs::symlink(&script, &page).unwrap();
        assert_eq!(openable(&page), None);
        assert_eq!(openable(&dir.0), None);
        std::fs::remove_file(&page).unwrap();
        std::fs::write(&page, "<p>hi</p>").unwrap();
        assert!(openable(&page).is_some_and(|(_, page)| page));
        let shot = dir.0.join("shot.png");
        std::os::unix::fs::symlink(&page, &shot).unwrap();
        assert_eq!(openable(&shot), None, "a picture that is really a page");
    }
}

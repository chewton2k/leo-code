use super::*;
use std::path::Path;

const FILES: &[&str] = &[
    "public/favicon.svg",
    "public/favicon.png",
    "public/favicon.ico",
    "app/icon.svg",
    "app/icon.png",
    "app/favicon.ico",
    "src/app/icon.svg",
    "src/app/icon.png",
    "src/app/favicon.ico",
    "static/favicon.svg",
    "static/favicon.png",
    "static/favicon.ico",
    "src-tauri/icons/icon.png",
    "assets/icon.svg",
    "assets/icon.png",
    "favicon.svg",
    "favicon.png",
    "favicon.ico",
    "icon.svg",
    "icon.png",
    "public/logo.svg",
    "public/logo.png",
    "assets/logo.svg",
    "assets/logo.png",
    "logo.svg",
    "logo.png",
    "app/apple-icon.png",
    "src/app/apple-icon.png",
    "public/apple-touch-icon.png",
];
const MAX_BYTES: u64 = 1024 * 1024;

pub(super) enum ProjectIcon {
    Loading(Job<Option<egui::ColorImage>>),
    Texture(egui::TextureHandle),
    Missing,
}

pub(crate) fn find(root: &Path) -> Option<egui::ColorImage> {
    let real_root = std::fs::canonicalize(root).ok()?;
    crate::git::published_file(real_root.to_str()?, FILES, MAX_BYTES)
        .and_then(|(name, bytes)| picture(&name, bytes))
        .or_else(|| FILES.iter().find_map(|name| load(&real_root, &real_root.join(name))))
        .map(trimmed)
}

fn trimmed(icon: egui::ColorImage) -> egui::ColorImage {
    let [width, height] = icon.size;
    let inked = |x: usize, y: usize| icon.pixels[y * width + x].a() > 40;
    let columns: Vec<usize> = (0..width).filter(|&x| (0..height).any(|y| inked(x, y))).collect();
    let rows: Vec<usize> = (0..height).filter(|&y| (0..width).any(|x| inked(x, y))).collect();
    let (Some(&left), Some(&right), Some(&top), Some(&bottom)) = (columns.first(), columns.last(), rows.first(), rows.last()) else {
        return icon;
    };
    let pixels = (top..=bottom).flat_map(|y| icon.pixels[y * width + left..=y * width + right].iter().copied()).collect();
    egui::ColorImage::new([right - left + 1, bottom - top + 1], pixels)
}

fn load(root: &Path, path: &Path) -> Option<egui::ColorImage> {
    let real = std::fs::canonicalize(path).ok()?;
    if !real.starts_with(root) {
        return None;
    }
    let meta = std::fs::metadata(&real).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    picture(real.to_str()?, std::fs::read(&real).ok()?)
}

fn picture(name: &str, bytes: Vec<u8>) -> Option<egui::ColorImage> {
    if name.ends_with(".svg") { vector(&bytes) } else { raster(bytes) }
}

fn raster(bytes: Vec<u8>) -> Option<egui::ColorImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let small = reader.decode().ok()?.thumbnail(64, 64).to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw()))
}

type Faces = Arc<Mutex<HashMap<String, Option<egui::TextureHandle>>>>;

/// GitHub's picture for a login; `app/name` and `name[bot]` are how it names bots.
pub(super) fn login_face(login: &str) -> Option<String> {
    let name = login.strip_prefix("app/").unwrap_or(login);
    let name = name.strip_suffix("[bot]").unwrap_or(name);
    let plain = (1..=39).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (plain && name != "ghost").then(|| format!("https://github.com/{name}.png?size=64"))
}

fn fetch(url: &str) -> Option<egui::ColorImage> {
    if cfg!(test) {
        return None;
    }
    let mut command = std::process::Command::new("/usr/bin/curl");
    command.args(["-fsL", "--proto", "=https", "--proto-redir", "=https", "--max-time", "10", "--max-filesize", "1048576", url]);
    let (status, bytes, _) = crate::env::run_capped(&mut command, Duration::from_secs(12), 1 << 20).ok()?;
    status.success().then(|| raster(bytes)).flatten()
}

pub(super) fn face(ctx: &egui::Context, url: &str) -> Option<egui::TextureHandle> {
    cached(ctx, url, fetch)
}

pub(super) fn app_face(ctx: &egui::Context, path: &str) -> Option<egui::TextureHandle> {
    cached(ctx, path, |path| crate::mac::app_icon(path).and_then(raster))
}

fn cached(ctx: &egui::Context, url: &str, load: fn(&str) -> Option<egui::ColorImage>) -> Option<egui::TextureHandle> {
    let faces: Faces = ctx.data_mut(|d| d.get_temp_mut_or_default::<Faces>(egui::Id::NULL).clone());
    let mut known = faces.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(texture) = known.get(url) {
        return texture.clone();
    }
    known.insert(url.into(), None);
    drop(known);
    let (url, ctx) = (url.to_owned(), ctx.clone());
    std::thread::spawn(move || {
        if let Some(pixels) = load(&url) {
            let texture = ctx.load_texture(&url, pixels, egui::TextureOptions::LINEAR);
            faces.lock().unwrap_or_else(|e| e.into_inner()).insert(url, Some(texture));
            ctx.request_repaint();
        }
    });
    None
}

/// A person's picture from `url`, and their initial until it arrives or when there is none.
pub(super) fn person(ui: &mut Ui, name: &str, url: Option<&str>, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let texture = url.and_then(|url| face(ui.ctx(), url));
    match texture {
        Some(texture) => egui::Image::from_texture(&texture).corner_radius(CornerRadius::same((size / 2.0) as u8)).paint_at(ui, rect),
        None => initial(ui, rect, name),
    }
}

fn vector(bytes: &[u8]) -> Option<egui::ColorImage> {
    use resvg::{tiny_skia, usvg};
    let text = std::str::from_utf8(bytes).ok().filter(|text| !text.contains("filter") && !text.contains("<!ENTITY"))?;
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(text, &options).ok()?;
    let scale = 64.0 / tree.size().width().max(tree.size().height());
    let side = |length: f32| (length * scale).round().clamp(1.0, 64.0) as u32;
    let mut pixels = tiny_skia::Pixmap::new(side(tree.size().width()), side(tree.size().height()))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixels.as_mut());
    Some(egui::ColorImage::from_rgba_premultiplied([pixels.width() as usize, pixels.height() as usize], pixels.data()))
}

pub(super) fn tile(painter: &egui::Painter, rect: egui::Rect, letters: &str, tint: u8) {
    let (fill, ink) = tint_colors(tint);
    painter.rect_filled(rect, 5.0, fill);
    let lay = |size: f32| painter.layout_no_wrap(letters.to_string(), strong(size), ink);
    let size = if letters.chars().count() > 1 { (rect.height() * 0.5).max(8.0) } else { rect.height() * 0.62 };
    let (mut galley, room) = (lay(size), rect.width() - 1.0);
    if galley.size().x > room {
        galley = lay(size * room / galley.size().x);
    }
    painter.galley(rect.center() - galley.size() / 2.0, galley, ink);
}

fn chosen(path: &Path) -> Option<egui::ColorImage> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 16 * MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    matches!(image::guess_format(&bytes).ok()?, image::ImageFormat::Png | image::ImageFormat::Jpeg).then(|| raster(bytes)).flatten()
}

fn keep_picture(core: &Core, project: &str, path: &Path) -> Result<(), String> {
    let png = chosen(path).and_then(|pixels| crate::remote::png_of(&pixels)).ok_or("Leo can't read this picture")?;
    core.set_project_picture(project, &png)
}

type Face = (u8, [(f32, f32); 4]);

const SHAPES: [&[(u8, u8, u8)]; STACKS] = [
    &[(0, 0, 1), (0, 1, 0), (1, 0, 0)],
    &[(0, 0, 0), (0, 0, 1), (0, 0, 2), (0, 1, 0), (0, 1, 1), (0, 2, 0)],
    &[(0, 0, 0), (0, 0, 1), (0, 0, 2)],
    &[(0, 1, 0), (0, 1, 1), (1, 0, 0), (1, 0, 1)],
    &[(0, 2, 0), (1, 2, 0), (2, 2, 0)],
    &[(0, 0, 0), (0, 1, 0), (1, 0, 0), (1, 1, 0)],
    &[(0, 0, 0), (0, 1, 0), (0, 2, 0), (1, 0, 0), (2, 0, 0)],
    &[(0, 1, 0), (1, 0, 0), (1, 1, 0), (0, 0, 0), (0, 0, 1), (0, 1, 1)],
    &[(0, 0, 0)],
    &[(1, 1, 0), (0, 1, 0), (1, 0, 0), (2, 1, 0), (1, 2, 0), (1, 1, 1)],
    &[(0, 0, 0), (0, 0, 1), (0, 1, 0), (0, 1, 1), (1, 0, 0), (1, 0, 1), (1, 1, 0), (1, 1, 1)],
    &[(0, 0, 0), (0, 0, 1), (1, 0, 0), (1, 0, 1), (2, 0, 0)],
    &[(0, 1, 0), (1, 0, 0)],
    &[(0, 2, 0), (1, 1, 0), (1, 1, 1), (2, 0, 0)],
    &[(0, 2, 0), (0, 2, 1), (1, 1, 0), (2, 0, 0), (2, 0, 1)],
    &[(0, 2, 0), (0, 2, 1), (2, 0, 0), (2, 0, 1), (0, 2, 2), (1, 1, 2), (2, 0, 2)],
    &[(1, 1, 0), (1, 1, 1), (0, 2, 1), (2, 0, 1)],
    &[(0, 0, 0), (0, 1, 0), (0, 2, 0), (1, 0, 0), (1, 2, 0), (2, 0, 0), (2, 1, 0), (2, 2, 0)],
    &[(0, 0, 0), (1, 0, 0), (1, 1, 0), (2, 1, 0)],
    &[(0, 0, 0), (0, 1, 0), (1, 0, 0), (1, 1, 0), (0, 1, 1), (1, 0, 1)],
    &[(0, 0, 0), (0, 1, 0), (0, 2, 0), (0, 0, 1), (0, 1, 1), (0, 2, 1)],
];
const EDGE: f32 = 0.35;

fn faces(stack: usize) -> Vec<Face> {
    let (half, slope, tall, gap) = (3.6, 1.8, 3.42, 0.34);
    let mut cells = SHAPES[stack % STACKS].to_vec();
    cells.sort_by_key(|(i, j, k)| (i + j, *k));
    let tops: Vec<(f32, f32)> = cells
        .into_iter()
        .map(|(i, j, k)| (f32::from(i), f32::from(j), f32::from(k)))
        .map(|(i, j, k)| ((i - j) * (half + gap), (i + j) * (slope + gap / 2.0) - k * (tall + gap * 0.55)))
        .collect();
    let span = |at: fn(&(f32, f32)) -> f32, before: f32, after: f32| {
        let (low, high) = tops.iter().map(at).fold((f32::MAX, f32::MIN), |(low, high), v| (low.min(v), high.max(v)));
        (low - before, high + after)
    };
    let ((left, right), (top, bottom)) = (span(|t| t.0, half, half), span(|t| t.1, 0.0, 2.0 * slope + tall));
    let most = if tops.len() > 1 { 1.28 } else { 1.75 };
    let scale = (15.0 / (right - left)).min(15.0 / (bottom - top)).min(most);
    let place = |x: f32, y: f32| (8.0 + (x - (left + right) / 2.0) * scale, 8.0 + (y - (top + bottom) / 2.0) * scale);
    let block = |(x, y): (f32, f32)| {
        let at = |dx: f32, dy: f32| place(x + dx, y + dy);
        [
            (239, [at(0.0, 0.0), at(half, slope), at(0.0, 2.0 * slope), at(-half, slope)]),
            (160, [at(-half, slope), at(0.0, 2.0 * slope), at(0.0, 2.0 * slope + tall), at(-half, slope + tall)]),
            (92, [at(half, slope), at(0.0, 2.0 * slope), at(0.0, 2.0 * slope + tall), at(half, slope + tall)]),
        ]
    };
    tops.into_iter().flat_map(block).collect()
}

pub(super) fn blocks(painter: &egui::Painter, rect: egui::Rect, stack: usize) {
    let scale = rect.width() / 16.0;
    for (gray, points) in faces(stack) {
        let points = points.iter().map(|(x, y)| rect.min + egui::vec2(*x, *y) * scale).collect();
        painter.add(egui::Shape::convex_polygon(points, Color32::from_gray(gray), Stroke::new(EDGE * scale, Color32::from_gray(9))));
    }
}

pub(crate) fn blocks_picture(stack: usize) -> Option<egui::ColorImage> {
    let face = |(gray, points): Face| {
        let points: Vec<String> = points.iter().map(|(x, y)| format!("{x:.2},{y:.2}")).collect();
        format!(r#"<polygon points="{}" fill="rgb({gray},{gray},{gray})"/>"#, points.join(" "))
    };
    let faces: String = faces(stack).into_iter().map(face).collect();
    vector(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><g stroke="rgb(9,9,9)" stroke-width="{EDGE}" stroke-linejoin="round">{faces}</g></svg>"#).as_bytes())
}

impl App {
    pub(super) fn project_icon(&mut self, ui: &mut Ui, project: &Project, size: f32) -> egui::Response {
        self.project_badge(ui, project, size, Sense::click())
    }

    pub(super) fn project_badge(&mut self, ui: &mut Ui, project: &Project, size: f32, sense: Sense) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), sense);
        if !ui.is_rect_visible(rect) {
            return response;
        }
        if project.id.is_empty() {
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon::FOLDER_DASHED, icon_font(size * 0.9), p().muted);
            return response;
        }
        let (letters, tint) = project.tile();
        if project.icon.is_tile() {
            tile(ui.painter(), rect, &letters, tint);
            return response;
        }
        let picture = project.icon.picture;
        if let Some(stack) = project.blocks() {
            blocks(ui.painter(), rect, stack);
            return response;
        }
        let key = if picture > 0 { format!("{}:{picture}", project.id) } else { project.path.clone() };
        let slot = self.project_icons.entry(key).or_insert_with(|| {
            let (root, saved) = (PathBuf::from(&project.path), self.core.store.icon_path(&project.id));
            ProjectIcon::Loading(spawn_job(ui.ctx(), move || if picture > 0 { chosen(&saved) } else { find(&root) }))
        });
        if let ProjectIcon::Loading(job) = slot {
            let done = job.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(found) = done {
                *slot = found.map_or(ProjectIcon::Missing, |pixels| ProjectIcon::Texture(ui.ctx().load_texture(&project.path, pixels, egui::TextureOptions::LINEAR)));
            }
        }
        match slot {
            ProjectIcon::Texture(texture) => {
                let [width, height] = texture.size().map(|side| side as f32);
                let fitted = egui::vec2(width, height) * (size / width.max(height).max(1.0));
                egui::Image::from_texture(&*texture).corner_radius(4).paint_at(ui, egui::Rect::from_center_size(rect.center(), fitted));
            }
            ProjectIcon::Loading(_) | ProjectIcon::Missing => {
                tile(ui.painter(), rect, &letters, tint);
            }
        }
        response
    }

    pub(super) fn icon_menu(&mut self, ui: &mut Ui, project: &Project, badge: egui::Response) {
        badge.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Change icon"));
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&badge));
        if open || badge.has_focus() {
            ui.painter().rect_stroke(badge.rect.expand(1.5), 6, Stroke::new(1.5, if open { p().faint } else { p().text }), egui::StrokeKind::Outside);
        }
        self.hot.insert("project-icon", badge.rect);
        let badge = badge.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Change icon");
        let draft_id = egui::Id::new("project-icon-letters");
        let (letters, tint) = project.tile();
        let (mut icon, mut choose, mut reset) = (project.icon.clone(), false, false);
        let shown = egui::Popup::menu(&badge).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            menu_rows(ui);
            ui.set_width(228.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let mut draft = ui.data(|d| d.get_temp::<String>(draft_id)).unwrap_or(letters);
                let edit = egui::TextEdit::singleline(&mut draft).char_limit(2).font(medium(14.0)).horizontal_align(Align::Center);
                let edit = ui.add_sized([44.0, 36.0], text_field(edit).margin(Margin::symmetric(4, 9)));
                edit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Letters"));
                self.hot.insert("project-icon-letters", edit.rect);
                if edit.changed() {
                    icon.letters = draft.chars().filter(|c| !c.is_whitespace() && !c.is_control()).take(2).collect();
                    icon.picture = 0;
                    ui.data_mut(|d| d.insert_temp(draft_id, draft));
                }
                ui.add_space(4.0);
                for at in 0..ICON_TINTS {
                    let (rect, swatch) = ui.allocate_exact_size(egui::Vec2::splat(28.0), Sense::click());
                    let on = icon.picture == 0 && at == tint;
                    swatch.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, format!("Color {}", at + 1)));
                    ui.painter().circle_filled(rect.center(), 10.0, tint_colors(at).1);
                    if on || swatch.has_focus() || swatch.hovered() {
                        ui.painter().circle_stroke(rect.center(), 12.5, Stroke::new(1.5, if on || swatch.has_focus() { p().text } else { p().faint }));
                    }
                    if at == 0 {
                        self.hot.insert("project-icon-color", rect);
                    }
                    if swatch.clicked() {
                        (icon.tint, icon.picture) = (Some(at), 0);
                    }
                }
            });
            ui.add_space(6.0);
            choose = menu_item(ui, icon::IMAGE, "Choose picture…", "", p().text).clicked();
            if !project.icon.is_automatic() && menu_item(ui, icon::ARROW_COUNTER_CLOCKWISE, "Use automatic icon", "", p().text).clicked() {
                (icon, reset) = (Default::default(), true);
                ui.close();
            }
        });
        if shown.is_none() || choose || reset {
            ui.data_mut(|d| d.remove::<String>(draft_id));
        }
        if icon != project.icon {
            self.core.set_project_icon(&project.id, icon);
        }
        if choose {
            egui::Popup::close_all(ui.ctx());
            let (core, ctx, id, job) = (self.core.clone(), ui.ctx().clone(), project.id.clone(), Job::default());
            self.icon_job = Some(Arc::clone(&job));
            crate::mac::choose_file(&["png", "jpg", "jpeg"], move |path| {
                let (core, ctx, id, job) = (core.clone(), ctx.clone(), id.clone(), job.clone());
                std::thread::spawn(move || {
                    *job.lock().unwrap_or_else(|e| e.into_inner()) = Some(keep_picture(&core, &id, &path));
                    ctx.request_repaint();
                });
            });
        }
    }

    pub(super) fn take_icon(&mut self) {
        let Some(result) = self.icon_job.as_ref().and_then(details::take) else { return };
        self.icon_job = None;
        if let Err(error) = result {
            self.toast_as(Tone::Bad, error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stack_looks_different_and_fits_its_square() {
        let pictures: std::collections::HashSet<Vec<u8>> = (0..STACKS).map(|stack| blocks_picture(stack).unwrap().as_raw().to_vec()).collect();
        assert_eq!(pictures.len(), STACKS);
        for (x, y) in (0..STACKS).flat_map(faces).flat_map(|(_, points)| points) {
            assert!((0.4..=15.6).contains(&x) && (0.4..=15.6).contains(&y), "{x} {y}");
        }
    }

    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_icon_is_drawn_from_its_largest_size_alone() {
        let png = crate::mac::app_icon("/System/Applications/Utilities/Terminal.app").unwrap();
        assert!(image::load_from_memory(&png).unwrap().width() >= 256);
        let icon = raster(png).unwrap();
        assert_eq!(icon.size, [64, 64]);
        assert!(icon.pixels.iter().filter(|pixel| pixel.a() > 200).count() > 2000);
    }

    #[test]
    fn a_project_icon_is_found_in_order_and_junk_is_skipped() {
        let dir = Temp(std::env::temp_dir().join(format!("leo-icon-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(dir.0.join("public/favicon.png")).unwrap();
        assert!(find(&dir.0).is_none());
        std::fs::write(dir.0.join("public/favicon.ico"), "not an image").unwrap();
        std::fs::write(dir.0.join("icon.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"><rect width="8" height="4"/></svg>"#).unwrap();
        assert_eq!(find(&dir.0).map(|pixels| pixels.size), Some([64, 32]));
        std::fs::create_dir_all(dir.0.join("assets")).unwrap();
        image::RgbaImage::from_pixel(256, 128, image::Rgba([1, 2, 3, 255])).save(dir.0.join("assets/icon.png")).unwrap();
        assert_eq!(find(&dir.0).map(|pixels| pixels.size), Some([64, 32]));
        let mut padded = image::RgbaImage::new(64, 64);
        (8..56).for_each(|x| (8..56).for_each(|y| padded.put_pixel(x, y, image::Rgba([9, 9, 9, 255]))));
        padded.save(dir.0.join("assets/icon.png")).unwrap();
        assert_eq!(find(&dir.0).map(|pixels| pixels.size), Some([48, 48]));
        let git = |args: &[&str]| assert!(std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(&dir.0).output().unwrap().status.success(), "{args:?}");
        git(&["init", "-q"]);
        git(&["add", "assets/icon.png"]);
        git(&["commit", "-qm", "logo"]);
        git(&["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
        std::fs::write(dir.0.join("icon.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4"/></svg>"#).unwrap();
        std::fs::remove_file(dir.0.join("assets/icon.png")).unwrap();
        assert_eq!(find(&dir.0).map(|pixels| pixels.size), Some([48, 48]));
    }

    #[test]
    fn an_icon_cannot_pull_in_other_files_or_run_filters() {
        let secret = Temp(std::env::temp_dir().join(format!("leo-icon-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&secret.0).unwrap();
        let image = secret.0.join("secret.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255])).save(&image).unwrap();
        let linking = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image href="{}" width="8" height="8"/></svg>"#, image.display());
        assert!(vector(linking.as_bytes()).is_none_or(|pixels| pixels.pixels.iter().all(|pixel| pixel.a() == 0)));
        let filtered = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><filter id="f"><feTurbulence numOctaves="999999999"/></filter></svg>"#;
        assert!(vector(filtered.as_bytes()).is_none());
        assert!(vector(&[0x1f, 0x8b, 8, 0]).is_none());
    }

    #[test]
    fn a_chosen_picture_is_kept_small_and_a_renamed_text_file_is_refused() {
        let dir = crate::core::tests::TestDir::new();
        let core = Core::new(crate::store::Store::open(dir.0.join("data")), || {});
        let folder = dir.0.join("campus");
        std::fs::create_dir_all(&folder).unwrap();
        let project = core.open_project(folder.to_str().unwrap());
        let (good, bad) = (dir.0.join("logo.png"), dir.0.join("broken.png"));
        image::RgbaImage::from_pixel(300, 150, image::Rgba([1, 2, 3, 255])).save(&good).unwrap();
        std::fs::write(&bad, "not a picture").unwrap();
        keep_picture(&core, &project, &good).unwrap();
        let kept = core.lock().project(&project).unwrap().icon.clone();
        assert!(kept.picture > 0);
        std::fs::remove_file(&good).unwrap();
        assert_eq!(chosen(&core.store.icon_path(&project)).unwrap().size, [64, 32]);
        assert_eq!(keep_picture(&core, &project, &bad).unwrap_err(), "Leo can't read this picture");
        assert_eq!(core.lock().project(&project).unwrap().icon, kept, "a failed choice changes nothing");
        core.set_project_icon(&project, Default::default());
        assert!(!core.store.icon_path(&project).exists());
    }

    #[test]
    fn an_icon_symlink_cannot_leave_the_project_folder() {
        let dir = Temp(std::env::temp_dir().join(format!("leo-icon-{}", uuid::Uuid::new_v4())));
        let outside = Temp(std::env::temp_dir().join(format!("leo-icon-out-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::create_dir_all(&outside.0).unwrap();
        let target = outside.0.join("secret.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 255, 0, 255])).save(&target).unwrap();
        std::os::unix::fs::symlink(&target, dir.0.join("icon.png")).unwrap();
        assert!(find(&dir.0).is_none());
    }
}

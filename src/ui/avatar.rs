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
];
const MAX_BYTES: u64 = 1024 * 1024;

pub(super) enum ProjectIcon {
    Loading(Job<Option<egui::ColorImage>>),
    Texture(egui::TextureHandle),
    Missing,
}

pub(crate) fn find(root: &Path) -> Option<egui::ColorImage> {
    let real_root = std::fs::canonicalize(root).ok()?;
    FILES.iter().find_map(|name| load(&real_root, &real_root.join(name)))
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
    let bytes = std::fs::read(&real).ok()?;
    if real.extension().is_some_and(|extension| extension == "svg") {
        return vector(&bytes);
    }
    raster(bytes)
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

pub(super) fn tile_color(name: &str) -> Color32 {
    let hash = name.bytes().fold(2_166_136_261_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(16_777_619));
    TILES[hash as usize % TILES.len()]
}

pub(super) fn letter(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

pub(super) fn cubes(painter: &egui::Painter, rect: egui::Rect) {
    let scale = rect.width() / 16.0;
    let edge = Stroke::new(0.35 * scale, Color32::from_gray(9));
    for (x, top, bottom) in [(8.0, 1.4, 8.42), (4.2, 6.8, 13.82), (11.8, 6.8, 13.82)] {
        let at = |dx: f32, y: f32| rect.min + egui::vec2(x + dx, y) * scale;
        let faces = [
            (239, [at(0.0, top), at(3.6, top + 1.8), at(0.0, top + 3.6), at(-3.6, top + 1.8)]),
            (160, [at(-3.6, top + 1.8), at(0.0, top + 3.6), at(0.0, bottom), at(-3.6, bottom - 1.8)]),
            (92, [at(3.6, top + 1.8), at(0.0, top + 3.6), at(0.0, bottom), at(3.6, bottom - 1.8)]),
        ];
        for (gray, points) in faces {
            painter.add(egui::Shape::convex_polygon(points.to_vec(), Color32::from_gray(gray), edge));
        }
    }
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
        if project.holds_repos {
            cubes(ui.painter(), rect);
            return response;
        }
        let slot = self.project_icons.entry(project.path.clone()).or_insert_with(|| {
            let root = PathBuf::from(&project.path);
            ProjectIcon::Loading(spawn_job(ui.ctx(), move || find(&root)))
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
                ui.painter().rect_filled(rect, 5.0, tile_color(&project.name));
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, letter(&project.name), medium(size * 0.62), Color32::WHITE);
            }
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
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
    fn a_name_always_gets_the_same_tile() {
        assert_eq!(tile_color("leo-code"), tile_color("leo-code"));
        assert_eq!(letter("-leo"), "L");
        assert_eq!(letter("--"), "?");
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

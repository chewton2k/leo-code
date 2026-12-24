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

pub(super) enum Found {
    Svg(Arc<[u8]>),
    Pixels(egui::ColorImage),
}

pub(super) enum ProjectIcon {
    Loading(Job<Option<Found>>),
    Svg(Arc<[u8]>),
    Texture(egui::TextureHandle),
    Missing,
}

fn find(root: &Path) -> Option<Found> {
    FILES.iter().find_map(|name| load(&root.join(name)))
}

fn load(path: &Path) -> Option<Found> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if path.extension().is_some_and(|extension| extension == "svg") {
        return Some(Found::Svg(bytes.into()));
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let small = reader.decode().ok()?.thumbnail(64, 64).to_rgba8();
    Some(Found::Pixels(egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw())))
}

fn tile_color(name: &str) -> Color32 {
    let hash = name.bytes().fold(2_166_136_261_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(16_777_619));
    TILES[hash as usize % TILES.len()]
}

fn letter(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

impl App {
    pub(super) fn project_icon(&mut self, ui: &mut Ui, project: &Project, size: f32) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::click());
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let slot = self.project_icons.entry(project.path.clone()).or_insert_with(|| {
            let root = PathBuf::from(&project.path);
            ProjectIcon::Loading(spawn_job(ui.ctx(), move || find(&root)))
        });
        if let ProjectIcon::Loading(job) = slot {
            let done = job.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(found) = done {
                *slot = match found {
                    Some(Found::Svg(bytes)) => ProjectIcon::Svg(bytes),
                    Some(Found::Pixels(pixels)) => ProjectIcon::Texture(ui.ctx().load_texture(&project.path, pixels, egui::TextureOptions::LINEAR)),
                    None => ProjectIcon::Missing,
                };
            }
        }
        match slot {
            ProjectIcon::Svg(bytes) => {
                egui::Image::from_bytes(format!("bytes://{}/icon.svg", project.path), bytes.clone()).corner_radius(4).paint_at(ui, rect);
            }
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
        std::fs::write(dir.0.join("icon.svg"), "<svg/>").unwrap();
        assert!(matches!(find(&dir.0), Some(Found::Svg(_))));
        std::fs::create_dir_all(dir.0.join("assets")).unwrap();
        image::RgbaImage::from_pixel(256, 128, image::Rgba([1, 2, 3, 255])).save(dir.0.join("assets/icon.png")).unwrap();
        assert!(matches!(find(&dir.0), Some(Found::Pixels(pixels)) if pixels.size == [64, 32]));
    }

    #[test]
    fn a_name_always_gets_the_same_tile() {
        assert_eq!(tile_color("leo-code"), tile_color("leo-code"));
        assert_eq!(letter("-leo"), "L");
        assert_eq!(letter("--"), "?");
    }
}

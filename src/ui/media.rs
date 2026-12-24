use super::composer::{ImagePreview, decode_preview};
use super::*;
use eframe::egui::{RichText, Sense, Ui};
use std::path::{Path, PathBuf};

const PICTURE_MAX: u32 = 1280;
const THUMBNAIL_WAIT: Duration = Duration::from_secs(15);

#[derive(Debug, PartialEq)]
pub(super) enum Part<'a> {
    Text(&'a str),
    File { name: &'a str, target: &'a str },
}

pub(super) fn parts(text: &str) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    let (mut at, mut rest, mut fence) = (0, 0, None);
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let fenced = fence.is_some();
        if thread::code_fence(line, &mut fence) || fenced {
            continue;
        }
        let Some(file) = file_line(line) else { continue };
        if !text[rest..start].trim().is_empty() {
            parts.push(Part::Text(&text[rest..start]));
        }
        parts.push(file);
        rest = at;
    }
    if !text[rest..].trim().is_empty() {
        parts.push(Part::Text(&text[rest..]));
    }
    parts
}

fn file_line(line: &str) -> Option<Part<'_>> {
    if line.starts_with("    ") || line.starts_with('\t') {
        return None;
    }
    let line = line.trim();
    let (name, target) = line.strip_prefix('!').unwrap_or(line).strip_prefix('[')?.strip_suffix(')')?.split_once("](")?;
    let target = target.strip_prefix('<').and_then(|t| t.strip_suffix('>')).unwrap_or(target);
    let target = target.strip_prefix("file://").unwrap_or(target);
    let local = !name.contains(']') && !target.contains("](") && !target.contains("://");
    (local && is_page(Path::new(target)).is_some()).then_some(Part::File { name, target })
}

fn is_page(path: &Path) -> Option<bool> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" => Some(false),
        "html" | "htm" => Some(true),
        _ => None,
    }
}

pub(super) fn resolve(target: &str, cwd: &str) -> PathBuf {
    let target = target.replace("%20", " ");
    match target.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest),
        None => Path::new(cwd).join(target),
    }
}

fn openable(path: &Path) -> Option<(PathBuf, bool)> {
    let real = path.canonicalize().ok().filter(|real| real.is_file())?;
    let page = is_page(&real)?;
    Some((real, page))
}

fn picture(path: &Path) -> Option<egui::ColorImage> {
    let (real, page) = openable(path)?;
    if !page {
        return decode_preview(&real, PICTURE_MAX);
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

fn open_file(path: PathBuf) {
    std::thread::spawn(move || {
        let Some((real, page)) = openable(&path) else { return };
        let mut open = std::process::Command::new("open");
        if !page {
            open.args(["-a", "Preview"]);
        }
        let _ = open.arg(real).status();
    });
}

impl App {
    pub(super) fn file_card(&mut self, ui: &mut Ui, item: &str, name: &str, path: &Path) {
        let preview = self.shown_files.entry((item.to_owned(), path.to_owned())).or_insert_with(|| {
            let path = path.to_owned();
            ImagePreview::Loading(spawn_job(ui.ctx(), move || picture(&path)))
        });
        if let ImagePreview::Loading(job) = preview {
            let loaded = job.lock().unwrap().take();
            if let Some(image) = loaded {
                *preview = ImagePreview::Ready(image.map(|image| ui.ctx().load_texture(name, image, egui::TextureOptions::LINEAR)));
            }
        }
        let file = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        let label = if name.is_empty() { file.as_ref() } else { name };
        let action = if is_page(path) == Some(true) { "Open in browser" } else { "Open in Preview" };
        card(p().tint).show(ui, |ui| {
            ui.set_width(ui.available_width().min(560.0));
            let mut open = false;
            match preview {
                ImagePreview::Loading(_) => {
                    ui.add_sized([ui.available_width(), 180.0], egui::Spinner::new().size(20.0));
                }
                ImagePreview::Ready(Some(texture)) => {
                    let image = egui::Image::from_texture(egui::load::SizedTexture::from_handle(texture))
                        .max_size(egui::vec2(ui.available_width(), 360.0))
                        .corner_radius(8)
                        .sense(Sense::click());
                    let response = ui.add(image);
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
                    open = response.clicked();
                }
                ImagePreview::Ready(None) => {
                    ui.label(RichText::new("No preview for this file").color(p().muted));
                }
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    open |= ui.small_button(action).clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(label).color(p().muted)).truncate()).on_hover_text(path.to_string_lossy());
                    });
                });
            });
            if open {
                open_file(path.to_owned());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_local_picture_or_page_alone_on_its_line_becomes_a_card() {
        let text = "Before\n![home](/tmp/a.png)\n[mockup](<file:///tmp/my page.html>)\nAfter [inline](/tmp/b.png)\n```\n![code](/tmp/c.png)\n```\n";
        let found = parts(text);
        assert_eq!(found[0], Part::Text("Before\n"));
        assert_eq!(found[1], Part::File { name: "home", target: "/tmp/a.png" });
        assert_eq!(found[2], Part::File { name: "mockup", target: "/tmp/my page.html" });
        assert!(matches!(found[3], Part::Text(rest) if rest.contains("inline") && rest.contains("code")));
        assert_eq!(found.len(), 4);
        for line in ["![web](https://example.com/a.png)", "[source](src/main.rs)", "[a](x.png) and [b](y.png)", "    ![indented](/tmp/a.png)", "- [ ] task"] {
            assert_eq!(parts(line), [Part::Text(line)], "{line}");
        }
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
    }
}

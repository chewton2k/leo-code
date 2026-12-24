use super::*;
use crate::mac::WebView;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Url(String),
    File(PathBuf),
}

pub(super) fn target(input: &str, folder: Option<&Path>) -> Option<Target> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if input.starts_with("http://") || input.starts_with("https://") {
        return Some(Target::Url(input.to_owned()));
    }
    if input.contains("://") && !input.starts_with("file://") {
        return None;
    }
    let local = ["localhost", "127.0.0.1", "[::1]"]
        .iter()
        .any(|host| input.strip_prefix(host).is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/'])));
    if local {
        return Some(Target::Url(format!("http://{input}")));
    }
    if let Some(port) = input.strip_prefix(':')
        && port.split('/').next().is_some_and(|port| port.parse::<u16>().is_ok())
    {
        return Some(Target::Url(format!("http://localhost:{port}")));
    }
    let every = ["0.0.0.0", "[::]"]
        .iter()
        .find_map(|host| input.strip_prefix(host).filter(|rest| rest.is_empty() || rest.starts_with([':', '/'])));
    if let Some(rest) = every {
        return Some(Target::Url(format!("http://localhost{rest}")));
    }
    let path = input.strip_prefix("file://").unwrap_or(input);
    let absolute = path.starts_with('/') || path.starts_with("~/");
    let relative_page = media::is_page(Path::new(path)) == Some(true) && !path.split_once('/').is_some_and(|(host, _)| host.trim_start_matches('.').contains('.'));
    if absolute || relative_page {
        return Some(Target::File(media::resolve(path, folder.and_then(Path::to_str).unwrap_or_default())));
    }
    (input.contains('.') && !input.contains(char::is_whitespace)).then(|| Target::Url(format!("https://{input}")))
}

#[derive(Default)]
pub(super) struct Preview {
    address: String,
    target: Option<Target>,
    note: Option<String>,
    spot: Option<egui::Rect>,
    view: Option<WebView>,
    typing_in_page: bool,
}

impl Preview {
    pub(super) fn open(&mut self, target: Target) {
        self.view = None;
        self.note = None;
        self.address = match &target {
            Target::Url(url) => url.clone(),
            Target::File(path) => path.to_string_lossy().into_owned(),
        };
        if let Target::File(path) = &target
            && !media::openable(path).is_some_and(|(_, page)| page)
        {
            self.note = Some("Only an HTML file that exists can be previewed".into());
        }
        self.target = Some(target);
    }

    pub(super) fn start_frame(&mut self) {
        self.spot = None;
    }

    pub(super) fn settle(&mut self, ctx: &egui::Context) {
        let Some(spot) = self.spot else {
            self.view = None;
            return;
        };
        if covered(ctx, spot) {
            if let Some(view) = &mut self.view {
                view.hide();
            }
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if self.view.is_none() {
            self.view = match &self.target {
                Some(Target::Url(url)) => WebView::url(url),
                Some(Target::File(path)) => media::openable(path).and_then(|(real, _)| WebView::file(&real)),
                None => None,
            };
        }
        let Some(view) = &mut self.view else {
            self.note = Some("Could not open this page here. Try Open in browser.".into());
            ctx.request_repaint();
            return;
        };
        let zoom = ctx.zoom_factor();
        view.place([spot.min.x, spot.min.y, spot.width(), spot.height()].map(|side| side * zoom));
        let focused = view.focused();
        let wanted_elsewhere = focused && self.typing_in_page && ctx.egui_wants_keyboard_input();
        if wanted_elsewhere {
            view.release_focus();
        } else if focused && !self.typing_in_page {
            ctx.memory_mut(|memory| memory.stop_text_input());
            ctx.request_repaint();
        }
        self.typing_in_page = focused && !wanted_elsewhere;
        if view.loading() {
            ctx.request_repaint_after(Duration::from_millis(200));
        } else if view.failed() {
            self.view = None;
            self.note = Some("Could not load this page. Is the server running?".into());
            ctx.request_repaint();
        }
    }

    fn content(&mut self, ui: &mut Ui, folder: Option<&Path>) {
        let mut go = false;
        let mut reload = false;
        let mut outside = false;
        Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let button = |ui: &mut Ui, glyph, name: &str| {
                        let response = ui.add_enabled(self.target.is_some(), egui::Button::new(ico(glyph).color(p().muted)).frame(false));
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
                        response.clicked()
                    };
                    outside = button(ui, icon::ARROW_SQUARE_OUT, "Open in browser");
                    reload = button(ui, icon::ARROW_CLOCKWISE, "Reload preview");
                    let field = egui::TextEdit::singleline(&mut self.address)
                        .hint_text("localhost:3000 or an .html file")
                        .margin(Margin::symmetric(10, 6))
                        .desired_width(ui.available_width());
                    let response = ui.add(field);
                    go = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                });
            });
        });
        if go {
            match target(&self.address, folder) {
                Some(target) => self.open(target),
                None => self.note = Some("Type a web address, a local port or an .html file".into()),
            }
        }
        if reload && let Some(target) = self.target.clone() {
            self.open(target);
        }
        match &self.target {
            Some(Target::Url(url)) if outside => ui.ctx().open_url(egui::OpenUrl::new_tab(url)),
            Some(Target::File(path)) if outside => media::open_file(path.clone()),
            _ => {}
        }
        let message = self.note.as_deref().or_else(|| self.target.is_none().then_some("Show a local server or an HTML file beside the thread."));
        match message {
            Some(message) => {
                Frame::new().inner_margin(16).show(ui, |ui| ui.add(egui::Label::new(RichText::new(message).color(p().muted)).wrap()));
            }
            None => {
                let mut spot = ui.available_rect_before_wrap();
                spot.min.x += 8.0;
                ui.allocate_rect(spot, Sense::hover());
                self.spot = spot.is_positive().then_some(spot);
            }
        }
    }
}

fn covered(ctx: &egui::Context, spot: egui::Rect) -> bool {
    ctx.memory(|memory| {
        memory.top_modal_layer().is_some()
            || memory.areas().visible_layer_ids().into_iter().any(|layer| {
                layer.order != egui::Order::Background
                    && layer.id != egui::Id::new("changes-overlay")
                    && memory.area_rect(layer.id).is_some_and(|area| area.intersect(spot).is_positive())
            })
    })
}

impl App {
    pub(super) fn preview_content(&mut self, ui: &mut Ui) {
        let folder = self.focused.as_ref().and_then(|(_, thread)| thread.cwd.as_deref()).map(PathBuf::from);
        self.preview.content(ui, folder.as_deref());
    }

    pub(super) fn preview_file(&mut self, path: PathBuf) {
        self.preview.open(Target::File(path));
        self.show_changes = true;
        self.editor.expanded = false;
        self.editor.tab = changes::RightTab::Preview;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_becomes_a_page_a_server_or_nothing() {
        let folder = Some(Path::new("/work/site"));
        let url = |u: &str| Some(Target::Url(u.into()));
        let file = |f: &str| Some(Target::File(f.into()));
        for (input, expected) in [
            (" localhost:3000 ", url("http://localhost:3000")),
            ("127.0.0.1:8080/a", url("http://127.0.0.1:8080/a")),
            ("0.0.0.0:3000", url("http://localhost:3000")),
            ("[::]:8000/a", url("http://localhost:8000/a")),
            (":5173", url("http://localhost:5173")),
            ("http://example.com", url("http://example.com")),
            ("example.com", url("https://example.com")),
            ("example.com/index.html", url("https://example.com/index.html")),
            ("mockup.html", file("/work/site/mockup.html")),
            ("out/page.html", file("/work/site/out/page.html")),
            ("./page.html", file("/work/site/./page.html")),
            ("/tmp/a.html", file("/tmp/a.html")),
            ("file:///tmp/a.html", file("/tmp/a.html")),
            ("localhost.example.com", url("https://localhost.example.com")),
            ("javascript:alert(1)", None),
            ("ftp://example.com", None),
            ("two words", None),
            ("", None),
        ] {
            assert_eq!(target(input, folder), expected, "{input}");
        }
    }

    #[test]
    fn a_floating_layer_over_the_page_covers_it() {
        let spot = egui::Rect::from_min_size(egui::pos2(400.0, 100.0), egui::vec2(200.0, 200.0));
        let covered_by = |id: &str, at: egui::Pos2| {
            let ctx = egui::Context::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
            for _ in 0..2 {
                let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    egui::Area::new(egui::Id::new(id)).fixed_pos(at).show(ui.ctx(), |ui| {
                        ui.label("over");
                    });
                });
            }
            let layers = ctx.memory(|memory| {
                let visible = memory.areas().visible_layer_ids();
                visible.into_iter().map(|layer| (layer.order, memory.area_rect(layer.id))).collect::<Vec<_>>()
            });
            (covered(&ctx, spot), layers)
        };
        let (over, layers) = covered_by("menu", egui::pos2(450.0, 150.0));
        assert!(over, "{layers:?}");
        assert!(!covered_by("menu", egui::pos2(10.0, 10.0)).0);
        assert!(!covered_by("changes-overlay", egui::pos2(450.0, 150.0)).0);
    }

    #[test]
    fn only_an_html_file_that_exists_is_previewed() {
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Temp(std::env::temp_dir().join(format!("leo-preview-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&dir.0).unwrap();
        let (page, other) = (dir.0.join("a.html"), dir.0.join("a.txt"));
        std::fs::write(&page, "<p>a</p>").unwrap();
        std::fs::write(&other, "a").unwrap();
        let mut preview = Preview::default();
        preview.open(Target::File(page));
        assert!(preview.note.is_none());
        for path in [other, dir.0.join("missing.html")] {
            preview.open(Target::File(path));
            assert!(preview.note.is_some());
        }
    }
}

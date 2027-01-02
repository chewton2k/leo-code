use super::*;
use crate::mac::WebView;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

const POINT: &str = include_str!("point.js");
const ANSWER_LIMIT: usize = 16 * 1024;
const ASK_EVERY: Duration = Duration::from_millis(100);
const LOAD_HIDDEN_FOR: Duration = Duration::from_secs(5);
const SNAP_WAIT: Duration = Duration::from_secs(10);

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
enum Snap {
    #[default]
    Idle,
    Taking(crate::mac::Shot, Instant),
    Saving(Job<Option<PathBuf>>),
}

#[derive(Default)]
pub(super) struct Preview {
    address: String,
    target: Option<Target>,
    note: Option<String>,
    spot: Option<egui::Rect>,
    view: Option<WebView>,
    typing_in_page: bool,
    loading_since: Option<Instant>,
    ready: bool,
    point: Pointing,
    pick_button: Option<egui::Rect>,
    snap: Snap,
    draw_button: Option<egui::Rect>,
    width: Option<f32>,
    page_zoom: f32,
}

#[derive(Default)]
struct Pointing {
    on: bool,
    answers: Rc<RefCell<Vec<String>>>,
    picks: Vec<Pick>,
    painted: Option<String>,
    asked: Option<Instant>,
    waiting: bool,
    origin: Option<String>,
}

impl Pointing {
    fn due(&mut self, key: &str, hidden: bool) -> bool {
        let poll = self.on && !hidden && !self.waiting && self.asked.is_none_or(|at| at.elapsed() >= ASK_EVERY);
        if !poll && self.painted.as_deref() == Some(key) {
            return false;
        }
        (self.asked, self.waiting) = (Some(Instant::now()), true);
        true
    }
}

struct Pick {
    page: String,
    selector: String,
    chip: String,
    quoted: String,
}

impl Pick {
    fn cited(&self, draft: &str, pastes: &HashMap<String, String>) -> bool {
        pastes.get(&self.chip) == Some(&self.quoted) && composer::cited(draft, pastes, &self.chip).is_some()
    }
}

fn plain(text: &str, limit: usize) -> String {
    // Unicode's control and default-ignorable characters, tag characters included.
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
    };
    let kept: String = text.chars().filter(|&c| !hidden(c)).map(|c| if c == '`' { '\'' } else { c }).take(limit).collect();
    kept.trim().to_owned()
}

/// What the page script reports: where it is now, and each click with the page it was made on.
#[derive(serde::Deserialize)]
struct Answer {
    at: String,
    hits: Vec<(String, String, String)>,
}

fn elements(answer: &str) -> Option<Answer> {
    if answer.len() > ANSWER_LIMIT {
        return None;
    }
    let Answer { at, hits } = serde_json::from_str(answer).ok()?;
    let hits = hits
        .iter()
        .take(20)
        .map(|(what, selector, page)| (plain(what, 80), plain(selector, 200), plain(page, 200)))
        .filter(|(what, selector, page)| !what.is_empty() && !selector.is_empty() && !page.is_empty())
        .collect();
    Some(Answer { at: plain(&at, 200), hits })
}

/// The part of a reported page that must not change while pointing. Files share one.
fn origin(page: &str) -> &str {
    if page.starts_with('/') {
        return "";
    }
    let Some(host) = page.find("://").map(|at| at + 3) else { return page };
    &page[..page[host..].find('/').map_or(page.len(), |end| host + end)]
}

impl Preview {
    pub(super) fn file(&self) -> Option<&Path> {
        match &self.target {
            Some(Target::File(path)) => Some(path),
            _ => None,
        }
    }

    pub(super) fn open(&mut self, target: Target) {
        self.drop_view();
        (self.ready, self.loading_since) = (false, None);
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

    fn drop_view(&mut self) {
        self.view = None;
        self.snap = Snap::Idle;
        self.point.on = false;
        self.point.painted = None;
        self.point.answers = Default::default();
        (self.point.waiting, self.point.origin) = (false, None);
    }

    pub(super) fn stop_pointing(&mut self) {
        self.point.on = false;
    }

    fn take_elements(&mut self) -> Vec<(String, String, String)> {
        let answers = std::mem::take(&mut *self.point.answers.borrow_mut());
        if !answers.is_empty() {
            self.point.waiting = false;
        }
        if !self.point.on {
            self.point.origin = None;
            return vec![];
        }
        let mut found = vec![];
        for Answer { at, hits } in answers.iter().filter_map(|answer| elements(answer)) {
            let started = self.point.origin.get_or_insert_with(|| origin(&at).to_owned());
            if std::iter::once(&at).chain(hits.iter().map(|hit| &hit.2)).any(|page| origin(page) != started) {
                self.point.on = false;
                return vec![];
            }
            found.extend(hits);
        }
        found
    }

    fn mark(&mut self, ctx: &egui::Context, picked: &[(String, String)]) {
        let Some(view) = self.view.as_ref().filter(|_| self.ready) else { return };
        let idle = !self.point.on && picked.is_empty();
        if idle && self.point.painted.is_none() {
            return;
        }
        let Ok(picked) = serde_json::to_string(picked) else { return };
        let script = format!("window.leoPoint.sync({}, {picked})", self.point.on);
        let key = format!("{}\n{script}", view.address().unwrap_or_default());
        let hidden = self.spot.is_some_and(|spot| covered(ctx, spot));
        if self.point.due(&key, hidden) {
            view.run(&format!("{POINT}\n{script}"), self.point.answers.clone());
            self.point.painted = (!idle).then_some(key);
        }
        if self.point.on && !hidden {
            ctx.request_repaint_after(ASK_EVERY);
        }
    }

    pub(super) fn start_frame(&mut self) {
        self.spot = None;
    }

    pub(super) fn settle(&mut self, ctx: &egui::Context) {
        let Some(spot) = self.spot else {
            self.drop_view();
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
        let loading = !self.ready && view.loading() && self.loading_since.get_or_insert_with(Instant::now).elapsed() < LOAD_HIDDEN_FOR;
        view.zoom(f64::from(self.page_zoom));
        view.place([spot.min.x, spot.min.y, spot.width(), spot.height()].map(|side| side * zoom), !loading);
        if view.failed() {
            self.drop_view();
            self.note = Some("Could not load this page. Is the server running?".into());
            ctx.request_repaint();
            return;
        }
        if loading {
            ctx.request_repaint_after(ASK_EVERY);
            return;
        }
        if !self.ready {
            self.ready = true;
            ctx.request_repaint();
        }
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
        }
    }

    fn content(&mut self, ui: &mut Ui, folder: Option<&Path>) {
        let mut go = false;
        let mut reload = false;
        let mut outside = false;
        (self.pick_button, self.draw_button) = (None, None);
        Frame::new().inner_margin(Margin { left: 16, right: 20, top: 0, bottom: 8 }).show(ui, |ui| {
            let busy = self.view.as_ref().is_some_and(|view| view.loading());
            let button = |ui: &mut Ui, ready: bool, glyph, name: &str| {
                let response = ui.add_enabled(ready, egui::Button::new(ico(glyph).color(p().muted)).frame(false)).on_hover_text(name);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
                response
            };
            let ready = self.target.is_some();
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                reload = reloading(ui, icon::ARROW_CLOCKWISE, busy, |ui| button(ui, ready, icon::ARROW_CLOCKWISE, "Reload preview")).clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    outside = button(ui, ready, icon::ARROW_SQUARE_OUT, "Open in browser").clicked();
                    let field = text_field(egui::TextEdit::singleline(&mut self.address)
                        .hint_text("localhost:3000 or an .html file")
                        .desired_width(ui.available_width()));
                    let response = ui.add(field);
                    go = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                });
            });
            if !ready {
                return;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (width, glyph, name) in [(Some(390.0), icon::DEVICE_MOBILE, "Phone width"), (Some(768.0), icon::DEVICE_TABLET, "Tablet width"), (None, icon::DESKTOP, "Full width")] {
                    let on = self.width == width;
                    let response = ui.add(egui::Button::new(ico(glyph).color(if on { p().text } else { p().muted })).selected(on).frame_when_inactive(on)).on_hover_text(name);
                    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name));
                    if response.clicked() {
                        self.width = width;
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let busy = !matches!(self.snap, Snap::Idle);
                    let ink = if busy { Color32::TRANSPARENT } else { p().muted };
                    let name = "Draw on the page";
                    let draw = ui.add_enabled(self.view.is_some() && self.ready && !busy, egui::Button::new(ico(icon::PENCIL_SIMPLE).color(ink))).on_hover_text(name);
                    draw.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, draw.enabled(), name));
                    self.draw_button = Some(draw.rect);
                    if busy {
                        let mut over = ui.new_child(egui::UiBuilder::new().max_rect(draw.rect).layout(Layout::centered_and_justified(egui::Direction::TopDown)));
                        blot(&mut over, 14.0, p().running);
                    }
                    if draw.clicked() && let Some(view) = &self.view {
                        let shot = crate::mac::Shot::default();
                        view.snapshot(shot.clone());
                        self.snap = Snap::Taking(shot, Instant::now());
                    }
                    let on = self.point.on;
                    let about = "Point at something to comment on it";
                    let ink = if on { p().text } else { p().muted };
                    let pick = ui.add_enabled(self.view.is_some() && self.ready, egui::Button::new((ico(icon::CURSOR_CLICK).color(ink), RichText::new("Point at something").size(12.0).color(ink))).selected(on)).on_hover_text(about);
                    pick.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, pick.enabled(), on, about));
                    self.pick_button = Some(pick.rect);
                    if pick.clicked() {
                        self.point.on = !on;
                    }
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
        match self.note.as_deref() {
            Some(message) => {
                let mut retry = false;
                Frame::new().inner_margin(16).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(message).color(p().muted)).wrap());
                    if self.target.is_some() {
                        retry = ui.button("Try again").clicked();
                    }
                });
                if retry && let Some(target) = self.target.clone() {
                    self.open(target);
                }
            }
            None if self.target.is_none() => {
                ui.add_space((ui.available_height() * 0.22).clamp(16.0, 68.0));
                empty_state(ui, icon::GLOBE, "Nothing to preview yet", "Enter a local address or an HTML file.", None);
            }
            None => {
                if !self.ready {
                    let shown = self.address.trim_start_matches("http://").trim_start_matches("https://");
                    Frame::new().inner_margin(Margin::symmetric(16, 4)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            blot(ui, 14.0, p().agent);
                            ui.add(egui::Label::new(RichText::new(format!("Loading {shown}…")).color(p().muted)).truncate());
                        });
                    });
                }
                let mut spot = ui.available_rect_before_wrap();
                spot.min.x += 8.0;
                ui.allocate_rect(spot, Sense::hover());
                self.page_zoom = 1.0;
                if let Some(wide) = self.width {
                    let shown = spot.width().min(wide);
                    self.page_zoom = shown / wide;
                    spot = spot.shrink2(egui::vec2((spot.width() - shown) / 2.0, 0.0));
                }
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
        let folder = self.work_dir().map(PathBuf::from);
        self.preview.content(ui, folder.as_deref());
        if let Some(rect) = self.preview.pick_button {
            self.hot.insert("preview-point", rect);
        }
        if let Some(rect) = self.preview.draw_button {
            self.hot.insert("preview-draw", rect);
        }
        self.point_at_preview(ui.ctx());
        self.take_page_picture(ui.ctx());
    }

    fn take_page_picture(&mut self, ctx: &egui::Context) {
        let mut failed = false;
        match std::mem::take(&mut self.preview.snap) {
            Snap::Idle => {}
            Snap::Taking(shot, since) => {
                let answer = shot.borrow_mut().take();
                match answer {
                    Some(Some(tiff)) => {
                        let dir = self.core.store.dir().to_path_buf();
                        let save = move || crate::store::Store::save_attachment(&dir, &crate::mac::png(&tiff)?).ok();
                        self.preview.snap = Snap::Saving(spawn_job(ctx, save));
                    }
                    None if since.elapsed() < SNAP_WAIT => {
                        self.preview.snap = Snap::Taking(shot, since);
                        ctx.request_repaint_after(Duration::from_millis(50));
                    }
                    _ => failed = true,
                }
            }
            Snap::Saving(job) => match details::take(&job) {
                Some(Some(path)) => self.draw_page(ctx, path),
                Some(None) => failed = true,
                None => self.preview.snap = Snap::Saving(job),
            },
        }
        if failed {
            self.toast_as(Tone::Bad, "Couldn’t take a picture of the page");
        }
    }

    fn point_at_preview(&mut self, ctx: &egui::Context) {
        let found = self.preview.take_elements();
        let picked = !found.is_empty();
        for (what, selector, page) in found {
            self.cite_element(&page, what, selector);
        }
        if picked {
            if let Some(view) = &self.preview.view {
                view.release_focus();
            }
            self.focus_composer = true;
            if let Some(key) = self.draft_key() {
                composer::cursor_to_end(ctx, composer::draft_id().with(key), &self.draft);
            }
            if ctx.viewport_rect().width() < changes::OVERLAY_BELOW {
                self.show_changes = false;
            }
            ctx.request_repaint();
        }
        let live: Vec<(String, String)> = self.preview.point.picks.iter().filter(|pick| pick.cited(&self.draft, &self.pastes)).map(|pick| (pick.page.clone(), pick.selector.clone())).collect();
        self.preview.mark(ctx, &live);
    }

    fn cite_element(&mut self, page: &str, what: String, selector: String) {
        let picks = &mut self.preview.point.picks;
        if let Some(at) = picks.iter().position(|pick| pick.page == page && pick.selector == selector && pick.cited(&self.draft, &self.pastes)) {
            let pick = picks.remove(at);
            composer::remove_cite(&mut self.draft, &mut self.pastes, &pick.chip);
            return;
        }
        let text = format!("`{what}`\non the previewed page `{page}` at `{selector}`");
        let Some(chip) = composer::insert_cite(&mut self.draft, &mut self.pastes, &text) else { return };
        let quoted = self.pastes.get(&chip).cloned().unwrap_or_default();
        picks.push(Pick { page: page.to_owned(), selector, chip, quoted });
        if picks.len() > 50 {
            picks.remove(0);
        }
    }

    pub(super) fn preview_port(&mut self, port: u16) {
        self.preview.open(Target::Url(format!("http://localhost:{port}")));
        self.show_changes = true;
        self.editor.expanded = false;
        self.editor.tab = changes::RightTab::Preview;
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

    fn answer(at: &str, hits: &[(&str, &str, &str)]) -> String {
        serde_json::json!({"at": at, "hits": hits}).to_string()
    }

    #[test]
    fn what_a_page_says_is_capped_and_taken_only_while_pointing() {
        let long = "a".repeat(500);
        let said = answer("/a.html", &[("Save button", "#save", "/a.html"), ("`x`\n\u{202e}y", long.as_str(), "/a.html"), ("", "p", "/a.html")]);
        let hits = elements(&said).unwrap().hits;
        assert_eq!(hits.iter().map(|hit| (hit.0.as_str(), hit.1.len())).collect::<Vec<_>>(), [("Save button", 5), ("'x'y", 200)]);
        assert!(elements("not json").is_none() && elements("").is_none());
        assert!(elements(&answer("/a", &[(&"a".repeat(ANSWER_LIMIT), "p", "/a")])).is_none());
        let mut preview = Preview::default();
        preview.point.answers.borrow_mut().push(said.clone());
        assert!(preview.take_elements().is_empty());
        preview.point.on = true;
        preview.point.answers.borrow_mut().push(said);
        assert_eq!(preview.take_elements().len(), 2);
    }

    #[test]
    fn a_click_keeps_its_own_page_and_another_origin_ends_pointing() {
        let mut preview = Preview::default();
        preview.point.on = true;
        preview.point.answers.borrow_mut().push(answer("http://localhost:3000/b", &[("Save", "#save", "http://localhost:3000/a")]));
        assert_eq!(preview.take_elements()[0].2, "http://localhost:3000/a");
        preview.point.answers.borrow_mut().push(answer("http://localhost:3001/", &[("Pay", "#pay", "http://localhost:3001/")]));
        assert!(preview.take_elements().is_empty() && !preview.point.on);
        assert_eq!(origin("/work/a.html"), origin("/work/b.html"));
        assert_ne!(origin("http://localhost:3000/"), origin("/work/a.html"));
    }

    #[test]
    fn a_page_is_not_asked_again_while_it_is_unanswered_or_hidden() {
        let mut point = Pointing { on: true, ..Pointing::default() };
        assert!(point.due("first", false));
        (point.painted, point.asked) = (Some("first".into()), None);
        assert!(!point.due("first", false), "asked twice without an answer");
        point.waiting = false;
        assert!(!point.due("first", true), "asked while hidden");
        assert!(point.due("first", false));
        assert!(point.due("changed", true));
    }

    #[test]
    fn pointing_at_an_element_again_takes_its_citation_back() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let point = |app: &mut App, what: &str, selector: &str| app.cite_element("http://localhost:3000/", what.into(), selector.into());
        app.draft = "Make these wider".into();
        point(&mut app, "Save button", "#save");
        point(&mut app, "Save button", "#other");
        let sent = composer::expand_pastes(&app.draft, &app.pastes);
        assert!(sent.starts_with("Make these wider\n\n> `Save button`\n> on the previewed page `http://localhost:3000/` at `#save`"), "{sent}");
        assert!(sent.contains("`#other`"));
        point(&mut app, "Save button", "#save");
        let sent = composer::expand_pastes(&app.draft, &app.pastes);
        assert!(!sent.contains("`#save`") && sent.contains("`#other`"), "{sent}");
        point(&mut app, "Save button", "#other");
        assert_eq!((app.draft.as_str(), app.pastes.len()), ("Make these wider\n\n", 0));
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

    #[test]
    fn invisible_characters_never_reach_the_prompt() {
        let hidden = "\u{e0041}\u{e007f}\u{ad}\u{2060}\u{feff}\u{fe0f}\u{e0100}\u{3164}\u{180e}\u{61c}\u{34f}";
        assert_eq!(plain(&format!("Sa{hidden}ve"), 80), "Save");
    }

    #[test]
    fn a_chosen_width_narrows_the_page_and_zooms_it_to_fit() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(344.0, 600.0))), ..Default::default() };
        let mut preview = Preview { target: Some(Target::Url("http://localhost:3000".into())), width: Some(768.0), ..Default::default() };
        let _ = ctx.run_ui(input, |ui| preview.content(ui, None));
        let spot = preview.spot.unwrap();
        assert!(spot.width() < 344.0 && (preview.page_zoom - spot.width() / 768.0).abs() < 0.001);
        assert!(preview.pick_button.is_some());
    }

    #[test]
    fn empty_preview_shows_centered_prompt_copy() {
        let mut preview = Preview::default();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(358.0, 420.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            preview.content(ui, None);
        });
        out.textures_delta.clear();
        let texts: Vec<&str> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"Nothing to preview yet"), "{texts:?}");
        assert!(texts.contains(&"Enter a local address or an HTML file."), "{texts:?}");
    }
}

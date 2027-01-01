use super::pr_helper::answer::styled;
use super::*;

const FILES_NAMED: usize = 8;

pub(super) struct Now {
    pub(super) title: String,
    pub(super) word: &'static str,
    pub(super) ink: Color32,
    pub(super) provider: Provider,
}

#[derive(Default)]
pub(super) struct Pressed {
    pub(super) toggle: bool,
    pub(super) open: bool,
}

fn headline(peer: &Peer) -> String {
    let who = &peer.who;
    match &peer.what {
        PeerNote::Said(_) => format!("**{who}** sent a message"),
        PeerNote::Told(_) => format!("Told **{who}**"),
        PeerNote::Changed { files, live, .. } => {
            let name = files.first().map_or("a file", |f| f.rsplit('/').next().unwrap_or(f));
            let more = if files.len() > 1 { format!(" and {} more", files.len() - 1) } else { String::new() };
            format!("**{who}** {} `{name}`{more}", if *live { "is changing" } else { "changed" })
        }
    }
}

fn explained(who: &str, files: &[String], folder: PeerFolder) -> String {
    let mut names: Vec<String> = files.iter().take(FILES_NAMED).map(|f| format!("`{f}`")).collect();
    if files.len() > FILES_NAMED {
        names.push(format!("{} more", files.len() - FILES_NAMED));
    }
    let last = names.pop().unwrap_or_default();
    let list = if names.is_empty() { last } else { format!("{} and {last}", names.join(", ")) };
    let copies = match folder {
        PeerFolder::Shared => "Both work in the same folder, so one can overwrite the other.".to_string(),
        PeerFolder::TheirCopy => format!("{who} has its own copy of the code, so nothing gets overwritten."),
        PeerFolder::OwnCopy => "This thread has its own copy of the code, so nothing gets overwritten.".to_string(),
    };
    format!("Both threads change {list}. {copies}")
}

pub(super) fn row(ui: &mut Ui, item: &str, peer: &Peer, ink: Color32, open: bool, now: Option<Now>) -> Pressed {
    let mut pressed = Pressed::default();
    let id = ui.make_persistent_id(("peer", item));
    let line = headline(peer);
    ui.spacing_mut().item_spacing.y = 4.0;
    let openness = disclosure_openness(ui.ctx(), id, open);
    let head = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (caret, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), Sense::hover());
        disclosure_caret(ui, caret, openness, p().faint, 12.0);
        if sprites::has(&peer.art) {
            sprites::sprite(ui, &peer.art, 15.0, sprites::Pose::Still);
        }
        ui.add(egui::Label::new(styled(&line, 13.0, ink, true)).truncate().selectable(false));
    }).response.rect;
    let response = ui.interact(head, id.with("head"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, line.replace(['*', '`'], "")));
    if response.has_focus() {
        ui.painter().rect_stroke(head.expand(3.0), 6, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
    }
    pressed.toggle = response.clicked();
    disclosure_body(ui, id, open != pressed.toggle, |ui| {
        let body = Frame::new().inner_margin(Margin { left: 22, right: 0, top: 2, bottom: 4 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            match &peer.what {
                PeerNote::Changed { files, folder, .. } => {
                    if let Some(now) = &now {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(8.0, 2.0);
                            ui.add(egui::Label::new(RichText::new(&now.title).font(medium(13.0)).color(p().text)).wrap());
                            ui.label(RichText::new(now.word).size(13.0).color(now.ink));
                            ui.label(RichText::new(format!("· {}", now.provider.short_label())).size(13.0).color(p().muted));
                        });
                    }
                    ui.add(egui::Label::new(styled(&explained(&peer.who, files, *folder), 13.0, p().muted, false)).wrap());
                }
                PeerNote::Said(text) | PeerNote::Told(text) => {
                    ui.add(egui::Label::new(styled(text, 13.0, p().muted, false)).wrap());
                }
            }
            if now.is_some() {
                pressed.open = ui.add(secondary_button("Open thread")).clicked();
            }
        }).response.rect;
        ui.painter().vline(body.left() + 7.0, body.y_range(), Stroke::new(1.0, p().line));
    });
    pressed
}

impl App {
    pub(super) fn peer_row(&mut self, ui: &mut Ui, item: &Item, old: bool) {
        let Some(peer) = &item.peer else { return };
        let found = {
            let st = self.core.lock();
            st.thread(&peer.thread).map(|t| {
                let (word, ink) = match t.snooze {
                    _ if t.archived => ("Archived", p().faint),
                    _ if t.busy() => (agents::classify(&st, t).1, status_color(t)),
                    _ if t.settled => ("Settled", p().faint),
                    Some(_) => ("Snoozed", p().faint),
                    None => (agents::classify(&st, t).1, status_color(t)),
                };
                (t.project.clone(), Now { title: t.title.clone(), word, ink, provider: t.provider })
            })
        };
        let (project, now) = found.unzip();
        let key = format!("peer:{}", item.id);
        let open = self.tool_open_default(&key, false);
        let ink = thread::arrive(ui, item, p().muted, old);
        let top = ui.cursor().min;
        let pressed = row(ui, &item.id, peer, ink, open, now);
        self.hot.entry("peer-row").or_insert(egui::Rect::from_min_size(top, egui::vec2(120.0, 18.0)));
        self.toggle_tool_default(&key, false, pressed.toggle);
        if pressed.open && let Some(project) = project {
            self.open_thread(project, peer.thread.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(what: PeerNote) -> Peer {
        Peer { thread: "t".into(), art: "fox".into(), who: "Fox".into(), what }
    }

    #[test]
    fn a_line_says_who_did_what_and_only_claims_separate_copies_when_there_are_some() {
        let changed = |files: &[&str], live| headline(&peer(PeerNote::Changed { files: files.iter().map(|f| f.to_string()).collect(), folder: PeerFolder::Shared, live }));
        assert_eq!(changed(&["src/orders.py"], true), "**Fox** is changing `orders.py`");
        assert_eq!(changed(&["src/orders.py", "a.py", "b.py"], false), "**Fox** changed `orders.py` and 2 more");
        assert_eq!(headline(&peer(PeerNote::Said("Hi".into()))), "**Fox** sent a message");
        assert_eq!(headline(&peer(PeerNote::Told("Hi".into()))), "Told **Fox**");
        let files = ["a.py".to_string(), "b.py".into(), "c.py".into()];
        assert_eq!(explained("Fox", &files[..1], PeerFolder::TheirCopy), "Both threads change `a.py`. Fox has its own copy of the code, so nothing gets overwritten.");
        let shared = explained("Fox", &files, PeerFolder::Shared);
        assert_eq!(shared, "Both threads change `a.py`, `b.py` and `c.py`. Both work in the same folder, so one can overwrite the other.");
    }

    #[test]
    fn open_thread_is_offered_only_while_the_other_thread_exists() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        let drawn = |now: Option<Now>| {
            let said = peer(PeerNote::Said("Use total_for()".into()));
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 400.0));
            let mut out = String::new();
            for _ in 0..30 {
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let full = ctx.run_ui(input, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        row(ui, "item", &said, p().muted, true, now.as_ref().map(|n| Now { title: n.title.clone(), ..*n }));
                    });
                });
                out = format!("{:?}", full.platform_output.accesskit_update);
            }
            out
        };
        assert!(!drawn(None).contains("Open thread"));
        let there = Now { title: "Add notes".into(), word: "Working", ink: p().running, provider: Provider::Claude };
        assert!(drawn(Some(there)).contains("Open thread"));
    }
}

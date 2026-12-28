use super::*;
use crate::remote::{MacSnapshot, MacState};
use egui::AtomExt as _;
use serde_json::Value;

const LISTING_POLL_EVERY: Duration = Duration::from_secs(30);
const TRANSCRIPT_POLL_ONLINE: Duration = Duration::from_secs(5);
const TRANSCRIPT_POLL_OFFLINE: Duration = Duration::from_secs(30);
const MAX_REMOTE_PROJECTS: usize = 100;
const MAX_REMOTE_THREADS: usize = 256;
const MAX_REMOTE_ITEMS: usize = 200;
const MAX_NAME_CHARS: usize = 120;
const MAX_TITLE_CHARS: usize = 200;
const MAX_TEXT_CHARS: usize = 20_000;
const MAX_DETAIL_CHARS: usize = 4_000;
const MAX_FOLDER_CHARS: usize = 200;
const MAX_BRANCH_CHARS: usize = 120;
const FIND_EDIT: &str = "remote-thread-find-edit";
const OFFLINE_OPACITY: f32 = 0.52;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RemoteRef {
    pub(super) mac_id: String,
    pub(super) thread_id: String,
}

#[derive(Clone, Debug)]
pub(super) struct RemoteProject {
    pub(super) id: String,
    pub(super) name: String,
}

#[derive(Clone, Debug)]
pub(super) struct RemoteThreadSummary {
    pub(super) id: String,
    pub(super) project: String,
    pub(super) parent: Option<String>,
    pub(super) title: String,
    pub(super) provider: Provider,
    pub(super) model: String,
    pub(super) model_label: String,
    pub(super) effort_label: Option<String>,
    pub(super) status: Status,
    pub(super) last_active: i64,
    pub(super) branch: Option<String>,
    pub(super) steps: Option<(usize, usize)>,
    pub(super) art: String,
    pub(super) who: String,
    pub(super) captain_name: Option<String>,
    pub(super) captain_sprite: Option<String>,
    pub(super) pinned: bool,
    pub(super) turn: u64,
    pub(super) busy: bool,
}

#[derive(Clone, Debug)]
pub(super) struct ParsedListing {
    pub(super) projects: Vec<RemoteProject>,
    pub(super) threads: Vec<RemoteThreadSummary>,
}

#[derive(Clone, Debug)]
pub(super) struct RemoteItem {
    pub(super) item: Item,
    pub(super) failed: bool,
    pub(super) attachment_count: usize,
    pub(super) waiting: bool,
    pub(super) is_question: bool,
    pub(super) child_thread: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct RemoteTranscript {
    pub(super) summary: RemoteThreadSummary,
    pub(super) folder: String,
    pub(super) context_tokens: u64,
    pub(super) context_window: u64,
    pub(super) changes: Option<(usize, usize)>,
    pub(super) items: Vec<RemoteItem>,
    pub(super) fetched_at: i64,
}

#[derive(Default)]
pub(super) struct RemoteUi {
    pub(super) selected: Option<RemoteRef>,
    parsed_listings: HashMap<String, (u64, Arc<ParsedListing>)>,
    parsed_transcript: Option<(String, String, u64, Arc<RemoteTranscript>)>,
    heights: HashMap<String, f32>,
    heights_for: (u32, bool, bool, u32),
    jump: Option<String>,
    flash: Option<(String, f64)>,
    md: egui_commonmark::CommonMarkCache,
    expanded: HashSet<String>,
    pub(super) tool_toggles: HashMap<String, bool>,
    pub(super) find: Option<thread::Find>,
    pub(super) prompt_step: Option<bool>,
    collapsed_macs: HashSet<String>,
    collapsed_projects: HashSet<(String, String)>,
    last_listing_poll: HashMap<String, Instant>,
    last_transcript_poll: Option<(String, String, Instant)>,
    overview_open: bool,
    overview_initialized: bool,
    this_mac_collapsed: bool,
}

fn clean_line(raw: &str, cap: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(cap)
        .collect::<String>()
        .trim()
        .to_string()
}

fn clean_multiline(raw: &str, cap: usize) -> String {
    raw.chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .take(cap)
        .collect()
}

fn parse_provider(v: &Value) -> Provider {
    let raw = v["providerId"].as_str().or_else(|| v["engine"].as_str()).or_else(|| v["provider"].as_str()).unwrap_or("");
    match raw.to_ascii_lowercase().as_str() {
        "codex" => Provider::Codex,
        "agy" | "antigravity" => Provider::Agy,
        _ => Provider::Claude,
    }
}

fn parse_status(v: &Value) -> Status {
    match v["status"].as_str() {
        Some("Running") => Status::Running,
        Some("WaitingApproval") => Status::WaitingApproval,
        Some("Stopping") => Status::Stopping,
        Some("Failed") => Status::Failed,
        Some("Cancelled") => Status::Cancelled,
        _ => Status::Idle,
    }
}

fn parse_summary(v: &Value) -> Option<RemoteThreadSummary> {
    let id = clean_line(v["id"].as_str()?, 128);
    if id.is_empty() {
        return None;
    }
    let project = clean_line(v["project"].as_str().unwrap_or(""), 128);
    let parent = v["parent"].as_str().map(|s| clean_line(s, 128)).filter(|s| !s.is_empty());
    let art = clean_line(v["art"].as_str().unwrap_or(""), 64);
    let who = clean_line(v["who"].as_str().unwrap_or(""), MAX_NAME_CHARS);
    let title = clean_line(v["title"].as_str().unwrap_or(""), MAX_TITLE_CHARS);
    let title = if title.is_empty() { if who.is_empty() { id.clone() } else { who.clone() } } else { title };
    let provider = parse_provider(v);
    let model = clean_line(v["model"].as_str().unwrap_or("default"), 128);
    let model_label = clean_line(v["modelLabel"].as_str().unwrap_or(&model), 80);
    let effort_label = v["effortLabel"].as_str().map(|s| clean_line(s, 32)).filter(|s| !s.is_empty());
    let status = parse_status(v);
    let last_active = v["lastActive"].as_i64().unwrap_or(0);
    let branch = v["branch"].as_str().map(|s| clean_line(s, MAX_BRANCH_CHARS)).filter(|s| !s.is_empty());
    let steps = match (v["stepsDone"].as_u64(), v["stepsTotal"].as_u64()) {
        (Some(d), Some(t)) if t > 0 => Some((d.min(t) as usize, t as usize)),
        _ => None,
    };
    let captain_name = v["captain"]["name"].as_str().map(|s| clean_line(s, MAX_NAME_CHARS)).filter(|s| !s.is_empty());
    let captain_sprite = if captain_name.is_some() && !art.is_empty() { Some(art.clone()) } else { None };
    let pinned = v["pinned"].as_bool().unwrap_or(false);
    let turn = v["turn"].as_u64().unwrap_or(0);
    let busy = v["busy"].as_bool().unwrap_or(matches!(status, Status::Running | Status::WaitingApproval | Status::Stopping));
    Some(RemoteThreadSummary {
        id,
        project,
        parent,
        title,
        provider,
        model,
        model_label,
        effort_label,
        status,
        last_active,
        branch,
        steps,
        art,
        who,
        captain_name,
        captain_sprite,
        pinned,
        turn,
        busy,
    })
}

pub(super) fn parse_listing(val: &Value) -> ParsedListing {
    // A repeated id would draw its rows once per copy.
    let (mut project_ids, mut thread_ids) = (HashSet::new(), HashSet::new());
    let projects = val["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_REMOTE_PROJECTS)
        .filter_map(|p| {
            let id = clean_line(p["id"].as_str()?, 128);
            let name = clean_line(p["name"].as_str().unwrap_or(""), MAX_NAME_CHARS);
            (!id.is_empty() && !name.is_empty() && project_ids.insert(id.clone())).then_some(RemoteProject { id, name })
        })
        .collect();
    let threads = val["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_REMOTE_THREADS)
        .filter_map(parse_summary)
        .filter(|t| thread_ids.insert(t.id.clone()))
        .collect();
    ParsedListing { projects, threads }
}

fn parse_review(v: &Value) -> Option<(Provider, Reviewed)> {
    let by_raw = v["reviewBy"].as_str()?;
    let by = match by_raw.to_ascii_lowercase().as_str() {
        "codex" => Provider::Codex,
        "agy" | "antigravity" => Provider::Agy,
        _ => Provider::Claude,
    };
    let state = serde_json::from_value::<Reviewed>(v["reviewState"].clone()).unwrap_or(Reviewed::Running);
    Some((by, state))
}

fn parse_item(v: &Value) -> Option<RemoteItem> {
    let id = clean_line(v["id"].as_str()?, 128);
    if id.is_empty() {
        return None;
    }
    let text = clean_multiline(v["text"].as_str().unwrap_or(""), MAX_TEXT_CHARS);
    let detail = clean_multiline(v["detail"].as_str().unwrap_or(""), MAX_DETAIL_CHARS);
    let diff = clean_multiline(v["diff"].as_str().unwrap_or(""), MAX_DETAIL_CHARS);
    let done = v["done"].as_bool().unwrap_or(true);
    let failed = v["failed"].as_bool().unwrap_or(false);
    let attachment_count = v["attachments"].as_u64().unwrap_or(0).min(100) as usize;
    let is_question = v["question"].as_bool().unwrap_or(false);
    let waiting = v["waiting"].as_bool().unwrap_or(false);
    let child_thread = v["thread"].as_str().map(|s| clean_line(s, 128)).filter(|s| !s.is_empty());
    let dispatch = serde_json::from_value::<Dispatch>(v["dispatch"].clone()).ok();
    let review = parse_review(v);
    let kind = match v["kind"].as_str() {
        Some("user") => Kind::User,
        Some("assistant") => Kind::Assistant,
        Some("tool") => Kind::Tool,
        Some("thinking") => Kind::Thinking,
        Some("approval") => Kind::Approval {
            request: String::new(),
            answer: v["answer"].as_bool(),
        },
        Some("child") => Kind::Child { thread: child_thread.clone().unwrap_or_default() },
        Some("review") => {
            let (by, state) = review.unwrap_or((Provider::Claude, Reviewed::Running));
            Kind::Review { by, state }
        }
        _ => Kind::Notice,
    };
    let item = Item {
        id,
        kind,
        text,
        detail,
        done,
        // Remote items never carry local attachment or snapshot paths.
        attachments: vec![],
        approval_generation: None,
        promoted_turn: None,
        snapshot: None,
        diff,
        dispatch,
    };
    Some(RemoteItem { item, failed, attachment_count, waiting, is_question, child_thread })
}

pub(super) fn parse_transcript(fetched_at: i64, val: &Value) -> Option<RemoteTranscript> {
    let summary = parse_summary(&val["thread"])?;
    let folder = clean_line(val["thread"]["folder"].as_str().unwrap_or(""), MAX_FOLDER_CHARS);
    let context_tokens = val["thread"]["contextTokens"].as_u64().unwrap_or(0);
    let context_window = val["thread"]["contextWindow"].as_u64().unwrap_or(0);
    let changes = match (val["thread"]["changes"]["added"].as_u64(), val["thread"]["changes"]["removed"].as_u64()) {
        (Some(a), Some(r)) => Some((a as usize, r as usize)),
        _ => None,
    };
    let all = val["items"].as_array().map_or(&[][..], Vec::as_slice);
    let mut item_ids = HashSet::new();
    let items = all[all.len().saturating_sub(MAX_REMOTE_ITEMS)..]
        .iter()
        .filter_map(parse_item)
        .filter(|i| item_ids.insert(i.item.id.clone()))
        .collect();
    Some(RemoteTranscript { summary, folder, context_tokens, context_window, changes, items, fetched_at })
}

/// Converts remote metadata into a temporary `Thread` purely for drawing; never inserted into `State`.
pub(super) fn to_draw_thread(meta: &RemoteThreadSummary, tr: Option<&RemoteTranscript>) -> Thread {
    let summary = tr.map_or(meta, |t| &t.summary);
    let mut thread: Thread = serde_json::from_value(serde_json::json!({
        "id": summary.id,
        "name": summary.art,
        "project": summary.project,
        "parent": summary.parent,
        "title": summary.title,
        "provider": summary.provider,
        "model": summary.model,
        "effort": summary.effort_label,
        "status": summary.status,
        "session": null,
    }))
    .expect("minimal remote Thread JSON");
    thread.cwd = None;
    thread.items = tr.map(|t| t.items.iter().map(|i| i.item.clone()).collect()).unwrap_or_default();
    thread.loaded = tr.is_some();
    thread.turn = summary.turn;
    thread.context_tokens = tr.map_or(0, |t| t.context_tokens);
    thread.context_window = tr.map_or(0, |t| t.context_window);
    thread.pinned = summary.pinned;
    thread.last_active = summary.last_active;
    thread.captain = summary.captain_name.as_ref().map(|name| Captain {
        name: name.clone(),
        sprite: summary.captain_sprite.clone().unwrap_or_else(|| "leo".into()),
        role: String::new(),
        job: String::new(),
        skills: vec![],
        notes: vec![],
        crew_limit: 0,
        push: false,
        switch: false,
        resume: false,
        chief: false,
        home: None,
    });
    thread
}

/// A reply from another Mac, drawn so its links can only open the web: anything else would name a
/// file or an app on this one.
fn remote_markdown(ui: &mut Ui, cache: &mut egui_commonmark::CommonMarkCache, id: &str, text: &str, hovered: bool) {
    thread::markdown(ui, cache, id, text, p().text, hovered);
    ui.ctx().output_mut(|out| {
        out.commands.retain(|command| !matches!(command, egui::OutputCommand::OpenUrl(open) if !(open.url.starts_with("https://") || open.url.starts_with("http://"))));
    });
}

fn offline_duration(seen: i64, now: i64) -> String {
    if seen <= 0 {
        return "offline".into();
    }
    let ago = (now - seen).max(0);
    if ago < 60 {
        "offline <1 m".into()
    } else if ago < 3600 {
        format!("offline {} m", ago / 60)
    } else if ago < 172_800 {
        format!("offline {} h", ago / 3600)
    } else {
        format!("offline {} d", ago / 86_400)
    }
}

fn updated_ago(at: i64, now: i64) -> String {
    if at <= 0 {
        return "earlier".into();
    }
    let ago = (now - at).max(0);
    if ago < 60 {
        "just now".into()
    } else if ago < 3600 {
        format!("{} m ago", ago / 60)
    } else if ago < 172_800 {
        format!("{} h ago", ago / 3600)
    } else {
        format!("{} d ago", ago / 86_400)
    }
}

fn mac_dot(ui: &mut Ui, state: &MacState, offline_color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
    match state {
        MacState::Online => {
            ui.painter().circle_filled(rect.center(), 3.5, p().good);
        }
        MacState::Checking => {
            ui.painter().circle_filled(rect.center(), 3.5, p().warn);
        }
        MacState::Offline(_) => {
            ui.painter().circle_stroke(rect.center(), 3.25, Stroke::new(1.5, offline_color));
        }
    }
}

fn mac_header_row(ui: &mut Ui, id: impl egui::AsIdSalt, label: &str, state: Option<&MacState>, seen: i64, collapsed: bool, now: i64) -> egui::Response {
    let fold_id = ui.make_persistent_id(id);
    let open = !collapsed;
    let openness = ui.ctx().animate_bool_responsive(fold_id, open);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, label));
    if resp.hovered() {
        ui.painter().rect_filled(rect, 8, p().wash);
    }
    let inner = rect.shrink2(egui::vec2(8.0, 0.0));
    let mut row_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    row_ui.spacing_mut().item_spacing.x = 6.0;
    let text_color = if resp.hovered() { p().text } else { p().faint };
    row_ui.label(ico(icon::LAPTOP).size(14.0).color(text_color));
    let away = matches!(state, Some(MacState::Offline(_))).then(|| row_ui.painter().layout_no_wrap(offline_duration(seen, now), egui::FontId::proportional(11.5), p().faint));
    // The dot, the time away and the caret keep their room; a long name is what gives way.
    let kept = state.map_or(0.0, |_| 16.0) + away.as_ref().map_or(0.0, |text| text.size().x + 6.0) + 20.0;
    let room = (row_ui.available_width() - kept).max(0.0);
    row_ui.scope(|ui| {
        ui.set_max_width(room);
        ui.add(egui::Label::new(RichText::new(label).font(medium(12.0)).color(text_color)).truncate());
    });
    if let Some(state) = state {
        mac_dot(&mut row_ui, state, p().faint);
        if let Some(away) = away {
            row_ui.label(away);
        }
    }
    row_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let glyph = ui.painter().layout_no_wrap(icon::CARET_RIGHT.to_string(), icon_font(11.0), text_color);
        let center = ui.cursor().right_center() - egui::vec2(6.0, 0.0);
        let turned = egui::epaint::TextShape::new(center - glyph.size() / 2.0, glyph, text_color)
            .with_angle_and_anchor(openness * std::f32::consts::FRAC_PI_2, egui::Align2::CENTER_CENTER);
        ui.painter().add(turned);
    });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn remote_project_tile(ui: &mut Ui, name: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::hover());
    ui.painter().rect_filled(rect, 5.0, super::avatar::tile_color(name));
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, super::avatar::letter(name), medium(size * 0.62), Color32::WHITE);
}

fn remote_status_color(t: &RemoteThreadSummary) -> Color32 {
    match t.status {
        Status::Running | Status::WaitingApproval => p().agent,
        Status::Failed => p().bad,
        _ => p().faint,
    }
}

fn remote_face(t: &RemoteThreadSummary) -> (String, String) {
    if let (Some(sprite), Some(name)) = (&t.captain_sprite, &t.captain_name) {
        (sprite.clone(), name.clone())
    } else {
        (t.art.clone(), t.who.clone())
    }
}

impl App {
    pub(super) fn remote_open(&self) -> bool {
        self.remote_ui.selected.is_some()
    }

    pub(super) fn clear_remote(&mut self) {
        if self.remote_ui.selected.take().is_some() {
            self.remote_ui.parsed_transcript = None;
            self.remote_ui.find = None;
            self.remote_ui.prompt_step = None;
        }
    }

    pub(super) fn on_remote_mac_removed(&mut self, mac_id: &str) {
        self.remote_ui.parsed_listings.remove(mac_id);
        self.remote_ui.last_listing_poll.remove(mac_id);
        self.remote_ui.collapsed_macs.remove(mac_id);
        self.remote_ui.collapsed_projects.retain(|(mid, _)| mid != mac_id);
        if self.remote_ui.selected.as_ref().is_some_and(|s| s.mac_id == mac_id) {
            self.clear_remote();
        }
    }

    pub(super) fn open_remote_thread(&mut self, mac_id: String, thread_id: String) {
        self.editor.expanded = false;
        self.shells.wants_focus = false;
        self.show_agents = false;
        self.show_settings = false;
        self.show_changes = false;
        self.show_terminal = false;
        self.compare = None;
        self.captain_form = None;
        self.opening = None;
        self.thread = None;
        self.focused = None;
        self.composing = false;
        self.core.set_focus(None);
        self.remote_ui.md = Default::default();
        self.remote_ui.expanded.clear();
        self.remote_ui.tool_toggles.clear();
        self.remote_ui.find = None;
        self.remote_ui.prompt_step = None;
        self.remote_ui.parsed_transcript = None;
        self.remote_ui.heights.clear();
        self.remote_ui.jump = None;
        self.remote_ui.flash = None;
        self.remote_ui.selected = Some(RemoteRef { mac_id: mac_id.clone(), thread_id: thread_id.clone() });
        self.remote_ui.last_transcript_poll = Some((mac_id.clone(), thread_id.clone(), Instant::now()));
        if !self.remote_ui.overview_initialized {
            self.remote_ui.overview_open = self.core.lock().settings.details_card;
            self.remote_ui.overview_initialized = true;
        }
        if let Some(remote) = self.core.remote.get() {
            remote.desktop_poll_transcript(&self.core, &mac_id, &thread_id, false);
        }
    }

    pub(super) fn has_linked_macs(&self) -> bool {
        self.core.remote.get().is_some_and(|r| !r.linked_macs().is_empty())
    }

    pub(super) fn remote_palette_threads(&self, query: &str) -> Vec<(String, String, String, String)> {
        let Some(remote) = self.core.remote.get() else { return vec![] };
        let snaps = remote.desktop_snapshots();
        let needle = query.to_lowercase();
        let mut out = Vec::new();
        for snap in snaps {
            let Some((_, listing)) = self.remote_ui.parsed_listings.get(&snap.mac.id) else { continue };
            let proj_names: HashMap<&str, &str> = listing.projects.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect();
            for t in &listing.threads {
                if t.parent.is_some() {
                    continue;
                }
                let place = proj_names.get(t.project.as_str()).copied().unwrap_or("");
                let detail = if place.is_empty() { snap.mac.name.clone() } else { format!("{} · {place}", snap.mac.name) };
                if needle.is_empty()
                    || t.title.to_lowercase().contains(&needle)
                    || place.to_lowercase().contains(&needle)
                    || snap.mac.name.to_lowercase().contains(&needle)
                {
                    out.push((snap.mac.id.clone(), t.id.clone(), t.title.clone(), detail));
                }
            }
        }
        out
    }

    pub(super) fn poll_remote(&mut self, ctx: &egui::Context) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let snaps = remote.desktop_snapshots();
        if snaps.is_empty() {
            if self.remote_ui.selected.is_some() {
                self.clear_remote();
            }
            self.remote_ui.parsed_listings.clear();
            return;
        }
        let live_ids: HashSet<&str> = snaps.iter().map(|s| s.mac.id.as_str()).collect();
        self.remote_ui.parsed_listings.retain(|id, _| live_ids.contains(id.as_str()));
        self.remote_ui.last_listing_poll.retain(|id, _| live_ids.contains(id.as_str()));
        if self.remote_ui.selected.as_ref().is_some_and(|s| !live_ids.contains(s.mac_id.as_str())) {
            self.clear_remote();
        }
        for snap in &snaps {
            let needs_parse = self.remote_ui.parsed_listings.get(&snap.mac.id).is_none_or(|(ver, _)| *ver != snap.listing_ver);
            if needs_parse {
                match remote.cached_listing(&snap.mac.id) {
                    Some((ver, _, val)) => {
                        self.remote_ui.parsed_listings.insert(snap.mac.id.clone(), (ver, Arc::new(parse_listing(&val))));
                    }
                    // The other Mac took its access back: what it showed goes too.
                    None => {
                        self.remote_ui.parsed_listings.remove(&snap.mac.id);
                        self.remote_ui.parsed_transcript.take_if(|(mac, ..)| *mac == snap.mac.id);
                    }
                }
            }
        }
        if !remote.desktop_ready() {
            return;
        }
        let mut next_wake = LISTING_POLL_EVERY;
        for snap in &snaps {
            let due = self.remote_ui.last_listing_poll.get(&snap.mac.id).is_none_or(|at| at.elapsed() >= LISTING_POLL_EVERY);
            if due && !snap.listing_loading {
                self.remote_ui.last_listing_poll.insert(snap.mac.id.clone(), Instant::now());
                remote.desktop_poll_listing(&core, &snap.mac.id);
            } else if let Some(at) = self.remote_ui.last_listing_poll.get(&snap.mac.id) {
                next_wake = next_wake.min(LISTING_POLL_EVERY.saturating_sub(at.elapsed()));
            }
        }
        if let Some(sel) = self.remote_ui.selected.clone() {
            let snap = snaps.iter().find(|s| s.mac.id == sel.mac_id);
            let online = snap.is_some_and(|s| matches!(s.state, MacState::Online));
            let loading = snap.is_some_and(|s| s.transcript_loading.as_deref() == Some(sel.thread_id.as_str()));
            let interval = if online { TRANSCRIPT_POLL_ONLINE } else { TRANSCRIPT_POLL_OFFLINE };
            let elapsed = self.remote_ui.last_transcript_poll.as_ref().filter(|(m, t, _)| *m == sel.mac_id && *t == sel.thread_id).map(|(_, _, at)| at.elapsed());
            if !loading && elapsed.is_none_or(|e| e >= interval) {
                self.remote_ui.last_transcript_poll = Some((sel.mac_id.clone(), sel.thread_id.clone(), Instant::now()));
                remote.desktop_poll_transcript(&core, &sel.mac_id, &sel.thread_id, false);
            } else if let Some(e) = elapsed {
                next_wake = next_wake.min(interval.saturating_sub(e));
            }
            let held = self.remote_ui.parsed_transcript.as_ref().filter(|(m, t, ..)| *m == sel.mac_id && *t == sel.thread_id).map(|(_, _, ver, _)| *ver);
            match remote.transcript_ver(&sel.mac_id, &sel.thread_id) {
                // Gone from the cache: access was removed, or the thread was deleted over there.
                None => self.remote_ui.parsed_transcript = None,
                Some(ver) if held != Some(ver) => {
                    if let Some((ver, at, val)) = remote.cached_transcript(&sel.mac_id, &sel.thread_id) && let Some(parsed) = parse_transcript(at, &val) {
                        self.remote_ui.parsed_transcript = Some((sel.mac_id, sel.thread_id, ver, Arc::new(parsed)));
                        self.remote_ui.heights.clear();
                    }
                }
                Some(_) => {}
            }
        }
        ctx.request_repaint_after(next_wake.max(Duration::from_secs(1)));
    }

    pub(super) fn this_mac_header(&mut self, ui: &mut Ui) -> bool {
        let resp = mac_header_row(ui, "mac-this", "This Mac", None, 0, self.remote_ui.this_mac_collapsed, 0);
        if resp.clicked() {
            self.remote_ui.this_mac_collapsed = !self.remote_ui.this_mac_collapsed;
        }
        !self.remote_ui.this_mac_collapsed
    }

    pub(super) fn remote_mac_sections(&mut self, ui: &mut Ui, filter: &str) -> usize {
        let Some(remote) = self.core.remote.get() else { return 0 };
        let snaps = remote.desktop_snapshots();
        if snaps.is_empty() {
            return 0;
        }
        let now = crate::core::unix_now();
        let query = filter.to_lowercase();
        let filtering = !query.is_empty();
        let mut matched_threads = 0usize;

        for snap in snaps {
            ui.add_space(10.0);
            let offline = matches!(snap.state, MacState::Offline(_));
            let collapsed = !filtering && self.remote_ui.collapsed_macs.contains(&snap.mac.id);
            let opacity = ui.opacity();
            if offline {
                ui.multiply_opacity(OFFLINE_OPACITY);
            }
            let head = mac_header_row(ui, ("mac", &snap.mac.id), &snap.mac.name, Some(&snap.state), snap.mac.seen, collapsed, now);
            if head.clicked() && !self.remote_ui.collapsed_macs.remove(&snap.mac.id) {
                self.remote_ui.collapsed_macs.insert(snap.mac.id.clone());
            }
            if !collapsed {
                let listing = self.remote_ui.parsed_listings.get(&snap.mac.id).map(|(_, l)| l.clone());
                match listing {
                    None => {
                        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.add_space(14.0);
                            let msg = if snap.listing_loading {
                                "Loading…"
                            } else if offline {
                                "No threads cached"
                            } else {
                                "No threads yet"
                            };
                            ui.label(RichText::new(msg).size(12.5).color(p().faint));
                        });
                    }
                    Some(listing) => {
                        let projects = &listing.projects;
                        let threads = &listing.threads;
                        // Captains belong to no project.
                        let mac_hit = snap.mac.name.to_lowercase().contains(&query);
                        let captains: Vec<&RemoteThreadSummary> = threads
                            .iter()
                            .filter(|t| t.parent.is_none() && !projects.iter().any(|p| p.id == t.project))
                            .filter(|t| !filtering || mac_hit || t.title.to_lowercase().contains(&query))
                            .collect();
                        if !captains.is_empty() {
                            matched_threads += captains.len();
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 24.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.add_space(14.0);
                                ui.label(RichText::new("Captains").size(12.5).color(p().faint));
                            });
                            for t in captains {
                                self.remote_thread_row(ui, &snap.mac.id, t, offline);
                            }
                        }
                        for proj in projects {
                            let proj_threads: Vec<&RemoteThreadSummary> = threads
                                .iter()
                                .filter(|t| t.project == proj.id && t.parent.is_none())
                                .filter(|t| !filtering || mac_hit || t.title.to_lowercase().contains(&query) || proj.name.to_lowercase().contains(&query))
                                .collect();
                            if filtering && proj_threads.is_empty() && !proj.name.to_lowercase().contains(&query) {
                                continue;
                            }
                            matched_threads += proj_threads.len();
                            let pkey = (snap.mac.id.clone(), proj.id.clone());
                            let p_collapsed = !filtering && self.remote_ui.collapsed_projects.contains(&pkey);
                            let p_open = !p_collapsed;
                            let p_openness = ui.ctx().animate_bool_responsive(ui.make_persistent_id(("rproj-fold", &snap.mac.id, &proj.id)), p_open);
                            let prow = row_of(ui, if self.compact_sidebar { 26.0 } else { 30.0 }, &proj.name, false, 0.0, |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let (space, _) = ui.allocate_exact_size(egui::vec2(20.0, 24.0), Sense::hover());
                                let glyph = ui.painter().layout_no_wrap(icon::CARET_RIGHT.to_string(), icon_font(12.0), p().faint);
                                let turned = egui::epaint::TextShape::new(space.center() - glyph.size() / 2.0, glyph, p().faint)
                                    .with_angle_and_anchor(p_openness * std::f32::consts::FRAC_PI_2, egui::Align2::CENTER_CENTER);
                                ui.painter().add(turned);
                                remote_project_tile(ui, &proj.name, 18.0);
                                ui.add_space(4.0);
                                ui.add(egui::Label::new(RichText::new(&proj.name).size(14.0).color(p().muted)).truncate().selectable(false));
                            });
                            if prow.clicked() && !self.remote_ui.collapsed_projects.remove(&pkey) {
                                self.remote_ui.collapsed_projects.insert(pkey);
                            }
                            if !p_collapsed {
                                for t in proj_threads {
                                    self.remote_thread_row(ui, &snap.mac.id, t, offline);
                                }
                            }
                        }
                    }
                }
            }
            ui.set_opacity(opacity);
        }
        matched_threads
    }

    fn remote_thread_row(&mut self, ui: &mut Ui, mac_id: &str, t: &RemoteThreadSummary, offline: bool) {
        let selected = self.remote_ui.selected.as_ref().is_some_and(|s| s.mac_id == mac_id && s.thread_id == t.id);
        let asks = t.status == Status::WaitingApproval && !offline;
        let height = if asks { 46.0 } else if self.compact_sidebar { 25.0 } else { 32.0 };
        let color = if selected { p().text } else { p().muted };
        let resp = row_of(ui, height, &t.title, selected, 0.0, |ui| {
            if t.busy && !offline {
                blot(ui, 10.0, p().agent);
            } else {
                dot(ui, if offline { p().faint } else { remote_status_color(t) });
            }
            agent_mark(ui, &remote_face(t), t.provider, None);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some((done, total)) = t.steps.filter(|(done, total)| t.busy || done < total) {
                    ui.label(RichText::new(format!("{done}/{total}")).size(12.0).color(p().faint)).on_hover_text("Plan steps done");
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let title = egui::Label::new(RichText::new(&t.title).color(color)).truncate().selectable(false);
                    if asks {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let lines = ui.text_style_height(&egui::TextStyle::Body) + ui.text_style_height(&egui::TextStyle::Small);
                            ui.add_space((height - lines) / 2.0);
                            ui.add(title);
                            ui.label(RichText::new("Needs you").size(12.0).color(p().agent));
                        });
                    } else {
                        ui.add(title);
                    }
                });
            });
        });
        resp.context_menu(|ui| {
            menu_rows(ui);
            if ui.button("Copy title").clicked() {
                ui.ctx().copy_text(t.title.clone());
                ui.close();
            }
        });
        if resp.clicked() {
            self.open_remote_thread(mac_id.to_string(), t.id.clone());
        }
    }

    pub(super) fn remote_main(&mut self, ui: &mut Ui) {
        let Some(sel) = self.remote_ui.selected.clone() else { return };
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let Some(snap) = remote.desktop_snapshots().into_iter().find(|s| s.mac.id == sel.mac_id) else {
            self.clear_remote();
            return;
        };
        let listing_summary = self
            .remote_ui
            .parsed_listings
            .get(&sel.mac_id)
            .and_then(|(_, l)| l.threads.iter().find(|t| t.id == sel.thread_id).cloned());
        let transcript = self
            .remote_ui
            .parsed_transcript
            .as_ref()
            .filter(|(m, t, _, _)| *m == sel.mac_id && *t == sel.thread_id)
            .map(|(_, _, _, tr)| tr.clone());
        let meta = transcript.as_ref().map(|t| t.summary.clone()).or(listing_summary);
        let offline = matches!(snap.state, MacState::Offline(_));
        let mac_name = snap.mac.name.clone();

        self.remote_header(ui, &snap, meta.as_ref());
        if let Some(tr) = &transcript {
            self.remote_find_bar(ui, tr);
        }
        let right = ui.available_rect_before_wrap().right();
        let fits = ui.available_width() >= details::CARD_NEEDS;
        let show_card = fits && self.remote_ui.overview_open;
        let overview = egui::Panel::right("remote-overview-card").frame(Frame::NONE).show_separator_line(false).resizable(false).exact_size(details::CARD_WIDTH);
        overview.show_collapsible(ui, &mut { show_card }, |ui| {
            Frame::new().outer_margin(Margin { left: 0, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
                self.remote_overview_content(ui, &snap, transcript.as_deref(), meta.as_ref());
            });
        });
        let available = ui.available_rect_before_wrap();
        let covered = right - available.right();
        let footer = egui::Panel::bottom("remote-footer").frame(Frame::NONE).show_separator_line(false).show(ui, |ui| {
            column_beside(ui, covered, |ui| {
                ui.add_space(6.0);
                if offline {
                    let retrying = snap.listing_loading || snap.transcript_loading.as_deref() == Some(sel.thread_id.as_str());
                    card(p().raised).stroke(Stroke::new(1.0, p().line)).shadow(lift()).inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.label(ico(icon::WARNING).size(18.0).color(p().danger));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(RichText::new(format!("{mac_name} is offline")).font(medium(14.0)).color(p().text));
                                ui.label(RichText::new(format!("You can read this thread. It will update when {mac_name} is back.")).size(12.5).color(p().faint));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let label = if retrying { "Trying…" } else { "Try again" };
                                let btn = ui.add_enabled(!retrying, egui::Button::new(label).corner_radius(8).min_size(egui::vec2(84.0, 32.0)));
                                if btn.clicked() {
                                    self.remote_ui.last_listing_poll.insert(sel.mac_id.clone(), Instant::now());
                                    self.remote_ui.last_transcript_poll = Some((sel.mac_id.clone(), sel.thread_id.clone(), Instant::now()));
                                    remote.desktop_poll_listing(&core, &sel.mac_id);
                                    remote.desktop_poll_transcript(&core, &sel.mac_id, &sel.thread_id, true);
                                }
                            });
                        });
                    });
                }
                if !offline {
                    Frame::new().fill(p().tint).corner_radius(12).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.label(ico(icon::LAPTOP).size(14.0).color(p().faint));
                            ui.add(egui::Label::new(RichText::new(format!("Read only · Open {mac_name} to send messages, stop or approve.")).size(13.0).color(p().muted)).wrap());
                        });
                    });
                }
                ui.add_space(16.0);
            });
        });
        if (footer.response.rect.bottom() - available.bottom()).abs() > 0.5 {
            ui.ctx().request_discard("remote footer height changed");
        }
        let salt = ("remote-transcript", sel.mac_id.as_str(), sel.thread_id.as_str());
        thread::transcript_area(ui, salt, |ui| {
            column_beside(ui, covered, |ui| {
                ui.add_space(24.0);
                match &transcript {
                    None => {
                        ui.vertical_centered(|ui| {
                            ui.add_space(48.0);
                            let listed = self.remote_ui.parsed_listings.get(&sel.mac_id);
                            let msg = if !offline && listed.is_some_and(|(_, l)| !l.threads.iter().any(|t| t.id == sel.thread_id)) {
                                format!("This thread is no longer on {mac_name}.")
                            } else if offline {
                                format!("No cached transcript from {mac_name} yet.")
                            } else {
                                format!("Loading transcript from {mac_name}…")
                            };
                            ui.label(RichText::new(msg).color(p().muted));
                        });
                    }
                    Some(tr) => {
                        self.remote_transcript_items(ui, &snap, tr);
                        if offline {
                            ui.add_space(12.0);
                            let now = crate::core::unix_now();
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(ico(icon::CLOCK_COUNTER_CLOCKWISE).size(13.0).color(p().faint));
                                ui.label(RichText::new(format!("Last update from {mac_name}, {}", updated_ago(tr.fetched_at, now))).size(12.5).color(p().faint));
                            });
                        } else if tr.summary.busy {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                blot(ui, 12.0, p().agent);
                                let step = if tr.summary.status == Status::WaitingApproval {
                                    format!("Waiting for you on {mac_name}")
                                } else {
                                    format!("Working on {mac_name}")
                                };
                                ui.label(RichText::new(step).color(p().faint));
                            });
                        }
                    }
                }
                ui.add_space(16.0);
            });
        });
        self.remote_ui.prompt_step = None;
        self.remote_ui.jump = None;
    }

    fn remote_header(&mut self, ui: &mut Ui, snap: &MacSnapshot, meta: Option<&RemoteThreadSummary>) {
        let item_spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let bar = egui::Rect::from_min_size(ui.available_rect_before_wrap().min, egui::vec2(ui.available_width(), 52.0));
        let resp = ui.interact(bar, ui.id().with("remote-top-bar"), Sense::click_and_drag());
        window_drag(ui, &resp);
        let offline = matches!(snap.state, MacState::Offline(_));
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.horizontal_centered(|ui| {
                if self.sidebar_hidden {
                    ui.add_space((sidebar::toggle_x(ui) - ui.cursor().left()).max(0.0));
                    self.sidebar_toggle(ui);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if toggle_button(ui, icon::INFO, "Overview", "", self.remote_ui.overview_open).clicked() {
                        self.remote_ui.overview_open = !self.remote_ui.overview_open;
                    }
                    if self.details {
                        ui.add(egui::Label::new(tag("Details on")).truncate());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if let Some(m) = meta {
                            let draw_t = to_draw_thread(m, None);
                            if let Some(c) = &draw_t.captain {
                                sprites::sprite(ui, &c.sprite, 22.0, if m.busy { sprites::Pose::Working } else { sprites::Pose::Still });
                            } else {
                                agent_mark(ui, &face(&draw_t), draw_t.provider, None);
                            }
                            ui.add(egui::Label::new(RichText::new(&draw_t.title).font(medium(15.0)).color(p().text)).truncate()).on_hover_text(&draw_t.title);
                        } else {
                            ui.label(RichText::new("Remote thread").font(medium(15.0)).color(p().text));
                        }
                        let (fill, ink) = if offline { (p().bad.gamma_multiply(0.13), p().danger) } else { (p().tint, p().muted) };
                        let chip = Frame::new().fill(fill).corner_radius(9).inner_margin(Margin::symmetric(10, 5)).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(ico(icon::LAPTOP).size(13.0).color(ink));
                                ui.label(RichText::new(&snap.mac.name).font(medium(12.5)).color(ink));
                                mac_dot(ui, &snap.state, p().danger);
                            });
                        }).response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open in Environments");
                        if chip.clicked() {
                            self.open_environment(&snap.mac.id);
                        }
                    });
                });
            });
        });
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.min.y, Stroke::new(1.0, p().line));
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = item_spacing;
    }

    fn remote_find_bar(&mut self, ui: &mut Ui, tr: &RemoteTranscript) {
        let Some(find) = self.remote_ui.find.as_mut() else { return };
        let (mut close, mut step) = (false, None);
        Frame::new().inner_margin(Margin::symmetric(20, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(ico(icon::MAGNIFYING_GLASS).color(p().muted));
                let edit = ui.add(text_field(egui::TextEdit::singleline(&mut find.query)).id(egui::Id::new(FIND_EDIT)).hint_text("Find in thread").desired_width(220.0));
                if !find.focused {
                    edit.request_focus();
                    find.focused = true;
                }
                let shown: Vec<&RemoteItem> = tr.items.iter().filter(|i| self.details || i.item.kind != Kind::Thinking).collect();
                let hits = thread::find_matches(shown.iter().map(|i| i.item.text.as_str()), &find.query);
                let (enter, up, down) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
                if edit.changed() {
                    find.at = 0;
                    step = Some(0);
                } else if edit.lost_focus() && enter {
                    edit.request_focus();
                    step = Some(thread::find_step(find.at, hits.len(), ui.input(|i| i.modifiers.shift)));
                } else if edit.has_focus() && (up || down) {
                    step = Some(thread::find_step(find.at, hits.len(), up));
                }
                if let Some(at) = step {
                    find.at = at;
                    self.remote_ui.jump = hits.get(at).map(|&hit| shown[hit].item.id.clone());
                }
                let label = match (find.query.is_empty(), hits.len()) {
                    (true, _) => String::new(),
                    (false, 0) => "No matches".into(),
                    (false, n) => format!("{}/{n}", find.at.min(n - 1) + 1),
                };
                ui.label(tag(&label));
                if ui.add(egui::Button::new(ico(icon::X).color(p().muted)).frame(false)).on_hover_text("Close").clicked() {
                    close = true;
                }
            });
        });
        let escape = ui.input(|i| i.events.iter().any(first_escape)) && !egui::Popup::is_any_open(ui.ctx());
        if escape {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        }
        if close || escape {
            self.remote_ui.find = None;
        }
    }

    fn remote_overview_content(&self, ui: &mut Ui, snap: &MacSnapshot, tr: Option<&RemoteTranscript>, meta: Option<&RemoteThreadSummary>) {
        let offline = matches!(snap.state, MacState::Offline(_));
        egui::ScrollArea::vertical().id_salt("remote-overview").auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            card(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(14).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(RichText::new("Runs on").font(medium(12.0)).color(p().faint));
                ui.horizontal(|ui| {
                    ui.label(ico(icon::LAPTOP).color(p().faint));
                    ui.add(egui::Label::new(RichText::new(&snap.mac.name).color(p().text)).truncate());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        mac_dot(ui, &snap.state, p().faint);
                    });
                });
                if let Some(folder) = tr.map(|t| t.folder.as_str()).filter(|f| !f.is_empty()) {
                    ui.horizontal(|ui| {
                        ui.label(ico(icon::FOLDER).color(p().faint));
                        ui.add(egui::Label::new(RichText::new(folder).color(p().text)).truncate());
                    });
                }
                if let Some(branch) = meta.and_then(|m| m.branch.as_deref()) {
                    ui.horizontal(|ui| {
                        ui.label(ico(icon::GIT_BRANCH).color(p().faint));
                        ui.add(egui::Label::new(RichText::new(branch).font(mono(12.5)).color(p().text)).truncate());
                    });
                }
                if let Some(tr) = tr {
                    ui.horizontal(|ui| {
                        ui.add(provider_logo(tr.summary.provider, 13.0));
                        let model = match tr.summary.effort_label.as_deref() {
                            Some(e) => format!("{} · {e}", tr.summary.model_label),
                            None => tr.summary.model_label.clone(),
                        };
                        ui.add(egui::Label::new(RichText::new(model).size(12.5).color(p().muted)).truncate());
                    });
                    if tr.context_window > 0 {
                        let used = 100.0 * tr.context_tokens as f64 / tr.context_window as f64;
                        let text = format!("{} / {}", compact(tr.context_tokens), compact(tr.context_window));
                        let (bar, _) = thread::usage_row(ui, "Context", &text);
                        usage_bar(ui, bar, used);
                    }
                }
            });
            if !offline && let Some((added, removed)) = tr.and_then(|t| t.changes) {
                card(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(14).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.label(RichText::new("Changes in this thread").font(medium(12.0)).color(p().faint));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("+{added}")).font(mono(12.5)).color(p().good));
                        ui.label(RichText::new(format!("−{removed}")).font(mono(12.5)).color(p().bad));
                    });
                });
            }
            card(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(14).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                if offline {
                    ui.label(RichText::new("Offline").font(medium(12.0)).color(p().faint));
                    ui.add(egui::Label::new(RichText::new(format!("{} did not answer. It may be asleep, shut down, or signed out of Tailscale. Leo tries again every 30 seconds.", snap.mac.name)).size(12.5).color(p().faint)).wrap());
                } else {
                    ui.label(RichText::new(format!("Only on {}", snap.mac.name)).font(medium(12.0)).color(p().faint));
                    ui.add(egui::Label::new(RichText::new("Files, Terminal, Preview and commits stay on the Mac that runs the thread.").size(12.5).color(p().faint)).wrap());
                }
            });
        });
    }

    fn remote_transcript_items(&mut self, ui: &mut Ui, snap: &MacSnapshot, tr: &RemoteTranscript) {
        ui.style_mut().interaction.selectable_labels = true;
        read_regular(ui);
        ui.spacing_mut().item_spacing.y = 16.0;
        let mac_name = snap.mac.name.clone();
        let shown: Vec<&RemoteItem> = tr.items.iter().filter(|i| self.details || i.item.kind != Kind::Thinking).collect();
        let view = ui.clip_rect();
        let margin = view.height() * 0.5;
        let heights_for = (ui.available_width().round() as u32, self.details, self.tools_open, crate::theme::code_size(13.0).to_bits());
        if self.remote_ui.heights_for != heights_for {
            self.remote_ui.heights.clear();
            self.remote_ui.heights_for = heights_for;
        }
        let jump = self.remote_ui.jump.take();
        let now = ui.input(|i| i.time);
        if let Some(id) = &jump {
            self.remote_ui.flash = Some((id.clone(), now));
        }
        let step = self.remote_ui.prompt_step.take();
        let mut prompt = None;
        let scroll_to = |ui: &mut Ui, top: f32| ui.scroll_to_rect(egui::Rect::from_min_size(egui::pos2(view.left(), top), egui::vec2(1.0, 1.0)), Some(Align::TOP));
        for run in shown.chunk_by(|l, r| l.item.kind == Kind::Tool && r.item.kind == Kind::Tool) {
            let first = run[0];
            let item = &first.item;
            let top = ui.cursor().top();
            if jump.as_ref().is_some_and(|id| run.iter().any(|r| &r.item.id == id)) {
                scroll_to(ui, top);
            }
            if item.kind == Kind::User {
                match step {
                    Some(true) if top < view.top() - 4.0 => prompt = Some(top),
                    Some(false) if prompt.is_none() && top > view.top() + thread::PROMPT_SLACK => prompt = Some(top),
                    _ => {}
                }
            }
            if let Some(&height) = self.remote_ui.heights.get(&item.id)
                && (top + height < view.top() - margin || top > view.bottom() + margin)
            {
                ui.add_space(height);
                continue;
            }
            let backdrop = ui.painter().add(egui::Shape::Noop);
            // Its own child, so one row's spacing cannot leak into the next.
            ui.push_id(&item.id, |ui| match &item.kind {
                Kind::User => {
                    let width = (ui.available_width() * 0.86 - 24.0).max(0.0);
                    let galley = ui.painter().layout_job(composer::skill_layout(&item.text, &Default::default(), true, p().text, width));
                    let note = (first.attachment_count > 0).then(|| {
                        let noun = if first.attachment_count == 1 { "attachment" } else { "attachments" };
                        format!("{} {noun} on {mac_name}", first.attachment_count)
                    });
                    let note_width = note.as_ref().map_or(0.0, |note| ui.painter().layout_no_wrap(note.clone(), mono(11.0), p().faint).size().x);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        Frame::new().fill(p().prompt).corner_radius(14).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            // Hugs its words, as a message typed here does.
                            ui.set_width(galley.size().x.max(note_width).min(width));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                if let Some(note) = note {
                                    ui.label(tag(&note));
                                }
                                if !item.text.is_empty() {
                                    ui.add(egui::Label::new(galley));
                                }
                            });
                        });
                    });
                }
                Kind::Assistant => {
                    let width = ui.available_width();
                    let rect_id = ui.make_persistent_id(("remote-msg", &item.id));
                    let hovered = ui.data(|d| d.get_temp::<egui::Rect>(rect_id)).is_some_and(|r| ui.rect_contains_pointer(r));
                    let resp = ui.scope(|ui| {
                        ui.set_max_width(width);
                        ui.style_mut().text_styles.insert(egui::TextStyle::Body, voice(15.5));
                        for (n, part) in super::media::parts(&item.text, !item.done).into_iter().enumerate() {
                            match part {
                                super::media::Part::Text(text) => {
                                    ui.scope(|ui| remote_markdown(ui, &mut self.remote_ui.md, &format!("r:{}:{n}", item.id), text, hovered));
                                }
                                // The file is on the other Mac, so only its name can be shown here.
                                super::media::Part::File { name, target } => {
                                    let glyph = if super::media::is_page(std::path::Path::new(target)) == Some(true) { icon::BROWSER } else { icon::IMAGE };
                                    Frame::new().fill(p().tint).corner_radius(10).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(ico(glyph).color(p().muted));
                                            ui.add(egui::Label::new(RichText::new(format!("{name} · on {mac_name}")).size(13.0).color(p().muted)).truncate());
                                        });
                                    });
                                }
                            }
                        }
                    });
                    ui.data_mut(|d| d.insert_temp(rect_id, resp.response.rect));
                }
                Kind::Tool => {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let items_only: Vec<&Item> = run.iter().map(|r| &r.item).collect();
                    let open = run.len() < 3 || {
                        let key = format!("rtools:{}", item.id);
                        let is_open = self.remote_ui.tool_toggles.get(&key).copied().unwrap_or(self.details || self.tools_open);
                        let caret = if is_open { icon::CARET_DOWN } else { icon::CARET_RIGHT };
                        let button = egui::Button::new((
                            ico(caret).color(p().muted),
                            RichText::new(thread::activity_summary(tr.summary.provider, &items_only)).font(medium(13.0)).color(p().muted).atom_shrink(true),
                        ))
                        .frame(false)
                        .truncate();
                        let clicked = ui.add(button).clicked();
                        if clicked {
                            self.remote_ui.tool_toggles.insert(key, !is_open);
                            !is_open
                        } else {
                            is_open
                        }
                    };
                    if open {
                        for tool in run {
                            self.remote_tool_row(ui, tr.summary.provider, tool);
                        }
                    }
                }
                Kind::Thinking => {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(tag("Thinking"));
                        ui.add(egui::Label::new(RichText::new(&item.text).font(voice(14.0)).color(p().faint)).wrap());
                    });
                }
                Kind::Approval { answer, .. } => {
                    let waiting = first.waiting || answer.is_none();
                    let frame = card(if waiting { p().raised } else { p().tint });
                    let frame = if waiting { frame.shadow(lift()) } else { frame };
                    frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 8.0;
                        let heading = if first.is_question {
                            "Question from the agent"
                        } else if item.text.is_empty() {
                            "Approval requested"
                        } else {
                            item.text.as_str()
                        };
                        ui.horizontal(|ui| {
                            ui.label(ico(if first.is_question { icon::QUESTION } else { icon::SHIELD_CHECK }).color(p().muted));
                            ui.add(egui::Label::new(RichText::new(heading).color(p().text)).wrap());
                            if waiting {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new(format!("Waiting on {mac_name}")).size(12.0).color(p().agent));
                                });
                            }
                        });
                        let (reason, command) = thread::split_reason(&item.detail);
                        if let Some(reason) = reason {
                            ui.add(egui::Label::new(RichText::new(reason).size(12.5).color(p().muted)).wrap());
                        }
                        if !command.is_empty() {
                            Frame::new().fill(p().code_bg).corner_radius(10).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(egui::Label::new(RichText::new(command).font(code_mono(13.0)).color(p().text)).wrap());
                            });
                        }
                        if let Some(a) = answer {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(ico(if *a { icon::CHECK } else { icon::X }).color(p().muted));
                                ui.label(RichText::new(if *a { "Allowed" } else { "Denied" }).color(p().muted));
                            });
                        }
                    });
                }
                Kind::Child { .. } => {
                    let child_id = first.child_thread.clone();
                    let found = child_id
                        .as_deref()
                        .and_then(|cid| self.remote_ui.parsed_listings.get(&snap.mac.id)?.1.threads.iter().find(|t| t.id == cid))
                        .cloned();
                    let resp = card(p().raised).shadow(lift()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            if let Some(c) = &found {
                                agent_mark(ui, &remote_face(c), c.provider, Some(remote_status_color(c)));
                            } else {
                                ui.label(ico(icon::GIT_FORK).color(p().muted));
                            }
                            ui.add(egui::Label::new(RichText::new(&item.text).color(p().text)).truncate());
                        });
                        if !item.detail.is_empty() {
                            ui.label(tag(&item.detail));
                        }
                    }).response;
                    if let Some(cid) = child_id.filter(|_| found.is_some())
                        && resp.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                    {
                        self.open_remote_thread(snap.mac.id.clone(), cid);
                    }
                }
                Kind::Review { by, state } => {
                    let (word, comments) = match state {
                        Reviewed::Running => ("running", String::new()),
                        Reviewed::Found(0) => ("done", " · no comments".into()),
                        Reviewed::Found(1) => ("done", " · 1 comment".into()),
                        Reviewed::Found(n) => ("done", format!(" · {n} comments")),
                        Reviewed::Failed => ("failed", String::new()),
                    };
                    card(p().raised).shadow(lift()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            ui.add(provider_logo(*by, 14.0));
                            ui.add(egui::Label::new(RichText::new(&item.text).color(p().text)).truncate());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(tag(word));
                            });
                        });
                        ui.label(RichText::new(format!("{} · read only{comments}", by.short_label())).size(12.0).color(p().muted));
                    });
                }
                Kind::Notice => {
                    ui.horizontal_top(|ui| {
                        if tr.summary.status == Status::Failed {
                            ui.label(ico(icon::WARNING_CIRCLE).color(p().bad));
                        }
                        ui.add(egui::Label::new(RichText::new(&item.text).color(p().muted)).wrap());
                    });
                }
            });
            let height = ui.cursor().top() - top;
            if let Some((id, at)) = &self.remote_ui.flash
                && run.iter().any(|r| &r.item.id == id)
            {
                let fade = ((now - at) / thread::FIND_FLASH) as f32;
                if fade < 1.0 {
                    let bottom = ui.cursor().top() - ui.spacing().item_spacing.y + 4.0;
                    let rect = egui::Rect::from_min_max(egui::pos2(ui.max_rect().left(), top - 4.0), egui::pos2(ui.max_rect().right(), bottom)).expand2(egui::vec2(10.0, 0.0));
                    ui.painter().set(backdrop, egui::Shape::rect_filled(rect, 8, p().tint.gamma_multiply(1.0 - fade)));
                    ui.ctx().request_repaint();
                }
            }
            self.remote_ui.heights.insert(item.id.clone(), height);
        }
        if let Some(top) = prompt {
            scroll_to(ui, top);
        }
    }

    fn remote_tool_row(&mut self, ui: &mut Ui, provider: Provider, tool: &RemoteItem) {
        let item = &tool.item;
        let key = format!("rtool:{}", item.id);
        let is_open = self.remote_ui.tool_toggles.get(&key).copied().unwrap_or(self.details || self.tools_open);
        let color = if tool.failed || thread::tool_failed(provider, item) {
            p().bad
        } else if !item.done {
            p().agent
        } else {
            p().muted
        };
        let (verb, argument) = tool_label(&item.text, None);
        let shown_arg = if is_open { argument.as_str() } else { argument.lines().next().unwrap_or("") };
        let caret = if is_open { icon::CARET_DOWN } else { icon::CARET_RIGHT };
        let glyph = tool_icon(&item.text);
        let lead = |part: RichText| part.atom_align(if is_open { egui::Align2::LEFT_TOP } else { egui::Align2::LEFT_CENTER });
        let button = egui::Button::new((
            lead(ico(caret).color(p().faint)),
            lead(ico(glyph).color(color)),
            lead(RichText::new(verb).font(medium(14.0)).color(p().muted)),
            RichText::new(shown_arg).font(mono(13.5)).color(p().faint).atom_shrink(true),
        ))
        .frame(false);
        let resp = ui.add(if is_open { button.wrap() } else { button.truncate() });
        if resp.clicked() {
            self.remote_ui.tool_toggles.insert(key, !is_open);
        }
        resp.context_menu(|ui| {
            menu_rows(ui);
            if ui.button("Copy tool call").clicked() {
                ui.ctx().copy_text(item.text.clone());
                ui.close();
            }
        });
        if is_open && (!item.diff.is_empty() || !item.detail.is_empty()) {
            let output = if item.diff.is_empty() { item.detail.as_str() } else { item.detail.split_once("\n\n").map_or("", |(_, out)| out) };
            Frame::new().fill(p().code_bg).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !item.diff.is_empty() {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for line in item.diff.lines().take(120) {
                            let (fg, bg) = super::changes::diff_colors(line);
                            Frame::new().fill(bg).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(egui::Label::new(RichText::new(line).font(code_mono(13.0)).color(fg)).wrap());
                            });
                        }
                    });
                }
                if !output.is_empty() {
                    let expand_key = format!("rtool-out:{}", item.id);
                    let show_all = self.remote_ui.expanded.contains(&expand_key);
                    let mut job = egui::text::LayoutJob::simple(output.to_string(), code_mono(13.0), p().muted, ui.available_width());
                    if !show_all {
                        job.wrap.max_rows = 12;
                    }
                    let galley = ui.painter().layout_job(job);
                    let elided = galley.elided;
                    ui.add(egui::Label::new(galley));
                    if (show_all || elided) && ui.button(if show_all { "Show less" } else { "Show all" }).clicked() && !self.remote_ui.expanded.remove(&expand_key) {
                        self.remote_ui.expanded.insert(expand_key);
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_from_another_mac_only_opens_the_web() {
        let opened = |text: &str| {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let mut cache = egui_commonmark::CommonMarkCache::default();
            let mut at = egui::Pos2::ZERO;
            let mut frame = |events: Vec<egui::Event>, at: &mut egui::Pos2| {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
                ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let drawn = ui.scope(|ui| remote_markdown(ui, &mut cache, "m", text, false));
                        *at = drawn.response.rect.left_top() + egui::vec2(6.0, 9.0);
                    });
                })
            };
            frame(vec![], &mut at);
            frame(vec![], &mut at);
            let pos = at;
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(vec![egui::Event::PointerMoved(pos), button(true)], &mut at);
            let clicked = frame(vec![button(false)], &mut at);
            clicked.platform_output.commands.iter().filter_map(|c| match c {
                egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
                _ => None,
            }).collect::<Vec<_>>()
        };
        assert_eq!(opened("[docs](https://example.com/doc)"), ["https://example.com/doc"], "the click lands on the link");
        for hostile in [
            "[secret](file:///etc/passwd)",
            "` [secret](file:///etc/passwd)",
            "[secret](\nfile:///etc/passwd)",
            "[secret][x]\n\n[x]:\n  file:///etc/passwd",
            "<file:/etc/passwd>",
            "[app](x-apple.systempreferences:)",
        ] {
            assert!(opened(hostile).is_empty(), "{hostile}");
        }
    }

    #[test]
    fn local_thread_actions_do_nothing_while_remote_thread_is_open() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let local_id = core.new_thread(&project, Provider::Codex, "default", None);
        core.edit(&local_id, |t| {
            t.status = Status::Running;
            t.queue_insert(0, "queued".into(), vec![]);
        });
        let mut app = App::new(core, lock, Default::default());
        app.open_thread(project.clone(), local_id.clone());
        app.draft = "do not send".into();
        app.open_remote_thread("mac-1".into(), local_id.clone());
        assert!(app.remote_open());
        assert!(app.thread.is_none());

        app.send();
        app.steer();
        app.toggle_changes();
        app.toggle_terminal();
        assert!(!app.show_changes);
        assert!(!app.show_terminal);

        let ctx = egui::Context::default();
        let press = |app: &mut App, key, modifiers| {
            let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            let _ = ctx.run_ui(egui::RawInput { events: vec![event], ..Default::default() }, |ui| {
                app.shortcuts(ui);
            });
        };
        for (key, mods) in [
            (Key::D, egui::Modifiers::COMMAND),
            (Key::Backtick, egui::Modifiers::CTRL),
            (Key::P, egui::Modifiers::COMMAND),
            (Key::O, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT),
            (Key::Enter, egui::Modifiers::COMMAND),
            (Key::Enter, egui::Modifiers::CTRL),
            (Key::Tab, egui::Modifiers::CTRL),
            (Key::Escape, egui::Modifiers::NONE),
        ] {
            press(&mut app, key, mods);
        }
        assert!(!app.show_changes);
        assert!(!app.show_terminal);
        assert!(app.palette.is_none());
        assert!(app.remote_open());
        assert!(app.thread.is_none());
        assert_eq!(app.core.lock().thread(&local_id).unwrap().status, Status::Running);
        assert_eq!(app.core.lock().thread(&local_id).unwrap().queue, ["queued"]);
    }

    #[test]
    fn remote_thread_hides_local_only_palette_actions() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.open_remote_thread("mac-1".into(), "t1".into());
        let shown = app.palette_labels_for_test();
        for hidden in ["Add file to draft", "Add symbol to draft", "Toggle Changes and checkpoints", "Open Code editor", "Open Code workspace (expanded)", "Toggle Terminal"] {
            assert!(!shown.iter().any(|l| l == hidden), "{hidden} should be hidden");
        }
        assert!(shown.iter().any(|l| l == "Settings"));
    }

    #[test]
    fn remote_conversion_never_populates_local_paths_or_attachments() {
        let val = serde_json::json!({
            "thread": {
                "id": "remote-1",
                "project": "p1",
                "title": "Fix\x07 bug",
                "provider": "Codex",
                "providerId": "codex",
                "model": "gpt-5",
                "modelLabel": "GPT-5",
                "status": "WaitingApproval",
                "folder": "~/code/app",
                "branch": "feat/x",
                "contextTokens": 1200,
                "contextWindow": 10000,
                "changes": {"added": 12, "removed": 3}
            },
            "items": [
                {"id": "u1", "kind": "user", "text": "Hi", "attachments": 2, "snapshot": "abc"},
                {"id": "a1", "kind": "approval", "text": "Run rm", "detail": "rm -rf /", "waiting": true, "answer": null},
                {"id": "t1", "kind": "tool", "text": "$ cargo test", "detail": "ok", "done": false, "failed": true}
            ]
        });
        let tr = parse_transcript(42, &val).unwrap();
        assert_eq!(tr.summary.title, "Fix bug");
        assert_eq!(tr.summary.provider, Provider::Codex);
        assert_eq!(tr.items[0].attachment_count, 2);
        assert!(tr.items[0].item.attachments.is_empty());
        assert!(tr.items[0].item.snapshot.is_none());
        let draw = to_draw_thread(&tr.summary, Some(&tr));
        assert!(draw.cwd.is_none());
        assert!(draw.items.iter().all(|i| i.attachments.is_empty() && i.snapshot.is_none()));
        assert!(!draw.items[2].done);
    }

    #[test]
    fn repeated_ids_are_drawn_once_and_the_newest_items_are_kept() {
        let parsed = parse_listing(&serde_json::json!({
            "projects": [{"id": "p", "name": "a"}, {"id": "p", "name": "b"}],
            "threads": [{"id": "t", "project": "p"}, {"id": "t", "project": "p"}]
        }));
        assert_eq!((parsed.projects.len(), parsed.threads.len()), (1, 1));
        let newest = format!("i{}", MAX_REMOTE_ITEMS + 4);
        let items: Vec<Value> = (0..MAX_REMOTE_ITEMS + 5)
            .map(|i| format!("i{i}"))
            .chain([newest.clone()])
            .map(|id| serde_json::json!({"id": id, "kind": "user"}))
            .collect();
        let tr = parse_transcript(0, &serde_json::json!({"thread": {"id": "t"}, "items": items})).unwrap();
        assert_eq!(tr.items.len(), MAX_REMOTE_ITEMS - 1);
        assert_eq!(tr.items.last().map(|i| i.item.id.clone()), Some(newest));
    }

    #[test]
    fn remote_listing_caps_projects_and_threads() {
        let projects: Vec<Value> = (0..(MAX_REMOTE_PROJECTS + 20)).map(|i| serde_json::json!({"id": format!("p{i}"), "name": format!("proj-{i}")})).collect();
        let threads: Vec<Value> = (0..(MAX_REMOTE_THREADS + 20)).map(|i| serde_json::json!({"id": format!("t{i}"), "project": "p0", "title": format!("t-{i}")})).collect();
        let parsed = parse_listing(&serde_json::json!({"projects": projects, "threads": threads}));
        assert_eq!(parsed.projects.len(), MAX_REMOTE_PROJECTS);
        assert_eq!(parsed.threads.len(), MAX_REMOTE_THREADS);
    }
}

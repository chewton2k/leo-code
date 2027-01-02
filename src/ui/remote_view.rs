use super::*;
use crate::core::checks::Row;
use crate::remote::{DesktopAction, DesktopActionKind, DesktopActionResult, Level, MacSnapshot, MacState};
use egui::AtomExt as _;
use serde_json::Value;
use std::sync::mpsc::Receiver;

const LISTING_POLL_EVERY: Duration = Duration::from_secs(30);
fn remote_composer_frame() -> Frame {
    Frame::new().fill(p().raised).shadow(lift()).corner_radius(14)
        .inner_margin(Margin::same(12)).outer_margin(Margin { bottom: 16, ..Default::default() })
}

const TRANSCRIPT_POLL_ONLINE: Duration = Duration::from_secs(5);
const TRANSCRIPT_POLL_OFFLINE: Duration = Duration::from_secs(30);
const MAX_REMOTE_PROJECTS: usize = 100;
const MAX_REMOTE_THREADS: usize = 256;
const MAX_REMOTE_ITEMS: usize = 200;
const MAX_REMOTE_PROVIDERS: usize = 8;
const MAX_REMOTE_MODELS: usize = 64;
const MAX_REMOTE_EFFORTS: usize = 16;
const MAX_REMOTE_QUESTIONS: usize = 16;
const MAX_REMOTE_OPTIONS: usize = 16;
const MAX_REMOTE_QUEUE: usize = 64;
const MAX_QUEUE_CHARS: usize = 2_000;
const MAX_MESSAGE_BYTES: usize = 32_000;
const MAX_NAME_CHARS: usize = 120;
const MAX_TITLE_CHARS: usize = 200;
const MAX_TEXT_CHARS: usize = 20_000;
const MAX_DETAIL_CHARS: usize = 4_000;
const MAX_FOLDER_CHARS: usize = 200;
const MAX_BRANCH_CHARS: usize = 120;
const FIND_EDIT: &str = "remote-thread-find-edit";
const OFFLINE_OPACITY: f32 = 0.52;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RemoteTarget {
    Thread { mac_id: String, thread_id: String },
    NewThread { mac_id: String, project_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum DraftKey {
    Thread(String, String),
    NewThread(String, String),
}

impl DraftKey {
    fn owner(&self) -> String {
        match self {
            Self::Thread(mac, id) => format!("{mac}:{id}"),
            Self::NewThread(mac, id) => format!("{mac}:new:{id}"),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct RemoteDraft {
    text: String,
    msg_id: String,
    sending: bool,
    error: Option<String>,
    last_steer: bool,
}

#[derive(Clone, Debug, Default)]
struct RemoteStopState {
    sending: bool,
    error: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct RemoteApprovalState {
    sending: bool,
    error: Option<String>,
    decided: Option<bool>,
}

#[derive(Clone, Debug, Default)]
struct RemoteQuestionState {
    step: usize,
    answers: Vec<(Vec<String>, String)>,
    sending: bool,
    error: Option<String>,
    decided: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RemoteModelOption {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) own: Option<(Vec<RemoteModelOption>, Option<String>)>,
    pub(super) hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RemoteProvider {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) short: String,
    pub(super) models: Vec<RemoteModelOption>,
    pub(super) efforts: Vec<RemoteModelOption>,
    pub(super) default_model: String,
    pub(super) default_effort: Option<String>,
}

impl RemoteProvider {
    fn efforts_for(&self, model: &str) -> (&[RemoteModelOption], Option<&String>) {
        match self.models.iter().find(|m| m.id == model).and_then(|m| m.own.as_ref()) {
            Some((efforts, default)) => (efforts, default.as_ref()),
            None => (&self.efforts, self.default_effort.as_ref()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteModelChoice {
    provider: String,
    model: String,
    effort: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct RemoteProject {
    pub(super) id: String,
    pub(super) name: String,
    tile: (String, u8),
    stack: Option<usize>,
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
    pub(super) providers: Vec<RemoteProvider>,
    pub(super) default_provider: String,
    pub(super) default_model: String,
    pub(super) default_effort: String,
}

#[derive(Clone, Debug)]
pub(super) struct RemoteItem {
    pub(super) item: Item,
    pub(super) failed: bool,
    pub(super) attachment_count: usize,
    pub(super) waiting: bool,
    pub(super) is_question: bool,
    pub(super) questions: Option<Vec<Question>>,
    pub(super) child_thread: Option<String>,
    check: Option<Row>,
}

impl RemoteItem {
    fn waits_for_command_approval(&self, status: Status) -> bool {
        status == Status::WaitingApproval && self.waiting && !self.is_question
            && matches!(self.item.kind, Kind::Approval { answer: None, .. })
    }
}

#[derive(Clone, Debug)]
pub(super) struct RemoteTranscript {
    pub(super) summary: RemoteThreadSummary,
    pub(super) folder: String,
    pub(super) context_tokens: u64,
    pub(super) context_window: u64,
    pub(super) changes: Option<(usize, usize)>,
    pub(super) queue: Vec<String>,
    pub(super) items: Vec<RemoteItem>,
    pub(super) fetched_at: i64,
}

#[derive(Default)]
pub(super) struct RemoteUi {
    pub(super) selected: Option<RemoteTarget>,
    parsed_listings: HashMap<String, (u64, Arc<ParsedListing>)>,
    parsed_transcript: Option<(String, String, u64, Arc<RemoteTranscript>)>,
    heights: HashMap<String, f32>,
    heights_for: (u32, bool, bool, bool, u32, (u8, u8, u32)),
    jump: Option<(String, u8)>,
    md: egui_commonmark::CommonMarkCache,
    expanded: HashSet<String>,
    pub(super) find: Option<thread::Find>,
    pub(super) prompt_step: Option<bool>,
    collapsed_macs: HashSet<String>,
    collapsed_projects: HashSet<(String, String)>,
    last_listing_poll: HashMap<String, Instant>,
    last_transcript_poll: Option<(String, String, Instant)>,
    overview_open: bool,
    overview_initialized: bool,
    pub(super) this_mac_collapsed: bool,
    drafts: HashMap<DraftKey, RemoteDraft>,
    stops: HashMap<(String, String), RemoteStopState>,
    approvals: HashMap<(String, String, String), RemoteApprovalState>,
    questions: HashMap<(String, String, String), RemoteQuestionState>,
    new_choices: HashMap<(String, String), RemoteModelChoice>,
    in_flight: Vec<Receiver<DesktopActionResult>>,
    focus_composer: bool,
}

impl RemoteUi {
    pub(super) fn selected_thread(&self) -> Option<(&str, &str)> {
        match &self.selected {
            Some(RemoteTarget::Thread { mac_id, thread_id }) => Some((mac_id.as_str(), thread_id.as_str())),
            _ => None,
        }
    }

    fn selected_mac(&self) -> Option<&str> {
        match &self.selected {
            Some(RemoteTarget::Thread { mac_id, .. } | RemoteTarget::NewThread { mac_id, .. }) => Some(mac_id.as_str()),
            None => None,
        }
    }
}

fn error_card(ui: &mut Ui, err: &str, can_retry: bool) -> (bool, bool) {
    let (mut dismiss, mut retry) = (false, false);
    card(p().raised).stroke(Stroke::new(1.0, p().line)).shadow(lift()).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(ico(icon::WARNING_CIRCLE).color(p().bad));
            ui.add(egui::Label::new(RichText::new(err).size(13.0).color(p().text)).wrap());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                dismiss = ui.small_button("Dismiss").clicked();
                if can_retry {
                    retry = ui.button("Retry").clicked();
                }
            });
        });
    });
    (dismiss, retry)
}

fn level_notice_line(mac_name: &str, level: Level) -> String {
    format!("{mac_name} allows {}. Change it on {mac_name} in Settings → Environments.", level.label())
}

fn approval_level_line(mac_name: &str, level: Level) -> String {
    format!("{mac_name} allows {}. Approve or answer on {mac_name}, or change it there in Settings → Environments.", level.label())
}

fn validate_remote_text(raw: &str, mac_name: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("Write a message first.".into());
    }
    if text.starts_with("/leo:") {
        return Err(format!("Commands starting with /leo: only work on {mac_name}."));
    }
    if text.len() > MAX_MESSAGE_BYTES {
        return Err("That message is too long to send to another Mac.".into());
    }
    Ok(text.to_string())
}

fn parse_provider_id(raw: &str) -> Provider {
    match raw.to_ascii_lowercase().as_str() {
        "codex" => Provider::Codex,
        "copilot" => Provider::Copilot,
        "agy" | "antigravity" => Provider::Agy,
        _ => Provider::Claude,
    }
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
        "copilot" => Provider::Copilot,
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

fn parse_model_option(v: &Value) -> Option<RemoteModelOption> {
    let id = clean_line(v["id"].as_str()?, 128);
    if id.is_empty() {
        return None;
    }
    let label = clean_line(v["label"].as_str().unwrap_or(&id), MAX_NAME_CHARS);
    let label = if label.is_empty() { id.clone() } else { label };
    let own = v["efforts"].as_array().map(|efforts| {
        let efforts = efforts.iter().take(MAX_REMOTE_EFFORTS).filter_map(parse_model_option).collect();
        (efforts, v["defaultEffort"].as_str().map(|s| clean_line(s, 32)).filter(|s| !s.is_empty()))
    });
    Some(RemoteModelOption { id, label, own, hidden: v["hidden"] == true })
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
            (!id.is_empty() && !name.is_empty() && project_ids.insert(id.clone())).then(|| {
                let letters = Some(clean_line(p["letters"].as_str().unwrap_or(""), 2)).filter(|letters| !letters.is_empty());
                let tint = p["tint"].as_u64().filter(|tint| *tint < u64::from(ICON_TINTS)).map(|tint| tint as u8);
                let tile = (letters.unwrap_or_else(|| project_letters(&name)), tint.unwrap_or_else(|| project_tint(&id)));
                let stack = p["icon"].as_str().and_then(|icon| icon.strip_prefix("stack-")?.parse().ok());
                RemoteProject { id, name, tile, stack }
            })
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
    let providers = val["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_REMOTE_PROVIDERS)
        .filter_map(|p| {
            let id = clean_line(p["id"].as_str()?, 32);
            if id.is_empty() {
                return None;
            }
            let label = clean_line(p["label"].as_str().unwrap_or(&id), MAX_NAME_CHARS);
            let short = clean_line(p["short"].as_str().unwrap_or(&label), 32);
            let models: Vec<RemoteModelOption> = p["models"].as_array().into_iter().flatten().take(MAX_REMOTE_MODELS).filter_map(parse_model_option).collect();
            let efforts: Vec<RemoteModelOption> = p["efforts"].as_array().into_iter().flatten().take(MAX_REMOTE_EFFORTS).filter_map(parse_model_option).collect();
            let default_model = clean_line(p["defaultModel"].as_str().unwrap_or(""), 128);
            let default_effort = p["defaultEffort"].as_str().map(|s| clean_line(s, 32)).filter(|s| !s.is_empty());
            Some(RemoteProvider { id, label, short, models, efforts, default_model, default_effort })
        })
        .collect();
    let default_provider = clean_line(val["provider"].as_str().unwrap_or(""), 32);
    let default_model = clean_line(val["defaultModel"].as_str().unwrap_or(""), 128);
    let default_effort = clean_line(val["defaultEffort"].as_str().unwrap_or(""), 32);
    ParsedListing { projects, threads, providers, default_provider, default_model, default_effort }
}

fn parse_questions(v: &Value) -> Option<Vec<Question>> {
    let arr = v.as_array()?;
    let mut out = Vec::new();
    for q in arr.iter().take(MAX_REMOTE_QUESTIONS) {
        let question = clean_multiline(q["question"].as_str()?, MAX_DETAIL_CHARS);
        if question.trim().is_empty() {
            continue;
        }
        let id = clean_line(q["id"].as_str().unwrap_or(""), 128);
        let options: Vec<(String, String)> = q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_REMOTE_OPTIONS)
            .filter_map(|o| {
                let arr = o.as_array()?;
                let label = clean_line(arr.first()?.as_str()?, MAX_NAME_CHARS);
                if label.is_empty() {
                    return None;
                }
                let note = arr.get(1).and_then(Value::as_str).map(|s| clean_line(s, 400)).unwrap_or_default();
                Some((label, note))
            })
            .collect();
        let multi = q["multi"].as_bool().unwrap_or(false);
        out.push(Question { id, question, options, multi });
    }
    (!out.is_empty()).then_some(out)
}

fn parse_review(v: &Value) -> Option<(Provider, Reviewed)> {
    let by_raw = v["reviewBy"].as_str()?;
    let by = match by_raw.to_ascii_lowercase().as_str() {
        "codex" => Provider::Codex,
        "copilot" => Provider::Copilot,
        "agy" | "antigravity" => Provider::Agy,
        _ => Provider::Claude,
    };
    let state = serde_json::from_value::<Reviewed>(v["reviewState"].clone()).unwrap_or(Reviewed::Running);
    Some((by, state))
}

fn parse_peer(v: &Value) -> Option<Peer> {
    let mut peer = serde_json::from_value::<Peer>(v.clone()).ok()?;
    peer.thread = clean_line(&peer.thread, 128);
    (peer.art, peer.who) = (clean_line(&peer.art, MAX_NAME_CHARS), clean_line(&peer.who, MAX_NAME_CHARS));
    match &mut peer.what {
        PeerNote::Changed { files, .. } => {
            files.truncate(crate::core::peers::FILES_MAX);
            files.iter_mut().for_each(|file| *file = clean_line(file, 300));
        }
        PeerNote::Said(text) | PeerNote::Told(text) => *text = clean_multiline(text, MAX_DETAIL_CHARS),
    }
    Some(peer)
}

fn parse_check(v: &Value) -> Option<Row> {
    let mut row = serde_json::from_value::<Row>(v.clone()).ok().filter(|row| !row.title.is_empty())?;
    (row.title, row.note) = (clean_line(&row.title, 400), clean_line(&row.note, 400));
    (row.act, row.links) = (None, vec![]);
    row.lines.truncate(8);
    for line in &mut row.lines {
        for text in [&mut line.name, &mut line.code, &mut line.note, &mut line.side] {
            *text = clean_line(text, 400);
        }
        line.output = clean_multiline(&line.output, MAX_DETAIL_CHARS);
        line.review = false;
    }
    Some(row)
}

fn parse_item(v: &Value) -> Option<RemoteItem> {
    let id = clean_line(v["id"].as_str()?, 128);
    if id.is_empty() {
        return None;
    }
    let text = clean_multiline(v["text"].as_str().unwrap_or(""), MAX_TEXT_CHARS);
    let detail = clean_multiline(v["detail"].as_str().unwrap_or(""), MAX_DETAIL_CHARS);
    let diff = match crate::asked::Edit::received(&v["edit"]).filter(|_| v["kind"] == "approval") {
        Some(edit) => edit.saved(),
        None => clean_multiline(v["diff"].as_str().unwrap_or(""), MAX_DETAIL_CHARS),
    };
    let done = v["done"].as_bool().unwrap_or(true);
    let failed = v["failed"].as_bool().unwrap_or(false);
    let attachment_count = v["attachments"].as_u64().unwrap_or(0).min(100) as usize;
    let is_question = v["question"].as_bool().unwrap_or(false);
    let waiting = v["waiting"].as_bool().unwrap_or(false);
    let questions = (is_question && waiting).then(|| parse_questions(&v["questions"])).flatten();
    let child_thread = v["thread"].as_str().map(|s| clean_line(s, 128)).filter(|s| !s.is_empty());
    let dispatch = serde_json::from_value::<Dispatch>(v["dispatch"].clone()).ok();
    let review = parse_review(v);
    let check = (v["kind"] == "check").then(|| parse_check(&v["check"])).flatten();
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
        Some("opinion") => {
            let (by, state) = review.unwrap_or((Provider::Claude, Reviewed::Running));
            Kind::Opinion { by, state }
        }
        Some("check") => Kind::Check {
            state: crate::state::Checked::Stopped,
            ms: 0,
            then: None,
            tries: Default::default(),
        },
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
        running: v["seconds"].as_u64().and_then(|secs| {
            Some(crate::state::Running { since: Instant::now().checked_sub(Duration::from_secs(secs))?, output: v["live"] == true })
        }),
        pictures: vec![],
        peer: parse_peer(&v["peer"]),
    };
    Some(RemoteItem { item, failed, attachment_count, waiting, is_question, questions, child_thread, check })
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
    let queue = val["thread"]["queue"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_REMOTE_QUEUE)
        .filter_map(Value::as_str)
        .map(|s| clean_multiline(s, MAX_QUEUE_CHARS))
        .filter(|s| !s.trim().is_empty())
        .collect();
    let all = val["items"].as_array().map_or(&[][..], Vec::as_slice);
    let mut item_ids: HashSet<String> = all.iter().filter_map(|i| i["check"]["reviewItem"].as_str()).map(str::to_owned).collect();
    let items = all[all.len().saturating_sub(MAX_REMOTE_ITEMS)..]
        .iter()
        .filter_map(parse_item)
        .filter(|i| item_ids.insert(i.item.id.clone()))
        .collect();
    Some(RemoteTranscript { summary, folder, context_tokens, context_window, changes, queue, items, fetched_at })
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
    let openness = disclosure_openness(ui.ctx(), fold_id, open);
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

fn remote_project_icon(ui: &mut Ui, project: &RemoteProject, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::hover());
    match project.stack {
        Some(stack) => super::avatar::blocks(ui.painter(), rect, stack),
        None => super::avatar::tile(ui.painter(), rect, &project.tile.0, project.tile.1),
    }
}

fn remote_status_color(t: &RemoteThreadSummary) -> Color32 {
    match t.status {
        Status::Running | Status::WaitingApproval => p().agent,
        Status::Failed => p().bad,
        _ => p().faint,
    }
}

fn remote_word(t: &RemoteThreadSummary) -> &'static str {
    match t.status {
        Status::WaitingApproval => "Needs you",
        Status::Running => "Working",
        Status::Stopping => "Stopping",
        Status::Failed => "Failed",
        Status::Cancelled => "Stopped",
        Status::Idle => "Idle",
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
        self.remote_ui.drafts.retain(|k, _| match k {
            DraftKey::Thread(m, _) | DraftKey::NewThread(m, _) => m != mac_id,
        });
        self.remote_ui.stops.retain(|(m, _), _| m != mac_id);
        self.remote_ui.approvals.retain(|(m, _, _), _| m != mac_id);
        self.remote_ui.questions.retain(|(m, _, _), _| m != mac_id);
        self.remote_ui.new_choices.retain(|(m, _), _| m != mac_id);
        if self.remote_ui.selected_mac() == Some(mac_id) {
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
        self.remote_ui.find = None;
        self.remote_ui.prompt_step = None;
        self.remote_ui.parsed_transcript = None;
        self.remote_ui.heights.clear();
        self.remote_ui.jump = None;
        self.remote_ui.selected = Some(RemoteTarget::Thread { mac_id: mac_id.clone(), thread_id: thread_id.clone() });
        self.remote_ui.last_transcript_poll = Some((mac_id.clone(), thread_id.clone(), Instant::now()));
        self.remote_ui.focus_composer = true;
        if !self.remote_ui.overview_initialized {
            self.remote_ui.overview_open = self.core.lock().settings.details_card;
            self.remote_ui.overview_initialized = true;
        }
        if let Some(remote) = self.core.remote.get() {
            remote.desktop_poll_transcript(&self.core, &mac_id, &thread_id, false);
        }
    }

    pub(super) fn open_remote_new_thread(&mut self, mac_id: String, project_id: String) {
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
        self.remote_ui.find = None;
        self.remote_ui.prompt_step = None;
        self.remote_ui.parsed_transcript = None;
        self.remote_ui.selected = Some(RemoteTarget::NewThread { mac_id, project_id });
        self.remote_ui.focus_composer = true;
        if !self.remote_ui.overview_initialized {
            self.remote_ui.overview_open = self.core.lock().settings.details_card;
            self.remote_ui.overview_initialized = true;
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
        self.drain_remote_actions();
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
        if self.remote_ui.selected_mac().is_some_and(|mid| !live_ids.contains(mid)) {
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
        remote.recheck_mac_statuses(&core);
        let mut next_wake = LISTING_POLL_EVERY;
        for snap in &snaps {
            let due = self.remote_ui.last_listing_poll.get(&snap.mac.id).is_none_or(|at| at.elapsed() >= LISTING_POLL_EVERY);
            if due && !snap.listing_loading {
                self.remote_ui.last_listing_poll.insert(snap.mac.id.clone(), Instant::now());
                if remote.listing_poll_due(&snap.mac.id, LISTING_POLL_EVERY) {
                    remote.desktop_poll_listing(&core, &snap.mac.id);
                }
            } else if let Some(at) = self.remote_ui.last_listing_poll.get(&snap.mac.id) {
                next_wake = next_wake.min(LISTING_POLL_EVERY.saturating_sub(at.elapsed()));
            }
        }
        if let Some((mac_id, thread_id)) = self.remote_ui.selected_thread().map(|(m, t)| (m.to_string(), t.to_string())) {
            let snap = snaps.iter().find(|s| s.mac.id == mac_id);
            let online = snap.is_some_and(|s| matches!(s.state, MacState::Online));
            let loading = snap.is_some_and(|s| s.transcript_loading.as_deref() == Some(thread_id.as_str()));
            let interval = if online { TRANSCRIPT_POLL_ONLINE } else { TRANSCRIPT_POLL_OFFLINE };
            let elapsed = self.remote_ui.last_transcript_poll.as_ref().filter(|(m, t, _)| *m == mac_id && *t == thread_id).map(|(_, _, at)| at.elapsed());
            if !loading && elapsed.is_none_or(|e| e >= interval) {
                self.remote_ui.last_transcript_poll = Some((mac_id.clone(), thread_id.clone(), Instant::now()));
                remote.desktop_poll_transcript(&core, &mac_id, &thread_id, false);
            } else if let Some(e) = elapsed {
                next_wake = next_wake.min(interval.saturating_sub(e));
            }
            let held = self.remote_ui.parsed_transcript.as_ref().filter(|(m, t, ..)| *m == mac_id && *t == thread_id).map(|(_, _, ver, _)| *ver);
            match remote.transcript_ver(&mac_id, &thread_id) {
                // Gone from the cache: access was removed, or the thread was deleted over there.
                None => self.remote_ui.parsed_transcript = None,
                Some(ver) if held != Some(ver) => {
                    if let Some((ver, at, val)) = remote.cached_transcript(&mac_id, &thread_id) && let Some(parsed) = parse_transcript(at, &val) {
                        self.reconcile_remote_items(&mac_id, &thread_id, &parsed);
                        self.remote_ui.parsed_transcript = Some((mac_id, thread_id, ver, Arc::new(parsed)));
                        self.remote_ui.heights.clear();
                    }
                }
                Some(_) => {}
            }
        }
        ctx.request_repaint_after(next_wake.max(Duration::from_secs(1)));
    }

    fn reconcile_remote_items(&mut self, mac_id: &str, thread_id: &str, tr: &RemoteTranscript) {
        self.remote_ui.approvals.retain(|(m, t, item_id), st| {
            if m != mac_id || t != thread_id || st.sending {
                return true;
            }
            let Some(found) = tr.items.iter().find(|i| i.item.id == *item_id) else {
                return st.error.is_some();
            };
            let still_open = tr.summary.status == Status::WaitingApproval
                && found.waiting
                && matches!(found.item.kind, Kind::Approval { answer: None, .. });
            still_open || st.error.is_some()
        });
        self.remote_ui.questions.retain(|(m, t, item_id), st| {
            if m != mac_id || t != thread_id || st.sending {
                return true;
            }
            let Some(found) = tr.items.iter().find(|i| i.item.id == *item_id) else {
                return st.error.is_some();
            };
            tr.summary.status == Status::WaitingApproval
                && found.waiting
                && found.is_question
                && matches!(found.item.kind, Kind::Approval { answer: None, .. })
        });
        if tr.summary.status != Status::Stopping
            && let Some(stop) = self.remote_ui.stops.get_mut(&(mac_id.to_string(), thread_id.to_string()))
            && !stop.sending
            && !tr.summary.busy
        {
            stop.error = None;
        }
    }

    fn drain_remote_actions(&mut self) {
        let mut ready = Vec::new();
        self.remote_ui.in_flight.retain(|rx| match rx.try_recv() {
            Ok(res) => {
                ready.push(res);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        });
        for res in ready {
            self.apply_remote_action_result(res);
        }
    }

    fn poll_after_action(&mut self, mac_id: &str, thread_id: &str) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        if self.remote_ui.selected_thread() == Some((mac_id, thread_id)) {
            self.remote_ui.last_transcript_poll = Some((mac_id.into(), thread_id.into(), Instant::now()));
        }
        remote.desktop_poll_transcript(&core, mac_id, thread_id, true);
    }

    fn apply_remote_action_result(&mut self, res: DesktopActionResult) {
        let core = self.core.clone();
        if core.remote.get().is_some_and(|r| !r.linked_macs().iter().any(|(m, _)| m.id == res.mac_id)) {
            return;
        }
        match res.kind {
            DesktopActionKind::SendMessage => {
                let Some(tid) = res.thread_id else { return };
                let key = DraftKey::Thread(res.mac_id.clone(), tid.clone());
                let entry = self.remote_ui.drafts.entry(key).or_default();
                entry.sending = false;
                match res.outcome {
                    Ok(_) => {
                        if res.msg_id.as_deref() == Some(entry.msg_id.as_str()) {
                            entry.text.clear();
                            entry.msg_id.clear();
                            entry.last_steer = false;
                        }
                        entry.error = None;
                        self.poll_after_action(&res.mac_id, &tid);
                    }
                    Err(err) => {
                        entry.error = Some(err.message);
                    }
                }
            }
            DesktopActionKind::Stop => {
                let Some(tid) = res.thread_id else { return };
                let entry = self.remote_ui.stops.entry((res.mac_id.clone(), tid.clone())).or_default();
                entry.sending = false;
                match res.outcome {
                    Ok(_) => {
                        entry.error = None;
                        self.poll_after_action(&res.mac_id, &tid);
                    }
                    Err(err) => {
                        entry.error = Some(err.message);
                    }
                }
            }
            DesktopActionKind::AnswerApproval { item_id } => {
                let Some(tid) = res.thread_id else { return };
                let key = (res.mac_id.clone(), tid.clone(), item_id);
                let is_question = self.remote_ui.questions.contains_key(&key);
                match res.outcome {
                    Ok(_) => {
                        if is_question {
                            if let Some(q) = self.remote_ui.questions.get_mut(&key) {
                                q.sending = false;
                                q.decided = true;
                                q.error = None;
                            }
                        } else if let Some(a) = self.remote_ui.approvals.get_mut(&key) {
                            a.sending = false;
                            a.error = None;
                        }
                        self.poll_after_action(&res.mac_id, &tid);
                    }
                    Err(err) => {
                        let refresh = matches!(err.status, 404 | 409);
                        if is_question {
                            if let Some(q) = self.remote_ui.questions.get_mut(&key) {
                                q.sending = false;
                                q.error = Some(err.message);
                            }
                        } else {
                            let a = self.remote_ui.approvals.entry(key).or_default();
                            a.sending = false;
                            a.decided = None;
                            a.error = Some(err.message);
                        }
                        if refresh {
                            self.poll_after_action(&res.mac_id, &tid);
                        }
                    }
                }
            }
            DesktopActionKind::NewThread { project_id } => {
                let key = DraftKey::NewThread(res.mac_id.clone(), project_id.clone());
                let entry = self.remote_ui.drafts.entry(key).or_default();
                entry.sending = false;
                match res.outcome {
                    Ok(new_tid) => {
                        if res.msg_id.as_deref() == Some(entry.msg_id.as_str()) {
                            entry.text.clear();
                            entry.msg_id.clear();
                        }
                        entry.error = None;
                        if let Some(remote) = core.remote.get() {
                            self.remote_ui.last_listing_poll.insert(res.mac_id.clone(), Instant::now());
                            remote.desktop_poll_listing(&core, &res.mac_id);
                        }
                        let still_here = self.remote_ui.selected.as_ref()
                            == Some(&RemoteTarget::NewThread { mac_id: res.mac_id.clone(), project_id });
                        if still_here && let Some(tid) = new_tid {
                            self.open_remote_thread(res.mac_id, tid);
                        }
                    }
                    Err(err) => {
                        entry.error = Some(err.message);
                    }
                }
            }
        }
    }

    fn remote_mac_allows(&self, mac_id: &str, needed: Level) -> Result<(String, bool), Option<String>> {
        let Some(remote) = self.core.remote.get() else { return Err(None) };
        let Some(snap) = remote.desktop_snapshots().into_iter().find(|s| s.mac.id == mac_id) else {
            return Err(None);
        };
        if snap.mac.level < needed {
            return Err(Some(level_notice_line(&snap.mac.name, snap.mac.level)));
        }
        let offline = matches!(snap.state, MacState::Offline(_));
        Ok((snap.mac.name, offline))
    }

    fn submit_remote_message(&mut self, mac_id: &str, thread_id: &str, steer: bool, retry: bool) {
        let (mac_name, offline) = match self.remote_mac_allows(mac_id, Level::Send) {
            Ok(info) => info,
            Err(Some(msg)) => {
                let entry = self.remote_ui.drafts.entry(DraftKey::Thread(mac_id.into(), thread_id.into())).or_default();
                entry.error = Some(msg);
                return;
            }
            Err(None) => return,
        };
        if offline {
            let entry = self.remote_ui.drafts.entry(DraftKey::Thread(mac_id.into(), thread_id.into())).or_default();
            entry.error = Some(format!("{mac_name} is offline."));
            return;
        }
        let key = DraftKey::Thread(mac_id.into(), thread_id.into());
        let entry = self.remote_ui.drafts.entry(key).or_default();
        if entry.sending {
            return;
        }
        let text = match validate_remote_text(&entry.text, &mac_name) {
            Ok(t) => t,
            Err(msg) => {
                entry.error = Some(msg);
                return;
            }
        };
        let effective_steer = if retry { entry.last_steer } else { steer };
        if entry.msg_id.is_empty() {
            entry.msg_id = uuid::Uuid::new_v4().simple().to_string();
        }
        entry.last_steer = effective_steer;
        entry.sending = true;
        entry.error = None;
        let msg_id = entry.msg_id.clone();
        if let Some(remote) = self.core.remote.get() {
            let rx = remote.desktop_send_action(
                &self.core,
                mac_id,
                DesktopAction::SendMessage {
                    thread_id: thread_id.to_string(),
                    text,
                    id: msg_id,
                    steer: effective_steer,
                },
            );
            self.remote_ui.in_flight.push(rx);
        } else {
            entry.sending = false;
            entry.error = Some("Remote access is unavailable.".into());
        }
    }

    fn submit_remote_stop(&mut self, mac_id: &str, thread_id: &str) {
        let Ok((_, offline)) = self.remote_mac_allows(mac_id, Level::Send) else { return };
        if offline {
            return;
        }
        let key = (mac_id.to_string(), thread_id.to_string());
        let entry = self.remote_ui.stops.entry(key).or_default();
        if entry.sending {
            return;
        }
        entry.sending = true;
        entry.error = None;
        if let Some(remote) = self.core.remote.get() {
            let rx = remote.desktop_send_action(&self.core, mac_id, DesktopAction::Stop { thread_id: thread_id.to_string() });
            self.remote_ui.in_flight.push(rx);
        } else {
            entry.sending = false;
        }
    }

    fn submit_remote_approval(&mut self, mac_id: &str, thread_id: &str, item_id: &str, allow: bool) {
        match self.remote_mac_allows(mac_id, Level::Approve) {
            Ok((_, false)) => {}
            Ok((mac_name, true)) => {
                let entry = self.remote_ui.approvals.entry((mac_id.into(), thread_id.into(), item_id.into())).or_default();
                entry.error = Some(format!("{mac_name} is offline."));
                return;
            }
            Err(Some(msg)) => {
                let entry = self.remote_ui.approvals.entry((mac_id.into(), thread_id.into(), item_id.into())).or_default();
                entry.error = Some(msg);
                return;
            }
            Err(None) => return,
        }
        let key = (mac_id.to_string(), thread_id.to_string(), item_id.to_string());
        let entry = self.remote_ui.approvals.entry(key).or_default();
        if entry.sending || entry.decided.is_some() {
            return;
        }
        entry.sending = true;
        entry.decided = Some(allow);
        entry.error = None;
        if let Some(remote) = self.core.remote.get() {
            let rx = remote.desktop_send_action(
                &self.core,
                mac_id,
                DesktopAction::AnswerApproval {
                    thread_id: thread_id.to_string(),
                    item_id: item_id.to_string(),
                    allow: Some(allow),
                    answers: None,
                },
            );
            self.remote_ui.in_flight.push(rx);
        } else {
            entry.sending = false;
            entry.decided = None;
            entry.error = Some("Remote access is unavailable.".into());
        }
    }

    pub(super) fn remote_approval_shortcut(&mut self, ui: &Ui) -> bool {
        let Some((mac, thread)) = self.remote_ui.selected_thread() else { return false };
        let Some((key, modifiers)) = composer::approval_key(ui) else { return false };
        let edit = egui::Id::new(("remote-draft", mac, thread));
        if self.remote_ui.find.is_some() || self.approval_input_blocked(ui, edit)
            || self.remote_ui.drafts.get(&DraftKey::Thread(mac.into(), thread.into())).is_some_and(|draft| draft.sending || !draft.text.is_empty())
        {
            return false;
        }
        let Some((m, t, _, tr)) = &self.remote_ui.parsed_transcript else { return false };
        if m != mac || t != thread || tr.summary.status != Status::WaitingApproval
            || tr.items.iter().any(|i| i.waiting && i.is_question && i.questions.is_some())
            || !matches!(self.remote_mac_allows(mac, Level::Approve), Ok((_, false)))
        {
            return false;
        }
        let frame = ui.ctx().cumulative_frame_nr();
        let Some(request) = tr.items.iter().find(|entry| {
            entry.waits_for_command_approval(tr.summary.status)
                && ui.data(|d| d.get_temp::<(u64, bool)>(egui::Id::new(("remote-approval", mac, thread, &entry.item.id))))
                    .is_some_and(|(visible, whole)| visible + 1 == frame && (whole || key == Key::Escape))
                && self.remote_ui.approvals.get(&(mac.into(), thread.into(), entry.item.id.clone()))
                    .is_none_or(|state| !state.sending && state.decided.is_none())
        }) else { return false };
        if !ui.input_mut(|i| i.consume_key(modifiers, key)) {
            return false;
        }
        let (mac, thread, item) = (mac.to_owned(), thread.to_owned(), request.item.id.clone());
        self.submit_remote_approval(&mac, &thread, &item, key == Key::Enter);
        true
    }

    fn submit_remote_question(&mut self, mac_id: &str, thread_id: &str, item_id: &str, answers: Option<Vec<Vec<String>>>) {
        match self.remote_mac_allows(mac_id, Level::Approve) {
            Ok((_, false)) => {}
            Ok((mac_name, true)) => {
                let entry = self.remote_ui.questions.entry((mac_id.into(), thread_id.into(), item_id.into())).or_default();
                entry.error = Some(format!("{mac_name} is offline."));
                return;
            }
            Err(Some(msg)) => {
                let entry = self.remote_ui.questions.entry((mac_id.into(), thread_id.into(), item_id.into())).or_default();
                entry.error = Some(msg);
                return;
            }
            Err(None) => return,
        }
        let key = (mac_id.to_string(), thread_id.to_string(), item_id.to_string());
        let entry = self.remote_ui.questions.entry(key).or_default();
        if entry.sending || entry.decided {
            return;
        }
        let allow = answers.is_none().then_some(false);
        entry.sending = true;
        entry.error = None;
        if let Some(remote) = self.core.remote.get() {
            let rx = remote.desktop_send_action(
                &self.core,
                mac_id,
                DesktopAction::AnswerApproval {
                    thread_id: thread_id.to_string(),
                    item_id: item_id.to_string(),
                    allow,
                    answers,
                },
            );
            self.remote_ui.in_flight.push(rx);
        } else {
            entry.sending = false;
            entry.error = Some("Remote access is unavailable.".into());
        }
    }

    fn remote_default_choice(&self, mac_id: &str, project_id: &str) -> Option<RemoteModelChoice> {
        if let Some(picked) = self.remote_ui.new_choices.get(&(mac_id.to_string(), project_id.to_string())) {
            return Some(picked.clone());
        }
        let (_, listing) = self.remote_ui.parsed_listings.get(mac_id)?;
        let prov = listing
            .providers
            .iter()
            .find(|p| p.id == listing.default_provider)
            .or_else(|| listing.providers.first())?;
        let model = if !listing.default_model.is_empty() && prov.models.iter().any(|m| m.id == listing.default_model) {
            listing.default_model.clone()
        } else if !prov.default_model.is_empty() {
            prov.default_model.clone()
        } else {
            prov.models.first().map(|m| m.id.clone()).unwrap_or_else(|| "default".into())
        };
        let (efforts, default) = prov.efforts_for(&model);
        let effort = if !listing.default_effort.is_empty() && efforts.iter().any(|e| e.id == listing.default_effort) {
            Some(listing.default_effort.clone())
        } else {
            default.cloned()
        };
        Some(RemoteModelChoice { provider: prov.id.clone(), model, effort })
    }

    fn submit_remote_new_thread(&mut self, mac_id: &str, project_id: &str) {
        let (mac_name, offline) = match self.remote_mac_allows(mac_id, Level::Send) {
            Ok(info) => info,
            Err(Some(msg)) => {
                let entry = self.remote_ui.drafts.entry(DraftKey::NewThread(mac_id.into(), project_id.into())).or_default();
                entry.error = Some(msg);
                return;
            }
            Err(None) => return,
        };
        if offline {
            let entry = self.remote_ui.drafts.entry(DraftKey::NewThread(mac_id.into(), project_id.into())).or_default();
            entry.error = Some(format!("{mac_name} is offline."));
            return;
        }
        let Some(choice) = self.remote_default_choice(mac_id, project_id) else {
            let entry = self.remote_ui.drafts.entry(DraftKey::NewThread(mac_id.into(), project_id.into())).or_default();
            entry.error = Some(format!("No provider is turned on on {mac_name}."));
            return;
        };
        let key = DraftKey::NewThread(mac_id.into(), project_id.into());
        let entry = self.remote_ui.drafts.entry(key).or_default();
        if entry.sending {
            return;
        }
        let text = match validate_remote_text(&entry.text, &mac_name) {
            Ok(t) => t,
            Err(msg) => {
                entry.error = Some(msg);
                return;
            }
        };
        if entry.msg_id.is_empty() {
            entry.msg_id = uuid::Uuid::new_v4().simple().to_string();
        }
        entry.sending = true;
        entry.error = None;
        let msg_id = entry.msg_id.clone();
        if let Some(remote) = self.core.remote.get() {
            let rx = remote.desktop_send_action(
                &self.core,
                mac_id,
                DesktopAction::NewThread {
                    project_id: project_id.to_string(),
                    provider: choice.provider,
                    model: choice.model,
                    effort: choice.effort,
                    text,
                    id: msg_id,
                },
            );
            self.remote_ui.in_flight.push(rx);
        } else {
            entry.sending = false;
            entry.error = Some("Remote access is unavailable.".into());
        }
    }

    pub(super) fn this_mac_header(&mut self, ui: &mut Ui) -> bool {
        let resp = mac_header_row(ui, "mac-this", "This Mac", None, 0, self.remote_ui.this_mac_collapsed, 0);
        if resp.clicked() {
            self.remote_ui.this_mac_collapsed = !self.remote_ui.this_mac_collapsed;
        }
        !self.remote_ui.this_mac_collapsed
    }

    fn remote_list_loading(&self, ui: &mut Ui, snap: &MacSnapshot) {
        let skeleton = Skeleton::new(ui, ui.id().with(("remote-list-loading", &snap.mac.id)));
        skeleton.row(ui, self.remote_project_height(), 0.0, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 24.0), Sense::hover());
            skeleton.paint(ui, egui::Rect::from_center_size(rect.center(), egui::vec2(8.0, 9.0)), 3.0);
            skeleton.block(ui, 18.0, 18.0, 5.0);
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if snap.mac.level >= Level::Send {
                    skeleton.block(ui, 23.0, 20.0, 5.0);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    skeleton.label(ui, ui.available_width() * 0.59, egui::FontId::proportional(14.0));
                });
            });
        });
        for fraction in [0.70, 0.52] {
            skeleton.row(ui, self.remote_thread_height(false), 0.0, |ui| {
                if !self.compact_sidebar {
                    let inner = ui.max_rect();
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let width = inner.width() - 42.0;
                    let at = |y: f32, w: f32, h: f32| egui::Rect::from_min_size(egui::pos2(inner.left() + 42.0, inner.top() + y), egui::vec2(w, h));
                    skeleton.paint(ui, egui::Rect::from_min_size(inner.min + egui::vec2(2.0, 9.0), egui::Vec2::splat(24.0)), 6.0);
                    skeleton.paint(ui, at(12.0, width * fraction, font.size * 0.7), 4.0);
                    skeleton.paint(ui, at(31.0, width * 0.45, 8.0), 4.0);
                    return;
                }
                let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
                skeleton.paint(ui, egui::Rect::from_center_size(rect.center(), egui::vec2(8.0, 8.0)), 4.0);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 20.0), Sense::hover());
                skeleton.paint(ui, egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 1.0), egui::Vec2::splat(18.0)), 5.0);
                skeleton.label(ui, ui.available_width() * fraction, egui::TextStyle::Body.resolve(ui.style()));
            });
        }
    }

    fn remote_project_height(&self) -> f32 {
        if self.compact_sidebar { 26.0 } else { 32.0 }
    }

    fn remote_thread_height(&self, asks: bool) -> f32 {
        if !self.compact_sidebar { sidebar::CARD_ROW } else if asks { 46.0 } else { 25.0 }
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
                        if snap.listing_loading {
                            self.remote_list_loading(ui, &snap);
                        } else {
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.add_space(14.0);
                                let msg = if offline { "No threads cached" } else { "No threads yet" };
                                ui.label(RichText::new(msg).size(12.5).color(p().faint));
                            });
                        }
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
                                self.remote_thread_row(ui, &snap.mac, t, offline);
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
                            let p_openness = disclosure_openness(ui.ctx(), ui.make_persistent_id(("rproj-fold", &snap.mac.id, &proj.id)), p_open);
                            let can_create = snap.mac.level >= Level::Send;
                            let new_selected = self.remote_ui.selected.as_ref()
                                == Some(&RemoteTarget::NewThread { mac_id: snap.mac.id.clone(), project_id: proj.id.clone() });
                            let mut plus_clicked = false;
                            let mut plus_rect = None;
                            let prow = row_of(ui, self.remote_project_height(), &proj.name, new_selected, 0.0, |ui| {
                                ui.spacing_mut().interact_size.y = 20.0;
                                ui.spacing_mut().item_spacing.x = 4.0;
                                remote_project_icon(ui, proj, 18.0);
                                ui.add_space(5.0);
                                let name = egui::Label::new(RichText::new(&proj.name).font(strong(13.5)).color(p().text)).truncate().selectable(false);
                                let reserve = if can_create { 51.0 } else { 24.0 };
                                {
                                    let size = egui::vec2((ui.available_width() - reserve).max(0.0), 24.0);
                                    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                                        ui.set_min_size(size);
                                        ui.set_max_width(size.x);
                                        ui.add(name);
                                    });
                                }
                                if can_create {
                                    let add = ui.add_sized([23.0, 20.0], egui::Button::new(ico(icon::PLUS).size(13.0).color(p().muted)).frame(false))
                                        .on_hover_text(format!("New thread on {}", snap.mac.name));
                                    add.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "New thread"));
                                    plus_rect = Some(add.rect);
                                    plus_clicked = add.clicked();
                                }
                                let (space, _) = ui.allocate_exact_size(egui::vec2(20.0, 24.0), Sense::hover());
                                disclosure_caret(ui, space, p_openness, p().faint, 12.0);
                            });
                            if let Some(rect) = plus_rect {
                                self.hot.insert("remote-new", rect);
                            }
                            if can_create {
                                prow.context_menu(|ui| {
                                    menu_list(ui);
                                    if menu_item(ui, icon::PLUS, "New thread", "", p().text).clicked() {
                                        plus_clicked = true;
                                        ui.close();
                                    }
                                });
                            }
                            if plus_clicked {
                                self.open_remote_new_thread(snap.mac.id.clone(), proj.id.clone());
                            } else if prow.clicked() && !self.remote_ui.collapsed_projects.remove(&pkey) {
                                self.remote_ui.collapsed_projects.insert(pkey);
                            }
                            if !p_collapsed {
                                sidebar::hanging(ui, |ui| {
                                    for t in proj_threads {
                                        self.remote_thread_row(ui, &snap.mac, t, offline);
                                    }
                                });
                            }
                        }
                    }
                }
            }
            ui.set_opacity(opacity);
        }
        matched_threads
    }

    fn remote_thread_row(&mut self, ui: &mut Ui, mac: &crate::remote::LinkedMac, t: &RemoteThreadSummary, offline: bool) {
        let selected = self.remote_ui.selected_thread() == Some((mac.id.as_str(), t.id.as_str()));
        let asks = t.status == Status::WaitingApproval && !offline;
        let height = self.remote_thread_height(asks);
        let color = if selected { p().text } else { p().muted };
        let steps = |ui: &mut Ui| {
            if let Some((done, total)) = t.steps.filter(|(done, total)| t.busy || done < total) {
                ui.label(RichText::new(format!("{done}/{total}")).size(12.0).color(p().faint)).on_hover_text("Plan steps done");
            }
        };
        let (word, ink) = match t.status {
            _ if offline => ("Offline", p().faint),
            Status::WaitingApproval => ("Needs you", p().warn),
            Status::Running | Status::Stopping => ("Working", p().running),
            Status::Failed => ("Failed", p().bad),
            Status::Cancelled => ("Stopped", p().faint),
            _ if t.turn == 0 => ("New", p().faint),
            _ => ("Done", p().faint),
        };
        let resp = row_of(ui, height, &t.title, selected, 0.0, |ui| {
            if !self.compact_sidebar {
                let text = sidebar::CardText { status: Some((word.into(), ink)), mac: Some(&mac.name), branch: None };
                return sidebar::thread_card(ui, &remote_face(t), t.provider, text, |ui| {
                    let age = if t.busy && !offline { "now".into() } else { compact_age(crate::core::unix_now(), t.last_active) };
                    ui.label(RichText::new(age).size(11.5).color(p().faint));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let title = RichText::new(&t.title).font(reading(13.0)).color(color);
                        ui.add(egui::Label::new(title).truncate().show_tooltip_when_elided(false).selectable(false));
                    });
                }, steps);
            }
            if t.busy && !offline {
                blot(ui, 10.0, p().agent);
            } else {
                dot(ui, if offline { p().faint } else { remote_status_color(t) });
            }
            agent_mark(ui, &remote_face(t), t.provider, None);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                steps(ui);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let title = egui::Label::new(RichText::new(&t.title).color(color)).truncate().show_tooltip_when_elided(false).selectable(false);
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
        self.peek_remote_thread(&resp, mac, t, (word, ink));
        resp.context_menu(|ui| {
            menu_list(ui);
            if menu_item(ui, icon::COPY, "Copy title", "", p().text).clicked() {
                ui.ctx().copy_text(t.title.clone());
                ui.close();
            }
        });
        if resp.clicked() {
            self.open_remote_thread(mac.id.clone(), t.id.clone());
        }
    }

    pub(super) fn remote_main(&mut self, ui: &mut Ui) {
        let Some(target) = self.remote_ui.selected.clone() else { return };
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let mac_id = match &target {
            RemoteTarget::Thread { mac_id, .. } | RemoteTarget::NewThread { mac_id, .. } => mac_id.as_str(),
        };
        let Some(snap) = remote.desktop_snapshots().into_iter().find(|s| s.mac.id == mac_id) else {
            self.clear_remote();
            return;
        };
        match target {
            RemoteTarget::NewThread { mac_id, project_id } => {
                self.remote_new_thread_main(ui, &snap, &mac_id, &project_id);
            }
            RemoteTarget::Thread { mac_id, thread_id } => {
                self.remote_thread_main(ui, &snap, &mac_id, &thread_id);
            }
        }
    }

    fn remote_offline_card(&mut self, ui: &mut Ui, snap: &MacSnapshot, thread_id: Option<&str>) {
        let core = self.core.clone();
        let Some(remote) = core.remote.get() else { return };
        let mac_name = snap.mac.name.as_str();
        let retrying = snap.listing_loading || thread_id.is_some_and(|tid| snap.transcript_loading.as_deref() == Some(tid));
        card(p().raised).stroke(Stroke::new(1.0, p().line)).shadow(lift()).inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.label(ico(icon::WARNING).size(18.0).color(p().danger));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(format!("{mac_name} is offline")).font(medium(14.0)).color(p().text));
                    let sub = if snap.mac.level >= Level::Send {
                        format!("You can read this thread. What you write stays here until {mac_name} is back.")
                    } else {
                        format!("You can read this thread. It will update when {mac_name} is back.")
                    };
                    ui.add(egui::Label::new(RichText::new(sub).size(12.5).color(p().faint)).wrap());
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if retrying { "Trying…" } else { "Try again" };
                    let btn = ui.add_enabled(!retrying, egui::Button::new(label).corner_radius(8).min_size(egui::vec2(84.0, 32.0)));
                    if btn.clicked() {
                        self.remote_ui.last_listing_poll.insert(snap.mac.id.clone(), Instant::now());
                        remote.desktop_poll_listing(&core, &snap.mac.id);
                        if let Some(tid) = thread_id {
                            self.remote_ui.last_transcript_poll = Some((snap.mac.id.clone(), tid.to_string(), Instant::now()));
                            remote.desktop_poll_transcript(&core, &snap.mac.id, tid, true);
                        }
                    }
                });
            });
        });
    }

    fn remote_level_bar(&self, ui: &mut Ui, snap: &MacSnapshot) {
        Frame::new()
            .fill(p().tint)
            .corner_radius(12)
            .inner_margin(Margin::symmetric(14, 10))
            .outer_margin(Margin { bottom: 16, ..Default::default() })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(ico(icon::LAPTOP).size(14.0).color(p().faint));
                    ui.add(egui::Label::new(RichText::new(level_notice_line(&snap.mac.name, snap.mac.level)).size(13.0).color(p().muted)).wrap());
                });
            });
    }

    fn remote_new_thread_main(&mut self, ui: &mut Ui, snap: &MacSnapshot, mac_id: &str, project_id: &str) {
        let project_name = self
            .remote_ui
            .parsed_listings
            .get(mac_id)
            .and_then(|(_, l)| l.projects.iter().find(|p| p.id == project_id).map(|p| p.name.clone()))
            .unwrap_or_else(|| project_id.to_string());
        let offline = matches!(snap.state, MacState::Offline(_));
        let mac_name = snap.mac.name.clone();
        self.remote_header(ui, snap, None, Some("New thread"));
        let right = ui.available_rect_before_wrap().right();
        let fits = ui.available_width() >= details::CARD_NEEDS;
        let show_card = fits && self.remote_ui.overview_open;
        let overview = egui::Panel::right("remote-overview-card").frame(Frame::NONE).show_separator_line(false).resizable(false).exact_size(details::CARD_WIDTH);
        overview.show_collapsible(ui, &mut { show_card }, |ui| {
            Frame::new().outer_margin(Margin { left: 0, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
                self.remote_overview_content(ui, snap, None, None);
            });
        });
        let available = ui.available_rect_before_wrap();
        let covered = right - available.right();
        let footer = egui::Panel::bottom("remote-footer").frame(Frame::NONE).show_separator_line(false).show(ui, |ui| {
            ui.set_max_height(available.height());
            column_beside(ui, covered, |ui| {
                ui.add_space(6.0);
                if offline {
                    self.remote_offline_card(ui, snap, None);
                    ui.add_space(8.0);
                }
                if snap.mac.level < Level::Send {
                    self.remote_level_bar(ui, snap);
                } else {
                    self.remote_new_thread_composer(ui, snap, mac_id, project_id, offline);
                }
            });
        });
        if (footer.response.rect.bottom() - available.bottom()).abs() > 0.5 {
            ui.ctx().request_discard("remote footer height changed");
        }
        column_beside(ui, covered, |ui| {
            ui.vertical_centered(|ui| {
                let space = (ui.available_height() * 0.35).max(32.0);
                ui.add_space(space);
                ui.label(RichText::new("What should an agent do?").font(medium(20.0)).color(p().text));
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(format!("{project_name} on {mac_name}")).size(13.5).color(p().muted)).truncate());
            });
        });
    }

    fn remote_new_thread_composer(&mut self, ui: &mut Ui, snap: &MacSnapshot, mac_id: &str, project_id: &str, offline: bool) {
        let key = DraftKey::NewThread(mac_id.to_string(), project_id.to_string());
        let edit_id = egui::Id::new(("remote-new-draft", mac_id, project_id));
        let (sending, error) = {
            let d = self.remote_ui.drafts.get(&key);
            (d.is_some_and(|d| d.sending), d.and_then(|d| d.error.clone()))
        };
        if let Some(err) = error {
            let (dismiss, retry) = error_card(ui, &err, !offline && !sending);
            ui.add_space(8.0);
            if dismiss && let Some(d) = self.remote_ui.drafts.get_mut(&key) {
                d.error = None;
            }
            if retry && !self.remote_held(&key) {
                self.submit_remote_new_thread(mac_id, project_id);
            }
        }
        let enter_sends = self.core.lock().settings.send_on_enter;
        let providers = self.remote_ui.parsed_listings.get(mac_id).map(|(_, l)| l.providers.clone()).unwrap_or_default();
        let choice = self.remote_default_choice(mac_id, project_id);
        let mut send_now = false;
        let mut picked_choice: Option<RemoteModelChoice> = None;
        Frame::new()
            .fill(p().raised)
            .shadow(lift())
            .corner_radius(14)
            .inner_margin(Margin::same(12))
            .outer_margin(Margin { bottom: 16, ..Default::default() })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.focus_remote_composer(ui, edit_id);
                let composing = composer::ime_composing_for(ui, edit_id);
                let focused = ui.memory(|m| m.has_focus(edit_id));
                let can_send_key = !offline && !sending && choice.is_some() && !composing && focused;
                if can_send_key {
                    send_now = ui.input_mut(|input| {
                        let mut hit = false;
                        input.events.retain(|event| {
                            let is_cmd = matches!(event, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if modifiers.command);
                            let is_plain = enter_sends && matches!(event, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if *modifiers == egui::Modifiers::NONE);
                            if is_cmd || is_plain {
                                hit = true;
                                false
                            } else {
                                true
                            }
                        });
                        hit
                    });
                }
                let entry = self.remote_ui.drafts.entry(key.clone()).or_default();
                let before = entry.text.clone();
                let owner = key.owner();
                if before.is_empty() {
                    self.desk.forget(&owner);
                }
                let secret = !sending && self.desk.secret_row(ui, &owner, edit_id, &mut entry.text, &mut HashMap::new(), self.escape_text_edit);
                let edit = egui::TextEdit::multiline(&mut entry.text)
                    .id(edit_id)
                    .hint_text(RichText::new(format!("Describe the task on {}", snap.mac.name)).font(writing(15.0)).color(p().faint))
                    .font(writing(15.0))
                    .desired_rows(2)
                    .interactive(!sending)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                egui::ScrollArea::vertical().max_height(168.0).min_scrolled_height(0.0).show(ui, |ui| ui.add(edit));
                if entry.text != before && !sending {
                    entry.msg_id.clear();
                }
                let has_draft = !entry.text.trim().is_empty();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.set_min_height(32.0);
                    if !providers.is_empty() {
                        picked_choice = self.remote_model_menu(ui, mac_id, project_id, &providers, choice.as_ref());
                    } else {
                        ui.add(egui::Label::new(tag(&format!("No provider on {}", snap.mac.name))).truncate());
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let enabled = has_draft && !secret && !offline && !sending && choice.is_some();
                        let tip = if sending {
                            "Starting thread…"
                        } else if offline {
                            "Offline"
                        } else if choice.is_none() {
                            "No provider enabled on the other Mac"
                        } else if secret {
                            super::drafts::CHOOSE_FIRST
                        } else {
                            "Start thread"
                        };
                        let btn = icon_button(ui, icon::ARROW_UP, if sending { "Sending…" } else { "Send" }, true, enabled)
                            .on_hover_text(tip)
                            .on_disabled_hover_text(tip);
                        if btn.clicked() {
                            send_now = true;
                        }
                        if sending {
                            ui.label(RichText::new("Starting…").size(12.0).color(p().faint));
                        } else if ui.available_width() >= 90.0 {
                            keycap(ui, if enter_sends { "↵" } else { "⌘↵" });
                        }
                    });
                });
            });
        if let Some(new_choice) = picked_choice {
            self.remote_ui.new_choices.insert((mac_id.to_string(), project_id.to_string()), new_choice);
        }
        if send_now && !self.remote_held(&key) {
            self.submit_remote_new_thread(mac_id, project_id);
        }
    }

    /// Takes the cursor when a thread is opened, and when typing starts with nothing focused.
    fn focus_remote_composer(&mut self, ui: &Ui, edit_id: egui::Id) {
        let free = !self.terminal_focused() && ui.memory(|m| m.top_modal_layer().is_none());
        if free && (self.remote_ui.focus_composer || composer::typing(ui) && ui.memory(|m| m.focused().is_none())) {
            ui.memory_mut(|m| m.request_focus(edit_id));
            // The click that opened this view counts as a click outside the box and takes the cursor back, so ask again.
            if ui.input(|i| i.pointer.any_click()) {
                ui.ctx().request_repaint();
            } else {
                self.remote_ui.focus_composer = false;
            }
        }
    }

    fn remote_model_menu(
        &self,
        ui: &mut Ui,
        mac_id: &str,
        project_id: &str,
        providers: &[RemoteProvider],
        current: Option<&RemoteModelChoice>,
    ) -> Option<RemoteModelChoice> {
        let cur_prov = current
            .and_then(|c| providers.iter().find(|p| p.id == c.provider))
            .or_else(|| providers.first())?;
        let cur_model_id = current.map(|c| c.model.as_str()).unwrap_or(cur_prov.default_model.as_str());
        let cur_model_label = cur_prov
            .models
            .iter()
            .find(|m| m.id == cur_model_id)
            .map(|m| m.label.as_str())
            .unwrap_or(cur_model_id);
        let cur_effort = current.and_then(|c| c.effort.as_deref());
        let cur_effort_label = cur_effort
            .and_then(|e| cur_prov.efforts_for(cur_model_id).0.iter().find(|x| x.id == e).map(|x| x.label.as_str()))
            .or(cur_effort);
        let label = match cur_effort_label {
            Some(e) if !e.is_empty() => format!("{cur_model_label} · {e}"),
            _ => cur_model_label.to_string(),
        };
        let mut next: Option<RemoteModelChoice> = None;
        let btn = ui.add(
            egui::Button::new((
                provider_logo(parse_provider_id(&cur_prov.id), 13.0),
                RichText::new(label).font(medium(12.5)).color(p().text).atom_shrink(true),
                ico(icon::CARET_DOWN).size(11.0).color(p().faint),
            ))
            .fill(p().tint)
            .stroke(Stroke::NONE)
            .corner_radius(8)
            .min_size(egui::vec2(0.0, 28.0))
            .truncate(),
        );
        egui::Popup::menu(&btn)
            .id(egui::Id::new(("remote-model-menu", mac_id, project_id)))
            .show(|ui| {
                menu_list(ui);
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for prov in providers {
                        menu_heading(ui, &prov.label);
                        for model in &prov.models {
                            let selected = current.is_some_and(|c| c.provider == prov.id && c.model == model.id);
                            if model.hidden && !selected {
                                continue;
                            }
                            if menu_check(ui, &model.label, selected).clicked() {
                                let (efforts, default) = prov.efforts_for(&model.id);
                                let kept = current.filter(|_| prov.id == cur_prov.id).and_then(|c| c.effort.clone());
                                let effort = kept.filter(|e| efforts.iter().any(|x| &x.id == e)).or_else(|| default.cloned());
                                next = Some(RemoteModelChoice { provider: prov.id.clone(), model: model.id.clone(), effort });
                                ui.close();
                            }
                        }
                        let efforts = prov.efforts_for(cur_model_id).0;
                        if prov.id == cur_prov.id && !efforts.is_empty() {
                            ui.separator();
                            menu_heading(ui, "Effort");
                            for eff in efforts {
                                let selected = cur_effort == Some(eff.id.as_str());
                                if menu_check(ui, &eff.label, selected).clicked() {
                                    next = Some(RemoteModelChoice {
                                        provider: prov.id.clone(),
                                        model: cur_model_id.to_string(),
                                        effort: Some(eff.id.clone()),
                                    });
                                    ui.close();
                                }
                            }
                        }
                        ui.add_space(4.0);
                    }
                });
            });
        next
    }

    fn remote_thread_main(&mut self, ui: &mut Ui, snap: &MacSnapshot, mac_id: &str, thread_id: &str) {
        let listing_summary = self
            .remote_ui
            .parsed_listings
            .get(mac_id)
            .and_then(|(_, l)| l.threads.iter().find(|t| t.id == thread_id).cloned());
        let transcript = self
            .remote_ui
            .parsed_transcript
            .as_ref()
            .filter(|(m, t, _, _)| m == mac_id && t == thread_id)
            .map(|(_, _, _, tr)| tr.clone());
        let meta = transcript.as_ref().map(|t| t.summary.clone()).or(listing_summary);
        let offline = matches!(snap.state, MacState::Offline(_));
        let mac_name = snap.mac.name.clone();

        self.remote_header(ui, snap, meta.as_ref(), None);
        if let Some(tr) = &transcript {
            self.remote_find_bar(ui, tr);
        }
        let right = ui.available_rect_before_wrap().right();
        let fits = ui.available_width() >= details::CARD_NEEDS;
        let show_card = fits && self.remote_ui.overview_open;
        let overview = egui::Panel::right("remote-overview-card").frame(Frame::NONE).show_separator_line(false).resizable(false).exact_size(details::CARD_WIDTH);
        overview.show_collapsible(ui, &mut { show_card }, |ui| {
            Frame::new().outer_margin(Margin { left: 0, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
                self.remote_overview_content(ui, snap, transcript.as_deref(), meta.as_ref());
            });
        });
        let available = ui.available_rect_before_wrap();
        let covered = right - available.right();
        let active_question = transcript.as_ref().filter(|tr| tr.summary.status == Status::WaitingApproval).and_then(|tr| {
            tr.items
                .iter()
                .rev()
                .find(|i| i.waiting && i.is_question && matches!(i.item.kind, Kind::Approval { answer: None, .. }) && i.questions.is_some())
                .map(|i| (i.item.id.clone(), i.questions.clone().unwrap_or_default()))
        });
        let footer = egui::Panel::bottom("remote-footer").frame(Frame::NONE).show_separator_line(false).show(ui, |ui| {
            ui.set_max_height(available.height());
            column_beside(ui, covered, |ui| {
                ui.add_space(6.0);
                if offline {
                    self.remote_offline_card(ui, snap, Some(thread_id));
                    ui.add_space(8.0);
                }
                if snap.mac.level < Level::Send {
                    self.remote_level_bar(ui, snap);
                } else if let Some(tr) = &transcript {
                    if !tr.queue.is_empty() {
                        self.remote_queue_banner(ui, mac_id, thread_id, &tr.queue);
                        ui.add_space(6.0);
                    }
                    if snap.mac.level >= Level::Approve
                        && !offline
                        && let Some((qid, asked)) = active_question.clone()
                    {
                        self.remote_question_composer(ui, snap, mac_id, thread_id, tr, &qid, &asked);
                    } else {
                        self.remote_composer(ui, snap, mac_id, thread_id, tr, offline);
                    }
                } else if !offline {
                    self.remote_level_bar_loading(ui, snap);
                }
            });
        });
        if (footer.response.rect.bottom() - available.bottom()).abs() > 0.5 {
            ui.ctx().request_discard("remote footer height changed");
        }
        let salt = ("remote-transcript", mac_id, thread_id);
        thread::page_scroll(ui, salt, true, |ui| {
            column_beside(ui, covered, |ui| {
                ui.add_space(24.0);
                match &transcript {
                    None => {
                        let listed = self.remote_ui.parsed_listings.get(mac_id);
                        if !offline && listed.is_some_and(|(_, l)| !l.threads.iter().any(|t| t.id == thread_id)) {
                            ui.add_space(32.0);
                            empty_state(ui, icon::CHAT_CIRCLE_TEXT, "Thread unavailable", &format!("This thread is no longer on {mac_name}."), None);
                        } else if offline {
                            ui.add_space(32.0);
                            empty_state(ui, icon::WIFI_SLASH, "No cached transcript", &format!("No cached transcript from {mac_name} yet."), None);
                        } else {
                            thread::transcript_loading(ui, ui.id().with(("remote-transcript-loading", mac_id, thread_id)), false);
                        }
                    }
                    Some(tr) => {
                        self.remote_transcript_items(ui, snap, tr);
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
    }

    fn remote_level_bar_loading(&self, ui: &mut Ui, snap: &MacSnapshot) {
        let skeleton = Skeleton::new(ui, ui.id().with(("remote-composer-loading", &snap.mac.id)));
        remote_composer_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(ui.spacing().button_padding.y);
                skeleton.label(ui, ui.available_width() * 0.58, writing(15.0));
                let line = ui.fonts_mut(|f| f.row_height(&writing(15.0)));
                ui.add_space(line);
                ui.add_space(ui.spacing().button_padding.y);
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                skeleton.block(ui, 112.0, 26.0, 8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    icon_button(ui, icon::ARROW_UP, "Send", true, false);
                });
            });
        });
    }

    fn remote_queue_banner(&self, ui: &mut Ui, mac_id: &str, thread_id: &str, queue: &[String]) {
        let height = (ui.available_height() * 0.25).clamp(40.0, 140.0);
        egui::ScrollArea::vertical().id_salt(("remote-queue", mac_id, thread_id)).max_height(height).min_scrolled_height(0.0).show(ui, |ui| {
            for (idx, text) in queue.iter().enumerate() {
                ui.push_id(idx, |ui| {
                    ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        let width = (ui.available_width() - 24.0).min(460.0);
                        let bubble = Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                            ui.set_max_width(width);
                            let mut job = egui::text::LayoutJob::simple(text.chars().take(600).collect(), writing(14.0), p().muted, width);
                            job.wrap.max_rows = 3;
                            ui.add(egui::Label::new(job).halign(Align::LEFT));
                        });
                        composer::dashed_outline(ui, bubble.response.rect);
                    });
                });
            }
        });
    }

    fn remote_held(&mut self, key: &DraftKey) -> bool {
        self.remote_ui.drafts.get(key).is_some_and(|draft| self.desk.holds(&key.owner(), &draft.text, &HashMap::new()))
    }

    fn remote_composer(&mut self, ui: &mut Ui, snap: &MacSnapshot, mac_id: &str, thread_id: &str, tr: &RemoteTranscript, offline: bool) {
        let key = DraftKey::Thread(mac_id.to_string(), thread_id.to_string());
        let edit_id = egui::Id::new(("remote-draft", mac_id, thread_id));
        let (sending, error, last_steer) = {
            let d = self.remote_ui.drafts.get(&key);
            (d.is_some_and(|d| d.sending), d.and_then(|d| d.error.clone()), d.is_some_and(|d| d.last_steer))
        };
        let (stop_sending, stop_error) = {
            let s = self.remote_ui.stops.get(&(mac_id.to_string(), thread_id.to_string()));
            (s.is_some_and(|s| s.sending), s.and_then(|s| s.error.clone()))
        };
        if let Some(err) = error {
            let (dismiss, retry) = error_card(ui, &err, !offline && !sending);
            ui.add_space(8.0);
            if dismiss && let Some(d) = self.remote_ui.drafts.get_mut(&key) {
                d.error = None;
            }
            if retry && !self.remote_held(&key) {
                self.submit_remote_message(mac_id, thread_id, last_steer, true);
            }
        }
        if let Some(err) = stop_error {
            let dismiss = error_card(ui, &err, false).0;
            ui.add_space(8.0);
            if dismiss && let Some(s) = self.remote_ui.stops.get_mut(&(mac_id.to_string(), thread_id.to_string())) {
                s.error = None;
            }
        }
        let (enter_sends, steer_mid_turn) = {
            let st = self.core.lock();
            (st.settings.send_on_enter, st.settings.steer_mid_turn)
        };
        let busy = tr.summary.busy;
        let steer_first = busy && steer_mid_turn;
        let mut send_mode: Option<bool> = None;
        let mut stop_now = false;
        remote_composer_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.focus_remote_composer(ui, edit_id);
                let composing = composer::ime_composing_for(ui, edit_id);
                let focused = ui.memory(|m| m.has_focus(edit_id));
                if !offline && !sending && !composing && focused {
                    let triggered = ui.input_mut(|input| {
                        let mut hit = false;
                        input.events.retain(|event| {
                            let is_cmd = matches!(event, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if modifiers.command);
                            let is_plain = (busy || enter_sends) && matches!(event, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if *modifiers == egui::Modifiers::NONE);
                            if is_cmd || is_plain {
                                hit = true;
                                false
                            } else {
                                true
                            }
                        });
                        hit
                    });
                    if triggered {
                        send_mode = Some(steer_first);
                    }
                }
                let entry = self.remote_ui.drafts.entry(key.clone()).or_default();
                let before = entry.text.clone();
                let owner = key.owner();
                if before.is_empty() {
                    self.desk.forget(&owner);
                }
                let secret = !sending && self.desk.secret_row(ui, &owner, edit_id, &mut entry.text, &mut HashMap::new(), self.escape_text_edit);
                let edit = egui::TextEdit::multiline(&mut entry.text)
                    .id(edit_id)
                    .hint_text(RichText::new(format!("Message this agent on {}", snap.mac.name)).font(writing(15.0)).color(p().faint))
                    .font(writing(15.0))
                    .desired_rows(2)
                    .interactive(!sending)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                egui::ScrollArea::vertical().max_height(168.0).min_scrolled_height(0.0).show(ui, |ui| ui.add(edit));
                if entry.text != before && !sending {
                    entry.msg_id.clear();
                }
                let has_draft = !entry.text.trim().is_empty();
                let can_send = has_draft && !secret && !offline && !sending;
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.set_min_height(32.0);
                    let model_text = match tr.summary.effort_label.as_deref() {
                        Some(e) => format!("{} · {e}", tr.summary.model_label),
                        None => tr.summary.model_label.clone(),
                    };
                    Frame::new().fill(p().tint).corner_radius(8).inner_margin(Margin::symmetric(8, 5)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add(provider_logo(tr.summary.provider, 13.0));
                            ui.add(egui::Label::new(RichText::new(model_text).font(medium(12.5)).color(p().muted)).truncate());
                        });
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let send_key = if enter_sends { "↵" } else { "⌘↵" };
                        if busy {
                            let stopping = tr.summary.status == Status::Stopping || stop_sending;
                            let stop_label = if stopping { "Stopping…" } else { "Stop" };
                            let stop = icon_button(ui, icon::STOP, stop_label, false, !stopping && !offline)
                                .on_hover_text(stop_label)
                                .on_disabled_hover_text(if offline { "Offline" } else { stop_label });
                            self.hot.insert("remote-stop", stop.rect);
                            if stop.clicked() {
                                stop_now = true;
                            }
                            if steer_first {
                                let now = icon_button(ui, icon::LIGHTNING, "Send now", true, can_send)
                                    .on_hover_text("Send now: delivered after the agent's current step")
                                    .on_disabled_hover_text(if sending { "Sending…" } else if offline { "Offline" } else if secret { super::drafts::CHOOSE_FIRST } else { "Write a message to send" });
                                if now.clicked() {
                                    send_mode = Some(true);
                                }
                                if has_draft && icon_button(ui, icon::ARROW_UP, "Queue", false, can_send).on_hover_text("Queue for after this turn").clicked() {
                                    send_mode = Some(false);
                                }
                            } else {
                                let queue = icon_button(ui, icon::ARROW_UP, "Queue", true, can_send)
                                    .on_hover_text("Queue for after this turn")
                                    .on_disabled_hover_text(if sending { "Sending…" } else if offline { "Offline" } else if secret { super::drafts::CHOOSE_FIRST } else { "Write a message to queue" });
                                if queue.clicked() {
                                    send_mode = Some(false);
                                }
                                if has_draft && icon_button(ui, icon::LIGHTNING, "Send now", false, can_send).on_hover_text("Send now: delivered after the agent's current step").clicked() {
                                    send_mode = Some(true);
                                }
                            }
                            if sending {
                                ui.label(RichText::new("Sending…").size(12.0).color(p().faint));
                            } else if ui.available_width() >= 140.0 {
                                ui.label(RichText::new(if steer_first { "to send now" } else { "to queue" }).size(12.0).color(p().faint));
                                keycap(ui, if steer_first { send_key } else { "↵" });
                            }
                        } else {
                            let send = icon_button(ui, icon::ARROW_UP, if sending { "Sending…" } else { "Send" }, true, can_send)
                                .on_hover_text("Send")
                                .on_disabled_hover_text(if sending { "Sending…" } else if offline { "Offline" } else if secret { super::drafts::CHOOSE_FIRST } else { "Write a message to send" });
                            if send.clicked() {
                                send_mode = Some(false);
                            }
                            if sending {
                                ui.label(RichText::new("Sending…").size(12.0).color(p().faint));
                            } else if ui.available_width() >= 120.0 {
                                ui.label(RichText::new("to send").size(12.0).color(p().faint));
                                keycap(ui, send_key);
                            }
                        }
                    });
                });
            });
        if stop_now {
            self.submit_remote_stop(mac_id, thread_id);
        }
        if let Some(steer) = send_mode
            && !self.remote_held(&key)
        {
            self.submit_remote_message(mac_id, thread_id, steer, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_question_composer(
        &mut self,
        ui: &mut Ui,
        snap: &MacSnapshot,
        mac_id: &str,
        thread_id: &str,
        tr: &RemoteTranscript,
        item_id: &str,
        asked: &[Question],
    ) {
        if asked.is_empty() {
            return;
        }
        let terminal_focused = self.terminal_focused();
        let qkey = (mac_id.to_string(), thread_id.to_string(), item_id.to_string());
        let (step, last, sending, decided, error, mut chosen) = {
            let state = self.remote_ui.questions.entry(qkey.clone()).or_insert_with(|| RemoteQuestionState {
                answers: vec![Default::default(); asked.len()],
                ..Default::default()
            });
            if state.answers.len() != asked.len() {
                state.answers = vec![Default::default(); asked.len()];
                state.step = 0;
            }
            let step = state.step.min(asked.len() - 1);
            (step, step + 1 == asked.len(), state.sending, state.decided, state.error.clone(), state.answers.clone())
        };
        let q = &asked[step];
        let (stop_sending, _) = self.remote_ui.stops.get(&(mac_id.to_string(), thread_id.to_string())).map_or((false, false), |s| (s.sending, s.error.is_some()));

        let mut pick = None;
        let mut forward = false;
        let mut back = false;
        let mut skip = false;
        let mut stop_now = false;
        let mut dismiss_err = false;
        let ui_key = egui::Id::new(("remote-answers", mac_id, thread_id, item_id));
        let owner = format!("{mac_id}:{item_id}:{step}");
        let idle = !terminal_focused && ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none());
        if idle && !sending && !decided {
            const DIGITS: [Key; 9] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            ui.input_mut(|i| {
                pick = DIGITS.iter().take(q.options.len()).position(|digit| i.consume_key(egui::Modifiers::NONE, *digit));
                forward = i.consume_key(egui::Modifiers::NONE, Key::Enter);
            });
        }
        if let Some(err) = error {
            dismiss_err = error_card(ui, &err, false).0;
            ui.add_space(8.0);
        }
        Frame::new()
            .fill(p().raised)
            .shadow(lift())
            .corner_radius(14)
            .inner_margin(Margin::same(14))
            .outer_margin(Margin { bottom: 16, ..Default::default() })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    if asked.len() > 1 {
                        ui.label(tag(&format!("Question {} of {}", step + 1, asked.len())));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("Waiting on {}", snap.mac.name)).size(12.0).color(p().agent));
                    });
                });
                ui.add(egui::Label::new(RichText::new(&q.question).font(writing(15.0)).color(p().text)).wrap());
                if q.multi {
                    ui.label(RichText::new("Pick any that apply").size(12.0).color(p().faint));
                }
                let height = (ui.available_height() * 0.5).max(96.0);
                egui::ScrollArea::vertical().id_salt(("remote-options", item_id, step)).max_height(height).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (n, (label, note)) in q.options.iter().enumerate() {
                        let on = chosen[step].0.contains(label);
                        let bg = ui.painter().add(egui::Shape::Noop);
                        let row = Frame::new().inner_margin(Margin::symmetric(10, 9)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                if n < 9 {
                                    composer::digit_key(ui, n + 1, on);
                                }
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(egui::Label::new(RichText::new(label).font(medium(13.5)).color(p().text)).wrap().selectable(false));
                                    if !note.is_empty() {
                                        ui.add(egui::Label::new(RichText::new(note).size(12.5).color(p().muted)).wrap().selectable(false));
                                    }
                                });
                            });
                        });
                        let resp = ui.interact(row.response.rect, ui_key.with((step, n)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        let lit = ui.ctx().animate_bool_responsive(resp.id.with("lit"), on || resp.hovered() || resp.has_focus());
                        ui.painter().set(bg, egui::Shape::rect_filled(resp.rect, 8, p().wash.lerp_to_gamma(p().soft(), lit)));
                        if on {
                            ui.painter().rect_stroke(resp.rect, 8, Stroke::new(1.0, p().faint), egui::StrokeKind::Inside);
                        }
                        if resp.clicked() && !sending && !decided {
                            pick = Some(n);
                        }
                    }
                });
                if let Some((label, _)) = pick.and_then(|n| q.options.get(n)) {
                    let (picked, typed) = &mut chosen[step];
                    match (picked.contains(label), q.multi) {
                        (true, _) => picked.retain(|l| l != label),
                        (false, true) => picked.push(label.clone()),
                        (false, false) => {
                            *picked = vec![label.clone()];
                            typed.clear();
                        }
                    }
                }
                let (picked, typed) = &mut chosen[step];
                let secret = !sending && !decided
                    && self.desk.secret_row(ui, &owner, ui_key.with(("typed", step)), typed, &mut HashMap::new(), self.escape_text_edit);
                let field = ui.add(
                    text_field(egui::TextEdit::singleline(typed))
                        .id(ui_key.with(("typed", step)))
                        .hint_text("Or type your own answer")
                        .interactive(!sending && !decided)
                        .desired_width(f32::INFINITY),
                );
                if field.changed() && !q.multi && !typed.is_empty() {
                    picked.clear();
                }
                forward |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let ready = !secret && (!picked.is_empty() || !typed.trim().is_empty());
                ui.horizontal(|ui| {
                    ui.set_min_height(32.0);
                    let stopping = tr.summary.status == Status::Stopping || stop_sending;
                    let stop_label = if stopping { "Stopping…" } else { "Stop" };
                    let stop = icon_button(ui, icon::STOP, stop_label, false, !stopping).on_hover_text(stop_label);
                    if stop.clicked() {
                        stop_now = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let send_label = if sending || decided {
                            "Sending…"
                        } else if last {
                            "Send answer"
                        } else {
                            "Next"
                        };
                        let send = ui.add_enabled(ready && !sending && !decided, primary_button(send_label));
                        let send = if secret { send.on_disabled_hover_text(super::drafts::CHOOSE_FIRST) } else { send };
                        self.hot.insert("question-send", send.rect);
                        forward |= send.clicked();
                        skip = !sending && !decided && ui.button("Skip").on_hover_text("Tell the agent to decide").clicked();
                        back = step > 0 && !sending && !decided && ui.button("Back").clicked();
                    });
                });
            });
        forward = forward && !self.desk.holds(&owner, &chosen[step].1, &HashMap::new());
        let answered = |(picked, typed): &(Vec<String>, String)| !picked.is_empty() || !typed.trim().is_empty();
        let mut next_step = step;
        let mut send_answers: Option<Option<Vec<Vec<String>>>> = None;
        if skip {
            send_answers = Some(None);
        } else if back {
            next_step = step.saturating_sub(1);
        } else if forward && answered(&chosen[step]) {
            if !last {
                next_step = step + 1;
            } else if chosen.iter().all(answered) {
                let join = |(picked, typed): &(Vec<String>, String)| {
                    picked.iter().cloned().chain((!typed.trim().is_empty()).then(|| typed.trim().to_string())).collect::<Vec<_>>()
                };
                send_answers = Some(Some(chosen.iter().map(join).collect()));
            }
        }
        if let Some(st) = self.remote_ui.questions.get_mut(&qkey) {
            st.step = next_step;
            st.answers = chosen;
            if dismiss_err {
                st.error = None;
            }
        }
        if stop_now {
            self.submit_remote_stop(mac_id, thread_id);
        } else if let Some(payload) = send_answers {
            self.submit_remote_question(mac_id, thread_id, item_id, payload);
        }
    }

    fn remote_header(&mut self, ui: &mut Ui, snap: &MacSnapshot, meta: Option<&RemoteThreadSummary>, heading: Option<&str>) {
        let item_spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let bar = egui::Rect::from_min_size(ui.available_rect_before_wrap().min, egui::vec2(ui.available_width(), 52.0));
        let resp = ui.interact(bar, ui.id().with("remote-top-bar"), Sense::click_and_drag());
        window_drag(ui, &resp);
        let offline = matches!(snap.state, MacState::Offline(_));
        Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
            ui.set_height(52.0);
            ui.horizontal_centered(|ui| {
                ui.add_space(sidebar::under_toggle(ui));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if toggle_button(ui, icon::INFO, "Overview", "", self.remote_ui.overview_open).clicked() {
                        self.remote_ui.overview_open = !self.remote_ui.overview_open;
                    }
                    if self.details {
                        ui.add(egui::Label::new(tag("Details on")).truncate());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let waiting = meta.is_some_and(|m| m.status == Status::WaitingApproval);
                        let mac_width = if waiting { (ui.available_width() * 0.35).min(180.0) } else { 180.0 };
                        let mac_text = ui.painter().layout_no_wrap(snap.mac.name.clone(), medium(12.5), p().muted).size().x.min(mac_width);
                        let pill = if waiting { ui.painter().layout_no_wrap("Needs you".into(), medium(12.5), p().warn).size().x + 26.0 } else { 0.0 };
                        let title_width = (ui.available_width() - mac_text - pill - 60.0).max(0.0);
                        if let Some(h) = heading {
                            ui.add(egui::Label::new(RichText::new(h).font(medium(15.0)).color(p().text)).truncate());
                        } else if let Some(m) = meta {
                            let draw_t = to_draw_thread(m, None);
                            ui.scope(|ui| {
                                ui.set_max_width(title_width);
                                if let Some(c) = &draw_t.captain {
                                    sprites::sprite(ui, &c.sprite, 22.0, if m.busy { sprites::Pose::Working } else { sprites::Pose::Still });
                                } else {
                                    agent_mark(ui, &face(&draw_t), draw_t.provider, None);
                                }
                                ui.add(egui::Label::new(RichText::new(&draw_t.title).font(medium(15.0)).color(p().text)).truncate()).on_hover_text(&draw_t.title);
                            });
                        } else {
                            ui.label(RichText::new("Remote thread").font(medium(15.0)).color(p().text));
                        }
                        if waiting {
                            Frame::new().fill(p().warn.gamma_multiply(0.14)).corner_radius(8).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
                                ui.horizontal(|ui| ui.label(RichText::new("Needs you").font(medium(12.5)).color(p().warn)));
                            });
                        }
                        let (fill, ink) = if offline { (p().bad.gamma_multiply(0.13), p().danger) } else { (p().tint, p().muted) };
                        let chip = Frame::new().fill(fill).corner_radius(9).inner_margin(Margin::symmetric(10, 5)).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(ico(icon::LAPTOP).size(13.0).color(ink));
                                ui.scope(|ui| {
                                    ui.set_max_width(mac_width);
                                    ui.add(egui::Label::new(RichText::new(&snap.mac.name).font(medium(12.5)).color(ink)).truncate());
                                });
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
        let hide = self.tools_hidden && !self.details;
        let shown: Vec<&Item> = tr.items.iter().filter(|i| !(hide && i.item.kind == Kind::Tool && !i.failed)).map(|i| &i.item)
            .filter(|i| (self.details || i.kind != Kind::Thinking) && !thread::resume_notice(i)).collect();
        let (close, jump) = find.bar(ui, &shown, FIND_EDIT);
        if let Some(id) = jump {
            self.remote_ui.jump = Some((id, 0));
            ui.ctx().request_repaint();
        }
        if close {
            self.remote_ui.find = None;
            self.remote_ui.jump = None;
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
                        ui.label(RichText::new(format!("+{added}")).font(mono(12.5)).color(p().added()));
                        ui.label(RichText::new(format!("−{removed}")).font(mono(12.5)).color(p().removed()));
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
        let hide = self.tools_hidden && !self.details;
        let shown: Vec<&RemoteItem> = tr.items.iter().filter(|i| !(hide && i.item.kind == Kind::Tool && !i.failed))
            .filter(|i| (self.details || i.item.kind != Kind::Thinking) && !thread::resume_notice(&i.item)).collect();
        let view = ui.clip_rect();
        let margin = view.height() * 0.5;
        let heights_for = (ui.available_width().round() as u32, self.details, self.tools_open, self.tools_hidden, crate::theme::code_size(13.0).to_bits(), crate::theme::reading_key());
        if self.remote_ui.heights_for != heights_for {
            self.remote_ui.heights.clear();
            self.remote_ui.heights_for = heights_for;
        }
        let jump = self.remote_ui.jump.take();
        let find = self.remote_ui.find.as_ref().and_then(thread::Find::paint);
        let mut goal = None;
        let mut landed = false;
        let step = self.remote_ui.prompt_step.take();
        let mut prompt = None;
        let scroll_to = |ui: &mut Ui, top: f32| ui.scroll_to_rect(egui::Rect::from_min_size(egui::pos2(view.left(), top), egui::vec2(1.0, 1.0)), Some(Align::TOP));
        for run in shown.chunk_by(|l, r| l.item.kind == Kind::Tool && r.item.kind == Kind::Tool) {
            let first = run[0];
            let item = &first.item;
            checks::GoalSetup::observe(&mut goal, item);
            let top = ui.cursor().top();
            let target = jump.as_ref().is_some_and(|(id, _)| run.iter().any(|r| &r.item.id == id));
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
                if target {
                    scroll_to(ui, top);
                }
                ui.add_space(height);
                continue;
            }
            let backdrop = ui.painter().add(egui::Shape::Noop);
            // Its own child, so one row's spacing cannot leak into the next.
            ui.push_id(&item.id, |ui| match &item.kind {
                Kind::User => {
                    let width = thread::prompt_width(ui);
                    let galley = ui.painter().layout_job(composer::skill_layout(&item.text, &Default::default(), true, p().text, width));
                    let note = (first.attachment_count > 0).then(|| {
                        let noun = if first.attachment_count == 1 { "attachment" } else { "attachments" };
                        format!("{} {noun} on {mac_name}", first.attachment_count)
                    });
                    let note_width = note.as_ref().map_or(0.0, |note| ui.painter().layout_no_wrap(note.clone(), mono(11.0), p().faint).size().x);
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        thread::prompt_bubble().show(ui, |ui| {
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
                        let default_open = self.details || self.tools_open;
                        let is_open = self.tool_open_default(&key, default_open);
                        let caret = if is_open { icon::CARET_DOWN } else { icon::CARET_RIGHT };
                        let button = egui::Button::new((
                            ico(caret).color(p().muted),
                            RichText::new(thread::activity_summary(tr.summary.provider, &items_only)).font(medium(13.0)).color(p().muted).atom_shrink(true),
                        ))
                        .frame(false)
                        .truncate();
                        let clicked = ui.add(button).clicked();
                        self.toggle_tool_default(&key, default_open, clicked)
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
                    let offline = matches!(snap.state, MacState::Offline(_));
                    let waiting = tr.summary.status == Status::WaitingApproval && first.waiting && answer.is_none();
                    let akey = (snap.mac.id.clone(), tr.summary.id.clone(), item.id.clone());
                    let pending = self.remote_ui.approvals.get(&akey).cloned();
                    let decided = answer.or_else(|| pending.as_ref().and_then(|s| s.decided));
                    let sending = pending.as_ref().is_some_and(|s| s.sending);
                    let err = pending.as_ref().and_then(|s| s.error.clone());
                    let command_approval = first.waits_for_command_approval(tr.summary.status);
                    let frame = if command_approval { thread::approval_frame(true) } else if waiting { card(p().raised).shadow(lift()) } else { card(p().tint) };
                    let mut action: Option<bool> = None;
                    let mut dismiss_err = false;
                    let edit = thread::asked_edit(ui.ctx(), item);
                    frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = if command_approval { 8.0 } else { 10.0 };
                        let title = edit.as_ref().map(|edit| format!("{}?", edit.title()));
                        let heading = if let Some(title) = &title {
                            title.as_str()
                        } else if first.is_question {
                            "Question from the agent"
                        } else if item.text.is_empty() {
                            "Approval requested"
                        } else {
                            item.text.as_str()
                        };
                        ui.horizontal(|ui| {
                            let (mark, ink) = if command_approval { (icon::WARNING, p().warn) } else {
                                (if first.is_question { icon::QUESTION } else { icon::SHIELD_CHECK }, p().muted)
                            };
                            ui.label(ico(mark).color(ink));
                            let label = RichText::new(heading).color(p().text);
                            let label = if command_approval { label.font(medium(14.0)) } else { label };
                            ui.add(egui::Label::new(label).wrap());
                            if waiting && decided.is_none() && first.is_question {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(RichText::new(format!("Waiting on {mac_name}")).size(12.0).color(p().agent));
                                    let (r, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), Sense::hover());
                                    ui.painter().circle_filled(r.center(), 3.0, p().agent);
                                });
                            }
                        });
                        let (reason, command) = if edit.is_some() { (None, "") } else { thread::split_reason(&item.detail) };
                        if let Some(edit) = &edit {
                            thread::edit_reason(ui, edit);
                            thread::edit_lines(ui, &item.id, edit);
                        }
                        if let Some(reason) = reason {
                            ui.add_space(-6.0);
                            Frame::new().inner_margin(Margin { left: 23, ..Default::default() }).show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(reason).size(12.5).color(p().muted)).wrap());
                            });
                        }
                        if !command.is_empty() {
                            let fill = if waiting { p().code_bg } else { p().page };
                            let (radius, margin) = if command_approval { (8u8, Margin::symmetric(10, 8)) } else { (10u8, Margin::symmetric(14, 12)) };
                            Frame::new().fill(fill).corner_radius(radius).inner_margin(margin).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(egui::Label::new(RichText::new(command).font(code_mono(13.0)).color(p().text)).wrap());
                            });
                        }
                        if let Some(err) = err {
                            ui.horizontal(|ui| {
                                ui.label(ico(icon::WARNING_CIRCLE).size(14.0).color(p().bad));
                                ui.add(egui::Label::new(RichText::new(&err).size(12.5).color(p().bad)).wrap());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    dismiss_err = ui.small_button("Dismiss").clicked();
                                });
                            });
                        }
                        match decided {
                            Some(a) => {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    ui.label(ico(if a { icon::CHECK } else { icon::X }).color(p().muted));
                                    let label = if sending {
                                        if a { "Allowing…" } else { "Denying…" }
                                    } else if a {
                                        "Allowed"
                                    } else {
                                        "Denied"
                                    };
                                    ui.label(RichText::new(label).color(p().muted));
                                });
                            }
                            None if command_approval => {
                                if snap.mac.level >= Level::Approve {
                                    if offline {
                                        ui.add(egui::Label::new(RichText::new(format!("{mac_name} is offline. Reconnect to approve or deny.")).size(12.5).color(p().faint)).wrap());
                                    } else {
                                        ui.horizontal(|ui| {
                                            ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
                                                let keys = edit.as_ref().is_none_or(|edit| edit.more == 0);
                                                let allow = ui.add_enabled(!sending, primary_button(&format!("Allow on {mac_name}{}", if keys { "   ⌘↵" } else { "" })).wrap());
                                                self.hot.insert("allow", allow.rect);
                                                if allow.clicked() {
                                                    action = Some(true);
                                                }
                                                let deny = ui.add_enabled(!sending, secondary_button("Deny   esc"));
                                                if deny.clicked() {
                                                    action = Some(false);
                                                }
                                                if !sending && ui.clip_rect().contains_rect(allow.rect.union(deny.rect)) {
                                                    let frame = ui.ctx().cumulative_frame_nr();
                                                    let id = egui::Id::new(("remote-approval", &snap.mac.id, &tr.summary.id, &item.id));
                                                    ui.data_mut(|d| d.insert_temp(id, (frame, keys)));
                                                }
                                            });
                                        });
                                    }
                                } else {
                                    ui.add(egui::Label::new(RichText::new(approval_level_line(&mac_name, snap.mac.level)).size(12.5).color(p().faint)).wrap());
                                }
                            }
                            None if waiting && first.is_question && snap.mac.level < Level::Approve => {
                                ui.add(egui::Label::new(RichText::new(approval_level_line(&mac_name, snap.mac.level)).size(12.5).color(p().faint)).wrap());
                            }
                            None => {}
                        }
                    });
                    if dismiss_err && let Some(st) = self.remote_ui.approvals.get_mut(&akey) {
                        st.error = None;
                    }
                    if let Some(allow) = action {
                        self.submit_remote_approval(&snap.mac.id, &tr.summary.id, &item.id, allow);
                    }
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
                Kind::Opinion { by, state } => {
                    let opinion = item.opinion();
                    let running = *state == Reviewed::Running;
                    let check = super::opinion::PlanCheck { by: *by, state: Some(*state), running, opinion: &opinion, reviewers: &[], act: false };
                    super::opinion::show(ui, ui.make_persistent_id(("remote-plan", &item.id)), check);
                }
                Kind::Check { .. } => {
                    if let Some(row) = &first.check {
                        self.check_row(ui, "rcheck", &item.id, row);
                    }
                }
                Kind::Notice if item.peer.is_some() => {
                    let Some(peer) = &item.peer else { return };
                    let now = self.remote_ui.parsed_listings.get(&snap.mac.id)
                        .and_then(|(_, listing)| listing.threads.iter().find(|t| t.id == peer.thread))
                        .map(|t| peers::Now { title: t.title.clone(), word: remote_word(t), ink: remote_status_color(t), provider: t.provider });
                    let key = format!("rpeer:{}", item.id);
                    let open = self.tool_open_default(&key, false);
                    let pressed = peers::row(ui, &item.id, peer, p().muted, open, now);
                    self.toggle_tool_default(&key, false, pressed.toggle);
                    if pressed.open {
                        self.open_remote_thread(snap.mac.id.clone(), peer.thread.clone());
                    }
                }
                Kind::Notice if checks::goal_row(ui, &item.text, goal) => {}
                Kind::Notice if crate::state::compacted_notice(&item.text) => super::thread::compacted_row(ui, &item.text, p().muted),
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
            let matched = find.as_ref().and_then(|find| find.mark(ui, backdrop, run.iter().map(|i| &i.item)));
            if target {
                let y = matched.map_or(top, |rect| rect.top());
                landed = (y - view.top()).abs() <= 2.0;
                scroll_to(ui, y);
            }
            self.remote_ui.heights.insert(item.id.clone(), height);
        }
        if let Some(top) = prompt {
            scroll_to(ui, top);
        } else if let Some((id, frames)) = jump && !landed && frames < 12 {
            self.remote_ui.jump = Some((id, frames + 1));
            ui.ctx().request_repaint();
        }
    }

    fn remote_tool_row(&mut self, ui: &mut Ui, provider: Provider, tool: &RemoteItem) {
        let item = &tool.item;
        let key = format!("rtool:{}", item.id);
        let default_open = self.details || self.tools_open;
        let is_open = self.tool_open_default(&key, default_open);
        let color = if tool.failed || item.failed(provider) {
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
        let button = if is_open { button.wrap() } else { button.truncate() };
        let resp = ui.add(match item.slow_secs() {
            Some(secs) => {
                ui.ctx().request_repaint_after(Duration::from_secs(1));
                thread::running_time(ui, button, thread::elapsed(secs), is_open)
            }
            None => button,
        });
        if !is_open && item.slow_secs().is_some() {
            thread::live_output(ui, item);
        }
        self.toggle_tool_default(&key, default_open, resp.clicked());
        resp.context_menu(|ui| {
            menu_list(ui);
            if menu_item(ui, icon::COPY, "Copy tool call", "", p().text).clicked() {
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
    use crate::remote::DesktopActionError;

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
    fn command_enter_is_left_for_the_other_macs_composer() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let ctx = egui::Context::default();
        let left = |app: &mut App| {
            let modifiers = egui::Modifiers::COMMAND;
            let key = egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers };
            let mut left = false;
            let _ = ctx.run_ui(egui::RawInput { events: vec![key], modifiers, ..Default::default() }, |ui| {
                app.shortcuts(ui);
                left = ui.input_mut(|i| i.consume_key(modifiers, Key::Enter));
            });
            left
        };
        assert!(!left(&mut app));
        app.open_remote_thread("mac-1".into(), "t1".into());
        assert!(left(&mut app));
    }

    #[test]
    fn remote_thread_hides_local_only_palette_actions() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        app.open_remote_thread("mac-1".into(), "t1".into());
        let shown = app.palette_labels_for_test();
        for hidden in ["Add file to draft", "Add symbol to draft", "Find in files…", "Toggle Changes and checkpoints", "Open Code editor", "Open Code workspace (expanded)", "Toggle Terminal"] {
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
        let providers: Vec<Value> = (0..(MAX_REMOTE_PROVIDERS + 5))
            .map(|i| {
                let models: Vec<Value> = (0..(MAX_REMOTE_MODELS + 5)).map(|m| serde_json::json!({"id": format!("m{m}"), "label": format!("M{m}")})).collect();
                let efforts: Vec<Value> = (0..(MAX_REMOTE_EFFORTS + 5)).map(|e| serde_json::json!({"id": format!("e{e}"), "label": format!("E{e}")})).collect();
                serde_json::json!({"id": format!("p{i}"), "label": format!("P{i}"), "models": models, "efforts": efforts})
            })
            .collect();
        let parsed = parse_listing(&serde_json::json!({"projects": projects, "threads": threads, "providers": providers}));
        assert_eq!(parsed.projects.len(), MAX_REMOTE_PROJECTS);
        assert_eq!(parsed.threads.len(), MAX_REMOTE_THREADS);
        assert_eq!(parsed.providers.len(), MAX_REMOTE_PROVIDERS);
        assert_eq!(parsed.providers[0].models.len(), MAX_REMOTE_MODELS);
        assert_eq!(parsed.providers[0].efforts.len(), MAX_REMOTE_EFFORTS);
    }

    #[test]
    fn remote_transcript_caps_queue_and_questions() {
        let queue: Vec<Value> = (0..(MAX_REMOTE_QUEUE + 10)).map(|i| serde_json::json!(format!("q{i}"))).collect();
        let options: Vec<Value> = (0..(MAX_REMOTE_OPTIONS + 5)).map(|i| serde_json::json!([format!("opt{i}"), "note"])).collect();
        let questions: Vec<Value> = (0..(MAX_REMOTE_QUESTIONS + 4))
            .map(|i| serde_json::json!({"id": format!("q{i}"), "question": format!("Ask {i}?"), "options": options, "multi": false}))
            .collect();
        let tr = parse_transcript(
            1,
            &serde_json::json!({
                "thread": {"id": "t1", "status": "WaitingApproval", "queue": queue},
                "items": [
                    {"id": "q-open", "kind": "approval", "question": true, "waiting": true, "questions": questions},
                    {"id": "q-closed", "kind": "approval", "question": true, "waiting": false, "answer": false, "questions": questions},
                    {"id": "command", "kind": "approval", "waiting": true},
                    {"id": "answered", "kind": "approval", "waiting": true, "answer": true}
                ]
            }),
        )
        .unwrap();
        assert_eq!(tr.queue.len(), MAX_REMOTE_QUEUE);
        let parsed_q = tr.items[0].questions.as_ref().unwrap();
        assert_eq!(parsed_q.len(), MAX_REMOTE_QUESTIONS);
        assert_eq!(parsed_q[0].options.len(), MAX_REMOTE_OPTIONS);
        assert!(tr.items[1].questions.is_none());
        assert!(!tr.items[0].waits_for_command_approval(tr.summary.status));
        assert!(tr.items[2].waits_for_command_approval(tr.summary.status));
        assert!(!tr.items[2].waits_for_command_approval(Status::Idle));
        assert!(!tr.items[3].waits_for_command_approval(tr.summary.status));
    }

    #[test]
    fn action_results_go_only_to_their_own_thread_and_never_double_send() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        let project = core.open_project(&dir.0.to_string_lossy());
        let local_id = core.new_thread(&project, Provider::Claude, "default", None);
        let mut app = App::new(core, lock, Default::default());

        let key_a = DraftKey::Thread("mac-a".into(), "t1".into());
        let key_b = DraftKey::Thread("mac-b".into(), "t2".into());
        app.remote_ui.drafts.insert(key_a.clone(), RemoteDraft { text: "from a".into(), msg_id: "id-a".into(), sending: true, error: None, last_steer: false });
        app.remote_ui.drafts.insert(key_b.clone(), RemoteDraft { text: "from b".into(), msg_id: "id-b".into(), sending: false, error: None, last_steer: false });
        app.open_remote_thread("mac-b".into(), "t2".into());

        // Failure on mac-a/t1 keeps its text and msg_id and does not affect mac-b/t2.
        app.apply_remote_action_result(DesktopActionResult {
            mac_id: "mac-a".into(),
            thread_id: Some("t1".into()),
            msg_id: Some("id-a".into()),
            kind: DesktopActionKind::SendMessage,
            outcome: Err(DesktopActionError { status: 502, message: "offline".into() }),
        });
        assert_eq!(app.remote_ui.drafts[&key_a].text, "from a");
        assert_eq!(app.remote_ui.drafts[&key_a].msg_id, "id-a");
        assert_eq!(app.remote_ui.drafts[&key_a].error.as_deref(), Some("offline"));
        assert!(!app.remote_ui.drafts[&key_a].sending);
        assert_eq!(app.remote_ui.drafts[&key_b].text, "from b");
        assert!(app.remote_ui.drafts[&key_b].error.is_none());

        // Success on mac-a/t1 with stale msg_id must not wipe newer draft text.
        app.remote_ui.drafts.get_mut(&key_a).unwrap().msg_id = "id-a-new".into();
        app.apply_remote_action_result(DesktopActionResult {
            mac_id: "mac-a".into(),
            thread_id: Some("t1".into()),
            msg_id: Some("id-a".into()),
            kind: DesktopActionKind::SendMessage,
            outcome: Ok(None),
        });
        assert_eq!(app.remote_ui.drafts[&key_a].text, "from a");

        // Matching msg_id clears mac-a/t1 without touching mac-b/t2.
        app.apply_remote_action_result(DesktopActionResult {
            mac_id: "mac-a".into(),
            thread_id: Some("t1".into()),
            msg_id: Some("id-a-new".into()),
            kind: DesktopActionKind::SendMessage,
            outcome: Ok(None),
        });
        assert!(app.remote_ui.drafts[&key_a].text.is_empty());
        assert!(app.remote_ui.drafts[&key_a].msg_id.is_empty());
        assert_eq!(app.remote_ui.drafts[&key_b].text, "from b");

        // NewThread finishing while viewing another thread clears draft without switching views.
        let new_key = DraftKey::NewThread("mac-a".into(), "p1".into());
        app.remote_ui.drafts.insert(new_key.clone(), RemoteDraft { text: "make feature".into(), msg_id: "n-1".into(), sending: true, error: None, last_steer: false });
        app.apply_remote_action_result(DesktopActionResult {
            mac_id: "mac-a".into(),
            thread_id: None,
            msg_id: Some("n-1".into()),
            kind: DesktopActionKind::NewThread { project_id: "p1".into() },
            outcome: Ok(Some("t-new".into())),
        });
        assert!(app.remote_ui.drafts[&new_key].text.is_empty());
        assert_eq!(app.remote_ui.selected_thread(), Some(("mac-b", "t2")));

        // NewThread finishing while still on that NewThread view opens the created thread.
        app.open_remote_new_thread("mac-a".into(), "p1".into());
        app.remote_ui.drafts.insert(new_key.clone(), RemoteDraft { text: "another".into(), msg_id: "n-2".into(), sending: true, error: None, last_steer: false });
        app.apply_remote_action_result(DesktopActionResult {
            mac_id: "mac-a".into(),
            thread_id: None,
            msg_id: Some("n-2".into()),
            kind: DesktopActionKind::NewThread { project_id: "p1".into() },
            outcome: Ok(Some("t-new-2".into())),
        });
        assert_eq!(app.remote_ui.selected_thread(), Some(("mac-a", "t-new-2")));

        // 409 on approval item-1 clears its decided state and never touches item-2.
        let a1 = ("mac-a".into(), "t1".into(), "item-1".into());
        let a2 = ("mac-a".into(), "t1".into(), "item-2".into());
        app.remote_ui.approvals.insert(a1.clone(), RemoteApprovalState { sending: true, error: None, decided: Some(true) });
        app.remote_ui.approvals.insert(a2.clone(), RemoteApprovalState { sending: false, error: None, decided: None });
        app.apply_remote_action_result(DesktopActionResult {
            mac_id: "mac-a".into(),
            thread_id: Some("t1".into()),
            msg_id: None,
            kind: DesktopActionKind::AnswerApproval { item_id: "item-1".into() },
            outcome: Err(DesktopActionError { status: 409, message: "already answered".into() }),
        });
        assert_eq!(app.remote_ui.approvals[&a1].decided, None);
        assert_eq!(app.remote_ui.approvals[&a1].error.as_deref(), Some("already answered"));
        assert!(app.remote_ui.approvals[&a2].error.is_none());

        // Local thread is completely untouched.
        assert_eq!(app.core.lock().thread(&local_id).unwrap().items.len(), 0);
    }

    #[test]
    fn remote_text_validation_and_level_copy() {
        assert!(validate_remote_text("", "Studio").is_err());
        assert!(validate_remote_text("   ", "Studio").is_err());
        assert!(validate_remote_text("/leo:status", "Studio").is_err());
        assert!(validate_remote_text(&"a".repeat(MAX_MESSAGE_BYTES + 1), "Studio").is_err());
        assert_eq!(validate_remote_text("  hello  ", "Studio").unwrap(), "hello");
        let look = level_notice_line("Studio", Level::Look);
        assert!(look.contains("Studio") && look.contains("Look only") && look.contains("Settings → Environments"));
        let send = approval_level_line("Studio", Level::Send);
        assert!(send.contains("Studio") && send.contains("Send work") && send.contains("Settings → Environments"));
    }

    #[test]
    fn ui_submission_blocks_double_clicks_and_respects_level() {
        let dir = crate::core::tests::TestDir::new();
        let store = crate::store::Store::open(dir.0.clone());
        let lock = store.lock().unwrap();
        let core = Core::new(store, || {});
        assert!(core.remote.set(crate::remote::Remote::load_for_test(&core)).is_ok());
        let remote = core.remote.get().unwrap();
        let look_id = crate::remote::envs_add_mac_for_test(remote, &core, "leo-look", "Look Mac", Level::Look, "k1");
        let send_id = crate::remote::envs_add_mac_for_test(remote, &core, "leo-send", "Send Mac", Level::Send, "k2");
        let appr_id = crate::remote::envs_add_mac_for_test(remote, &core, "leo-appr", "Approve Mac", Level::Approve, "k3");
        crate::remote::envs_set_status_for_test(remote, &look_id, MacState::Online);
        crate::remote::envs_set_status_for_test(remote, &send_id, MacState::Online);
        crate::remote::envs_set_status_for_test(remote, &appr_id, MacState::Online);
        let mut app = App::new(core, lock, Default::default());

        let look_key = DraftKey::Thread(look_id.clone(), "t1".into());
        app.remote_ui.drafts.insert(look_key.clone(), RemoteDraft { text: "hi".into(), ..Default::default() });
        app.submit_remote_message(&look_id, "t1", false, false);
        assert!(app.remote_ui.in_flight.is_empty());
        assert_eq!(app.remote_ui.drafts[&look_key].text, "hi");
        assert!(app.remote_ui.drafts[&look_key].error.as_deref().unwrap().contains("Look only"));

        app.submit_remote_approval(&send_id, "t1", "req-1", true);
        assert!(app.remote_ui.in_flight.is_empty());
        assert!(app.remote_ui.approvals[&(send_id.clone(), "t1".into(), "req-1".into())].error.as_deref().unwrap().contains("Send work"));

        // Retry with an existing draft keeps its msg_id; in-flight sending blocks a second submit.
        let appr_key = DraftKey::Thread(appr_id.clone(), "t1".into());
        app.remote_ui.drafts.insert(appr_key.clone(), RemoteDraft { text: "keep id".into(), msg_id: "fixed-id".into(), sending: false, error: Some("prev".into()), last_steer: true });
        app.submit_remote_message(&appr_id, "t1", false, true);
        assert_eq!(app.remote_ui.drafts[&appr_key].msg_id, "fixed-id");
        assert!(app.remote_ui.drafts[&appr_key].last_steer);
        assert_eq!(app.remote_ui.in_flight.len(), 1);
        app.submit_remote_message(&appr_id, "t1", false, true);
        assert_eq!(app.remote_ui.in_flight.len(), 1);

        // Already-decided approval blocks a second click.
        app.remote_ui.approvals.insert((appr_id.clone(), "t1".into(), "req-1".into()), RemoteApprovalState { sending: false, error: None, decided: Some(true) });
        app.submit_remote_approval(&appr_id, "t1", "req-1", false);
        assert_eq!(app.remote_ui.in_flight.len(), 1);

        let core = app.core.clone();
        core.remote.get().unwrap().remove_linked_mac(&core, &appr_id).unwrap();
        app.on_remote_mac_removed(&appr_id);
        app.apply_remote_action_result(DesktopActionResult {
            mac_id: appr_id.clone(),
            thread_id: Some("t1".into()),
            msg_id: None,
            kind: DesktopActionKind::Stop,
            outcome: Ok(None),
        });
        assert!(app.remote_ui.stops.is_empty());
    }
}

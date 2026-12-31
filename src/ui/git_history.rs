use super::*;
use crate::git::FileChange;
use crate::git::Pull;
use crate::git_log::{self, Commit, Detail, Graph, Line, Log, PAGE, RefKind, Row, Status, Trouble, View};
use egui::collapsing_header::CollapsingState;

const READ_EVERY: Duration = Duration::from_secs(3);
const PULLS_EVERY: Duration = Duration::from_secs(60);
const TALL: f32 = 56.0;
const WIDE: f32 = 44.0;
const WIDE_FROM: f32 = 720.0;
const LANE: f32 = 15.0;
const NODE: f32 = 4.5;
const AUTHOR: f32 = 160.0;
const WHEN: f32 = 92.0;
const HASH: f32 = 72.0;
const LISTED: usize = 6;
const CARD_FILE_HEIGHT: f32 = 26.0;
const DIFF_FILE_HEIGHT: f32 = 28.0;
const TOOLBAR_HEIGHT: f32 = 36.0;
const BODY_PAD: Margin = Margin { left: 8, right: 8, top: 0, bottom: 0 };
const HEADER_PAD: Margin = Margin { left: 16, right: 16, top: 0, bottom: 0 };

type Read = (Result<Arc<Graph>, Trouble>, usize);
type PullsJob = (String, Job<Result<Vec<Pull>, String>>);
/// Author picture links by the name git records.
type Names = Arc<HashMap<String, String>>;
const FACES_EVERY: Duration = Duration::from_secs(3600);
type Faces = (Instant, Option<Job<Vec<(String, String)>>>);
/// A view and what it was drawn for: the graph, and whether it is default-branch only, folded and has uncommitted files.
type Drawn = (Arc<Graph>, (bool, bool, bool), View);

#[derive(Default)]
pub(super) struct GitHistory {
    dir: Option<String>,
    pages: usize,
    graph: Option<Arc<Graph>>,
    trouble: Option<Trouble>,
    dirty: usize,
    job: Option<Job<Read>>,
    read_at: Option<Instant>,
    pulls: HashMap<String, (Instant, Arc<Vec<Pull>>)>,
    pulls_job: Option<PullsJob>,
    faces: HashMap<String, Faces>,
    only_default: bool,
    fold: bool,
    query: String,
    hits: Option<(String, Arc<Graph>, Vec<bool>)>,
    view: Option<Drawn>,
    open: Option<String>,
    opened_at: Option<Instant>,
    closing: Option<String>,
    details: HashMap<String, Result<Detail, String>>,
    detail_job: Option<(String, Job<Result<Detail, String>>)>,
    diff: Option<String>,
    /// The file whose changes the commit view shows; the first when unset.
    diff_file: Option<String>,
    /// The row to give keyboard focus once it is drawn; the uncommitted row is an empty hash.
    focus: Option<String>,
    by_mouse: bool,
    traced: Option<usize>,
}

enum Act {
    Changes,
    Ask(String),
    Copied,
    Thread(String, String),
    Pull(String),
}

struct Made {
    project: String,
    id: String,
    title: String,
}

struct Chip {
    glyph: &'static str,
    text: String,
    color: Color32,
    border: Color32,
    filled: bool,
    tip: String,
}

fn tone(status: Status) -> Color32 {
    match status {
        Status::Main => p().muted,
        Status::Merged => p().merged,
        Status::Open => p().good,
        Status::Unpushed => p().warn,
        Status::Other => p().faint,
    }
}

/// Each state has its own shape, so the graph reads without color. Merges are hollow.
fn node(painter: &egui::Painter, status: Status, merge: bool, at: egui::Pos2, size: f32, alpha: f32, ground: Color32) {
    let color = tone(status).gamma_multiply(alpha);
    let (fill, stroke, r) = if merge { (ground, Stroke::new(2.0, color), size + 0.5) } else { (color, Stroke::NONE, size) };
    let polygon = |points: &[(f32, f32)]| {
        let points = points.iter().map(|&(x, y)| at + egui::vec2(x, y) * r).collect();
        egui::Shape::convex_polygon(points, fill, stroke)
    };
    match status {
        Status::Main => drop(painter.circle(at, r, fill, stroke)),
        Status::Merged => drop(painter.add(polygon(&[(0.0, -1.25), (1.25, 0.0), (0.0, 1.25), (-1.25, 0.0)]))),
        Status::Open => drop(painter.rect(egui::Rect::from_center_size(at, egui::Vec2::splat(r * 1.9)), 2, fill, stroke, egui::StrokeKind::Middle)),
        Status::Unpushed => drop(painter.add(polygon(&[(0.0, -1.3), (1.25, 0.9), (-1.25, 0.9)]))),
        Status::Other => {
            painter.circle(at, r, ground, Stroke::new(1.5, color));
            if !merge {
                painter.circle_filled(at, r * 0.4, color);
            }
        }
    }
}

struct Canvas<'a> {
    graph: &'a Graph,
    view: &'a View,
    left: f32,
    step: f32,
    width: f32,
    ground: Color32,
    traced: Option<usize>,
    dim: f32,
}

impl Canvas<'_> {
    fn x(&self, lane: usize) -> f32 {
        self.left + 10.0 + lane as f32 * self.step
    }

    fn stroke(&self, line: &Line) -> Stroke {
        let source = self.view.commits[line.source];
        let (color, group) = match source {
            None => (p().warn, None),
            Some(i) if line.side && self.graph.infos[i].status == Status::Main => (p().merged, Some(i)),
            Some(i) => (tone(self.graph.infos[i].status), self.graph.infos[i].group),
        };
        Stroke::new(if self.step < 6.0 { 1.25 } else { 2.0 }, color.gamma_multiply(self.alpha(group)))
    }

    fn alpha(&self, group: Option<usize>) -> f32 {
        if self.traced.is_none() || group == self.traced { 1.0 } else { 1.0 - 0.75 * self.dim }
    }

    fn line(&self, painter: &egui::Painter, line: &Line, top: f32, bottom: f32) {
        let (from, to) = (self.x(line.from), self.x(line.to));
        let (height, stroke) = (bottom - top, self.stroke(line));
        let points = if from == to {
            vec![egui::pos2(from, top), egui::pos2(to, bottom)]
        } else {
            let points = [egui::pos2(from, top), egui::pos2(from, top + height * 0.6), egui::pos2(to, top + height * 0.4), egui::pos2(to, bottom)];
            if !line.dashed {
                painter.add(egui::epaint::CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, stroke));
                return;
            }
            egui::epaint::CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, stroke).flatten(Some(0.2))
        };
        if line.dashed {
            let period = height / (height / 7.0).round().max(1.0);
            painter.extend(egui::Shape::dashed_line(&points, stroke, period * 0.57, period * 0.43));
        } else {
            painter.line_segment([points[0], points[1]], stroke);
        }
    }

    fn row(&self, painter: &egui::Painter, r: usize, rect: egui::Rect) {
        let row: &Row = &self.view.rows[r];
        let middle = rect.center().y;
        row.above.iter().for_each(|l| self.line(painter, l, rect.top(), middle));
        row.below.iter().for_each(|l| self.line(painter, l, middle, rect.bottom()));
        let at = egui::pos2(self.x(row.lane), middle);
        let size = NODE.min(self.step * 0.6).max(2.5);
        let Some(i) = self.view.commits[r] else {
            painter.circle_filled(at, size, self.ground);
            let ring: Vec<egui::Pos2> = (0..=24).map(|k| at + egui::Vec2::angled(k as f32 * std::f32::consts::TAU / 24.0) * (size + 0.5)).collect();
            painter.extend(egui::Shape::dashed_line(&ring, Stroke::new(1.75, p().warn), 2.6, 2.0));
            return;
        };
        let info = &self.graph.infos[i];
        let own = if info.status == Status::Main { Some(i) } else { info.group };
        node(painter, info.status, self.graph.commits()[i].parents.len() > 1, at, size, self.alpha(own), self.ground);
    }

    fn rails(&self, painter: &egui::Painter, r: usize, rect: egui::Rect) {
        for line in self.view.rows[r].rails() {
            self.line(painter, &Line { from: line.to, ..*line }, rect.top(), rect.bottom());
        }
    }
}

fn listed(names: &[String]) -> String {
    match names {
        [] => "no branch".into(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

/// What git and gh say about where a commit is.
fn state_text(graph: &Graph, i: usize) -> String {
    let (info, commits, refs) = (&graph.infos[i], graph.commits(), &graph.log.refs);
    let main = refs.default.as_ref().map_or("", |d| d.name.as_str());
    let pull = info.pull.map(|k| &graph.pulls[k]);
    let branches = listed(&info.branches);
    let shallow = !refs.shallow.is_empty();
    let place = match (info.status, info.number) {
        (Status::Main, number) if commits[i].parents.len() > 1 => {
            let hashes: Vec<String> = commits[i].parents[1..].iter().map(|p| p.chars().take(7).collect()).collect();
            let branches = if info.branches.is_empty() { listed(&hashes) } else { branches };
            format!("Merged {branches} into {main}{}.", number.map_or(String::new(), |n| format!(" through #{n}")))
        }
        (Status::Main, Some(n)) => format!("Landed on {main} through #{n}."),
        (Status::Main, None) if commits[i].cut => format!("On {main}, where this shallow clone ends."),
        (Status::Main, None) => format!("Committed on {main}."),
        (Status::Merged, number) => match (info.via, pull, number) {
            (Some(_), _, Some(n)) if info.branches.is_empty() => format!("In {main} through #{n}."),
            (Some(_), _, Some(n)) => format!("In {main} through #{n} from {branches}."),
            (Some(m), _, None) if info.branches.is_empty() => format!("In {main} through merge {}.", commits[m].short),
            (Some(m), _, None) => format!("In {main} through merge {} of {branches}.", commits[m].short),
            (None, Some(pull), _) => {
                let landed = pull.merge.as_ref().and_then(|hash| graph.index.get(hash)).map(|&m| &commits[m]);
                match landed {
                    Some(m) if m.parents.len() == 1 => {
                        // A rebase also lands as one new commit, but keeps the subject of the commit it copied.
                        let head = graph.index.get(&pull.head).map(|&h| &commits[h].subject);
                        let how = if head == Some(&m.subject) { "squash or rebase merged" } else { "squash merged" };
                        format!("Pull request #{} was {how} into {} as {}, so this commit itself is not there.", pull.number, pull.base, m.short)
                    }
                    Some(m) => format!("Pull request #{} was merged into {} as {}.", pull.number, pull.base, m.short),
                    None if graph.log.more || shallow => format!("Pull request #{} was merged into {}.", pull.number, pull.base),
                    None => format!("Pull request #{} is merged into {} on GitHub. That merge has not been fetched here.", pull.number, pull.base),
                }
            }
            _ => String::new(),
        },
        (Status::Open, _) => {
            let (kind, number, base) = pull.map_or(("", 0, ""), |p| (if p.draft { "draft " } else { "open " }, p.number, p.base.as_str()));
            format!("In {kind}pull request #{number} for {base}, not merged yet.")
        }
        (Status::Unpushed, _) => format!("On {branches}, not on any remote."),
        (Status::Other, _) if main.is_empty() => format!("On {branches}."),
        (Status::Other, _) if shallow => format!("On {branches}, not in the part of {main} this shallow clone has."),
        (Status::Other, _) => format!("On {branches}, not in {main}."),
    };
    let closed = pull.filter(|p| p.state == "CLOSED").map(|p| format!(" Pull request #{} was closed without merging.", p.number));
    let landed = info.status == Status::Main || info.via.is_some();
    let released = match &info.released {
        Some(tag) => format!(" Released in {tag}."),
        None if landed && refs.tagged() && !shallow => " Not released yet.".into(),
        None => String::new(),
    };
    format!("{place}{}{released}", closed.unwrap_or_default())
}

fn chips_of(graph: &Graph, i: usize) -> Vec<Chip> {
    let (info, commit, refs) = (&graph.infos[i], &graph.commits()[i], &graph.log.refs);
    let here = graph.refs_at.get(&i).map_or(&[][..], Vec::as_slice);
    let mut chips = vec![];
    let checked_out = refs.head.as_ref() == Some(&commit.hash);
    if checked_out && refs.branch.is_none() {
        chips.push(Chip { glyph: icon::GIT_BRANCH, text: "HEAD".into(), color: p().text, border: p().faint, filled: true, tip: "Checked out here, on no branch".into() });
    }
    for local in here.iter().filter(|r| r.kind == RefKind::Local) {
        let current = checked_out && refs.branch.as_ref() == Some(&local.name);
        let remotes = here.iter().filter(|r| r.kind == RefKind::Remote && r.branch == local.name).map(|r| r.name.clone());
        let mut tip = std::iter::once(local.name.clone()).chain(remotes).collect::<Vec<_>>().join(" and ");
        if current {
            tip.push_str(". Checked out here");
        }
        let chip = Chip { glyph: icon::GIT_BRANCH, text: local.name.clone(), color: p().link, border: p().link, filled: current, tip };
        chips.insert(if current { 0 } else { chips.len() }, chip);
    }
    let pull = info.pull.map(|k| &graph.pulls[k]);
    let own = pull.filter(|p| p.merge.as_ref() == Some(&commit.hash) || (p.head == commit.hash && info.via.is_none()));
    let named = info.number.filter(|_| info.status == Status::Main || own.is_some());
    if let Some(number) = named {
        let (glyph, color, text, tip) = match own.map(|p| (p.state.as_str(), p.draft)) {
            Some(("OPEN", draft)) => (icon::GIT_PULL_REQUEST, if draft { p().faint } else { p().good }, format!("#{number}"), if draft { "Draft pull request" } else { "Open pull request" }),
            Some(("CLOSED", _)) => (icon::GIT_PULL_REQUEST, p().bad, format!("#{number} closed"), "Pull request closed without merging"),
            _ => (icon::GIT_MERGE, p().merged, format!("#{number}"), "Merged pull request"),
        };
        chips.insert(chips.len().min(1), Chip { glyph, text, color, border: color, filled: false, tip: tip.into() });
    }
    for remote in here.iter().filter(|r| r.kind == RefKind::Remote) {
        if !here.iter().any(|r| r.kind == RefKind::Local && r.name == remote.branch) {
            chips.push(Chip { glyph: icon::GIT_BRANCH, text: remote.name.clone(), color: p().link.gamma_multiply(0.75), border: p().line, filled: false, tip: remote.name.clone() });
        }
    }
    for tag in here.iter().filter(|r| r.kind == RefKind::Tag) {
        chips.push(Chip { glyph: icon::TAG, text: tag.name.clone(), color: p().warn, border: p().line, filled: false, tip: format!("Tag {}", tag.name) });
    }
    chips
}

/// Right-aligned chips in at most `room`; the ones that do not fit are counted and named on hover.
fn chip_strip(ui: &mut Ui, chips: Vec<Chip>, room: f32) {
    let lay = |chip: &Chip| {
        let mut text: String = chip.text.chars().take(24).collect();
        if text.len() < chip.text.len() {
            text.push('…');
        }
        let glyph = ui.painter().layout_no_wrap(chip.glyph.into(), icon_font(11.0), chip.color);
        (glyph, ui.painter().layout_no_wrap(text, medium(11.0), chip.color))
    };
    let mut used = 0.0;
    let mut fitting = vec![];
    let mut hidden = vec![];
    for chip in chips {
        let (glyph, text) = lay(&chip);
        let width = text.size().x + 30.0;
        if hidden.is_empty() && (used + width <= room || fitting.is_empty()) {
            used += width + 6.0;
            fitting.push((chip, glyph, text, width));
        } else {
            hidden.push(chip.tip);
        }
    }
    if !hidden.is_empty() {
        let label = RichText::new(format!("+{}", hidden.len())).font(medium(11.0)).color(p().faint);
        ui.add(egui::Label::new(label).sense(Sense::hover())).on_hover_text(hidden.join("\n"));
    }
    ui.spacing_mut().item_spacing.x = 6.0;
    for (chip, glyph, text, width) in fitting.into_iter().rev() {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 20.0), Sense::hover());
        let painter = ui.painter();
        painter.rect(rect, 10, if chip.filled { p().soft() } else { Color32::TRANSPARENT }, Stroke::new(1.0, chip.border), egui::StrokeKind::Inside);
        painter.galley(egui::pos2(rect.left() + 8.0, rect.center().y - glyph.size().y / 2.0), glyph, chip.color);
        painter.galley(egui::pos2(rect.left() + 22.0, rect.center().y - text.size().y / 2.0), text, chip.color);
        resp.on_hover_text(chip.tip);
    }
}

fn avatar(ui: &mut Ui, commit: &Commit, size: f32) {
    let url = ui.ctx().data(|d| d.get_temp::<Names>(egui::Id::NULL)).and_then(|names| names.get(&commit.author).cloned());
    if url.is_some() {
        return person(ui, &commit.author, url.as_deref(), size);
    }
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::hover());
    let ink = author_ink(commit);
    ui.painter().circle_filled(rect.center(), size / 2.0, ink.gamma_multiply(0.22));
    let (text, font) = if commit.is_bot() {
        (icon::ROBOT.to_owned(), icon_font(size * 0.62))
    } else {
        (commit.author.chars().next().map_or("?".into(), |c| c.to_uppercase().collect()), medium(size * 0.55))
    };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, font, ink);
}

/// People get a color of their own; bots stay grey.
fn author_ink(commit: &Commit) -> Color32 {
    if commit.is_bot() { p().faint } else { crate::theme::author_color(&commit.author) }
}

/// A changed file and its line counts, clickable. Returns whether it was picked.
fn file_row(ui: &mut Ui, file: &FileChange, height: f32, selected: bool) -> bool {
    row_of(ui, height, &file.path, selected, 0.0, |ui| {
        ui.style_mut().interaction.selectable_labels = false;
        ui.label(ico(icon::FILE).color(p().muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match file.note.filter(|_| file.added + file.removed == 0) {
                Some(note) => ui.label(RichText::new(note).size(12.0).color(p().faint)),
                None => ui.label(line_counts(file.added, file.removed)),
            };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&file.path).font(mono(12.0)).color(p().text)).truncate());
            });
        });
    })
    .on_hover_text(&file.path)
    .clicked()
}

fn file_loading(ui: &mut Ui, skeleton: Skeleton, height: f32, fractions: &[f32]) {
    for &fraction in fractions {
        skeleton.row(ui, height, 0.0, |ui| {
            skeleton.block(ui, 16.0, 14.0, 4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                skeleton.label(ui, 17.0, mono(11.0));
                skeleton.label(ui, 17.0, mono(11.0));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    skeleton.label(ui, ui.available_width() * fraction, mono(12.0));
                });
            });
        });
    }
}

fn commit_sections(ui: &mut Ui, merge: bool, table: bool, merged: impl FnOnce(&mut Ui), files: impl FnOnce(&mut Ui)) {
    if !merge {
        files(ui);
    } else if table {
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 32.0);
        ui.columns(2, |sides| {
            sides.iter_mut().for_each(|side| side.spacing_mut().item_spacing.x = gap);
            merged(&mut sides[0]);
            files(&mut sides[1]);
        });
        ui.spacing_mut().item_spacing.x = gap;
    } else {
        merged(ui);
        ui.add_space(12.0);
        files(ui);
    }
}

fn quiet(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p().faint)).truncate());
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn matches(graph: &Graph, query: &str) -> Vec<bool> {
    let query = query.trim().to_lowercase();
    graph
        .commits()
        .iter()
        .zip(&graph.infos)
        .enumerate()
        .map(|(i, (c, info))| {
            let has = |text: &str| text.to_lowercase().contains(&query);
            has(&c.subject)
                || has(&c.body)
                || has(&c.author)
                || c.hash.starts_with(&query)
                || info.number.is_some_and(|n| format!("#{n}") == query)
                || info.branches.iter().any(|b| has(b))
                || graph.refs_at.get(&i).is_some_and(|refs| refs.iter().any(|r| has(&r.name)))
        })
        .collect()
}

fn citation(commit: &Commit) -> String {
    let when = history::full_timestamp(commit.authored);
    let mut text = format!("Commit {}: {}\n{}, {when}\nFull hash: {}", commit.short, commit.title(), commit.author, commit.hash);
    let rest = message_rest(commit);
    if !rest.is_empty() {
        text.push_str(&format!("\n\n{rest}"));
    }
    text
}

/// The commit message without the line already shown as its title.
fn message_rest(commit: &Commit) -> String {
    if commit.title() == commit.subject {
        return commit.body.clone();
    }
    let body = commit.body.split_once('\n').map_or("", |(_, rest)| rest).trim();
    if body.is_empty() { commit.subject.clone() } else { format!("{}\n\n{body}", commit.subject) }
}

impl GitHistory {
    fn poll(&mut self, ctx: &egui::Context, dir: Option<String>, project: String, every: Duration) {
        if self.dir != dir {
            *self = GitHistory {
                dir,
                pulls: std::mem::take(&mut self.pulls),
                pulls_job: self.pulls_job.take(),
                faces: std::mem::take(&mut self.faces),
                only_default: self.only_default,
                fold: self.fold,
                ..Default::default()
            };
        }
        let Some(dir) = self.dir.clone() else { return };
        if let Some((result, dirty)) = self.job.as_ref().and_then(details::take) {
            self.job = None;
            self.read_at = Some(Instant::now());
            self.dirty = dirty;
            match result {
                Ok(graph) => {
                    if graph.log.limit < PAGE * (self.pages + 1) {
                        self.read_at = None;
                    }
                    (self.graph, self.trouble) = (Some(graph), None);
                }
                Err(trouble) => {
                    if trouble == Trouble::NotRepo {
                        self.graph = None;
                    }
                    self.pages = self.graph.as_ref().map_or(0, |g| (g.log.limit / PAGE).saturating_sub(1));
                    self.trouble = Some(trouble);
                }
            }
        }
        if let Some((owner, result)) = self.pulls_job.as_ref().and_then(|(owner, job)| details::take(job).map(|r| (owner.clone(), r))) {
            self.pulls_job = None;
            let known = self.pulls.get(&owner).map(|(_, pulls)| pulls.clone()).unwrap_or_default();
            let pulls = match result {
                Ok(pulls) if pulls != *known => Arc::new(pulls),
                _ => known.clone(),
            };
            if owner == project && !Arc::ptr_eq(&pulls, &known) {
                self.read_at = None;
            }
            self.pulls.insert(owner, (Instant::now(), pulls));
        }
        if let Some((hash, result)) = self.detail_job.as_ref().and_then(|(hash, job)| details::take(job).map(|r| (hash.clone(), r))) {
            self.detail_job = None;
            self.details.insert(hash, result);
        }
        let away = ctx.input(|i| i.viewport().focused == Some(false));
        if self.job.is_none() && (!away || self.read_at.is_none()) {
            let delay = self.read_at.map_or(Duration::ZERO, |at| every.saturating_sub(at.elapsed()));
            if delay.is_zero() {
                let limit = PAGE * (self.pages + 1);
                let known = self.graph.clone();
                let pulls = self.pulls.get(&project).map(|(_, pulls)| pulls.clone()).unwrap_or_default();
                self.job = Some(spawn_job(ctx, move || {
                    let log: Result<Arc<Log>, Trouble> = git_log::read(&dir, limit, known.as_ref().map(|g| &g.log));
                    let graph = log.map(|log| match known {
                        Some(known) if Arc::ptr_eq(&known.log, &log) && *known.pulls == *pulls => known,
                        _ => Arc::new(Graph::new(log, pulls)),
                    });
                    (graph, git_log::uncommitted(&dir).unwrap_or(0))
                }));
            } else {
                ctx.request_repaint_after(delay);
            }
        }
        let due = self.pulls.get(&project).is_none_or(|(at, _)| !away && at.elapsed() > PULLS_EVERY);
        if due && self.pulls_job.as_ref().is_none_or(|(owner, _)| *owner != project) && self.graph.as_ref().is_some_and(|g| g.log.refs.remote()) {
            let dir = self.dir.clone().unwrap_or_default();
            self.pulls_job = Some((project, spawn_job(ctx, move || crate::git::pulls(&dir))));
        }
        let wanted = self.open.as_ref().or(self.diff.as_ref()).filter(|hash| !self.details.contains_key(*hash));
        if let Some(hash) = wanted
            && self.detail_job.is_none()
            && let Some(commit) = self.graph.as_ref().and_then(|g| Some(g.commits()[*g.index.get(hash)?].clone()))
        {
            let dir = self.dir.clone().unwrap_or_default();
            self.detail_job = Some((hash.clone(), spawn_job(ctx, move || git_log::detail(&dir, &commit))));
        }
    }

    pub(super) fn warm_faces(&mut self, ctx: &egui::Context, dir: &str) {
        if self.faces.get(dir).is_none_or(|(at, job)| job.is_none() && at.elapsed() >= FACES_EVERY) {
            let cwd = dir.to_owned();
            let job = spawn_job(ctx, move || if cfg!(test) { Vec::new() } else { crate::git::faces(&cwd).unwrap_or_default() });
            self.faces.insert(dir.to_owned(), (Instant::now(), Some(job)));
        }
        let Some((_, job)) = self.faces.get_mut(dir) else { return };
        let Some(faces) = job.as_ref().and_then(details::take) else { return };
        *job = None;
        for (_, url) in &faces {
            super::avatar::face(ctx, url);
        }
        ctx.data_mut(|d| Arc::make_mut(d.get_temp_mut_or_default::<Names>(egui::Id::NULL)).extend(faces));
    }

    fn toggle(&mut self, hash: &str) {
        if self.open.as_deref() == Some(hash) {
            self.closing = self.open.take();
        } else {
            self.closing = self.open.replace(hash.to_owned());
            self.opened_at = Some(Instant::now());
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, graph: &Arc<Graph>, hot: &mut HashMap<&'static str, egui::Rect>) {
        let search = egui::Id::new("git-history-search");
        let (down, enter) = ui.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter)));
        let searching = ui.memory(|m| m.has_focus(search));
        let before = (self.only_default, self.fold);
        let default = graph.log.refs.default.as_ref();
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), TOOLBAR_HEIGHT), Layout::right_to_left(Align::Center), |ui| {
            let filter = toggle_button(ui, icon::FUNNEL_SIMPLE, "Git history filters and legend", "", self.fold);
            hot.insert("git-history-filter", filter.rect);
            egui::Popup::menu(&filter).width(210.0).show(|ui| {
                if let Some(default) = default {
                    ui.horizontal(|ui| {
                        ui.label("Fold merged").on_hover_text(format!("Show only {} and work that is not merged yet", default.name));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            switch(ui, "Fold merged", &mut self.fold);
                            hot.insert("git-history-fold", ui.min_rect());
                        });
                    });
                    ui.separator();
                }
                if let Some((_, _, view)) = &self.view {
                    self.legend(ui, graph, view, p().raised);
                }
            });
            if let Some(default) = default {
                let only = format!("{} only", default.name);
                let name = if self.only_default { only.as_str() } else { "All branches" };
                let scope = ui.scope(|ui| {
                    let widgets = &mut ui.visuals_mut().widgets;
                    widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                    widgets.inactive.bg_stroke = egui::Stroke::NONE;
                    egui::ComboBox::from_id_salt("git-history-branch")
                        .width(112.0)
                        .truncate()
                        .selected_text(RichText::new(name).color(p().muted))
                        .show_ui(ui, |ui| {
                            for (value, label) in [(false, "All branches"), (true, only.as_str())] {
                                if ui.selectable_value(&mut self.only_default, value, label).clicked() {
                                    ui.close();
                                }
                            }
                        })
                })
                .inner;
                hot.insert("git-history-scope", scope.response.on_hover_text(name).rect);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let at = ui.cursor().min;
                hot.insert("git-history-search", egui::Rect::from_min_size(at, egui::vec2(ui.available_width(), 36.0)));
                search_bar(ui, search, &mut self.query, "Search commits");
            });
        });
        if before != (self.only_default, self.fold) {
            ui.ctx().request_repaint();
        }
        if !self.query.trim().is_empty() && self.hits.as_ref().is_none_or(|(q, g, _)| *q != self.query || !Arc::ptr_eq(g, graph)) {
            self.hits = Some((self.query.clone(), graph.clone(), matches(graph, &self.query)));
        }
        if searching && (down || enter) {
            let hits = self.hits.as_ref().filter(|_| !self.query.trim().is_empty()).map(|(_, _, hits)| hits);
            let shown = self.view.as_ref().map_or(&[][..], |(_, _, view)| view.commits.as_slice());
            let first = shown.iter().find(|c| c.map_or(hits.is_none(), |i| hits.is_none_or(|hits| hits[i])));
            self.focus = first.map(|c| c.map_or(String::new(), |i| graph.commits()[i].hash.clone()));
            self.by_mouse = false;
        }
    }

    fn legend(&self, ui: &mut Ui, graph: &Graph, view: &View, ground: Color32) {
        let present: HashSet<Status> = view.commits.iter().flatten().map(|&i| graph.infos[i].status).collect();
        let main = graph.log.refs.default.as_ref().map_or(String::new(), |d| format!("On {}", d.name));
        let other = if main.is_empty() { "On a remote".into() } else { format!("Not in {}", &main[3..]) };
        let squashed = view.commits.iter().flatten().any(|&i| graph.infos[i].status == Status::Merged);
        let entries = [
            (Status::Main, main.as_str()),
            (Status::Merged, if squashed { "Merged" } else { "" }),
            (Status::Open, "Open pull request"),
            (Status::Unpushed, "Not on a remote"),
            (Status::Other, other.as_str()),
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = 18.0;
            ui.spacing_mut().item_spacing = egui::vec2(14.0, 4.0);
            let entry = |ui: &mut Ui, text: &str, color: Color32, mark: &dyn Fn(&egui::Painter, egui::Pos2)| {
                let text = ui.painter().layout_no_wrap(text.into(), egui::FontId::proportional(12.0), color);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(text.size().x + 18.0, 18.0), Sense::hover());
                mark(ui.painter(), rect.left_center() + egui::vec2(6.0, 0.0));
                ui.painter().galley(egui::pos2(rect.left() + 18.0, rect.center().y - text.size().y / 2.0), text, color);
            };
            for (status, text) in entries.into_iter().filter(|(status, _)| present.contains(status)) {
                entry(ui, text, p().faint, &|painter, at| node(painter, status, false, at, 4.0, 1.0, ground));
            }
            if view.rows.iter().zip(&view.commits).any(|(r, c)| c.is_some() && r.below.iter().any(|l| l.from == r.lane && l.dashed)) {
                entry(ui, "Skips folded commits", p().faint, &|painter, at| {
                    let ends = [at - egui::vec2(6.0, 0.0), at + egui::vec2(6.0, 0.0)];
                    painter.extend(egui::Shape::dashed_line(&ends, Stroke::new(2.0, p().faint), 3.0, 2.0));
                });
            }
            if let Some((_, _, hits)) = self.hits.as_ref().filter(|_| !self.query.trim().is_empty()) {
                let shown = view.commits.iter().flatten().count();
                let found = view.commits.iter().flatten().filter(|&&i| hits[i]).count();
                entry(ui, &format!("{found} of {shown} commits shown match"), p().text, &|painter, at| {
                    painter.text(at, egui::Align2::CENTER_CENTER, icon::MAGNIFYING_GLASS, icon_font(12.0), p().muted);
                });
            }
        });
    }

    fn list(&mut self, ui: &mut Ui, app: &App, graph: &Arc<Graph>, view: &View, ground: Color32, hot: &mut HashMap<&'static str, egui::Rect>) -> Option<Act> {
        let mut act = None;
        let table = app.editor.expanded && ui.available_width() >= WIDE_FROM;
        let height = if table { WIDE } else { TALL };
        let spread = (view.lanes.max(1) - 1) as f32;
        let most = if table { (ui.available_width() * 0.24).min(220.0) } else { (ui.available_width() * 0.18).clamp(62.0, 130.0) };
        let step = if spread > 0.0 { LANE.min(most / spread) } else { LANE };
        let width = (spread * step + 30.0).max(if table { 64.0 } else { 34.0 });
        let left = ui.cursor().left();
        let dim = ui.ctx().animate_bool(egui::Id::new("git-history-trace"), self.traced.is_some());
        let canvas = Canvas { graph, view, left, step, width, ground, traced: self.traced, dim };
        let searching = !self.query.trim().is_empty();
        let mut traced = None;
        let now = crate::core::unix_now();
        let hash_of = |r: usize| view.commits[r].map_or("", |i| graph.commits()[i].hash.as_str());
        if table {
            self.table_head(ui, width);
        }
        // An animated scroll runs a frame behind the growing card and swings past its row.
        let opening = self.opened_at.is_some_and(|at| at.elapsed() < Duration::from_secs(1));
        let scroll = egui::ScrollArea::vertical().id_salt(("git-history", &self.dir)).auto_shrink(false).animated(!opening);
        scroll.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let page = ui.clip_rect();
            if !table {
                ui.add_space(6.0);
            }
            for r in 0..view.rows.len() {
                let hash = hash_of(r);
                let commit = view.commits[r].map(|i| (i, &graph.commits()[i]));
                let area = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), height));
                let id = egui::Id::new(("git-history-row", hash));
                let wanted = self.focus.as_deref() == Some(hash);
                let focused = ui.memory(|m| m.has_focus(id));
                if !ui.is_rect_visible(area) && !wanted && !focused {
                    ui.allocate_space(area.size());
                } else {
                    ui.allocate_space(area.size());
                    let selected = !hash.is_empty() && self.open.as_deref() == Some(hash);
                    let resp = ui.interact(area, id, Sense::click());
                    let name = commit.map_or_else(|| plural(self.dirty, "uncommitted file"), |(_, c)| format!("{} by {}", c.title(), c.author));
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &name));
                    let painter = ui.painter();
                    painter.rect_filled(area, 8, row_fill(ui, &resp, selected));
                    if focused && !self.by_mouse {
                        painter.rect_stroke(area, 8, Stroke::new(2.0, p().text), egui::StrokeKind::Inside);
                    }
                    canvas.row(painter, r, area);
                    let hit = !searching || commit.is_some_and(|(i, _)| self.hits.as_ref().is_some_and(|(_, _, hits)| hits[i]));
                    let shade = ui.ctx().animate_bool(id.with("hit"), hit);
                    let body = area.with_min_x(area.left() + width).with_max_x(area.right() - 8.0);
                    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::left_to_right(Align::Center)));
                    row.set_opacity(0.3 + 0.7 * shade);
                    match commit {
                        Some((i, commit)) => row_text(&mut row, graph, i, commit, table, now),
                        None => uncommitted_text(&mut row, self.dirty, table),
                    }
                    if r == 0 {
                        hot.insert("git-history-first", area);
                    } else if r == 1 {
                        hot.insert("git-history-second", area);
                    }
                    if wanted {
                        resp.request_focus();
                        resp.scroll_to_me(None);
                        self.focus = None;
                    }
                    if focused {
                        let arrows = egui::EventFilter { vertical_arrows: true, ..Default::default() };
                        ui.memory_mut(|m| m.set_focus_lock_filter(id, arrows));
                        let (up, down) = ui.input_mut(|i| {
                            (i.consume_key(egui::Modifiers::NONE, Key::ArrowUp), i.consume_key(egui::Modifiers::NONE, Key::ArrowDown))
                        });
                        let next = if down { r + 1 } else { r.wrapping_sub(1) };
                        if (up || down) && next < view.rows.len() {
                            self.focus = Some(hash_of(next).to_owned());
                            self.by_mouse = false;
                            ui.ctx().request_repaint();
                        }
                    }
                    if resp.hovered() || (focused && !self.by_mouse) {
                        traced = commit.and_then(|(i, _)| graph.infos[i].group);
                    }
                    if resp.clicked() {
                        self.by_mouse = resp.clicked_by(egui::PointerButton::Primary) && ui.input(|i| i.pointer.any_released());
                        resp.request_focus();
                        match commit {
                            Some(_) => self.toggle(hash),
                            None => act = Some(Act::Changes),
                        }
                    }
                }
                if let Some((i, commit)) = commit
                    && (self.open.as_deref() == Some(hash) || self.closing.as_deref() == Some(hash))
                {
                    act = self.card(ui, app, &canvas, r, i, commit, table, (page, area), hot).or(act.take());
                }
            }
            let (end, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::hover());
            for line in &view.tail {
                canvas.line(ui.painter(), line, end.top(), end.bottom());
            }
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                let count = graph.commits().len();
                if graph.log.more {
                    let loading = count < PAGE * (self.pages + 1);
                    let text = if loading { "Loading more commits…".into() } else { format!("Load {PAGE} more commits") };
                    let more = ui.add_enabled(!loading, egui::Button::new(RichText::new(text).color(p().text)).min_size(egui::vec2(0.0, 34.0)));
                    hot.insert("git-history-more", more.rect);
                    if more.clicked() {
                        self.pages += 1;
                        self.read_at = None;
                    }
                } else {
                    let all = if graph.log.refs.shallow.is_empty() { "All " } else { "This is a shallow clone: " };
                    quiet(ui, &format!("{all}{} loaded", plural(count, "commit")));
                }
                ui.add_space(20.0);
            });
        });
        if self.traced != traced {
            // Keep the last branch while it fades back, so it does not flash.
            if traced.is_some() || dim == 0.0 || ui.style().animation_time == 0.0 {
                self.traced = traced;
            } else {
                self.traced = None;
            }
            ui.ctx().request_repaint();
        }
        act
    }

    fn loading(&self, ui: &mut Ui, expanded: bool) {
        let skeleton = Skeleton::new(ui, ui.id().with("git-history-loading"));
        Frame::new().inner_margin(HEADER_PAD).show(ui, |ui| {
            skeleton.block(ui, ui.available_width(), TOOLBAR_HEIGHT, 8.0);
        });
        ui.add_space(10.0);
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p().line));
        Frame::new().inner_margin(BODY_PAD).show(ui, |ui| {
            let table = expanded && ui.available_width() >= WIDE_FROM;
            let graph = if table { 64.0 } else { 34.0 };
            if table {
                self.table_head(ui, graph);
            }
            egui::ScrollArea::vertical().id_salt(("git-history", &self.dir)).auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if !table {
                    ui.add_space(6.0);
                }
                for fraction in [0.74, 0.58, 0.69, 0.44] {
                    let height = if table { WIDE } else { TALL };
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
                    let y = rect.center().y;
                    let x = rect.left() + 10.0;
                    let painter = |x, y, w, h| skeleton.paint(ui, egui::Rect::from_min_size(egui::pos2(x, y - h / 2.0), egui::vec2(w, h)), h / 2.0);
                    painter(x - 1.0, y, 2.0, height);
                    painter(x - NODE, y, NODE * 2.0, NODE * 2.0);
                    let body = rect.left() + graph;
                    let right = rect.right() - 8.0;
                    if table {
                        let author = right - HASH - WHEN - AUTHOR;
                        painter(body, y, (author - body - 16.0).max(0.0) * fraction, 8.0);
                        painter(author, y, 18.0, 18.0);
                        painter(author + 26.0, y, 72.0, 8.0);
                        painter(right - HASH - WHEN, y, 44.0, 7.0);
                        painter(right - HASH, y, 47.0, 7.0);
                    } else {
                        painter(body, rect.top() + 17.0, (right - body) * fraction, 8.0);
                        painter(body, rect.top() + 40.0, 17.0, 17.0);
                        painter(body + 24.0, rect.top() + 40.0, 62.0, 7.0);
                        painter(body + 93.0, rect.top() + 40.0, 34.0, 7.0);
                    }
                }
            });
        });
    }

    fn table_head(&self, ui: &mut Ui, width: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::hover());
        let right = rect.right() - 8.0;
        for (x, text) in [
            (rect.left() + 4.0, "Graph"),
            (rect.left() + width, "Commit"),
            (right - HASH - WHEN - AUTHOR, "Author"),
            (right - HASH - WHEN, "When"),
            (right - HASH, "Hash"),
        ] {
            ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, text, medium(12.0), p().faint);
        }
        ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p().line));
    }

    #[allow(clippy::too_many_arguments)]
    fn card(
        &mut self,
        ui: &mut Ui,
        app: &App,
        canvas: &Canvas,
        r: usize,
        i: usize,
        commit: &Commit,
        table: bool,
        (page, row): (egui::Rect, egui::Rect),
        hot: &mut HashMap<&'static str, egui::Rect>,
    ) -> Option<Act> {
        let open = self.open.as_deref() == Some(commit.hash.as_str());
        // Opening waits a moment for the files, so the card slides to its full height once.
        let ready = self.details.contains_key(&commit.hash) || self.opened_at.is_some_and(|at| at.elapsed() > Duration::from_millis(250));
        let mut state = CollapsingState::load_with_default_open(ui.ctx(), egui::Id::new(("git-history-card", &commit.hash)), false);
        state.set_open(open && ready);
        if open && !ready {
            ui.ctx().request_repaint_after(Duration::from_millis(30));
        }
        let openness = state.openness(ui.ctx());
        if !open && openness == 0.0 {
            self.closing = None;
        }
        let mut act = None;
        let shown = state.show_body_unindented(ui, |ui| {
            let top = ui.cursor().min;
            // Beside narrow rows the card only leaves room for the lines that pass it.
            let widest = canvas.view.rows[r].below.iter().map(|l| l.to).max().unwrap_or(0);
            let rails = if table { canvas.width } else { canvas.width.min(canvas.x(widest) - canvas.left + 12.0) };
            let beside = ui.available_rect_before_wrap().with_min_x(top.x + rails);
            ui.scope_builder(egui::UiBuilder::new().max_rect(beside), |ui| {
                ui.set_opacity(openness);
                ui.add_space(4.0);
                Frame::new().fill(p().raised).stroke(Stroke::new(1.0, p().line)).corner_radius(14).outer_margin(Margin { right: 4, ..Margin::ZERO }).inner_margin(16).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    act = self.card_body(ui, app, canvas.graph, i, commit, table, hot);
                });
                ui.add_space(14.0);
            });
            let bottom = ui.min_rect().bottom();
            canvas.rails(ui.painter(), r, egui::Rect::from_min_max(top, egui::pos2(top.x + canvas.width, bottom)));
        });
        if let Some(shown) = shown.filter(|_| open && openness < 1.0) {
            let bottom = shown.response.rect.bottom().min(row.top() + page.height());
            ui.scroll_to_rect_animation(row.with_max_y(bottom), None, egui::style::ScrollAnimation::none());
        }
        act
    }

    #[allow(clippy::too_many_arguments)]
    fn card_body(&mut self, ui: &mut Ui, app: &App, graph: &Graph, i: usize, commit: &Commit, table: bool, hot: &mut HashMap<&'static str, egui::Rect>) -> Option<Act> {
        let mut act = None;
        let info = &graph.infos[i];
        ui.add(egui::Label::new(RichText::new(commit.title()).font(medium(15.0)).color(p().text)).selectable(true).wrap());
        let rest = message_rest(commit);
        if !rest.is_empty() {
            ui.add_space(8.0);
            egui::ScrollArea::vertical().id_salt(("message", &commit.hash)).max_height(180.0).min_scrolled_height(0.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(rest).size(13.0).color(p().muted)).selectable(true).wrap());
            });
        }
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            avatar(ui, commit, 30.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(RichText::new(&commit.author).color(author_ink(commit))).truncate());
                let mut when = history::full_timestamp(commit.authored);
                if (commit.committed - commit.authored).abs() >= 60 {
                    when.push_str(&format!(", committed {}", history::full_timestamp(commit.committed)));
                }
                ui.add(egui::Label::new(RichText::new(when).size(12.0).color(p().faint)).wrap());
            });
        });
        ui.add_space(14.0);
        Frame::new().fill(p().page).corner_radius(10).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (mark, _) = ui.allocate_exact_size(egui::vec2(12.0, 18.0), Sense::hover());
                node(ui.painter(), info.status, commit.parents.len() > 1, mark.center(), 4.0, 1.0, p().page);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.add(egui::Label::new(RichText::new(state_text(graph, i)).size(13.0).color(p().text)).wrap());
                    if let Some(refs) = graph.refs_at.get(&i) {
                        let names = refs.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
                        ui.add(egui::Label::new(RichText::new(format!("Points here: {names}")).size(12.0).color(p().faint)).wrap());
                    }
                    if let Some(made) = app.thread_of(&info.branches) {
                        let link = ui.add(egui::Link::new(RichText::new(format!("Made in thread {}", made.title)).size(12.0).color(p().link)));
                        hot.insert("git-history-thread", link.rect);
                        if link.clicked() {
                            act = Some(Act::Thread(made.project, made.id));
                        }
                    }
                });
            });
        });
        ui.add_space(14.0);
        let mut picked = None;
        match self.details.get(&commit.hash) {
            None => {
                let skeleton = Skeleton::new(ui, ui.id().with(("commit-files-loading", &commit.hash)));
                let heading = |ui: &mut Ui| {
                    skeleton.label(ui, 92.0, medium(12.0));
                    ui.add_space(4.0);
                };
                commit_sections(ui, commit.parents.len() >= 2, table, |ui| {
                    heading(ui);
                    for fraction in [0.74, 0.56] {
                        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), CARD_FILE_HEIGHT), Layout::right_to_left(Align::Center), |ui| {
                            skeleton.label(ui, 48.0, mono(12.0));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                skeleton.label(ui, ui.available_width() * fraction, egui::FontId::proportional(13.0));
                            });
                        });
                    }
                }, |ui| {
                    heading(ui);
                    file_loading(ui, skeleton, CARD_FILE_HEIGHT, &[0.68, 0.50, 0.61]);
                });
            }
            Some(Err(error)) => {
                error_state(ui, "Could not read the files", error, None);
            }
            Some(Ok(detail)) => {
                let merged = |ui: &mut Ui| {
                    let one = if graph.log.refs.shallow.is_empty() { "commit" } else { "downloaded commit" };
                    section_title(ui, &format!("{} merged here", plural(detail.merged_total, one)));
                    for (hash, subject) in detail.merged.iter().take(LISTED) {
                        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), CARD_FILE_HEIGHT), Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(hash).font(mono(12.0)).color(p().faint));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(subject).size(13.0).color(p().text)).truncate());
                            });
                        });
                    }
                    more_line(ui, detail.merged_total);
                };
                let files = |ui: &mut Ui| {
                    section_title(ui, &format!("{} changed", plural(detail.files.len(), "file")));
                    for file in detail.files.iter().take(LISTED) {
                        if file_row(ui, file, CARD_FILE_HEIGHT, false) {
                            picked = Some(file.path.clone());
                        }
                    }
                    more_line(ui, detail.files.len());
                };
                commit_sections(ui, commit.parents.len() >= 2, table, merged, files);
            }
        }
        if picked.is_some() {
            (self.diff, self.diff_file) = (Some(commit.hash.clone()), picked);
        }
        ui.add_space(16.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            ui.spacing_mut().button_padding.x = 14.0;
            let plain = |text: &str| egui::Button::new(RichText::new(text).color(p().text)).corner_radius(8).min_size(egui::vec2(0.0, 32.0));
            let has_files = matches!(self.details.get(&commit.hash), Some(Ok(d)) if !d.files.is_empty());
            let diff = ui.add_enabled(has_files, primary_button("View diff").min_size(egui::vec2(0.0, 32.0)));
            hot.insert("git-history-diff", diff.rect);
            if diff.clicked() {
                (self.diff, self.diff_file) = (Some(commit.hash.clone()), None);
            }
            let ask = ui.add(plain("Ask agent"));
            hot.insert("git-history-ask", ask.rect);
            if ask.clicked() {
                act = Some(Act::Ask(citation(commit)));
            }
            if ui.add(plain(&format!("Copy {}", commit.short))).on_hover_text("Copy the full hash").clicked() {
                ui.ctx().copy_text(commit.hash.clone());
                act = Some(Act::Copied);
            }
            if let Some(pull) = info.pull.map(|k| &graph.pulls[k]).filter(|p| p.url.starts_with("https://"))
                && ui.add(plain(&format!("Open #{}", pull.number))).on_hover_text(&pull.url).clicked()
            {
                act = Some(Act::Pull(pull.url.clone()));
            }
        });
        act
    }

    /// One commit: who and when, its files, the picked file's changes and a way to ask about it.
    fn diff_page(&mut self, ui: &mut Ui, repo: Option<String>, graph: &Graph, hot: &mut HashMap<&'static str, egui::Rect>) -> Option<Act> {
        let hash = self.diff.clone()?;
        let found = graph.index.get(&hash).map(|&i| (&graph.commits()[i], &graph.infos[i]));
        let url = repo.zip(found).filter(|(_, (_, info))| info.on_remote).map(|(repo, (commit, _))| format!("{repo}/commit/{}", commit.hash));
        let back = sub_header(ui, "Commit", url.as_deref());
        hot.insert("git-history-back", back.rect);
        if back.clicked() {
            self.diff = None;
            return None;
        }
        let Some((commit, _)) = found else {
            ui.add_space(8.0);
            ui.label(RichText::new("This commit is no longer in the history.").color(p().muted));
            return None;
        };
        let mut act = None;
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new(commit.title()).font(medium(17.0)).color(p().text)).wrap());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            avatar(ui, commit, 22.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, icon::COPY, "Copy the full hash", false, true).on_hover_text("Copy the full hash").clicked() {
                    ui.ctx().copy_text(commit.hash.clone());
                    act = Some(Act::Copied);
                }
                let age = history::age(crate::core::unix_now(), commit.authored);
                ui.label(RichText::new(format!("{age} · {}", commit.short)).size(12.0).color(p().muted));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&commit.author).size(12.5).color(author_ink(commit))).truncate());
                });
            });
        });
        if let [first, _, ..] = commit.parents.as_slice() {
            quiet(ui, &format!("Against its first parent {}", first.get(..7).unwrap_or(first)));
        }
        ui.add_space(10.0);
        let files = match self.details.get(&hash) {
            None => {
                let skeleton = Skeleton::new(ui, ui.id().with(("commit-view-loading", &hash)));
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    file_loading(ui, skeleton, DIFF_FILE_HEIGHT, &[0.68, 0.50, 0.61]);
                });
                ui.add_space(10.0);
                let height = (ui.available_height() - 68.0).max(60.0);
                egui::ScrollArea::vertical().id_salt(("git-history-diff-loading", &hash)).max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                    diff::diff_loading(ui, skeleton);
                });
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    ui.add_enabled(false, primary_button("Ask about it").min_size(egui::vec2(0.0, 32.0)));
                });
                return act;
            }
            Some(Err(error)) => {
                error_state(ui, "Could not read the files", error, None);
                return act;
            }
            Some(Ok(detail)) => detail.files.as_slice(),
        };
        let chosen = self.diff_file.as_ref().and_then(|path| files.iter().find(|f| f.path == *path)).or(files.first());
        let mut picked = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical().id_salt(("commit-files", &hash)).max_height(150.0).auto_shrink([false, true]).show_rows(ui, DIFF_FILE_HEIGHT, files.len(), |ui, rows| {
                for file in &files[rows] {
                    if file_row(ui, file, DIFF_FILE_HEIGHT, chosen.is_some_and(|c| c.path == file.path)) {
                        picked = Some(file.path.clone());
                    }
                }
            });
        });
        ui.add_space(10.0);
        let height = (ui.available_height() - 68.0).max(60.0);
        match chosen {
            None => quiet(ui, "No files changed."),
            Some(file) => {
                egui::ScrollArea::vertical().id_salt(("git-history-diff", &hash, &file.path)).max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                    if let Some(old) = &file.renamed_from {
                        quiet(ui, &format!("Renamed from {old}"));
                    }
                    match file.note.filter(|_| file.lines.is_empty()) {
                        Some(note) => quiet(ui, note),
                        None => diff::file_diff(ui, file, egui::Id::new(("git-history-notes", &hash)), false),
                    }
                });
            }
        }
        if picked.is_some() {
            self.diff_file = picked;
        }
        ui.separator();
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            if ui.add(primary_button("Ask about it").min_size(egui::vec2(0.0, 32.0))).clicked() {
                act = Some(Act::Ask(citation(commit)));
            }
        });
        act
    }
}

fn section_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(medium(12.0)).color(p().faint));
    ui.add_space(4.0);
}

fn more_line(ui: &mut Ui, total: usize) {
    if total > LISTED {
        ui.add_space(4.0);
        quiet(ui, &format!("and {} more", total - LISTED));
    }
}

fn row_text(ui: &mut Ui, graph: &Graph, i: usize, commit: &Commit, table: bool, now: i64) {
    let color = if commit.is_bot() { p().faint } else { p().text };
    let subject = |ui: &mut Ui| {
        let chips = chips_of(graph, i);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !chips.is_empty() {
                let room = ui.available_width() * 0.5;
                chip_strip(ui, chips, room);
                ui.add_space(2.0);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(commit.title()).size(13.5).color(color)).truncate());
            });
        });
    };
    let age = history::age(now, commit.committed);
    let cell = |ui: &mut Ui, width: f32, add: &dyn Fn(&mut Ui)| {
        ui.allocate_ui_with_layout(egui::vec2(width, ui.available_height()), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(width - 8.0);
            add(ui);
        });
    };
    if table {
        ui.spacing_mut().item_spacing.x = 0.0;
        let width = (ui.available_width() - AUTHOR - WHEN - HASH).max(80.0);
        ui.allocate_ui_with_layout(egui::vec2(width, ui.available_height()), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(width - 16.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            subject(ui);
        });
        ui.add_space(16.0 - (width - ui.min_rect().width()).min(16.0));
        let right = ui.max_rect().right();
        ui.add_space((right - AUTHOR - WHEN - HASH - ui.cursor().left()).max(0.0));
        cell(ui, AUTHOR, &|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            avatar(ui, commit, 18.0);
            ui.add(egui::Label::new(RichText::new(&commit.author).size(13.0).color(author_ink(commit))).truncate());
        });
        ui.add_space((right - WHEN - HASH - ui.cursor().left()).max(0.0));
        cell(ui, WHEN, &|ui| quiet(ui, &age));
        ui.add_space((right - HASH - ui.cursor().left()).max(0.0));
        cell(ui, HASH, &|ui| drop(ui.label(RichText::new(&commit.short).font(mono(12.0)).color(p().faint))));
        return;
    }
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.add_space(7.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 20.0), Layout::left_to_right(Align::Center), subject);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 18.0), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            avatar(ui, commit, 17.0);
            ui.add(egui::Label::new(RichText::new(&commit.author).size(12.0).color(author_ink(commit))).truncate());
            quiet(ui, &format!("· {age}"));
        });
    });
}

fn uncommitted_text(ui: &mut Ui, count: usize, table: bool) {
    let title = RichText::new(plural(count, "uncommitted file")).size(13.5).color(p().warn);
    let note = "In this folder · opens Changes";
    if table {
        ui.add(egui::Label::new(title).truncate());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| quiet(ui, note));
        return;
    }
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.add_space(8.0);
        ui.add(egui::Label::new(title).truncate());
        quiet(ui, note);
    });
}

impl App {
    /// The thread whose own worktree is on this branch. Shared or unknown branches name no thread.
    fn thread_of(&self, branches: &[String]) -> Option<Made> {
        let [branch] = branches else { return None };
        let st = self.core.lock();
        let project = self.picked_repo(&st).map(|p| p.id.as_str()).or(self.project.as_deref())?;
        let found = st.threads.iter().filter(|t| t.project == project && !t.worktree_pending && !t.is_side_chat()).find(|t| {
            t.cwd.as_deref().is_some_and(|cwd| (cwd.contains("/.leo/worktrees/") || st.worktree_branches.contains_key(cwd)) && st.branch_of(cwd) == *branch)
        })?;
        Some(Made { project: found.project.clone(), id: found.id.clone(), title: found.title.clone() })
    }

    pub(super) fn git_history_content(&mut self, ui: &mut Ui) {
        if !self.project_repos().is_empty() {
            Frame::new().inner_margin(Margin { left: 16, right: 16, bottom: 6, ..Default::default() }).show(ui, |ui| self.repo_picker(ui, false));
        }
        let mut state = std::mem::take(&mut self.git_history);
        let mut hot = std::mem::take(&mut self.hot);
        state.poll(ui.ctx(), self.git_dir(), self.git_project_id().unwrap_or_default(), self.git_every(READ_EVERY));
        let act = self.git_history_ui(ui, &mut state, &mut hot);
        (self.git_history, self.hot) = (state, hot);
        match act {
            None => {}
            Some(Act::Changes) => self.editor.tab = changes::RightTab::Changes,
            Some(Act::Copied) => self.toast_as(Tone::Good, "Copied"),
            Some(Act::Thread(project, id)) => self.open_thread(project, id),
            Some(Act::Pull(url)) => self.open_pull(url),
            Some(Act::Ask(text)) => {
                self.quote(ui.ctx(), &text);
                self.editor.expanded = false;
                if ui.ctx().viewport_rect().width() < changes::OVERLAY_BELOW {
                    self.show_changes = false;
                }
            }
        }
    }

    fn git_history_ui(&self, ui: &mut Ui, state: &mut GitHistory, hot: &mut HashMap<&'static str, egui::Rect>) -> Option<Act> {
        let failed = match &state.trouble {
            Some(Trouble::Failed(e)) => Some(e.clone()),
            _ => None,
        };
        let Some(graph) = state.graph.clone() else {
            match (&state.trouble, failed) {
                (_, Some(error)) => {
                    ui.add_space(16.0);
                    error_state(ui, "Could not read the history", &error, None);
                }
                (Some(_), _) => activity::empty(ui, "Not a git repository", "Commits show here once this folder is one."),
                _ if state.dir.is_none() => activity::empty(ui, "No folder yet", "Open a project or a thread to see its commits."),
                _ => state.loading(ui, self.editor.expanded),
            }
            return None;
        };
        let overlay = !self.editor.expanded && ui.ctx().viewport_rect().width() < changes::OVERLAY_BELOW;
        let ground = if overlay { p().raised } else { p().ground };
        let pad = HEADER_PAD;
        if state.diff.is_some() {
            return Frame::new().inner_margin(pad).show(ui, |ui| state.diff_page(ui, self.home_repo(), &graph, hot)).inner;
        }
        if graph.commits().is_empty() {
            let body = if state.dirty > 0 { format!("{} waiting for a first commit.", plural(state.dirty, "file")) } else { "The first commit will show here.".into() };
            activity::empty(ui, "No commits yet", &body);
            return None;
        }
        let limited = graph.log.refs.default.is_some();
        let shape = (state.only_default && limited, state.fold && limited, state.dirty > 0);
        if state.view.as_ref().is_none_or(|(g, s, _)| *s != shape || !Arc::ptr_eq(g, &graph)) {
            state.view = Some((graph.clone(), shape, graph.view(shape.0, shape.1, shape.2)));
        }
        Frame::new().inner_margin(pad).show(ui, |ui| state.toolbar(ui, &graph, hot));
        let (kept, shape, view) = state.view.take()?;
        Frame::new().inner_margin(pad).show(ui, |ui| {
            if let Some(error) = &failed {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(format!("Could not refresh: {error}")).size(12.0).color(p().danger)).wrap());
            }
        });
        ui.add_space(10.0);
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p().line));
        let act = Frame::new()
            .inner_margin(BODY_PAD)
            .show(ui, |ui| {
                state.list(ui, self, &graph, &view, ground, hot)
            })
            .inner;
        state.view = Some((kept, shape, view));
        act
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(commits: &[(&str, &[&str], &str)], refs: git_log::Refs, pulls: Vec<Pull>) -> Graph {
        let commits = commits.iter().map(|(hash, parents, subject)| Commit {
            hash: hash.to_string(),
            short: hash.to_string(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: "Ann".into(),
            subject: subject.to_string(),
            ..Default::default()
        });
        Graph::new(Arc::new(Log { commits: commits.collect(), refs, ..Default::default() }), Arc::new(pulls))
    }

    fn refs(list: &[(RefKind, &str, &str)]) -> git_log::Refs {
        let list: Vec<_> = list.iter().map(|&(kind, name, commit)| git_log::Ref { kind, name: name.into(), branch: name.trim_start_matches("origin/").into(), commit: commit.into() }).collect();
        let main = list.iter().find(|r| r.name == "origin/main").unwrap().commit.clone();
        git_log::Refs { list, default: Some(git_log::DefaultBranch { name: "main".into(), commit: main }), ..Default::default() }
    }

    #[test]
    fn the_state_line_says_only_what_git_and_gh_reported() {
        let refs = || refs(&[(RefKind::Remote, "origin/main", "m"), (RefKind::Remote, "origin/fix", "f"), (RefKind::Local, "mine", "l"), (RefKind::Tag, "v1", "r")]);
        let commits: &[(&str, &[&str], &str)] = &[
            ("l", &["m"], "Local"),
            ("f", &["r"], "Fix it"),
            ("m", &["s", "b"], "Merge pull request #7 from ann/feat"),
            ("s", &["r"], "Fix everything"),
            ("b", &["r"], "Feature"),
            ("r", &[], "Root"),
        ];
        let plain = graph(commits, refs(), vec![]);
        let said: Vec<String> = (0..commits.len()).map(|i| state_text(&plain, i)).collect();
        assert_eq!(said, [
            "On mine, not on any remote.",
            "On fix, not in main.",
            "Merged feat into main through #7. Not released yet.",
            "Committed on main. Not released yet.",
            "In main through #7 from feat. Not released yet.",
            "Committed on main. Released in v1.",
        ]);
        let pull = |state: &str, merge: Option<&str>| Pull {
            number: 9, state: state.into(), branch: "fix".into(), base: "main".into(), head: "f".into(), merge: merge.map(Into::into), ..Default::default()
        };
        let fix = |state: &str, merge| state_text(&graph(commits, refs(), vec![pull(state, merge)]), 1);
        assert_eq!(fix("OPEN", None), "In open pull request #9 for main, not merged yet.");
        assert_eq!(fix("CLOSED", None), "On fix, not in main. Pull request #9 was closed without merging.");
        assert_eq!(fix("MERGED", Some("s")), "Pull request #9 was squash merged into main as s, so this commit itself is not there.");
        assert_eq!(fix("MERGED", Some("elsewhere")), "Pull request #9 is merged into main on GitHub. That merge has not been fetched here.");
        let landed = graph(commits, refs(), vec![pull("MERGED", Some("s"))]);
        assert_eq!(state_text(&landed, 3), "Landed on main through #9. Not released yet.");
        let chips = |g: &Graph, i| chips_of(g, i).into_iter().map(|c| c.text).collect::<Vec<_>>();
        assert_eq!((chips(&landed, 1), chips(&plain, 1), chips(&plain, 4)), (vec!["#9".into(), "origin/fix".into()], vec!["origin/fix".to_string()], vec![]));
    }

    struct Panel {
        app: App,
        ctx: egui::Context,
        size: egui::Vec2,
        id: String,
        _dir: Arc<crate::core::tests::TestDir>,
    }

    impl Panel {
        fn frame(&mut self, events: Vec<egui::Event>) {
            self.app.hot.clear();
            let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)), ..Default::default() };
            let _ = self.ctx.run_ui(input, |ui| self.app.changes_content(ui));
        }

        fn wait(&mut self, done: impl Fn(&GitHistory) -> bool) {
            for _ in 0..500 {
                self.frame(vec![]);
                if done(&self.app.git_history) {
                    self.frame(vec![]);
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("the history never got there");
        }

        fn click(&mut self, target: &str) {
            let pos = self.app.hot[target].center();
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE };
                self.frame(vec![egui::Event::PointerMoved(pos), button]);
            }
            self.frame(vec![]);
        }

        fn key(&mut self, key: Key) {
            let event = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
            self.frame(vec![event(true), event(false)]);
            self.frame(vec![]);
        }

        fn open(&self) -> Option<String> {
            let state = &self.app.git_history;
            let graph = state.graph.as_ref().unwrap();
            state.open.as_ref().map(|hash| graph.commits()[graph.index[hash]].subject.clone())
        }
    }

    fn panel(files: &[&str]) -> Panel {
        let dir = crate::core::tests::TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            let set = ["-c", "user.name=Ann", "-c", "user.email=a@a", "-c", "commit.gpgSign=false", "-c", "core.hooksPath=/dev/null"];
            assert!(std::process::Command::new("git").current_dir(&repo).args(set).args(args).status().unwrap().success(), "{args:?}");
        };
        run(&["init", "-q", "--template=", "-b", "leo/fox"]);
        for file in files {
            std::fs::write(repo.join(file), "text\n").unwrap();
            run(&["add", "-A"]);
            run(&["commit", "-qm", &format!("Add {file}")]);
        }
        let store = crate::store::Store::open(dir.0.join("data"));
        let lock = store.lock().unwrap();
        let mut app = App::new(Core::new(store, || {}), lock, Default::default());
        let project = app.core.open_project(repo.to_str().unwrap());
        let id = app.core.new_thread(&project, Provider::Codex, "default", None);
        app.open_thread(project, id.clone());
        app.show_changes = true;
        app.editor.tab = changes::RightTab::GitHistory;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        Panel { app, ctx, size: egui::vec2(400.0, 900.0), id, _dir: dir }
    }

    #[test]
    fn a_commit_opens_by_mouse_and_keyboard_shows_its_diff_and_is_cited() {
        let mut p = panel(&["one", "two", "three"]);
        p.wait(|s| s.graph.is_some());
        p.click("git-history-first");
        assert_eq!(p.open().as_deref(), Some("Add three"));
        p.key(Key::ArrowDown);
        p.key(Key::Enter);
        assert_eq!(p.open().as_deref(), Some("Add two"));
        p.key(Key::ArrowUp);
        p.key(Key::Enter);
        assert_eq!(p.open().as_deref(), Some("Add three"));
        p.wait(|s| s.open.as_ref().is_some_and(|hash| s.details.contains_key(hash)));
        p.click("git-history-diff");
        assert!(p.app.git_history.diff.is_some());
        p.click("git-history-back");
        assert!(p.app.git_history.diff.is_none());
        p.click("git-history-ask");
        assert_eq!(p.app.thread.as_ref(), Some(&p.id));
        let sent = composer::expand_pastes(&p.app.draft, &p.app.pastes);
        let hash = p.app.git_history.open.clone().unwrap();
        assert!(sent.contains("Add three") && sent.contains(&hash), "{sent}");
        p.key(Key::Enter);
        p.click("git-history-first");
        assert_eq!(p.open(), None);
    }

    #[test]
    fn a_merge_that_names_no_branch_is_still_a_merge() {
        let main = || refs(&[(RefKind::Remote, "origin/main", "m")]);
        let commits: &[(&str, &[&str], &str)] = &[("m", &["r", "a", "b"], "Bring it all in"), ("a", &["r"], "A"), ("b", &["r"], "B"), ("r", &[], "Root")];
        assert_eq!(state_text(&graph(commits, main(), vec![]), 0), "Merged a and b into main.");
    }

    #[test]
    fn a_shallow_clone_claims_nothing_about_what_it_lacks() {
        let mut refs = refs(&[(RefKind::Remote, "origin/main", "m"), (RefKind::Remote, "origin/fix", "f"), (RefKind::Tag, "v1", "f")]);
        refs.shallow = ["m".to_owned()].into();
        let commit = |hash: &str, cut| Commit { hash: hash.into(), cut, ..Default::default() };
        let log = Log { commits: vec![commit("f", false), commit("m", true)], refs, ..Default::default() };
        let graph = Graph::new(Arc::new(log), Default::default());
        assert_eq!(state_text(&graph, 0), "On fix, not in the part of main this shallow clone has. Released in v1.");
        assert_eq!(state_text(&graph, 1), "On main, where this shallow clone ends.");
    }

    #[test]
    fn a_merge_older_than_the_loaded_page_is_not_called_unfetched() {
        let refs = refs(&[(RefKind::Remote, "origin/main", "m"), (RefKind::Remote, "origin/fix", "f")]);
        let pull = Pull { number: 9, state: "MERGED".into(), branch: "fix".into(), base: "main".into(), head: "f".into(), merge: Some("old".into()), ..Default::default() };
        let commit = |hash: &str| Commit { hash: hash.into(), ..Default::default() };
        let log = Log { commits: vec![commit("f"), commit("m")], more: true, refs, ..Default::default() };
        assert_eq!(state_text(&Graph::new(Arc::new(log), Arc::new(vec![pull])), 0), "Pull request #9 was merged into main.");
    }

    fn small(n: usize) -> Arc<Graph> {
        let commits: Vec<Commit> = (0..n).map(|i| Commit { hash: format!("h{i}"), subject: "Add it".into(), ..Default::default() }).collect();
        Arc::new(Graph::new(Arc::new(Log { commits, limit: PAGE, ..Default::default() }), Default::default()))
    }

    #[test]
    fn searching_while_the_history_shrinks_stays_on_the_new_commits() {
        let mut p = panel(&["one", "two", "three"]);
        p.wait(|s| s.graph.is_some());
        p.app.git_history.query = "one".into();
        p.frame(vec![]);
        p.ctx.memory_mut(|m| m.request_focus(egui::Id::new("git-history-search")));
        p.app.git_history.query = "add".into();
        p.app.git_history.view = Some((small(3), (false, false, false), small(3).view(false, false, false)));
        p.app.git_history.graph = Some(small(1));
        p.app.git_history.read_at = Some(Instant::now());
        p.key(Key::Enter);
        p.app.git_history.view = Some((small(3), (false, false, false), git_log::View { commits: vec![Some(2)], ..small(1).view(false, false, false) }));
        p.ctx.memory_mut(|m| m.request_focus(egui::Id::new("git-history-search")));
        p.key(Key::Enter);
    }

    #[test]
    fn loading_more_recovers_from_a_failed_read_and_does_not_wait_out_an_older_one() {
        let mut p = panel(&["one"]);
        p.wait(|s| s.graph.is_some());
        let done = |result| Some(Arc::new(std::sync::Mutex::new(Some((result, 0)))));
        let state = &mut p.app.git_history;
        (state.graph, state.pages) = (Some(small(PAGE)), 1);
        state.job = done(Ok(small(PAGE)));
        p.frame(vec![]);
        assert!(p.app.git_history.job.is_some(), "the larger read starts at once");
        p.app.git_history.job = done(Err(Trouble::Failed("no".into())));
        p.frame(vec![]);
        assert_eq!(p.app.git_history.pages, 0, "the button can be pressed again");
    }

    #[test]
    fn another_projects_pull_requests_do_not_hold_up_this_one() {
        let mut p = panel(&["one"]);
        p.wait(|s| s.graph.is_some());
        let refs = refs(&[(RefKind::Remote, "origin/main", "h0")]);
        let log = Log { commits: small(1).commits().to_vec(), refs, limit: PAGE, ..Default::default() };
        p.app.git_history.graph = Some(Arc::new(Graph::new(Arc::new(log), Default::default())));
        p.app.git_history.read_at = Some(Instant::now());
        p.app.git_history.pulls_job = Some(("elsewhere".into(), Job::default()));
        p.frame(vec![]);
        assert_eq!(p.app.git_history.pulls_job.as_ref().unwrap().0, p.app.project.clone().unwrap());
    }

    #[test]
    fn a_card_taller_than_the_panel_keeps_its_own_row_in_view() {
        let mut p = panel(&["one", "two"]);
        p.size.y = 420.0;
        p.wait(|s| s.graph.is_some());
        p.ctx.all_styles_mut(|s| s.animation_time = 0.2);
        let top = p.app.hot["git-history-first"].top();
        p.click("git-history-second");
        p.wait(|s| s.opened_at.is_some_and(|at| at.elapsed() > Duration::from_millis(800)));
        for _ in 0..30 {
            p.frame(vec![]);
        }
        let row = p.app.hot["git-history-second"].top();
        assert!((row - top).abs() < 8.0, "the row is at {row}, the list starts at {top}");
    }

    #[test]
    fn uncommitted_files_lead_to_changes_and_vanish_when_there_are_none() {
        let mut p = panel(&["one"]);
        p.wait(|s| s.graph.is_some());
        assert_eq!(p.app.git_history.view.as_ref().unwrap().2.commits, [Some(0)]);
        let repo = p.app.git_history.dir.clone().unwrap();
        std::fs::write(format!("{repo}/new"), "x").unwrap();
        p.app.git_history.read_at = None;
        p.wait(|s| s.dirty == 1);
        assert_eq!(p.app.git_history.view.as_ref().unwrap().2.commits, [None, Some(0)]);
        p.click("git-history-first");
        assert!(p.app.editor.tab == changes::RightTab::Changes);
    }

    #[test]
    fn a_branch_names_a_thread_only_when_that_thread_owns_its_worktree() {
        let p = panel(&["one"]);
        let on = |branch: &str| p.app.thread_of(&[branch.to_owned()]).map(|made| made.id);
        assert_eq!(on("leo/repo"), None, "a thread in the project folder owns no branch");
        p.app.core.edit(&p.id, |t| t.cwd = Some("/r/.leo/worktrees/fox".into()));
        assert_eq!((on("leo/fox"), on("leo/owl")), (Some(p.id.clone()), None));
        assert!(p.app.thread_of(&["leo/fox".into(), "main".into()]).is_none());
    }

    #[test]
    fn a_folder_without_git_or_commits_says_so() {
        let mut p = panel(&[]);
        p.wait(|s| s.graph.as_ref().is_some_and(|g| g.commits().is_empty()));
        let repo = p.app.git_history.dir.clone().unwrap();
        std::fs::remove_dir_all(format!("{repo}/.git")).unwrap();
        p.app.git_history.read_at = None;
        p.wait(|s| s.trouble == Some(Trouble::NotRepo) && s.graph.is_none());
    }

    #[test]
    fn toolbar_controls_share_one_row_at_narrow_width() {
        let mut p = panel(&["one"]);
        p.wait(|s| s.graph.is_some());
        p.app.hot.clear();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 500.0));
        let mut out = p.ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            p.app.git_history_content(ui);
        });
        out.textures_delta.clear();
        let search = p.app.hot["git-history-search"];
        let scope = p.app.hot["git-history-scope"];
        let filter = p.app.hot["git-history-filter"];
        for (name, rect) in [("search", search), ("scope", scope), ("filter", filter)] {
            assert!(screen.contains_rect(rect), "{name} clipped: {rect:?}");
        }
        assert!((search.center().y - scope.center().y).abs() < 2.0);
        assert!((scope.center().y - filter.center().y).abs() < 2.0);
        assert!(search.right() <= scope.left() && scope.right() <= filter.left());
    }
}

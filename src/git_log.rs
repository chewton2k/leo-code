//! A repository's commits for the Git history tab: what git and gh report, what that says about each commit,
//! and which lane each parent line runs in.

use crate::git::{FileChange, Pull, READ_TIMEOUT, diff_bytes, git_timed, parse_diff, parse_porcelain};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const PAGE: usize = 200;
const MERGED_SHOWN: usize = 100;
const TOO_LARGE: usize = 16 << 20;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub parents: Vec<String>,
    pub author: String,
    pub authored: i64,
    pub committed: i64,
    pub subject: String,
    pub body: String,
    /// A shallow clone ends here: git leaves out the parents, so what changed is unknown.
    pub cut: bool,
}

impl Commit {
    pub fn is_bot(&self) -> bool {
        self.author.ends_with("[bot]")
    }

    /// GitHub puts the pull request's title on the first line of the merge message's body.
    pub fn title(&self) -> &str {
        let title = self.body.lines().next().unwrap_or_default().trim();
        if merge_source(&self.subject).0.is_some() && !title.is_empty() { title } else { &self.subject }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Local,
    Remote,
    Tag,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ref {
    pub kind: RefKind,
    pub name: String,
    /// The name without its remote.
    pub branch: String,
    pub commit: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DefaultBranch {
    pub name: String,
    pub commit: String,
}

#[derive(Debug, Default)]
pub struct Refs {
    pub list: Vec<Ref>,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub default: Option<DefaultBranch>,
    /// Where a shallow clone's history ends.
    pub shallow: HashSet<String>,
    pub key: String,
}

impl Refs {
    pub fn remote(&self) -> bool {
        self.list.iter().any(|r| r.kind == RefKind::Remote)
    }

    pub fn tagged(&self) -> bool {
        self.list.iter().any(|r| r.kind == RefKind::Tag)
    }
}

#[derive(Debug, Default)]
pub struct Log {
    pub commits: Vec<Commit>,
    pub more: bool,
    pub refs: Refs,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    NotRepo,
    Failed(String),
}

fn read_refs(cwd: &str) -> Result<Refs, String> {
    let raw = git_timed(
        cwd,
        &[
            "for-each-ref",
            "--sort=version:refname",
            "--sort=creatordate",
            "--format=%(refname)%00%(objectname)%00%(*objectname)%00%(symref)%00%(objecttype)%(*objecttype)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
        READ_TIMEOUT,
    )?;
    let head = match git_timed(cwd, &["rev-parse", "--verify", "-q", "HEAD"], READ_TIMEOUT) {
        Ok(hash) => Some(hash.trim().to_owned()),
        Err(e) if e.is_empty() => None,
        Err(e) => return Err(e),
    };
    let branch = git_timed(cwd, &["branch", "--show-current"], READ_TIMEOUT)?.trim().to_owned();
    let shallow = git_timed(cwd, &["rev-parse", "--git-path", "shallow"], READ_TIMEOUT)?;
    let shallow = std::fs::read_to_string(std::path::Path::new(cwd).join(shallow.trim_end())).unwrap_or_default();
    let remotes = git_timed(cwd, &["remote"], READ_TIMEOUT)?;
    let mut remote_heads = vec![];
    let mut list = vec![];
    for line in raw.lines() {
        let fields: Vec<&str> = line.split('\0').collect();
        let [name, object, peeled, target, kind] = fields[..] else { continue };
        if !kind.ends_with("commit") {
            continue;
        }
        let commit = if peeled.is_empty() { object } else { peeled }.to_owned();
        if let Some(name) = name.strip_prefix("refs/remotes/") {
            match name.strip_suffix("/HEAD").filter(|_| !target.is_empty()) {
                Some(remote) => remote_heads.push((remote == "origin", target.strip_prefix(&format!("refs/remotes/{remote}/")).unwrap_or(target).to_owned(), commit)),
                None => {
                    let known = remotes.lines().filter_map(|r| name.strip_prefix(r)?.strip_prefix('/')).min_by_key(|b| b.len());
                    let branch = known.or(name.split_once('/').map(|(_, b)| b)).unwrap_or(name).into();
                    list.push(Ref { kind: RefKind::Remote, name: name.into(), branch, commit });
                }
            }
        } else if let Some(name) = name.strip_prefix("refs/heads/") {
            list.push(Ref { kind: RefKind::Local, name: name.into(), branch: name.into(), commit });
        } else if let Some(name) = name.strip_prefix("refs/tags/") {
            list.push(Ref { kind: RefKind::Tag, name: name.into(), branch: name.into(), commit });
        }
    }
    let named = |kind, name: &str| list.iter().find(|r: &&Ref| r.kind == kind && r.name == name);
    let locals: Vec<&Ref> = list.iter().filter(|r| r.kind == RefKind::Local).collect();
    remote_heads.sort_by_key(|(origin, ..)| !origin);
    let default = remote_heads
        .into_iter()
        .next()
        .map(|(_, name, commit)| DefaultBranch { name, commit })
        .or_else(|| {
            [(RefKind::Remote, "origin/main"), (RefKind::Remote, "origin/master"), (RefKind::Local, "main"), (RefKind::Local, "master")]
                .into_iter()
                .find_map(|(kind, name)| named(kind, name))
                .or(if let [only] = locals[..] { Some(only) } else { None })
                .map(|r| DefaultBranch { name: r.branch.clone(), commit: r.commit.clone() })
        });
    let key = format!("{raw}\0{head:?}\0{branch}\0{shallow}\0{remotes}");
    let shallow = shallow.lines().map(str::to_owned).collect();
    Ok(Refs { list, head, branch: Some(branch).filter(|b| !b.is_empty()), default, shallow, key })
}

/// The newest `limit` commits on any branch, remote branch, tag or HEAD, children always before their parents.
/// `known` is returned as it is when nothing moved since it was read.
pub fn read(cwd: &str, limit: usize, known: Option<&Arc<Log>>) -> Result<Arc<Log>, Trouble> {
    let failed = |e: String| if e.contains("not a git repository") { Trouble::NotRepo } else { Trouble::Failed(e) };
    let refs = read_refs(cwd).map_err(failed)?;
    if let Some(known) = known.filter(|k| k.refs.key == refs.key && k.limit == limit) {
        return Ok(known.clone());
    }
    let mut log = Log { refs, limit, ..Default::default() };
    if log.refs.head.is_none() && log.refs.list.is_empty() {
        return Ok(Arc::new(log));
    }
    let count = (limit + 1).to_string();
    let mut args = vec![
        "log",
        "-z",
        "--date-order",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%H%x00%h%x00%P%x00%an%x00%at%x00%ct%x00%s%x00%b",
        "-n",
        &count,
        "--branches",
        "--remotes",
        "--tags",
    ];
    if log.refs.head.is_some() {
        args.push("HEAD");
    }
    args.push("--");
    let raw = git_timed(cwd, &args, READ_TIMEOUT).map_err(failed)?;
    if raw.len() >= TOO_LARGE {
        return Err(Trouble::Failed("This many commit messages are too large to load at once.".into()));
    }
    log.commits = parse_log(&raw);
    log.more = log.commits.len() > limit;
    log.commits.truncate(limit);
    for commit in &mut log.commits {
        commit.cut = log.refs.shallow.contains(&commit.hash);
    }
    Ok(Arc::new(log))
}

fn parse_log(raw: &str) -> Vec<Commit> {
    let fields: Vec<&str> = raw.split('\0').collect();
    fields
        .as_chunks::<8>()
        .0
        .iter()
        .map(|f| Commit {
            hash: f[0].into(),
            short: f[1].into(),
            parents: f[2].split_whitespace().map(Into::into).collect(),
            author: f[3].into(),
            authored: f[4].parse().unwrap_or(0),
            committed: f[5].parse().unwrap_or(0),
            subject: f[6].into(),
            body: f[7].trim_end().into(),
            cut: false,
        })
        .collect()
}

pub fn uncommitted(cwd: &str) -> Option<usize> {
    let status = git_timed(cwd, &["status", "--porcelain=v1", "-z", "--untracked-files=all"], READ_TIMEOUT).ok()?;
    Some(parse_porcelain(&status).len())
}

/// The pull request number and branch a merge subject names, as git and GitHub write them.
pub fn merge_source(subject: &str) -> (Option<u64>, Option<&str>) {
    if let Some(rest) = subject.strip_prefix("Merge pull request #") {
        let Some((number, from)) = rest.split_once(" from ") else { return (None, None) };
        return (number.parse().ok(), from.split_once('/').map(|(_, branch)| branch));
    }
    let quoted = ["Merge branch '", "Merge remote-tracking branch '"].iter().find_map(|start| subject.strip_prefix(start));
    (None, quoted.and_then(|rest| rest.split_once('\'')).map(|(branch, _)| branch.strip_prefix("origin/").unwrap_or(branch)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Main,
    Merged,
    Open,
    Unpushed,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub status: Status,
    pub number: Option<u64>,
    /// Index into `Graph::pulls`, when gh reported this pull request.
    pub pull: Option<usize>,
    /// The branches an unmerged commit is on, or the one branch it was merged from.
    pub branches: Vec<String>,
    /// The default-branch merge that brought this commit in.
    pub via: Option<usize>,
    pub released: Option<String>,
    pub on_remote: bool,
    /// Commits highlighted together; none on the default branch itself.
    pub group: Option<usize>,
}

#[derive(Debug)]
pub struct Graph {
    pub log: Arc<Log>,
    pub pulls: Arc<Vec<Pull>>,
    pub infos: Vec<Info>,
    pub index: HashMap<String, usize>,
    /// The branches and tags that point at each commit.
    pub refs_at: HashMap<usize, Vec<Ref>>,
}

/// Visits loaded commits reachable from `from`, not passing any commit `enter` refuses.
fn walk(parents: &[Vec<usize>], from: impl IntoIterator<Item = usize>, mut enter: impl FnMut(usize) -> bool) {
    let mut stack: Vec<usize> = from.into_iter().collect();
    while let Some(i) = stack.pop() {
        if enter(i) {
            stack.extend(&parents[i]);
        }
    }
}

fn reachable(parents: &[Vec<usize>], from: impl IntoIterator<Item = usize>) -> Vec<bool> {
    let mut seen = vec![false; parents.len()];
    walk(parents, from, |i| !std::mem::replace(&mut seen[i], true));
    seen
}

impl Graph {
    // Every descendant of a loaded commit is loaded too, because git lists children first. Reachability from a
    // branch or tag is therefore exact for loaded commits, however much older history is still unread.
    pub fn new(log: Arc<Log>, pulls: Arc<Vec<Pull>>) -> Graph {
        let commits = &log.commits;
        let index: HashMap<String, usize> = commits.iter().enumerate().map(|(i, c)| (c.hash.clone(), i)).collect();
        let at = |hash: &str| index.get(hash).copied();
        let parents: Vec<Vec<usize>> = commits.iter().map(|c| c.parents.iter().filter_map(|p| at(p)).collect()).collect();
        let refs = &log.refs;

        let tip = refs.default.as_ref().and_then(|d| at(&d.commit));
        let landed = reachable(&parents, tip);
        let mut line = vec![];
        let mut next = tip;
        while let Some(i) = next {
            line.push(i);
            next = commits[i].parents.first().and_then(|p| at(p));
        }
        let mut on_line = vec![false; commits.len()];
        line.iter().for_each(|&i| on_line[i] = true);
        let on_remote = reachable(&parents, refs.list.iter().filter(|r| r.kind == RefKind::Remote).filter_map(|r| at(&r.commit)));

        let mut infos: Vec<Info> = (0..commits.len())
            .map(|i| Info {
                status: if on_line[i] {
                    Status::Main
                } else if landed[i] {
                    Status::Merged
                } else if on_remote[i] {
                    Status::Other
                } else {
                    Status::Unpushed
                },
                number: None,
                pull: None,
                branches: vec![],
                via: None,
                released: None,
                on_remote: on_remote[i],
                group: None,
            })
            .collect();

        for tag in refs.list.iter().filter(|r| r.kind == RefKind::Tag) {
            walk(&parents, at(&tag.commit), |i| {
                let first = infos[i].released.is_none();
                if first {
                    infos[i].released = Some(tag.name.clone());
                }
                first
            });
        }

        let by_merge: HashMap<&str, usize> =
            pulls.iter().enumerate().filter(|(_, p)| p.state == "MERGED").filter_map(|(k, p)| Some((p.merge.as_deref()?, k))).collect();
        for (i, commit) in commits.iter().enumerate() {
            let pull = by_merge.get(commit.hash.as_str()).copied();
            infos[i].pull = pull;
            infos[i].number = pull.map(|k| pulls[k].number).or_else(|| merge_source(&commit.subject).0.filter(|_| commit.parents.len() > 1));
        }

        for &merge in line.iter().rev() {
            let commit = &commits[merge];
            if commit.parents.len() < 2 && infos[merge].pull.is_none() {
                continue;
            }
            let source = infos[merge].pull.map(|k| pulls[k].branch.as_str()).or(merge_source(&commit.subject).1);
            let branches: Vec<String> = source.map(str::to_owned).into_iter().collect();
            infos[merge].branches.clone_from(&branches);
            let (number, pull) = (infos[merge].number, infos[merge].pull);
            walk(&parents, commit.parents.iter().skip(1).filter_map(|p| at(p)), |i| {
                let mine = !on_line[i] && infos[i].via.is_none();
                if mine {
                    let info = &mut infos[i];
                    (info.via, info.group, info.branches) = (Some(merge), Some(merge), branches.clone());
                    if info.number.is_none() {
                        (info.number, info.pull) = (number, pull);
                    }
                }
                mine
            });
        }

        let mut tips: Vec<(&str, Vec<usize>)> = vec![];
        for r in refs.list.iter().filter(|r| r.kind != RefKind::Tag) {
            let name = r.branch.as_str();
            let Some(i) = at(&r.commit).filter(|&i| !landed[i]) else { continue };
            match tips.iter_mut().find(|(n, _)| *n == name) {
                Some((_, found)) => found.push(i),
                None => tips.push((name, vec![i])),
            }
        }
        // The oldest tip first, so commits two branches share are highlighted with the one they sit closest to.
        tips.sort_by_key(|(_, at)| std::cmp::Reverse(at.iter().copied().max()));
        for (k, (name, from)) in tips.into_iter().enumerate() {
            let mut seen = HashSet::new();
            walk(&parents, from, |i| {
                let mine = !landed[i] && seen.insert(i);
                if mine {
                    infos[i].branches.push(name.to_owned());
                    infos[i].group.get_or_insert(commits.len() + k);
                }
                mine
            });
        }

        let mut claimed = vec![false; commits.len()];
        for state in ["OPEN", "MERGED", "CLOSED"] {
            let mut heads: Vec<(usize, usize)> = pulls
                .iter()
                .enumerate()
                .filter(|(_, p)| p.state == state)
                .filter_map(|(k, p)| Some((at(&p.head).filter(|&i| !landed[i])?, k)))
                .collect();
            heads.sort_unstable_by(|a, b| b.cmp(a));
            for (head, k) in heads {
                let base = &pulls[k].base;
                let into_default = refs.default.as_ref().is_some_and(|d| d.name == *base);
                let base: Vec<usize> = refs
                    .list
                    .iter()
                    .filter(|r| r.kind != RefKind::Tag && r.branch == *base)
                    .filter_map(|r| at(&r.commit))
                    .collect();
                // Without the base branch only the head itself is known to belong to the pull request.
                let known = into_default || !base.is_empty();
                let outside = if into_default { vec![false; commits.len()] } else { reachable(&parents, base) };
                walk(&parents, [head], |i| {
                    let mine = !landed[i] && !outside[i] && (known || i == head) && !claimed[i];
                    if mine {
                        claimed[i] = true;
                        let info = &mut infos[i];
                        (info.pull, info.number) = (Some(k), Some(pulls[k].number));
                        info.status = match state {
                            "OPEN" => Status::Open,
                            "MERGED" => Status::Merged,
                            _ => info.status,
                        };
                    }
                    mine
                });
            }
        }
        let mut refs_at: HashMap<usize, Vec<Ref>> = HashMap::new();
        for r in &refs.list {
            if let Some(i) = at(&r.commit) {
                refs_at.entry(i).or_default().push(r.clone());
            }
        }
        Graph { pulls, infos, index, refs_at, log }
    }

    pub fn commits(&self) -> &[Commit] {
        &self.log.commits
    }

    fn landed(&self, i: usize) -> bool {
        self.infos[i].status == Status::Main || self.infos[i].via.is_some()
    }

    /// The commits to show and the parent lines to draw between them. `uncommitted` adds a first node above HEAD.
    pub fn view(&self, only_default: bool, fold: bool, uncommitted: bool) -> View {
        let commits = self.commits();
        let local_default: Vec<usize> = self
            .log
            .refs
            .default
            .iter()
            .flat_map(|d| self.log.refs.list.iter().filter(move |r| r.kind == RefKind::Local && r.name == d.name))
            .filter_map(|r| self.index.get(&r.commit).copied())
            .collect();
        let parents: Vec<Vec<usize>> =
            commits.iter().map(|c| c.parents.iter().filter_map(|p| self.index.get(p).copied()).collect()).collect();
        let on_default = reachable(&parents, local_default);
        let shown: Vec<bool> = (0..commits.len())
            .map(|i| (!only_default || self.landed(i) || on_default[i]) && (!fold || self.infos[i].status == Status::Main || !self.landed(i)))
            .collect();
        let mut nodes = vec![];
        if uncommitted {
            let head = self.log.refs.head.iter().filter_map(|h| self.link(h, &shown)).collect();
            nodes.push(Node { id: "", parents: head, main: false });
        }
        for (i, commit) in commits.iter().enumerate().filter(|(i, _)| shown[*i]) {
            let main = self.infos[i].status == Status::Main;
            // The default branch's own line already leads to everything its folded merges came from.
            let drawn = if fold && main { &commit.parents[..commit.parents.len().min(1)] } else { &commit.parents[..] };
            let mut links: Vec<(&str, bool)> = vec![];
            for link in drawn.iter().filter_map(|p| self.link(p, &shown)) {
                match links.iter_mut().find(|(id, _)| *id == link.0) {
                    Some(known) => known.1 &= link.1,
                    None => links.push(link),
                }
            }
            nodes.push(Node { id: &commit.hash, parents: links, main });
        }
        let first = self.log.refs.default.as_ref().map(|d| d.commit.as_str());
        let Layout { rows, lanes, tail } = layout(&nodes, first);
        let commits = nodes.iter().map(|n| self.index.get(n.id).copied()).collect();
        View { commits, rows, lanes, tail: tail.into_iter().map(|(line, _)| line).collect() }
    }

    /// A parent as it is drawn: itself, or past hidden commits the nearest shown ancestor, marked as indirect.
    fn link<'a>(&'a self, parent: &'a str, shown: &[bool]) -> Option<(&'a str, bool)> {
        let Some(&start) = self.index.get(parent) else { return Some((parent, false)) };
        if shown[start] {
            return Some((parent, false));
        }
        let (mut seen, mut stack) = (HashSet::new(), vec![start]);
        let (mut nearest, mut unread) = (None::<usize>, None);
        while let Some(i) = stack.pop() {
            if shown[i] {
                nearest = Some(nearest.map_or(i, |n| n.min(i)));
            } else if seen.insert(i) {
                for p in &self.commits()[i].parents {
                    match self.index.get(p) {
                        Some(&k) => stack.push(k),
                        None => unread = Some(p.as_str()),
                    }
                }
            }
        }
        nearest.map(|i| self.commits()[i].hash.as_str()).or(unread).map(|id| (id, true))
    }
}

pub struct Node<'a> {
    pub id: &'a str,
    /// Each parent, and whether the line to it passes hidden commits.
    pub parents: Vec<(&'a str, bool)>,
    pub main: bool,
}

/// One half-row piece of a parent line. `source` is the row whose branch the line belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub from: usize,
    pub to: usize,
    pub source: usize,
    pub dashed: bool,
    /// A merge's line to a parent other than its first.
    pub side: bool,
}

/// `above` runs from the row's top edge to its middle, `below` from the middle to the bottom edge.
/// A line above ends at the commit when it reaches `lane`; a line below starts there when it leaves `lane`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub lane: usize,
    pub above: Vec<Line>,
    pub below: Vec<Line>,
}

impl Row {
    /// The lines that run on below this row, one for each lane. A line that joins a lane comes after the one it joins.
    pub fn rails(&self) -> impl Iterator<Item = &Line> {
        let mut lanes = HashSet::new();
        self.below.iter().filter(move |l| lanes.insert(l.to))
    }
}

pub struct Layout<'a> {
    pub rows: Vec<Row>,
    pub lanes: usize,
    /// Lines still open below the last row, and the unread parent each leads to.
    pub tail: Vec<(Line, &'a str)>,
}

pub struct View {
    /// The commit each row shows; none for the uncommitted row.
    pub commits: Vec<Option<usize>>,
    pub rows: Vec<Row>,
    pub lanes: usize,
    pub tail: Vec<Line>,
}

/// Gives every commit a lane and every parent a line down to it. Lines share a lane only when they lead to the
/// same parent, so following a line down from a commit can only end at that commit's parent.
pub fn layout<'a>(nodes: &[Node<'a>], first: Option<&str>) -> Layout<'a> {
    let at: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
    let kept = usize::from(first.is_some_and(|id| at.contains_key(id)));
    let mut open: Vec<Option<(&'a str, Line)>> = vec![None; kept];
    let mut lanes = kept;
    let free = |open: &mut Vec<Option<(&'a str, Line)>>| match (kept..open.len()).find(|&j| open[j].is_none()) {
        Some(j) => j,
        None => {
            open.push(None);
            open.len() - 1
        }
    };
    let mut rows = Vec::with_capacity(nodes.len());
    for (i, node) in nodes.iter().enumerate() {
        let lane = if first == Some(node.id) {
            0
        } else {
            open.iter().position(|o| o.is_some_and(|(id, _)| id == node.id)).unwrap_or_else(|| free(&mut open))
        };
        let mut row = Row { lane, ..Default::default() };
        for (j, slot) in open.iter_mut().enumerate() {
            let Some((id, line)) = *slot else { continue };
            let ends = id == node.id;
            row.above.push(Line { from: j, to: if ends { lane } else { j }, ..line });
            if ends {
                *slot = None;
            } else {
                row.below.push(Line { from: j, to: j, ..line });
            }
        }
        for (n, &(id, dashed)) in node.parents.iter().enumerate() {
            let joined = open.iter().position(|o| o.is_some_and(|(to, line)| n > 0 && to == id && line.dashed == dashed));
            let source = at.get(id).copied().filter(|&p| n > 0 && !nodes[p].main).unwrap_or(i);
            let line = Line { from: lane, to: lane, source, dashed, side: n > 0 };
            let to = if n == 0 { lane } else { joined.unwrap_or_else(|| free(&mut open)) };
            if joined.is_none() {
                open[to] = Some((id, line));
            }
            row.below.push(Line { to, ..line });
        }
        lanes = lanes.max(open.len());
        while open.len() > kept && open.last() == Some(&None) {
            open.pop();
        }
        rows.push(row);
    }
    let tail = open.into_iter().enumerate().filter_map(|(j, o)| o.map(|(id, line)| (Line { from: j, to: j, ..line }, id))).collect();
    Layout { rows, lanes, tail }
}

#[derive(Debug, Default, PartialEq)]
pub struct Detail {
    /// Against the first parent, so a merge lists everything it brought in.
    pub files: Vec<FileChange>,
    /// Hash and subject of the commits a merge brought in, newest first.
    pub merged: Vec<(String, String)>,
    pub merged_total: usize,
}

pub fn detail(cwd: &str, commit: &Commit) -> Result<Detail, String> {
    if commit.cut {
        return Err("This shallow clone ends at this commit, so git cannot tell what it changed.".into());
    }
    let base = match commit.parents.first() {
        Some(parent) => parent.clone(),
        None => git_timed(cwd, &["hash-object", "-t", "tree", "/dev/null"], READ_TIMEOUT)?.trim().to_owned(),
    };
    let list = |format: &str| git_timed(cwd, &["diff", "-M", "--no-relative", format, "-z", &base, &commit.hash, "--"], READ_TIMEOUT);
    let (counts, names) = (list("--numstat")?, list("--name-status")?);
    let (patch, cut) = diff_bytes(cwd, &["--no-relative", &base, &commit.hash], &[], READ_TIMEOUT)?;
    let mut files = parse_files(&counts, &names);
    let diffs = parse_diff(&String::from_utf8_lossy(&patch));
    let last = diffs.last().map(|d| d.path.clone());
    let mut diffs: HashMap<_, _> = diffs.into_iter().map(|d| (d.path.clone(), d)).collect();
    for file in &mut files {
        let found = diffs.remove(&file.path);
        if cut && (found.is_none() || last.as_ref() == Some(&file.path)) {
            file.note = Some("This commit is too large to show in full");
        } else if found.as_ref().is_none_or(|d| d.lines.is_empty()) && file.note.is_none() {
            file.note = Some("No lines changed");
        }
        if let Some(diff) = found {
            (file.lines, file.nums, file.blob) = (diff.lines, diff.nums, diff.blob);
        }
    }
    let mut detail = Detail { files, ..Default::default() };
    if commit.parents.len() > 1 {
        let without = format!("^{base}");
        let shown = MERGED_SHOWN.to_string();
        let mut args = vec!["log", "-z", "--date-order", "--no-show-signature", "--encoding=UTF-8", "--format=%h%x00%s", "-n", &shown];
        let range: Vec<&str> = commit.parents[1..].iter().map(String::as_str).chain([without.as_str(), "--"]).collect();
        args.extend(&range);
        let raw = git_timed(cwd, &args, READ_TIMEOUT)?;
        let fields: Vec<&str> = raw.split('\0').collect();
        detail.merged = fields.as_chunks::<2>().0.iter().map(|[hash, subject]| (hash.to_string(), subject.to_string())).collect();
        let count = git_timed(cwd, &[&["rev-list", "--count"][..], &range].concat(), READ_TIMEOUT)?;
        detail.merged_total = count.trim().parse().map_err(|_| "git rev-list gave no count")?;
    }
    Ok(detail)
}

fn parse_files(counts: &str, names: &str) -> Vec<FileChange> {
    let mut status = HashMap::new();
    let mut fields = names.split_terminator('\0');
    while let (Some(code), Some(path)) = (fields.next(), fields.next()) {
        let path = if code.starts_with(['R', 'C']) { fields.next().unwrap_or(path) } else { path };
        status.insert(path, code.chars().next().unwrap_or('M'));
    }
    let mut files = vec![];
    let mut records = counts.split_terminator('\0');
    while let Some(record) = records.next() {
        let mut parts = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let (path, renamed_from) = if path.is_empty() {
            let old = records.next().map(str::to_owned);
            (records.next().unwrap_or_default(), old)
        } else {
            (path, None)
        };
        files.push(FileChange {
            status: status.get(path).copied().unwrap_or('M'),
            path: path.to_owned(),
            renamed_from,
            added: added.parse().unwrap_or(0),
            removed: removed.parse().unwrap_or(0),
            note: (added == "-").then_some("Binary file"),
            ..Default::default()
        });
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;

    /// Follows each line down from each commit, using only what is drawn, to the ids it ends at.
    fn traced<'a>(nodes: &[Node<'a>], drawn: &Layout<'a>) -> Vec<Vec<(&'a str, bool)>> {
        let rows = &drawn.rows;
        for (r, pair) in rows.windows(2).enumerate() {
            let leaving: HashSet<usize> = pair[0].below.iter().map(|l| l.to).collect();
            let arriving: Vec<usize> = pair[1].above.iter().map(|l| l.from).collect();
            assert_eq!(arriving.len(), leaving.len(), "row {r} and the next disagree on open lines");
            assert!(arriving.iter().all(|j| leaving.contains(j)), "a line starts from nowhere under row {r}");
        }
        assert!(rows.first().is_none_or(|r| r.above.is_empty()));
        let follow = |r: usize, start: &Line| {
            let lane = start.to;
            for (k, row) in rows.iter().enumerate().skip(r + 1) {
                let line = row.above.iter().find(|l| l.from == lane).unwrap();
                assert_eq!(line.dashed, start.dashed);
                if line.to == row.lane {
                    return nodes[k].id;
                }
                assert_eq!((line.to, row.below.iter().filter(|l| l.from == lane).count()), (lane, 1));
            }
            drawn.tail.iter().find(|(l, _)| l.from == lane).unwrap().1
        };
        rows.iter()
            .enumerate()
            .map(|(r, row)| row.below.iter().filter(|l| l.from == row.lane).map(|l| (follow(r, l), l.dashed)).collect())
            .collect()
    }

    fn check(nodes: &[Node], first: Option<&str>) {
        let drawn = layout(nodes, first);
        for pair in drawn.rows.windows(2) {
            let mut beside: Vec<Line> = pair[0].rails().copied().collect();
            beside.sort_by_key(|l| l.to);
            let mut next = pair[1].above.clone();
            next.sort_by_key(|l| l.from);
            let what = |l: &Line| (l.source, l.dashed, l.side);
            assert_eq!(beside.iter().map(|l| (l.to, what(l))).collect::<Vec<_>>(), next.iter().map(|l| (l.from, what(l))).collect::<Vec<_>>());
        }
        for (node, ends) in nodes.iter().zip(traced(nodes, &drawn)) {
            assert_eq!(ends, node.parents, "parents of {}", node.id);
        }
        assert!(drawn.rows.iter().all(|r| r.lane < drawn.lanes && r.below.iter().all(|l| l.to < drawn.lanes)));
    }

    fn graph_of(spec: &'static str) -> Vec<Node<'static>> {
        spec.split(',')
            .map(|entry| {
                let mut ids = entry.split_whitespace();
                Node { id: ids.next().unwrap(), parents: ids.map(|p| (p, false)).collect(), main: false }
            })
            .collect()
    }

    #[test]
    fn every_line_ends_at_exactly_its_own_parents() {
        for spec in [
            "m a b,b a,a",
            "o a b c d,d r,c r,b r,a r,r",
            "x a,y a,z b,a c,b c,c",
            "p q,r s,q,s",
            "m a gone,a older",
            "m2 m1 f2,f2 f1 m1,m1 r f0,f1 f0,f0 r,r",
            "a c b,d b c,b,c",
        ] {
            let nodes = graph_of(spec);
            check(&nodes, None);
            for node in &nodes {
                check(&nodes, Some(node.id));
            }
        }
    }

    #[test]
    fn random_histories_are_drawn_with_exactly_their_parents() {
        let ids: Vec<String> = (0..70).map(|n| format!("c{n}")).collect();
        let mut seed = 7u64;
        let mut roll = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for round in 0..300 {
            let reach = 2 + round % 20;
            let nodes: Vec<Node> = (0..60)
                .map(|i| {
                    let mut parents: Vec<(&str, bool)> = vec![];
                    for _ in 0..[0, 1, 1, 1, 1, 2, 2, 5][roll(8)] {
                        let parent = ids[(i + 1 + roll(reach)).min(69)].as_str();
                        if parents.iter().all(|(id, _)| *id != parent) {
                            parents.push((parent, roll(4) == 0));
                        }
                    }
                    Node { id: &ids[i], parents, main: roll(3) == 0 }
                })
                .collect();
            check(&nodes, Some(&ids[roll(60)]));
        }
    }

    #[test]
    fn the_default_branch_keeps_the_first_lane_and_nothing_is_drawn_above_its_tip() {
        let nodes = graph_of("f2 f1,m2 m1 g,g m1,f1 m1,m1");
        let drawn = layout(&nodes, Some("m2"));
        assert_eq!(drawn.rows.iter().map(|r| r.lane).collect::<Vec<_>>(), [1, 0, 2, 1, 0]);
        assert!(drawn.rows[1].above.iter().all(|l| l.from == 1));
    }

    struct Repo {
        cwd: String,
        clock: i64,
        _temp: Arc<TestDir>,
    }

    impl Repo {
        fn new() -> Repo {
            let temp = TestDir::new();
            let dir = temp.0.join("repo");
            std::fs::create_dir_all(&dir).unwrap();
            let mut repo = Repo { cwd: dir.to_str().unwrap().into(), clock: 1_700_000_000, _temp: temp };
            repo.git(&["init", "-q", "--template=", "-b", "main"]);
            for (key, value) in [("user.name", "Ann"), ("user.email", "a@a"), ("commit.gpgSign", "false"), ("tag.gpgSign", "false"), ("core.hooksPath", "/dev/null")] {
                repo.git(&["config", "--local", key, value]);
            }
            repo
        }

        fn git(&mut self, args: &[&str]) -> String {
            self.clock += 60;
            let date = format!("{} +0000", self.clock);
            let mut command = std::process::Command::new("git");
            command.current_dir(&self.cwd).args(args).env("GIT_AUTHOR_DATE", &date).env("GIT_COMMITTER_DATE", &date);
            let out = command.output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        }

        fn commit(&mut self, message: &str) -> String {
            let file = message.replace(' ', "-");
            std::fs::write(std::path::Path::new(&self.cwd).join(&file), format!("{message}\n")).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-qm", message]);
            self.git(&["rev-parse", "HEAD"])
        }

        fn merge(&mut self, branches: &[&str], message: &str) -> String {
            self.git(&[&["merge", "-q", "--no-ff", "-m", message][..], branches].concat());
            self.git(&["rev-parse", "HEAD"])
        }

        fn on(&mut self, branch: &str, from: &str) {
            self.git(&["switch", "-q", "-c", branch, from]);
        }

        fn graph(&self, limit: usize, pulls: Vec<Pull>) -> Graph {
            Graph::new(read(&self.cwd, limit, None).unwrap(), Arc::new(pulls))
        }

        /// main with a merged branch and an octopus, tags, a pushed open branch and a local one.
        fn busy() -> Repo {
            let mut r = Repo::new();
            r.commit("root");
            r.git(&["tag", "v1"]);
            r.on("feat", "main");
            r.commit("feat one");
            r.commit("feat two");
            r.git(&["switch", "-q", "main"]);
            r.commit("between");
            r.merge(&["feat"], "Merge pull request #7 from ann/feat\n\nAdd the feature");
            r.git(&["tag", "-a", "v2", "-m", "two"]);
            for name in ["left", "right"] {
                r.on(name, "main");
                r.commit(name);
                r.git(&["switch", "-q", "main"]);
            }
            r.merge(&["left", "right"], "Merge branches 'left' and 'right'");
            r.git(&["tag", "v3"]);
            r.commit("after three");
            r.git(&["update-ref", "refs/remotes/origin/main", "main"]);
            r.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
            r.on("open", "feat");
            r.commit("open work");
            r.git(&["update-ref", "refs/remotes/origin/open", "open"]);
            r.on("local", "main");
            r.commit("local work");
            r
        }
    }

    fn info<'a>(graph: &'a Graph, subject: &str) -> &'a Info {
        let i = graph.commits().iter().position(|c| c.subject == subject).unwrap_or_else(|| panic!("{subject} is missing"));
        &graph.infos[i]
    }

    #[test]
    fn every_commit_git_lists_is_shown_in_its_order_with_its_parents() {
        let mut repo = Repo::busy();
        repo.git(&["update-ref", "refs/t3/internal", "main"]);
        repo.git(&["switch", "-q", "--orphan", "island"]);
        repo.commit("second root");
        let expected = repo.git(&["log", "--date-order", "--format=%H|%P|%an|%s", "--branches", "--remotes", "--tags"]);
        let graph = repo.graph(PAGE, vec![]);
        let seen: Vec<String> = graph.commits().iter().map(|c| format!("{}|{}|{}|{}", c.hash, c.parents.join(" "), c.author, c.subject)).collect();
        assert_eq!(seen, expected.lines().collect::<Vec<_>>());
        assert!(!graph.log.more);

        for limit in 1..seen.len() {
            let part = repo.graph(limit, vec![]);
            assert!(part.log.more);
            assert_eq!(part.commits(), &graph.commits()[..limit]);
            // What is said about a commit must not depend on how much older history is loaded.
            for (short, full) in part.infos.iter().zip(&graph.infos) {
                assert_eq!((short.status, &short.released, short.via, short.on_remote, &short.branches), (full.status, &full.released, full.via, full.on_remote, &full.branches));
            }
            let view = part.view(false, false, false);
            assert_eq!(view.commits, (0..limit).map(Some).collect::<Vec<_>>());
        }
    }

    #[test]
    fn released_is_the_earliest_tag_that_contains_the_commit() {
        let mut repo = Repo::busy();
        let graph = repo.graph(PAGE, vec![]);
        for (commit, info) in graph.commits().iter().zip(&graph.infos) {
            let tags = repo.git(&["tag", "--sort=creatordate", "--contains", &commit.hash]);
            assert_eq!(info.released.as_deref(), tags.lines().next(), "{}", commit.subject);
        }
        assert_eq!(info(&graph, "feat one").released.as_deref(), Some("v2"));
        assert_eq!(info(&graph, "after three").released, None);
    }

    #[test]
    fn status_follows_reachability_and_what_gh_reports() {
        let mut repo = Repo::busy();
        let graph = repo.graph(PAGE, vec![]);
        let status = |graph: &Graph, subject: &str| info(graph, subject).status;
        for (subject, expected) in [
            ("root", Status::Main),
            ("between", Status::Main),
            ("Merge pull request #7 from ann/feat", Status::Main),
            ("feat one", Status::Merged),
            ("left", Status::Merged),
            ("open work", Status::Other),
            ("local work", Status::Unpushed),
        ] {
            assert_eq!(status(&graph, subject), expected, "{subject}");
        }
        let merge = info(&graph, "Merge pull request #7 from ann/feat");
        assert_eq!((merge.number, merge.pull, merge.branches.as_slice()), (Some(7), None, &["feat".to_owned()][..]));
        let merge_at = graph.commits().iter().position(|c| c.title() == "Add the feature");
        assert_eq!((info(&graph, "feat two").via, info(&graph, "feat two").number), (merge_at, Some(7)));
        assert_eq!(info(&graph, "open work").branches, ["open"]);

        let head = repo.git(&["rev-parse", "open"]);
        let pull = |state: &str, merge: Option<String>| Pull {
            number: 9,
            state: state.into(),
            branch: "open".into(),
            base: "main".into(),
            head: head.clone(),
            merge,
            ..Default::default()
        };
        let open = repo.graph(PAGE, vec![pull("OPEN", None)]);
        assert_eq!((status(&open, "open work"), info(&open, "open work").number), (Status::Open, Some(9)));
        assert_eq!(status(&open, "feat two"), Status::Merged);
        assert_eq!(status(&open, "local work"), Status::Unpushed);
        assert_eq!(status(&repo.graph(PAGE, vec![pull("CLOSED", None)]), "open work"), Status::Other);

        let squash = repo.git(&["rev-parse", "main"]);
        let squashed = repo.graph(PAGE, vec![pull("MERGED", Some(squash))]);
        assert_eq!(status(&squashed, "open work"), Status::Merged);
        assert_eq!((status(&squashed, "after three"), info(&squashed, "after three").number), (Status::Main, Some(9)));
    }

    #[test]
    fn a_stacked_pull_request_does_not_claim_its_base_branch() {
        let mut repo = Repo::busy();
        repo.on("stacked", "open");
        let head = repo.commit("stacked work");
        repo.git(&["update-ref", "refs/remotes/origin/stacked", "stacked"]);
        let pull = |base: &str| Pull { number: 4, state: "OPEN".into(), branch: "stacked".into(), base: base.into(), head: head.clone(), ..Default::default() };
        for base in ["open", "deleted-base"] {
            let graph = repo.graph(PAGE, vec![pull(base)]);
            assert_eq!((info(&graph, "stacked work").status, info(&graph, "open work").status), (Status::Open, Status::Other), "{base}");
        }
        let graph = repo.graph(PAGE, vec![]);
        assert_eq!(info(&graph, "open work").branches.len(), 2, "shared by both branches");
    }

    #[test]
    fn folding_keeps_the_default_line_and_open_work_and_dashes_what_it_skips() {
        let repo = Repo::busy();
        let graph = repo.graph(PAGE, vec![]);
        let subjects = |view: &View| view.commits.iter().map(|c| c.map_or("uncommitted", |i| graph.commits()[i].subject.as_str())).collect::<Vec<_>>();
        let folded = graph.view(false, true, true);
        assert_eq!(
            subjects(&folded),
            ["uncommitted", "local work", "open work", "after three", "Merge branches 'left' and 'right'", "Merge pull request #7 from ann/feat", "between", "root"]
        );
        let open = &folded.rows[2];
        let from: Vec<&Line> = open.below.iter().filter(|l| l.from == open.lane).collect();
        assert!(from.len() == 1 && from[0].dashed, "open branched off a folded commit");
        let root = &folded.rows[7];
        assert!(root.above.iter().any(|l| l.from == open.lane && l.to == root.lane && l.dashed));
        assert!(folded.rows[4].below.iter().all(|l| !(l.from == 0 && l.side)), "the merge's folded side is not drawn");
        assert_eq!(folded.rows[1].below.iter().filter(|l| l.from == folded.rows[1].lane && l.dashed).count(), 0);

        let main_only = graph.view(true, false, false);
        assert!(!subjects(&main_only).contains(&"local work") && !subjects(&main_only).contains(&"open work"));
        assert!(subjects(&main_only).contains(&"feat one"));
    }

    #[test]
    fn a_merge_lists_what_changed_against_its_first_parent() {
        let mut repo = Repo::busy();
        let graph = repo.graph(PAGE, vec![]);
        for commit in graph.commits() {
            let detail = detail(&repo.cwd, commit).unwrap();
            let expected = match commit.parents.first() {
                Some(parent) => repo.git(&["diff", "--name-only", parent, &commit.hash]),
                None => repo.git(&["ls-tree", "-r", "--name-only", &commit.hash]),
            };
            assert_eq!(detail.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), expected.lines().collect::<Vec<_>>(), "{}", commit.subject);
            assert!(detail.files.iter().all(|f| f.added == 1 && f.status == 'A' && f.lines.contains(&format!("+{}", f.path.replace('-', " ")))));
            let merged = if commit.parents.len() > 1 {
                repo.git(&["log", "--date-order", "--format=%s", &format!("{0}^1..{0}", commit.hash)]).lines().skip(1).map(str::to_owned).collect()
            } else {
                vec![]
            };
            assert_eq!(detail.merged.iter().map(|m| m.1.clone()).collect::<Vec<_>>(), merged, "{}", commit.subject);
            assert_eq!(detail.merged_total, merged.len());
        }
    }

    #[test]
    fn a_renamed_and_a_binary_file_say_so() {
        let mut repo = Repo::new();
        repo.commit("a long enough name");
        repo.git(&["mv", "a-long-enough-name", "renamed\tfile"]);
        std::fs::write(std::path::Path::new(&repo.cwd).join("image"), [0u8, 1, 2, 0]).unwrap();
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-qm", "move"]);
        let graph = repo.graph(PAGE, vec![]);
        let files = detail(&repo.cwd, &graph.commits()[0]).unwrap().files;
        let seen: Vec<_> = files.iter().map(|f| (f.path.as_str(), f.status, f.renamed_from.as_deref(), f.note)).collect();
        assert_eq!(seen, [("image", 'A', None, Some("Binary file")), ("renamed\tfile", 'R', Some("a-long-enough-name"), Some("No lines changed"))]);
    }

    #[test]
    fn a_folder_without_git_or_commits_and_a_dirty_one_are_told_apart() {
        let temp = TestDir::new();
        std::fs::create_dir_all(&temp.0).unwrap();
        assert_eq!(read(temp.0.to_str().unwrap(), PAGE, None).unwrap_err(), Trouble::NotRepo);
        let mut repo = Repo::new();
        assert!(read(&repo.cwd, PAGE, None).unwrap().commits.is_empty());
        repo.commit("first");
        let log = read(&repo.cwd, PAGE, None).unwrap();
        assert_eq!((log.refs.remote(), log.refs.default.as_ref().unwrap().name.as_str(), uncommitted(&repo.cwd)), (false, "main", Some(0)));
        assert!(Arc::ptr_eq(&log, &read(&repo.cwd, PAGE, Some(&log)).unwrap()));
        std::fs::write(format!("{}/new", repo.cwd), "x").unwrap();
        std::fs::write(format!("{}/first", repo.cwd), "x").unwrap();
        assert_eq!(uncommitted(&repo.cwd), Some(2));
        repo.commit("second");
        assert_eq!(read(&repo.cwd, PAGE, Some(&log)).unwrap().commits.len(), 2);
    }

    #[test]
    fn the_end_of_a_shallow_clone_is_not_taken_for_the_first_commit() {
        let mut repo = Repo::busy();
        repo.git(&["switch", "-q", "main"]);
        let shallow = format!("{}/../shallow", repo.cwd);
        repo.git(&["clone", "-q", "--depth", "2", &format!("file://{}", repo.cwd), &shallow]);
        let graph = Graph::new(read(&shallow, PAGE, None).unwrap(), Default::default());
        assert_eq!(graph.commits().len(), 2);
        assert_eq!(detail(&shallow, &graph.commits()[0]).unwrap().files.len(), 1);
        let end = detail(&shallow, &graph.commits()[1]);
        assert!(end.as_ref().is_err_and(|e| e.contains("shallow")), "{:?}", end.map(|d| d.files.len()));
    }

    #[test]
    fn a_nul_inside_a_commit_does_not_shift_the_ones_after_it() {
        let mut repo = Repo::new();
        let first = repo.commit("first");
        let tree = repo.git(&["rev-parse", "HEAD^{tree}"]);
        let raw = format!("{}/raw", repo.cwd);
        for who in ["Bo", "B\0o"] {
            std::fs::write(&raw, format!("tree {tree}\nparent {first}\nauthor {who} <a@a> 1700009999 +0000\ncommitter A <a@a> 1700009999 +0000\n\nsub\0ject\n\nbo\0dy\n")).unwrap();
            let odd = repo.git(&["hash-object", "-t", "commit", "-w", "--literally", &raw]);
            repo.git(&["update-ref", "refs/heads/odd", &odd]);
            let log = read(&repo.cwd, PAGE, None).unwrap();
            let seen: Vec<(&str, &str)> = log.commits.iter().map(|c| (c.hash.as_str(), c.subject.as_str())).collect();
            assert_eq!(seen, [(odd.as_str(), "sub"), (first.as_str(), "first")]);
        }
    }

    #[test]
    fn branch_names_keep_their_slashes_and_only_commit_tags_count() {
        let mut repo = Repo::new();
        repo.commit("first");
        let blob = repo.git(&["rev-parse", "HEAD:first"]);
        repo.git(&["tag", "a-file", &blob]);
        repo.git(&["remote", "add", "team/fork", "/nowhere"]);
        repo.git(&["update-ref", "refs/remotes/team/fork/fix", "main"]);
        repo.git(&["update-ref", "refs/remotes/origin/feat/origin/next", "main"]);
        repo.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/feat/origin/next"]);
        let log = read(&repo.cwd, PAGE, None).unwrap();
        assert_eq!(log.refs.default.as_ref().unwrap().name, "feat/origin/next");
        assert!(!log.refs.tagged());
        repo.on("later", "main");
        let tip = repo.commit("later");
        repo.git(&["update-ref", "refs/remotes/team/fork/fix", &tip]);
        repo.git(&["branch", "-q", "-m", "later", "fix"]);
        assert_eq!(info(&repo.graph(PAGE, vec![]), "later").branches, ["fix"]);
    }

    #[test]
    fn merge_subjects_name_their_pull_request_and_branch() {
        assert_eq!(merge_source("Merge pull request #77 from ann/t3/phone"), (Some(77), Some("t3/phone")));
        assert_eq!(merge_source("Merge branch 'fix' into main"), (None, Some("fix")));
        assert_eq!(merge_source("Merge remote-tracking branch 'origin/main' into fix"), (None, Some("main")));
        assert_eq!(merge_source("Merge the queue (#12)"), (None, None));
    }

    /// `LEO_GIT_REPO=<path> cargo test -- --ignored a_real_repository` checks every drawn line against git.
    #[test]
    #[ignore]
    fn a_real_repository_is_drawn_as_git_reports_it() {
        let cwd = std::env::var("LEO_GIT_REPO").unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git").current_dir(&cwd).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let expected = run(&["log", "--date-order", "--format=%H|%P|%an|%s", "--branches", "--remotes", "--tags", "HEAD"]);
        let expected: Vec<&str> = expected.lines().collect();
        for limit in [PAGE, 100_000] {
            let graph = Graph::new(read(&cwd, limit, None).unwrap(), Default::default());
            let seen: Vec<String> = graph.commits().iter().map(|c| format!("{}|{}|{}|{}", c.hash, c.parents.join(" "), c.author, c.subject)).collect();
            assert_eq!(seen, expected[..seen.len()]);
            assert_eq!(seen.len(), expected.len().min(limit));
            let nodes: Vec<Node> = (graph.commits().iter().zip(&graph.infos))
                .map(|(c, i)| Node { id: &c.hash, parents: c.parents.iter().map(|p| (p.as_str(), false)).collect(), main: i.status == Status::Main })
                .collect();
            check(&nodes, graph.log.refs.default.as_ref().map(|d| d.commit.as_str()));
            let line: Vec<&str> = (graph.commits().iter().zip(&graph.infos)).filter(|(_, i)| i.status == Status::Main).map(|(c, _)| c.hash.as_str()).collect();
            let first_parents = run(&["rev-list", "--first-parent", &graph.log.refs.default.as_ref().unwrap().commit]);
            assert_eq!(line, first_parents.lines().take(line.len()).collect::<Vec<_>>());
            for (commit, info) in graph.commits().iter().zip(&graph.infos) {
                let tags = run(&["tag", "--sort=version:refname", "--sort=creatordate", "--contains", &commit.hash]);
                assert_eq!(info.released.as_deref(), tags.lines().next(), "{}", commit.subject);
            }
            println!("{} commits, {} on the default line, {} lanes", seen.len(), line.len(), layout(&nodes, None).lanes);
        }
    }
}

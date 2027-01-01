use super::*;

const FOREIGN: &str = "It works on a pull request from a fork, so it stays in this project";

pub(crate) const LEFT_BEHIND: &str = "in the old folder";
const COUNTED: usize = 1000;

pub(crate) fn count_files(dir: &Path) -> usize {
    try_count_files(dir).unwrap_or_default()
}

pub(crate) fn try_count_files(dir: &Path) -> std::io::Result<usize> {
    let (mut found, mut dirs) = (0, vec![dir.to_path_buf()]);
    while let Some(path) = dirs.pop() {
        let entries = match std::fs::read_dir(&path) {
            Err(e) if path == dir && e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            result => result?,
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                dirs.push(entry.path());
            } else if entry.file_name() != ".DS_Store" {
                found += 1;
            }
            if found >= COUNTED {
                return Ok(found);
            }
        }
    }
    Ok(found)
}

pub(crate) fn files_word(count: usize) -> String {
    match count {
        1 => "1 file".into(),
        COUNTED.. => format!("{COUNTED}+ files"),
        n => format!("{n} files"),
    }
}

pub struct Moved {
    to: String,
    before: Vec<Thread>,
}

fn family<'a>(st: &'a State, thread: &str) -> Vec<&'a Thread> {
    st.family_ids(thread).iter().filter_map(|id| st.thread(id)).collect()
}

impl State {
    pub fn movable(&self, t: &Thread) -> bool {
        !t.archived && !t.is_worker() && !t.is_side_chat() && t.captain.is_none() && t.pair.is_none() && !t.walled && !t.fixing() && !t.worktree_pending
    }

    pub fn takes_threads(&self, t: &Thread, project: &str) -> bool {
        t.project != project && self.project(project).is_some_and(|p| !p.archived)
    }
}

impl Moved {
    pub fn thread(&self) -> &str {
        &self.before[0].id
    }
    pub fn project(&self) -> &str {
        &self.to
    }
}

impl Core {
    fn can_move(&self, st: &State, thread: &str, project: &str) -> Result<(String, String), String> {
        let t = st.thread(thread).ok_or("The thread is gone")?;
        if !st.movable(t) || !st.takes_threads(t, project) {
            return Err("This thread can't be moved there".into());
        }
        let checking = self.checking.lock().unwrap();
        let pulls = self.pulls.lock().unwrap();
        let works = |t: &Thread| {
            t.busy() || t.has_running_helpers() || t.harness.measuring || !t.harness.awaiting.is_empty() || !t.harness.jobs.is_empty() || t.fixing()
                || checking.contains_key(&t.id) || pulls.get(&t.id).is_some_and(|run| run.preparing || run.merging || run.pushing)
        };
        let kin = family(st, thread);
        let has = |what: fn(&Thread) -> bool| kin.iter().any(|t| what(t));
        let stays = if kin.iter().any(|t| works(t)) {
            Some("Wait until it finishes, then move it")
        } else if has(|t| t.harness.pull.made.is_some()) {
            Some("It made a fix that is not on GitHub yet. Push that first.")
        } else if has(|t| t.harness.pull.fix || t.harness.pull.merge) {
            Some("It is watching a pull request. Turn that off first.")
        } else if has(|t| t.resume_at.is_some() || t.resume_text.is_some() || !t.queue.is_empty() || !t.later.is_empty()) {
            Some("It has a message that is still to be sent. Send or remove it first.")
        } else if has(|t| t.harness.goal.is_some() || t.harness.until.is_some()) {
            Some("It is set to keep working. Turn that off first.")
        } else if st.schedules.iter().any(|s| s.target.as_ref().is_some_and(|target| kin.iter().any(|t| t.id == *target))) {
            Some("A scheduled task writes in it. Change that task first.")
        } else if has(|t| t.harness.from.as_ref().is_some_and(|from| from.fork)) {
            Some(FOREIGN)
        } else {
            None
        };
        if let Some(why) = stays {
            return Err(why.into());
        }
        let name = |id: &str| if id.is_empty() { Ok(NO_PROJECT.to_string()) } else { st.project(id).map(|p| p.name.clone()).ok_or("The project is gone") };
        Ok((name(&t.project)?, name(project)?))
    }

    /// Runs git: call it off the UI thread.
    pub fn move_thread(self: &Arc<Self>, thread: &str, project: &str) -> Result<Moved, String> {
        let (from, _) = self.can_move(&self.lock(), thread, project)?;
        if self.runs_foreign_code(thread) {
            return Err(FOREIGN.into());
        }
        if self.unlanded(&[thread.to_string()]).is_err() {
            return Err(format!("It has changes in its own copy that are not in {from} yet. Bring them over first."));
        }
        let ids: Vec<String> = {
            let st = self.lock();
            std::iter::once(thread.to_string()).chain(st.side_chats(thread).map(|t| t.id.clone())).collect()
        };
        ids.iter().for_each(|id| self.ensure_loaded(id));
        let home = self.lock().thread(thread).filter(|t| t.project.is_empty()).and_then(|t| t.cwd.clone());
        let left = home.map(|home| (count_files(Path::new(&home)), home));
        self.update(|st| {
            let (from, to) = self.can_move(st, thread, project)?;
            if !ids.iter().all(|id| st.thread(id).is_some_and(|t| t.loaded)) {
                return Err("This thread is still loading".to_string());
            }
            let mut before = Vec::new();
            for id in &ids {
                let taken = st.threads.iter().any(|t| t.project == project && st.thread(id).is_some_and(|own| own.name == t.name));
                let fresh = taken.then(|| pick_name(st, project));
                let Some(t) = st.thread_mut(id) else { continue };
                before.push(t.clone());
                let started = t.turn > 0 || !t.items.is_empty();
                if started || t.inherited.is_some() {
                    let note = match &left {
                        Some((_, home)) => format!("This conversation began without a project, in {home}, and continues in {to}. The files it made are in {home}, not in this folder."),
                        None => format!("This conversation began in another project, {from}, and continues in {to}. The files it edited are in {from}, not in this folder."),
                    };
                    t.inherited = Some(t.inherited.take().map_or(note.clone(), |old| format!("{note}\n{old}")));
                }
                let (provider, model, effort) = (t.provider, t.model.clone(), t.effort.clone());
                move_to(t, provider, &model, effort.as_deref(), None);
                t.left = None;
                t.project = project.to_string();
                t.approvals = t.approvals.filter(|free| !free);
                t.name = fresh.unwrap_or_else(|| t.name.clone());
                (t.cwd, t.worktree_base, t.imported, t.recall) = (None, None, None, None);
                (t.harness, t.merged, t.settled, t.settled_pull, t.place, t.folder) = (Harness::default(), false, false, 0, 0, None);
                t.touched_paths.clear();
                t.change_trees.clear();
                t.items.iter_mut().for_each(|i| i.snapshot = None);
                if started {
                    let mut notice = Item::new(Kind::Notice, format!("Moved to {to}. {} continues here with a summary.", provider.spoken()));
                    if let Some((count, home)) = left.as_ref().filter(|(count, _)| *count > 0) {
                        notice.text.push_str(&format!(" {} {} {LEFT_BEHIND}", files_word(*count), if *count == 1 { "stays" } else { "stay" }));
                        notice.detail.clone_from(home);
                    }
                    t.items.push(notice);
                }
                self.settle_move(t);
            }
            self.store.save_meta(st);
            Ok(Moved { to: project.to_string(), before })
        })
    }

    pub fn undo_move(&self, moved: &Moved) -> Result<String, String> {
        moved.before.iter().for_each(|t| self.ensure_loaded(&t.id));
        self.update(|st| {
            let untouched = |old: &Thread| st.thread(&old.id).is_some_and(|t| {
                let notice = usize::from(old.turn > 0 || !old.items.is_empty());
                t.loaded && !t.busy() && t.project == moved.to && t.turn == old.turn && t.items.len() == old.items.len() + notice
                    && t.later == old.later && (t.approvals == Some(false) || t.approvals == old.approvals.filter(|free| !free))
            });
            if !moved.before.iter().all(untouched) || !moved.before.iter().all(|old| old.project.is_empty() || st.project(&old.project).is_some_and(|p| !p.archived)) {
                return Err("The thread has changed since it moved, so it stays".to_string());
            }
            for old in &moved.before {
                let Some(t) = st.thread_mut(&old.id) else { continue };
                let rev = t.rev;
                let approvals = if t.approvals == Some(false) { t.approvals } else { old.approvals };
                *t = Thread { rev, touched: t.touched, title: t.title.clone(), pinned: t.pinned, approvals, ..old.clone() };
                self.settle_move(t);
            }
            self.store.save_meta(st);
            Ok(moved.before[0].project.clone())
        })
    }

    fn settle_move(&self, t: &Thread) {
        self.stop_script(&t.id);
        self.kill_agent(&t.id);
        self.save_thread(t);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestDir;
    use super::*;

    struct Two {
        core: Arc<Core>,
        from: String,
        to: String,
        _dir: Arc<TestDir>,
    }

    fn two() -> Two {
        let dir = TestDir::new();
        let core = dir.core();
        let open = |name: &str| {
            let path = dir.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            core.open_project(path.to_str().unwrap())
        };
        let (from, to) = (open("campus"), open("notes"));
        Two { core, from, to, _dir: dir }
    }

    fn talked(core: &Arc<Core>, project: &str, provider: Provider) -> String {
        let id = core.new_thread(project, provider, "default", None);
        core.edit(&id, |t| {
            (t.turn, t.session, t.recall) = (2, Some("old-session".into()), Some("campus hint".into()));
            let mut asked = Item::new(Kind::User, "Open settings from the profile");
            asked.snapshot = Some("abc@def".into());
            t.items.extend([asked, Item::new(Kind::Assistant, "Done, it opens now")]);
            t.touched_paths = vec!["src/profile.rs".into()];
            t.change_trees.insert("src/profile.rs".into(), ("a".into(), "b".into()));
        });
        id
    }

    #[test]
    fn a_moved_thread_starts_fresh_in_the_new_folder_with_a_summary_for_every_provider() {
        for provider in Provider::ALL {
            let Two { core, from, to, _dir } = two();
            let id = talked(&core, &from, provider);
            let side = core.new_thread(&from, provider, "default", None);
            core.edit(&side, |t| t.side_of = Some(id.clone()));
            let moved = core.move_thread(&id, &to).unwrap();
            {
                let st = core.lock();
                let t = st.thread(&id).unwrap();
                assert_eq!((t.project.as_str(), t.provider, t.model.as_str(), &t.session, &t.recall), (to.as_str(), provider, "default", &None, &None));
                assert_eq!(thread_dir(&st, t), st.project(&to).unwrap().path);
                assert_eq!(st.thread(&side).unwrap().project, to, "its side chat goes along");
                let summary = t.handoff.as_deref().unwrap();
                for part in ["Open settings from the profile", "Done, it opens now", "src/profile.rs", "are in campus, not in this folder"] {
                    assert!(summary.contains(part), "{part} missing from {summary}");
                }
                assert!(t.touched_paths.is_empty() && t.change_trees.is_empty() && t.items.iter().all(|i| i.snapshot.is_none()));
                assert_eq!(t.items.last().unwrap().text, format!("Moved to notes. {} continues here with a summary.", provider.spoken()));
            }
            core.store.flush();
            let disk = core.store.load();
            assert_eq!(disk.thread(&id).unwrap().project, to, "the move is saved");

            core.undo_move(&moved).unwrap();
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.project.as_str(), t.session.as_deref(), t.items.len(), &t.handoff), (from.as_str(), Some("old-session"), 2, &None));
            assert_eq!(t.items[0].snapshot.as_deref(), Some("abc@def"));
            assert_eq!(st.thread(&side).unwrap().project, from);
        }
    }

    #[test]
    fn undo_keeps_new_schedules_and_approval_choices_in_their_project() {
        let Two { core, from, to, _dir } = two();
        let id = talked(&core, &from, Provider::Claude);
        core.set_approvals(&id, Some(false));
        let moved = core.move_thread(&id, &to).unwrap();
        core.set_approvals(&id, None);
        assert!(core.undo_move(&moved).is_err());
        assert_eq!(core.lock().thread(&id).unwrap().approvals, None);
        core.set_approvals(&id, Some(false));
        core.send_later(&id, "update notes", vec![], unix_now() + 60, None).unwrap();
        assert!(core.undo_move(&moved).is_err());
        let st = core.lock();
        let t = st.thread(&id).unwrap();
        assert_eq!(t.project, to);
        assert_eq!(t.later[0].text, "update notes");
    }

    #[test]
    fn threads_that_must_stay_are_refused_and_left_alone() {
        let Two { core, from, to, _dir } = two();
        let id = talked(&core, &from, Provider::Claude);
        let worker = core.new_thread(&from, Provider::Claude, "default", Some(&id));
        let stay = |core: &Arc<Core>, why: &str| {
            assert!(core.move_thread(&id, &to).is_err(), "{why}");
            assert_eq!(core.lock().thread(&id).unwrap().project, from, "{why}");
        };
        type Change = fn(&mut Thread, bool);
        let changes: [(&str, Change); 15] = [
            ("working", |t, on| t.status = if on { Status::Running } else { Status::Idle }),
            ("asking", |t, on| t.status = if on { Status::WaitingApproval } else { Status::Idle }),
            ("walled", |t, on| t.walled = on),
            ("fixing a pull request", |t, on| t.harness.pull.fixing = on.then(Default::default)),
            ("one of two attempts", |t, on| t.pair = on.then(|| "x".into())),
            ("archived", |t, on| t.archived = on),
            ("still getting its folder", |t, on| t.worktree_pending = on),
            ("a fix to push", |t, on| t.harness.pull.made = on.then(Default::default)),
            ("watching a pull request", |t, on| t.harness.pull.fix = on),
            ("merging when ready", |t, on| t.harness.pull.merge = on),
            ("sends again later", |t, on| t.resume_at = on.then_some(i64::MAX)),
            ("a message in line", |t, on| t.queue = if on { vec!["next".into()] } else { vec![] }),
            ("a message for later", |t, on| t.later = if on { vec![Default::default()] } else { vec![] }),
            ("works until a time", |t, on| t.harness.until = on.then(|| crate::state::Until { at: i64::MAX, started: 0, mission: "x".into(), idle: 0 })),
            ("on a fork", |t, on| t.harness.from = on.then(|| crate::state::BranchFrom { name: "leo/pr-7".into(), pull: Some(7), fork: true, url: "https://github.com/a/b/pull/7".into(), ticket: String::new() })),
        ];
        for (why, change) in changes {
            core.edit(&id, |t| change(t, true));
            stay(&core, why);
            core.edit(&id, |t| change(t, false));
        }
        core.edit(&worker, |t| t.status = Status::Running);
        stay(&core, "its agent works");
        core.edit(&worker, |t| t.status = Status::Idle);
        assert!(core.move_thread(&worker, &to).is_err() && core.move_thread(&id, &from).is_err() && core.move_thread(&id, "gone").is_err());
        core.edit(&id, |t| t.approvals = Some(true));
        let moved = core.move_thread(&id, &to).unwrap();
        let approvals = || core.lock().thread(&id).unwrap().approvals;
        assert_eq!(approvals(), None, "running freely was meant for the old project");
        core.undo_move(&moved).unwrap();
        assert_eq!(approvals(), Some(true));
        let moved = core.move_thread(&id, &to).unwrap();
        core.edit(&id, |t| t.approvals = Some(false));
        core.undo_move(&moved).unwrap();
        assert_eq!(approvals(), Some(false), "undo never loosens what was tightened since");
        let moved = core.move_thread(&id, &to).unwrap();
        assert_eq!(approvals(), Some(false));
        assert_eq!(core.lock().thread(&worker).unwrap().project, from, "finished agents stay with their files");
        core.edit(&id, |t| t.turn += 1);
        assert!(core.undo_move(&moved).is_err());
        assert_eq!(core.lock().thread(&id).unwrap().project, to, "undo never throws away a newer message");
    }

    #[test]
    fn a_thread_without_a_project_works_in_its_own_folder_and_always_asks() {
        let Two { core, from, _dir, .. } = two();
        let id = core.new_chat(Provider::Claude, "default");
        let home = core.store.chat_home(&id);
        assert!(home.is_dir() && home.starts_with(_dir.0.with_extension(crate::state::CHATS)) && !home.starts_with(core.store.dir()));
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!(thread_dir(&st, t), home.to_string_lossy());
            assert_eq!(st.place(t), Some((NO_PROJECT, false)));
            assert!(!st.autonomous(t) && !t.walled && st.movable(t) && st.snoozable(t));
        }
        assert!(!core.set_approvals(&id, Some(true)), "it can never run freely");
        assert!(core.set_approvals(&id, Some(false)));
        std::fs::remove_dir(&home).unwrap();
        core.keep_home(&id).unwrap();
        assert!(home.is_dir(), "a missing folder is made again before a turn");

        let captain = core.new_thread("", Provider::Claude, "default", None);
        let post = _dir.0.with_extension("captains").join(&captain);
        std::fs::create_dir_all(&post).unwrap();
        core.edit(&captain, |t| (t.walled, t.cwd) = (true, Some(post.to_string_lossy().into_owned())));
        let job = core.new_thread(&from, Provider::Claude, "default", None);
        core.edit(&job, |t| t.walled = true);
        let st = core.lock();
        let real = home.canonicalize().unwrap();
        for walled in [&captain, &job] {
            let walls = st.walls(st.thread(walled).unwrap(), core.store.dir());
            assert!(walls.iter().any(|wall| real.starts_with(wall)), "{walls:?}");
        }
    }

    #[test]
    fn moving_into_a_project_says_which_files_stay_and_undo_brings_the_folder_back() {
        let Two { core, to, _dir, .. } = two();
        let id = core.new_chat(Provider::Codex, "default");
        let home = core.store.chat_home(&id);
        std::fs::create_dir(home.join("notes")).unwrap();
        std::fs::write(home.join("answer.md"), "a").unwrap();
        std::fs::write(home.join("notes/more.md"), "b").unwrap();
        core.edit(&id, |t| {
            t.turn = 1;
            t.items.push(Item::new(Kind::User, "What is a monad"));
        });
        let moved = core.move_thread(&id, &to).unwrap();
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.project.as_str(), t.cwd.as_ref()), (to.as_str(), None));
            let notice = t.items.last().unwrap();
            assert_eq!(notice.text, format!("Moved to notes. Codex continues here with a summary. 2 files stay {LEFT_BEHIND}"));
            assert_eq!(notice.detail, home.to_string_lossy());
        }
        core.undo_move(&moved).unwrap();
        {
            let st = core.lock();
            let t = st.thread(&id).unwrap();
            assert_eq!((t.project.as_str(), t.cwd.as_deref(), t.items.len()), ("", home.to_str(), 1));
        }
        core.move_thread(&id, &to).unwrap();
        core.delete(&id).unwrap();
        assert!(home.join("answer.md").is_file(), "files left behind outlive the moved thread");
    }

    #[test]
    fn deleting_a_thread_without_a_project_deletes_its_folder() {
        let Two { core, _dir, .. } = two();
        let [id, other] = [(); 2].map(|_| core.new_chat(Provider::Claude, "default"));
        let [home, kept] = [&id, &other].map(|id| core.store.chat_home(id));
        std::fs::write(home.join("answer.md"), "a").unwrap();
        core.delete(&id).unwrap();
        for _ in 0..200 {
            if !home.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!home.exists() && kept.is_dir());
    }

    #[test]
    fn files_are_counted_up_to_a_limit() {
        let dir = TestDir::new();
        assert_eq!(count_files(&dir.0.join("gone")), 0);
        dir.file("one", b"");
        assert!(try_count_files(&dir.0.join("one")).is_err());
        dir.file(".DS_Store", b"");
        assert_eq!((count_files(&dir.0), files_word(1), files_word(2), files_word(COUNTED)), (1, "1 file".into(), "2 files".into(), "1000+ files".into()));
    }

    #[test]
    fn unsaved_work_in_its_own_copy_keeps_a_thread_in_place() {
        let Two { core, from, to, _dir } = two();
        let repo = core.lock().project(&from).unwrap().path.clone();
        let git = |dir: &str, args: &[&str]| assert!(Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgSign=false"]).args(args).current_dir(dir).output().unwrap().status.success(), "{args:?}");
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "i"]);
        let copy = format!("{repo}/.leo/worktrees/pr-9-a");
        git(&repo, &["worktree", "add", "-q", "-b", "topic", &copy]);
        std::fs::write(format!("{repo}/.git/worktrees/pr-9-a/leo-branch"), "topic").unwrap();
        let id = talked(&core, &from, Provider::Claude);
        core.edit(&id, |t| t.cwd = Some(copy.clone()));
        let file = format!("{copy}/new.txt");
        std::fs::write(&file, "work").unwrap();
        assert!(matches!(core.move_thread(&id, &to), Err(why) if why.contains("not in campus yet")));
        assert_eq!(core.lock().thread(&id).unwrap().cwd.as_ref(), Some(&copy));
        std::fs::remove_file(&file).unwrap();
        let moved = core.move_thread(&id, &to).unwrap();
        assert!(core.lock().thread(&id).unwrap().cwd.is_none());
        core.undo_move(&moved).unwrap();
        assert_eq!(core.lock().thread(&id).unwrap().cwd.as_ref(), Some(&copy));
    }
}

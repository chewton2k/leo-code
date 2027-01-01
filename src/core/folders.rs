use super::*;

const NAME_LIMIT: usize = 60;
const NEW_FOLDER: &str = "New folder";

#[derive(Clone, Debug, Default)]
pub(crate) struct Refile {
    folder: Option<(usize, Folder)>,
    labels: Vec<(String, Option<String>)>,
}

fn clean_name(name: &str) -> Option<String> {
    let name: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().chars().take(NAME_LIMIT).collect();
    Some(name.trim_end().to_string()).filter(|name| !name.is_empty())
}

impl State {
    pub(crate) fn folder(&self, id: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    pub(crate) fn folder_of(&self, t: &Thread) -> Option<&Folder> {
        t.folder.as_deref().and_then(|id| self.folder(id)).filter(|f| f.project == t.project)
    }

    pub(crate) fn fileable(&self, t: &Thread) -> bool {
        self.project(&t.project).is_some() && t.parent.is_none() && !t.is_side_chat() && !Self::is_captain_lead(t)
    }

    fn relabel(&mut self, ids: Vec<String>, folder: Option<&str>) -> Vec<(String, Option<String>)> {
        let mut labels = Vec::new();
        for id in ids {
            if let Some(t) = self.thread_mut(&id) {
                labels.push((id, std::mem::replace(&mut t.folder, folder.map(str::to_string))));
            }
        }
        labels
    }
}

impl Core {
    pub(crate) fn new_folder(&self, project: &str, thread: Option<&str>) -> Option<String> {
        self.update(|st| {
            st.project(project)?;
            if thread.is_some_and(|id| !st.thread(id).is_some_and(|t| t.project == project && st.fileable(t))) {
                return None;
            }
            let id = uuid::Uuid::new_v4().to_string();
            st.folders.push(Folder { id: id.clone(), project: project.into(), name: NEW_FOLDER.into(), closed: false });
            if let Some(thread) = thread {
                for (thread, _) in st.relabel(st.attempts(thread), Some(&id)) {
                    if let Some(t) = st.thread_mut(&thread) {
                        t.pinned = false;
                    }
                }
            }
            self.store.save_meta(st);
            Some(id)
        })
    }

    pub(crate) fn rename_folder(&self, id: &str, name: &str) {
        let Some(name) = clean_name(name) else { return };
        self.change_folder(id, |f| f.name = name);
    }

    pub(crate) fn close_folder(&self, id: &str, closed: bool) {
        self.change_folder(id, |f| f.closed = closed);
    }

    fn change_folder(&self, id: &str, change: impl FnOnce(&mut Folder)) {
        self.update(|st| {
            if let Some(folder) = st.folders.iter_mut().find(|f| f.id == id) {
                change(folder);
                self.store.save_meta(st);
            }
        });
    }

    pub(crate) fn move_folder(&self, id: &str, beside: &str, after: bool) {
        self.update(|st| {
            let Some(from) = st.folders.iter().position(|f| f.id == id).filter(|_| id != beside) else { return };
            if st.folder(beside).is_none_or(|f| f.project != st.folders[from].project) {
                return;
            }
            let moved = st.folders.remove(from);
            let to = st.folders.iter().position(|f| f.id == beside).map_or(from, |at| at + usize::from(after));
            st.folders.insert(to, moved);
            self.store.save_meta(st);
        });
    }

    pub(crate) fn file_thread(&self, thread: &str, folder: Option<&str>) -> Option<Refile> {
        self.update(|st| {
            let t = st.thread(thread).filter(|t| st.fileable(t))?;
            if folder.is_some_and(|id| st.folder(id).is_none_or(|f| f.project != t.project)) || st.folder_of(t).map(|f| f.id.as_str()) == folder {
                return None;
            }
            let labels = st.relabel(st.attempts(thread), folder);
            if let Some(f) = st.folders.iter_mut().find(|f| Some(f.id.as_str()) == folder) {
                f.closed = false;
            }
            self.store.save_meta(st);
            Some(Refile { folder: None, labels })
        })
    }

    pub(crate) fn remove_folder(&self, id: &str) -> Option<Refile> {
        self.update(|st| {
            let at = st.folders.iter().position(|f| f.id == id)?;
            let folder = st.folders.remove(at);
            let inside = st.threads.iter().filter(|t| t.folder.as_deref() == Some(id)).map(|t| t.id.clone()).collect();
            let labels = st.relabel(inside, None);
            self.store.save_meta(st);
            Some(Refile { folder: Some((at, folder)), labels })
        })
    }

    pub(crate) fn undo_refile(&self, undo: Refile) {
        self.update(|st| {
            if let Some((at, folder)) = undo.folder
                && st.project(&folder.project).is_some() && st.folder(&folder.id).is_none()
            {
                st.folders.insert(at.min(st.folders.len()), folder);
            }
            for (id, label) in undo.labels {
                if let Some(t) = st.thread_mut(&id) {
                    t.folder = label;
                }
            }
            self.store.save_meta(st);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TestDir, thread};
    use super::*;

    fn place(core: &Core, id: &str) -> Option<String> {
        let st = core.lock();
        st.folder_of(st.thread(id).unwrap()).map(|f| f.name.clone())
    }

    #[test]
    fn a_folder_is_only_a_label_and_every_change_to_it_can_be_undone() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let later = core.new_folder(&project, None).unwrap();
        core.rename_folder(&later, "  Later\nideas  ");
        core.rename_folder(&later, " \n ");
        core.close_folder(&later, true);
        let added = core.file_thread(&id, Some(&later)).unwrap();
        assert_eq!(place(&core, &id).as_deref(), Some("Later ideas"));
        assert!(!core.lock().folders[0].closed, "a folder opens for what is put in it");
        assert!(core.file_thread(&id, Some(&later)).is_none());
        core.undo_refile(added);
        assert_eq!(place(&core, &id), None);

        core.file_thread(&id, Some(&later));
        core.store.flush();
        let saved = core.store.load();
        assert_eq!((saved.folders.len(), saved.thread(&id).unwrap().folder.as_deref()), (1, Some(later.as_str())));
        let removed = core.remove_folder(&later).unwrap();
        assert!(core.lock().folders.is_empty() && core.lock().thread(&id).unwrap().folder.is_none());
        core.undo_refile(removed);
        assert_eq!(place(&core, &id).as_deref(), Some("Later ideas"));
        core.update(|st| st.folders.clear());
        assert_eq!(place(&core, &id), None, "a label without its folder is loose");

        core.rename_folder(&core.new_folder(&project, Some(&id)).unwrap(), &"x".repeat(90));
        assert_eq!(place(&core, &id).unwrap().len(), NAME_LIMIT);
    }

    #[test]
    fn folders_stay_in_their_project_and_leave_with_it() {
        let dir = TestDir::new();
        let (core, id) = thread(&dir);
        let project = core.lock().thread(&id).unwrap().project.clone();
        let path = dir.0.join("notes");
        std::fs::create_dir_all(&path).unwrap();
        let notes = core.open_project(path.to_str().unwrap());
        let (own, second, other) = (core.new_folder(&project, None).unwrap(), core.new_folder(&project, None).unwrap(), core.new_folder(&notes, None).unwrap());
        assert!(core.file_thread(&id, Some(&other)).is_none() && core.new_folder(&notes, Some(&id)).is_none());
        let order = || core.lock().folders.iter().map(|f| f.id.clone()).collect::<Vec<_>>();
        core.move_folder(&own, &other, true);
        assert_eq!(order(), [own.clone(), second.clone(), other.clone()]);
        core.move_folder(&own, &second, true);
        assert_eq!(order(), [second.clone(), own.clone(), other.clone()]);

        core.file_thread(&id, Some(&own));
        core.edit(&id, |t| t.items.extend([Item::new(Kind::User, "Hello"), Item::new(Kind::Assistant, "Hi")]));
        let item = core.lock().thread(&id).unwrap().items[1].id.clone();
        let copy = core.fork(&id, &item).unwrap();
        assert_eq!(core.lock().thread(&copy).unwrap().folder.as_deref(), Some(own.as_str()));
        let moved = core.move_thread(&copy, &notes).unwrap();
        assert!(core.lock().thread(&copy).unwrap().folder.is_none());
        core.undo_move(&moved).unwrap();
        assert!(place(&core, &copy).is_some());
        core.remove_project_anyway(&notes);
        assert_eq!(order(), [second, own]);
    }
}

use crate::core::Core;
use crate::git::FileChange;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

const MOST: usize = 5000;

#[derive(Serialize, Deserialize)]
struct Tick {
    key: String,
    at: i64,
}

pub(crate) type Ticks = HashMap<String, i64>;

#[derive(Default)]
pub(crate) struct Viewed(Mutex<HashMap<String, Arc<Ticks>>>);

pub(crate) fn stamp(repo: &str, files: &mut [FileChange]) {
    for f in files {
        f.viewed = key(repo, f);
    }
}

fn key(repo: &str, file: &FileChange) -> String {
    if file.digest == 0 && file.blob.is_empty() {
        return String::new();
    }
    let mut mark = DefaultHasher::new();
    (repo, &file.path, file.digest).hash(&mut mark);
    if file.digest == 0 || file.lines.is_empty() {
        file.blob_key().hash(&mut mark);
    }
    format!("{:016x}", mark.finish())
}

fn read(store: &Store, project: &str) -> Arc<Ticks> {
    let saved: Vec<Tick> = store.read_viewed(project).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    Arc::new(saved.into_iter().map(|tick| (tick.key, tick.at)).collect())
}

impl Viewed {
    pub(crate) fn forget(&self, store: &Store, project: &str) {
        self.0.lock().unwrap().remove(project);
        store.remove_viewed(project);
    }
}

impl Core {
    pub(crate) fn load_viewed(&self, project: &str) -> Arc<Ticks> {
        let main = self.lock().main_project(project).to_owned();
        let mut all = self.viewed.0.lock().unwrap();
        all.entry(main).or_insert_with_key(|main| read(&self.store, main)).clone()
    }

    pub(crate) fn viewed(&self, project: &str) -> Arc<Ticks> {
        let main = self.lock().main_project(project).to_owned();
        self.viewed.0.lock().unwrap().get(&main).cloned().unwrap_or_default()
    }

    pub(crate) fn set_viewed(&self, project: &str, key: &str, on: bool) {
        if key.len() != 16 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return;
        }
        let main = {
            let st = self.lock();
            let main = st.main_project(project);
            if st.project(main).is_none() {
                return;
            }
            main.to_owned()
        };
        let mut all = self.viewed.0.lock().unwrap();
        let ticks = Arc::make_mut(all.entry(main.clone()).or_insert_with_key(|main| read(&self.store, main)));
        if on {
            ticks.insert(key.to_owned(), crate::core::unix_now());
        } else {
            ticks.remove(key);
        }
        let mut saved: Vec<Tick> = ticks.iter().map(|(key, &at)| Tick { key: key.clone(), at }).collect();
        saved.sort_by(|a, b| (b.at, b.key == key, &b.key).cmp(&(a.at, a.key == key, &a.key)));
        for old in saved.drain(MOST.min(saved.len())..) {
            ticks.remove(&old.key);
        }
        if let Ok(bytes) = serde_json::to_vec(&saved) {
            self.store.save_viewed(&main, bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;

    fn project(core: &Arc<Core>, dir: &TestDir) -> String {
        let folder = dir.0.join("app");
        std::fs::create_dir_all(&folder).unwrap();
        core.open_project(folder.to_str().unwrap())
    }

    #[test]
    fn ticks_survive_a_restart_and_leave_with_their_project() {
        let dir = TestDir::new();
        let (a, b) = ("00000000000000aa", "00000000000000bb");
        let id = {
            let core = dir.core();
            let id = project(&core, &dir);
            assert!(core.viewed(&id).is_empty(), "nothing is read from disk while drawing");
            core.set_viewed(&id, a, true);
            core.set_viewed(&id, b, true);
            core.set_viewed(&id, b, false);
            core.set_viewed(&id, "../../state", true);
            core.set_viewed("gone", a, true);
            core.store.flush();
            id
        };
        let core = Core::new(Store::open(dir.0.clone()), || {});
        assert_eq!(core.load_viewed(&id).keys().collect::<Vec<_>>(), [a]);
        assert!(core.viewed(&id).contains_key(a));
        let file = dir.0.join("viewed").join(format!("{id}.json"));
        assert!(file.exists() && !dir.0.join("viewed/gone.json").exists());
        core.remove_project(&id).unwrap();
        core.store.flush();
        assert!(!file.exists());
    }

    #[test]
    fn a_damaged_file_means_nothing_is_ticked_and_the_oldest_ticks_go_first() {
        let dir = TestDir::new();
        let core = dir.core();
        let id = project(&core, &dir);
        std::fs::write(dir.0.join("viewed").join(format!("{id}.json")), "{half").unwrap();
        assert!(core.load_viewed(&id).is_empty());
        let many: Ticks = (0..MOST).map(|n| (format!("{n:016x}"), n as i64 + 1)).collect();
        core.viewed.0.lock().unwrap().insert(id.clone(), Arc::new(many));
        core.set_viewed(&id, "ffffffffffffffff", true);
        let ticks = core.viewed(&id);
        assert_eq!(ticks.len(), MOST);
        assert!(ticks.contains_key("ffffffffffffffff") && ticks.contains_key("0000000000000001") && !ticks.contains_key("0000000000000000"));
    }
}

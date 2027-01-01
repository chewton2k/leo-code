use super::*;
use std::path::PathBuf;

const PER_ROW: usize = 12;
const CANDIDATES: usize = 64;
const LONGEST: usize = 1024;

impl Core {
    pub(crate) fn note_pictures(&self, id: &str, turn: u64, call: &str, output: &str, made: Option<&Path>) {
        let (item, failed, cwd, plan) = {
            let st = self.lock();
            let Some(t) = st.thread(id).filter(|t| t.active_turn(turn)) else { return };
            let Some(item) = t.items.iter().rev().find(|i| i.id == call && i.kind == Kind::Tool && i.done && i.pictures.is_empty()) else { return };
            (item.clone(), item.failed(t.provider), thread_dir(&st, t), st.wall_plan(t, self.store.dir()))
        };
        let walls = std::cell::LazyCell::new(move || plan.find());
        let screenshots = self.store.dir().join("screenshots");
        let (tool, argument) = item.text.split_once(' ').unwrap_or((item.text.as_str(), ""));
        let found = if matches!(tool, "Read" | "NotebookRead" | "View" | "Create") {
            if failed {
                return;
            }
            checked(&cwd, argument, &walls, made, None).into_iter().collect()
        } else {
            let leo = tool.contains("leo_run");
            if !(leo || item.is_command() || tool == "generate_image") {
                return;
            }
            let Some(started) = item.running.and_then(|running| SystemTime::now().checked_sub(running.since.elapsed())) else { return };
            let folders: Vec<PathBuf> = match made {
                _ if leo => vec![screenshots],
                Some(made) if tool == "generate_image" => vec![made.to_path_buf()],
                _ => vec![PathBuf::from(&cwd), std::env::temp_dir(), "/tmp".into()],
            };
            let real: Vec<PathBuf> = folders.iter().filter_map(|folder| folder.canonicalize().ok()).collect();
            let text = format!("{}\n{}\n{output}", item.text, item.detail).replace("\\n", "\n").replace("\\ ", " ");
            let mut found: Vec<Picture> = vec![];
            for path in paths(&text, folders.iter().chain(&real)) {
                if let Some(picture) = checked(&cwd, path, &walls, made, Some((real.as_slice(), started)))
                    && !found.iter().any(|old| old.path == picture.path)
                {
                    found.push(picture);
                }
                if found.len() == PER_ROW {
                    break;
                }
            }
            found
        };
        if !found.is_empty() {
            self.edit_turn(id, turn, |t| {
                if let Some(i) = t.item_mut(call) {
                    i.pictures = found;
                }
            });
        }
    }
}

fn ends_path(c: char) -> bool {
    c.is_whitespace() || "\"'`()<>[]{}|;,=\\".contains(c)
}

fn paths_inside<'a>(text: &'a str, folder: &Path) -> Vec<&'a str> {
    let start = format!("{}/", folder.to_string_lossy().trim_end_matches('/'));
    if start.len() == 1 {
        return vec![];
    }
    text.match_indices(&start).filter_map(|(at, _)| {
        let rest = &text[at..];
        let rest = rest.char_indices().nth(LONGEST).map_or(rest, |(end, _)| &rest[..end]);
        for (end, c) in rest.char_indices().filter(|(end, c)| *end >= start.len() && ends_path(*c)).chain([(rest.len(), '\n')]) {
            let path = rest[..end].trim_end_matches(['.', ':', '!']);
            if crate::ui::is_picture(Path::new(path)) {
                return Some(path);
            }
            if !c.is_whitespace() || c.is_control() {
                break;
            }
        }
        None
    }).take(CANDIDATES).collect()
}

fn paths<'a>(text: &'a str, folders: impl Iterator<Item = &'a PathBuf>) -> Vec<&'a str> {
    let mut found: Vec<&str> = vec![];
    for path in folders.flat_map(|folder| paths_inside(text, folder)) {
        if !found.contains(&path) {
            found.push(path);
        }
    }
    for word in text.split(ends_path) {
        let word = word.trim_end_matches(['.', ':', '!']);
        let word = word.strip_prefix("file://").unwrap_or(word);
        if !word.contains("://") && crate::ui::is_picture(Path::new(word)) && !found.contains(&word) {
            found.push(word);
            if found.len() >= CANDIDATES {
                break;
            }
        }
    }
    found
}

fn checked(cwd: &str, path: &str, walls: &[PathBuf], own: Option<&Path>, command: Option<(&[PathBuf], SystemTime)>) -> Option<Picture> {
    let path = crate::ui::media_resolve(path, cwd);
    if !crate::ui::is_picture(&path) {
        return None;
    }
    let real = path.canonicalize().ok().filter(|real| crate::ui::is_picture(real))?;
    let meta = std::fs::metadata(&real).ok().filter(std::fs::Metadata::is_file)?;
    let time = meta.modified().ok()?;
    if let Some((folders, started)) = command
        && (time < started || !folders.iter().any(|folder| real.starts_with(folder)))
    {
        return None;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let secret = || home.iter().flat_map(|home| SECRETS.map(|name| home.join(name))).any(|secret| real.starts_with(secret.canonicalize().unwrap_or(secret)));
    if walls.iter().any(|wall| real.starts_with(wall))
        || crate::remote::is_secret_rel_path(&real)
        || !own.is_some_and(|own| real.starts_with(own)) && secret()
    {
        return None;
    }
    Some(Picture { path: real.to_str()?.to_owned(), time: millis(time) })
}

pub(crate) fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::TestDir;

    fn row(core: &Core, id: &str, text: &str, output: &str) -> Vec<String> {
        let item = Item { running: Running::now(), ..Item::new(Kind::Tool, text) };
        let call = item.id.clone();
        core.edit(id, |t| {
            (t.turn, t.status) = (1, Status::Running);
            t.items.push(item);
        });
        core.note_pictures(id, 1, &call, output, None);
        let st = core.lock();
        let item = st.thread(id).unwrap().items.iter().find(|i| i.id == call).unwrap();
        item.pictures.iter().map(|p| Path::new(&p.path).file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn a_picture_an_agent_read_or_made_is_kept_as_a_path() {
        let (dir, work) = (TestDir::new(), TestDir::new());
        let old = work.file("old.png", b"old");
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
        let core = dir.core();
        let project = core.open_project(&work.0.to_string_lossy());
        let id = core.new_thread(&project, Provider::Claude, "default", None);
        assert_eq!(row(&core, &id, &format!("Read {old}"), ""), ["old.png"], "reading shows an older file");
        assert_eq!(row(&core, &id, &format!("View {old}"), ""), ["old.png"]);
        assert!(row(&core, &id, "Bash cat", &old).is_empty(), "a command that only names an older picture did not make it");
        let call = Item { running: Running::now(), ..Item::new(Kind::Tool, "Bash make") };
        let key = call.id.clone();
        core.edit(&id, |t| t.items.push(call));
        std::thread::sleep(Duration::from_millis(20));
        let new = work.file("new.png", b"new");
        work.file("wide.jpg", b"new");
        core.note_pictures(&id, 1, &key, &format!("wrote {new}.\nalso \"wide.jpg\" and {new}, https://a.example/b.png gone.png"), None);
        let st = core.lock();
        let kept = &st.thread(&id).unwrap().items.last().unwrap().pictures;
        assert_eq!(kept.iter().map(|p| p.path.rsplit('/').next().unwrap()).collect::<Vec<_>>(), ["new.png", "wide.jpg"]);
        assert!(kept.iter().all(|p| p.time > 0));
        let saved = serde_json::to_string(st.thread(&id).unwrap().items.last().unwrap()).unwrap();
        assert!(serde_json::from_str::<Item>(&saved).unwrap().pictures == *kept);
        assert!(!serde_json::to_string(&Item::new(Kind::Tool, "x")).unwrap().contains("pictures"), "older rows stay as they were");
    }

    #[test]
    fn a_picture_in_a_folder_with_a_space_is_found() {
        let (home, work) = (TestDir::new(), TestDir::new());
        let data = home.0.join("Application Support");
        let core = Core::new(Store::open(data.clone()), || {});
        let folder = work.0.join("My App");
        std::fs::create_dir_all(folder.join("out")).unwrap();
        std::fs::create_dir_all(data.join("screenshots")).unwrap();
        let project = core.open_project(&folder.to_string_lossy());
        let id = core.new_thread(&project, Provider::Claude, "default", None);
        let made = |text: &str, file: &Path, output: &str| {
            let item = Item { running: Running::now(), ..Item::new(Kind::Tool, text) };
            let call = item.id.clone();
            core.edit(&id, |t| {
                (t.turn, t.status) = (1, Status::Running);
                t.items.push(item);
            });
            std::thread::sleep(Duration::from_millis(20));
            std::fs::write(file, b"new").unwrap();
            core.note_pictures(&id, 1, &call, output, None);
            let st = core.lock();
            let item = st.thread(&id).unwrap().items.iter().find(|i| i.id == call).unwrap();
            item.pictures.iter().map(|p| Path::new(&p.path).file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        let shot = data.join("screenshots/shot.png");
        let output = serde_json::json!({ "path": shot }).to_string();
        assert_eq!(made("mcp__leo__leo_run", &shot, &output), ["shot.png"]);
        let plain = folder.join("out/plain.png");
        assert_eq!(made("Bash make", &plain, &format!("wrote {} and more.", plain.display())), ["plain.png"]);
        let spaced = folder.join("out/two words.png");
        let escaped = spaced.to_string_lossy().replace(' ', "\\ ");
        assert_eq!(made(&format!("Bash draw {escaped}"), &spaced, ""), ["two words.png"]);
        assert!(made("mcp__leo__leo_run", &plain, &plain.to_string_lossy()).is_empty(), "leo_run only makes screenshots");
    }

    #[test]
    fn pictures_from_other_folders_walls_and_secret_places_are_left_out() {
        let (dir, work, other) = (TestDir::new(), TestDir::new(), TestDir::new());
        let (mine, walled) = (work.file("mine.png", b"a"), other.file("walled.png", b"a"));
        let core = dir.core();
        let project = core.open_project(&work.0.to_string_lossy());
        core.open_project(&other.0.to_string_lossy());
        let id = core.new_thread(&project, Provider::Claude, "default", None);
        std::fs::create_dir_all(work.0.join(".ssh")).unwrap();
        let hidden = work.file(".ssh/key.png", b"a");
        assert!(row(&core, &id, &format!("Read {hidden}"), "").is_empty());
        let link = work.0.join("link.png");
        std::os::unix::fs::symlink(work.file("notes.txt", b"a"), &link).unwrap();
        assert!(row(&core, &id, &format!("Read {}", link.display()), "").is_empty(), "only real pictures");
        assert!(row(&core, &id, &format!("Read {mine}"), "").len() == 1);
        core.edit(&id, |t| t.walled = true);
        assert!(row(&core, &id, &format!("Read {walled}"), "").is_empty());
        assert!(row(&core, &id, &format!("Read {mine}"), "").len() == 1);
    }
}

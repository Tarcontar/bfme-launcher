//! Keeps a folder in step with a list of files, wherever that list comes from.
//!
//! What was installed is recorded in [`RECORD`] inside the folder. Only files in that record are
//! ever deleted, so everything else in the folder is left alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::util::{self, combine};
use crate::workshop::hashes::{Stamp, stamp};

pub const RECORD: &str = ".bfme-launcher.json";

const MD5_OF_NOTHING: &str = "d41d8cd98f00b204e9800998ecf8427e";

/// A file that belongs in the folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    /// Relative to the folder, in lower case with `/`.
    path: String,
    pub url: String,
    md5: String,
    pub size: i64,
}

impl Wanted {
    /// `name` may use either separator and any case. Fails if it would lead out of the folder.
    pub fn new(name: &str, url: &str, md5: &str, size: i64) -> Result<Self> {
        Ok(Wanted { path: relative(name)?, url: url.into(), md5: md5.to_lowercase(), size: size.max(0) })
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

/// File names come from a server and from the record, and files get written and deleted by them.
fn relative(name: &str) -> Result<String> {
    let path = name.replace('\\', "/").to_lowercase();
    let safe = path.split('/').all(|part| !matches!(part, "" | "." | "..") && !part.contains([':', '\0']));
    if !safe || path == RECORD {
        bail!("'{name}' is not a usable file name.");
    }
    Ok(path)
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Record {
    /// What is installed, for people to read. Empty while an installation is unfinished.
    contents: String,
    files: BTreeMap<String, Installed>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Installed {
    md5: String,
    /// While this matches, the file does not have to be read again to know its MD5.
    stamp: Option<Stamp>,
}

/// What has to happen to a folder. [`Plan::new`] only reads; [`Plan::apply`] makes the changes.
pub struct Plan {
    root: String,
    contents: String,
    record: Record,
    pub download: Vec<Wanted>,
    /// Files that are in the way and were not installed by this program.
    pub replace: Vec<String>,
    /// Files that were installed by this program and are no longer wanted.
    pub remove: Vec<String>,
    /// Every other file in the folder. They stay.
    pub others: Vec<String>,
}

/// Downloads a URL to a path and reports the percentage.
pub type Fetch<'a> = &'a dyn Fn(&str, &str, &mut dyn FnMut(i32)) -> Result<()>;

impl Plan {
    /// Of two files with the same name, the first counts.
    pub fn new(root: &str, contents: &str, files: Vec<Wanted>) -> Result<Self> {
        let record_file = combine(&[root, RECORD]);
        let record: Record = match fs::read(&record_file) {
            Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("{record_file} is damaged"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Record::default(),
            Err(e) => return Err(e).with_context(|| format!("cannot read {record_file}")),
        };
        let mut plan = Plan {
            root: root.into(),
            contents: contents.into(),
            record,
            download: vec![],
            replace: vec![],
            remove: vec![],
            others: vec![],
        };
        for path in plan.record.files.keys() {
            relative(path).with_context(|| format!("{record_file} is damaged"))?;
        }

        let mut seen = BTreeSet::new();
        for file in files {
            if !seen.insert(file.path.clone()) {
                continue;
            }
            let known = plan.record.files.get(&file.path);
            let on_disk = plan.on_disk(&file.path);
            let now = stamp(&on_disk);
            let unchanged = known.is_some_and(|k| k.md5 == file.md5 && k.stamp.is_some() && k.stamp == now);
            if unchanged {
                continue;
            }
            if now.is_some() && util::md5_file(&on_disk) == file.md5 {
                plan.record.files.insert(file.path, Installed { md5: file.md5, stamp: now });
                continue;
            }
            if now.is_some() && known.is_none() {
                plan.replace.push(file.path.clone());
            }
            plan.download.push(file);
        }
        plan.remove = plan.record.files.keys().filter(|p| !seen.contains(*p)).cloned().collect();
        plan.others = files_below(root, "");
        plan.others.retain(|p| !seen.contains(p) && !plan.record.files.contains_key(p) && p != RECORD);
        Ok(plan)
    }

    /// What the folder held before; empty if nothing, or if that is not known.
    pub fn before(&self) -> &str {
        &self.record.contents
    }

    pub fn download_size(&self) -> i64 {
        self.download.iter().map(|f| f.size).sum()
    }

    /// Where a file is, or would go, in the spelling the disk already uses.
    fn on_disk(&self, path: &str) -> String {
        util::resolve_ci(&combine(&[&self.root, path]))
    }

    /// Makes the changes. After an error or an interruption, planning again picks up where it stopped.
    pub fn apply(mut self, fetch: Fetch, progress: &mut dyn FnMut(&Wanted, i32)) -> Result<()> {
        fs::create_dir_all(&self.root).with_context(|| format!("cannot create {}", self.root))?;
        self.record.contents.clear();
        self.save()?;

        for file in std::mem::take(&mut self.download) {
            let target = self.on_disk(&file.path);
            install(&file, &target, fetch, &mut |p| progress(&file, p)).with_context(|| format!("cannot install {}", file.path))?;
            self.record.files.insert(file.path, Installed { md5: file.md5, stamp: stamp(&target) });
            self.save()?;
        }

        for path in std::mem::take(&mut self.remove) {
            let target = self.on_disk(&path);
            match fs::remove_file(&target) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("cannot delete {target}"));
                }
                _ => {}
            }
            // Fails for folders that still hold something, which is where to stop.
            let mut dir = Path::new(&target).parent();
            while let Some(d) = dir.filter(|d| *d != Path::new(&self.root) && fs::remove_dir(d).is_ok()) {
                dir = d.parent();
            }
            self.record.files.remove(&path);
            self.save()?;
        }

        self.record.contents = std::mem::take(&mut self.contents);
        self.save()
    }

    fn save(&self) -> Result<()> {
        let file = combine(&[&self.root, RECORD]);
        let tmp = format!("{file}.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&self.record)?)
            .and_then(|()| fs::rename(&tmp, &file))
            .with_context(|| format!("cannot write {file}"))
    }
}

/// Puts a file in place only once it is complete and has the right MD5.
fn install(file: &Wanted, target: &str, fetch: Fetch, progress: &mut dyn FnMut(i32)) -> Result<()> {
    fs::create_dir_all(util::dir_name(target))?;
    let part = format!("{target}.part");
    if file.md5 == MD5_OF_NOTHING {
        fs::write(&part, [])?;
    } else {
        fetch(&file.url, &part, progress)?;
    }
    if util::md5_file(&part) != file.md5 {
        let _ = fs::remove_file(&part);
        return Err(anyhow!("the download is damaged (wrong MD5): {}", file.url));
    }
    fs::rename(&part, target)?;
    Ok(())
}

/// Every file in the folder, written as in [`Wanted::path`].
fn files_below(root: &str, folder: &str) -> Vec<String> {
    let here = combine(&[root, folder]);
    let path = |p: &String| format!("{folder}{}", util::file_name(p));
    let mut out: Vec<String> = util::list_files(&here).iter().map(|f| path(f).to_lowercase()).collect();
    for dir in util::list_dirs(&here) {
        out.extend(files_below(root, &format!("{}/", path(&dir))));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use md5::{Digest, Md5};

    use super::*;

    /// An empty folder for one test, deleted afterwards.
    struct Dir(String);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("bfme-launcher-folder-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Dir(dir.to_string_lossy().into_owned())
        }
        fn write(&self, path: &str, text: &str) {
            util::ensure_dir(&util::dir_name(&combine(&[&self.0, path])));
            fs::write(combine(&[&self.0, path]), text).unwrap();
        }
        fn read(&self, path: &str) -> Option<String> {
            fs::read_to_string(combine(&[&self.0, path])).ok()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The fake server's files contain their own URL.
    fn file(name: &str, text: &str) -> Wanted {
        Wanted::new(name, text, &util::hex(&Md5::digest(text)), text.len() as i64).unwrap()
    }

    /// Plans and applies; returns the URLs that were fetched.
    fn sync(dir: &Dir, contents: &str, files: Vec<Wanted>) -> Result<Vec<String>> {
        let fetched = RefCell::new(vec![]);
        Plan::new(&dir.0, contents, files)?.apply(
            &|url, to, _| {
                if url == "offline" {
                    bail!("offline");
                }
                fetched.borrow_mut().push(url.to_string());
                Ok(fs::write(to, url)?)
            },
            &mut |_, _| {},
        )?;
        Ok(fetched.into_inner())
    }

    #[test]
    fn installs_then_has_nothing_left_to_do() {
        let dir = Dir::new("install");
        let files = || vec![file(r"Lang\English.big", "en"), file("INI.big", "ini"), file("empty.big", "")];
        assert_eq!(sync(&dir, "v1", files()).unwrap(), ["en", "ini"]);
        assert_eq!(dir.read("lang/english.big").as_deref(), Some("en"));
        assert_eq!(dir.read("empty.big").as_deref(), Some(""));

        let plan = Plan::new(&dir.0, "v1", files()).unwrap();
        assert_eq!(plan.before(), "v1");
        assert!(plan.download.is_empty() && plan.remove.is_empty() && plan.others.is_empty());
    }

    #[test]
    fn switching_removes_only_what_it_installed() {
        let dir = Dir::new("switch");
        sync(&dir, "patched", vec![file("ini.big", "ini"), file("patch/a.big", "a"), file("patch/b.big", "b")]).unwrap();
        dir.write("patch/mine.txt", "mine");
        dir.write("saves/one.sav", "save");
        sync(&dir, "plain", vec![file("ini.big", "ini")]).unwrap();
        assert_eq!(dir.read("patch/a.big"), None);
        assert_eq!(dir.read("patch/mine.txt").as_deref(), Some("mine"));
        assert_eq!(dir.read("saves/one.sav").as_deref(), Some("save"));
        assert_eq!(dir.read("ini.big").as_deref(), Some("ini"));
    }

    #[test]
    fn empty_folders_go_with_their_files() {
        let dir = Dir::new("empty-dirs");
        sync(&dir, "a", vec![file("x/y/a.big", "a"), file("b.big", "b")]).unwrap();
        sync(&dir, "b", vec![file("b.big", "b")]).unwrap();
        assert!(!Path::new(&dir.0).join("x").exists());
        sync(&dir, "nothing", vec![]).unwrap();
        assert!(Path::new(&dir.0).exists());
    }

    #[test]
    fn repairs_changed_and_missing_files() {
        let dir = Dir::new("repair");
        let files = || vec![file("a.big", "aa"), file("b.big", "bb"), file("c.big", "cc")];
        sync(&dir, "v1", files()).unwrap();
        dir.write("a.big", "xx");
        fs::remove_file(combine(&[&dir.0, "b.big"])).unwrap();
        assert_eq!(sync(&dir, "v1", files()).unwrap(), ["aa", "bb"]);
        assert_eq!(dir.read("a.big").as_deref(), Some("aa"));
    }

    #[test]
    fn says_which_foreign_files_are_in_the_way() {
        let dir = Dir::new("foreign");
        dir.write("INI.big", "old");
        dir.write("W3D.big", "w3d");
        dir.write("Sub/Notes.txt", "mine");
        let plan = Plan::new(&dir.0, "v1", vec![file("ini.big", "new"), file("w3d.big", "w3d")]).unwrap();
        assert_eq!(plan.replace, ["ini.big"]);
        assert_eq!(plan.others, ["sub/notes.txt"]);
        assert_eq!(plan.download.len(), 1);
        assert!(plan.remove.is_empty());
    }

    #[test]
    fn a_failed_download_keeps_the_old_file_and_resumes() {
        let dir = Dir::new("resume");
        sync(&dir, "v1", vec![file("a.big", "a1"), file("b.big", "b1")]).unwrap();
        let mut broken = file("b.big", "b2");
        broken.url = "offline".into();
        assert!(sync(&dir, "v2", vec![file("a.big", "a2"), broken]).is_err());
        assert_eq!(dir.read("a.big").as_deref(), Some("a2"));
        assert_eq!(dir.read("b.big").as_deref(), Some("b1"));

        let v2 = || vec![file("a.big", "a2"), file("b.big", "b2")];
        assert_eq!(Plan::new(&dir.0, "v2", v2()).unwrap().before(), "");
        assert_eq!(sync(&dir, "v2", v2()).unwrap(), ["b2"]);
    }

    #[test]
    fn a_damaged_download_is_not_installed() {
        let dir = Dir::new("damaged");
        dir.write("a.big", "old");
        let mut wrong = file("a.big", "right");
        wrong.url = "wrong".into();
        assert!(format!("{:#}", sync(&dir, "v1", vec![wrong]).unwrap_err()).contains("MD5"));
        assert_eq!(dir.read("a.big").as_deref(), Some("old"));
        assert_eq!(dir.read("a.big.part"), None);
    }

    #[test]
    fn the_first_of_two_files_with_one_name_counts() {
        let dir = Dir::new("layers");
        sync(&dir, "v1", vec![file("Data/A.ini", "patch"), file(r"data\a.ini", "base")]).unwrap();
        assert_eq!(dir.read("data/a.ini").as_deref(), Some("patch"));
    }

    #[test]
    fn names_cannot_leave_the_folder() {
        for name in ["../a", r"a\..\..\b", "/etc/a", r"C:\a", "a//b", "", ".", "a:b", RECORD] {
            assert!(Wanted::new(name, "", "", 0).is_err(), "{name}");
        }
        let dir = Dir::new("record");
        dir.write(RECORD, r#"{"contents":"","files":{"../outside":{"md5":"","stamp":null}}}"#);
        assert!(Plan::new(&dir.0, "", vec![]).is_err());
        dir.write(RECORD, "{");
        assert!(Plan::new(&dir.0, "", vec![]).is_err());
    }
}

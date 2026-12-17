//! The `npm ci` snapshots (fac-986): per project under Mork's home, `entries/<key>` each a published `node_modules`
//! tree and `staging/<name>` each one fill's private folders. No wall writes an entry.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::Home;

pub mod key;
#[cfg(test)]
mod tests;
pub mod tree;

pub const MODULES: &str = "node_modules";
const MANIFEST: &str = "manifest.json";
const USED: &str = "used";

/// What names an entry and its tree, kept beside it. The command and settings are in the key alone, as a digest:
/// they may hold a credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub key: String,
    pub files: key::Files,
    /// The published tree's size, which a copy of all of it has too; none before it is published.
    #[serde(default)]
    pub size: tree::Size,
}

/// A committed file put in a fill's staging folder.
pub struct Input {
    pub path: String,
    pub executable: bool,
    pub bytes: Vec<u8>,
}

/// One project's snapshots.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

/// The manifest of the entry at `entry` when it is whole: its own key's, and the first thing an eviction removes.
pub fn manifest(entry: &Path) -> Option<Manifest> {
    let manifest: Manifest = crate::files::read_json(&entry.join(MANIFEST)).ok()??;
    (entry.file_name()?.to_str()? == manifest.key).then_some(manifest)
}

fn remove_entry(entry: &Path) {
    let _ = fs::remove_file(entry.join(MANIFEST));
    let _ = tree::remove(entry);
}

impl Store {
    pub fn new(home: &Home, project: &str) -> Self {
        Self { root: home.snapshots().join(project) }
    }

    fn entries(&self) -> PathBuf {
        self.root.join("entries")
    }

    fn staging(&self) -> PathBuf {
        self.root.join("staging")
    }

    pub fn entry(&self, key: &str) -> PathBuf {
        self.entries().join(key)
    }

    pub fn has(&self, key: &str) -> bool {
        manifest(&self.entry(key)).is_some()
    }

    /// Marks the entry as used now: the least recently used go first.
    pub fn touch(&self, key: &str) {
        let _ = fs::write(self.entry(key).join(USED), "");
    }

    /// A fill's staging folder `name`: `work/` holding `inputs` alone, an empty `home/`, and beside them, where the
    /// fill can't write, the manifest its entry is published with.
    pub fn stage(&self, name: &str, inputs: &[Input], manifest: &Manifest) -> io::Result<PathBuf> {
        let dir = self.staging().join(name);
        let work = dir.join("work");
        fs::create_dir_all(&work)?;
        fs::create_dir(dir.join("home"))?;
        crate::files::write_json(&dir.join(MANIFEST), manifest)?;
        for input in inputs {
            let path = work.join(&input.path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            crate::files::write_whole_mode(&path, &input.bytes, if input.executable { 0o755 } else { 0o644 })?;
        }
        Ok(dir)
    }

    /// Publishes the tree an ended fill left in `staging` as its manifest's entry, by one rename. False when the
    /// key already has an entry, which stays.
    pub fn publish(&self, staging: &Path) -> Result<bool, String> {
        let made = staging.join("work").join(MODULES);
        let size = tree::check(&made)?;
        let entry = staging.join("entry");
        let io = |e: io::Error| format!("{}: {e}", entry.display());
        let staged: Option<Manifest> = crate::files::read_json(&staging.join(MANIFEST)).map_err(io)?;
        let manifest = Manifest { size, ..staged.ok_or("its staging has no manifest")? };
        fs::create_dir(&entry).map_err(io)?;
        fs::rename(&made, entry.join(MODULES)).map_err(io)?;
        fs::write(entry.join(USED), "").map_err(io)?;
        crate::files::write_json(&entry.join(MANIFEST), &manifest).map_err(io)?;
        fs::create_dir_all(self.entries()).map_err(io)?;
        let to = self.entry(&manifest.key);
        if self.has(&manifest.key) {
            return Ok(false);
        }
        match fs::rename(&entry, &to) {
            Ok(()) => return Ok(true),
            Err(_) if self.has(&manifest.key) => return Ok(false),
            Err(_) => {}
        }
        // What an interrupted eviction or a stray file left makes way, then one rename publishes atomically.
        remove_entry(&to);
        match fs::rename(&entry, &to) {
            Ok(()) => Ok(true),
            Err(_) if self.has(&manifest.key) => Ok(false),
            Err(e) => Err(format!("{}: {e}", to.display())),
        }
    }

    /// Removes the least recently used entries beyond `keep`, and before them every entry that is not whole.
    pub fn evict(&self, keep: usize) {
        let Ok(read) = fs::read_dir(self.entries()) else { return };
        let mut entries: Vec<_> = read
            .filter_map(Result::ok)
            .map(|e| {
                let used = fs::metadata(e.path().join(USED)).and_then(|m| m.modified()).ok();
                (manifest(&e.path()).is_none(), std::cmp::Reverse(used), e.path())
            })
            .collect();
        entries.sort();
        let whole = entries.iter().filter(|(broken, ..)| !broken).count();
        for (.., entry) in entries.into_iter().skip(keep.min(whole)) {
            remove_entry(&entry);
        }
    }

    pub fn remove_staging(&self, staging: &Path) {
        if staging.parent() == Some(self.staging().as_path()) {
            let _ = tree::remove(staging);
        }
    }
}

/// Removes one project's entries beyond `keep` and every staging folder not in `live`.
pub fn sweep_project(home: &Home, name: &str, keep: usize, live: &BTreeSet<PathBuf>) {
    let store = Store::new(home, name);
    store.evict(keep);
    let staged = fs::read_dir(store.staging()).into_iter().flatten().filter_map(Result::ok);
    for staging in staged.map(|s| s.path()).filter(|s| !live.contains(s)) {
        let _ = tree::remove(&staging);
    }
}

/// Removes what no project keeps: stores of projects without the table, entries beyond each `keep`, and every
/// staging folder not in `live`.
pub fn sweep(home: &Home, keeps: &std::collections::BTreeMap<String, usize>, live: &BTreeSet<PathBuf>) {
    let Ok(read) = fs::read_dir(home.snapshots()) else { return };
    for project in read.filter_map(Result::ok) {
        let name = project.file_name().to_string_lossy().into_owned();
        sweep_project(home, &name, keeps.get(&name).copied().unwrap_or(0), live);
    }
}

// Daily build pruning keeps active and recent Mork builds while removing confirmed unused
// pre-rename `factory` builds without broadening normal build lookup or selection.

use std::collections::BTreeSet;
use std::fs::{DirEntry, File};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use mork_types::job::JobSpec;

use super::{BuildError, MANIFEST_FORMAT, Manifest, io, manifest, pins};
use crate::files;
use crate::paths::Home;

const MAX_MANIFEST_BYTES: usize = 1 << 20;
const INSTALL_LOCK: &str = ".install.lock";

fn open_install_lock(builds: &Path) -> std::io::Result<File> {
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(builds.join(INSTALL_LOCK))
}

pub(super) fn lock_install(builds: &Path) -> Result<File, BuildError> {
    let lock = open_install_lock(builds).map_err(io(INSTALL_LOCK))?;
    lock.lock().map_err(io(INSTALL_LOCK))?;
    Ok(lock)
}

fn is_staging(dir: &Path) -> bool {
    dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(".tmp-"))
}

// Call only while holding the install lock so a live staging folder is never removed.
pub(super) fn clear_staging(builds: &Path) {
    let Ok(dirs) = files::child_dirs(builds) else { return };
    for dir in dirs.into_iter().filter(|d| is_staging(d)) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

// Removes staging folders left by a killed install, unless another process holds the install lock.
pub(crate) fn sweep_staging(home: &Home) {
    let builds = home.builds();
    let Ok(dirs) = files::child_dirs(&builds) else { return };
    if !dirs.iter().any(|d| is_staging(d)) {
        return;
    }
    let Ok(lock) = open_install_lock(&builds) else { return };
    if lock.try_lock().is_ok() {
        clear_staging(&builds);
    }
}

/// Keeps the running and pinned builds and the two newest others, plus builds in use temporarily.
/// Also removes confirmed unused pre-rename `factory` builds without counting them toward the two newest.
pub(crate) fn prune<'a>(home: &Home, running: &str, reload: Option<&str>, jobs: impl Iterator<Item = &'a JobSpec>) {
    let root = home.builds();
    let Ok(dirs) = files::child_dirs(&root) else { return };
    let Ok(pinned) = pins::read_pin(home) else { return };
    let is_kept = |commit: &str| commit == running || pinned.as_deref() == Some(commit);
    let mut other = Vec::new();
    let mut legacy = Vec::new();
    for dir in &dirs {
        match classify(home, dir) {
            Some(BuildDir::Current(built_ms, commit)) if !is_kept(&commit) => other.push((built_ms, commit)),
            Some(BuildDir::Legacy(commit)) if !is_kept(&commit) => legacy.push(commit),
            _ => {}
        }
    }
    other.sort_unstable_by(|a, b| b.cmp(a));

    let used = Used::new(&root, reload, jobs);
    for (_, commit) in other.into_iter().skip(2) {
        if !used.protects(&commit, "mork") {
            let _ = std::fs::remove_dir_all(root.join(commit));
        }
    }
    for commit in legacy {
        if !used.protects(&commit, "factory") {
            let _ = std::fs::remove_dir_all(root.join(commit));
        }
    }
}

enum BuildDir {
    Current(i64, String),
    Legacy(String),
}

fn classify(home: &Home, dir: &Path) -> Option<BuildDir> {
    if let Some(m) = installed_build(home, dir) {
        return Some(BuildDir::Current(m.built_ms, m.commit));
    }
    legacy_build(dir).map(BuildDir::Legacy)
}

struct Used<'r, 'j> {
    root: &'r Path,
    canonical_root: Option<PathBuf>,
    bins: BTreeSet<&'j Path>,
    resolved: BTreeSet<PathBuf>,
    reload: Option<&'r str>,
    targets: BTreeSet<&'j str>,
}

impl<'r, 'j> Used<'r, 'j> {
    fn new(root: &'r Path, reload: Option<&'r str>, jobs: impl Iterator<Item = &'j JobSpec>) -> Self {
        let mut bins = BTreeSet::new();
        let mut targets = BTreeSet::new();
        for spec in jobs {
            bins.insert(Path::new(&spec.mork_bin));
            targets.extend(spec.env.get("MORK_BUILD_COMMIT").map(String::as_str));
        }
        // The running process and its job specs can name the same build through a symlinked home.
        let resolved = bins.iter().filter_map(|path| path.canonicalize().ok()).collect();
        let canonical_root = root.canonicalize().ok();
        Self { root, canonical_root, bins, resolved, reload, targets }
    }

    fn protects(&self, commit: &str, binary: &str) -> bool {
        let rel = Path::new(commit).join(binary);
        self.reload == Some(commit)
            || self.targets.contains(commit)
            || self.bins.contains(self.root.join(&rel).as_path())
            || self.canonical_root.as_ref().is_some_and(|root| self.resolved.contains(&root.join(&rel)))
    }
}

fn installed_build(home: &Home, dir: &Path) -> Option<Manifest> {
    let name = dir.file_name()?.to_str()?;
    if !dir.join("manifest.json").symlink_metadata().is_ok_and(|m| m.is_file()) {
        return None;
    }
    manifest(home, name).filter(|m| m.commit == name)
}

fn legacy_build(dir: &Path) -> Option<String> {
    let name = dir.file_name()?.to_str()?;
    if !is_commit(name) {
        return None;
    }
    // Open `dir` without following a symlink at `<commit>`, while still allowing a symlinked home.
    let folder = mork_sys::open_beneath(dir, Path::new(".")).ok()?;
    if !has_only_legacy_entries(&folder) || !read_legacy_manifest(&folder, name) {
        return None;
    }
    Some(name.to_owned())
}

fn is_commit(name: &str) -> bool {
    name.len() == 40 && name.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn has_only_legacy_entries(folder: &File) -> bool {
    let Ok(entries) = mork_sys::read_dir_of(folder) else { return false };
    let (mut has_factory, mut has_manifest) = (false, false);
    for entry in entries {
        // Any unreadable entry must skip the directory so it cannot hide an extra entry.
        let Ok(entry) = entry else { return false };
        match entry.file_name().to_str() {
            Some("factory") if !has_factory && is_executable_file(&entry) => has_factory = true,
            Some("manifest.json") if !has_manifest && entry.file_type().is_ok_and(|t| t.is_file()) => {
                has_manifest = true;
            }
            _ => return false,
        }
    }
    has_factory && has_manifest
}

fn is_executable_file(entry: &DirEntry) -> bool {
    entry.file_type().is_ok_and(|t| t.is_file())
        && entry.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn read_legacy_manifest(folder: &File, commit: &str) -> bool {
    let Ok(file) = mork_sys::open_file_beneath(folder, Path::new("manifest.json")) else { return false };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut bytes = Vec::new();
    if file.take(MAX_MANIFEST_BYTES as u64 + 1).read_to_end(&mut bytes).is_err() {
        return false;
    }
    if bytes.len() > MAX_MANIFEST_BYTES {
        return false;
    }
    serde_json::from_slice::<Manifest>(&bytes).is_ok_and(|m| m.format == MANIFEST_FORMAT && m.commit == commit)
}

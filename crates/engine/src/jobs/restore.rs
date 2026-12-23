//! A snapshot's restore inside a checkout's wall (fac-986): the entry copied in as `node_modules` when the
//! checkout's keyed files are the ones it was filled from, else the project's own install.

use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use super::work::{WorkError, git_no_hooks, io_err};
use crate::snapshots::{self, key, tree};

/// The entry a job may copy: its folder as the job sees it, the files it was keyed by and the per-checkout command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restore {
    pub key: String,
    pub entry: String,
    pub files: key::Files,
    pub after: String,
}

// A keyed file the checkout holds as another blob, as no regular file or not at all gives another tree.
fn differs(dir: &Path, path: &str, entry: Option<&String>) -> bool {
    let meta = std::fs::symlink_metadata(dir.join(path));
    match entry {
        None => meta.is_ok(),
        Some(entry) => {
            let hashed = git_no_hooks(dir, &["hash-object", "--no-filters", "--", path]);
            !meta.is_ok_and(|m| m.is_file()) || hashed.ok().as_deref() != Some(key::blob(entry))
        }
    }
}

/// Replaces the checkout's `node_modules` with a copy of the entry, or says why it stays as it was or is gone.
pub(super) fn restore(dir: &Path, r: &Restore) -> Result<(), String> {
    let entry = Path::new(&r.entry);
    let whole = || snapshots::manifest(entry).filter(|m| m.key == r.key);
    let Some(manifest) = whole() else { return Err("its entry is gone or not whole".into()) };
    if let Some((path, _)) = r.files.iter().find(|(path, entry)| differs(dir, path, entry.as_ref())) {
        return Err(format!("the checkout's {path} is not the committed one"));
    }
    let modules = dir.join(snapshots::MODULES);
    let copied = tree::remove(&modules).and_then(|()| tree::copy(&entry.join(snapshots::MODULES), &modules));
    // An eviction removes the manifest before any of the tree, so one still there says the copy read all of it.
    let why = match copied {
        Ok(size) if size != manifest.size => "the copy is not the size of the published tree".to_owned(),
        Ok(_) if whole().is_some() => return Ok(()),
        Ok(_) => "its entry went during the copy".to_owned(),
        Err(e) => format!("the copy failed: {e}"),
    };
    let _ = tree::remove(&modules);
    Err(why)
}

/// The command a checkout runs for its dependencies: the entry's `after` once restored, else `install`. The line it
/// prints is how a hit is told from a fallback.
pub(super) fn command<'a>(dir: &Path, install: &'a str, r: &'a Restore) -> &'a str {
    let cmd = match restore(dir, r) {
        Ok(()) => {
            println!("snapshot {}: restored", r.key);
            &r.after
        }
        Err(why) => {
            println!("snapshot {}: fell back to the install: {why}", r.key);
            install
        }
    };
    let _ = std::io::Write::flush(&mut std::io::stdout());
    cmd
}

/// A clone's install: the restore's command or the install, its output the job's own and its exit the job's.
pub(super) fn install(dir: &Path, install: &str, r: &Restore) -> Result<i32, WorkError> {
    let command = command(dir, install, r);
    let status = Command::new("sh")
        .args(["-c", command])
        .current_dir(dir)
        .stdin(Stdio::null())
        .status()
        .map_err(io_err("the install"))?;
    Ok(status.code().unwrap_or(1))
}

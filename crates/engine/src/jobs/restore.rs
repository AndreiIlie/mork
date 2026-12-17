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

#[cfg(test)]
mod tests {
    // why: a failed fixture or assertion must fail the test.
    #![allow(clippy::unwrap_used)]

    use super::super::work::git;
    use super::*;
    use crate::paths::Home;
    use crate::snapshots::{Manifest, Store};
    use std::fs;

    // A checkout with its keyed files committed, and the entry of key `k` filled from them.
    fn fixture() -> (std::path::PathBuf, std::path::PathBuf, Restore) {
        let temp = std::env::temp_dir().join(format!("snapshot-restore-{}", crate::random::uuid().unwrap()));
        let dir = temp.join("clone");
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]).unwrap();
        fs::write(dir.join("package.json"), "{}").unwrap();
        let blob = git(&dir, &["hash-object", "-w", "package.json"]).unwrap();
        let files: key::Files =
            [("package.json".to_owned(), Some(format!("100644 {blob}"))), ("npm-shrinkwrap.json".to_owned(), None)]
                .into();
        let store = Store::new(&Home::new(temp.join("home")), "p");
        let manifest = Manifest { key: "k".into(), files: files.clone(), size: tree::Size::default() };
        let staging = store.stage("fill", &[], &manifest).unwrap();
        fs::create_dir_all(staging.join("work/node_modules/dep")).unwrap();
        fs::write(staging.join("work/node_modules/dep/index.js"), "dep").unwrap();
        assert_eq!(store.publish(&staging), Ok(true));
        let entry = store.entry("k").display().to_string();
        (temp, dir, Restore { key: "k".into(), entry, files, after: "true".into() })
    }

    #[test]
    fn a_restore_replaces_whatever_node_modules_the_checkout_has() {
        let (temp, dir, r) = fixture();
        fs::create_dir(dir.join("node_modules")).unwrap();
        fs::write(dir.join("node_modules/stale"), "stale").unwrap();
        assert_eq!(restore(&dir, &r), Ok(()));
        assert!(!dir.join("node_modules/stale").exists());
        assert_eq!(fs::read_to_string(dir.join("node_modules/dep/index.js")).unwrap(), "dep");

        // A planted link goes itself, and what it points at stays.
        fs::remove_dir_all(dir.join("node_modules")).unwrap();
        fs::create_dir(temp.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(temp.join("elsewhere"), dir.join("node_modules")).unwrap();
        assert_eq!(restore(&dir, &r), Ok(()));
        assert!(fs::symlink_metadata(dir.join("node_modules")).unwrap().is_dir());
        assert_eq!(fs::read_dir(temp.join("elsewhere")).unwrap().count(), 0);
        assert_eq!(command(&dir, "install", &r), "true");
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn a_checkout_whose_keyed_files_differ_keeps_its_install() {
        let (temp, dir, r) = fixture();
        fs::write(dir.join("npm-shrinkwrap.json"), "{}").unwrap();
        assert!(restore(&dir, &r).unwrap_err().contains("npm-shrinkwrap.json"));
        fs::remove_file(dir.join("npm-shrinkwrap.json")).unwrap();
        fs::write(dir.join("package.json"), "{ }").unwrap();
        assert!(restore(&dir, &r).unwrap_err().contains("package.json"));
        fs::remove_file(dir.join("package.json")).unwrap();
        fs::write(temp.join("same"), "{}").unwrap();
        std::os::unix::fs::symlink(temp.join("same"), dir.join("package.json")).unwrap();
        assert!(restore(&dir, &r).unwrap_err().contains("package.json"));
        assert!(!dir.join("node_modules").exists());
        assert_eq!(command(&dir, "install", &r), "install");
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn an_entry_that_is_gone_or_not_whole_is_never_left_in_the_checkout() {
        let (temp, dir, r) = fixture();
        let entry = Path::new(&r.entry);
        fs::remove_file(entry.join("node_modules/dep/index.js")).unwrap();
        assert!(restore(&dir, &r).unwrap_err().contains("size"));
        assert!(!dir.join("node_modules").exists());
        let other = Restore { key: "other".into(), ..r.clone() };
        assert!(restore(&dir, &other).is_err());
        fs::remove_file(entry.join("manifest.json")).unwrap();
        assert!(restore(&dir, &r).is_err());
        fs::remove_dir_all(entry).unwrap();
        assert!(restore(&dir, &r).is_err());
        fs::remove_dir_all(temp).unwrap();
    }
}

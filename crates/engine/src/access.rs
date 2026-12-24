//! The access folder: where the operator group reaches an engine that runs as another user. It holds the operator's
//! socket and copies of the engine's builds, apart from the private home.

use std::fs::Permissions;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::paths::Home;
use crate::{builds, files};

/// The environment variable that names the folder; unset, only the engine's own user reaches it.
pub const VAR: &str = "MORK_ACCESS";

/// Internal environment variable telling `live-check`'s scratch engine which real access folders to hide.
pub const HIDE_VAR: &str = "MORK_HIDE_ACCESS";

const PUBLISHED: u32 = 0o755;

/// A checked access folder and the group that may use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    // Laid out as a home, so a client whose `MORK_HOME` names it finds the socket and the builds.
    home: Home,
    gid: u32,
}

impl Access {
    /// The folder [`VAR`] names for the engine of `private`, run from `bin`; `None` when unset, an error when its
    /// place, owner or modes would let someone else replace what it holds.
    pub fn from_env(private: &Home, bin: &Path) -> Result<Option<Self>, String> {
        let Some(named) = std::env::var_os(VAR).filter(|v| !v.is_empty()).map(PathBuf::from) else { return Ok(None) };
        check(&named, private, bin).map(Some).map_err(|why| format!("{VAR} {}: {why}", named.display()))
    }

    pub fn home(&self) -> &Home {
        &self.home
    }

    pub fn gid(&self) -> u32 {
        self.gid
    }

    /// Copies `bin`, the running build `commit`, where the group can run it, and points the `mork` link at the copy.
    pub fn publish(&self, commit: &str, bin: &Path) -> io::Result<()> {
        let copy = builds::binary(&self.home, commit);
        for dir in [self.home.builds(), self.home.builds().join(commit)] {
            std::fs::create_dir_all(&dir)?;
            mork_sys::chmod(&dir, PUBLISHED)?;
        }
        // Written whole each time: a dirty build can reuse a commit, and the copy's time orders `prune`.
        files::write_whole_preserving(&copy, &std::fs::read(bin)?, Permissions::from_mode(PUBLISHED))?;
        files::link_whole(&self.home.root().join("mork"), &copy)?;
        self.prune(commit);
        Ok(())
    }

    // The two copies published last stay beside the running one: a client can still be handing over to them.
    fn prune(&self, running: &str) {
        let Ok(dirs) = files::child_dirs(&self.home.builds()) else { return };
        let mut others: Vec<_> = dirs
            .into_iter()
            .filter(|dir| dir.file_name().is_none_or(|name| name != running))
            .map(|dir| (std::fs::metadata(dir.join("mork")).and_then(|m| m.modified()).ok(), dir))
            .collect();
        others.sort_unstable_by(|a, b| b.cmp(a));
        for (_, dir) in others.into_iter().skip(2) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// The access folder the engine of `private` last served, read from its socket's link.
pub fn served(private: &Home) -> Option<PathBuf> {
    std::fs::read_link(private.mork_sock()).ok()?.parent().map(Path::to_path_buf)
}

/// Access folders every wall of `private` must hide: the one it serves, and any named by [`HIDE_VAR`].
pub fn hidden(private: &Home) -> Vec<PathBuf> {
    let from_env = std::env::var_os(HIDE_VAR).into_iter().flat_map(|v| std::env::split_paths(&v).collect::<Vec<_>>());
    let mut paths = Vec::new();
    for path in served(private).into_iter().chain(from_env) {
        push_hidden(&mut paths, private, path);
    }
    paths
}

pub(crate) fn push_hidden(paths: &mut Vec<PathBuf>, private: &Home, path: PathBuf) {
    if !path.is_absolute() {
        return;
    }
    let home = std::fs::canonicalize(private.root()).unwrap_or_else(|_| private.root().to_path_buf());
    let Ok(canon) = std::fs::canonicalize(&path) else { return };
    if canon.is_dir() && !home.starts_with(&canon) && !paths.contains(&canon) {
        paths.push(canon);
    }
}

fn check(named: &Path, private: &Home, bin: &Path) -> Result<Access, String> {
    if !named.is_absolute() {
        return Err("must be an absolute path".into());
    }
    let root = std::fs::canonicalize(named).map_err(|e| e.to_string())?;
    if root.starts_with("/run") {
        return Err("is under /run, where programs may not be allowed to run".into());
    }
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let home = real(private.root());
    if root.starts_with(&home) || home.starts_with(&root) {
        return Err(format!("must be apart from Mork's private home {}", home.display()));
    }
    // Every wall hides the folder, so a wall could not run a binary in it.
    if real(bin).starts_with(&root) {
        return Err(format!("the engine must be started from its own build, not from the copy at {}", bin.display()));
    }
    let gid = check_owners(&root)?;
    Ok(Access { home: Home::new(root), gid })
}

// The folder's group, once no other user can write in it. Whoever can write in a folder above it can swap it whole.
fn check_owners(root: &Path) -> Result<u32, String> {
    let engine = mork_sys::effective_uid();
    for dir in root.ancestors() {
        let at = dir.display();
        let meta = std::fs::metadata(dir).map_err(|e| format!("{at}: {e}"))?;
        if !meta.is_dir() {
            return Err(format!("{at} isn't a folder"));
        }
        if meta.uid() != engine && (dir == root || meta.uid() != 0) {
            return Err(format!("{at} is owned by uid {}, not by the engine's user ({engine})", meta.uid()));
        }
        if meta.mode() & 0o022 != 0 {
            return Err(format!("{at} can be written by its group or others (mode {:o})", meta.mode() & 0o7777));
        }
    }
    std::fs::metadata(root).map(|m| m.gid()).map_err(|e| e.to_string())
}

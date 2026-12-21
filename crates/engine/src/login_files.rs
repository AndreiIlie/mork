//! CLI credentials shared between seat homes. Host-side operations stay under the opened directory.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::{files, paths::Home};

/// A Claude pool's credentials and account files, in its folder [`claude_dir`].
pub const CLAUDE_CREDENTIALS: &str = ".credentials.json";
pub const CLAUDE_CONFIG: &str = ".claude.json";
pub const CODEX: &str = "codex/auth.json";
pub const AGY: &str = "agy/antigravity-oauth-token";
pub const VIBE: &str = "vibe/oidc_tokens.json";

/// A token copy's inode, size and modification time.
pub type Stamp = (u64, u64, i64, i64);

/// The identity of a regular login file beneath `root`: changes on rewrite or atomic rename.
pub fn stamp(root: &Path, rel: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let meta = regular(root, rel).ok()?.metadata().ok()?;
    Some((meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
}

/// A configured Claude pool's login folder, relative to the logins root.
pub fn claude_dir(name: &str) -> PathBuf {
    Path::new("claude").join(name)
}

/// Opens a regular file beneath the root, through no symlink in the relative path.
pub fn regular(root: &Path, rel: &Path) -> io::Result<File> {
    files::regular_file_beneath(root, rel)
}

pub fn read(root: &Path, rel: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    regular(root, rel)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Holds the parent directory open when a seat can change the login path.
pub struct Destination {
    pub(crate) path: PathBuf,
    parent: File,
    name: OsString,
}

impl Destination {
    pub fn new(root: &Path, rel: &Path) -> io::Result<Self> {
        let parent = rel.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let parent = mork_sys::open_beneath(root, parent)?;
        let name = rel.file_name().ok_or_else(|| io::Error::other("missing login file name"))?.into();
        Ok(Self { path: root.join(rel), parent, name })
    }

    fn write_path(&self) -> PathBuf {
        Path::new("/proc/self/fd").join(self.parent.as_raw_fd().to_string()).join(&self.name)
    }

    pub fn replace(&self, bytes: &[u8]) -> io::Result<()> {
        let permissions = match fs::symlink_metadata(self.write_path()) {
            Ok(meta) if meta.is_file() => Some(meta.permissions()),
            Ok(_) => return Err(io::Error::other("expected a regular login file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        self.stage(bytes, permissions)?.commit()
    }

    pub(crate) fn stage(&self, bytes: &[u8], permissions: Option<Permissions>) -> io::Result<Staged<'_>> {
        let temporary = self.write_path().with_extension(crate::random::uuid()?);
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
        let staged = Staged { destination: self, temporary };
        file.write_all(bytes)?;
        if let Some(mode) = permissions {
            file.set_permissions(mode)?;
        }
        file.sync_all()?;
        Ok(staged)
    }
}

pub(crate) struct Staged<'a> {
    destination: &'a Destination,
    temporary: PathBuf,
}

impl Staged<'_> {
    pub(crate) fn commit(self) -> io::Result<()> {
        fs::rename(&self.temporary, self.destination.write_path()).map_err(|e| {
            io::Error::new(e.kind(), format!("could not replace {}: {e}", self.destination.path.display()))
        })
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temporary);
    }
}

/// Publishes the regular file that an interactive login leaves in place of its link.
pub fn publish_codex(home: &Home) -> io::Result<()> {
    let local = home.login_home();
    let rel = Path::new(".codex/auth.json");
    if std::fs::symlink_metadata(local.join(rel))?.is_symlink() {
        return Ok(());
    }
    let logins = home.logins();
    let _writer = codex_lock(&logins, "codex/auth.lock")?;
    let _commit = codex_lock(&logins, "codex/auth.json.lock")?;
    let bytes = read(&local, rel)?;
    Destination::new(&logins, Path::new(CODEX))?.replace(&bytes)?;
    std::fs::remove_file(local.join(rel))?;
    mork_sys::link_beneath(&local, rel, &logins.join(CODEX))
}

fn codex_lock(logins: &Path, name: &str) -> io::Result<File> {
    let file = mork_sys::append_beneath(logins, Path::new(name))?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular Codex lock file"));
    }
    file.lock()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn staged_login_keeps_its_directory_and_cleans_up_on_drop() -> io::Result<()> {
        let root = std::env::temp_dir().join(crate::random::uuid()?);
        let directory = root.join("claude");
        let login = Path::new("claude/.credentials.json");
        fs::create_dir_all(&directory)?;
        fs::write(root.join(login), b"before")?;
        fs::set_permissions(root.join(login), Permissions::from_mode(0o640))?;
        let destination = Destination::new(&root, login)?;
        let original = root.join("original");
        fs::rename(&directory, &original)?;
        fs::create_dir(&directory)?;
        drop(destination.stage(b"discard", None)?);
        assert_eq!(fs::read_dir(&original)?.count(), 1);
        destination.replace(b"after")?;
        let saved = original.join(".credentials.json");
        assert_eq!(fs::read(&saved)?, b"after");
        assert_eq!(fs::metadata(saved)?.permissions().mode() & 0o777, 0o640);
        assert_eq!(fs::read_dir(directory)?.count(), 0);
        fs::remove_dir_all(root)
    }
}

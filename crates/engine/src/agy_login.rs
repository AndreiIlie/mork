//! The shared agy login is authoritative: each home gets a private copy, and only a locked trusted run publishes.

use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::{cli, login_files, paths::Home, seat_homes};

const LOCK: &str = "agy/token.lock";
/// agy's state folder inside a home, which holds its token.
pub const STATE: &str = ".gemini/antigravity-cli";

fn shared(logins: &Path) -> io::Result<Option<Vec<u8>>> {
    match login_files::read(logins, Path::new(login_files::AGY)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io::Error::new(e.kind(), format!("logins/{}: {e}", login_files::AGY))),
    }
}

/// Replaces whatever `dir` holds at agy's token path with a copy of the shared login, or removes it when there is
/// none, and returns the copied bytes. A folder at that path or a link in its parents is refused.
pub fn seed(home: &Home, dir: &Path) -> io::Result<Option<Vec<u8>>> {
    let token = Path::new(cli::agy::TOKEN);
    let bytes = shared(&home.logins())?;
    seat_homes::mkdir(dir, Path::new(STATE))?;
    match &bytes {
        Some(bytes) => {
            // A new file renamed over the name: a hard link planted there never receives the token.
            login_files::Destination::new(dir, token)?.stage(bytes, None)?.commit()?;
        }
        None => mork_sys::remove_beneath(dir, token)?,
    }
    Ok(bytes)
}

/// Whether the bytes are a JSON object whose access and refresh tokens are non-empty strings, at the top level or
/// under `token`.
pub fn usable(bytes: &[u8]) -> bool {
    let filled = |o: &Map<String, Value>| {
        ["access_token", "refresh_token"]
            .iter()
            .all(|k| o.get(*k).and_then(Value::as_str).is_some_and(|s| !s.is_empty()))
    };
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(o)) => filled(&o) || o.get("token").and_then(Value::as_object).is_some_and(filled),
        _ => false,
    }
}

/// A token copy's inode, size and modification time.
pub type Stamp = (u64, u64, i64, i64);

/// The identity of a home's token copy: it changes when agy rewrites the copy or renames a new one over it.
pub fn stamp(dir: &Path) -> Option<Stamp> {
    let meta = login_files::regular(dir, Path::new(cli::agy::TOKEN)).ok()?.metadata().ok()?;
    Some((meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
}

/// A sign-in or usage read in the login home, holding the agy lock from its seed to the removal of its copy.
pub struct Trusted {
    logins: PathBuf,
    login_home: PathBuf,
    seeded: Option<Vec<u8>>,
    _lock: File,
}

impl Trusted {
    /// Waits for the lock, then discards any leftover copy by seeding the login home.
    pub fn begin(home: &Home) -> io::Result<Self> {
        let lock = lock_file(home)?;
        lock.lock()?;
        Self::seeded(home, lock)
    }

    /// As [`Trusted::begin`], or `None` when another trusted run holds the lock.
    pub fn try_begin(home: &Home) -> io::Result<Option<Self>> {
        let lock = lock_file(home)?;
        if !mork_sys::try_lock_exclusive(&lock)? {
            return Ok(None);
        }
        Self::seeded(home, lock).map(Some)
    }

    fn seeded(home: &Home, lock: File) -> io::Result<Self> {
        let mut run = Self { logins: home.logins(), login_home: home.login_home(), seeded: None, _lock: lock };
        std::fs::create_dir_all(&run.login_home)?;
        run.seeded = seed(home, &run.login_home)?;
        Ok(run)
    }

    /// Publishes a usable copy the successful run changed while the shared login still holds what was seeded, and
    /// removes the copy; `true` when the shared login now holds the run's usable copy, published or unchanged.
    pub fn finish(self, succeeded: bool) -> io::Result<bool> {
        if !succeeded {
            return Ok(false);
        }
        let copy = match login_files::read(&self.login_home, Path::new(cli::agy::TOKEN)) {
            Ok(copy) => copy,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(io::Error::new(e.kind(), format!("the agy sign-in's token: {e}"))),
        };
        if !usable(&copy) || shared(&self.logins)? != self.seeded {
            return Ok(false);
        }
        if self.seeded.as_ref() != Some(&copy) {
            login_files::Destination::new(&self.logins, Path::new(login_files::AGY))?.replace(&copy)?;
        }
        Ok(true)
    }
}

impl Drop for Trusted {
    // Runs before the lock field is released, so no other trusted run ever seeds over a copy still in use.
    fn drop(&mut self) {
        let _ = mork_sys::remove_beneath(&self.login_home, Path::new(cli::agy::TOKEN));
    }
}

fn lock_file(home: &Home) -> io::Result<File> {
    let logins = home.logins();
    std::fs::create_dir_all(&logins)?;
    mork_sys::mkdir_beneath(&logins, Path::new("agy"))?;
    let file = mork_sys::append_beneath(&logins, Path::new(LOCK))?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular agy lock file"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    fn fifo(path: &std::path::Path) {
        assert!(std::process::Command::new("mkfifo").arg(path).status().unwrap().success());
    }

    include!("agy_login_tests.rs");
}

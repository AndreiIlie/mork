//! The shared agy login is authoritative: each home gets a private copy, and only a locked trusted run publishes.

use std::io;
use std::path::Path;

use serde_json::{Map, Value};

use crate::{cli, login_files, paths::Home, seat_homes};

const LOCK: &str = "agy/token.lock";
const CLEANUP: [&str; 1] = [cli::agy::TOKEN];
const SPEC: login_files::PrivateLogin = login_files::PrivateLogin {
    label: "agy",
    subdir: "agy",
    shared: login_files::AGY,
    lock: LOCK,
    local: cli::agy::TOKEN,
    cleanup: &CLEANUP,
    seed,
    usable,
};
/// agy's state folder inside a home, which holds its token.
pub const STATE: &str = ".gemini/antigravity-cli";

/// Replaces whatever `dir` holds at agy's token path with a copy of the shared login, or removes it when there is
/// none, and returns the copied bytes. A folder at that path or a link in its parents is refused.
pub fn seed(home: &Home, dir: &Path) -> io::Result<Option<Vec<u8>>> {
    let token = Path::new(cli::agy::TOKEN);
    let bytes = login_files::read_shared(&home.logins(), login_files::AGY)?;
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
pub type Stamp = login_files::Stamp;

/// The identity of a home's token copy: it changes when agy rewrites the copy or renames a new one over it.
pub fn stamp(dir: &Path) -> Option<Stamp> {
    login_files::stamp(dir, Path::new(cli::agy::TOKEN))
}

/// A sign-in or usage read in the login home, holding the agy lock from its seed to the removal of its copy.
pub struct Trusted(login_files::Trusted);

impl Trusted {
    /// Waits for the lock, then discards any leftover copy by seeding the login home.
    pub fn begin(home: &Home) -> io::Result<Self> {
        login_files::Trusted::begin(home, &SPEC).map(Self)
    }

    /// As [`Trusted::begin`], or `None` when another trusted run holds the lock.
    pub fn try_begin(home: &Home) -> io::Result<Option<Self>> {
        login_files::Trusted::try_begin(home, &SPEC).map(|run| run.map(Self))
    }

    /// Publishes a usable copy the successful run changed while the shared login still holds what was seeded, and
    /// removes the copy; `true` when the shared login now holds the run's usable copy, published or unchanged.
    pub fn finish(self, succeeded: bool) -> io::Result<bool> {
        self.0.finish(succeeded)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    fn fifo(path: &std::path::Path) {
        assert!(std::process::Command::new("mkfifo").arg(path).status().unwrap().success());
    }

    include!("agy_login_tests.rs");
}

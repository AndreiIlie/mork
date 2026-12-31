//! Mork's own reads and renewals of Codex's login run on a private copy of it, in a Codex home that no container mounts. Only
//! a renewal publishes its copy, and only while the shared login is still the one it started from.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::container_login::Login;
use crate::login_files::{self, Destination, PrivateLogin, Stamp, Trusted};
use crate::{clock, paths::Home};

const COPY: &str = "auth.json";
const CONFIG: &str = "config.toml";
const SPEC: PrivateLogin = PrivateLogin {
    label: "Codex",
    subdir: "codex",
    shared: login_files::CODEX,
    // Beside the login's folder, which a Codex seat can write in.
    lock: "codex.lock",
    local: COPY,
    cleanup: &[COPY],
    dir,
    seed,
    usable,
};
// Codex's writers hold their locks for one save.
const WRITERS_WAIT: Duration = Duration::from_secs(2);

/// The Codex home of Mork's own runs.
pub fn dir(home: &Home) -> PathBuf {
    home.login_runs().join("codex")
}

/// The copy of a run under way.
pub fn copy(home: &Home) -> io::Result<File> {
    login_files::regular(&dir(home), Path::new(COPY))
}

fn seed(home: &Home, dir: &Path) -> io::Result<Option<Vec<u8>>> {
    let bytes = login_files::read_shared(&home.logins(), login_files::CODEX)?;
    put(dir, COPY, bytes.as_deref())?;
    // The operator's settings for Codex on the login home.
    let config = login_files::read(&home.login_home().join(".codex"), Path::new(CONFIG)).ok();
    put(dir, CONFIG, config.as_deref())?;
    Ok(bytes)
}

fn put(dir: &Path, name: &str, bytes: Option<&[u8]>) -> io::Result<()> {
    match bytes {
        Some(bytes) => Destination::new(dir, Path::new(name))?.stage(bytes, None)?.commit(),
        None => mork_sys::remove_beneath(dir, Path::new(name)),
    }
}

fn usable(bytes: &[u8]) -> bool {
    let renews = |v: &Value| v.pointer("/tokens/refresh_token").and_then(Value::as_str).is_some_and(|t| !t.is_empty());
    Login::codex(bytes).is_some() && serde_json::from_slice(bytes).is_ok_and(|v| renews(&v))
}

/// Starts a usage read on a copy that is never published; none while another run of Mork's holds the login.
pub fn try_read(home: &Home) -> io::Result<Option<Trusted>> {
    Trusted::try_begin(home, &SPEC)
}

/// A renewal of the shared login, on its copy.
pub struct Renewal {
    run: Trusted,
    writers: Vec<File>,
}

impl Renewal {
    /// Everything that publishing needs is open before the refresh token is spent.
    pub fn begin(home: &Home) -> io::Result<Self> {
        let run = try_read(home)?.ok_or_else(|| io::Error::other("another run of Mork's holds its login"))?;
        let open = |name: &&str| login_files::lock_file(&home.logins(), Path::new(name), SPEC.label);
        let writers = login_files::CODEX_WRITERS.iter().map(open).collect::<io::Result<_>>()?;
        Ok(Self { run, writers })
    }

    /// The shared login as the renewal found it.
    pub fn stamp(&self) -> Option<Stamp> {
        self.run.stamp()
    }

    /// The copy as it is now, and whether it is another than the renewal started from.
    pub fn now(&self) -> (Option<Login>, bool) {
        let copy = self.run.read_copy().ok().flatten();
        let changed = copy.as_deref() != self.run.seed();
        (copy.as_deref().and_then(Login::codex), changed)
    }

    /// Publishes a renewed copy unless another login took the shared one's place; whether the shared one now holds it.
    pub fn publish(self) -> io::Result<bool> {
        for file in &self.writers {
            let start = clock::instant();
            while !mork_sys::try_lock_exclusive(file)? {
                if clock::elapsed(start) > WRITERS_WAIT {
                    return Err(io::Error::other("Codex's login is locked by another process"));
                }
                clock::sleep(Duration::from_millis(20));
            }
        }
        self.run.finish(true)
    }
}

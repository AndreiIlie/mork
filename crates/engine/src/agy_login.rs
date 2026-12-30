//! The shared agy login is authoritative: each home gets a private copy, and only a locked trusted run publishes.

use std::io;
use std::path::Path;

use mork_types::state::LoginAccount;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::jobs::{maintenance::Run, renewal};
use crate::{cli, files, login_files, paths::Home, seat_homes};

const LOCK: &str = "agy/token.lock";
const CLEANUP: [&str; 1] = [cli::agy::TOKEN];
const SPEC: login_files::PrivateLogin = login_files::PrivateLogin {
    label: "agy",
    subdir: "agy",
    shared: login_files::AGY,
    lock: LOCK,
    local: cli::agy::TOKEN,
    cleanup: &CLEANUP,
    dir: Home::login_home,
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

// Which refresh token the shared login has, and the first one of its line, as digests. No other file says that a
// token took another's place by a renewal, and not by a sign-in.
const LINE: &str = "agy/line.json";

#[derive(Serialize, Deserialize)]
struct Line {
    token: String,
    line: String,
}

fn text<'a>(o: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    o.get(name).and_then(Value::as_str).filter(|t| !t.is_empty())
}

// The object that holds the tokens: agy's own form has it under `token`.
fn tokens(login: &Map<String, Value>) -> &Map<String, Value> {
    login.get("token").and_then(Value::as_object).unwrap_or(login)
}

/// The account of a login that has a refresh token, by the line it stands in and its email, if it names one.
pub fn account(logins: &Path, login: &Map<String, Value>) -> Option<LoginAccount> {
    let digest = |t: &str| files::sha256_hex(t.as_bytes());
    let token = digest(text(tokens(login), "refresh_token")?);
    let kept = login_files::read(logins, Path::new(LINE)).ok().and_then(|b| serde_json::from_slice::<Line>(&b).ok());
    let line = kept.filter(|k| k.token == token).map_or(token, |k| k.line);
    let email = text(login, "id_token_email").map(|e| digest(&e.trim().to_lowercase()));
    Some(LoginAccount { line, email })
}

fn object(bytes: &[u8]) -> Option<Map<String, Value>> {
    serde_json::from_slice(bytes).ok()
}

impl Trusted {
    /// As [`login_files::Trusted::settle`], for a run of Mork's own, which renews the login and never signs in: a refresh token that
    /// took the seeded one's place stays in its line.
    pub fn renewed(self, home: &Home, succeeded: bool) -> io::Result<login_files::Settled> {
        let copy = if succeeded { self.0.read_copy()?.filter(|c| usable(c)) } else { None };
        if let (Some(was), Some(now)) = (self.0.seed().and_then(object), copy.as_deref().and_then(object)) {
            carry(&home.logins(), &was, &now)?;
        }
        self.0.settle(succeeded)
    }

    /// Has `run` renew the login on the copy, and publishes what it left once its tokens changed.
    pub fn renew(self, home: &Home, run: &Run) -> io::Result<()> {
        let mut login = self.0.seed().and_then(object).ok_or_else(|| io::Error::other("it isn't a JSON object"))?;
        let had = tokens(&login).clone();
        // agy renews by itself only once the access has ended.
        if let Some(t) = login.get_mut("token").and_then(Value::as_object_mut) {
            t.insert("expiry".into(), "2000-01-01T00:00:00Z".into());
        }
        let copy = login_files::Destination::new(&home.login_home(), Path::new(cli::agy::TOKEN))?;
        copy.replace(&serde_json::to_vec(&login)?)?;
        let ended = renewal::agy(run);
        let left = self.0.read_copy()?.filter(|c| usable(c)).as_deref().and_then(object);
        let new = |name| left.as_ref().is_some_and(|l| tokens(l).get(name) != had.get(name));
        // However it ended: the refresh token it had may be spent.
        if !new("access_token") && !new("refresh_token") {
            return ended.and(Err(io::Error::other("agy left no new access")));
        }
        match self.renewed(home, true)?.holds {
            true => Ok(()),
            false => Err(io::Error::other("the login changed meanwhile")),
        }
    }
}

// Before the login is published: a crash between the two then leaves a line that nothing continues, never one that
// another account could be taken for.
fn carry(logins: &Path, was: &Map<String, Value>, now: &Map<String, Value>) -> io::Result<()> {
    let (Some(before), Some(token)) = (account(logins, was), text(tokens(now), "refresh_token")) else { return Ok(()) };
    if text(tokens(was), "refresh_token") == Some(token) {
        return Ok(());
    }
    let line = Line { token: files::sha256_hex(token.as_bytes()), line: before.line };
    login_files::Destination::new(logins, Path::new(LINE))?.replace(&serde_json::to_vec(&line)?)
}

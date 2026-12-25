//! The login a container's turn is handed: its pool's access without the refresh token, and the account it is of, in one
//! file that only the host can write. No type here prints what it holds.

use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{claude_accounts, files, login_files};

// Everything else stays on the host: the refresh token, and other sign-ins the same file may hold.
const FIELDS: [&str; 5] = ["accessToken", "expiresAt", "scopes", "subscriptionType", "rateLimitTier"];

/// A pool's login on the host, without what no container gets.
pub struct Login {
    access: Map<String, Value>,
    pub account: String,
}

/// What a container's login folder holds.
#[derive(Serialize, Deserialize)]
pub struct Handed {
    #[serde(rename = "claudeAiOauth")]
    access: Map<String, Value>,
    pub mork: Turn,
}

/// The turn a login was handed to, and the account that turn runs on to its end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub job: String,
    pub pool: String,
    /// The organization and account, as [`claude_accounts::identity`] gives them.
    pub account: String,
}

impl Login {
    /// The pool's usable login, if it has one.
    pub fn of(logins: &Path, pool: &str) -> Option<Self> {
        let (credentials, account) = claude_accounts::signed_in(logins, pool)?;
        let all = credentials.get("claudeAiOauth")?.as_object()?;
        let access = FIELDS.iter().filter_map(|f| Some(((*f).to_owned(), all.get(*f)?.clone()))).collect();
        Some(Self { access, account: account.id })
    }

    /// When its access ends, in epoch milliseconds.
    pub fn expires_ms(&self) -> Option<i64> {
        self.access.get("expiresAt").and_then(Value::as_i64)
    }

    /// Whether `handed` gives this access already.
    pub fn is_in(&self, handed: &Handed) -> bool {
        self.access == handed.access
    }

    /// Puts it, whole or not at all, into the container's login folder `dir` for `turn`.
    pub fn hand(&self, dir: &Path, turn: &Turn) -> io::Result<()> {
        std::fs::DirBuilder::new().recursive(true).mode(0o755).create(dir)?;
        // The image's user is another user of the host. The folder above is the owner's alone.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
        let bytes = serde_json::to_vec(&Handed { access: self.access.clone(), mork: turn.clone() })?;
        let mode = std::fs::Permissions::from_mode(0o644);
        files::write_whole_preserving(&dir.join(login_files::CLAUDE_CREDENTIALS), &bytes, mode)
    }
}

impl Handed {
    pub fn read(dir: &Path) -> Option<Self> {
        files::read_json(&dir.join(login_files::CLAUDE_CREDENTIALS)).ok().flatten()
    }
}

/// Removes the login folder with all it holds.
pub fn take_back(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

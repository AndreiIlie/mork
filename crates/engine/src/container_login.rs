//! The login a container's turn is handed: its CLI's access without the refresh token, and the account it is of, in one
//! file that only the host can write. No type here prints what it holds.

use std::fmt;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mork_types::config::Cli;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{claude_accounts, encoding, files, login_files};

// Everything else stays on the host: the refresh token, and other sign-ins the same file may hold.
const CLAUDE_FIELDS: [&str; 5] = ["accessToken", "expiresAt", "scopes", "subscriptionType", "rateLimitTier"];
// Where OpenAI's tokens name the account.
const CLAIMS: &str = "https://api.openai.com/auth";

/// Whose login on the host a container's turn runs on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pool {
    Claude(String),
    Codex,
}

/// A pool's login on the host, without what no container gets.
pub struct Login {
    access: Map<String, Value>,
    pub account: String,
    /// When its access ends, in epoch milliseconds.
    pub ends_ms: Option<i64>,
}

/// What a container's login folder holds.
#[derive(Serialize, Deserialize)]
pub struct Handed {
    pub mork: Turn,
    #[serde(flatten)]
    access: Map<String, Value>,
}

/// The turn a login was handed to, and the account that turn runs on to its end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub job: String,
    pub pool: String,
    /// The organization and account, as [`claude_accounts::identity`] gives them; Codex's account and user.
    pub account: String,
}

impl fmt::Display for Pool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Claude(name) => write!(f, "Claude pool `{name}`"),
            Self::Codex => f.write_str("Codex"),
        }
    }
}

impl Pool {
    /// The pool that a CLI's turn runs on; none for a CLI that no container runs, or for Claude without an account.
    pub fn of(cli: Cli, account: Option<&str>) -> Option<Self> {
        match cli {
            Cli::Claude => Some(Self::Claude(account?.to_owned())),
            Cli::Codex => Some(Self::Codex),
            Cli::Agy | Cli::Vibe => None,
        }
    }

    pub fn cli(&self) -> Cli {
        match self {
            Self::Claude(_) => Cli::Claude,
            Self::Codex => Cli::Codex,
        }
    }

    /// The Claude pool's name.
    pub fn account(&self) -> Option<&str> {
        match self {
            Self::Claude(name) => Some(name),
            Self::Codex => None,
        }
    }

    /// The command that signs it in.
    pub fn sign_in(&self) -> String {
        match self {
            Self::Claude(name) => format!("mork login claude {name}"),
            Self::Codex => "mork login codex".into(),
        }
    }

    /// The login's files beneath the logins root.
    pub fn files(&self) -> Vec<PathBuf> {
        match self {
            Self::Claude(name) => [login_files::CLAUDE_CREDENTIALS, login_files::CLAUDE_CONFIG]
                .map(|f| login_files::claude_dir(name).join(f))
                .into(),
            Self::Codex => vec![login_files::CODEX.into()],
        }
    }
}

impl Login {
    /// The pool's usable login, if it has one.
    pub fn of(logins: &Path, pool: &Pool) -> Option<Self> {
        match pool {
            Pool::Claude(name) => Self::of_claude(logins, name),
            Pool::Codex => Self::codex(&login_files::read(logins, Path::new(login_files::CODEX)).ok()?),
        }
    }

    fn of_claude(logins: &Path, pool: &str) -> Option<Self> {
        let (credentials, account) = claude_accounts::signed_in(logins, pool)?;
        let all = credentials.get("claudeAiOauth")?.as_object()?;
        let access: Map<String, Value> =
            CLAUDE_FIELDS.iter().filter_map(|f| Some(((*f).to_owned(), all.get(*f)?.clone()))).collect();
        let ends_ms = access.get("expiresAt").and_then(Value::as_i64);
        Some(Self { access: Map::from_iter([("claudeAiOauth".into(), access.into())]), account: account.id, ends_ms })
    }

    /// The login that Codex's `auth.json` holds: a ChatGPT sign-in alone, as an API key is no login of a container's.
    pub fn codex(bytes: &[u8]) -> Option<Self> {
        let all: Value = serde_json::from_slice(bytes).ok()?;
        if all.get("auth_mode").and_then(Value::as_str).is_some_and(|m| m != "chatgpt") {
            return None;
        }
        let token = |name: &str| all.pointer(&format!("/tokens/{name}"))?.as_str().filter(|t| !t.is_empty());
        let (access, own) = (token("access_token")?, claims(token("id_token")?)?);
        let own = own.get(CLAIMS)?;
        let text = |name: &str| own.get(name).and_then(Value::as_str).filter(|t| !t.is_empty());
        let account = token("account_id").or_else(|| text("chatgpt_account_id"))?;
        let user = text("chatgpt_user_id").or_else(|| text("user_id"))?;
        let shown = json!({"chatgpt_account_id": account, "chatgpt_user_id": user,
            "chatgpt_plan_type": own.get("chatgpt_plan_type")});
        let handed = json!({
            "auth_mode": "chatgpt",
            "tokens": {"id_token": unsigned(&json!({CLAIMS: shown})), "access_token": access, "account_id": account,
                "refresh_token": ""},
            "last_refresh": all.get("last_refresh")?,
        });
        let ends_ms = claims(access).and_then(|c| c.get("exp")?.as_i64()).map(|s| s.saturating_mul(1000));
        Some(Self { access: handed.as_object()?.clone(), account: format!("{account}/{user}"), ends_ms })
    }

    /// Whether `handed` gives this access already.
    pub fn is_in(&self, handed: &Handed) -> bool {
        self.access == handed.access
    }

    /// Puts it, whole or not at all, into the container's login folder `dir` for `turn` of `pool`, alone there.
    pub fn hand(&self, dir: &Path, pool: &Pool, turn: &Turn) -> io::Result<()> {
        std::fs::DirBuilder::new().recursive(true).mode(0o755).create(dir)?;
        // The image's user is another user of the host. The folder above is the owner's alone.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
        // The seat's turn before this one may have run on the other CLI.
        let other = if pool.cli() == Cli::Codex { Cli::Claude } else { Cli::Codex };
        gone(std::fs::remove_file(handed(dir, other)))?;
        let bytes = serde_json::to_vec(&Handed { access: self.access.clone(), mork: turn.clone() })?;
        files::write_whole_preserving(&handed(dir, pool.cli()), &bytes, std::fs::Permissions::from_mode(0o644))
    }
}

impl Handed {
    /// The CLI's login in `dir`.
    pub fn read(dir: &Path, cli: Cli) -> Option<Self> {
        files::read_json(&handed(dir, cli)).ok().flatten()
    }
}

/// The file in `dir` that the CLI reads its login from.
pub fn handed(dir: &Path, cli: Cli) -> PathBuf {
    dir.join(if cli == Cli::Codex { login_files::CODEX_HANDED } else { login_files::CLAUDE_CREDENTIALS })
}

/// Removes the login folder with all it holds.
pub fn take_back(dir: &Path) -> io::Result<()> {
    gone(std::fs::remove_dir_all(dir))
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    removed.or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
}

fn claims(token: &str) -> Option<Value> {
    serde_json::from_slice(&encoding::unbase64url(token.split('.').nth(1)?)?).ok()
}

// Codex reads its account out of an identity token. The real one can be traded for an API key, so it stays on the host.
fn unsigned(claims: &Value) -> String {
    [r#"{"alg":"none"}"#, &claims.to_string(), "unsigned"].map(|part| encoding::base64url(part.as_bytes())).join(".")
}

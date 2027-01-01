//! The login a container's turn is handed: its CLI's access without the refresh token, and the account it is of, in one
//! file that only the host can write. No type here prints what it holds.

use std::fmt;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mork_types::config::Cli;
use mork_types::state::{LoginAccount, SameAccount};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{agy_login, claude_accounts, encoding, files, login_files, vibe_login};

// Everything else stays on the host: the refresh token, and other sign-ins the same file may hold.
const CLAUDE_FIELDS: [&str; 5] = ["accessToken", "expiresAt", "scopes", "subscriptionType", "rateLimitTier"];
const AGY_FIELDS: [&str; 3] = ["access_token", "token_type", "expiry"];
// Where OpenAI's tokens name the account.
const CLAIMS: &str = "https://api.openai.com/auth";

/// Whose login on the host a container's turn runs on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pool {
    Claude(String),
    Codex,
    Agy,
    Vibe,
}

/// A pool's login on the host, without what no container gets.
pub struct Login {
    access: Map<String, Value>,
    pub account: String,
    // The digest of agy's, when its login names one.
    email: Option<String>,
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
    /// The organization and account, as [`crate::cli::limits::claude_account`] reads them; Codex's account and user; the line of
    /// agy's login; the key of Vibe's account, organization and workspace.
    pub account: String,
    /// The digest of the email that agy's login names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

impl fmt::Display for Pool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Claude(name) => write!(f, "Claude pool `{name}`"),
            Self::Codex => f.write_str("Codex"),
            Self::Agy => f.write_str("agy"),
            Self::Vibe => f.write_str("Vibe"),
        }
    }
}

impl Pool {
    /// The pool that a CLI's turn runs on; none for Claude without an account.
    pub fn of(cli: Cli, account: Option<&str>) -> Option<Self> {
        match cli {
            Cli::Claude => Some(Self::Claude(account?.to_owned())),
            Cli::Codex => Some(Self::Codex),
            Cli::Agy => Some(Self::Agy),
            Cli::Vibe => Some(Self::Vibe),
        }
    }

    pub fn cli(&self) -> Cli {
        match self {
            Self::Claude(_) => Cli::Claude,
            Self::Codex => Cli::Codex,
            Self::Agy => Cli::Agy,
            Self::Vibe => Cli::Vibe,
        }
    }

    /// The Claude pool's name.
    pub fn account(&self) -> Option<&str> {
        match self {
            Self::Claude(name) => Some(name),
            Self::Codex | Self::Agy | Self::Vibe => None,
        }
    }

    /// The command that signs it in.
    pub fn sign_in(&self) -> String {
        match self {
            Self::Claude(name) => format!("mork login claude {name}"),
            Self::Codex => "mork login codex".into(),
            Self::Agy => "mork login agy".into(),
            Self::Vibe => "mork login vibe".into(),
        }
    }

    /// The login's files beneath the logins root.
    pub fn files(&self) -> Vec<PathBuf> {
        match self {
            Self::Claude(name) => [login_files::CLAUDE_CREDENTIALS, login_files::CLAUDE_CONFIG]
                .map(|f| login_files::claude_dir(name).join(f))
                .into(),
            Self::Codex => vec![login_files::CODEX.into()],
            Self::Agy => vec![login_files::AGY.into()],
            Self::Vibe => vec![login_files::VIBE.into()],
        }
    }
}

impl Login {
    /// The pool's usable login, if it has one.
    pub fn of(logins: &Path, pool: &Pool) -> Option<Self> {
        match pool {
            Pool::Claude(name) => Self::of_claude(logins, name),
            Pool::Codex => Self::codex(&login_files::read(logins, Path::new(login_files::CODEX)).ok()?),
            Pool::Agy => Self::of_agy(logins),
            Pool::Vibe => Self::of_vibe(logins),
        }
    }

    fn of_claude(logins: &Path, pool: &str) -> Option<Self> {
        let (credentials, account) = claude_accounts::signed_in(logins, pool)?;
        let all = credentials.get("claudeAiOauth")?.as_object()?;
        let access: Map<String, Value> =
            CLAUDE_FIELDS.iter().filter_map(|f| Some(((*f).to_owned(), all.get(*f)?.clone()))).collect();
        let ends_ms = access.get("expiresAt").and_then(Value::as_i64);
        let access = Map::from_iter([("claudeAiOauth".into(), access.into())]);
        Some(Self { access, account: account.id, email: None, ends_ms })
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
        // Without `last_refresh` or `refresh_token`, Codex sends its requests with no login and reports no error (seen on
        // 0.177.3). An empty refresh token is enough.
        let handed = json!({
            "auth_mode": "chatgpt",
            "tokens": {"id_token": unsigned(&json!({CLAIMS: shown})), "access_token": access, "account_id": account,
                "refresh_token": ""},
            "last_refresh": all.get("last_refresh")?,
        });
        let ends_ms = claims(access).and_then(|c| c.get("exp")?.as_i64()).map(|s| s.saturating_mul(1000));
        Some(Self { access: handed.as_object()?.clone(), account: format!("{account}/{user}"), email: None, ends_ms })
    }

    // Only the form with the tokens under `token`: agy reads no other.
    fn of_agy(logins: &Path) -> Option<Self> {
        let all: Map<String, Value> =
            serde_json::from_slice(&login_files::read(logins, Path::new(login_files::AGY)).ok()?).ok()?;
        let token = all.get("token")?.as_object()?;
        token.get("access_token").and_then(Value::as_str).filter(|t| !t.is_empty())?;
        let LoginAccount { line, email } = agy_login::account(logins, &all)?;
        let kept: Map<String, Value> =
            AGY_FIELDS.iter().filter_map(|f| Some(((*f).to_owned(), token.get(*f)?.clone()))).collect();
        let mut access = Map::from_iter([("token".to_owned(), kept.into())]);
        access.extend(all.get("auth_method").map(|m| ("auth_method".to_owned(), m.clone())));
        let ends_ms = agy_ends_ms(&access);
        Some(Self { access, account: line, email, ends_ms })
    }

    fn of_vibe(logins: &Path) -> Option<Self> {
        let login = vibe_login::reduced(&vibe_login::shared(logins).ok()??)?;
        Some(Self { access: login.store, account: login.identity.key(), email: None, ends_ms: login.ends_ms })
    }

    pub fn agy_account(&self) -> LoginAccount {
        LoginAccount { line: self.account.clone(), email: self.email.clone() }
    }

    /// The turn of `job` that is handed this login of `pool`.
    pub fn turn(&self, job: String, pool: &Pool) -> Turn {
        let name = pool.account().unwrap_or(pool.cli().as_str()).to_owned();
        Turn { job, pool: name, account: self.account.clone(), email: self.email.clone() }
    }

    /// Whether this login of `pool` is still of the account that the turn began on.
    pub fn still(&self, pool: &Pool, turn: &Turn) -> SameAccount {
        if *pool == Pool::Agy {
            return self.agy_account().same(&LoginAccount { line: turn.account.clone(), email: turn.email.clone() });
        }
        if self.account == turn.account { SameAccount::Yes } else { SameAccount::No }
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
        // The seat's turn before this one may have run on another CLI.
        for other in [Cli::Claude, Cli::Codex, Cli::Agy, Cli::Vibe].into_iter().filter(|cli| *cli != pool.cli()) {
            gone(std::fs::remove_file(handed(dir, other)))?;
        }
        let bytes = serde_json::to_vec(&Handed { access: self.access.clone(), mork: turn.clone() })?;
        files::write_whole_preserving(&handed(dir, pool.cli()), &bytes, std::fs::Permissions::from_mode(0o644))
    }
}

impl Handed {
    /// The CLI's login in `dir`.
    pub fn read(dir: &Path, cli: Cli) -> Option<Self> {
        files::read_json(&handed(dir, cli)).ok().flatten()
    }

    /// The store that Vibe reads, without what Mork adds for itself.
    pub fn vibe_store(&self) -> io::Result<Vec<u8>> {
        Ok(serde_json::to_vec(&self.access)?)
    }

    /// When agy's access in it ends, in epoch milliseconds.
    pub fn agy_ends_ms(&self) -> Option<i64> {
        agy_ends_ms(&self.access)
    }
}

/// The file in `dir` that the CLI reads its login from.
pub fn handed(dir: &Path, cli: Cli) -> PathBuf {
    dir.join(handed_name(cli))
}

/// That file's name.
pub fn handed_name(cli: Cli) -> &'static str {
    match cli {
        Cli::Codex => login_files::CODEX_HANDED,
        Cli::Agy => login_files::AGY_HANDED,
        Cli::Vibe => login_files::VIBE_HANDED,
        Cli::Claude => login_files::CLAUDE_CREDENTIALS,
    }
}

/// Why agy's login on this host can't be handed to a container, and what to do about it.
pub fn agy_unusable(logins: &Path) -> String {
    let sign_in = Pool::Agy.sign_in();
    match login_files::read_shared(logins, login_files::AGY) {
        Ok(None) => format!("agy isn't signed in on this host. Run `{sign_in}`"),
        Ok(Some(bytes)) if agy_login::usable(&bytes) => {
            format!("agy's login on this host is in a form that agy no longer reads. Run `{sign_in}`")
        }
        _ => format!("agy's login on this host can't be used. Run `{sign_in}`"),
    }
}

fn agy_ends_ms(access: &Map<String, Value>) -> Option<i64> {
    let expiry = access.get("token")?.get("expiry")?.as_str()?;
    mork_core::state::names::rfc3339_ms(expiry)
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

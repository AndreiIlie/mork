//! The shared Vibe OIDC login is authoritative: each home gets a private copy, and only a locked trusted run publishes.

use std::fmt;
use std::io;
use std::path::Path;

use mork_types::usage::VibeIdentity;
use serde_json::{Map, Value};

use crate::{login_files, paths::Home, seat_homes};

const LOCK: &str = "vibe/token.lock";
const CLEANUP: [&str; 2] = [TOKEN, DOTENV];
const SPEC: login_files::PrivateLogin = login_files::PrivateLogin {
    label: "Vibe",
    subdir: "vibe",
    shared: login_files::VIBE,
    lock: LOCK,
    local: TOKEN,
    cleanup: &CLEANUP,
    dir: Home::login_home,
    seed,
    usable,
};
const ENTRY_KEY: &str = "cli-oidc:v1:tokens";
const AUTH_MECHANISM_BYTES: &[u8] = b"{\"version\":1,\"mechanism\":\"oidc\",\"source\":\"explicit\"}\n";

/// Vibe's state folder inside a home, which holds its OIDC token store.
pub const STATE: &str = ".vibe";
/// Vibe's file-mode OIDC token store path inside a home.
pub const TOKEN: &str = ".vibe/oidc_tokens.json";
/// Vibe's persisted CLI authentication mechanism file inside a home.
pub const AUTH_MECHANISM: &str = ".vibe/auth_mechanism.json";
/// Vibe's dotenv file inside a home, removed on seed and trusted drop so API keys never hijack OIDC.
pub const DOTENV: &str = ".vibe/.env";
/// Minimal per-seat Vibe config disabling MCP/connectors and applying `context_cap`.
pub const CONFIG: &str = ".vibe/config.toml";

/// Persisted organization and workspace recorded inside Vibe's OIDC token bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTenant {
    pub organization_id: String,
    pub workspace_id: String,
    pub selection: String,
}

/// Parsed fields from Vibe's file-mode OIDC token bundle; `Debug` redacts the token secret.
#[derive(Clone, PartialEq, Eq)]
pub struct OidcBundle {
    pub issuer: String,
    pub client_id: String,
    pub audience: String,
    pub subject: String,
    pub id_token: String,
    pub tenant: Option<StoredTenant>,
}

impl fmt::Debug for OidcBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OidcBundle")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("audience", &self.audience)
            .field("subject", &self.subject)
            .field("id_token", &"<redacted>")
            .field("tenant", &self.tenant)
            .finish()
    }
}

/// Reads the shared Vibe OIDC token file beneath `logins`, or `None` when absent.
pub fn shared(logins: &Path) -> io::Result<Option<Vec<u8>>> {
    login_files::read_shared(logins, login_files::VIBE)
}

/// A stable fingerprint of the shared Vibe OIDC token file, or `None` when absent or non-regular.
pub fn shared_stamp(logins: &Path) -> Option<String> {
    login_files::stamp(logins, Path::new(login_files::VIBE)).map(fingerprint)
}

/// A login file's stamp as [`shared_stamp`] writes it.
pub fn fingerprint((ino, len, mtime, nsec): login_files::Stamp) -> String {
    format!("{ino}:{len}:{mtime}:{nsec}")
}

/// The identity of a home's Vibe OIDC token copy: changes when Vibe rewrites or replaces it.
pub fn stamp(dir: &Path) -> Option<login_files::Stamp> {
    login_files::stamp(dir, Path::new(TOKEN))
}

fn non_empty_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn parse_tenant(raw: Option<&Value>) -> Option<Option<StoredTenant>> {
    let Some(val) = raw.filter(|v| !v.is_null()) else { return Some(None) };
    let obj = val.as_object()?;
    let organization_id = non_empty_str(obj, "organization_id")?.to_owned();
    let workspace_id = match obj.get("workspace_id") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(_) => return None,
    };
    let selection = match obj.get("selection") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return None,
    };
    Some(Some(StoredTenant { organization_id, workspace_id, selection }))
}

/// Parses a Vibe `FileTokenStore` v1 payload carrying a usable CLI OIDC token bundle.
pub fn parse_bundle(bytes: &[u8]) -> Option<OidcBundle> {
    let top = serde_json::from_slice::<Value>(bytes).ok()?;
    let top_obj = top.as_object()?;
    if top_obj.get("version").and_then(Value::as_u64) != Some(1) {
        return None;
    }
    let raw_entry = top_obj.get("entries")?.as_object()?.get(ENTRY_KEY)?.as_str()?;
    let inner = serde_json::from_str::<Value>(raw_entry).ok()?;
    let o = inner.as_object()?;
    if o.get("version").and_then(Value::as_u64) != Some(1) {
        return None;
    }
    let _access = non_empty_str(o, "access_token")?;
    let _refresh = non_empty_str(o, "refresh_token")?;
    Some(OidcBundle {
        issuer: non_empty_str(o, "issuer")?.to_owned(),
        client_id: non_empty_str(o, "client_id")?.to_owned(),
        audience: non_empty_str(o, "audience")?.to_owned(),
        subject: non_empty_str(o, "subject")?.to_owned(),
        id_token: non_empty_str(o, "id_token")?.to_owned(),
        tenant: parse_tenant(o.get("tenant"))?,
    })
}

/// Whether `bytes` is a usable Vibe file-mode OIDC token store with access, refresh, and ID tokens.
pub fn usable(bytes: &[u8]) -> bool {
    parse_bundle(bytes).is_some()
}

/// Whether `bytes` belongs to `expected`'s account, organization, and workspace with persisted tenant binding.
pub fn matches_identity(bytes: &[u8], expected: &VibeIdentity) -> bool {
    if !expected.is_valid() {
        return false;
    }
    let Some(bundle) = parse_bundle(bytes) else { return false };
    let Some(tenant) = &bundle.tenant else { return false };
    bundle.subject == expected.account_id
        && tenant.organization_id == expected.organization_id
        && tenant.workspace_id == expected.workspace_id
}

/// Extracts secret token strings (`access_token`, `refresh_token`, `id_token`) from all entries in a Vibe token store.
pub fn secret_tokens(bytes: &[u8]) -> Vec<String> {
    let Ok(Value::Object(top)) = serde_json::from_slice::<Value>(bytes) else { return Vec::new() };
    let Some(entries) = top.get("entries").and_then(Value::as_object) else { return Vec::new() };
    let mut out = Vec::new();
    for raw in entries.values().filter_map(Value::as_str) {
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(raw) else { continue };
        for key in ["access_token", "refresh_token", "id_token"] {
            if let Some(val) = obj.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                out.push(val.to_owned());
            }
        }
    }
    out
}

fn write_home_copy(dir: &Path, bytes: Option<&[u8]>) -> io::Result<()> {
    let token = Path::new(TOKEN);
    seat_homes::mkdir(dir, Path::new(STATE))?;
    match bytes {
        Some(bytes) => {
            // A new file renamed over the name: a hard link planted there never receives the token.
            login_files::Destination::new(dir, token)?.stage(bytes, None)?.commit()?;
        }
        None => mork_sys::remove_beneath(dir, token)?,
    }
    login_files::Destination::new(dir, Path::new(AUTH_MECHANISM))?.stage(AUTH_MECHANISM_BYTES, None)?.commit()?;
    mork_sys::remove_beneath(dir, Path::new(DOTENV))?;
    Ok(())
}

/// Replaces `dir`'s Vibe token copy with the shared login (or removes it when absent), sets OIDC auth mechanism, and
/// removes any `.vibe/.env`. Refuses folders at the token path or symlinks in its parents.
pub fn seed(home: &Home, dir: &Path) -> io::Result<Option<Vec<u8>>> {
    let bytes = shared(&home.logins())?;
    write_home_copy(dir, bytes.as_deref())?;
    Ok(bytes)
}

/// Writes a minimal `.vibe/config.toml` inside `dir` disabling MCP/connectors and setting `auto_compact_threshold`.
pub fn write_seat_config(dir: &Path, context_cap: Option<u64>) -> io::Result<()> {
    seat_homes::mkdir(dir, Path::new(STATE))?;
    let toml = crate::cli::vibe::seat_config_toml(context_cap);
    login_files::Destination::new(dir, Path::new(CONFIG))?.stage(toml.as_bytes(), None)?.commit()?;
    Ok(())
}

/// Seeds `dir` only if the shared Vibe login exists and matches `expected`; fails closed without writing otherwise.
pub fn seed_for_identity(home: &Home, dir: &Path, expected: &VibeIdentity) -> io::Result<Vec<u8>> {
    let bytes = shared(&home.logins())?.ok_or_else(|| io::Error::other("no shared Vibe OIDC login"))?;
    if !matches_identity(&bytes, expected) {
        return Err(io::Error::other("shared Vibe login identity changed before launch"));
    }
    write_home_copy(dir, Some(&bytes))?;
    Ok(bytes)
}

/// A sign-in or billing read in `login_home`, holding the Vibe lock from its seed until its copy is removed.
pub struct Trusted(login_files::Trusted);

impl Trusted {
    /// Waits for the Vibe lock, then discards any leftover copy by seeding `login_home`.
    pub fn begin(home: &Home) -> io::Result<Self> {
        login_files::Trusted::begin(home, &SPEC).map(Self)
    }

    /// As [`Trusted::begin`], or `None` when another trusted run holds the lock.
    pub fn try_begin(home: &Home) -> io::Result<Option<Self>> {
        login_files::Trusted::try_begin(home, &SPEC).map(|run| run.map(Self))
    }

    /// Reads the current regular token copy inside `login_home`, or `None` when absent.
    pub fn read_copy(&self) -> io::Result<Option<Vec<u8>>> {
        self.0.read_copy()
    }

    /// Publishes a usable copy the successful run changed while the shared login still holds what was seeded;
    /// `true` when the shared login now holds the run's usable copy (published or unchanged).
    pub fn finish(self, succeeded: bool) -> io::Result<bool> {
        self.0.finish(succeeded)
    }

    /// The shared login as the run found it.
    pub fn stamp(&self) -> Option<login_files::Stamp> {
        self.0.stamp()
    }

    /// As [`login_files::Trusted::settle`].
    pub fn settle(self, succeeded: bool) -> io::Result<login_files::Settled> {
        self.0.settle(succeeded)
    }
}

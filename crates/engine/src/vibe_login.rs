//! The shared Vibe OIDC login is authoritative: each home gets a private copy, and only a locked trusted run publishes.

use std::fmt;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use mork_types::usage::VibeIdentity;
use serde_json::{Map, Value};

use crate::{login_files, paths::Home, seat_homes};

const LOCK: &str = "vibe/token.lock";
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
    match login_files::read(logins, Path::new(login_files::VIBE)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io::Error::new(e.kind(), format!("logins/{}: {e}", login_files::VIBE))),
    }
}

/// A stable fingerprint of the shared Vibe OIDC token file, or `None` when absent or non-regular.
pub fn shared_stamp(logins: &Path) -> Option<String> {
    let (ino, len, mtime, nsec) = login_files::stamp(logins, Path::new(login_files::VIBE))?;
    Some(format!("{ino}:{len}:{mtime}:{nsec}"))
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

/// Whether `bytes` belongs to `expected`'s account, and matches its tenant when persisted.
pub fn matches_identity(bytes: &[u8], expected: &VibeIdentity) -> bool {
    if !expected.is_valid() {
        return false;
    }
    let Some(bundle) = parse_bundle(bytes) else { return false };
    if bundle.subject != expected.account_id {
        return false;
    }
    match &bundle.tenant {
        None => true,
        Some(t) => {
            t.organization_id == expected.organization_id
                && (t.workspace_id.is_empty() || t.workspace_id == expected.workspace_id)
        }
    }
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
pub struct Trusted {
    logins: PathBuf,
    login_home: PathBuf,
    seeded: Option<Vec<u8>>,
    _lock: File,
}

impl Trusted {
    /// Waits for the Vibe lock, then discards any leftover copy by seeding `login_home`.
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

    /// Reads the current regular token copy inside `login_home`, or `None` when absent.
    pub fn read_copy(&self) -> io::Result<Option<Vec<u8>>> {
        match login_files::read(&self.login_home, Path::new(TOKEN)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io::Error::new(e.kind(), format!("the Vibe sign-in's token: {e}"))),
        }
    }

    /// Publishes a usable copy the successful run changed while the shared login still holds what was seeded;
    /// `true` when the shared login now holds the run's usable copy (published or unchanged).
    pub fn finish(self, succeeded: bool) -> io::Result<bool> {
        if !succeeded {
            return Ok(false);
        }
        let Some(copy) = self.read_copy()? else { return Ok(false) };
        if !usable(&copy) || shared(&self.logins)? != self.seeded {
            return Ok(false);
        }
        if self.seeded.as_ref() != Some(&copy) {
            login_files::Destination::new(&self.logins, Path::new(login_files::VIBE))?.replace(&copy)?;
        }
        Ok(true)
    }
}

impl Drop for Trusted {
    // Runs before the lock field is released, so no other trusted run seeds over a copy still in use.
    fn drop(&mut self) {
        let _ = mork_sys::remove_beneath(&self.login_home, Path::new(TOKEN));
        let _ = mork_sys::remove_beneath(&self.login_home, Path::new(DOTENV));
    }
}

fn lock_file(home: &Home) -> io::Result<File> {
    let logins = home.logins();
    std::fs::create_dir_all(&logins)?;
    mork_sys::mkdir_beneath(&logins, Path::new("vibe"))?;
    let file = mork_sys::append_beneath(&logins, Path::new(LOCK))?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular Vibe lock file"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    // why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
    #![allow(clippy::unwrap_used)]

    use std::fs;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use serde_json::json;

    use super::*;

    fn fifo(path: &Path) {
        assert!(std::process::Command::new("mkfifo").arg(path).status().unwrap().success());
    }

    fn bundle_bytes(subject: &str, suffix: &str, tenant: Option<(&str, &str)>) -> Vec<u8> {
        let mut inner = json!({
            "version": 1,
            "issuer": "https://auth.mistral.ai",
            "client_id": "829da7e7-628f-4795-829a-8cca609c76d4",
            "audience": "https://api.mistral.ai",
            "subject": subject,
            "access_token": format!("fake-vibe-access-{suffix}"),
            "refresh_token": format!("fake-vibe-refresh-{suffix}"),
            "id_token": format!("fake-vibe-id-{suffix}"),
            "expires_at": 1_900_000_000.0
        });
        if let Some((org, ws)) = tenant {
            inner["tenant"] = json!({"selection": "", "organization_id": org, "workspace_id": ws});
        }
        json!({"version": 1, "entries": {ENTRY_KEY: inner.to_string()}}).to_string().into_bytes()
    }

    struct Rig {
        root: PathBuf,
        home: Home,
    }

    impl Rig {
        fn new(shared: Option<&[u8]>) -> Self {
            let root = std::env::temp_dir().join(crate::random::uuid().unwrap());
            let home = Home::new(root.join("mork"));
            fs::create_dir_all(home.logins().join("vibe")).unwrap();
            fs::create_dir_all(home.login_home()).unwrap();
            let rig = Self { root, home };
            if let Some(bytes) = shared {
                fs::write(rig.shared(), bytes).unwrap();
            }
            rig
        }
        fn shared(&self) -> PathBuf {
            self.home.logins().join(login_files::VIBE)
        }
        fn copy(&self) -> PathBuf {
            self.home.login_home().join(TOKEN)
        }
        fn seat(&self, name: &str) -> PathBuf {
            let dir = self.root.join(name);
            fs::create_dir_all(dir.join(STATE)).unwrap();
            dir
        }
        fn run(&self, wrote: Option<&[u8]>, rename: bool, succeeded: bool) -> io::Result<bool> {
            let run = Trusted::begin(&self.home)?;
            if let Some(bytes) = wrote {
                if rename {
                    let tmp = self.copy().with_extension("tmp");
                    fs::write(&tmp, bytes)?;
                    fs::rename(tmp, self.copy())?;
                } else {
                    fs::write(self.copy(), bytes)?;
                }
            }
            run.finish(succeeded)
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn seed_replaces_unsafe_targets_sets_oidc_mechanism_and_removes_dotenv() {
        let old = bundle_bytes("user-1", "old", Some(("org-1", "ws-1")));
        let rig = Rig::new(Some(&old));
        for kind in ["link", "file", "fifo", "socket", "hard"] {
            let dir = rig.seat(kind);
            let token = dir.join(TOKEN);
            let other = dir.join("other");
            fs::write(dir.join(DOTENV), "MISTRAL_API_KEY=leaked-key\n").unwrap();
            match kind {
                "link" => symlink(rig.shared(), &token).unwrap(),
                "file" => fs::write(&token, b"stale").unwrap(),
                "fifo" => fifo(&token),
                "socket" => {
                    let state = fs::File::open(dir.join(STATE)).unwrap();
                    let short = format!("/proc/self/fd/{}/oidc_tokens.json", state.as_raw_fd());
                    drop(std::os::unix::net::UnixListener::bind(short).unwrap());
                }
                _ => {
                    fs::write(&other, b"planted").unwrap();
                    fs::hard_link(&other, &token).unwrap();
                }
            }
            assert_eq!(seed(&rig.home, &dir).unwrap().as_deref(), Some(old.as_slice()), "{kind}");
            let meta = fs::symlink_metadata(&token).unwrap();
            assert!(meta.is_file() && meta.permissions().mode() & 0o777 == 0o600, "{kind}");
            assert_eq!(fs::read(&token).unwrap(), old, "{kind}");
            assert_eq!(fs::read(dir.join(AUTH_MECHANISM)).unwrap(), AUTH_MECHANISM_BYTES, "{kind}");
            assert!(!dir.join(DOTENV).exists(), "{kind}: dotenv survived");
            if kind == "hard" {
                assert_eq!(fs::read(&other).unwrap(), b"planted");
            }
        }
        assert_eq!(fs::read(rig.shared()).unwrap(), old);
    }

    #[test]
    fn seed_refuses_folder_linked_parent_and_symlinked_shared_login() {
        let old = bundle_bytes("user-1", "old", None);
        let rig = Rig::new(Some(&old));
        let folder = rig.seat("folder");
        fs::create_dir(folder.join(TOKEN)).unwrap();
        assert!(seed(&rig.home, &folder).is_err());

        let linked = rig.root.join("linked");
        let elsewhere = rig.seat("elsewhere");
        fs::create_dir_all(&linked).unwrap();
        symlink(elsewhere.join(STATE), linked.join(STATE)).unwrap();
        assert!(seed(&rig.home, &linked).is_err());
        assert!(!elsewhere.join(TOKEN).exists());

        let seat = rig.seat("seat");
        let real = rig.root.join("real-token");
        fs::write(&real, &old).unwrap();
        fs::remove_file(rig.shared()).unwrap();
        symlink(&real, rig.shared()).unwrap();
        let err = seed(&rig.home, &seat).unwrap_err().to_string();
        assert!(err.contains("logins/vibe/oidc_tokens.json") && !err.contains("fake-vibe-"), "{err}");
        assert!(!seat.join(TOKEN).exists());
    }

    #[test]
    fn seed_for_identity_binds_account_and_tenant_and_debug_redacts_token() {
        let bytes = bundle_bytes("user-1", "secret-val", Some(("org-1", "ws-1")));
        let rig = Rig::new(Some(&bytes));
        let expected =
            VibeIdentity { account_id: "user-1".into(), organization_id: "org-1".into(), workspace_id: "ws-1".into() };
        let wrong_user = VibeIdentity { account_id: "user-2".into(), ..expected.clone() };
        let wrong_org = VibeIdentity { organization_id: "org-2".into(), ..expected.clone() };
        let wrong_ws = VibeIdentity { workspace_id: "ws-2".into(), ..expected.clone() };
        let seat = rig.seat("seat");
        assert!(seed_for_identity(&rig.home, &seat, &wrong_user).is_err());
        assert!(seed_for_identity(&rig.home, &seat, &wrong_org).is_err());
        assert!(seed_for_identity(&rig.home, &seat, &wrong_ws).is_err());
        assert!(!seat.join(TOKEN).exists());
        assert_eq!(seed_for_identity(&rig.home, &seat, &expected).unwrap(), bytes);
        assert_eq!(fs::read(seat.join(TOKEN)).unwrap(), bytes);
        let parsed = parse_bundle(&bytes).unwrap();
        let dbg = format!("{parsed:?}");
        assert!(dbg.contains("<redacted>") && !dbg.contains("fake-vibe-id-secret-val"), "{dbg}");
    }

    #[test]
    fn usable_and_secret_tokens_validate_v1_file_token_store_shape() {
        let valid = bundle_bytes("user-1", "ok", Some(("org-1", "ws-1")));
        assert!(usable(&valid));
        let tokens = secret_tokens(&valid);
        assert_eq!(tokens, ["fake-vibe-access-ok", "fake-vibe-refresh-ok", "fake-vibe-id-ok"]);
        for bad in [
            b"{}".to_vec(),
            b"not-json".to_vec(),
            json!({"version": 2, "entries": {ENTRY_KEY: "{}"}}).to_string().into_bytes(),
            json!({"version": 1, "entries": {}}).to_string().into_bytes(),
            json!({"version": 1, "entries": {ENTRY_KEY: json!({
                "version": 1, "issuer": "https://auth.mistral.ai", "client_id": "c",
                "audience": "https://api.mistral.ai", "subject": "u",
                "access_token": "a", "id_token": "i"
            }).to_string()}})
            .to_string()
            .into_bytes(),
        ] {
            assert!(!usable(&bad), "{}", String::from_utf8_lossy(&bad));
        }
    }

    #[test]
    fn trusted_publishes_refresh_rejects_unusable_and_handles_concurrency_and_lock() {
        let old = bundle_bytes("user-1", "old", None);
        let new = bundle_bytes("user-1", "new", Some(("org-1", "ws-1")));
        for rename in [false, true] {
            let rig = Rig::new(Some(&old));
            fs::set_permissions(rig.shared(), fs::Permissions::from_mode(0o640)).unwrap();
            assert!(rig.run(Some(&new), rename, true).unwrap());
            assert_eq!(fs::read(rig.shared()).unwrap(), new);
            assert_eq!(fs::metadata(rig.shared()).unwrap().permissions().mode() & 0o777, 0o640);
            assert!(!rig.copy().exists());
            assert!(rig.run(None, rename, true).unwrap());
        }
        let rig = Rig::new(Some(&old));
        assert!(!rig.run(Some(&new), true, false).unwrap());
        assert_eq!(fs::read(rig.shared()).unwrap(), old);
        assert!(!rig.run(Some(b"{}"), true, true).unwrap());
        assert_eq!(fs::read(rig.shared()).unwrap(), old);

        let first = Trusted::try_begin(&rig.home).unwrap().unwrap();
        assert!(Trusted::try_begin(&rig.home).unwrap().is_none());
        fs::write(rig.copy(), &new).unwrap();
        fs::write(rig.home.login_home().join(DOTENV), "MISTRAL_API_KEY=bad\n").unwrap();
        let newer = bundle_bytes("user-2", "newer", None);
        fs::write(rig.shared(), &newer).unwrap();
        assert!(!first.finish(true).unwrap());
        assert_eq!(fs::read(rig.shared()).unwrap(), newer);
        assert!(!rig.copy().exists() && !rig.home.login_home().join(DOTENV).exists());
    }

    #[test]
    fn stamp_and_shared_stamp_track_changes() {
        let old = bundle_bytes("user-1", "old", None);
        let new = bundle_bytes("user-1", "new-longer", None);
        let rig = Rig::new(None);
        assert_eq!(shared_stamp(&rig.home.logins()), None);
        let seat = rig.seat("seat");
        assert_eq!(stamp(&seat), None);
        fs::write(rig.shared(), &old).unwrap();
        let s1 = shared_stamp(&rig.home.logins()).unwrap();
        seed(&rig.home, &seat).unwrap();
        let c1 = stamp(&seat).unwrap();
        fs::write(rig.shared(), &new).unwrap();
        assert_ne!(shared_stamp(&rig.home.logins()).unwrap(), s1);
        seed(&rig.home, &seat).unwrap();
        assert_ne!(stamp(&seat).unwrap(), c1);
    }
}

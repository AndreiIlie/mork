//! What must never leave (3.8, 3.10.6): a hit names the kind of secret and the place, never the
//! value.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;

use mork_types::config::Config;
use serde_json::Value;

use crate::{files, login_files, paths::Home};

// Shorter values aren't masked (3.8.1).
const MIN: usize = 8;

/// The known secret values, each with its kind.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Secrets {
    known: Vec<(String, String)>,
}

fn json_values(file: io::Result<File>, pointers: &[&str]) -> Vec<String> {
    let Some(v) = file.ok().and_then(|file| serde_json::from_reader::<_, Value>(BufReader::new(file)).ok()) else {
        return Vec::new();
    };
    pointers.iter().filter_map(|p| v.pointer(p).and_then(Value::as_str).map(str::to_owned)).collect()
}

// The whole text is always a value, and each `KEY=value` line's value as written: TOML reads `0xdeadbeef`
// as a number spelled otherwise (3.8.1, M4.4, M5.23).
fn values_of(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        strings_of(&v, &mut out);
    } else if let Ok(t) = toml::from_str::<toml::Value>(text) {
        strings_of(&serde_json::to_value(t).unwrap_or_default(), &mut out);
    }
    out.extend(
        text.lines()
            .filter_map(|l| l.trim().strip_prefix("export ").unwrap_or(l.trim()).split_once('='))
            .map(|(_, v)| v.trim().trim_matches(['"', '\'']).to_owned()),
    );
    out.push(text.trim().to_owned());
    out
}

fn strings_of(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        // A number is a value as written (`PIN=12345678` reads as TOML; M5.6).
        Value::Number(n) => out.push(n.to_string()),
        Value::Array(a) => a.iter().for_each(|x| strings_of(x, out)),
        Value::Object(o) => o.values().for_each(|x| strings_of(x, out)),
        Value::Null | Value::Bool(_) => {}
    }
}

impl Secrets {
    /// Reads them: the token, the telemetry headers, the credential sets, the copy
    /// files, the shared CLI logins (F-A1, F-A2).
    pub fn gather(home: &Home, config: &Config, telemetry: &BTreeMap<String, String>) -> Self {
        let mut s = Self::default();
        crate::bitbucket::add_secrets(&mut s);
        for path in config.projects.values().filter_map(|p| p.forge.token_path()) {
            if let Ok(token) = crate::github::read_file(path) {
                s.add("the GitHub token", &token);
                s.add_basic_header("the GitHub token", &crate::github::git_header(&token));
            }
        }
        for tickets in config.projects.values().filter_map(|p| p.tickets.as_ref()) {
            s.add_ticket_token(tickets);
        }
        for v in telemetry.values() {
            s.add("a telemetry header", v);
            for header in v.split(',') {
                if let Some((_, value)) = header.split_once('=') {
                    s.add("a telemetry header", value);
                }
            }
        }
        for seat in config.seats.values().filter_map(|x| x.credentials.clone()) {
            for file in files_under(Path::new(&seat), 0) {
                for v in std::fs::read_to_string(&file).map(|t| values_of(&t)).unwrap_or_default() {
                    s.add("a credential", &v);
                }
            }
        }
        for p in config.projects.values() {
            for f in &p.copy {
                for v in std::fs::read_to_string(Path::new(&p.repo).join(f)).map(|t| values_of(&t)).unwrap_or_default()
                {
                    s.add(&format!("a value of {f}"), &v);
                }
            }
        }
        s.add_agent_logins(&home.logins(), &home.login_home());
        s.add_agy_copies(&home.homes(), &home.login_home());
        s.add_vibe_copies(&home.homes(), &home.login_home());
        if let Ok(key) = crate::web::key::read(&home.web_key()) {
            s.add("the web bridge key", &key);
        }
        s
    }

    fn add_ticket_token(&mut self, config: &mork_types::config::TicketsConfig) {
        let mork_types::config::TicketsConfig::AzureDevops { token, .. } = config;
        if let Some(pat) = crate::azure::pat(token) {
            self.add("the Azure DevOps token", &pat);
            self.add_basic_header("the Azure DevOps token", &crate::azure::header(&pat));
        }
    }

    fn add_agent_logins(&mut self, logins: &Path, login_home: &Path) {
        let claude_pointers = ["/claudeAiOauth/accessToken", "/claudeAiOauth/refreshToken", "/primaryApiKey"];
        // Every file under the Claude logins, each pool's and any left from an older layout.
        if let Ok(claude) = mork_sys::open_beneath(logins, Path::new("claude")) {
            self.add_claude_logins(&claude, &claude_pointers, 16);
        }
        // Legacy Claude credentials left in login-home/.claude/ (including accounts/) and login-home/.claude.json.
        if let Ok(legacy) = mork_sys::open_beneath(login_home, Path::new(".claude")) {
            self.add_claude_logins(&legacy, &claude_pointers, 16);
        }
        for v in json_values(login_files::regular(login_home, Path::new(login_files::CLAUDE_CONFIG)), &claude_pointers)
        {
            self.add("the Claude login", &v);
        }
        let shared = |rel| login_files::regular(logins, Path::new(rel));
        let codex = ["/tokens/id_token", "/tokens/access_token", "/tokens/refresh_token", "/OPENAI_API_KEY"];
        for v in json_values(shared(login_files::CODEX), &codex) {
            self.add("the Codex login", &v);
        }
        self.add_agy(shared(login_files::AGY));
        self.add_vibe(shared(login_files::VIBE));
    }

    fn add_vibe(&mut self, file: io::Result<File>) {
        use std::io::Read;
        let Ok(mut file) = file else { return };
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return;
        }
        for v in crate::vibe_login::secret_tokens(&bytes) {
            self.add("the Vibe login", &v);
        }
    }

    fn add_vibe_copies(&mut self, homes: &Path, login_home: &Path) {
        let token = Path::new(crate::vibe_login::TOKEN);
        self.add_vibe(login_files::regular(login_home, token));
        for dir in files::child_dirs(homes).unwrap_or_default() {
            self.add_vibe(login_files::regular(&dir, token));
        }
    }

    fn add_agy(&mut self, file: io::Result<File>) {
        // Metadata fields like auth_method can match ordinary text; only OAuth token values are secrets (fac-679).
        let agy = [
            "/token/access_token",
            "/token/refresh_token",
            "/token/id_token",
            "/access_token",
            "/refresh_token",
            "/id_token",
        ];
        for v in json_values(file, &agy) {
            self.add("the agy login", &v);
        }
    }

    // A seat's own renewal differs from the shared login, so each real home's expected token file is read too.
    fn add_agy_copies(&mut self, homes: &Path, login_home: &Path) {
        let token = Path::new(crate::cli::agy::TOKEN);
        self.add_agy(login_files::regular(login_home, token));
        for dir in files::child_dirs(homes).unwrap_or_default() {
            self.add_agy(login_files::regular(&dir, token));
        }
    }

    fn add_claude_logins(&mut self, dir: &File, pointers: &[&str], depth: u32) {
        let Ok(entries) = mork_sys::read_dir_of(dir) else { return };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name();
            if kind.is_dir() && depth > 0 {
                if let Ok(child) = mork_sys::open_dir_beneath(dir, Path::new(&name)) {
                    self.add_claude_logins(&child, pointers, depth - 1);
                }
            } else if kind.is_file() {
                let file = mork_sys::open_file_beneath(dir, Path::new(&name)).and_then(files::require_regular);
                for v in json_values(file, pointers) {
                    self.add("the Claude login", &v);
                }
            }
        }
    }

    pub(crate) fn add_basic_header(&mut self, kind: &str, header: &str) {
        if let Some(encoded) = header.strip_prefix("Basic ") {
            self.add(kind, header);
            self.add(kind, encoded);
        }
    }

    pub(crate) fn add(&mut self, kind: &str, value: &str) {
        let v = value.trim();
        if v.chars().count() >= MIN && !self.known.iter().any(|(_, k)| k == v) {
            self.known.push((kind.to_owned(), v.to_owned()));
        }
    }

    pub fn values(&self) -> impl Iterator<Item = &str> {
        self.known.iter().map(|(_, v)| v.as_str())
    }

    /// The kind of the first secret a text holds.
    pub fn hit(&self, text: &str) -> Option<&str> {
        self.hit_value(text).map(|(k, _)| k)
    }

    /// The first secret a text holds: its kind and its value, which goes nowhere outside.
    pub fn hit_value(&self, text: &str) -> Option<(&str, &str)> {
        self.known.iter().find(|(_, v)| text.contains(v.as_str())).map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Each known value spanning lines, with its kind, its line ends read as `\n`: what a diff's
    /// consecutive added lines can spell.
    pub fn multi_line(&self) -> Vec<(&str, String)> {
        self.known
            .iter()
            .filter(|(_, v)| v.contains('\n'))
            .map(|(k, v)| (k.as_str(), v.replace("\r\n", "\n")))
            .collect()
    }

    /// The text with every secret masked (`‹secret›`), for a notice or a log.
    pub fn mask(&self, text: &str) -> String {
        let mut t = text.to_owned();
        for (_, v) in &self.known {
            t = t.replace(v.as_str(), "‹secret›");
        }
        t
    }

    pub(crate) fn contains_value(&self, value: &Value) -> bool {
        self.mask_value(value) != *value
    }

    /// A JSON value with every string and key masked as written, before an encoding escapes a
    /// secret's quotes or backslashes past `mask`; a number that is a secret, masked as a string.
    pub fn mask_value(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.mask(s)),
            Value::Number(n) if self.known.iter().any(|(_, k)| *k == n.to_string()) => Value::String("‹secret›".into()),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.mask_value(x)).collect()),
            Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (self.mask(k), self.mask_value(x))).collect()),
            Value::Null | Value::Bool(_) | Value::Number(_) => v.clone(),
        }
    }
}

pub use mork_core::internals::{in_commits, internals};

// As its walls see it (3.7.3, M3.5): a symlink is never followed, in or out of the set; the depth
// is bounded.
fn files_under(dir: &Path, depth: u32) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if depth > 16 {
        return out;
    }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            out.extend(files_under(&e.path(), depth + 1));
        } else if kind.is_file() {
            out.push(e.path());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    // why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn temp_home(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mork-test-secrets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("agy")).unwrap();
        dir
    }

    #[test]
    fn configured_ticket_token_is_masked() {
        const FIXTURE: &str = "MORK_TEST_TICKET_REDACTION_HOME";
        const PAT: &str = "configured-ticket-token";
        const GITHUB: &str = "configured-github-token";
        const LEGACY: &str = "legacy-ticket-token";
        if let Some(dir) = std::env::var_os(FIXTURE) {
            let dir = Path::new(&dir);
            assert_eq!(std::env::var_os("HOME").as_deref(), Some(dir.as_os_str()));
            let gather = |tickets: &Path, github: &Path| {
                let config: Config = serde_json::from_value(json!({
                    "mork": {}, "git": {"author": "Test <test@example.invalid>"},
                    "projects": {"example": {
                        "repo": dir, "board": {"kind": "markdown", "path": dir}, "test": "true",
                        "forge": {"kind":"github","owner":"owner","repo":"repo","token":github},
                        "tickets": {"kind": "azure-devops", "api": "https://example.invalid/api",
                                   "page": "https://example.invalid/tickets/", "token": tickets}
                    }}
                }))
                .unwrap();
                Secrets::gather(&Home::new(dir.join("mork")), &config, &BTreeMap::new())
            };
            let configured = gather(&dir.join("pat"), &dir.join("github"));
            let missing = gather(&dir.join("missing"), &dir.join("missing"));
            let git = crate::github::git_header(GITHUB);
            for text in [GITHUB, &git, git.trim_start_matches("Basic ")] {
                assert_eq!(configured.mask(text), "‹secret›");
                assert_eq!(missing.mask(text), text);
            }
            assert_eq!(configured.mask(&format!("Bearer {GITHUB}")), "Bearer ‹secret›");
            for pat in [PAT, LEGACY] {
                let header = crate::azure::header(pat);
                for text in [pat, &header, header.trim_start_matches("Basic ")] {
                    assert_eq!(configured.mask(text), if pat == PAT { "‹secret›" } else { text });
                    assert_eq!(missing.mask(text), text);
                }
            }
            return;
        }

        // The historical lookup uses HOME, which parallel tests share in this process.
        let dir = temp_home("ticket-token");
        let legacy_dir = dir.join(".config/azure-devops");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        let legacy = legacy_dir.join("pat");
        std::fs::write(&legacy, LEGACY).unwrap();
        let untouched = std::time::SystemTime::UNIX_EPOCH;
        std::fs::File::open(&legacy).unwrap().set_times(std::fs::FileTimes::new().set_accessed(untouched)).unwrap();
        std::fs::write(dir.join("pat"), format!(" {PAT}\n")).unwrap();
        std::fs::write(dir.join("github"), format!("{GITHUB}\n")).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
            .env("HOME", &dir)
            .env(FIXTURE, &dir)
            .output()
            .unwrap();
        let accessed = std::fs::metadata(legacy).unwrap().accessed().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        assert_eq!(accessed, untouched);
    }

    // fac-679: agy OAuth token metadata never triggers leak hits; real token secrets still do.
    #[test]
    fn fac679_agy_token_extracts_only_secret_fields() {
        let dir = temp_home("agy-fields");
        let token = dir.join(crate::login_files::AGY);
        let stored = json!({
            "token": {
                "access_token": "SENTINEL-agy-access-token-31",
                "token_type": "Bearer",
                "refresh_token": "SENTINEL-agy-refresh-token-29",
                "id_token": "SENTINEL-agy-id-token-37",
                "expiry": "2026-11-23T15:00:00.000000000+02:00",
                "expires_in": 3599,
            },
            "auth_method": "personal",
            "id_token_email": "agent@example.com",
        });
        std::fs::write(&token, stored.to_string()).unwrap();
        let mut s = Secrets::default();
        s.add_agent_logins(&dir, &dir);
        assert_eq!(s.hit("leak SENTINEL-agy-access-token-31"), Some("the agy login"));
        assert_eq!(s.hit("leak SENTINEL-agy-refresh-token-29"), Some("the agy login"));
        assert_eq!(s.hit("leak SENTINEL-agy-id-token-37"), Some("the agy login"));
        assert_eq!(s.hit("personal note for agent@example.com at 2026-11-23T15:00:00.000000000+02:00"), None);
        let flat = json!({"access_token": "SENTINEL-flat-access-41", "refresh_token": "SENTINEL-flat-refresh-43"});
        std::fs::write(&token, flat.to_string()).unwrap();
        let mut s = Secrets::default();
        s.add_agent_logins(&dir, &dir);
        assert_eq!(s.hit("SENTINEL-flat-access-41"), Some("the agy login"));
        assert_eq!(s.hit("SENTINEL-flat-refresh-43"), Some("the agy login"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // fac-657: a symlink planted in the logins folder is ignored when reading agy's token.
    #[test]
    fn fac679_agy_token_ignores_symlink() {
        let dir = temp_home("agy-symlink");
        let outside = dir.join("outside.json");
        std::fs::write(&outside, json!({"token": {"access_token": "SENTINEL-linked-token-51"}}).to_string()).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join(crate::login_files::AGY)).unwrap();
        let mut s = Secrets::default();
        s.add_agent_logins(&dir, &dir);
        assert_eq!(s.hit("SENTINEL-linked-token-51"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // fac-990: a seat's own agy renewal and the login home's copy are masked; links and other files are not read.
    #[test]
    fn fac990_agy_copies_in_real_homes_are_masked() {
        let dir = temp_home("agy-copies");
        let (homes, token) = (dir.join("homes"), Path::new(crate::cli::agy::TOKEN));
        let plant = |home: &Path, name: &str| {
            std::fs::create_dir_all(home.join(token).parent().unwrap()).unwrap();
            let copy = json!({"token": {"access_token": format!("SENTINEL-{name}-access"), "token_type": "Bearer"},
                "refresh_token": format!("SENTINEL-{name}-refresh"), "auth_method": "personal-method"});
            std::fs::write(home.join(token), copy.to_string()).unwrap();
        };
        for name in ["seat-a", "seat-b", "outside", "linked-token"] {
            plant(&homes.join(name), name);
        }
        plant(&dir.join("login-home"), "login-home");
        std::fs::rename(homes.join("outside"), dir.join("outside")).unwrap();
        std::os::unix::fs::symlink(dir.join("outside"), homes.join("linked-home")).unwrap();
        std::fs::rename(homes.join("linked-token").join(token), dir.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), homes.join("linked-token").join(token)).unwrap();
        let fifo = homes.join("fifo").join(token);
        std::fs::create_dir_all(fifo.parent().unwrap()).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        std::fs::write(homes.join("seat-a/notes.json"), json!({"access_token": "SENTINEL-other-file"}).to_string())
            .unwrap();
        let mut s = Secrets::default();
        s.add_agy_copies(&homes, &dir.join("login-home"));
        for name in ["seat-a", "seat-b", "login-home"] {
            assert_eq!(s.hit(&format!("leak SENTINEL-{name}-access")), Some("the agy login"), "{name}");
            assert_eq!(s.hit(&format!("leak SENTINEL-{name}-refresh")), Some("the agy login"), "{name}");
        }
        let unread = "SENTINEL-outside-access SENTINEL-linked-token-refresh SENTINEL-other-file personal-method Bearer";
        assert_eq!(s.hit(unread), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vibe_shared_and_seat_copies_mask_only_secret_tokens_and_ignore_symlinks() {
        let dir = temp_home("vibe-copies");
        let (logins, homes, login_home) = (dir.join("logins"), dir.join("homes"), dir.join("login-home"));
        let token = Path::new(crate::vibe_login::TOKEN);
        let payload = |name: &str| {
            let inner = json!({
                "version": 1,
                "issuer": "https://auth.mistral.ai",
                "client_id": "client-id-metadata",
                "audience": "https://api.mistral.ai",
                "subject": "user-subject-metadata",
                "access_token": format!("SENTINEL-vibe-{name}-access"),
                "refresh_token": format!("SENTINEL-vibe-{name}-refresh"),
                "id_token": format!("SENTINEL-vibe-{name}-id"),
                "tenant": {"selection": "", "organization_id": "org-meta-1", "workspace_id": "ws-meta-1"}
            });
            json!({"version": 1, "entries": {"cli-oidc:v1:tokens": inner.to_string()}}).to_string()
        };
        std::fs::create_dir_all(logins.join("vibe")).unwrap();
        std::fs::write(logins.join(login_files::VIBE), payload("shared")).unwrap();
        for (base, name) in
            [(homes.join("seat-a"), "seat-a"), (login_home.clone(), "login-home"), (dir.join("outside"), "outside")]
        {
            std::fs::create_dir_all(base.join(token).parent().unwrap()).unwrap();
            std::fs::write(base.join(token), payload(name)).unwrap();
        }
        std::os::unix::fs::symlink(dir.join("outside"), homes.join("linked-home")).unwrap();
        let linked = homes.join("linked-token").join(token);
        std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(dir.join("outside").join(token), &linked).unwrap();
        let fifo = homes.join("fifo").join(token);
        std::fs::create_dir_all(fifo.parent().unwrap()).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());

        let mut s = Secrets::default();
        s.add_agent_logins(&logins, &login_home);
        s.add_vibe_copies(&homes, &login_home);
        for name in ["shared", "seat-a", "login-home"] {
            for field in ["access", "refresh", "id"] {
                assert_eq!(s.hit(&format!("leak SENTINEL-vibe-{name}-{field}")), Some("the Vibe login"));
            }
        }
        let non_secrets = "SENTINEL-vibe-outside-access client-id-metadata user-subject-metadata org-meta-1 ws-meta-1";
        assert_eq!(s.hit(non_secrets), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn every_claude_pool_login_is_masked() {
        let dir = temp_home("claude-pools");
        for (name, token) in [("max", "SENTINEL-claude-max-61"), ("team", "SENTINEL-claude-team-67")] {
            std::fs::create_dir_all(dir.join("claude").join(name)).unwrap();
            let login = json!({"claudeAiOauth": {"accessToken": token, "refreshToken": format!("refresh-{token}")}});
            std::fs::write(dir.join("claude").join(name).join(".credentials.json"), login.to_string()).unwrap();
        }
        let left = json!({"primaryApiKey": "SENTINEL-claude-api-key-71"});
        std::fs::write(dir.join("claude/.claude.json"), left.to_string()).unwrap();
        let mut s = Secrets::default();
        s.add_agent_logins(&dir, &dir);
        for secret in ["SENTINEL-claude-max-61", "refresh-SENTINEL-claude-team-67", "SENTINEL-claude-api-key-71"] {
            assert_eq!(s.hit(&format!("leak {secret}")), Some("the Claude login"), "{secret}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Legacy Claude credential files left in login-home/.claude/ (including accounts/) and login-home/.claude.json
    // are redacted, while symlinks planted there are ignored.
    #[test]
    fn legacy_claude_login_home_files_are_masked_and_symlinks_ignored() {
        let dir = temp_home("claude-legacy");
        let logins = dir.join("logins");
        let login_home = dir.join("login-home");
        std::fs::create_dir_all(&logins).unwrap();
        std::fs::create_dir_all(login_home.join(".claude/accounts/work")).unwrap();
        let creds = json!({"claudeAiOauth": {"accessToken": "SENTINEL-legacy-access-81", "refreshToken": "SENTINEL-legacy-refresh-83"}});
        std::fs::write(login_home.join(".claude/.credentials.json"), creds.to_string()).unwrap();
        let saved = json!({"claudeAiOauth": {"accessToken": "SENTINEL-account-access-89", "refreshToken": "SENTINEL-account-refresh-97"}});
        std::fs::write(login_home.join(".claude/accounts/work/auth.json"), saved.to_string()).unwrap();
        let nested_cfg = json!({"primaryApiKey": "SENTINEL-nested-api-key-101"});
        std::fs::write(login_home.join(".claude/.claude.json"), nested_cfg.to_string()).unwrap();
        let root_cfg = json!({"primaryApiKey": "SENTINEL-root-api-key-103"});
        std::fs::write(login_home.join(".claude.json"), root_cfg.to_string()).unwrap();

        let outside = dir.join("outside.json");
        std::fs::write(&outside, json!({"primaryApiKey": "SENTINEL-symlinked-key-107"}).to_string()).unwrap();
        std::os::unix::fs::symlink(&outside, login_home.join(".claude/accounts/link.json")).unwrap();

        let mut s = Secrets::default();
        s.add_agent_logins(&logins, &login_home);
        for secret in [
            "SENTINEL-legacy-access-81",
            "SENTINEL-legacy-refresh-83",
            "SENTINEL-account-access-89",
            "SENTINEL-account-refresh-97",
            "SENTINEL-nested-api-key-101",
            "SENTINEL-root-api-key-103",
        ] {
            assert_eq!(s.hit(&format!("leak {secret}")), Some("the Claude login"), "{secret}");
        }
        assert_eq!(s.hit("leak SENTINEL-symlinked-key-107"), None);

        // A symlinked .claude.json at the root of login-home is also ignored.
        std::fs::remove_file(login_home.join(".claude.json")).unwrap();
        std::os::unix::fs::symlink(&outside, login_home.join(".claude.json")).unwrap();
        let mut s2 = Secrets::default();
        s2.add_agent_logins(&logins, &login_home);
        assert_eq!(s2.hit("leak SENTINEL-symlinked-key-107"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

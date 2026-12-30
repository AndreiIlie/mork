//! What must never leave (3.8, 3.10.6): a hit names the kind of secret and the place, never the
//! value.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader};
use std::ops::Range;
use std::path::Path;

use mork_types::config::Config;
use serde_json::Value;

use crate::{files, login_files, paths::Home};

// Shorter values aren't masked (3.8.1).
const MIN: usize = 8;
const MASK: &str = "‹secret›";
const BASE: u32 = 0x0100_0193;

/// The known secret values, each with its kind, and the digests of login tokens that may be known no longer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Secrets {
    known: Vec<(String, String)>,
    digests: Vec<Digest>,
}

/// What finds a login token in a text, without telling the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest {
    len: usize,
    // Rolls along a text, so only a window that has it too is hashed.
    sum: u32,
    sha: String,
}

impl Digest {
    fn of(token: &str) -> Self {
        Self { len: token.len(), sum: sum_of(token.as_bytes()), sha: files::sha256_hex(token.as_bytes()) }
    }

    /// Its line in a file.
    pub fn line(&self) -> String {
        format!("{} {} {}", self.len, self.sum, self.sha)
    }

    /// The digest that such a line holds.
    pub fn parse(line: &str) -> Option<Self> {
        let mut words = line.split(' ');
        let (len, sum, sha) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?, words.next()?.to_owned());
        // A line cut short holds no digest.
        (len >= MIN && sha.len() == 64).then_some(Self { len, sum, sha })
    }

    // Where the text holds its token.
    fn spans(&self, text: &str, into: &mut Vec<Range<usize>>) {
        let bytes = text.as_bytes();
        let Some(mut sum) = bytes.get(..self.len).map(sum_of) else { return };
        let top = (0..self.len).fold(1u32, |p, _| p.wrapping_mul(BASE));
        for (at, window) in bytes.windows(self.len).enumerate() {
            if at > 0 {
                let (gone, new) = (u32::from(bytes[at - 1]), u32::from(window[self.len - 1]));
                sum = sum.wrapping_mul(BASE).wrapping_add(new).wrapping_sub(gone.wrapping_mul(top));
            }
            if sum == self.sum && files::sha256_hex(window) == self.sha {
                into.push(at..at + self.len);
            }
        }
    }
}

fn sum_of(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |sum, b| sum.wrapping_mul(BASE).wrapping_add(u32::from(*b)))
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
        s.add_codex(crate::codex_login::copy(home));
        s.add_container_copies(&home.containers());
        s.add_agy_copies(&home.homes(), &home.login_home());
        s.add_vibe_copies(&home.homes(), &home.login_home());
        if let Ok(key) = crate::web::key::read(&home.web_key()) {
            s.add("the web bridge key", &key);
        }
        s
    }

    /// The digests of the CLIs' login tokens: the shared logins, the containers' copies, and those in a seat's `own` home.
    /// Other secrets have none, as a short one could be guessed from it.
    pub fn login_digests(home: &Home, own: Option<&Path>) -> Vec<Digest> {
        let mut s = Self::default();
        s.add_agent_logins(&home.logins(), &home.login_home());
        s.add_codex(crate::codex_login::copy(home));
        s.add_container_copies(&home.containers());
        if let Some(own) = own {
            s.add_agy(login_files::regular(own, Path::new(crate::cli::agy::TOKEN)));
            s.add_vibe(login_files::regular(own, Path::new(crate::vibe_login::TOKEN)));
        }
        s.values().map(Digest::of).collect()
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
        self.add_codex(shared(login_files::CODEX));
        self.add_agy(shared(login_files::AGY));
        self.add_vibe(shared(login_files::VIBE));
    }

    // A turn may run on access that its pool's login no longer holds.
    fn add_container_copies(&mut self, containers: &Path) {
        for dir in files::child_dirs(containers).unwrap_or_default() {
            for (kind, file, pointer) in [
                ("the Claude login", login_files::CLAUDE_CREDENTIALS, "/claudeAiOauth/accessToken"),
                ("the Codex login", login_files::CODEX_HANDED, "/tokens/access_token"),
                ("the agy login", login_files::AGY_HANDED, "/token/access_token"),
            ] {
                let file = login_files::regular(&dir, &Path::new("agent/login").join(file));
                for v in json_values(file, &[pointer]) {
                    self.add(kind, &v);
                }
            }
            self.add_vibe(login_files::regular(&dir, &Path::new("agent/login").join(login_files::VIBE_HANDED)));
        }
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

    fn add_codex(&mut self, file: io::Result<File>) {
        let codex = ["/tokens/id_token", "/tokens/access_token", "/tokens/refresh_token", "/OPENAI_API_KEY"];
        for v in json_values(file, &codex) {
            self.add("the Codex login", &v);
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

    /// These secrets and `other`'s.
    pub fn with(&self, other: &Self) -> Self {
        let mut all = self.clone();
        for (kind, value) in &other.known {
            all.add(kind, value);
        }
        all.with_digests(&other.digests)
    }

    /// These secrets, and the login tokens that `digests` are of.
    pub fn with_digests(mut self, digests: &[Digest]) -> Self {
        for d in digests {
            if !self.digests.contains(d) {
                self.digests.push(d.clone());
            }
        }
        self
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
        let mut spans = Vec::new();
        self.digests.iter().for_each(|d| d.spans(text, &mut spans));
        if !spans.is_empty() {
            return self.mask_all(text, spans);
        }
        let mut t = text.to_owned();
        for (_, v) in &self.known {
            t = t.replace(v.as_str(), MASK);
        }
        t
    }

    // Found before any is replaced: one secret can hold a part of another, whose rest would then show.
    fn mask_all(&self, text: &str, mut spans: Vec<Range<usize>>) -> String {
        for v in self.values() {
            spans.extend(text.match_indices(v).map(|(at, _)| at..at + v.len()));
        }
        spans.sort_by_key(|s| s.start);
        let (mut out, mut end) = (String::new(), 0);
        for s in spans {
            if s.start >= end {
                out.push_str(&text[end..s.start]);
                out.push_str(MASK);
            }
            end = end.max(s.end);
        }
        out + &text[end..]
    }

    /// A line of a CLI's output, masked also where JSON escapes a secret's characters.
    pub fn mask_line(&self, line: &str) -> String {
        let masked = self.mask(line);
        let escaped = serde_json::from_str::<Value>(&masked).ok().filter(|v| self.contains_value(v));
        escaped.map_or(masked, |v| self.mask_value(&v).to_string())
    }

    pub(crate) fn contains_value(&self, value: &Value) -> bool {
        self.mask_value(value) != *value
    }

    /// A JSON value with every string and key masked as written, before an encoding escapes a
    /// secret's quotes or backslashes past `mask`; a number that is a secret, masked as a string.
    pub fn mask_value(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.mask(s)),
            Value::Number(n) if self.known.iter().any(|(_, k)| *k == n.to_string()) => Value::String(MASK.into()),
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

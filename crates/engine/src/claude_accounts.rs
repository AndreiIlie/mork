use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mork_types::usage::{Account, ClaudeAccountStatus, ClaudeAuth};
use serde_json::Value;

use crate::{
    clock,
    login_files::{self, Destination},
};

const EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub(crate) struct Accounts {
    pub live: Option<Account>,
    pub saved: BTreeMap<String, Account>,
    pub statuses: BTreeMap<String, ClaudeAccountStatus>,
    configured: BTreeMap<String, String>,
    checked: Option<Instant>,
    stamps: Vec<Option<(u64, i64, i64)>>,
}

impl Accounts {
    pub fn read(home: &Path, configured: BTreeMap<String, String>) -> Self {
        let mut accounts = Self { configured, ..Self::default() };
        accounts.reload(home);
        accounts
    }

    /// The pool header for a configured saved account.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.configured.get(name).map(String::as_str)
    }

    pub fn refresh(&mut self, home: &Path) -> bool {
        if self.checked.is_some_and(|at| clock::elapsed(at) < EVERY) {
            return false;
        }
        self.checked = Some(clock::instant());
        if self.stamps == stamps(home, &self.configured) {
            return false;
        }
        let before = (self.live.clone(), self.saved.clone(), self.statuses.clone());
        self.reload(home);
        before != (self.live.clone(), self.saved.clone(), self.statuses.clone())
    }

    pub fn reload(&mut self, home: &Path) {
        self.checked = Some(clock::instant());
        self.stamps = stamps(home, &self.configured);
        self.saved = self
            .configured
            .keys()
            .filter_map(|name| {
                let login = Login::read(home, &saved_path(name, "claude")).ok()?;
                Some((name.clone(), login.account()?))
            })
            .collect();
        self.live = Login::read(home, Path::new(".claude.json")).ok().and_then(|login| login.account());
        self.statuses = self
            .configured
            .keys()
            .enumerate()
            .map(|(i, name)| {
                let stamp = self.stamps.get(i + 1).and_then(|s| *s).map(|(ino, c, ns)| format!("{ino}:{c}:{ns}"));
                let status = if self.saved.contains_key(name) {
                    ClaudeAccountStatus { auth: ClaudeAuth::Ready, stamp }
                } else {
                    ClaudeAccountStatus { auth: ClaudeAuth::Missing, stamp: None }
                };
                (name.clone(), status)
            })
            .collect();
    }
}

fn stamps(home: &Path, configured: &BTreeMap<String, String>) -> Vec<Option<(u64, i64, i64)>> {
    std::iter::once(PathBuf::from(".claude.json"))
        .chain(configured.keys().map(|name| saved_path(name, "claude")))
        .map(|rel| {
            let metadata = login_files::regular(home, &rel).ok()?.metadata().ok()?;
            Some((metadata.ino(), metadata.ctime(), metadata.ctime_nsec()))
        })
        .collect()
}

fn saved_path(name: &str, kind: &str) -> PathBuf {
    Path::new(".claude/accounts").join(format!("{name}.{kind}.json"))
}

struct Login {
    json: Value,
}

impl Login {
    fn read(home: &Path, rel: &Path) -> Result<Self, String> {
        let bytes = read_whole(home, rel)?;
        let json = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| format!("{} is not a JSON object", home.join(rel).display()))?;
        Ok(Self { json })
    }

    fn account(&self) -> Option<Account> {
        crate::cli::limits::claude_account(&self.json)
    }
}

pub(crate) fn account_fields(json: &mut Value, login: &Value) -> Result<(), String> {
    let object = json.as_object_mut().ok_or("the Claude configuration is not an object")?;
    for field in ["oauthAccount", "userID"] {
        match login.get(field) {
            Some(value) => {
                object.insert(field.to_owned(), value.clone());
            }
            None => {
                object.remove(field);
            }
        }
    }
    Ok(())
}

fn read_whole(root: &Path, rel: &Path) -> Result<Vec<u8>, String> {
    let read = || -> std::io::Result<_> {
        let destination = Destination::new(root, rel)?;
        let mut file = destination.open()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    read().map_err(|e| format!("could not read {}: {e}", root.join(rel).display()))
}

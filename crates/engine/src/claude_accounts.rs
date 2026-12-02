//! Each configured Claude pool's login folder, `logins/claude/<name>/`: whether it can run, and its fingerprint.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mork_types::usage::{Account, ClaudeAccountStatus, ClaudeAuth};
use serde_json::Value;

use crate::{clock, login_files};

const EVERY: Duration = Duration::from_secs(1);

type Stamp = (u64, i64, i64);

/// The configured Claude pools' login state, read from their folders under the logins root.
#[derive(Debug, Default)]
pub(crate) struct Accounts {
    pub statuses: BTreeMap<String, ClaudeAccountStatus>,
    plans: BTreeMap<String, String>,
    pools: Vec<String>,
    checked: Option<Instant>,
    stamps: Vec<Option<Stamp>>,
}

impl Accounts {
    /// Reads the pools, named in their configuration order, from the logins root.
    pub fn read(logins: &Path, pools: Vec<String>) -> Self {
        let mut accounts = Self { pools, ..Self::default() };
        accounts.reload(logins);
        accounts
    }

    /// The configuration's Claude pools, in its order.
    pub fn of(logins: &Path, config: &mork_types::config::Config) -> Self {
        Self::read(logins, config.claude_pools().map(|(name, _)| name.to_owned()).collect())
    }

    /// Reloads when a pool's login files changed since the last read, at most once a second.
    pub fn refresh(&mut self, logins: &Path) -> bool {
        if self.checked.is_some_and(|at| clock::elapsed(at) < EVERY) {
            return false;
        }
        self.checked = Some(clock::instant());
        if self.stamps == stamps(logins, &self.pools) {
            return false;
        }
        let before = self.statuses.clone();
        self.reload(logins);
        before != self.statuses
    }

    pub fn reload(&mut self, logins: &Path) {
        self.checked = Some(clock::instant());
        self.stamps = stamps(logins, &self.pools);
        self.statuses.clear();
        self.plans.clear();
        let mut seen: Vec<String> = Vec::new();
        for (i, name) in self.pools.iter().enumerate() {
            let stamp = self.stamps.get(2 * i).copied().flatten().map(|(ino, c, ns)| format!("{ino}:{c}:{ns}"));
            // Of two pools on one account, the first in the configuration keeps it.
            let status = match login(logins, name) {
                None => ClaudeAccountStatus { auth: ClaudeAuth::Missing, stamp: None },
                Some(account) if seen.contains(&account.id) => {
                    ClaudeAccountStatus { auth: ClaudeAuth::Duplicate, stamp }
                }
                Some(account) => {
                    seen.push(account.id);
                    self.plans.insert(name.clone(), account.plan);
                    ClaudeAccountStatus { auth: ClaudeAuth::Ready, stamp }
                }
            };
            self.statuses.insert(name.clone(), status);
        }
    }

    /// The account a Claude job's readings are kept under: its pool's name, with the plan its login reports.
    pub fn reading_account(&self, name: &str) -> Account {
        Account { id: name.to_owned(), plan: self.plans.get(name).cloned().unwrap_or_default() }
    }
}

/// Another configured pool whose login holds the same Claude organization and account as `name`'s.
pub fn duplicate_of(logins: &Path, pools: &[String], name: &str) -> Option<String> {
    let id = login(logins, name)?.id;
    pools.iter().filter(|p| *p != name).find(|p| login(logins, p).is_some_and(|a| a.id == id)).cloned()
}

fn stamps(logins: &Path, pools: &[String]) -> Vec<Option<Stamp>> {
    pools
        .iter()
        .flat_map(|name| [login_files::CLAUDE_CREDENTIALS, login_files::CLAUDE_CONFIG].map(|f| file(name, f)))
        .map(|rel| {
            let metadata = login_files::regular(logins, &rel).ok()?.metadata().ok()?;
            Some((metadata.ino(), metadata.ctime(), metadata.ctime_nsec()))
        })
        .collect()
}

fn file(name: &str, file: &str) -> PathBuf {
    login_files::claude_dir(name).join(file)
}

// A usable login: an OAuth access token, and the organization and account it signed in to.
fn login(logins: &Path, name: &str) -> Option<Account> {
    let credentials = object(logins, &file(name, login_files::CLAUDE_CREDENTIALS))?;
    credentials.pointer("/claudeAiOauth/accessToken").and_then(Value::as_str).filter(|t| !t.is_empty())?;
    crate::cli::limits::claude_account(&object(logins, &file(name, login_files::CLAUDE_CONFIG))?)
}

fn object(root: &Path, rel: &Path) -> Option<Value> {
    let bytes = login_files::read(root, rel).ok()?;
    serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn plant(logins: &Path, name: &str, org: &str, token: &str) -> std::io::Result<()> {
        let dir = logins.join("claude").join(name);
        fs::create_dir_all(&dir)?;
        let credentials = serde_json::json!({"claudeAiOauth": {"accessToken": token, "refreshToken": "r"}});
        fs::write(dir.join(".credentials.json"), credentials.to_string())?;
        let account = serde_json::json!({"oauthAccount": {"accountUuid": "acct", "organizationUuid": org}});
        fs::write(dir.join(".claude.json"), account.to_string())
    }

    fn pools() -> Vec<String> {
        ["max", "team", "copy", "none"].map(str::to_owned).to_vec()
    }

    #[test]
    fn pools_read_ready_missing_and_duplicate_in_order() -> std::io::Result<()> {
        let root = std::env::temp_dir().join(crate::random::uuid()?);
        plant(&root, "copy", "org-1", "t3")?;
        plant(&root, "max", "org-1", "t1")?;
        plant(&root, "team", "org-2", "t2")?;
        let accounts = Accounts::read(&root, pools());
        let auth = |n: &str| accounts.statuses[n].auth;
        assert_eq!(auth("max"), ClaudeAuth::Ready);
        assert_eq!(auth("team"), ClaudeAuth::Ready);
        assert_eq!(auth("copy"), ClaudeAuth::Duplicate, "a later pool on the first one's account");
        assert_eq!(auth("none"), ClaudeAuth::Missing);
        assert!(accounts.statuses["copy"].stamp.is_some() && accounts.statuses["none"].stamp.is_none());
        assert_eq!(duplicate_of(&root, &pools(), "max").as_deref(), Some("copy"));
        assert_eq!(duplicate_of(&root, &pools(), "team"), None);
        assert_eq!(accounts.reading_account("team").id, "team");
        fs::remove_dir_all(root)
    }

    #[test]
    fn a_new_login_changes_the_stamp_and_a_linked_file_reads_missing() -> std::io::Result<()> {
        let root = std::env::temp_dir().join(crate::random::uuid()?);
        plant(&root, "max", "org-1", "t1")?;
        let mut accounts = Accounts::read(&root, pools());
        let before = accounts.statuses["max"].stamp.clone();
        let staged = root.join("staged.json");
        fs::write(&staged, serde_json::json!({"claudeAiOauth": {"accessToken": "t9"}}).to_string())?;
        fs::rename(&staged, root.join("claude/max/.credentials.json"))?;
        accounts.reload(&root);
        assert_eq!(accounts.statuses["max"].auth, ClaudeAuth::Ready);
        assert_ne!(accounts.statuses["max"].stamp, before, "a replaced credentials file is a new stamp");
        fs::rename(root.join("claude/max/.credentials.json"), root.join("real.json"))?;
        std::os::unix::fs::symlink(root.join("real.json"), root.join("claude/max/.credentials.json"))?;
        accounts.reload(&root);
        assert_eq!(accounts.statuses["max"].auth, ClaudeAuth::Missing, "a linked credentials file is no login");
        fs::remove_dir_all(root)
    }
}

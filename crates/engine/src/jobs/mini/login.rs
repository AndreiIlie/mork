// In a seat's container: its Claude signs in with nothing but the login the turn was handed, and is given the task only
// once it shows that login's account.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use super::record::STEP;
use crate::container_login::{Handed, Turn};
use crate::{clock, files, login_files};

/// How often it is started before the turn is refused: it asks its provider for the account once, at its start.
pub(super) const STARTS: u32 = 3;
const SHOWS: Duration = Duration::from_secs(20);

// What the image may set to send Claude to another provider or login, besides all that begins as these do.
const PREFIXES: [&str; 2] = ["ANTHROPIC_", "CLAUDE_"];
const SWITCHES: [&str; 2] = ["USE_LOCAL_OAUTH", "USE_STAGING_OAUTH"];

/// Takes the image's own settings of Claude from its environment, but for those `named`, which Mork set.
pub(super) fn clean(cmd: &mut Command, named: &str) {
    for (name, _) in std::env::vars_os() {
        let Some(n) = name.to_str() else { continue };
        let its = PREFIXES.iter().any(|p| n.starts_with(p)) || SWITCHES.contains(&n);
        if its && !named.split(',').any(|kept| kept == n) {
            cmd.env_remove(n);
        }
    }
}

/// The login a turn was handed, and where its Claude shows the account it signed in to.
pub(super) struct Expected {
    login: Turn,
    config: PathBuf,
}

/// Why a turn's Claude isn't given its task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unproved {
    Silent,
    Another,
}

impl Expected {
    /// Reads the turn's login, and forgets the account and the key that the home knew before.
    pub fn of(job: &str) -> Result<Self, String> {
        let login = Handed::read(&super::handed_login()).map(|h| h.mork).filter(|t| t.job == job);
        let login = login.ok_or("the container holds no login for this turn, so its task wasn't sent")?;
        let home = std::env::var_os("HOME").ok_or("the image's user has no HOME")?;
        let config = Path::new(&home).join(login_files::CLAUDE_CONFIG);
        forget(&config).map_err(|e| {
            format!("`{}` in the container can't be brought in order, so the task wasn't sent: {e}", config.display())
        })?;
        Ok(Self { login, config })
    }

    /// Waits until Claude shows the login's account: none then, and when it `exited` before.
    pub fn unproved(&self, exited: &AtomicBool) -> Option<Unproved> {
        let start = clock::instant();
        while !exited.load(Ordering::SeqCst) {
            // Read while Claude writes it, it can be cut short.
            let config = files::read_json::<Value>(&self.config).ok().flatten();
            if let Some(shown) = config.and_then(|c| crate::cli::limits::claude_account(&c)) {
                return (shown.id != self.login.account).then_some(Unproved::Another);
            }
            if clock::elapsed(start) >= SHOWS {
                return Some(Unproved::Silent);
            }
            clock::sleep(STEP);
        }
        None
    }

    pub fn words(&self, why: Unproved) -> String {
        let pool = &self.login.pool;
        match why {
            Unproved::Silent => format!(
                "Claude in the container didn't show the account of Claude pool `{pool}`, so the task wasn't sent: its \
                 provider can't be reached from the container, or refused the login"
            ),
            Unproved::Another => format!(
                "Claude in the container signed in to another account than Claude pool `{pool}`'s, so the task wasn't \
                 sent"
            ),
        }
    }
}

fn forget(config: &Path) -> std::io::Result<()> {
    let Some(mut known) = files::read_json::<Value>(config)? else { return Ok(()) };
    let fields = known.as_object_mut().ok_or_else(|| std::io::Error::other("it holds no JSON object"))?;
    let had = [fields.remove("oauthAccount"), fields.remove("primaryApiKey")];
    if had.iter().all(Option::is_none) {
        return Ok(());
    }
    files::write_whole_preserving(config, &serde_json::to_vec(&known)?, std::fs::metadata(config)?.permissions())
}

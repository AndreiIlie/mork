// In a seat's container: its CLI signs in with nothing but the login the turn was handed. Claude gets the task once it
// shows that login's account; whoever speaks Codex's input asks it; agy shows none, and is left no other to find.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mork_types::config::Cli;
use serde_json::Value;

use super::record::STEP;
use crate::container_login::{self, Handed, Turn};
use crate::{agy_login, clock, files, login_files, seat_homes};

/// How often it is started before the turn is refused: it asks its provider for the account once, at its start.
pub(super) const STARTS: u32 = 3;
const SHOWS: Duration = Duration::from_secs(20);

// What the image may set to send a CLI to another provider or login: all that begins as these do.
const CLAUDE: [&str; 4] = ["ANTHROPIC_", "CLAUDE_", "USE_LOCAL_OAUTH", "USE_STAGING_OAUTH"];
const CODEX: [&str; 2] = ["OPENAI_", "CODEX_"];
const VIBE: [&str; 2] = ["VIBE_", "MISTRAL_"];
const AGY: [&str; 4] = ["AGY_", "ANTIGRAVITY_", "GEMINI_", "GOOGLE_"];
// Codex's own home here, kept with its sessions: the image's `~/.codex` stays as it is.
const CODEX_HOME: &str = ".mork/codex";

/// Takes the image's own settings of the CLI from its environment, but for those `named`, which Mork set.
pub(super) fn clean(cmd: &mut Command, cli: Cli, named: &str) {
    let its_own: &[&str] = match cli {
        Cli::Codex => &CODEX,
        Cli::Agy => &AGY,
        Cli::Vibe => &VIBE,
        Cli::Claude => &CLAUDE,
    };
    for (name, _) in std::env::vars_os() {
        let Some(n) = name.to_str() else { continue };
        // Vibe reads its own in any case.
        let shown = if cli == Cli::Vibe { n.to_ascii_uppercase() } else { n.to_owned() };
        let its = its_own.iter().any(|p| shown.starts_with(p));
        if its && !named.split(',').any(|kept| kept == n) {
            cmd.env_remove(n);
        }
    }
}

/// Brings Codex's home in order for the turn: signed in with its login alone, and with no settings.
pub(super) fn codex_home(job: &str) -> Result<PathBuf, String> {
    handed(job, Cli::Codex)?;
    let dir = home()?.join(CODEX_HOME);
    let ready = || {
        std::fs::create_dir_all(&dir)?;
        for name in ["config.toml", "environments.toml"] {
            files::write_whole(&dir.join(name), b"")?;
        }
        files::link_whole(
            &dir.join(login_files::CODEX_HANDED),
            &container_login::handed(&super::handed_login(), Cli::Codex),
        )
    };
    ready().map_err(|e| {
        format!("`{}` in the container can't be brought in order, so the task wasn't sent: {e}", dir.display())
    })?;
    Ok(dir)
}

/// Brings the home in order for agy: signed in with the turn's login alone, with the operator's style, and with none of
/// the settings there, which can name an API key's provider.
pub(super) fn agy_home(job: &str) -> Result<(), String> {
    handed(job, Cli::Agy)?;
    let home = home()?;
    let (state, plugin) = (home.join(agy_login::STATE), home.join(seat_homes::STYLE_PLUGIN));
    let ready = || {
        std::fs::create_dir_all(&state)?;
        files::write_whole(&state.join("settings.json"), b"{}")?;
        files::link_whole(
            &home.join(crate::cli::agy::TOKEN),
            &container_login::handed(&super::handed_login(), Cli::Agy),
        )?;
        let style = super::handed_style();
        if style.exists() {
            std::fs::create_dir_all(plugin.parent().unwrap_or(&home))?;
            return files::link_whole(&plugin, &style);
        }
        // A turn before may have had one.
        if std::fs::read_link(&plugin).is_ok_and(|to| to == style) {
            std::fs::remove_file(&plugin)?;
        }
        Ok(())
    };
    ready().map_err(|e: std::io::Error| {
        format!("`{}` in the container can't be brought in order, so the task wasn't sent: {e}", state.display())
    })
}

fn handed(job: &str, cli: Cli) -> Result<Turn, String> {
    let login = Handed::read(&super::handed_login(), cli).map(|h| h.mork).filter(|t| t.job == job);
    login.ok_or_else(|| "the container holds no login for this turn, so its task wasn't sent".into())
}

pub(super) fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| "the image's user has no HOME".into())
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
        let login = handed(job, Cli::Claude)?;
        let config = home()?.join(login_files::CLAUDE_CONFIG);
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

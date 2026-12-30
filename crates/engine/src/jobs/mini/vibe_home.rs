// In a seat's container: Vibe's state, in a folder of Mork's own beside the image's `~/.vibe`, and its private copy of the
// login that the turn was handed. Vibe refuses a link there, so the copy is made for each turn and removed at its end.

use std::fs::OpenOptions;
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mork_types::config::Cli;

use super::login::home;
use super::record::TurnDir;
use crate::container_login::Handed;
use crate::{clock, files, vibe_login};

/// The variable that tells the holder the seats' shared compaction cap.
pub const CAP: &str = "MORK_CONTEXT_CAP";

const DIR: &str = ".mork/vibe";
const COPY: &str = "oidc_tokens.json";
// The one name that a copy has before it is whole, so that it can always be found.
const PART: &str = ".oidc_tokens.json.mork";
const LOOKS: Duration = Duration::from_millis(500);

/// Brings the folder in order for turn `job`: its settings are Mork's, and its login the turn's alone.
pub(super) fn ready(job: &str) -> Result<PathBuf, String> {
    let dir = home()?.join(DIR);
    let store = handed(job).ok_or("the container holds no login for this turn, so its task wasn't sent")?;
    let cap = std::env::var(CAP).ok().and_then(|c| c.parse().ok());
    let ready = || {
        std::fs::create_dir_all(&dir)?;
        gone(std::fs::remove_file(dir.join(".env")))?;
        files::write_whole(&dir.join("config.toml"), crate::cli::vibe::seat_config_toml(cap).as_bytes())?;
        files::write_whole(&dir.join("auth_mechanism.json"), vibe_login::AUTH_MECHANISM_BYTES)?;
        copy(&dir, &store)
    };
    ready().map_err(|e: io::Error| {
        format!("`{}` in the container can't be brought in order, so the task wasn't sent: {e}", dir.display())
    })?;
    Ok(dir)
}

/// Keeps the copy in step with what the host hands the turn, until its CLI has `exited`.
pub(super) fn follow(turn: &TurnDir, job: &str, dir: &Path, exited: &AtomicBool) {
    let mut had = handed(job);
    let mut looked = clock::instant();
    while !exited.load(Ordering::SeqCst) {
        clock::sleep(super::record::STEP);
        if clock::elapsed(looked) < LOOKS {
            continue;
        }
        looked = clock::instant();
        let now = handed(job).filter(|n| had.as_ref() != Some(n));
        // A turn whose records are gone is being ended.
        let Some(store) = now.filter(|_| turn.lock().exists()) else { continue };
        match copy(dir, &store) {
            Ok(()) => had = Some(store),
            Err(e) => eprintln!("container-hold: the renewed login couldn't be taken: {e}"),
        }
    }
}

/// Removes the copy, whole or not. An error means that one may be left.
pub(super) fn cleared() -> Result<(), String> {
    let dir = home()?.join(DIR);
    for name in [PART, COPY] {
        let path = dir.join(name);
        gone(std::fs::remove_file(&path)).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

fn handed(job: &str) -> Option<Vec<u8>> {
    Handed::read(&super::handed_login(), Cli::Vibe).filter(|h| h.mork.job == job)?.vibe_store().ok()
}

fn copy(dir: &Path, store: &[u8]) -> io::Result<()> {
    let part = dir.join(PART);
    gone(std::fs::remove_file(&part))?;
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?.write_all(store)?;
    std::fs::rename(&part, dir.join(COPY))
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    removed
        .or_else(|e| if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) { Ok(()) } else { Err(e) })
}

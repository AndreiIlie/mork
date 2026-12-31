// An older build's mock outlives its clone (fac-591): saved in Mork's home before the clone goes, and never put into
// a later run's.

use std::path::Path;

use mork_types::CardId;

use super::handoff::{preserve_with_modes, recorded};
use crate::paths::Home;

// Where older builds' seats made a card's mock in its clone.
const FOLDER: &str = ".git/mork-mock";

/// The clone's mock copied to `mocks/<card>/` before the clone goes, replacing an older run's copy: its file count,
/// none when the clone has none. A failure keeps the clone, for the removal's retry, which reuses this run's whole copy.
pub(super) fn keep(home: &Home, card: &CardId, run: u32, clone: &Path) -> Result<Option<usize>, String> {
    let to = home.mocks().join(card.as_str());
    let failed = |e: std::io::Error| format!("{card}'s mock wasn't kept: {e}");
    // A retry's first try may have removed part of the clone's mock after recording it whole, and a clone the copy
    // never went into whole holds at most part of it: either way the copy is the card's whole mock.
    let reused = run_of(&to, RUN).map_err(failed)? == Some(run) || run_of(&to, RESTORED).map_err(failed)? != Some(run);
    if reused && let Some(kept) = recorded(&to).map_err(failed)? {
        return Ok(Some(kept.files.len()));
    }
    let kept = preserve_with_modes(clone, FOLDER, &to).map_err(failed)?;
    if kept.is_some() {
        crate::files::write_whole(&marker(&to, RUN), run.to_string().as_bytes()).map_err(failed)?;
    }
    Ok(kept.map(|k| k.files.len()))
}

// Beside the copy: `<card>.run`, the run whose removal recorded it, and `<card>.restored`, the run whose clone an
// older build put it into whole.
const RUN: &str = "run";
const RESTORED: &str = "restored";

fn marker(to: &Path, which: &str) -> std::path::PathBuf {
    let mut name = to.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{which}"));
    to.with_file_name(name)
}

fn run_of(to: &Path, which: &str) -> std::io::Result<Option<u32>> {
    match std::fs::read_to_string(marker(to, which)) {
        Ok(run) => run.trim().parse().map(Some).map_err(std::io::Error::other),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

// A failed train run's whole log is copied to where the seats of each card its news reaches can read it, out of Git's
// sight: into the card's clone (fac-164), or a container card's `work/` folder.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use mork_core::container::clones;
use mork_core::queue::suite_log::{BESIDE, COPIES};
use mork_types::CardId;
use mork_types::card::{Card, Mode};

use super::Engine;
use crate::jobs::suite_lines::{READ, read_some};

/// Where a card's seats find a copy of a failed run's log: in `dir` beneath `root`.
pub(super) struct Place {
    card: CardId,
    root: PathBuf,
    dir: PathBuf,
}

impl Engine {
    /// Where the log of a run of `c` is copied: for the card itself, and for our card that holds the PR it ran.
    pub(super) fn log_places(&self, c: &Card) -> Vec<Place> {
        let ours = c.pr.and_then(|pr| mork_core::queue::approval::owner(&self.state, c.project.as_str(), pr));
        let ours = ours.filter(|o| o.id != c.id);
        std::iter::once(c).chain(ours).filter_map(|c| self.log_place(c)).collect()
    }

    // The host has no clone of a container card's. A review there reads no log of its own run.
    fn log_place(&self, c: &Card) -> Option<Place> {
        let (root, dir) = match (clones::owns(c), c.mode) {
            (true, Mode::Review) => return None,
            (true, _) => (self.opts.home.work(), Path::new(c.id.as_str()).join(BESIDE)),
            (false, _) => (self.clone_dir(c.id.as_str()), PathBuf::from(COPIES)),
        };
        Some(Place { card: c.id.clone(), root, dir })
    }
}

/// Copies the job's log to each place: the copy's path, by card.
pub(super) fn copies(places: &[Place], io: &Path, job: &str) -> BTreeMap<CardId, String> {
    places.iter().filter_map(|p| Some((p.card.clone(), copied(&p.root, &p.dir, io, job)?))).collect()
}

// The job's `suite.out` under `io` copied into `dir` beneath `root` one piece at a time; none when there is no such
// root or the copy fails. Every step stays beneath the root through no link an agent planted there (R9).
fn copied(root: &Path, dir: &Path, io: &Path, job: &str) -> Option<String> {
    for folder in [dir.parent()?, dir] {
        mork_sys::mkdir_beneath(root, folder).ok()?;
    }
    let file: PathBuf = dir.join(format!("{job}.out"));
    let mut log = crate::files::regular_file_beneath(io, Path::new("suite.out")).ok()?;
    // An earlier settling of the same job may have left its copy: the append starts from an empty file.
    mork_sys::write_beneath(root, &file, b"").ok()?;
    let mut copy = mork_sys::append_beneath(root, &file).ok()?;
    let mut buf = vec![0; READ];
    loop {
        match read_some(&mut log, &mut buf).ok()? {
            0 => return Some(root.join(file).display().to_string()),
            n => copy.write_all(&buf[..n]).ok()?,
        }
    }
}

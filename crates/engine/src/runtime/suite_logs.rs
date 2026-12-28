// A failed train run's whole log is copied into the clone of each card its news reaches (fac-164), where that
// card's seats can read it and git sees nothing: `<clone>/.git/mork/suite-logs/<job>.out`. A container's clone is out of
// the host's reach, so a run apart from it leaves its log in the card's `work/` folder, which its seats get a copy of.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use mork_core::queue::suite_log::{BESIDE, COPIES};
use mork_types::CardId;
use mork_types::card::Card;

use super::Engine;
use super::work_plan::Worktree;
use crate::jobs::suite_lines::{READ, read_some};

impl Engine {
    // The copies of the run's log, by card: its own card's, and our card's that holds the PR it ran.
    pub(super) fn suite_logs(&self, c: &Card, io: &Path, job: &str) -> BTreeMap<CardId, String> {
        let ours = c.pr.and_then(|pr| mork_core::queue::approval::owner(&self.state, c.project.as_str(), pr));
        let cards = std::iter::once(&c.id).chain(ours.map(|o| &o.id));
        cards.filter_map(|id| Some((id.clone(), copied(&self.builder_dir(id), Path::new(COPIES), io, job)?))).collect()
    }
}

impl Worktree {
    // The log of a full card's run in its verification container, where its seats' next turns find it.
    pub(super) fn log_beside(&self, io: &Path, job: &str) -> BTreeMap<CardId, String> {
        let copy = copied(&self.home.work(), &Path::new(self.card.id.as_str()).join(BESIDE), io, job);
        copy.map(|path| (self.card.id.clone(), path)).into_iter().collect()
    }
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

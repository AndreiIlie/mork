// A failed train run's whole log is copied into the clone of each card its news reaches (fac-164), where that
// card's seats can read it and git sees nothing: `<clone>/.git/mork/suite-logs/<job>.out`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use mork_types::CardId;
use mork_types::card::Card;

use super::Engine;
use crate::jobs::suite_lines::{READ, read_some};

impl Engine {
    // The copies of the run's log, by card: its own card's, and our card's that holds the PR it ran.
    pub(super) fn suite_logs(&self, c: &Card, io: &Path, job: &str) -> BTreeMap<CardId, String> {
        let ours = c.pr.and_then(|pr| mork_core::queue::approval::owner(&self.state, c.project.as_str(), pr));
        let cards = std::iter::once(&c.id).chain(ours.map(|o| &o.id));
        cards.filter_map(|id| Some((id.clone(), copied(&self.clone_dir(id.as_str()), io, job)?))).collect()
    }
}

// The job's `suite.out` under `io` copied under the clone's `.git/` one piece at a time; none when the card has
// no clone or the copy fails. Every step stays beneath the clone through no link an agent planted there (R9).
fn copied(clone: &Path, io: &Path, job: &str) -> Option<String> {
    let dir = Path::new(mork_core::queue::suite_log::COPIES);
    for folder in [Path::new(".git/mork"), dir] {
        mork_sys::mkdir_beneath(clone, folder).ok()?;
    }
    let file: PathBuf = dir.join(format!("{job}.out"));
    let mut log = crate::files::regular_file_beneath(io, Path::new("suite.out")).ok()?;
    // An earlier settling of the same job may have left its copy: the append starts from an empty file.
    mork_sys::write_beneath(clone, &file, b"").ok()?;
    let mut copy = mork_sys::append_beneath(clone, &file).ok()?;
    let mut buf = vec![0; READ];
    loop {
        match read_some(&mut log, &mut buf).ok()? {
            0 => return Some(clone.join(file).display().to_string()),
            n => copy.write_all(&buf[..n]).ok()?,
        }
    }
}

#[cfg(test)]
mod tests {
    // why: a failed fixture or assertion must fail the test.
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::fs;

    // fac-970: the copy is made in pieces, still through no link planted in the clone.
    #[test]
    fn a_log_is_copied_whole_into_the_clone_and_never_through_a_planted_link() {
        let temp = std::env::temp_dir().join(format!("suite-copies-{}", crate::random::uuid().unwrap()));
        let (io, clone, outside) = (temp.join("io"), temp.join("clone"), temp.join("outside"));
        for dir in [&io, &clone.join(".git"), &outside] {
            fs::create_dir_all(dir).unwrap();
        }
        let log: Vec<u8> = (0..200 * 1024).map(|n| b"suite output\n"[n % 13]).collect();
        fs::write(io.join("suite.out"), &log).unwrap();

        let copy = copied(&clone, &io, "job-1").unwrap();
        assert_eq!(copy, clone.join(".git/mork/suite-logs/job-1.out").display().to_string());
        assert_eq!(fs::read(&copy).unwrap(), log);
        assert_eq!(copied(&clone, &io, "job-1").as_deref(), Some(copy.as_str()));
        assert_eq!(fs::read(&copy).unwrap(), log, "a second copy of the same job appended to the first");

        fs::remove_dir_all(clone.join(".git/mork/suite-logs")).unwrap();
        std::os::unix::fs::symlink(&outside, clone.join(".git/mork/suite-logs")).unwrap();
        assert_eq!(copied(&clone, &io, "job-1"), None);
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_dir_all(temp).unwrap();
    }
}

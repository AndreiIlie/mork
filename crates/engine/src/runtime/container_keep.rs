// Before the container of a full card's builder is removed: its handoff, the commits Mork never took and its uncommitted
// changes go to the project's records. A save that fails keeps the container.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mork_core::container::clones;
use mork_types::CardId;
use mork_types::job::ExitRecord;
use mork_types::mini::{Ask, Keep, Recorded, Run, Said};
use serde_json::{Value, json};

use super::act_run::Call;
use super::{container_work, handoff};
use crate::jobs::container_work::{KEPT, ORDER, Order, Work, hand};
use crate::jobs::docker_attach::owned::BINARY;
use crate::jobs::folder::JobDir;
use crate::jobs::mini::{Folder, Line};
use crate::{clock, files, random};

const LONGEST: Duration = Duration::from_secs(15 * 60);
const STEP: Duration = Duration::from_millis(100);

/// The container whose clone is packed, over its Mini-Mork's `line`.
pub(super) struct Packing<'a> {
    pub c: &'a Call,
    pub card: &'a CardId,
    pub folder: &'a Folder,
    pub recorded: &'a Recorded,
}

impl Packing<'_> {
    /// Where the records have what the clone still held; none when Docker no longer has the container. A copy recorded
    /// whole was made by an earlier try.
    pub(super) fn save(&self, line: &mut Line, keep: &Keep) -> io::Result<Option<Value>> {
        let c = self.c;
        let to = c.home.records().join(keep.project.as_str()).join(mork_core::memory::handoff_dir(self.card, keep.run));
        let words = |e: io::Error| {
            let why = format!("{}'s work in its container wasn't kept, so the container stays: {e}", self.card);
            io::Error::new(e.kind(), why)
        };
        let mut copied = handoff::recorded(&to).map_err(words)?;
        if copied.is_none() {
            if !self.awake(line).map_err(words)? {
                return Ok(None);
            }
            let into = self.packed(line, keep).map_err(words)?;
            copied = handoff::preserve_folder(&into, "all", &to).map_err(words)?;
        }
        Ok(copied.map(|h| json!({"dir": to, "files": h.files, "skipped": h.skipped})))
    }

    // Started again if Docker had stopped it; false when it is gone.
    fn awake(&self, line: &mut Line) -> io::Result<bool> {
        line.ask(&Ask::Ready(self.recorded.clone()))?;
        loop {
            match line.said()? {
                Some(Said::Ready { .. }) => return Ok(true),
                Some(Said::Failed { gone: true, .. }) => return Ok(false),
                Some(Said::Failed { words, .. }) => return Err(io::Error::other(words)),
                Some(_) => {}
                None => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "its Mini-Mork ended")),
            }
        }
    }

    // The folder that holds the pack unpacked.
    fn packed(&self, line: &mut Line, keep: &Keep) -> io::Result<PathBuf> {
        let dir = self.job(keep)?;
        let job = dir.dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        hand(&self.folder.work(), &job, &dir.io())?;
        let argv = [BINARY, "container-work", &job].map(str::to_owned).to_vec();
        let (container, env) = (self.recorded.clone(), Default::default());
        let run = Run { container, job: dir.dir.display().to_string(), argv, env, live: None, cwd: None };
        line.ask(&Ask::Run(Box::new(run)))?;
        let exit = ended(&dir)?;
        if exit.code != Some(0) {
            let said = std::fs::read_to_string(dir.err()).unwrap_or_default();
            let why = exit.error.or(exit.lost).unwrap_or_else(|| said.trim().to_owned());
            return Err(io::Error::other(why));
        }
        container_work::received(&dir.out(), &dir.io(), false).map_err(io::Error::other)?;
        let into = self.folder.keeping().join("unpacked");
        fresh_dir(&into)?;
        crate::jobs::container_work::unpack(self.c.home.root(), &dir.io().join(KEPT), &into.join("all"))
            .map_err(io::Error::other)?;
        Ok(into)
    }

    // A try cut short is gone on with, so that nothing is packed twice at once; a failed one is made again.
    fn job(&self, keep: &Keep) -> io::Result<JobDir> {
        let all = self.folder.keeping();
        std::fs::create_dir_all(&all)?;
        for e in std::fs::read_dir(&all)? {
            let dir = JobDir::new(e?.path());
            if !dir.io().join(ORDER).exists() {
                continue;
            }
            let exit = files::read_json::<ExitRecord>(&dir.exit_path())?;
            if exit.is_none_or(|e| e.code == Some(0)) {
                return Ok(dir);
            }
        }
        std::fs::remove_dir_all(&all)?;
        let dir = JobDir::new(all.join(format!("keep-{}", random::salt().map_err(io::Error::other)?)));
        std::fs::create_dir_all(dir.io())?;
        let known = keep.known.iter().map(ToString::to_string).collect();
        let order = Order { dir: clones::place(keep.project.as_str()), work: Work::Keep { known } };
        files::write_json(&dir.io().join(ORDER), &order)?;
        Ok(dir)
    }
}

fn ended(dir: &JobDir) -> io::Result<ExitRecord> {
    let start = clock::instant();
    while clock::elapsed(start) < LONGEST {
        if let Some(exit) = files::read_json(&dir.exit_path())? {
            return Ok(exit);
        }
        clock::sleep(STEP);
    }
    Err(io::Error::other(format!("it was still being packed after {} minutes", LONGEST.as_secs() / 60)))
}

// Made empty: one left over from a try cut short is removed first.
fn fresh_dir(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::create_dir_all(dir)
}

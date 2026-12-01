// An Arena side's clones are made fresh and bundled, its captured head brought into the mirror, and a match's
// folders removed, off the dispatch loop as a card's are (fac-836): each is a whole tree, or a project's history.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mork_types::Sha;
use mork_types::arena::{self, End, Seat, SideName, Submission};
use mork_types::job::JobKind;
use mork_types::state::Job;
use mork_types::work::{ArenaWork, Purpose};

use super::work::{Plan, failed, finished, fresh_dir, json_of, plan};
use super::{Engine, Input};
use crate::git::mirror;
use crate::jobs::folder::JobDir;
use crate::jobs::work::{BundleIn, Order};
use crate::lock::Lock;
use crate::paths::Home;

// The branch checked out in a side's clone and in its runs' clone.
const BRANCH: &str = "arena";
// Where the side's head is fetched in its runs' clone.
pub(super) const HEAD: &str = "refs/mork/head";

/// An Arena side's clone or runs' clone, planned on a thread of its own: its folder made fresh, its commit bundled.
pub(super) struct ArenaClone {
    home: Home,
    purpose: Purpose,
    project: String,
    argv: Vec<String>,
    dir: PathBuf,
    name: String,
    commit: String,
    file: &'static str,
    into: String,
    exclude: Vec<String>,
}

impl ArenaClone {
    pub(super) fn project(&self) -> &str {
        &self.project
    }

    /// The clone's job, its bundle kept beside the mirror in `exports` until the job's folder holds it.
    pub(super) fn plan(&self, exports: &mut Vec<PathBuf>) -> Result<Plan, String> {
        fresh_dir(&self.dir)?;
        let (bundle, r) = super::work_plan::bundle_of(&self.home, &self.project, &self.name, &self.commit, exports)?;
        let order = Order::Clone {
            from: BundleIn { bundle: format!("{{io}}/{}", self.file), r#ref: r, into: self.into.clone() },
            branch: BRANCH.into(),
            start: self.into.clone(),
            exclude: self.exclude.clone(),
            base: None,
            local_base: None,
            previous: None,
            extra: Vec::new(),
            rebase_previous: None,
        };
        let d = self.dir.display().to_string();
        let mut pl = plan(&self.purpose, JobKind::Bundle, self.argv.clone(), &d, &self.project).rw(d);
        pl.files.insert("work.json".into(), json_of(&order)?);
        pl.copies.insert(self.file.into(), bundle);
        Ok(pl)
    }
}

/// A side's capture as its worker reads it: what its turns cost and took, read on the loop, and where its head goes.
pub(super) struct CaptureRead {
    home: Home,
    project: String,
    start: String,
    head_ref: String,
    spent: Submission,
}

impl CaptureRead {
    // Its committed head into the mirror, under `refs/arena/<match>/<side>`, and the files and lines it changed.
    fn read(self, io: &Path) -> Result<Submission, String> {
        let status = super::work_end::read_report(io, "status.json").ok_or("it wrote no status.json")?;
        let mut s = self.spent;
        let head = status["head"].as_str().filter(|h| *h != self.start && status["bundle"] == true);
        let Some(head) = head else { return Ok(s) };
        let mirror = mirror::ensure(&self.home, &self.project)?;
        let got = mirror::bundle_in(&self.home, &mirror, &io.join("out.bundle"), &self.head_ref)?;
        if got != head {
            return Err(format!("the bundle holds {got}, not the head {head} its status named"));
        }
        let stats = mirror::numstat(&self.home, &mirror, &self.start, &got)?;
        s.files = u64::try_from(stats.len()).unwrap_or(u64::MAX);
        (s.added, s.removed) = (stats.iter().map(|f| f.added).sum(), stats.iter().map(|f| f.removed).sum());
        s.head = Some(Sha::new(got).0);
        Ok(s)
    }
}

/// The Arena folders under removal, each handed to one thread at a time.
#[derive(Debug, Default, Clone)]
pub(super) struct Sweeping(Arc<Lock<BTreeSet<PathBuf>>>);

impl Engine {
    /// What an Arena side's clone, on its start commit, or its runs' clone, on its captured head, needs off the loop.
    pub(super) fn arena_clone(&self, purpose: &Purpose) -> Result<ArenaClone, String> {
        let Purpose::Arena { id, side, work } = purpose else { return Err("not an Arena side's work".into()) };
        let m = self.arena_match(id)?;
        let project = self.project(m.task.project.as_str())?;
        let named = |what: &str| format!("arena-{id}-{}{what}", side.as_str());
        let (dir, name, commit, file, into) = match work {
            ArenaWork::Clone => {
                let into = format!("refs/remotes/origin/{}", project.base);
                (self.match_dir(id).join(side.as_str()), named(""), m.task.start.clone(), "start.bundle", into)
            }
            ArenaWork::RunClone { .. } => {
                let head = super::arena_runs::head_of(m, *side)?;
                (self.run_dir(id, *side), named("-head"), head, "head.bundle", HEAD.to_owned())
            }
            ArenaWork::Install | ArenaWork::Capture { .. } | ArenaWork::Run { .. } | ArenaWork::Walls { .. } => {
                return Err("not an Arena clone".into());
            }
        };
        Ok(ArenaClone {
            home: self.opts.home.clone(),
            purpose: purpose.clone(),
            project: m.task.project.to_string(),
            argv: self.work_argv(),
            dir,
            name,
            commit,
            file,
            into,
            exclude: project.copy,
        })
    }

    /// A side's capture ended: its head is read into the mirror on a worker, under its project's lock, as a
    /// candidate's is; false for any other job.
    pub(super) fn read_capture(&mut self, job: &Job, purpose: &Purpose, io: &Path) -> bool {
        let Purpose::Arena { id, side, work: ArenaWork::Capture { end } } = purpose else { return false };
        let read = match self.capture_read(id, *side, *end) {
            Ok(read) => read,
            Err(why) => {
                self.finish_work(job, failed(why));
                return true;
            }
        };
        let lock = self.pipe.locks.of(&read.project);
        self.pipe.work.settling.insert(job.id.clone(), None);
        let (job, io, tx) = (job.id.clone(), io.to_path_buf(), self.tx.clone());
        std::thread::spawn(move || {
            let _held = lock.lock();
            let read = read.read(&io).and_then(|s| serde_json::to_value(s).map_err(|e| e.to_string()));
            let end = read.map(finished).unwrap_or_else(failed);
            let _ = tx.send(Input::WorkRead { job, end: Box::new(end) });
        });
        true
    }

    // What its turns cost and took, from the store, and what its worker needs to bring its head in.
    fn capture_read(&self, id: &str, side: SideName, end: End) -> Result<CaptureRead, String> {
        let m = self.arena_match(id)?;
        let key = arena::seat_key(id, Seat::Side(side));
        let (cost_micros, cost_unknown, turns) =
            self.store.seat_spend(&key, m.started_ms).map_err(|e| e.to_string())?;
        let ms = turns.iter().map(|(job, created)| turn_ms(&self.opts.home, job, *created)).sum();
        let spent = Submission { end, head: None, files: 0, added: 0, removed: 0, cost_micros, cost_unknown, ms };
        Ok(CaptureRead {
            home: self.opts.home.clone(),
            project: m.task.project.to_string(),
            start: m.task.start.clone(),
            head_ref: arena::head_ref(id, side),
            spent,
        })
    }

    // Removed on a thread of their own, as a card's clone is by its action: a folder already being removed isn't
    // handed out again, and one that can't go is tried at a later sweep.
    pub(super) fn remove_off_loop(&self, dirs: Vec<PathBuf>) {
        let sweeping = self.pipe.work.sweeping.clone();
        let fresh: Vec<PathBuf> = {
            let mut under_way = sweeping.0.lock();
            dirs.into_iter().filter(|d| under_way.insert(d.clone())).collect()
        };
        if fresh.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            for dir in fresh {
                let _ = std::fs::remove_dir_all(&dir);
                sweeping.0.lock().remove(&dir);
            }
        });
    }

    /// The side's runs' folders whose results are in and that no job runs in, to remove.
    pub(super) fn runs_swept(&self, m: &mork_types::arena::Match) -> Vec<PathBuf> {
        SideName::BOTH
            .into_iter()
            .filter(|side| m.side(*side).results_in())
            .map(|side| self.run_dir(&m.id, side))
            .filter(|dir| dir.exists() && !self.runs_in(dir))
            .collect()
    }

    /// Whether a job not yet settled runs in `dir`.
    pub(super) fn runs_in(&self, dir: &std::path::Path) -> bool {
        let jobs = self.state.jobs.values().filter(|j| j.settled.is_none());
        jobs.map(|j| std::path::Path::new(&j.spec.cwd)).any(|cwd| cwd.starts_with(dir))
    }
}

// A turn's run time, to its job's own end as its exit record holds it; one with no record ran until its output's
// last write, never to a settlement a restart may have made long after.
fn turn_ms(home: &Home, job: &str, created: i64) -> u64 {
    let dir = JobDir::new(home.job(job));
    let ended = match dir.exit() {
        Ok(Some(exit)) => Some(exit.ended_ms),
        Ok(None) | Err(_) => [dir.out(), dir.err()].into_iter().filter_map(|f| last_write(&f)).max(),
    };
    u64::try_from(ended.unwrap_or(created).saturating_sub(created)).unwrap_or(0)
}

fn last_write(file: &Path) -> Option<i64> {
    let at = std::fs::metadata(file).and_then(|m| m.modified()).ok()?;
    i64::try_from(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()
}

// An Arena side's clones are made fresh and bundled, and a match's folders removed, off the dispatch loop as a
// card's are (fac-836): each is a whole tree, or a bundle of a project's history.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use mork_types::arena::SideName;
use mork_types::job::JobKind;
use mork_types::work::{ArenaWork, Purpose};

use super::Engine;
use super::work::{Plan, fresh_dir, json_of, plan};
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
            ArenaWork::RunClone => {
                let head = super::arena_runs::head_of(m, *side)?;
                (self.run_dir(id, *side), named("-head"), head, "head.bundle", HEAD.to_owned())
            }
            ArenaWork::Install | ArenaWork::Capture { .. } | ArenaWork::Run | ArenaWork::Walls { .. } => {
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

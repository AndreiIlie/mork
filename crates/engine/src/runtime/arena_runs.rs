// An Arena side's checks and suite at work (fac-836): the merge train's run in a fresh clone of its captured head
// beside its own clone, never in it, read as the train reads one; the runs' clone goes once its results are in.

use std::path::{Path, PathBuf};

use mork_core::decide::JobEnd;
use mork_types::Sha;
use mork_types::arena::{Match, SideName};
use mork_types::job::JobKind;
use mork_types::work::{ArenaRun, ArenaWork, Purpose};
use serde_json::json;

use super::Engine;
use super::work::{Plan, finished, fresh_dir, json_of, plan};
use crate::jobs::runner::FinalChecks;
use crate::jobs::work::{BundleIn, Order};

// Where the side's head is fetched in its runs' clone, and the branch checked out at it.
const HEAD: &str = "refs/mork/head";
const BRANCH: &str = "arena";

fn head_of(m: &Match, side: SideName) -> Result<String, String> {
    m.side(side).submission.as_ref().and_then(|s| s.head.clone()).ok_or_else(|| "its side committed nothing".into())
}

impl Engine {
    /// Where a side's checks and suite run: beside its own clone in the match's folder, never in it.
    pub(super) fn run_dir(&self, id: &str, side: SideName) -> PathBuf {
        self.match_dir(id).join(format!("run-{}", side.as_str()))
    }

    /// The job of a side's runs' clone, of its walled run, or of Mork's own wall tests outside every wall.
    pub(super) fn plan_arena_run(&self, purpose: &Purpose) -> Result<Plan, String> {
        let Purpose::Arena { id, side, work } = purpose else { return Err("not an Arena side's work".into()) };
        let m = self.arena_match(id)?;
        let name = m.task.project.as_str();
        let project = self.project(name)?;
        let head = head_of(m, *side)?;
        let dir = self.run_dir(id, *side);
        let d = dir.display().to_string();
        if *work == ArenaWork::RunClone {
            fresh_dir(&dir)?;
            let (bundle, r) = self.arena_bundle(m, &format!("arena-{id}-{}-head", side.as_str()), &head)?;
            let order = Order::Clone {
                from: BundleIn { bundle: "{io}/head.bundle".into(), r#ref: r, into: HEAD.into() },
                branch: BRANCH.into(),
                start: HEAD.into(),
                exclude: project.copy.clone(),
                base: None,
                local_base: None,
                previous: None,
                extra: Vec::new(),
                rebase_previous: None,
            };
            let mut pl = plan(purpose, JobKind::Bundle, self.work_argv(), &d, name).rw(d);
            pl.files.insert("work.json".into(), json_of(&order)?);
            pl.copies.insert("head.bundle".into(), bundle);
            return Ok(pl);
        }
        // Mork's own suite runs in the train's two phases: the second outside every wall, its install done (fac-65).
        let walls = matches!(work, ArenaWork::Walls { .. });
        let own = self.ctx.config.mork.project.as_ref().is_some_and(|p| p.as_str() == name);
        let checks = project.checks.as_ref().filter(|_| !walls);
        let order = Order::Final {
            expect: head,
            install: project.install.clone().filter(|_| !walls),
            checks: checks.map(|k| FinalChecks { command: k.command.clone(), base: m.task.start.clone() }),
            test: Some(project.test.clone()).filter(|t| !t.trim().is_empty()),
            phase: own.then(|| if walls { "unwalled" } else { "walled" }.to_owned()),
        };
        let mut pl = plan(purpose, JobKind::Check, self.work_argv(), &d, name).rw(d);
        pl.unwalled = walls;
        if walls {
            pl.files.insert("tmp/.keep".into(), String::new());
        }
        if let Some(k) = checks {
            pl = pl.ro(self.checks_mount(&k.folder));
        }
        pl.files.insert("work.json".into(), json_of(&order)?);
        Ok(pl)
    }

    /// What a side's runs' clone or run found: the clone's copy files put in, or the run as the train reads one, with
    /// its suite's rows and count; `started` is the checks folder's commit as the run started.
    pub(super) fn arena_run_result(
        &self,
        purpose: &Purpose,
        io: &Path,
        started: Option<&str>,
    ) -> Result<JobEnd, String> {
        let Purpose::Arena { id, side, work } = purpose else { return Err("not an Arena side's work".into()) };
        let m = self.arena_match(id)?;
        let name = m.task.project.as_str();
        let project = self.project(name)?;
        let dir = self.run_dir(id, *side);
        if *work == ArenaWork::RunClone {
            for f in &project.copy {
                super::work_end::copy_in(&Path::new(&project.repo).join(f), &dir, f)
                    .map_err(|e| format!("the copy file {f}: {e}"))?;
            }
            return Ok(finished(json!({})));
        }
        let head = Sha::new(head_of(m, *side)?);
        let j = super::work_end::read_report(io, "final.json").ok_or("it wrote no final.json")?;
        let checks = j["checks_exit"].as_i64().and_then(|c| i32::try_from(c).ok()).map(|code| {
            let report = super::work_end::read_report(io, "final-checks.json");
            let mut run = self.final_checks(name, &head, &dir, code, report, started);
            self.keep_checks_failure(&mut run, j["checks_output"].as_str().unwrap_or_default());
            run
        });
        let run = super::queue_work::run_result(&head, &j, checks)?;
        let (ran, failed) = (run.ran, run.ran && run.exit != Some(0));
        let log = super::queue_work::suite_log(io).map(|b| String::from_utf8_lossy(&b).into_owned());
        let whole = log.unwrap_or_else(|| run.output.clone());
        let read = crate::arena::suite::read(&whole, &super::queue_work::packages(&dir), failed);
        let secrets = self.settings_secrets();
        let tail = read.tail.iter().map(|l| secrets.mask(l)).collect();
        let r = ArenaRun { run, failures: read.failures, tail, tests: read.tests.filter(|_| ran) };
        Ok(finished(serde_json::to_value(r).map_err(|e| e.to_string())?))
    }

    /// Removes a running match's runs' clones whose side's results are in, once no job runs in them.
    pub(super) fn sweep_runs(&self, m: &Match) {
        for side in SideName::BOTH {
            let dir = self.run_dir(&m.id, side);
            if !m.side(side).results_in() || !dir.exists() {
                continue;
            }
            let jobs = self.state.jobs.values().filter(|j| j.settled.is_none());
            if !jobs.map(|j| Path::new(&j.spec.cwd)).any(|cwd| cwd.starts_with(&dir)) {
                // Tried again at the next sweep when it can't be removed now.
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }
}

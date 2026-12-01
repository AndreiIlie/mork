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
use super::work::{Plan, finished, json_of, plan};
use crate::jobs::runner::FinalChecks;
use crate::jobs::work::Order;

/// The head a side submitted, its runs' clone made on it.
pub(super) fn head_of(m: &Match, side: SideName) -> Result<String, String> {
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
        if matches!(work, ArenaWork::RunClone { .. }) {
            return self.arena_clone(purpose)?.plan(&mut Vec::new());
        }
        // Mork's own suite runs in the train's two phases: the second outside every wall, its install done (fac-65).
        // Each runs the command its work was owed with, whatever a reload set since (M4.11).
        let (walls, test) = match work {
            ArenaWork::Run { test } => (false, test.clone()),
            ArenaWork::Walls { test, .. } => (true, Some(test.clone())),
            ArenaWork::Clone | ArenaWork::Install | ArenaWork::Capture { .. } | ArenaWork::RunClone { .. } => {
                return Err("not an Arena side's run".into());
            }
        };
        let own = self.ctx.config.mork.project.as_ref().is_some_and(|p| p.as_str() == name);
        let checks = project.checks.as_ref().filter(|_| !walls);
        let order = Order::Final {
            expect: head,
            install: project.install.clone().filter(|_| !walls),
            checks: checks.map(|k| FinalChecks { command: k.command.clone(), base: m.task.start.clone() }),
            test,
            // A wall-test run is owed outside every wall to the recorded tests alone, whatever the config says now.
            phase: if walls { Some("unwalled".to_owned()) } else { own.then(|| "walled".to_owned()) },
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
        if matches!(work, ArenaWork::RunClone { .. }) {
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
        let mut run = super::queue_work::run_result(&head, &j, checks)?;
        let secrets = self.settings_secrets();
        let install_failed = j["install_failed"] == true;
        // The runner heads a failed install's words with a line of its own: the why core gives says it.
        let output = if install_failed { run.output.split_once('\n').map_or("", |(_, w)| w) } else { &run.output };
        run.output = secrets.mask(output);
        let (ran, failed) = (run.ran && !install_failed, run.ran && run.exit != Some(0) && !install_failed);
        let log = super::queue_work::suite_log(io).map(|b| String::from_utf8_lossy(&b).into_owned());
        let whole = if ran { log.unwrap_or_else(|| run.output.clone()) } else { String::new() };
        let read = crate::arena::suite::read(&whole, &super::queue_work::packages(&dir), failed);
        let tail = read.tail.iter().map(|l| secrets.mask(l)).collect();
        let r = ArenaRun { run, failures: read.failures, tail, tests: read.tests.filter(|_| ran), install_failed };
        Ok(finished(serde_json::to_value(r).map_err(|e| e.to_string())?))
    }

    /// A side's run with its project's checks folder dirty: its end at once, nothing run and its checks untrusted, as
    /// a card's run's at its launch (4.7.2); none when the folder is clean.
    pub(super) fn dirty_arena(&self, id: &str, side: SideName) -> Option<JobEnd> {
        let m = self.arena_match(id).ok()?;
        let (folder_commit, dirty) = self.project_checks_folder(m.task.project.as_str());
        let head = head_of(m, side).ok().filter(|_| dirty)?;
        let run = super::queue_work::untrusted_run(&Sha::new(head), folder_commit);
        let r = ArenaRun { run, failures: Vec::new(), tail: Vec::new(), tests: None, install_failed: false };
        Some(finished(serde_json::to_value(r).unwrap_or_default()))
    }
}

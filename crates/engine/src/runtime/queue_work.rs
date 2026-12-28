// The merge train's jobs (fac-68): a candidate made in its own disposable clone `trains/<card>-<tag>` from the mirror's
// commits, its checks credited to the checks folder's commit as the gate's are. The card's clone is never read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mork_core::container::{runs as contained, verify};
use mork_core::decide::JobEnd;
use mork_core::lifecycle::gates::report_verdict;
use mork_core::queue::failing;
use mork_core::queue::suite_log;
use mork_types::checks::{Checks, ChecksBy};
use mork_types::config::ProjectConfig as Project;
use mork_types::job::JobKind;
use mork_types::state::Job;
use mork_types::work::{CheckRun, Checkout, Failing, FinalRun, Purpose};
use mork_types::{CardId, Sha};
use serde_json::Value;

use super::work::{Plan, finished, json_of, plan};
use super::work_end::read_report;
use super::work_plan::Worktree;
use super::{Engine, suite_logs};
use crate::git::mirror;
use crate::jobs::container_work::{ORDER, Order as Handed, REPORT, Work};
use crate::jobs::runner::{CargoInputs, FinalChecks};
use crate::jobs::work::Order;
use crate::secrets::Secrets;

// A train's run of `project` in its candidate's clone `dir`.
fn train_plan(
    purpose: &Purpose,
    project: (&str, &Project),
    argv: Vec<String>,
    dir: String,
    home: &crate::paths::Home,
    restore: Option<crate::jobs::restore::Restore>,
) -> Result<Plan, String> {
    let (name, p) = project;
    let Purpose::TrainRun { commit, on, checks, test, cargo_target, .. } = purpose else {
        return Err("not a train's run".into());
    };
    let target = cargo_target.as_ref().map(|project| home.train_target(project));
    let k = p.active_checks().filter(|_| *checks);
    let order = Order::Final {
        expect: commit.0.clone(),
        install: p.install.clone(),
        checks: k.map(|k| FinalChecks::of(k, on.as_str(), true)),
        // The command the job was made with, whatever a reload set since (M4.11).
        test: test.clone(),
        cargo: target.as_ref().map(|t| CargoInputs { target: t.display().to_string(), copies: p.copy.clone() }),
        restore: restore.clone(),
    };
    let mut pl = plan(purpose, JobKind::Check, argv, &dir, name).rw(dir);
    if let Some(restore) = restore {
        pl = pl.ro_try(restore.entry);
    }
    if let Some(target) = target {
        std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        pl = pl.rw(target.display().to_string());
        pl.cargo_target = Some(target);
    }
    if let Some(folder) = k.and_then(Checks::folder) {
        pl = pl.ro(folder.to_owned());
    }
    pl.checks_by = k.map(Checks::by);
    pl.files.insert("work.json".into(), exact(json_of(&order)?, k)?);
    Ok(pl)
}

/// An order's text whose plain checks command stays as written: a job's files have each `{io}` replaced by a folder.
pub(super) fn exact(order: String, checks: Option<&Checks>) -> Result<String, String> {
    let Some(Checks::Plain(command)) = checks.filter(|k| k.command().contains("{io}")) else { return Ok(order) };
    let written = serde_json::to_string(command).map_err(|e| e.to_string())?;
    Ok(order.replace(&written, &written.replace("{io}", "\\u007bio}")))
}

// A failed suite's failing tests, read from its whole output a line at a time (fac-970);
// what was read before a failed read still counts.
fn suite_failures(io: &Path) -> Option<Vec<Failing>> {
    let mut failing = failing::Reader::default();
    let _ = crate::jobs::suite_lines::each_line(io, |line| failing.line(line));
    failing.finish()
}

fn run_result(commit: &Sha, j: &Value, checks: Option<CheckRun>) -> Result<FinalRun, String> {
    let checkout = |k: &str| serde_json::from_value::<Checkout>(j[k].clone()).map_err(|e| format!("{k}: {e}"));
    Ok(FinalRun {
        head: commit.clone(),
        before: checkout("before")?,
        after: checkout("after")?,
        checks,
        ran: j["ran"].as_bool() == Some(true),
        exit: exit_of(&j["exit"]),
        output: j["output"].as_str().unwrap_or("").to_owned(),
        install: serde_json::from_value(j["install"].clone()).map_err(|e| format!("install: {e}"))?,
        failing: None,
        logs: BTreeMap::new(),
        image: None,
    })
}

/// What a run in a container is judged by, beside the files it brought out.
pub(super) struct Judge {
    pub job: String,
    /// The ID of the image its container was made from.
    pub image: String,
    pub secrets: Secrets,
    /// What its checks were planned with, if it runs them.
    pub checks: Option<ChecksBy>,
    /// The review's findings that the operator resolved.
    pub resolved: Vec<u64>,
    /// Where a verification container's failed log is copied.
    pub logs: Vec<suite_logs::Place>,
}

fn exit_of(v: &Value) -> Option<i32> {
    v.as_i64().and_then(|c| i32::try_from(c).ok())
}

impl Worktree {
    /// The end of the checks or the suite that ran in the builder's container, or in a verification one. Nothing of the
    /// host's checks folder is read: the image, the commit and the command supplied them.
    pub(super) fn ran_in_container(
        &self,
        purpose: &Purpose,
        j: &Value,
        io: &Path,
        by: &Judge,
    ) -> Result<JobEnd, String> {
        let handed = crate::files::read_json::<Handed>(&io.join(ORDER)).ok().flatten();
        let Some(
            Work::Run(Order::Final { checks: ran, install, .. })
            | Work::Verify(Order::Final { checks: ran, install, .. }),
        ) = handed.map(|h| h.work)
        else {
            return Err("the order it ran by is gone".into());
        };
        let command = ran.as_ref().map(FinalChecks::command).unwrap_or_default();
        let (head, checks) = match purpose {
            Purpose::Check { head, .. } => (head, true),
            // An install that failed first left them unrun.
            Purpose::TrainRun { commit, checks, .. } => (commit, *checks && j["install"].is_null()),
            _ => return Err("not a run in a container".into()),
        };
        let own = verify::does(&self.card, purpose);
        let mut run = run_result(head, j, None)?;
        run.checks = checks.then(|| self.checks_in_container(&run, (command, own), j, io, by)).transpose()?;
        if let (Purpose::Check { .. }, Some(checks)) = (purpose, &run.checks) {
            return Ok(finished(serde_json::to_value(checks).map_err(|e| e.to_string())?));
        }
        run.image = Some(by.image.clone());
        // A verification container's clone goes with it, so its log is copied to where each card told of it reads it.
        if tell_failure(&mut run, io) {
            run.logs = if own {
                suite_logs::copies(&by.logs, io, &by.job)
            } else {
                BTreeMap::from([(self.card.id.clone(), suite_log::copy(&by.job))])
            };
        }
        if let Some(failed) = run.install.as_mut() {
            failed.command = install;
        }
        Ok(finished(serde_json::to_value(run).map_err(|e| e.to_string())?))
    }

    fn checks_in_container(
        &self,
        run: &FinalRun,
        (command, own): (&str, bool),
        j: &Value,
        io: &Path,
        by: &Judge,
    ) -> Result<CheckRun, String> {
        let made = by.checks.clone().map(|b| ChecksBy { image: Some(by.image.clone()), ..b });
        let folder_commit = contained::supplied(&by.image, command);
        // In a clone of its own it is weighed by the whole run, as on the host.
        let void = contained::void(&run.before, &run.after, &run.head).filter(|_| !own);
        if let Some(plain) = made.clone().filter(|b| b.plain) {
            return Ok(CheckRun { folder_commit, void, ..plain_run(&run.head, j, plain, &by.secrets) });
        }
        let report = read_report(io, REPORT);
        let places: Vec<(&str, i64)> = findings(report.as_ref());
        let m = mirror::ensure(&self.home, &self.card.project)?;
        let located = super::locate::in_commit(&self.home, &m, run.head.as_str(), &places);
        let exit = exit_of(&j["checks_exit"]);
        // Whatever kept them from a report is in the last lines they printed.
        let words = j["checks_output"].as_str().unwrap_or_default().trim();
        let failed = report_verdict(exit, report.as_ref(), &located).is_err() && !words.is_empty();
        Ok(CheckRun {
            head: run.head.clone(),
            exit,
            failure_output: failed.then(|| by.secrets.mask(words)),
            folder_commit,
            folder_dirty: false,
            folder_moved: false,
            located,
            report,
            void,
            by: made,
            signal: None,
        })
    }
}

// A plain command's run as `final.json` tells it: its exit or signal, and unless it passed, the end of its output.
fn plain_run(head: &Sha, j: &Value, by: ChecksBy, secrets: &Secrets) -> CheckRun {
    let exit = exit_of(&j["checks_exit"]);
    let words = j["checks_output"].as_str().unwrap_or_default().trim();
    CheckRun {
        head: head.clone(),
        exit,
        report: None,
        failure_output: (exit != Some(0) && !words.is_empty()).then(|| secrets.mask(words)),
        folder_commit: String::new(),
        folder_dirty: false,
        located: Vec::new(),
        folder_moved: false,
        void: None,
        by: Some(by),
        signal: exit_of(&j["checks_signal"]),
    }
}

// Each finding's file and line, as the report names them.
fn findings(report: Option<&Value>) -> Vec<(&str, i64)> {
    let list = report.and_then(|r| r.get("findings")).and_then(Value::as_array);
    list.into_iter().flatten().map(|f| (f["file"].as_str().unwrap_or(""), f["line"].as_i64().unwrap_or(0))).collect()
}

// A failed install's or suite's words, with where its whole log is kept on the host; true when one failed.
fn tell_failure(run: &mut FinalRun, io: &Path) -> bool {
    let log = io.join("suite.out").display().to_string();
    if let Some(install) = run.install.as_mut() {
        install.output = suite_log::told(&install.output, &log, None);
        return true;
    }
    if !run.ran || run.exit == Some(0) {
        return false;
    }
    // Its failing tests lead, read from the whole output the tail cut them from (fac-144).
    let failing = suite_failures(io);
    run.output = suite_log::told(&run.output, &log, failing.as_deref());
    run.failing = failing;
    true
}

impl Engine {
    /// A candidate's clone: one per candidate, so none is ever reused under a job still ending.
    pub(super) fn train_dir(&self, card: &CardId, clone: i64) -> PathBuf {
        self.opts.home.trains().join(format!("{card}-{clone}"))
    }

    // The candidate's clone read-write, the checks folder read-only (M3.28).
    pub(super) fn plan_train_run(&self, purpose: &Purpose) -> Result<Plan, String> {
        let Purpose::TrainRun { card, clone, .. } = purpose else {
            return Err("not a train's run".into());
        };
        let c = self.card(card)?;
        let mut p = self.project(&c.project)?;
        // The folder the run mounts: the checks' checkout (fac-165).
        let by = p.active_checks().map(Checks::by);
        if let Some(Checks::Legacy { folder, .. }) = p.checks.as_mut() {
            *folder = self.checks_mount(folder);
        }
        let dir = self.train_dir(card, *clone).display().to_string();
        let restore = self.snapshot_restore(purpose);
        let mut pl = train_plan(purpose, (c.project.as_str(), &p), self.work_argv(), dir, &self.opts.home, restore)?;
        // Credited to the folder as it is set, not to the checkout around it that the wall shows.
        pl.checks_by = pl.checks_by.and(by);
        Ok(pl)
    }

    pub(super) fn train_result(&mut self, job: &Job, purpose: &Purpose, io: &Path) -> Result<JobEnd, String> {
        let Purpose::TrainRun { card, commit, clone, .. } = purpose else { return Err("not a train's run".into()) };
        let j = read_report(io, "final.json").ok_or("it wrote no final.json")?;
        let dir = self.train_dir(card, *clone);
        let plain = job.checks_by.clone().filter(|by| by.plain);
        let checks = match (plain, exit_of(&j["checks_exit"])) {
            (Some(by), _) => (j["checks_ran"] == true).then(|| plain_run(commit, &j, by, &self.settings_secrets())),
            (None, Some(code)) => {
                let report = read_report(io, "final-checks.json");
                let mut run = self.final_checks(card, commit, &dir, code, report, job);
                self.keep_checks_failure(&mut run, j["checks_output"].as_str().unwrap_or_default());
                Some(run)
            }
            (None, None) => None,
        };
        let mut run = run_result(commit, &j, checks)?;
        // Its log's copies (fac-164).
        if tell_failure(&mut run, io) {
            run.logs = suite_logs::copies(&self.log_places(&self.card(card)?), io, job.id.as_str());
        }
        Ok(finished(serde_json::to_value(run).map_err(|e| e.to_string())?))
    }

    /// The submitted head's plain checks, in the card's own clone: they count for the head alone, though what they write
    /// beside its files is theirs to leave, as in a candidate's clone.
    pub(super) fn plain_check(&self, head: &Sha, io: &Path, by: ChecksBy) -> Result<JobEnd, String> {
        let j = read_report(io, "final.json").ok_or("it wrote no final.json")?;
        let run = run_result(head, &j, None)?;
        let after = Checkout { clean: run.after.tracked_clean, ..run.after };
        let void = contained::void(&run.before, &after, head);
        let checks = CheckRun { void, ..plain_run(head, &j, by, &self.settings_secrets()) };
        Ok(finished(serde_json::to_value(checks).map_err(|e| e.to_string())?))
    }

    // Judged by the gate's rules (4.7.5): their exit, their report, its findings located in the
    // candidate's clone, the folder's commit read at the launch and refused when it moved since (M3.12).
    pub(super) fn final_checks(
        &mut self,
        card: &CardId,
        head: &Sha,
        clone: &Path,
        code: i32,
        report: Option<Value>,
        job: &Job,
    ) -> CheckRun {
        let places = findings(report.as_ref());
        let located = places.into_iter().map(|(file, line)| super::locate::locate(clone, file, line)).collect();
        // The folder it ran from, whatever the settings name now.
        let ran_from = job.checks_by.as_ref().and_then(|by| by.folder.as_deref());
        let (now, folder_dirty) = match ran_from {
            Some(folder) => self.folder_state(card, folder),
            None => self.checks_folder(card),
        };
        let folder_commit = job.checks_at.clone().unwrap_or_else(|| now.clone());
        if folder_commit == now {
            self.folder_seen(card, &now);
        }
        let by = job.checks_by.clone().map(|by| ChecksBy { folder_commit: Some(folder_commit.clone()), ..by });
        CheckRun {
            head: head.clone(),
            exit: Some(code),
            report,
            failure_output: None,
            folder_moved: folder_commit != now,
            folder_commit,
            folder_dirty,
            located,
            void: None,
            by,
            signal: None,
        }
    }

    pub(super) fn keep_checks_failure(&self, run: &mut CheckRun, words: &str) {
        if run.exit == Some(1) && run.located.is_empty() && !words.trim().is_empty() {
            run.failure_output = Some(self.settings_secrets().mask(words.trim()));
        }
    }

    // A run whose checks folder has uncommitted changes never runs (4.7.2): its checks are
    // untrusted at once, and the train holds.
    pub(super) fn dirty_final(&self, card: &CardId, head: &Sha) -> Option<JobEnd> {
        let (folder_commit, dirty) = self.checks_folder(card);
        if !dirty {
            return None;
        }
        let none = Checkout { head: None, tree: None, tracked_clean: false, clean: false, dirty: Vec::new() };
        let checks = CheckRun {
            head: head.clone(),
            exit: None,
            report: None,
            failure_output: None,
            folder_commit,
            folder_dirty: true,
            located: Vec::new(),
            folder_moved: false,
            void: None,
            by: None,
            signal: None,
        };
        let run = FinalRun {
            head: head.clone(),
            before: none.clone(),
            after: none,
            checks: Some(checks),
            ran: false,
            exit: None,
            output: String::new(),
            install: None,
            failing: None,
            logs: BTreeMap::new(),
            image: None,
        };
        Some(finished(serde_json::to_value(run).unwrap_or_default()))
    }
}

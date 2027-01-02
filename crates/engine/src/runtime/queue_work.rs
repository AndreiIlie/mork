// What the checks and the suite that ran in a container came to, read from the files they brought out.

use std::collections::BTreeMap;
use std::path::Path;

use mork_core::container::runs as contained;
use mork_core::decide::JobEnd;
use mork_core::lifecycle::gates::report_verdict;
use mork_core::queue::failing;
use mork_core::queue::suite_log;
use mork_types::Sha;
use mork_types::card::Mode;
use mork_types::checks::ChecksBy;
use mork_types::work::{CheckRun, Checkout, Failing, FinalRun, Purpose};
use serde_json::Value;

use super::suite_logs;
use super::work::finished;
use super::work_end::read_report;
use super::work_plan::Worktree;
use crate::git::mirror;
use crate::jobs::container_work::{ORDER, Order as Handed, REPORT, Work};
use crate::jobs::runner::FinalChecks;
use crate::jobs::work::Order;
use crate::secrets::Secrets;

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
    /// Where a failed run's log is copied.
    pub logs: Vec<suite_logs::Place>,
}

fn exit_of(v: &Value) -> Option<i32> {
    v.as_i64().and_then(|c| i32::try_from(c).ok())
}

impl Worktree {
    /// The end of the install, checks or suite that ran in a verification container: the image, the commit and the command
    /// supplied the checks.
    pub(super) fn ran_in_container(
        &self,
        purpose: &Purpose,
        j: &Value,
        io: &Path,
        by: &Judge,
    ) -> Result<JobEnd, String> {
        let handed = crate::files::read_json::<Handed>(&io.join(ORDER)).ok().flatten();
        let Some(Work::Verify(Order::Final { checks: ran, install, .. })) = handed.map(|h| h.work) else {
            return Err("the order it ran by is gone".into());
        };
        let command = ran.as_ref().map(FinalChecks::command).unwrap_or_default();
        let Purpose::TrainRun { commit, checks, .. } = purpose else { return Err("not a run in a container".into()) };
        // An install that failed first left them unrun.
        let checks = *checks && j["install"].is_null();
        let mut run = run_result(commit, j, None)?;
        run.checks = checks.then(|| self.checks_in_container(commit, command, j, io, by)).transpose()?;
        run.image = Some(by.image.clone());
        // A standalone review's round weighs what its checks found: only a full card's builder reads their log.
        let checks_failed = self.card.mode == Mode::Full && run.checks.as_ref().is_some_and(|c| c.exit != Some(0));
        // The clone goes with its container, so the log is copied to where each card told of it reads it.
        if tell_failure(&mut run, io) || checks_failed {
            run.logs = suite_logs::copies(&by.logs, io, &by.job);
        }
        if let Some(failed) = run.install.as_mut() {
            failed.command = install;
        }
        Ok(finished(serde_json::to_value(run).map_err(|e| e.to_string())?))
    }

    fn checks_in_container(
        &self,
        head: &Sha,
        command: &str,
        j: &Value,
        io: &Path,
        by: &Judge,
    ) -> Result<CheckRun, String> {
        let made = by.checks.clone().map(|b| ChecksBy { image: Some(by.image.clone()), ..b });
        let folder_commit = contained::supplied(&by.image, command);
        if let Some(plain) = made.clone().filter(|b| b.plain) {
            return Ok(CheckRun { folder_commit, ..plain_run(head, j, plain, &by.secrets) });
        }
        let report = read_report(io, REPORT);
        let places: Vec<(&str, i64)> = findings(report.as_ref());
        let m = mirror::ensure(&self.home, &self.card.project)?;
        let located = super::locate::in_commit(&self.home, &m, head.as_str(), &places);
        let exit = exit_of(&j["checks_exit"]);
        // Whatever kept them from a report is in the last lines they printed.
        let words = j["checks_output"].as_str().unwrap_or_default().trim();
        let failed = report_verdict(exit, report.as_ref(), &located).is_err() && !words.is_empty();
        Ok(CheckRun {
            head: head.clone(),
            exit,
            failure_output: failed.then(|| by.secrets.mask(words)),
            folder_commit,
            located,
            report,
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
        located: Vec::new(),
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

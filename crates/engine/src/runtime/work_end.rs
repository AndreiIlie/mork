// What a job of no agent's turn found (section 4), read from its `io/` when it ended: a clone's copy files put in,
// a bundle's status, the checks' report with its findings located.

use std::path::Path;

use mork_core::decide::{Event, JobEnd};
use mork_types::card::{Card, Mode};
use mork_types::checks::Checks;
use mork_types::job::ExitRecord;
use mork_types::mini::Said;
use mork_types::state::Job;
use mork_types::work::Purpose;
use mork_types::{CardId, Sha};
use serde_json::{Value, json};

use super::Engine;
use super::work::{done, failed, finished};
use crate::git::{self, mirror};
use crate::jobs::work::REBASED;
use crate::paths::Home;

pub(super) fn read_report(io: &Path, name: &str) -> Option<Value> {
    serde_json::from_str(&crate::files::read_to_string_beneath(io, Path::new(name)).ok()?).ok()
}

impl Engine {
    /// A work job ended: its result applied once, as `JobEnded`.
    pub(super) fn settle_work(&mut self, job: &Job, exit: Option<&ExitRecord>) {
        // Even a stopped candidate must keep its bundle and clone until its worker returns (fac-537).
        if self.pipe.work.settling.contains_key(&job.id) {
            return;
        }
        if self.pipe.review_threads.contains(&job.id) && !job.stop_requested {
            return;
        }
        if self.pipe.snapshots.settling.contains(&job.id) {
            return;
        }
        let Some(purpose) = job.purpose.clone() else { return };
        if self.settle_snapshot(job, exit) {
            return;
        }
        let dir = self.job_dir(&job.id);
        // A missing container is the seat's failure. Record it before the job ends so its card waits for the same resume.
        if let Some(words) = exit.and_then(|e| e.lost.as_ref())
            && let Some(c) = self.container_of(&job.id)
        {
            let said = Said::Failed { words: words.clone(), gone: true };
            self.apply(&Event::ContainerSaid { name: c.name.clone(), said });
        }
        let end = if job.stop_requested || exit.is_some_and(|e| e.stopped) {
            JobEnd::Stopped
        } else if exit.is_none() && job.spec.container.is_some() && self.container_of(&job.id).is_none() {
            failed(self.words(&dir))
        } else {
            match (exit, exit.and_then(|e| e.code)) {
                (_, Some(code)) => {
                    let ok = code == 0;
                    if ok && (self.read_candidate(job, &purpose, &dir.io()) || self.read_contained(job, &purpose, &dir))
                    {
                        return;
                    }
                    let words = self.failure_words(job, &purpose, &dir, code);
                    self.work_result(job, &purpose, &dir.io(), code, &words)
                }
                // No end at all: its supervisor died, and the job is cut (1.4.6, M3.10).
                (None, None) => JobEnd::Cut { session: mork_core::decide::SessionSeen::default(), lost: None },
                (Some(e), None) => {
                    failed(e.error.clone().or(e.lost.clone()).unwrap_or_else(|| self.ended_words(e, &dir)))
                }
            }
        };
        if self.read_review_threads(job, &end) {
            return;
        }
        self.finish_work(job, end);
    }

    pub(super) fn finish_work(&mut self, job: &Job, end: JobEnd) {
        self.pipe.review_threads.remove(&job.id);
        self.apply(&Event::JobEnded { id: job.id.clone(), end });
        self.live.remove(&job.id);
    }

    // A job that no exit ended: its own last words, or the signal that ended it when it had none.
    fn ended_words(&self, exit: &ExitRecord, dir: &crate::jobs::folder::JobDir) -> String {
        let silent = std::fs::read_to_string(dir.err()).unwrap_or_default().trim().is_empty();
        match exit.signal.filter(|_| silent) {
            Some(signal) => format!("signal {signal} ended it with no words"),
            None => self.words(dir),
        }
    }

    pub(super) fn words(&self, dir: &crate::jobs::folder::JobDir) -> String {
        err_words(dir)
    }

    // An install's failure is in the last lines it printed, not the first of its warnings.
    fn failure_words(&self, job: &Job, purpose: &Purpose, dir: &crate::jobs::folder::JobDir, code: i32) -> String {
        let plain_check = job.checks_by.as_ref().is_some_and(|by| by.plain);
        job_failure_words(plain_check, job.spec.container.is_some(), purpose, dir, code)
    }

    fn work_result(&mut self, job: &Job, purpose: &Purpose, io: &Path, code: i32, words: &str) -> JobEnd {
        let ok_exit = code == 0;
        if !ok_exit && job.spec.container.is_some() {
            return failed(words.to_owned());
        }
        let r = match purpose {
            Purpose::Check { card, head, .. } => {
                return self.check_result(card, head, io, (code, words), job);
            }
            Purpose::SeatClone { .. } | Purpose::Opening { .. } => {
                return failed("a container's work is read on its worker".into());
            }
            Purpose::Snapshot { .. } => return failed("a snapshot fill settles on its worker".into()),
            _ if !ok_exit => return failed(words.to_owned()),
            Purpose::Clone { card, at, .. } => self.cloned(card, at.as_str(), io),
            // The operator may resolve a finding while the install runs (fac-298).
            Purpose::Install { card, cloned: Some(_) } => {
                Ok(finished(json!({"resolved": self.operator_resolved(card)})))
            }
            Purpose::Install { .. } => Ok(done()),
            Purpose::Sandbox { .. } => {
                read_report(io, "sandbox.json").map(finished).ok_or_else(|| "it wrote no sandbox.json".to_owned())
            }
            Purpose::Bundle { .. } => {
                read_report(io, "status.json").map(finished).ok_or_else(|| "it wrote no status.json".to_owned())
            }
            Purpose::Suite { .. } | Purpose::JoinTest { .. } | Purpose::Incorporate { .. } | Purpose::Final { .. } => {
                Ok(done())
            }
            Purpose::Candidate { .. } => Err("a candidate is read on its worker".into()),
            Purpose::TrainRun { .. } => self.train_result(job, purpose, io),
            Purpose::Build { .. } => Ok(done()),
        };
        r.unwrap_or_else(failed)
    }

    // The project's `copy` files go in as plain files only (4.2.2).
    fn cloned(&self, card: &CardId, at: &str, io: &Path) -> Result<JobEnd, String> {
        let c = self.card(card)?;
        let p = self.project(&c.project)?;
        let dir = self.clone_dir(card.as_str());
        for f in &p.copy {
            copy_in(&Path::new(&p.repo).join(f), &dir, f).map_err(|e| format!("the copy file {f}: {e}"))?;
        }
        let fork = fork_of(&self.opts.home, &c, at)?;
        let resolved = self.operator_resolved(card);
        let mut result = json!({"fork": fork, "resolved": resolved});
        if let Some(rebased) = read_report(io, REBASED) {
            result["rebased"] = rebased;
        }
        // An earlier run's mock goes on in this clone (fac-591).
        if let Some(files) = super::mock_kept::put_into(&self.opts.home, card, c.run, &dir)? {
            result["mock"] = json!({"files": files});
        }
        if let Some(run) = &c.lookback {
            let from = self.write_lookback(&c, run, at, &dir)?;
            result["lookback"] = json!({"from": from});
        }
        Ok(finished(result))
    }

    // The operator's resolutions, which a round's request tells its reviewers not to raise again (fac-298).
    pub(super) fn operator_resolved(&self, card: &CardId) -> Vec<u64> {
        let events = self.store.card_events(card.as_str()).unwrap_or_default();
        let by_operator = events.iter().filter(|e| e.2 == "review.resolved" && e.3["from"] == "operator");
        by_operator.filter_map(|e| e.3["n"].as_u64()).collect()
    }

    fn check_result(&mut self, card: &CardId, head: &Sha, io: &Path, (code, words): (i32, &str), job: &Job) -> JobEnd {
        if let Some(by) = job.checks_by.clone().filter(|by| by.plain) {
            // Its own exit is in what the run wrote: this one is of the work around it.
            let end = if code == 0 {
                self.plain_check(head, io, by)
            } else {
                let words = words.trim();
                let words = if words.is_empty() { "it ended with no words" } else { words };
                Err(self.settings_secrets().mask(words))
            };
            return end.unwrap_or_else(failed);
        }
        let report = read_report(io, "checks.json");
        let mut run = self.final_checks(card, head, &self.clone_dir(card.as_str()), code, report, job);
        self.keep_checks_failure(&mut run, words);
        finished(serde_json::to_value(run).unwrap_or_default())
    }

    /// Records the checks folder's commit as a run read it, before the next poll tick sees it.
    pub(super) fn folder_seen(&mut self, card: &CardId, commit: &str) {
        let Some(project) = self.state.cards.get(card).map(|c| c.project.clone()) else { return };
        if !commit.is_empty() && self.state.world.checks_folders.get(&project).map(String::as_str) != Some(commit) {
            self.apply(&Event::ChecksFolderSeen { project, commit: Some(commit.to_owned()) });
        }
    }

    /// The checks folder's commit, and whether it has uncommitted changes (4.7.2); neither for a plain command.
    pub(super) fn checks_folder(&self, card: &CardId) -> (String, bool) {
        let Some(p) = self.card(card).ok().and_then(|c| self.project(&c.project).ok()) else {
            return (String::new(), false);
        };
        let Some(folder) = p.active_checks().and_then(Checks::folder) else { return (String::new(), false) };
        self.folder_state(card, folder)
    }

    /// The commit of `folder`, one that the card's project had for its checks, and whether it has uncommitted changes.
    pub(super) fn folder_state(&self, card: &CardId, folder: &str) -> (String, bool) {
        let Some(p) = self.card(card).ok().and_then(|c| self.project(&c.project).ok()) else {
            return (String::new(), false);
        };
        let read = |args: &[&str]| {
            let args = git::checkout::reading(&p, args);
            git::git(&self.opts.home, Path::new(folder), &args, std::time::Duration::from_secs(30))
        };
        let commit = read(&["rev-parse", "HEAD"]).unwrap_or_default();
        (commit, read(&["status", "--porcelain"]).map_or(true, |s| !s.is_empty()))
    }

    /// What a wall mounts, read-only, for a checks folder: its git checkout's root, for the checks to
    /// read their own commit (fac-165); the folder itself when it is in none.
    pub(super) fn checks_mount(&self, folder: &str) -> String {
        let t = std::time::Duration::from_secs(30);
        git::git(&self.opts.home, Path::new(folder), &["rev-parse", "--show-toplevel"], t)
            .ok()
            .filter(|root| !root.is_empty())
            .unwrap_or_else(|| folder.to_owned())
    }
}

fn err_words(dir: &crate::jobs::folder::JobDir) -> String {
    let err = std::fs::read_to_string(dir.err()).unwrap_or_default();
    let tail: Vec<&str> = err.lines().rev().take(12).collect();
    let w = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
    if w.trim().is_empty() { "it ended with no words".into() } else { w }
}

fn job_failure_words(
    plain_check: bool,
    contained: bool,
    purpose: &Purpose,
    dir: &crate::jobs::folder::JobDir,
    code: i32,
) -> String {
    if matches!(purpose, Purpose::Check { .. }) && code == 1 && !contained && !plain_check {
        let out = std::fs::read_to_string(dir.out()).unwrap_or_default();
        let err = std::fs::read_to_string(dir.err()).unwrap_or_default();
        let tail: Vec<_> = out.lines().chain(err.lines()).rev().take(20).collect();
        let combined = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
        return if combined.trim().is_empty() { err_words(dir) } else { combined };
    }
    if !matches!(purpose, Purpose::Install { .. }) || code == 0 {
        return err_words(dir);
    }
    let tail = install_failure_tail(&dir.out(), &dir.err());
    let tail = if tail.is_empty() { err_words(dir) } else { tail };
    format!("{}{code}): {tail}", mork_core::decide::jobs::EXIT_MARK)
}

fn is_snapshot_status(line: &str) -> bool {
    line.starts_with("snapshot ") && (line.ends_with(": restored") || line.contains(": fell back to the install: "))
}

fn install_failure_tail(out: &Path, err: &Path) -> String {
    let last = |p: &Path, skip_snapshot: bool| {
        let text = std::fs::read_to_string(p).unwrap_or_default();
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).peekable();
        if skip_snapshot && lines.peek().is_some_and(|l| is_snapshot_status(l)) {
            lines.next();
        }
        let lines: Vec<&str> = lines.collect();
        lines[lines.len().saturating_sub(3)..].join(" / ")
    };
    let stdout = last(out, true);
    if stdout.is_empty() { last(err, false) } else { stdout }
}

// A plain file, read and written without following a symlink, under folders that are folders, never
// links the clone's commits planted (R9).
pub(super) fn copy_in(src: &Path, clone: &Path, rel: &str) -> std::io::Result<()> {
    let bad = |why: &str| std::io::Error::other(why.to_owned());
    let mut from = mork_sys::open_no_follow(src)?;
    if !from.metadata()?.is_file() {
        return Err(bad("it isn't a plain file"));
    }
    let rel = Path::new(rel);
    if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(bad("its path leaves the clone"));
    }
    let mut at = clone.to_path_buf();
    for part in rel.parent().into_iter().flat_map(Path::components) {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(bad("a folder on its path is a link or a file in the clone")),
            Err(_) => std::fs::create_dir(&at)?,
        }
    }
    let mut to = mork_sys::create_no_follow(&clone.join(rel))?;
    std::io::copy(&mut from, &mut to)?;
    Ok(())
}

/// The fork point of a card's new clone at `at`: a review's branch, or a later run's, forks from the base before its tip
/// (fac-111).
pub(super) fn fork_of(home: &Home, c: &Card, at: &str) -> Result<String, String> {
    let tip = c.base_tip.as_ref().filter(|t| c.mode == Mode::Review || t.as_str() != at);
    let Some(tip) = tip else { return Ok(at.to_owned()) };
    let m = mirror::ensure(home, &c.project)?;
    Ok(mirror::merge_base(home, &m, at, tip.as_str()).unwrap_or_else(|_| at.to_owned()))
}

// What a job of no agent's turn found (section 4), read from its `io/` when it ended: a clone's copy files put in,
// a bundle's status, the checks' report with its findings located.

use std::path::Path;

use mork_core::decide::{Event, JobEnd};
use mork_types::CardId;
use mork_types::card::{Card, Mode};
use mork_types::job::ExitRecord;
use mork_types::mini::Said;
use mork_types::state::Job;
use mork_types::work::Purpose;
use serde_json::Value;

use super::Engine;
use super::work::failed;
use crate::git::mirror;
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
        let Some(purpose) = job.purpose.clone() else { return };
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
                    if ok && (self.read_candidate(job, &purpose, &dir) || self.read_contained(job, &purpose, &dir)) {
                        return;
                    }
                    failed(failure_words(&purpose, &dir, code))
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
        self.sweep_candidates();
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

    // The operator's resolutions, which a round's request tells its reviewers not to raise again (fac-298).
    pub(super) fn operator_resolved(&self, card: &CardId) -> Vec<u64> {
        let events = self.store.card_events(card.as_str()).unwrap_or_default();
        let by_operator = events.iter().filter(|e| e.2 == "review.resolved" && e.3["from"] == "operator");
        by_operator.filter_map(|e| e.3["n"].as_u64()).collect()
    }
}

fn err_words(dir: &crate::jobs::folder::JobDir) -> String {
    let err = std::fs::read_to_string(dir.err()).unwrap_or_default();
    let tail: Vec<&str> = err.lines().rev().take(12).collect();
    let w = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
    if w.trim().is_empty() { "it ended with no words".into() } else { w }
}

// An install's failure is in the last lines it printed, not the first of its warnings.
fn failure_words(purpose: &Purpose, dir: &crate::jobs::folder::JobDir, code: i32) -> String {
    if !matches!(purpose, Purpose::Install { .. }) || code == 0 {
        return err_words(dir);
    }
    let tail = install_failure_tail(&dir.out(), &dir.err());
    let tail = if tail.is_empty() { err_words(dir) } else { tail };
    format!("{}{code}): {tail}", mork_core::decide::jobs::EXIT_MARK)
}

fn install_failure_tail(out: &Path, err: &Path) -> String {
    let last = |p: &Path| {
        let text = std::fs::read_to_string(p).unwrap_or_default();
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        lines[lines.len().saturating_sub(3)..].join(" / ")
    };
    let stdout = last(out);
    if stdout.is_empty() { last(err) } else { stdout }
}

/// The fork point of a card's new clone at `at`: a review's branch, or a later run's, forks from the base before its tip
/// (fac-111).
pub(super) fn fork_of(home: &Home, c: &Card, at: &str) -> Result<String, String> {
    let tip = c.base_tip.as_ref().filter(|t| c.mode == Mode::Review || t.as_str() != at);
    let Some(tip) = tip else { return Ok(at.to_owned()) };
    let m = mirror::ensure(home, &c.project)?;
    Ok(mirror::merge_base(home, &m, at, tip.as_str()).unwrap_or_else(|_| at.to_owned()))
}

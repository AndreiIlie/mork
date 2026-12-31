// The jobs of no agent's turn: a clone, `install`, a bundle, the checks gate, a candidate and its runs. Each runs in a
// container and is read from its `io/` when it ends.

use std::collections::BTreeMap;

use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::card::Card;
use mork_types::checks::ChecksBy;
use mork_types::config::ProjectConfig as Project;
use mork_types::job::JobKind;
use mork_types::work::Purpose;
use mork_types::{AgentKey, CardId, JobId};
use serde_json::{Value, json};

use super::{Engine, container_work};
use crate::{clock, random};

/// Where a work job runs.
pub(super) enum At {
    /// The container of this name.
    In(String),
    /// A container that it makes itself, from this image.
    Apart(String),
}

/// What a work job is made of, before its spec.
pub(super) struct Plan {
    pub owner: AgentKey,
    pub kind: JobKind,
    pub argv: Vec<String>,
    pub at: At,
    pub files: BTreeMap<String, String>,
    pub copies: BTreeMap<String, String>,
    /// What the checks it runs are, as this plan reads them.
    pub checks_by: Option<ChecksBy>,
}

impl Engine {
    pub(super) fn card(&self, id: &CardId) -> Result<Card, String> {
        self.state.cards.get(id).cloned().ok_or_else(|| format!("no card {id}"))
    }

    pub(super) fn project(&self, name: &str) -> Result<Project, String> {
        self.ctx.config.projects.get(name).cloned().ok_or_else(|| format!("no project {name}"))
    }

    /// `StartJob`: the job recorded with its purpose, then launched (1.4.3).
    pub(super) fn start_work(&mut self, purpose: &Purpose) {
        // Work is owed until its job is recorded (M3.9): a second intent for work already
        // recorded (owed at recovery, then issued again by `Started`) starts nothing (T6.3).
        if !self.state.owed_work.contains_key(&purpose.key()) || self.wait_for_work(purpose) {
            return;
        }
        if let Purpose::Build { commit, .. } = purpose {
            if let Err(e) = self.start_build(commit.as_str(), Some(purpose)) {
                self.work_refused(purpose, &e.message, clock::now_ms());
            }
            return;
        }
        self.contained_work(purpose);
    }

    pub(super) fn launch_work(&mut self, purpose: &Purpose, plan: Plan, now: i64) -> bool {
        let Some(id) = self.work_id(now, &plan.owner) else { return false };
        let spec = self.ctx.spec(&id, plan.kind, &plan.owner, plan.argv, now);
        let mut job = super::pump::job_of(spec, String::new(), plan.files);
        job.io_copies = plan.copies;
        job.purpose = Some(purpose.clone());
        job.checks_by = plan.checks_by;
        match plan.at {
            At::In(name) => container_work::in_container(&mut job, name),
            At::Apart(image) => container_work::apart(&mut job, &self.opts.home, image),
        }
        self.apply(&Event::JobRecorded { job: Box::new(job) });
        if self.state.jobs.contains_key(&id) {
            self.launch(&id);
            return true;
        }
        false
    }

    pub(super) fn work_refused(&mut self, purpose: &Purpose, why: &str, now: i64) {
        self.work_ends_at_once(purpose, JobEnd::Failed { words: why.to_owned() }, now);
    }

    pub(super) fn work_ends_at_once(&mut self, purpose: &Purpose, end: JobEnd, now: i64) {
        let owner = owner_of(purpose);
        let Some(id) = self.work_id(now, &owner) else { return };
        let spec = self.ctx.spec(&id, JobKind::Bundle, &owner, Vec::new(), now);
        let mut job = super::pump::job_of(spec, String::new(), BTreeMap::new());
        job.purpose = Some(purpose.clone());
        self.apply(&Event::JobRecorded { job: Box::new(job) });
        self.apply(&Event::JobEnded { id, end });
    }

    // Without an ID the work stays owed, so recovery can start it once entropy is available.
    fn work_id(&self, now: i64, owner: &AgentKey) -> Option<JobId> {
        random::job_id(now, owner, &self.opts.home.jobs())
            .inspect_err(|e| self.log(&format!("{owner}: no job id: {e}")))
            .ok()
    }
}

/// The owner a work job is recorded under: `<card>/<what>`, never an agent.
pub(super) fn owner_of(purpose: &Purpose) -> AgentKey {
    let (who, what) = match purpose {
        Purpose::Clone { card, .. } => (card.as_str().to_owned(), "clone"),
        Purpose::Install { card, .. } => (card.as_str().to_owned(), "install"),
        Purpose::Bundle { card, .. } => (card.as_str().to_owned(), "bundle"),
        Purpose::SeatClone { agent, .. } => (agent.as_str().to_owned(), "clone"),
        Purpose::Opening { card } => (card.as_str().to_owned(), "opening"),
        Purpose::Check { card, .. } => (card.as_str().to_owned(), "check"),
        Purpose::JoinTest { card, .. } => (card.as_str().to_owned(), "join"),
        Purpose::Incorporate { card, .. } => (card.as_str().to_owned(), "incorporate"),
        Purpose::Final { card, .. } => (card.as_str().to_owned(), "final"),
        Purpose::Candidate { card, .. } => (card.as_str().to_owned(), "candidate"),
        Purpose::TrainRun { card, .. } => (card.as_str().to_owned(), "train"),
        Purpose::Suite { card, .. } => (card.as_str().to_owned(), "suite"),
        Purpose::Build { .. } => ("mork".to_owned(), "build"),
        Purpose::Snapshot { project, .. } => (project.as_str().to_owned(), "snapshot"),
        Purpose::Sandbox { card, .. } => (card.as_str().to_owned(), "sandbox"),
    };
    AgentKey::new(format!("{who}/{what}"))
}

pub(super) fn plan(purpose: &Purpose, kind: JobKind, argv: Vec<String>, at: At) -> Plan {
    let (files, copies) = (BTreeMap::new(), BTreeMap::new());
    Plan { owner: owner_of(purpose), kind, argv, at, files, copies, checks_by: None }
}

/// A work job's end, as `core` takes it.
pub(super) fn finished(v: Value) -> JobEnd {
    JobEnd::Finished { reply: Ok(v), session: SessionSeen::default(), folders: Vec::new() }
}

pub(super) fn failed(words: String) -> JobEnd {
    JobEnd::Failed { words }
}

pub(super) fn done() -> JobEnd {
    finished(json!({}))
}

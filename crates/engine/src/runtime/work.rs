// The jobs of no agent's turn (section 4): a clone, `install`, a bundle, the checks gate, a joined tree; the merge
// queue's are `queue_work`'s (fac-10). Each is a walled job like a turn (1.4.3), read from its `io/` when it ends.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::card::Card;
use mork_types::checks::{Checks, ChecksBy};
use mork_types::config::ProjectConfig as Project;
use mork_types::job::JobKind;
use mork_types::state::Job;
use mork_types::work::Purpose;
use mork_types::{AgentKey, CardId, JobId};
use serde_json::{Value, json};

use super::Engine;
use super::queue_work::exact;
use crate::jobs::context::Context;
use crate::jobs::runner::FinalChecks;
use crate::jobs::wall::WallPlaces;
use crate::jobs::work::Order;
use crate::{clock, random};

/// What a work job is made of, before its spec.
pub(super) struct Plan {
    pub owner: AgentKey,
    pub kind: JobKind,
    pub argv: Vec<String>,
    pub cwd: String,
    pub read_only: Vec<String>,
    pub read_only_try: Vec<String>,
    pub read_write: Vec<String>,
    pub files: BTreeMap<String, String>,
    pub copies: BTreeMap<String, String>,
    pub project: Option<String>,
    pub cargo_target: Option<std::path::PathBuf>,
    /// The card clone it works in, which a wall shows where its project's walls do (fac-875).
    pub clone: Option<String>,
    /// A home of its own, in place of its card's or the shared one: a snapshot fill's (fac-986).
    pub home: Option<PathBuf>,
    /// It works in a sandbox: run on the host, with the operator's Docker.
    pub docker: bool,
    /// It works in the container of this name.
    pub container: Option<String>,
    /// It makes a container of its own from this image.
    pub apart: Option<String>,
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

    pub(super) fn clone_dir(&self, name: &str) -> PathBuf {
        self.opts.home.clones().join(name)
    }

    pub(super) fn card_job_home(&self, card: &Card) -> Option<PathBuf> {
        let own = self.ctx.config.mork.project.as_ref() == Some(&card.project);
        (own && !mork_core::queue::runs::outside_review(&self.state, card)).then(|| self.opts.home.own_home())
    }

    // A check run with the checks folder dirty: its end, at once, untrusted (4.7.2).
    fn dirty_checks(&self, purpose: &Purpose) -> Option<JobEnd> {
        let (card, head) = match purpose {
            Purpose::Check { card, head, .. } => (card, head),
            Purpose::TrainRun { card, commit, checks: true, .. } => return self.dirty_final(card, commit),
            Purpose::Clone { .. }
            | Purpose::Install { .. }
            | Purpose::Bundle { .. }
            | Purpose::SeatClone { .. }
            | Purpose::Opening { .. }
            | Purpose::JoinTest { .. }
            | Purpose::Incorporate { .. }
            | Purpose::Final { .. }
            | Purpose::Candidate { .. }
            | Purpose::TrainRun { .. }
            | Purpose::Suite { .. }
            | Purpose::Snapshot { .. }
            | Purpose::Sandbox { .. }
            | Purpose::Build { .. } => return None,
        };
        let (folder_commit, dirty) = self.checks_folder(card);
        if !dirty {
            return None;
        }
        let checks = mork_types::work::CheckRun {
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
        Some(finished(serde_json::to_value(checks).unwrap_or_default()))
    }

    /// `StartJob`: the job recorded with its purpose, then launched (1.4.3).
    pub(super) fn start_work(&mut self, purpose: &mork_types::work::Purpose) {
        // Work is owed until its job is recorded (M3.9): a second intent for work already
        // recorded (owed at recovery, then issued again by `Started`) starts nothing (T6.3).
        if !self.state.owed_work.contains_key(&purpose.key()) {
            return;
        }
        if self.wait_for_work(purpose) || self.pipe.snapshots.is_waiting(&purpose.key()) {
            return;
        }
        // Before anything of the host's is read or run for it.
        if self.contained_work(purpose) {
            return;
        }
        let now = clock::now_ms();
        if let Purpose::Build { commit, .. } = purpose {
            if let Err(e) = self.start_build(commit.as_str(), Some(purpose)) {
                self.work_refused(purpose, &e.message, now);
            }
            return;
        }
        if let Err(e) = self.name_sandbox(purpose) {
            return self.work_refused(purpose, &e, now);
        }
        // A checks folder with uncommitted changes is untrusted and never run (4.7.2, R2, M3.8).
        if let Some(end) = self.dirty_checks(purpose) {
            return self.work_ends_at_once(purpose, end, now);
        }
        // A candidate's secret scan comes first: a fill runs its committed scripts (fac-986).
        if super::work_threads::prepares(purpose) && !self.pipe.work.scanned(purpose) {
            return self.prepare_work(purpose);
        }
        if self.wait_for_snapshot(purpose) {
            return;
        }
        let plan = match self.plan_work(purpose) {
            Ok(p) => p,
            Err(e) => return self.work_refused(purpose, &e, now),
        };
        self.launch_work(purpose, plan, now);
    }

    pub(super) fn launch_work(&mut self, purpose: &Purpose, plan: Plan, now: i64) -> bool {
        let Some(id) = self.work_id(now, &plan.owner) else { return false };
        let io = self.opts.home.job(id.as_str()).join("io");
        let card_home = purpose.card().and_then(|card| self.state.cards.get(card)).and_then(|c| self.card_job_home(c));
        let card_home = plan.home.clone().or(card_home);
        let (docker, container, checks_by) = (plan.docker, plan.container.clone(), plan.checks_by.clone());
        let apart = plan.apart.clone();
        let mut job = match job_of_plan(&self.ctx, purpose, plan, card_home, &id, &io, now) {
            Ok(job) => job,
            Err(e) => {
                self.work_refused(purpose, &e, now);
                return false;
            }
        };
        job.purpose = Some(purpose.clone());
        job.checks_by = checks_by;
        if docker {
            super::sandboxes::on_host(&mut job);
        }
        if let Some(image) = apart {
            super::container_work::apart(&mut job, &self.opts.home, image);
        }
        if let Some(name) = container {
            super::container_work::in_container(&mut job, name);
        } else if let Purpose::Check { card, .. } | Purpose::TrainRun { card, checks: true, .. } = purpose {
            // The checks folder's commit as the run starts: the run counts for it alone (4.7.7, M3.12).
            let commit = self.checks_folder(card).0;
            self.folder_seen(card, &commit);
            job.checks_at = Some(commit);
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
        let io = self.opts.home.job(id.as_str()).join("io");
        let places = self.ctx.unwalled_places(&io, Vec::new(), Vec::new(), None, &[]);
        let spec = self.ctx.spec(
            &id,
            JobKind::Bundle,
            &owner,
            Vec::new(),
            "/",
            &places,
            BTreeMap::new(),
            Some(Vec::new()),
            now,
        );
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

    pub(super) fn plan_work(&self, purpose: &Purpose) -> Result<Plan, String> {
        match purpose {
            Purpose::Clone { .. } | Purpose::Candidate { .. } | Purpose::Bundle { .. } | Purpose::Sandbox { .. } => {
                self.worktree(purpose)?.prepare(purpose, &mut Vec::new())
            }
            Purpose::Install { card, .. } => {
                let c = self.card(card)?;
                let install = self.project(&c.project)?.install.ok_or("the project has no install")?;
                let dir = self.clone_dir(card.as_str()).display().to_string();
                let Some(restore) = self.snapshot_restore(purpose) else {
                    let argv = vec!["sh".into(), "-c".into(), install];
                    return Ok(plan(purpose, JobKind::Install, argv, &dir, &c.project).rw(dir.clone()).in_clone(dir));
                };
                let entry = restore.entry.clone();
                let order = json_of(&Order::Install { install, restore })?;
                let mut pl = plan(purpose, JobKind::Install, self.work_argv(), &dir, &c.project).rw(dir.clone());
                pl.files.insert("work.json".into(), order);
                Ok(pl.ro_try(entry).in_clone(dir))
            }
            Purpose::SeatClone { .. } | Purpose::Opening { .. } => Err("it is a container's work".into()),
            Purpose::Snapshot { .. } => Err("a snapshot's fill is started by the install that misses it".into()),
            Purpose::Check { card, fork, .. } => self.plan_check(card, fork.as_str()),
            Purpose::Suite { .. } | Purpose::JoinTest { .. } | Purpose::Incorporate { .. } | Purpose::Final { .. } => {
                Err("an older build's run: the merge train runs none now (fac-68)".into())
            }
            Purpose::TrainRun { .. } => self.plan_train_run(purpose),
            Purpose::Build { .. } => Err("a build is made by its own path (1.8)".into()),
        }
    }

    pub(super) fn work_argv(&self) -> Vec<String> {
        vec![self.ctx.bin.display().to_string(), "work".into(), "{io}/work.json".into()]
    }

    fn plan_check(&self, card: &CardId, fork: &str) -> Result<Plan, String> {
        let c = self.card(card)?;
        let p = self.project(&c.project)?;
        let checks = p.active_checks().ok_or("the project has no checks")?;
        let dir = self.clone_dir(card.as_str()).display().to_string();
        let head = c.head.clone().unwrap_or_else(|| mork_types::Sha::new(fork));
        let purpose = Purpose::Check { card: card.clone(), head: head.clone(), fork: mork_types::Sha::new(fork) };
        let Checks::Legacy { command, folder } = checks else {
            let order = Order::Final {
                expect: head.to_string(),
                install: None,
                checks: Some(FinalChecks::of(checks, fork, false)),
                test: None,
                cargo: None,
                restore: None,
            };
            let mut pl = plan(&purpose, JobKind::Check, self.work_argv(), &dir, &c.project).rw(dir.clone());
            pl.checks_by = Some(checks.by());
            pl.files.insert("work.json".into(), exact(json_of(&order)?, Some(checks))?);
            return Ok(pl.in_clone(dir));
        };
        let argv = vec![
            "sh".into(),
            "-c".into(),
            format!("{command} \"$@\""),
            "sh".into(),
            "--base".into(),
            fork.to_owned(),
            "--json".into(),
            "{io}/checks.json".into(),
        ];
        // The clone read-write (checks write caches and build output in it), the checks' checkout
        // read-only (1.4.11.1, M3.28, fac-165).
        let mount = self.checks_mount(folder);
        let mut pl = plan(&purpose, JobKind::Check, argv, &dir, &c.project).rw(dir.clone()).ro(mount);
        pl.checks_by = Some(checks.by());
        Ok(pl.in_clone(dir))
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

pub(super) fn set_job_home(home: Option<PathBuf>, env: &mut BTreeMap<String, String>, places: &mut WallPlaces) {
    if let Some(home) = home {
        let home = home.display().to_string();
        env.insert("HOME".into(), home.clone());
        places.agent_home = home;
    }
}

// Shared job construction keeps I/O substitution and wall selection consistent across plans.
fn job_of_plan(
    ctx: &Context,
    purpose: &Purpose,
    plan: Plan,
    card_home: Option<PathBuf>,
    id: &JobId,
    io: &Path,
    now: i64,
) -> Result<Job, String> {
    let io_s = io.display().to_string();
    let argv: Vec<String> = plan.argv.iter().map(|a| a.replace("{io}", &io_s)).collect();
    let files: BTreeMap<String, String> = plan.files.into_iter().map(|(k, v)| (k, v.replace("{io}", &io_s))).collect();
    let cwd = plan.cwd.replace("{io}", &io_s);
    let toolchains = ctx.project_toolchains(plan.project.as_deref());
    let mut env = ctx.env(id, &plan.owner, None, &toolchains, io);
    if matches!(purpose, Purpose::Candidate { .. })
        && let Some(author) = ctx.config.project_git_author(plan.project.as_deref())
    {
        let (name, email) = crate::seat_homes::git_user(author);
        env.insert("GIT_AUTHOR_NAME".into(), name.into());
        env.insert("GIT_AUTHOR_EMAIL".into(), email.into());
        env.insert("GIT_COMMITTER_NAME".into(), name.into());
        env.insert("GIT_COMMITTER_EMAIL".into(), email.into());
    }
    if let Some(target) = &plan.cargo_target {
        env.insert("CARGO_TARGET_DIR".into(), target.display().to_string());
    }
    let mut places = ctx.places(io, plan.read_only, plan.read_write, None, &toolchains)?;
    places.read_only_try = plan.read_only_try;
    // A snapshot's fill sees no card's clone and no telemetry credential: its tree may depend on its keyed files
    // and the configured non-telemetry environment alone (fac-986).
    if matches!(purpose, Purpose::Snapshot { .. }) {
        places.peer_clones.clear();
        env.retain(|name, _| !ctx.telemetry.contains_key(name) && !crate::settings::is_telemetry(name));
    }
    set_job_home(card_home, &mut env, &mut places);
    let cwd = match plan.clone.zip(plan.project.as_deref()) {
        Some((clone, project)) => ctx.show_clone(&mut places, &clone, project, &cwd)?,
        None => cwd,
    };
    let ports = ctx.work_ports(plan.kind, plan.project.as_deref());
    let spec = ctx.spec(id, plan.kind, &plan.owner, argv, &cwd, &places, env, ports, now);
    let mut job = super::pump::job_of(spec, String::new(), files);
    job.io_copies = plan.copies;
    Ok(job)
}

pub(super) fn plan(purpose: &Purpose, kind: JobKind, argv: Vec<String>, cwd: &str, project: &str) -> Plan {
    Plan {
        owner: owner_of(purpose),
        kind,
        argv,
        cwd: cwd.to_owned(),
        read_only: Vec::new(),
        read_only_try: Vec::new(),
        read_write: Vec::new(),
        files: BTreeMap::new(),
        copies: BTreeMap::new(),
        project: Some(project.to_owned()),
        cargo_target: None,
        clone: None,
        home: None,
        docker: false,
        container: None,
        apart: None,
        checks_by: None,
    }
}

impl Plan {
    pub(super) fn rw(mut self, p: String) -> Self {
        self.read_write.push(p);
        self
    }
    pub(super) fn ro(mut self, p: String) -> Self {
        self.read_only.push(p);
        self
    }
    pub(super) fn ro_try(mut self, p: String) -> Self {
        self.read_only_try.push(p);
        self
    }
    pub(super) fn in_clone(mut self, clone: String) -> Self {
        self.clone = Some(clone);
        self
    }
}

pub(super) fn json_of(o: &Order) -> Result<String, String> {
    serde_json::to_string(o).map_err(|e| e.to_string())
}

/// A clone's folder, made empty: one left over from a crash is removed first.
pub(super) fn fresh_dir(dir: &std::path::Path) -> Result<(), String> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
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

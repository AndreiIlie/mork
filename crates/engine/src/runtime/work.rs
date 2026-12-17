// The jobs of no agent's turn (section 4): a clone, `install`, a bundle, the checks gate, a joined tree; the merge
// queue's are `queue_work`'s (fac-10). Each is a walled job like a turn (1.4.3), read from its `io/` when it ends.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::card::Card;
use mork_types::config::ProjectConfig as Project;
use mork_types::job::{JobKind, WallMode};
use mork_types::state::Job;
use mork_types::work::Purpose;
use mork_types::{AgentKey, CardId, JobId};
use serde_json::{Value, json};

use super::Engine;
use crate::jobs::context::Context;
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
    /// Run outside every wall: Mork's own wall tests, which no wall can start inside (fac-65).
    pub unwalled: bool,
    /// The card clone it works in, which a wall shows where its project's walls do (fac-875).
    pub clone: Option<String>,
    /// A home of its own, in place of its card's or the shared one: a snapshot fill's (fac-986).
    pub home: Option<PathBuf>,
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
            | Purpose::JoinTest { .. }
            | Purpose::Incorporate { .. }
            | Purpose::Final { .. }
            | Purpose::Candidate { .. }
            | Purpose::TrainRun { .. }
            | Purpose::WallTests { .. }
            | Purpose::Suite { .. }
            | Purpose::Snapshot { .. }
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
        let now = clock::now_ms();
        if let Purpose::Build { commit } = purpose {
            if let Err(e) = self.start_build(commit.as_str(), Some(purpose)) {
                self.work_refused(purpose, &e.message, now);
            }
            return;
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
        let mut job = match job_of_plan(&self.ctx, purpose, plan, card_home, &id, &io, now) {
            Ok(job) => job,
            Err(e) => {
                self.work_refused(purpose, &e, now);
                return false;
            }
        };
        job.purpose = Some(purpose.clone());
        // The checks folder's commit as the run starts: the run counts for it alone (4.7.7, M3.12).
        if let Purpose::Check { card, .. } | Purpose::TrainRun { card, checks: true, .. } = purpose {
            job.checks_at = Some(self.checks_folder(card).0);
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
            Purpose::WallTests { .. } => self.plan_wall_run(purpose),
            Purpose::Clone { .. } | Purpose::Candidate { .. } | Purpose::Bundle { .. } => {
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
        let checks = p.checks.clone().ok_or("the project has no checks")?;
        let dir = self.clone_dir(card.as_str()).display().to_string();
        let argv = vec![
            "sh".into(),
            "-c".into(),
            format!("{} \"$@\"", checks.command),
            "sh".into(),
            "--base".into(),
            fork.to_owned(),
            "--json".into(),
            "{io}/checks.json".into(),
        ];
        let purpose = Purpose::Check {
            card: card.clone(),
            head: c.head.clone().unwrap_or_else(|| mork_types::Sha::new(fork)),
            fork: mork_types::Sha::new(fork),
        };
        // The clone read-write (checks write caches and build output in it), the checks' checkout
        // read-only (1.4.11.1, M3.28, fac-165).
        let mount = self.checks_mount(&checks.folder);
        Ok(plan(&purpose, JobKind::Check, argv, &dir, &c.project).rw(dir.clone()).ro(mount).in_clone(dir))
    }
}

/// The owner a work job is recorded under: `<card>/<what>`, never an agent.
pub(super) fn owner_of(purpose: &Purpose) -> AgentKey {
    let (who, what) = match purpose {
        Purpose::Clone { card, .. } => (card.as_str().to_owned(), "clone"),
        Purpose::Install { card, .. } => (card.as_str().to_owned(), "install"),
        Purpose::Bundle { card, .. } => (card.as_str().to_owned(), "bundle"),
        Purpose::Check { card, .. } => (card.as_str().to_owned(), "check"),
        Purpose::JoinTest { card, .. } => (card.as_str().to_owned(), "join"),
        Purpose::Incorporate { card, .. } => (card.as_str().to_owned(), "incorporate"),
        Purpose::Final { card, .. } => (card.as_str().to_owned(), "final"),
        Purpose::Candidate { card, .. } => (card.as_str().to_owned(), "candidate"),
        Purpose::TrainRun { card, .. } => (card.as_str().to_owned(), "train"),
        Purpose::Suite { card, .. } => (card.as_str().to_owned(), "suite"),
        Purpose::Build { .. } => ("mork".to_owned(), "build"),
        Purpose::WallTests { card, .. } => (card.as_str().to_owned(), "walls"),
        Purpose::Snapshot { project, .. } => (project.as_str().to_owned(), "snapshot"),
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
// The host phase needs an isolated temporary folder because its /tmp is shared (fac-65).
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
    if plan.unwalled {
        env.insert("TMPDIR".into(), io.join("tmp").display().to_string());
    }
    let mut places = if plan.unwalled {
        ctx.unwalled_places(io, plan.read_only, plan.read_write, None, &toolchains)
    } else {
        ctx.places(io, plan.read_only, plan.read_write, None, &toolchains)?
    };
    places.read_only_try = plan.read_only_try;
    // A snapshot's fill sees no card's clone and no telemetry credential: its tree may depend on its keyed files
    // and the configured non-telemetry environment alone (fac-986).
    if matches!(purpose, Purpose::Snapshot { .. }) {
        places.peer_clones.clear();
        env.retain(|name, _| !ctx.telemetry.contains_key(name) && !crate::settings::is_telemetry(name));
    }
    // Queued host runs keep their isolation if the configured project changes before launch.
    let home = if plan.unwalled { Some(ctx.home.own_home()) } else { card_home };
    set_job_home(home, &mut env, &mut places);
    let cwd = match plan.clone.zip(plan.project.as_deref()).filter(|_| !plan.unwalled) {
        Some((clone, project)) => ctx.show_clone(&mut places, &clone, project, &cwd)?,
        None => cwd,
    };
    let ports = ctx.work_ports(plan.kind, plan.project.as_deref());
    let mut spec = ctx.spec(id, plan.kind, &plan.owner, argv, &cwd, &places, env, ports, now);
    if plan.unwalled {
        spec.wall = WallMode::None;
    }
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
        unwalled: false,
        cargo_target: None,
        clone: None,
        home: None,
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
    JobEnd::Finished { reply: Ok(v), session: SessionSeen::default() }
}

pub(super) fn failed(words: String) -> JobEnd {
    JobEnd::Failed { words }
}

pub(super) fn done() -> JobEnd {
    finished(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    // fac-986: a fill's tree is reused by every checkout, so no telemetry credential reaches its job.
    #[test]
    fn a_snapshot_fill_gets_no_telemetry_credential() -> Result<(), String> {
        let config = crate::config::parse(
            "[mork]\nenv={KEPT='configured',OTEL_EXPORTER_OTLP_HEADERS='Authorization=Bearer dummy',\
             CLAUDE_CODE_ENABLE_TELEMETRY='1'}\n[git]\nauthor='Test <test@example.invalid>'\n\
             [projects.web]\nrepo='/repo'\ntest='true'\nboard={kind='markdown',path='/board'}\nports=[8080]",
        )?;
        let telemetry = BTreeMap::from([("OTEL_HEADERS".to_owned(), "dummy-credential".to_owned())]);
        let mut ctx = Context::new(crate::paths::Home::new("/test-home"), config, "/bin/mork".into(), telemetry);
        ctx.mode = WallMode::None;
        let job = |purpose: Purpose, entry: Option<&str>| {
            let mut plan = plan(&purpose, JobKind::Install, Vec::new(), "/work", "web");
            if let Some(entry) = entry {
                plan = plan.ro_try(entry.to_owned());
            }
            job_of_plan(&ctx, &purpose, plan, None, &JobId::new("test-job"), Path::new("/job/io"), 0)
        };
        let install = job(Purpose::Install { card: "web-1".into(), cloned: None }, Some("/entries/k"))?;
        let fill = job(Purpose::Snapshot { project: "web".into(), key: "k".into() }, None)?;
        assert_eq!(install.spec.env["OTEL_HEADERS"], "dummy-credential");
        assert_eq!(install.spec.env["OTEL_EXPORTER_OTLP_HEADERS"], "Authorization=Bearer dummy");
        assert!(!fill.spec.env.contains_key("OTEL_HEADERS"));
        assert!(!fill.spec.env.contains_key("OTEL_EXPORTER_OTLP_HEADERS"));
        assert!(!fill.spec.env.contains_key("CLAUDE_CODE_ENABLE_TELEMETRY"));
        assert_eq!(fill.spec.env["KEPT"], "configured");
        // The fill reaches the network as the project's install does: by its ports.
        assert_eq!((&fill.spec.ports, &fill.spec.net), (&install.spec.ports, &install.spec.net));
        assert!(fill.spec.ports.as_ref().is_some_and(|ports| ports.contains(&8080)));
        // Snapshot entries mount with RoTry so eviction before bwrap startup falls back instead of crashing.
        assert!(install.spec.mounts.contains(&mork_types::job::Mount::RoTry { path: "/entries/k".into() }));
        assert!(!install.spec.mounts.contains(&mork_types::job::Mount::Ro { path: "/entries/k".into() }));
        Ok(())
    }

    #[test]
    fn unwalled_work_uses_own_home_without_a_configured_project() -> Result<(), String> {
        let config =
            crate::config::parse("[mork]\nenv={HOME='/configured'}\n[git]\nauthor='Test <test@example.invalid>'")?;
        let ctx = Context::new(crate::paths::Home::new("/test-home"), config, "/bin/mork".into(), BTreeMap::new());
        let purpose = Purpose::WallTests {
            card: "ex-1".into(),
            seat: "ex-1/builder".into(),
            lease: "test-lease".into(),
            command: Vec::new(),
        };
        let mut plan = plan(&purpose, JobKind::Check, Vec::new(), "/checkout", "mork");
        plan.unwalled = true;
        let job = job_of_plan(&ctx, &purpose, plan, None, &JobId::new("test-job"), Path::new("/job/io"), 0)?;
        assert_eq!(job.spec.wall, WallMode::None);
        assert_eq!(job.spec.env["HOME"], "/test-home/own-home");
        Ok(())
    }
}

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mork_core::state::Change;
use mork_types::action::{ActionStatus, ActionWhat};
use mork_types::card::Mode;
use mork_types::job::{JobSpec, Mount};
use mork_types::state::Job;
use mork_types::work::Purpose;
use mork_types::{ActionId, CardId, JobId, Sha};

use super::work::Plan;
use super::{Engine, Input};

#[derive(Debug, Default)]
pub(super) struct Workers {
    preparing: BTreeMap<String, Preparation>,
    pub settling: BTreeMap<JobId, CardId>,
    waiting: Vec<Purpose>,
    removals: BTreeSet<ActionId>,
    // Owed checks runs whose commits' secret scan passed: planned and launched without another.
    scanned: BTreeSet<String>,
}

#[derive(Debug)]
struct Preparation {
    purpose: Purpose,
    run: u32,
    cancelled: bool,
}

pub struct Prepared {
    purpose: Purpose,
    result: Result<Plan, PreparationError>,
    exports: Vec<PathBuf>,
}

enum PreparationError {
    Failed(String),
    Secret(String),
}

fn checks_range(purpose: &Purpose) -> Option<(&Sha, &Sha)> {
    match purpose {
        Purpose::Check { fork, head, .. } => Some((fork, head)),
        Purpose::TrainRun { on, commit, checks: true, .. } => Some((on, commit)),
        _ => None,
    }
}

fn scan(ctx: &crate::jobs::context::Context, project: &str, base: &Sha, head: &Sha) -> Result<(), PreparationError> {
    let secrets = crate::secrets::Secrets::gather(&ctx.home, &ctx.config, &ctx.telemetry);
    let mirror = ctx.home.mirrors().join(project);
    match crate::git::mirror::added_secret(&ctx.home, &mirror, base.as_str(), head.as_str(), &secrets) {
        Ok(None) => Ok(()),
        Ok(Some(hit)) => Err(PreparationError::Secret(hit)),
        Err(why) => Err(PreparationError::Failed(why)),
    }
}

pub(super) fn prepares(purpose: &Purpose) -> bool {
    match purpose {
        Purpose::Clone { .. } | Purpose::Candidate { .. } => true,
        Purpose::Bundle { base_in, recover, refresh, .. } => {
            base_in.is_some() || recover.is_some() || refresh.is_some()
        }
        _ => checks_range(purpose).is_some(),
    }
}

// A researcher works elsewhere and reads the clone through a mount, or unwalled by its path. Every wall shows peer
// cards' clones through `RoTry`, which keeps none of them.
fn uses_clone(job: &Job, dir: &Path) -> bool {
    if job.settled.is_some() {
        return false;
    }
    let spec: &JobSpec = &job.spec;
    let within = |path: &str| Path::new(path).starts_with(dir);
    let mounted = spec.mounts.iter().any(|m| match m {
        Mount::Ro { path } | Mount::Rw { path } => within(path),
        Mount::RoAt { src, .. } | Mount::RwAt { src, .. } => within(src),
        _ => false,
    });
    mounted || within(spec.host_cwd()) || spec.env.get("MORK_CLONE").is_some_and(|path| within(path))
}

impl Workers {
    pub(super) fn scanned(&self, purpose: &Purpose) -> bool {
        self.scanned.contains(&purpose.key())
    }

    /// Keeps `purpose` for the next tick to start again.
    pub(super) fn wait(&mut self, purpose: &Purpose) {
        if !self.waiting.contains(purpose) {
            self.waiting.push(purpose.clone());
        }
    }

    pub(super) fn uses(&self, card: &CardId) -> bool {
        self.preparing.values().any(|p| p.purpose.card() == Some(card)) || self.settling.values().any(|c| c == card)
    }
}

impl Engine {
    pub(super) fn wait_for_work(&mut self, purpose: &Purpose) -> bool {
        let workers = &mut self.pipe.work;
        if workers.preparing.get(&purpose.key()).is_some_and(|p| !p.cancelled) {
            return true;
        }
        let Some(card) = purpose.card() else { return false };
        let preparing = workers.preparing.values().any(|p| p.purpose.card() == Some(card));
        let removing = self.state.actions.values().any(|a| {
            a.status == ActionStatus::Started
                && matches!(&a.what, ActionWhat::RemoveClone { card: c, .. } | ActionWhat::RemoveTrain { card: c, .. } if c == card)
        });
        if !preparing && !removing && !self.clone_busy(purpose, card) {
            return false;
        }
        self.pipe.work.wait(purpose);
        true
    }

    // A review round's new clone replaces the folder under whoever still works in it (fac-999).
    fn clone_busy(&self, purpose: &Purpose, card: &CardId) -> bool {
        matches!(purpose, Purpose::Clone { .. })
            && self.state.cards.get(card).is_some_and(|c| c.mode == Mode::Review)
            && (self.pipe.work.uses(card) || self.runs_in_clone(card))
    }

    pub(super) fn prepare_work(&mut self, purpose: &Purpose) {
        let work = match self.worktree(purpose) {
            Ok(work) => work,
            Err(why) => return self.work_refused(purpose, &why, crate::clock::now_ms()),
        };
        let check = checks_range(purpose)
            .map(|(base, head)| (base.clone(), head.clone(), self.ctx.clone(), self.plan_work(purpose)));
        let pending = Preparation { purpose: purpose.clone(), run: work.card.run, cancelled: false };
        self.pipe.work.preparing.insert(purpose.key(), pending);
        let lock = self.pipe.locks.of(&work.card.project);
        let (purpose, tx) = (purpose.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _held = lock.lock();
            let mut exports = Vec::new();
            let result = match check {
                Some((base, head, ctx, plan)) => plan.map_err(PreparationError::Failed).and_then(|plan| {
                    if work.project.checks.is_some() {
                        scan(&ctx, &work.card.project, &base, &head)?;
                    }
                    Ok(plan)
                }),
                None => work.prepare(&purpose, &mut exports).map_err(PreparationError::Failed),
            };
            let _ = tx.send(Input::WorkPrepared(Box::new(Prepared { purpose, result, exports })));
        });
    }

    pub(super) fn work_prepared(&mut self, prepared: Prepared) {
        let Prepared { purpose, result, exports } = prepared;
        let pending = self.pipe.work.preparing.remove(&purpose.key());
        // A closed card's recovery bundle is still owed: only a stop or a new run cancels (fac-537).
        let current = pending.is_some_and(|p| {
            !p.cancelled
                && purpose.card().and_then(|c| self.state.cards.get(c)).is_some_and(|c| c.run == p.run)
                && self.state.owed_work.contains_key(&purpose.key())
        });
        if !current || result.is_err() {
            self.drop_bundles(&exports);
        }
        if !current {
            return;
        }
        let now = crate::clock::now_ms();
        match result {
            // Planned again once any snapshot it waits for is there (fac-986).
            Ok(_) if checks_range(&purpose).is_some() => {
                self.pipe.work.scanned.insert(purpose.key());
                self.start_work(&purpose);
            }
            Ok(plan) => {
                if !self.launch_work(&purpose, plan, now) {
                    self.drop_bundles(&exports);
                }
            }
            Err(PreparationError::Secret(hit)) => {
                let end = super::work::finished(serde_json::json!({"secret_hit": hit}));
                self.work_ends_at_once(&purpose, end, now);
            }
            Err(PreparationError::Failed(why)) => self.work_refused(&purpose, &why, now),
        }
    }

    pub(super) fn work_changed(&mut self, changes: &[Change]) {
        // A preparation has no recorded job for a stop to mark, and a resume may owe the same purpose again.
        for change in changes {
            if let Change::RemoveOwedWork { key } = change {
                if let Some(p) = self.pipe.work.preparing.get_mut(key) {
                    p.cancelled = true;
                }
                self.pipe.work.waiting.retain(|w| w.key() != *key);
                self.pipe.snapshots.forget(key);
                self.pipe.work.scanned.remove(key);
            }
        }
    }

    pub(super) fn wait_to_remove(&mut self, id: &str) -> bool {
        let busy = self.state.actions.get(id).is_some_and(|a| match &a.what {
            ActionWhat::RemoveClone { card, .. } => self.pipe.work.uses(card) || self.runs_in_clone(card),
            ActionWhat::RemoveTrain { card, .. } => self.pipe.work.uses(card),
            _ => false,
        });
        if !busy {
            return false;
        }
        self.pipe.work.removals.insert(ActionId::new(id));
        true
    }

    // A turn still in the clone, a closing turn its card's end doesn't stop among them, keeps it (fac-506).
    fn runs_in_clone(&self, card: &CardId) -> bool {
        let dir = self.opts.home.clones().join(card.as_str());
        self.state.jobs.values().any(|j| uses_clone(j, &dir))
    }

    pub(super) fn work_tick(&mut self) {
        for purpose in std::mem::take(&mut self.pipe.work.waiting) {
            self.start_work(&purpose);
        }
        for id in std::mem::take(&mut self.pipe.work.removals) {
            if self.state.actions.get(&id).is_some_and(|a| a.status == ActionStatus::Pending && !a.cancelled) {
                self.run_action(id.as_str());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use mork_types::job::{JOB_FORMAT, JobKind, JobSpec, Mount, WallMode};
    use mork_types::state::{Job, JobStatus, Settlement};

    use super::uses_clone;

    fn job(host_cwd: &str, mounts: Vec<Mount>, clone: Option<&str>, settled: Option<Settlement>) -> Job {
        let spec = JobSpec {
            format: JOB_FORMAT,
            id: "turn".into(),
            kind: JobKind::Turn,
            owner: "pr-web-1/researcher-1".into(),
            argv: Vec::new(),
            cwd: "/work/web".into(),
            host_cwd: Some(host_cwd.into()),
            mounts,
            env: clone.map(|c| ("MORK_CLONE".to_owned(), c.to_owned())).into_iter().collect::<BTreeMap<_, _>>(),
            ports: None,
            net: None,
            wall: WallMode::Full,
            mork_bin: "mork".into(),
            bwrap: String::new(),
            created_ms: 0,
            launch: Default::default(),
            live: None,
        };
        Job {
            chosen_by: None,
            account: None,
            auth_stamp: None,
            id: spec.id.clone(),
            kind: spec.kind,
            owner: spec.owner.clone(),
            spec,
            stdin: String::new(),
            specification_bytes: 0,
            io_files: BTreeMap::new(),
            status: if settled.is_some() { JobStatus::Settled } else { JobStatus::Running },
            settled_ms: settled.is_some().then_some(1),
            settled,
            stop_requested: false,
            detached: false,
            interrupted: false,
            superseded: None,
            corrects: None,
            retry_of: None,
            entity_not_found_retried: false,
            continues: None,
            opening: false,
            io_copies: BTreeMap::new(),
            purpose: None,
            limits_at: 0,
            head: None,
            checks_at: None,
            seen: None,
            checkout_writer: false,
            outcomes: Vec::new(),
            delivered: Vec::new(),
            read: None,
            staged: BTreeMap::new(),
        }
    }

    #[test]
    fn a_clone_is_used_by_its_folder_mount_or_path_and_not_as_a_peers() {
        let dir = Path::new("/home/clones/pr-web-1");
        let path = || "/home/clones/pr-web-1".to_owned();
        let own = "/home/work/pr-web-1/researcher-1";
        let shown = || "/work/web".to_owned();
        assert!(uses_clone(&job("/home/clones/pr-web-1", vec![], None, None), dir));
        assert!(uses_clone(&job(own, vec![Mount::RoAt { src: path(), dest: shown() }], None, None), dir));
        assert!(uses_clone(&job(own, vec![Mount::RwAt { src: path(), dest: shown() }], None, None), dir));
        assert!(uses_clone(&job(own, vec![Mount::Ro { path: path() }], None, None), dir));
        assert!(uses_clone(&job(own, vec![Mount::Rw { path: path() }], None, None), dir));
        assert!(uses_clone(&job(own, vec![], Some("/home/clones/pr-web-1"), None), dir));
        assert!(!uses_clone(&job(own, vec![Mount::RoTry { path: path() }], Some("/work/web"), None), dir));
        assert!(!uses_clone(&job("/home/clones/pr-web-10", vec![], None, None), dir));
        assert!(!uses_clone(&job("/home/clones/pr-web-1", vec![], None, Some(Settlement::Applied)), dir));
        assert!(!uses_clone(
            &job(own, vec![Mount::RoAt { src: path(), dest: shown() }], None, Some(Settlement::Stopped)),
            dir
        ));
        assert!(!uses_clone(&job(own, vec![], Some("/home/clones/pr-web-1"), Some(Settlement::Applied)), dir));
    }
}

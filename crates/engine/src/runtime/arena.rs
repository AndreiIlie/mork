// The Arena's sides at work (fac-836): a match started on a named task, each side's clone, install and capture as
// jobs of its own, its sealed turn's place, and its match's folder removed once the match ends.

use std::path::{Path, PathBuf};

use mork_core::decide::{Event, JobEnd};
use mork_types::Sha;
use mork_types::arena::{self, Match, Pair, Seat, SideName, Submission};
use mork_types::job::JobKind;
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::work::{ArenaWork, Purpose};
use mork_types::{CardId, ProjectId};
use serde_json::{Value, json};

use super::Engine;
use super::work::{Plan, finished, fresh_dir, json_of, plan};
use crate::git::mirror;
use crate::jobs::folder::JobDir;
use crate::jobs::work::{BundleIn, Order};
use crate::random;

// The branch a side builds on in its clone.
const BRANCH: &str = "arena";

impl Engine {
    // A match's folder under Mork's home, holding its sides' clones, `a` and `b`.
    pub(super) fn match_dir(&self, id: &str) -> PathBuf {
        self.opts.home.root().join(arena::SEATS).join(id)
    }

    pub(super) fn arena_match(&self, id: &str) -> Result<&Match, String> {
        self.state.matches.get(id).ok_or_else(|| format!("there is no match `{id}`"))
    }

    /// `arena.start` of a named task: its pairs drawn to A and B at random, and the match started on it.
    pub(super) fn arena_start(
        &mut self,
        card: &CardId,
        deliverable: u64,
        pairs: &[String],
    ) -> Result<Value, ErrorBody> {
        let invalid = |m: String| ErrorBody::new(ErrorCode::Invalid, m);
        let [a, b] = pairs else {
            return Err(invalid("`--pairs` names two pairs, `<cli> <model> <effort>` each".into()));
        };
        self.arena_start_on(card, deliverable, Pair::parse(a).map_err(invalid)?, Pair::parse(b).map_err(invalid)?)
    }

    /// A match started on a named task and two pairs, drawn to A and B at random.
    pub(super) fn arena_start_on(
        &mut self,
        card: &CardId,
        deliverable: u64,
        a: Pair,
        b: Pair,
    ) -> Result<Value, ErrorBody> {
        let replay = crate::arena::tasks::task(&self.store, &self.opts.home, card, deliverable)
            .map_err(|m| ErrorBody::new(ErrorCode::Refused, m))?;
        let coin = random::bytes_exact::<1>().map_err(|e| ErrorBody::new(ErrorCode::Refused, e.to_string()))?;
        let (a, b) = if coin[0] & 1 == 1 { (b, a) } else { (a, b) };
        let step = mork_core::arena::Step::Start { task: replay.task, a, b, request: replay.request };
        self.apply(&Event::Arena(Box::new(step))).answer.unwrap_or(Ok(Value::Null))
    }

    /// The job of an Arena side's clone, install or capture.
    pub(super) fn plan_arena(&self, purpose: &Purpose) -> Result<Plan, String> {
        let Purpose::Arena { id, side, work } = purpose else { return Err("not an Arena side's work".into()) };
        let m = self.arena_match(id)?;
        let project = self.project(m.task.project.as_str())?;
        let dir = self.match_dir(id).join(side.as_str());
        let d = dir.display().to_string();
        let order = match work {
            ArenaWork::Clone => {
                fresh_dir(&dir)?;
                let (bundle, r) = self.start_bundle(m, *side)?;
                let into = format!("refs/remotes/origin/{}", project.base);
                let from = BundleIn { bundle: "{io}/start.bundle".into(), r#ref: r, into: into.clone() };
                let order = Order::Clone {
                    from,
                    branch: BRANCH.into(),
                    start: into,
                    exclude: project.copy.clone(),
                    base: None,
                    local_base: None,
                    previous: None,
                    extra: Vec::new(),
                    rebase_previous: None,
                };
                let mut pl = plan(purpose, JobKind::Bundle, self.work_argv(), &d, m.task.project.as_str()).rw(d);
                pl.files.insert("work.json".into(), json_of(&order)?);
                pl.copies.insert("start.bundle".into(), bundle);
                return Ok(pl);
            }
            ArenaWork::Install => {
                let install = project.install.ok_or("the project has no install")?;
                let argv = vec!["sh".into(), "-c".into(), install];
                return Ok(plan(purpose, JobKind::Install, argv, &d, m.task.project.as_str()).rw(d));
            }
            ArenaWork::Capture { .. } => Order::Bundle {
                base_tip: m.task.start.clone(),
                base_in: None,
                diff: false,
                fork_in: None,
                local_base: None,
                base_only: false,
            },
            ArenaWork::RunClone | ArenaWork::Run | ArenaWork::Walls { .. } => return self.plan_arena_run(purpose),
        };
        let mut pl = plan(purpose, JobKind::Bundle, self.work_argv(), &d, m.task.project.as_str()).rw(d);
        pl.files.insert("work.json".into(), json_of(&order)?);
        Ok(pl)
    }

    // The start commit alone, bundled beside the mirror for the clone's job to copy in.
    fn start_bundle(&self, m: &Match, side: SideName) -> Result<(String, String), String> {
        let name = format!("arena-{}-{}", m.id, side.as_str());
        self.arena_bundle(m, &name, &m.task.start)
    }

    /// `commit` and its history, bundled beside the mirror as `name` for a job of the match to copy in.
    pub(super) fn arena_bundle(&self, m: &Match, name: &str, commit: &str) -> Result<(String, String), String> {
        let home = &self.opts.home;
        let project = m.task.project.as_str();
        let mirror = mirror::ensure(home, project)?;
        let dir = home.mirrors().join(format!("{project}.bundles"));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let salt = random::salt().map_err(|e| e.to_string())?;
        let out = dir.join(format!("{name}-{salt}.bundle"));
        let r = mirror::bundle_out(home, &mirror, name, commit, &out)?;
        Ok((out.display().to_string(), r))
    }

    /// What an Arena side's job found: its clone's copy files put in, its captured submission, or what its run found;
    /// `started` is the checks folder's commit as a run started.
    pub(super) fn arena_result(&self, purpose: &Purpose, io: &Path, started: Option<&str>) -> Result<JobEnd, String> {
        let Purpose::Arena { id, side, work } = purpose else { return Err("not an Arena side's work".into()) };
        let m = self.arena_match(id)?;
        match work {
            ArenaWork::Clone => {
                let project = self.project(m.task.project.as_str())?;
                let dir = self.match_dir(id).join(side.as_str());
                for f in &project.copy {
                    super::work_end::copy_in(&Path::new(&project.repo).join(f), &dir, f)
                        .map_err(|e| format!("the copy file {f}: {e}"))?;
                }
                Ok(finished(json!({})))
            }
            ArenaWork::Install => Ok(finished(json!({}))),
            ArenaWork::Capture { end } => {
                let s = self.captured(m, *side, *end, io)?;
                Ok(finished(serde_json::to_value(s).map_err(|e| e.to_string())?))
            }
            ArenaWork::RunClone | ArenaWork::Run | ArenaWork::Walls { .. } => {
                self.arena_run_result(purpose, io, started)
            }
        }
    }

    // Its committed head into the mirror, under `refs/arena/<match>/<side>`, and what its turns cost and took.
    fn captured(&self, m: &Match, side: SideName, end: arena::End, io: &Path) -> Result<Submission, String> {
        let status = super::work_end::read_report(io, "status.json").ok_or("it wrote no status.json")?;
        let key = arena::seat_key(&m.id, Seat::Side(side));
        let (cost_micros, cost_unknown, turns) =
            self.store.seat_spend(&key, m.started_ms).map_err(|e| e.to_string())?;
        let ms = turns.iter().map(|(job, created, settled)| self.turn_ms(job, *created, *settled)).sum();
        let mut s = Submission { end, head: None, files: 0, added: 0, removed: 0, cost_micros, cost_unknown, ms };
        let head = status["head"].as_str().filter(|h| *h != m.task.start && status["bundle"] == true);
        let Some(head) = head else { return Ok(s) };
        let home = &self.opts.home;
        let mirror = mirror::ensure(home, m.task.project.as_str())?;
        let r = arena::head_ref(&m.id, side);
        let got = mirror::bundle_in(home, &mirror, &io.join("out.bundle"), &r)?;
        if got != head {
            return Err(format!("the bundle holds {got}, not the head {head} its status named"));
        }
        let (files, added, removed) = mirror::added_removed(home, &mirror, &m.task.start, &got)?;
        (s.files, s.added, s.removed, s.head) = (files, added, removed, Some(Sha::new(got).0));
        Ok(s)
    }

    // A turn's run time, to its job's own end as its exit record holds it, not its later settlement; a turn whose
    // record is gone counts to its settlement.
    fn turn_ms(&self, job: &str, created: i64, settled: i64) -> u64 {
        let exit = JobDir::new(self.opts.home.job(job)).exit().ok().flatten();
        u64::try_from(exit.map_or(settled, |e| e.ended_ms).saturating_sub(created)).unwrap_or(0)
    }

    /// The project whose domains and host ports an Arena side reaches; a judge reaches none.
    pub(super) fn arena_net_project(&self, key: &str) -> Option<&ProjectId> {
        let (id, Seat::Side(_)) = arena::seat_of(key)? else { return None };
        self.state.matches.get(id).map(|m| &m.task.project)
    }

    /// The toolchain folders a sealed seat's wall shows, each git checkout in them masked by its supervisor as the
    /// wall starts: one may hold the landed code a side replays.
    pub(super) fn checkout_roots(&self, extra: &[mork_types::config::Toolchain]) -> Vec<String> {
        self.ctx.config.mork.toolchains.iter().chain(extra).map(|t| t.path.clone()).collect()
    }

    /// A project's checks checkout, shown empty to its match's sealed seats wherever it lies: it holds the landed code.
    pub(super) fn checks_checkout(&self, project: Option<&str>) -> Option<crate::files::HiddenPath> {
        let folder = &self.ctx.config.projects.get(project?)?.checks.as_ref()?.folder;
        let path = std::fs::canonicalize(folder).unwrap_or_else(|_| PathBuf::from(folder));
        Some(crate::files::HiddenPath { path, directory: true })
    }

    /// Removes each ended match's folder once no job runs in it.
    pub(super) fn sweep_arena(&mut self) {
        let root = self.opts.home.root().join(arena::SEATS);
        let Ok(entries) = std::fs::read_dir(&root) else { return };
        for entry in entries.flatten() {
            let dir = entry.path();
            let id = entry.file_name().to_string_lossy().into_owned();
            if let Some(m) = self.state.matches.get(&id).filter(|m| mork_core::arena::running(m)) {
                self.sweep_runs(m);
                continue;
            }
            let jobs = self.state.jobs.values().filter(|j| j.settled.is_none());
            if jobs.map(|j| Path::new(&j.spec.cwd)).any(|cwd| cwd.starts_with(&dir)) {
                continue;
            }
            // Tried again at the next sweep when it can't be removed now.
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

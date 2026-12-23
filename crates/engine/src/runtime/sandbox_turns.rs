// A turn whose Claude runs in its card's Docker Sandbox: its job, the client that replaces a dead one, and its stop.

use std::collections::BTreeMap;
use std::time::Duration;

use mork_core::agents::closing;
use mork_core::agents::turns::TurnPlan;
use mork_core::decide::{Event, JobEnd};
use mork_core::sandbox::of_seat;
use mork_types::JobId;
use mork_types::config::Cli;
use mork_types::job::{InSandbox, JobKind, Live, WallMode};
use mork_types::sandbox::Sandbox;
use mork_types::state::Job;

use super::Engine;
use super::pump::{job_of, turn_prompt};
use super::watch::CLAIM_WAIT;
use crate::jobs::folder::JobDir;
use crate::jobs::wall::WallPlaces;
use crate::jobs::{launch, procs, sandbox};
use crate::{cli, clock, files, random};

const LONGEST_WAIT: u64 = 30;

// All that Claude is told by its environment there: no setting of this host's, and no job a script could outlive.
fn vm_env(a: &mork_types::state::Agent, s: &Sandbox) -> BTreeMap<String, String> {
    [
        ("MORK_AGENT", a.key.as_str()),
        ("MORK_CARD", s.card.as_str()),
        ("MORK_PROJECT", s.project.as_str()),
        ("CLAUDE_CODE_DISABLE_DEFERRED_TOOL_RESUME", "1"),
        ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
        ("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .into()
}

impl Engine {
    pub(super) fn sandbox_turn(&self, plan: &TurnPlan) -> Result<(Job, Option<String>), String> {
        let a = &plan.agent;
        let s = of_seat(&self.state, a).ok_or("its sandbox is gone")?;
        let seat = &self.seat_of(&a.key)?;
        if closing::ending_turn(a) {
            return Err("a builder in a sandbox isn't asked anything as it ends".into());
        }
        if seat.cli != Cli::Claude {
            return Err(format!("a sandbox runs only Claude, and {} is given {}", a.key, seat.cli.as_str()));
        }
        let account = seat.account.clone().ok_or("the turn has no Claude account to compare the sandbox's with")?;
        let vm = s.vm.as_ref().ok_or("the sandbox isn't made yet")?;
        let now = clock::now_ms();
        let id = random::job_id(now, &a.key, &self.opts.home.jobs()).map_err(|e| e.to_string())?;
        let schema = mork_core::agents::reply::schema_of(a, seat.cli, self.ctx.config.mork.project.is_some());
        let session = match &plan.session {
            Some(id) => id.to_string(),
            None => random::uuid().map_err(|e| e.to_string())?,
        };
        let skills = self.ctx.skills.as_deref().and_then(sandbox::skills_at);
        let dirs = cli::claude::Dirs { images: None, skills: skills.as_deref(), program: Some(sandbox::PROGRAM) };
        let (style, cap) = (self.style(a), self.ctx.config.mork.context_cap());
        let argv = cli::claude::argv(seat, &session, plan.resume, &schema, dirs, style.as_deref(), cap);
        let mut env = sandbox::host_env();
        env.insert("MORK_JOB".into(), id.as_str().to_owned());
        let places = WallPlaces::default();
        let mut spec = self.ctx.spec(&id, JobKind::Turn, &a.key, argv, &vm.source, &places, env, None, now);
        spec.mounts.clear();
        spec.wall = WallMode::None;
        spec.live = Some(Live::Claude { session: session.clone() });
        spec.sandbox = Some(InSandbox { card: s.card.clone(), account, env: vm_env(a, s) });
        // The session is in the sandbox, out of a short retry's sight: each try sends its whole request.
        let mut job = job_of(spec, turn_prompt(plan, None, &[], ""), BTreeMap::new());
        job.continues = plan.short.as_ref().and(plan.request.clone());
        job.opening = plan.corrects.is_none() && (!plan.resume || job.continues.is_some());
        job.specification_bytes = plan.specification_bytes;
        job.entity_not_found_retried = plan.entity_not_found_retried;
        (job.corrects, job.retry_of) = (plan.corrects.clone(), plan.retry_of.clone());
        job.staged.clone_from(&plan.staged);
        Ok((job, Some(session)))
    }

    pub(super) fn in_sandbox(&self, id: &JobId) -> bool {
        self.state.jobs.get(id).is_some_and(|j| j.spec.sandbox.is_some())
    }

    /// Starts a supervisor and client in place of ones that died or never came: its Claude may run on without them.
    pub(super) fn take_over(&mut self, id: &JobId, dir: &JobDir, claimed: bool) {
        let turn = dir.turn().ok().flatten();
        let tries = turn.as_ref().map_or(0, |t| t.tries);
        let wait = if claimed { Duration::from_secs((1 << tries.min(5)).min(LONGEST_WAIT)) } else { CLAIM_WAIT };
        if clock::elapsed(self.live_of(id).spawned) < wait {
            return;
        }
        if self.state.jobs.get(id).is_some_and(|j| j.stop_requested) {
            if !claimed && turn.is_none() {
                self.apply(&Event::JobEnded { id: id.clone(), end: JobEnd::Stopped });
                return;
            }
            self.ask_end(id, dir);
        }
        self.end_leftovers(dir, &WallMode::None, id);
        self.log(&format!("{id}: its client ended before its turn did; starting another"));
        let _ = std::fs::remove_file(dir.run_path());
        if claimed && let Err(e) = std::fs::remove_file(dir.claim_path()) {
            self.log(&format!("{id}: its old claim couldn't be removed: {e}"));
        }
        if let Err(e) = launch::start_supervisor(&self.opts.bin, &dir.dir, self.opts.home.root()) {
            self.log(&format!("{id}: {e}"));
        }
        let live = self.live_of(id);
        (live.spawned, live.ended) = (clock::instant(), false);
    }

    pub(super) fn ask_end(&self, id: &JobId, dir: &JobDir) {
        if let Err(e) = files::write_whole(&dir.end(), b"") {
            self.log(&format!("{id}: its stop couldn't be written: {e}"));
        }
    }

    /// Asks a turn that some client began to end; false when none did, so nothing of it can run.
    pub(super) fn end_sandbox_turn(&self, id: &JobId, dir: &JobDir) -> bool {
        let claim = dir.claim().ok().flatten();
        if claim.is_none() && !dir.turn_file().exists() {
            return false;
        }
        self.ask_end(id, dir);
        if let Some(c) = claim.filter(|c| dir.lock_held() && procs::start_time(c.pid) == Some(c.start_time)) {
            let _ = mork_sys::kill(c.pid, procs::libc_sig::TERM);
        }
        true
    }
}

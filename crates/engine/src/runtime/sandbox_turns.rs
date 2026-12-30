// A turn whose Claude runs in its card's Docker Sandbox: its job, the client that replaces a dead one, and its stop. A
// container's turn is made here too.

use std::collections::BTreeMap;
use std::time::Duration;

use mork_core::agents::turns::TurnPlan;
use mork_core::decide::{Event, JobEnd};
use mork_core::sandbox::of_seat;
use mork_types::JobId;
use mork_types::config::Cli;
use mork_types::job::{InSandbox, JobKind, Live, WallMode};
use mork_types::state::{Agent, Job};
use serde_json::Value;

use super::Engine;
use super::pump::{job_of, turn_prompt};
use super::watch::CLAIM_WAIT;
use crate::jobs::folder::JobDir;
use crate::jobs::wall::WallPlaces;
use crate::jobs::{launch, procs, sandbox};
use crate::{cli, clock, files, random};

const LONGEST_WAIT: u64 = 30;

type Boxed = (Vec<String>, Live, Option<String>);

/// What a turn outside a wall of this host is made with, beside its plan.
pub(super) struct BoxedTurn<'a> {
    /// What holds it, in words.
    pub place: &'a str,
    /// Mork's own build, where the turn's hooks find it.
    pub program: &'a str,
    pub skills: Option<&'a str>,
    /// Where it finds the login it was handed, when Mork hands it one.
    pub login: Option<&'a str>,
    pub cwd: &'a str,
    pub env: BTreeMap<String, String>,
}

// With a session bus agy looks for its login in the keyring there, and not in its file.
const AGY_ENV: [(&str, &str); 2] =
    [("AGY_CLI_DISABLE_AUTO_UPDATE", "true"), ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")];

/// All that a CLI is told by its environment there: no setting of this host's, and no job a script could outlive.
pub(super) fn boxed_env(a: &Agent, cli: Cli, card: &str, project: &str) -> BTreeMap<String, String> {
    let identity = [("MORK_AGENT", a.key.as_str()), ("MORK_CARD", card), ("MORK_PROJECT", project)];
    let own: &[(&str, &str)] = match cli {
        Cli::Claude => &crate::jobs::context::CLAUDE_ENV,
        Cli::Agy => &AGY_ENV,
        Cli::Codex | Cli::Vibe => &[],
    };
    identity.into_iter().chain(own.iter().copied()).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
}

impl Engine {
    pub(super) fn sandbox_turn(&self, plan: &TurnPlan) -> Result<(Job, Option<String>), String> {
        let a = &plan.agent;
        let s = of_seat(&self.state, a).ok_or("its sandbox is gone")?;
        let vm = s.vm.as_ref().ok_or("the sandbox isn't made yet")?;
        let skills = self.ctx.skills.as_deref().and_then(sandbox::skills_at);
        let (skills, env) = (skills.as_deref(), sandbox::host_env());
        let turn = BoxedTurn { place: "sandbox", program: sandbox::PROGRAM, skills, login: None, cwd: &vm.source, env };
        let (mut job, session) = self.boxed_turn(plan, turn)?;
        job.spec.env.insert("MORK_JOB".into(), job.id.as_str().to_owned());
        let account = self.seat_of(&a.key)?.account;
        let account = account.ok_or("the turn has no Claude account to compare the sandbox's with")?;
        job.spec.sandbox =
            Some(InSandbox { card: s.card.clone(), account, env: boxed_env(a, Cli::Claude, &s.card, &s.project) });
        Ok((job, session))
    }

    // Its command line, how its input is spoken and the session it is given: Codex, agy and Vibe, which only a
    // container runs, name their own.
    fn boxed_cli(&self, plan: &TurnPlan, turn: &BoxedTurn<'_>, schema: &Value) -> Result<Boxed, String> {
        let a = &plan.agent;
        let seat = &self.seat_of(&a.key)?;
        let (style, cap) = (self.style(a), self.ctx.config.mork.context_cap());
        if seat.cli == Cli::Codex && turn.login.is_some() {
            let thread = plan.session.as_deref().filter(|_| plan.resume).map(str::to_owned);
            let (model, effort) = (Some(seat.model.clone()), Some(seat.effort));
            let live = Live::Codex { thread, images: Vec::new(), model, effort };
            return Ok((cli::codex::app_server_argv(seat, &[], style.as_deref(), cap), live, None));
        }
        if seat.cli == Cli::Agy && turn.login.is_some() {
            return Ok((super::pump::agy_argv(plan, seat, &schema.to_string()), Live::Agy, None));
        }
        if seat.cli == Cli::Vibe && turn.login.is_some() {
            let (argv, live) = self.vibe_turn(plan, seat, &[])?;
            return Ok((argv, live, None));
        }
        if seat.cli != Cli::Claude {
            return Err(format!("{} is given {}, which runs in no {}", a.key, seat.cli.as_str(), turn.place));
        }
        let session = match &plan.session {
            Some(id) => id.to_string(),
            None => random::uuid().map_err(|e| e.to_string())?,
        };
        let dirs =
            cli::claude::Dirs { images: None, skills: turn.skills, program: Some(turn.program), login: turn.login };
        let argv = cli::claude::argv(seat, &session, plan.resume, schema, dirs, style.as_deref(), cap);
        Ok((argv, Live::Claude { session: session.clone() }, Some(session)))
    }

    pub(super) fn reply_schema(&self, a: &Agent, cli: Cli) -> Value {
        mork_core::agents::reply::schema_of(&self.state, a, cli, self.ctx.config.mork.project.is_some())
    }

    /// The job of such a turn, and the session it is given.
    pub(super) fn boxed_turn(&self, plan: &TurnPlan, turn: BoxedTurn<'_>) -> Result<(Job, Option<String>), String> {
        let a = &plan.agent;
        let seat = &self.seat_of(&a.key)?;
        let now = clock::now_ms();
        let id = random::job_id(now, &a.key, &self.opts.home.jobs()).map_err(|e| e.to_string())?;
        let schema = self.reply_schema(a, seat.cli);
        let (argv, live, session) = self.boxed_cli(plan, &turn, &schema)?;
        let places = WallPlaces::default();
        let mut spec = self.ctx.spec(&id, JobKind::Turn, &a.key, argv, turn.cwd, &places, turn.env, None, now);
        spec.mounts.clear();
        spec.wall = WallMode::None;
        spec.live = Some(live);
        // The session is out of a short retry's sight there: each try sends its whole request.
        let files = BTreeMap::from([("schema.json".to_owned(), schema.to_string())]);
        let mut job = job_of(spec, turn_prompt(plan, None, &[], ""), files);
        job.continues = plan.short.as_ref().and(plan.request.clone());
        job.opening = plan.corrects.is_none() && (!plan.resume || job.continues.is_some());
        job.specification_bytes = plan.specification_bytes;
        job.entity_not_found_retried = plan.entity_not_found_retried;
        (job.corrects, job.retry_of) = (plan.corrects.clone(), plan.retry_of.clone());
        job.staged.clone_from(&plan.staged);
        Ok((job, session))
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
            self.ask_end(id, dir, "");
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

    /// Writes the turn's `end` file, with why.
    pub(super) fn ask_end(&self, id: &JobId, dir: &JobDir, why: &str) {
        if let Err(e) = files::write_whole(&dir.end(), why.as_bytes()) {
            self.log(&format!("{id}: its stop couldn't be written: {e}"));
        }
    }

    /// Asks a turn that some client began to end; false when none did, so nothing of it can run.
    pub(super) fn end_sandbox_turn(&self, id: &JobId, dir: &JobDir) -> bool {
        let claim = dir.claim().ok().flatten();
        if claim.is_none() && !dir.turn_file().exists() {
            return false;
        }
        self.ask_end(id, dir, "");
        if let Some(c) = claim.filter(|c| dir.lock_held() && procs::start_time(c.pid) == Some(c.start_time)) {
            let _ = mork_sys::kill(c.pid, procs::libc_sig::TERM);
        }
        true
    }
}

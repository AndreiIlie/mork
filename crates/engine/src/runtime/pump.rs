// Launching (1.4.3): an owed turn becomes a job's intent, then its folder, then its supervisor.
// Every step is in the state before the next, so a crash anywhere is recovered.

#[path = "turn_clis.rs"]
mod clis;

use std::collections::BTreeMap;
use std::path::Path;

use mork_core::agents::closing;
use mork_core::agents::turns::{self, TurnPlan};
use mork_core::decide::{Event, JobEnd};
use mork_types::config::Seat;
use mork_types::job::JobSpec;
use mork_types::state::{Job, JobStatus};
use mork_types::{AgentKey, JobId};

use super::{Engine, Live, Phase};
use crate::jobs::{folder, launch};
use crate::{cli, clock};

/// A job's record from its spec: `launching`.
pub fn job_of(spec: JobSpec, stdin: String, io_files: BTreeMap<String, String>) -> Job {
    Job {
        id: spec.id.clone(),
        kind: spec.kind,
        owner: spec.owner.clone(),
        spec,
        stdin,
        specification_bytes: 0,
        io_files,
        status: JobStatus::Launching,
        settled: None,
        settled_ms: None,
        stop_requested: false,
        detached: false,
        interrupted: false,
        superseded: None,
        corrects: None,
        retry_of: None,
        entity_not_found_retried: false,
        after_expiry: false,
        continues: None,
        opening: false,
        io_copies: BTreeMap::new(),
        purpose: None,
        chosen_by: None,
        account: None,
        auth_stamp: None,
        login_replaced: false,
        limits_at: 0,
        head: None,
        checks_at: None,
        checks_by: None,
        seen: None,
        checkout_writer: false,
        outcomes: Vec::new(),
        delivered: Vec::new(),
        read: None,
        staged: BTreeMap::new(),
    }
}

pub(super) fn agy_argv(plan: &TurnPlan, seat: &Seat, schema: &str) -> Vec<String> {
    cli::agy::argv(seat, plan.session.as_deref().filter(|_| plan.resume), schema)
}

impl Engine {
    /// Owed turns become jobs; nothing new starts while a reload is under way.
    pub(super) fn pump(&mut self) {
        if matches!(self.phase, Phase::Reloading { .. }) {
            return;
        }
        for key in turns::due(&self.state, self.ctx_now()) {
            let Some(agent) = self.state.agents.get(&key) else { continue };
            if let Some(why) = mork_core::container::uncontained(&self.state, agent) {
                self.unmade(key, &why);
                continue;
            }
            if !self.login_ready(&key) {
                continue;
            }
            // Before the turn is planned: its prompt names them.
            if let Err(e) = self.prepare_lookback(&key) {
                self.unmade(key, &e);
                continue;
            }
            self.load_reviewed(&key);
            let Some(plan) = turns::plan(&self.state, &key, self.ctx_now()) else { continue };
            let (job, session) = match self.container_turn(&plan) {
                Ok(j) => j,
                Err(e) => {
                    self.unmade(key, &e);
                    continue;
                }
            };
            let id = job.id.clone();
            self.apply(&Event::TurnPrepared { job: Box::new(job), session });
            self.launch(&id);
        }
    }

    // Held until something changes, so it is said once, not every tick (fac-146).
    fn unmade(&mut self, key: AgentKey, why: &str) {
        self.log(&format!("{key}: no turn: {why}"));
        self.apply(&Event::TurnUnmade { agent: key, reason: format!("no turn: {why}") });
    }

    // The seat its next turn launches as: a pending pick's model and effort over it (fac-96). A
    // closing turn asks the session as it ran, keeping its effort (fac-147, fac-670).
    pub(super) fn seat_of(&self, key: &AgentKey) -> Result<Seat, String> {
        let a = self.state.agents.get(key).ok_or("no such agent")?;
        let seat = if closing::ending_turn(a) {
            mork_core::agents::models::seat(&self.ctx.config, a)
        } else {
            mork_core::agents::models::launching(&self.ctx.config, a)
        };
        seat.ok_or_else(|| format!("`{key}` has no available model and effort"))
    }

    // A planner's or foreman's output style, read at each launch (fac-596); one that can't be read is logged and left out.
    pub(super) fn style(&self, a: &mork_types::state::Agent) -> Option<String> {
        let asks =
            matches!(a.role, mork_types::reply::Role::Foreman | mork_types::reply::Role::Builder) && a.parent.is_none();
        let home = std::env::var_os("HOME").filter(|h| asks && !h.is_empty())?;
        let style = crate::settings::read_style(Path::new(&home));
        style.map_err(|e| self.log(&format!("{}: launched without the operator's output style: {e}", a.key))).ok()
    }

    /// Writes a recorded job's folder (when it isn't there) and starts it.
    pub(super) fn launch(&mut self, id: &JobId) {
        let Some(job) = self.state.jobs.get(id).cloned() else { return };
        if let Err(why) = self.vibe_ready(&job) {
            self.log(&format!("{id}: skipped Vibe launch ({why}); recorded cut"));
            self.settle_cut(id);
            return;
        }
        let files: Vec<(String, Vec<u8>)> =
            job.io_files.iter().map(|(k, v)| (k.clone(), v.clone().into_bytes())).collect();
        let stdin = cli::agy::stdin(&job.spec.argv, &job.stdin);
        let new = folder::NewFolder { spec: &job.spec, stdin: stdin.as_bytes(), io_files: &files };
        if let Err(e) = folder::write_with_bundles(&self.opts.home.jobs(), &new, &job.io_copies) {
            let words = format!("the folder couldn't be written: {e}");
            self.log(&format!("{id}: {words}"));
            if job.purpose.is_some() {
                self.finish_work(&job, super::work::failed(words));
            }
            return;
        }
        self.drop_sources(&job);
        self.start_supervisor(id);
    }

    /// Starts the supervisor for a job whose folder is ready; a container's Mini-Mork runs its turns instead.
    pub(super) fn start_supervisor(&mut self, id: &JobId) {
        if let Some(job) = self.state.jobs.get(id)
            && let Err(why) = self.vibe_ready(job)
        {
            self.log(&format!("{id}: skipped Vibe supervisor ({why}); recorded cut"));
            self.settle_cut(id);
            return;
        }
        // A container's Mini-Mork that can't be asked now is asked once it can.
        if !self.in_container(id) {
            let dir = self.opts.home.job(id.as_str());
            if let Err(e) = launch::start_supervisor(&self.opts.bin, &dir, self.opts.home.root()) {
                self.log(&format!("{id}: {e}"));
            }
        } else if !self.job_dir(id).lock_held() {
            if let Err(e) = self.hand_work(id).and_then(|()| self.hand_findings(id)) {
                return self.unhanded(id, &e);
            }
            let works = self.state.jobs.get(id).is_some_and(|j| j.purpose.is_some());
            if let Err(words) = if works { Ok(()) } else { self.hand_login(id) } {
                self.apply(&Event::JobEnded { id: id.clone(), end: JobEnd::Failed { words } });
                return;
            }
            self.ask_run(id);
        }
        let cli = super::watch::cli_of(&self.state, id);
        let mut stream = self.stream_for(id);
        if let Some(job) = self.state.jobs.get(id) {
            // A resumed session's planner keeps its list: its open steps carry into the turn (fac-128).
            let resumed = job.spec.argv.iter().any(|a| a == "--resume")
                || matches!(job.spec.live, Some(mork_types::job::Live::Vibe { session: Some(_), .. }));
            if resumed && let Some(list) = self.seen.get(&job.owner).and_then(|s| s.list.as_ref()) {
                let open = list.steps.iter().filter(|s| s.status != mork_types::seen::StepStatus::Completed);
                stream.list = open.cloned().collect();
            }
            self.seen.insert(job.owner.clone(), super::AgentSeen::default());
        }
        let stamps = crate::jobs::stamps::Stamps::load(self.job_dir(id).stamps());
        let live = Live {
            offset: 0,
            stream,
            spawned: clock::instant(),
            cli,
            reported: Vec::new(),
            replayed_to: 0,
            stamps,
            ended: false,
            login: None,
        };
        self.live.insert(id.clone(), live);
        self.keep_masks(id);
    }

    /// A stream's reader, with the folder its paths are shortened against.
    pub(super) fn stream_for(&self, id: &JobId) -> cli::StreamState {
        let (cwd, home) = match self.state.jobs.get(id) {
            Some(j) if j.spec.container.is_some() => {
                (j.spec.container.as_ref().and_then(|c| c.cwd.clone()).unwrap_or_default(), String::new())
            }
            Some(j) => (j.spec.cwd.clone(), j.spec.env.get("HOME").cloned().unwrap_or_default()),
            None => (String::new(), String::new()),
        };
        let mut st = cli::StreamState::for_folder(&cwd, &home);
        st.masks = self.turn_masks(id);
        // Its readings are its pool's: the pool its turn launched on, whose login its container was handed.
        st.account = self
            .state
            .jobs
            .get(id)
            .and_then(|j| j.account.as_deref())
            .map(|name| self.views_cache.claude_accounts.reading_account(name));
        // The window its model was last reported with holds until a result says otherwise (M2.9).
        if let Some((model, window)) =
            self.state.jobs.get(id).and_then(|j| self.state.agents.get(&j.owner)?.window.clone())
        {
            st.windows.insert(model, window);
        }
        if let Some(mork_types::job::Live::Vibe { session, new_session, model, effort, .. }) =
            self.state.jobs.get(id).and_then(|j| j.spec.live.as_ref())
        {
            st.set_vibe_expected(session.as_deref().or(new_session.as_deref()).unwrap_or(""), model, *effort);
        }
        st
    }
}

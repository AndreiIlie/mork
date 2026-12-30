// A turn whose CLI runs in its seat's Docker container: its job, the asks that have the container's Mini-Mork run and
// follow it or Mork's own work there, its stop, and what is said of it once it is lost.

use std::collections::BTreeMap;

use mork_core::agents::{closing, turns::TurnPlan};
use mork_core::container::{clones, of_seat};
use mork_core::decide::{Event, JobEnd};
use mork_types::JobId;
use mork_types::config::Cli;
use mork_types::container::{Container, Phase};
use mork_types::job::{ExitRecord, InContainer, Live};
use mork_types::mini::{Ask, Recorded, Run};
use mork_types::reply::Role;
use mork_types::review::registry::Handed;
use mork_types::state::{Agent, Job};

use super::Engine;
use super::container_files;
use super::sandbox_turns::BoxedTurn;
use super::watch::CLAIM_WAIT;
use crate::cli::claude_settings::LOGIN_DIR;
use crate::cli::codex::RENEWS_AT;
use crate::clock;
use crate::jobs::docker_attach::owned;
use crate::jobs::folder::JobDir;
use crate::jobs::mini::vibe_home::CAP;
use crate::jobs::mini::{Folder, handed_login, handed_skills};

impl Engine {
    pub(super) fn container_turn(&self, plan: &TurnPlan) -> Result<(Job, Option<String>), String> {
        let a = &plan.agent;
        let c = of_seat(&self.state, a).ok_or("its container is gone")?;
        let card = self.state.cards.get(&c.card).ok_or("its card is gone")?;
        let owns = clones::owns(card);
        let login = handed_login().display().to_string();
        let skills = self.ctx.skills.as_deref().filter(|_| owns).map(|_| handed_skills().display().to_string());
        let turn = BoxedTurn {
            place: "container",
            program: owned::BINARY,
            skills: skills.as_deref(),
            login: Some(&login),
            cwd: "",
            env: BTreeMap::new(),
        };
        let (mut job, session) = self.boxed_turn(plan, turn)?;
        if owns {
            let folder = Folder::of(&self.opts.home, &c.name).map_err(|e| e.to_string())?;
            // What was put beside the review is its foreman's alone, as on the host.
            let inputs =
                (a.role != Role::Reviewer).then(|| container_files::inputs_of(&self.opts.home, c.card.as_str()));
            // A closing turn reads no evidence, and an ended card's folder may be gone.
            let run = card.lookback.as_ref().filter(|_| card.stage.is_live() && !closing::ending_turn(a));
            let required = run.map_or(&[][..], super::lookback::required);
            let left = container_files::renew(&folder, self.ctx.skills.as_deref(), inputs.as_deref(), required)
                .map_err(container_files::Unhanded::words)?;
            job.stdin.push_str(&container_files::left_line(&left));
            if let Some(list) = self.findings_list(a)? {
                job.io_files.insert(Handed::FILE.to_owned(), list);
            }
        }
        let cli = match job.spec.live {
            Some(Live::Codex { .. }) => Cli::Codex,
            Some(Live::Agy) => Cli::Agy,
            Some(Live::Vibe { .. }) => Cli::Vibe,
            _ => Cli::Claude,
        };
        let mut env = super::sandbox_turns::boxed_env(a, cli, &c.card, &c.project);
        self.cli_env(a, cli, c, &mut env)?;
        // A closing turn has none, so the copy its last turn left goes.
        if owns {
            let sets = self.checked_attachments(a)?;
            let folder = Folder::of(&self.opts.home, &c.name).map_err(|e| e.to_string())?;
            crate::attachments::copy_to(&self.opts.home, &sets, &folder.attachments(), false)?;
            if !sets.is_empty() {
                env.insert(mork_core::attachments::ENV.into(), mork_core::attachments::AT.into());
            }
        }
        let cwd = owns.then(|| clones::place(&c.project));
        if let Some(place) = &cwd {
            if let Some(Live::Vibe { cwd, .. }) = &mut job.spec.live {
                cwd.clone_from(place);
            }
            env.insert("MORK_CLONE".into(), place.clone());
        }
        if let Some(port) = card.port {
            env.insert("MORK_PORT".into(), port.to_string());
        }
        job.spec.container = Some(InContainer { name: c.name.clone(), env, cwd });
        Ok((job, session))
    }

    // What tells the CLI there where its login is, or keeps it from another.
    fn cli_env(&self, a: &Agent, cli: Cli, c: &Container, env: &mut BTreeMap<String, String>) -> Result<(), String> {
        match cli {
            Cli::Codex => drop(env.insert("CODEX_REFRESH_TOKEN_URL_OVERRIDE".into(), RENEWS_AT.into())),
            Cli::Agy => env.extend(self.for_agy(a, &c.name)?),
            Cli::Vibe => {
                crate::seat_homes::vibe_env(env);
                env.extend(self.ctx.config.mork.context_cap().map(|cap| (CAP.to_owned(), cap.to_string())));
            }
            Cli::Claude => drop(env.insert(LOGIN_DIR.into(), handed_login().display().to_string())),
        }
        Ok(())
    }

    // Hands the container the operator's output style, which agy takes from a file, and returns agy's compaction cap.
    fn for_agy(&self, a: &Agent, container: &str) -> Result<Option<(String, String)>, String> {
        let folder = Folder::of(&self.opts.home, container).map_err(|e| e.to_string())?;
        container_files::style(&folder, self.style(a).as_deref())
            .map_err(|e| format!("its container couldn't be handed the operator's output style: {e}"))?;
        let cap = self.ctx.config.mork.context_cap();
        Ok(cap.map(|cap| ("AGY_CLI_AUTO_COMPACT_OVERRIDE".to_owned(), cap.to_string())))
    }

    pub(super) fn in_container(&self, id: &JobId) -> bool {
        self.state.jobs.get(id).is_some_and(|j| j.spec.container.is_some())
    }

    /// The container the job runs in, while Docker may still have it.
    pub(super) fn container_of(&self, id: &JobId) -> Option<&Container> {
        let name = &self.state.jobs.get(id)?.spec.container.as_ref()?.name;
        self.state.containers.get(name).filter(|c| c.phase != Phase::Gone)
    }

    /// Asks the container's Mini-Mork to run the turn or work, or go on with it: asked twice, it runs once.
    pub(super) fn ask_run(&self, id: &JobId) {
        let (Some(c), Some(job)) = (self.container_of(id), self.state.jobs.get(id)) else { return };
        let Some(within) = &job.spec.container else { return };
        if let Err(e) = self.hand_work(id).and_then(|()| self.hand_findings(id)) {
            return self.log(&format!("{id}: its container couldn't be handed what it needs: {e}"));
        }
        let run = Run {
            container: Recorded::of(c),
            job: self.job_dir(id).dir.display().to_string(),
            argv: job.spec.argv.clone(),
            env: within.env.clone(),
            live: job.spec.live.clone(),
            cwd: within.cwd.clone(),
        };
        self.ask_container(&c.name, Ask::Run(Box::new(run)));
    }

    /// A Mini-Mork that was just reached goes on with its container's turn.
    pub(super) fn follow_again(&self, name: &str) {
        let of = |j: &&Job| j.settled.is_none() && j.spec.container.as_ref().is_some_and(|c| c.name == name);
        for job in self.state.jobs.values().filter(of) {
            let dir = self.job_dir(&job.id);
            if dir.exists() && !dir.lock_held() && !dir.exit_path().exists() {
                self.ask_run(&job.id);
            }
        }
    }

    /// Has a turn outside a wall of this host, which has no end yet and nobody to follow it, followed again; false for any
    /// other.
    pub(super) fn reach_boxed(&mut self, id: &JobId, dir: &JobDir, claimed: bool) -> bool {
        if dir.exit_path().exists() {
            return false;
        }
        if self.in_sandbox(id) {
            self.take_over(id, dir, claimed);
            return true;
        }
        let contained = self.in_container(id);
        if contained {
            self.reach_turn(id, dir);
        }
        contained
    }

    /// Asks such a turn to end; false for any other, and for one of which nothing can run.
    pub(super) fn end_boxed(&mut self, id: &JobId, dir: &JobDir) -> bool {
        if self.in_container(id) && dir.exists() {
            self.end_container_turn(id, dir);
            return true;
        }
        self.in_sandbox(id) && self.end_sandbox_turn(id, dir)
    }

    // A turn that nobody follows: asked for again, unless it never began or can't go on.
    fn reach_turn(&mut self, id: &JobId, dir: &JobDir) {
        if clock::elapsed(self.live_of(id).spawned) < CLAIM_WAIT {
            return;
        }
        self.live_of(id).spawned = clock::instant();
        if self.state.jobs.get(id).is_some_and(|j| j.stop_requested) && self.end_container_turn(id, dir) {
            return;
        }
        // With no container left, what reached the host is all there will be.
        if self.container_of(id).is_none() {
            self.settle(id);
            return;
        }
        self.ask_run(id);
    }

    // Asks the turn to end; true when it is settled at once, as nothing of it began or ever will.
    fn end_container_turn(&mut self, id: &JobId, dir: &JobDir) -> bool {
        self.ask_end(id, dir, "");
        // INVARIANT: in this order. Whoever takes the lock from here on finds `end` before it makes a process.
        let began = !dir.end().exists() || dir.lock_held() || dir.container_turn().exists();
        if !began && !dir.exit_path().exists() {
            self.apply(&Event::JobEnded { id: id.clone(), end: JobEnd::Stopped });
            return true;
        }
        false
    }

    /// What is known to be lost of a turn that ran outside a wall of this host.
    pub(super) fn lost_of(&self, job: &Job, dir: &JobDir, exit: Option<&ExitRecord>) -> Option<String> {
        match (&job.spec.container, exit) {
            (None, _) => dir.turn().ok().flatten().and_then(|t| t.lost),
            (Some(_), Some(exit)) => exit.lost.clone(),
            (Some(c), None) => Some(format!("Docker no longer has the container {}", c.name)),
        }
    }
}

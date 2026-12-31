// Commands (1.5, 1.6): parsed strictly, their sender known by the socket, answered by id.
// Most go to `core`; reads, builds, pins and reloads are the engine's.

use std::sync::Arc;
use std::time::Duration;

use mork_core::decide::Event;
use mork_core::lifecycle::card_exact_or_lowercase;
use mork_core::reviews::reword::{self, FindingText, Words};
use mork_types::config::Config;
use mork_types::protocol::{ErrorBody, ErrorCode, Request};
use mork_types::state::{Job, ORCHESTRATOR, Sender, Settlement};
use mork_types::work::ActionFailure;
use mork_types::{Command, JobId};
use serde_json::{Value, json};

use super::composer::{self, Composed};
use super::{Engine, Phase};
use crate::jobs::folder::JobDir;
use crate::sockets::{Conn, Incoming};
use crate::{builds, clock};

fn err(code: ErrorCode, m: impl Into<String>) -> Result<Value, ErrorBody> {
    Err(ErrorBody::new(code, m))
}

fn history_bounds(before: Option<u64>, count: Option<u64>) -> (u64, u64) {
    (before.unwrap_or(u64::MAX), count.unwrap_or(100))
}

// Work jobs need purpose attribution; agent turns carry their card only in their owner key (fac-280).
fn job_card(j: &mork_types::state::Job) -> Option<&str> {
    j.purpose.as_ref().and_then(|p| p.card()).map(|c| c.as_str()).or_else(|| j.owner.as_str().split('/').next())
}

fn job_status(id: &str, kind: &str, settled: bool, settled_ms: Option<i64>, outcome: Option<&str>) -> Value {
    json!({"id": id, "kind": kind, "settled": settled, "settled_ms": settled_ms, "outcome": outcome})
}

fn loaded_job_status(j: &Job) -> Value {
    let outcome = j.settled.as_ref().map(|s| match s {
        Settlement::Applied => "applied",
        Settlement::Failed { .. } => "failed",
        Settlement::Cut => "cut",
        Settlement::Stopped => "stopped",
    });
    job_status(j.id.as_str(), j.kind.as_str(), j.settled.is_some(), j.settled_ms, outcome)
}

// Who a request counts as: its socket's sender, or a configured project's orchestrator on the operator's
// socket (fac-119, fac-244).
fn sent_as(sent_as: Option<&str>, from: Option<Sender>, config: &Config) -> Result<Sender, ErrorBody> {
    let Some(from) = from else {
        return Err(ErrorBody::new(ErrorCode::Refused, "this connection comes from no running job"));
    };
    let Some(name) = sent_as else { return Ok(from) };
    let Some(project) = name.strip_prefix(ORCHESTRATOR) else {
        let gone = if name == "pa" { ": the projects' orchestrators replaced the PA (fac-244)" } else { "" };
        let words = format!("`as` is `{ORCHESTRATOR}<project>` or nothing, not `{name}`{gone}");
        return Err(ErrorBody::new(ErrorCode::Invalid, words));
    };
    if from != Sender::Operator {
        let words = "`--as` is for the operator's socket: an agent always sends as itself";
        return Err(ErrorBody::new(ErrorCode::Refused, words));
    }
    if !config.projects.contains_key(project) {
        let words = format!("no project `{project}`: `--as {ORCHESTRATOR}<project>` names a configured project");
        return Err(ErrorBody::new(ErrorCode::Invalid, words));
    }
    Ok(Sender::Orchestrator(project.into()))
}

impl Engine {
    pub(super) fn incoming(&mut self, inc: Incoming) {
        match inc {
            Incoming::Request { conn, req, sender, job } => {
                let id = req.id;
                let piece = req.cmd.get("card.attach.file").is_some();
                if let Some(result) = self.request(&conn, req, sender, job) {
                    // Wherever a piece is refused, what came before it is only a part.
                    if piece && result.is_err() {
                        self.attaching.remove(&conn.id);
                    }
                    conn.answer(id, result);
                }
            }
            Incoming::Composer { conn, req, sender, job } => {
                let id = req.id;
                match composer::read(&self.state, req) {
                    Composed::Command(req) => self.incoming(Incoming::Request { conn, req, sender, job }),
                    Composed::Answer(answer) => conn.answer(id, answer),
                }
            }
            Incoming::Relayed { conn, req, by } => self.relayed(&conn, req, by),
            Incoming::Unread { conn } => {
                self.attaching.remove(&conn);
            }
            Incoming::Closed { conn } => {
                self.watchers.retain(|(c, _)| c.id != conn);
                self.hook_closed(conn);
                self.waiting_wakes_closed(conn);
                self.conn_closed(conn);
                self.door_closed(conn);
                self.uploads.remove(&conn);
                self.attaching.remove(&conn);
            }
        }
    }

    pub(super) fn request(
        &mut self,
        conn: &Arc<Conn>,
        req: Request,
        sender: Option<Sender>,
        job: Option<JobId>,
    ) -> Option<Result<Value, ErrorBody>> {
        let cmd = match Command::parse(&req.cmd) {
            Ok(c) => c,
            Err(inv)
                if sender == Some(Sender::Operator)
                    && (req.cmd.get("config.change").is_some() || req.cmd.get("config").is_some()) =>
            {
                return Some(err(
                    ErrorCode::Invalid,
                    super::settings::invalid_config_command(&req.cmd, inv, &self.settings_secrets()),
                ));
            }
            Err(inv) => return Some(err(ErrorCode::Invalid, inv.message)),
        };
        let from = match sent_as(req.sent_as.as_deref(), sender, &self.ctx.config) {
            Ok(from) => from,
            Err(e) => return Some(Err(e)),
        };
        // What the command reads of an ended card is taken in before any handler decides (fac-336).
        if !matches!(cmd, Command::HistoryJournal { .. }) {
            self.load_wanted(&Event::Command { from: from.clone(), cmd: cmd.clone() });
        }
        // `buzz` runs on every command before any handler, the engine's own included (3.6.3,
        // M3.20): a buzzed one goes to `core`, which refuses it and journals the buzz.
        if mork_core::decide::buzz::buzz(&self.state, &from, &cmd, self.ctx_now()).is_some() {
            let d = self.apply(&Event::Command { from, cmd });
            return Some(d.answer.unwrap_or_else(|| err(ErrorCode::Buzz, "buzzed")));
        }
        if let Err(e) = self.review_reply_words(&cmd) {
            return Some(Err(e));
        }
        let reload = matches!(cmd, Command::Reload { .. });
        if matches!(self.phase, Phase::Reloading { .. })
            && (cmd.acts_outward() || matches!(cmd, Command::Config {}))
            && !reload
        {
            return Some(err(ErrorCode::Reloading, "a reload is under way"));
        }
        self.dispatch(conn, req.id, cmd, from, job)
    }

    fn dispatch(
        &mut self,
        conn: &Arc<Conn>,
        id: u64,
        cmd: Command,
        from: Sender,
        job: Option<JobId>,
    ) -> Option<Result<Value, ErrorBody>> {
        Some(match cmd {
            Command::Watch { places, tail, full } => {
                if let Err(e) = self.reach(&from, places.iter().map(String::as_str)) {
                    return Some(Err(e));
                }
                return self.watch(conn, id, places, tail, full.unwrap_or(false), from == Sender::Operator);
            }
            Command::Hook {} => match &from {
                Sender::Orchestrator(project) => return self.hook(conn, id, &project.clone()),
                _ => err(ErrorCode::Refused, "`hook` is a project's orchestrator's"),
            },
            Command::Wakes {} => match &from {
                Sender::Orchestrator(project) => return self.wait_wakes(conn, id, project),
                _ => err(ErrorCode::Refused, "`wakes` is a project's orchestrator's"),
            },
            Command::History { place, before, count, turns, full } => self.reach(&from, [place.as_str()]).map(|()| {
                let bounds = history_bounds(before, count);
                self.history(&place, bounds, turns.unwrap_or(false), full.unwrap_or(false))
            }),
            Command::HistorySearch { words } => return self.history_search(conn, id, &from, words),
            cmd @ Command::HistoryJournal { .. } => return self.history_journal(conn, id, &from, cmd),
            Command::Status { jobs, all, card } => Ok(self.status(jobs, all, card.as_deref(), conn.origin)),
            Command::Tunnel { name, open } => self.tunnel_request(&name, open),
            Command::Config {} => self.config_answer(),
            Command::WebKey {} => self.web_key(),
            Command::ConfigChange { change } => self.config_change(&change),
            Command::Quality { project } => return self.quality(conn, id, project),
            Command::Usage {} => Ok(self.usage()),
            cmd @ (Command::Stance { .. } | Command::PoolReset { .. }) => self.pool_command(cmd, from, job.as_ref()),
            Command::Build { commit } => self.start_build(&commit, None),
            Command::Pin { commit } => self.pin_cmd(&commit, &from),
            Command::Reload { target } => self.reload_cmd(target.as_deref(), &from),
            cmd @ (Command::CardCreate { .. } | Command::CardChange { .. } | Command::CardClose { .. }) => {
                self.board_request(cmd, from)
            }
            cmd @ (Command::TestLease { .. } | Command::TestResume { .. } | Command::TestDone { .. }) => {
                return self.slot_request(conn, id, cmd, from);
            }
            Command::Door { target, op, params } => {
                return self.door_request(conn, id, super::door::Asked { target, op, params, from, job });
            }
            Command::DoorHelp { target } => self.door_help(target.as_deref()),
            Command::Preview { card, action } => {
                return self.preview_request(conn, id, card, action, false, from);
            }
            Command::Demo { card } => return self.preview_request(conn, id, card, None, true, from),
            other => self.carried(conn, other, from, job.as_ref()),
        })
    }

    fn web_key(&self) -> Result<Value, ErrorBody> {
        match crate::web::key::read(&self.opts.home.web_key()) {
            Ok(key) => Ok(json!({"web.key": {"key": key}})),
            Err(e) => err(ErrorCode::Refused, format!("the dashboard's key can't be read: {e}")),
        }
    }

    fn quality(&self, conn: &Arc<Conn>, id: u64, project: Option<String>) -> Option<Result<Value, ErrorBody>> {
        let path = self.store.path.clone();
        let conn = Arc::clone(conn);
        std::thread::spawn(move || {
            let answer = crate::store::Store::open_read_only(&path)
                .and_then(|store| store.quality_report(clock::now_ms(), project.as_deref()))
                .map(|report| json!(report))
                .map_err(|e| ErrorBody::new(ErrorCode::Refused, e.to_string()));
            conn.answer(id, answer);
        });
        None
    }

    // Core uses the same ID as the quota readings. The reply echoes the selector the caller sent.
    fn pool_command(&mut self, mut cmd: Command, from: Sender, job: Option<&JobId>) -> Result<Value, ErrorBody> {
        let name = cmd.name();
        let (Command::Stance { pool, .. } | Command::PoolReset { pool, .. }) = &mut cmd else {
            return err(ErrorCode::Invalid, "expected a quota pool command");
        };
        let key = super::usage::pool_key(&self.state, clock::now_ms(), self.claude_pools(), pool)
            .map_err(|why| ErrorBody::new(ErrorCode::Refused, why))?;
        let selector = std::mem::replace(pool, key);
        let mut answer = self.decided(cmd, from, job)?;
        answer[name]["pool"] = json!(selector);
        Ok(answer)
    }

    fn review_reply_words(&self, cmd: &Command) -> Result<(), ErrorBody> {
        check_review_reply_words(&self.state, &self.opts.home, &self.ctx.config, || self.settings_secrets(), cmd)
    }

    // `watch` and `history` read places within `history.journal`'s project scope.
    fn reach<'a>(&self, from: &Sender, places: impl IntoIterator<Item = &'a str>) -> Result<(), ErrorBody> {
        let mork = self.ctx.config.mork.project.as_ref();
        mork_core::views::journal::reach(&self.state, from, mork, places)
            .map_err(|why| ErrorBody::new(ErrorCode::Refused, why))
    }

    // A connection's watch replaces what it watched before: the window moves.
    fn watch(
        &mut self,
        conn: &Arc<Conn>,
        id: u64,
        places: Vec<String>,
        tail: Option<u64>,
        full: bool,
        operator: bool,
    ) -> Option<Result<Value, ErrorBody>> {
        // A former member may have closed with work of its own while its board card still looks runnable.
        let cards = places
            .iter()
            .filter_map(|place| mork_core::messages::places::card_of(&self.state, place))
            .filter_map(|id| self.state.cards.get(&id))
            .filter(|c| c.stage == mork_types::card::Stage::Closed)
            .flat_map(|c| c.carries.iter().map(|k| &k.id))
            .filter(|id| self.state.unloaded.cards.contains_key(*id))
            .cloned()
            .collect();
        self.load(&mork_core::state::unloaded::Wanted { cards, ..Default::default() });
        let watched = super::Watched::new(places.clone(), tail, full, operator);
        self.watchers.retain(|(c, _)| c.id != conn.id);
        self.watchers.push((Arc::clone(conn), watched.clone()));
        conn.answer(id, Ok(json!({"watch": {"places": places}})));
        self.send_views(conn, &watched);
        None
    }

    fn status(
        &self,
        jobs: Option<bool>,
        all: Option<bool>,
        card: Option<&str>,
        origin: crate::sockets::Origin,
    ) -> Value {
        let lines = mork_core::views::status::status_lines(&self.state);
        let mut status = json!({"lines": lines, "revision": self.state.revision});
        if origin == crate::sockets::Origin::Operator {
            status["web"] = match self.dashboard_port() {
                Ok(port) => json!({"port": port}),
                Err(why) => json!({"unavailable": why}),
            };
        }
        if jobs.unwrap_or(false) {
            status["jobs"] = json!(self.status_jobs(all.unwrap_or(false), card));
        }
        json!({"status": status})
    }

    // The live jobs; `all` adds the settled ones whose folders are still kept, which the doctor and
    // build wait need (fac-280).
    fn status_jobs(&self, all: bool, card: Option<&str>) -> Vec<Value> {
        let folders: std::collections::BTreeSet<String> = if all {
            std::fs::read_dir(self.opts.home.jobs())
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        } else {
            Default::default()
        };
        let mut out: Vec<Value> = self
            .state
            .jobs
            .values()
            .filter(|j| j.settled.is_none() || folders.contains(j.id.as_str()))
            .filter(|j| card.is_none_or(|c| job_card(j) == Some(c)))
            .map(loaded_job_status)
            .collect();
        // A kept folder's job the state doesn't hold, an ended card's (fac-336).
        let stored =
            folders.iter().filter(|f| card.is_none() && !self.state.jobs.contains_key(&JobId::new(f.as_str())));
        for id in stored {
            if let Ok(Some(job)) = self.store.job_seen(id) {
                out.push(job_status(id, &job.kind, job.settled_ms.is_some(), job.settled_ms, job.outcome.as_deref()));
            }
        }
        out
    }

    /// A build: asked for, or owed by a landing (`purpose`, kept on its job).
    pub(super) fn start_build(
        &mut self,
        commit: &str,
        purpose: Option<&mork_types::work::Purpose>,
    ) -> Result<Value, ErrorBody> {
        if matches!(purpose, Some(mork_types::work::Purpose::Build { contained: true, .. })) {
            builds::contained::section_stands(&self.ctx.config).map_err(|e| ErrorBody::new(ErrorCode::Refused, e))?;
        }
        let spec =
            builds::prepare(&self.ctx, commit, clock::now_ms()).map_err(|e| ErrorBody::new(ErrorCode::Refused, e))?;
        let id = spec.id.clone();
        let mut job = super::pump::job_of(spec, String::new(), Default::default());
        job.purpose = purpose.cloned();
        self.apply(&Event::JobRecorded { job: Box::new(job) });
        let Some(recorded) = self.state.jobs.get(&id) else {
            return Err(ErrorBody::new(ErrorCode::Refused, "the build couldn't be recorded"));
        };
        let commit = builds::commit_of(&recorded.spec);
        self.launch(&id);
        Ok(json!({"build": {"job": id.as_str(), "commit": commit}}))
    }

    // A pin is checked as a reload is (1.8.6.1).
    pub(super) fn refusal(&self, commit: &str) -> Result<String, builds::BuildError> {
        let unsettled = builds::unsettled(&self.state);
        let under_way = matches!(self.phase, Phase::Reloading { .. });
        builds::check_target(&self.opts.home, &self.ctx.config, commit, self.store.version, &unsettled, under_way)
    }

    fn pin_cmd(&mut self, commit: &str, from: &Sender) -> Result<Value, ErrorBody> {
        let full = self.refusal(commit).map_err(|e| ErrorBody::new(ErrorCode::Refused, e.to_string()))?;
        builds::write_pin(&self.opts.home, &full, &from.label())
            .map_err(|e| ErrorBody::new(ErrorCode::Refused, e.to_string()))?;
        Ok(json!({"pin": {"commit": full}}))
    }

    fn reload_cmd(&mut self, target: Option<&str>, from: &Sender) -> Result<Value, ErrorBody> {
        if matches!(self.phase, Phase::Reloading { .. }) {
            return err(ErrorCode::Refused, "another reload is under way");
        }
        let target = match target.map(str::to_owned).or_else(|| builds::pin(&self.opts.home)) {
            Some(t) => t,
            None => return err(ErrorCode::Refused, "nothing is pinned, and no target was given"),
        };
        let full = match self.refusal(&target) {
            Ok(f) => f,
            Err(e) => return err(ErrorCode::Refused, e.to_string()),
        };
        // The target moves the shortcut as it starts: refused here, while this app can carry on.
        if let Err(e) = builds::check_shortcut() {
            return err(ErrorCode::Refused, e.to_string());
        }
        if let Some(why) = self.sandbox_reload_refusal() {
            return err(ErrorCode::Refused, why);
        }
        if let Err(e) = builds::check_target_config(&self.opts.home, &full, self.shared.has_access()) {
            return err(ErrorCode::Refused, e.to_string());
        }
        let id = crate::random::uuid().map_err(|e| ErrorBody::new(ErrorCode::Refused, e.to_string()))?;
        // A tenth of a second at least before the exec, for the watchers' writers to send this
        // answer and the views that show the reload (5.1.3, M4.14).
        self.phase = Phase::Reloading {
            target: full.clone(),
            id: id.clone(),
            at: clock::instant() + Duration::from_millis(100),
            who: from.label(),
        };
        self.publish();
        Ok(json!({"reload": {"target": full, "id": id}}))
    }

    pub(super) fn job_dir(&self, id: &JobId) -> JobDir {
        JobDir::new(self.opts.home.job(id.as_str()))
    }
}

fn check_review_reply_words(
    state: &mork_core::state::State,
    home: &crate::paths::Home,
    config: &Config,
    secrets: impl FnOnce() -> crate::secrets::Secrets,
    cmd: &Command,
) -> Result<(), ErrorBody> {
    match cmd {
        Command::Answer { card, text, .. } | Command::Resolve { card, dropped: Some(text), .. }
            if card_exact_or_lowercase(state, card).is_some_and(|c| c.pr.is_some()) =>
        {
            super::act_forge::check_words(home, config, &secrets(), text, "the reply on the PR")
                .map_err(|failure| review_words_error("reply", failure))
        }
        Command::Reword { card, n, summary, proof } => {
            let words = Words { summary: summary.as_deref(), proof: proof.as_deref() };
            let Ok((_, text)) = reword::replacement(state, card, *n, &words) else { return Ok(()) };
            check_reword(home, config, &secrets(), &text).map_err(|failure| review_words_error("finding", failure))
        }
        _ => Ok(()),
    }
}

fn check_reword(
    home: &crate::paths::Home,
    config: &Config,
    secrets: &crate::secrets::Secrets,
    text: &FindingText<'_>,
) -> Result<(), ActionFailure> {
    let check = |part| super::act_forge::outward_hit(home, config, secrets, part);
    let body = text.body();
    let Some(hit) = check(&body) else { return Ok(()) };
    let summary = check(text.summary.trim()).as_ref() == Some(&hit);
    let proof = check(text.proof.trim()).as_ref() == Some(&hit);
    let at = match (summary, proof) {
        (true, false) => "the finding's summary",
        (false, true) => "the finding's proof",
        (true, true) => "both the finding's summary and its proof",
        (false, false) => "the text spanning the finding's summary and proof",
    };
    Err(hit.at(at))
}

fn review_words_error(what: &str, failure: ActionFailure) -> ErrorBody {
    let (code, words) = match failure {
        ActionFailure::Leak { words } => (ErrorCode::Leak, words),
        ActionFailure::Internals { words } => (ErrorCode::Internals, words),
        other => (ErrorCode::Refused, format!("{other:?}")),
    };
    ErrorBody::new(code, format!("Reword the {what}: {words}; nothing was recorded."))
}

//! `fresh` (fac-25): an agent's session ended and a new one started in its stead, at its next
//! turn, with the startup's material and a line naming the session it replaces.

use mork_types::card::Mode;
use mork_types::reply::Role;
use mork_types::state::{Agent, AgentStatus, Fresh, Owed, Sender};
use mork_types::{AgentKey, SessionId};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::messages::places::{self, MAIN};
use crate::post::Poster;
use crate::state::{Change, State};

/// A boundary wake (a builder's fix or join, a review seat's later round) starts fresh from a stale session, or as
/// `planned`, its prepared job's choice (true: resumes), says. Only the wake reading a fix or join consumes it.
pub(super) fn at_boundary(state: &State, a: &mut Agent, ctx: Ctx<'_>, planned: Option<bool>) {
    if !matches!(a.owed, Some(Owed::Wake)) {
        return;
    }
    let fix_or_join = a.fix_or_join.take();
    let builder = match a.role {
        Role::Builder => {
            let Some(card) = fix_taken(state, a, fix_or_join) else { return };
            Some(card)
        }
        Role::Foreman | Role::Reviewer if later_round(state, a) => None,
        Role::Foreman | Role::Reviewer | Role::Researcher => return,
    };
    // The session the last deliverable's rollover started saw none of the earlier ones.
    let partial =
        builder.is_some_and(|c| c.plan.as_ref().is_some_and(|p| p.deliverables.len() > 1) && !a.ran.took_fix_or_join);
    let new_session = planned.map_or_else(|| partial || stale(ctx, a), |resumed| !resumed);
    if super::prompt::resumes(a) && new_session {
        let fresh = Fresh {
            replaces: a.session.clone(),
            by: Sender::Engine.label(),
            at: ctx.now,
            pending: false,
            vendor: None,
        };
        replace(state, a, fresh);
    }
    // Whichever session takes the fix or join, resumed or new, has seen the whole change.
    if builder.is_some() {
        a.ran.took_fix_or_join = true;
    }
}

// A full card whose builder's wake reads the fix or join it was asked.
fn fix_taken<'a>(state: &'a State, a: &Agent, fix_or_join: Option<u64>) -> Option<&'a mork_types::card::Card> {
    let card = state.cards.get(a.place.as_str()).filter(|c| c.mode == Mode::Full)?;
    fix_or_join.filter(|seq| *seq >= a.seen).map(|_| card)
}

// A review card's room foreman or reviewer whose wake is its first since a later round was asked.
fn later_round(state: &State, a: &Agent) -> bool {
    let reviewer = a.role == Role::Reviewer && super::children::is_child(a);
    let foreman = a.role == Role::Foreman && a.parent.is_none() && state.cards.contains_key(a.place.as_str());
    if !reviewer && !foreman {
        return false;
    }
    let Some(card) = places::card_of(state, &a.place).and_then(|id| state.cards.get(&id)) else { return false };
    let open = card.review.as_deref().filter(|_| card.mode == Mode::Review).and_then(|r| r.open());
    open.is_some_and(|r| r.n > 1 && r.asked.is_some_and(|asked| asked >= a.seen))
}

// Its prompt cache is cold (no recorded last turn counts as cold), it compacted, or it is past the percentage.
fn stale(ctx: Ctx<'_>, a: &Agent) -> bool {
    !super::cache::warm(ctx.config, a, false, ctx.now) || a.ran.compacted || above_threshold(ctx.config, a)
}

fn above_threshold(config: &mork_types::config::Config, a: &Agent) -> bool {
    let percent = config.mork.fresh_context_percent;
    let Some(context) = super::costs::stored_context(config, a) else { return false };
    percent > 0
        && context
            .window
            .is_some_and(|window| u128::from(context.used) * 100 > u128::from(window) * u128::from(percent))
}

/// `fresh <agent>`: an agent key (`ex-550/builder`), whoever sends it (3.6.3).
/// A turn running ends in the old session; the next starts the new one.
pub(super) fn fresh(state: &State, from: &Sender, name: &str, ctx: Ctx<'_>) -> Decision {
    let name = name.trim();
    if name.is_empty() {
        return Decision::refused("name the agent: `fresh ex-550/builder`");
    }
    let key = if name.contains('/') { AgentKey::new(name) } else { AgentKey::new(format!("{MAIN}/{name}")) };
    let Some(agent) = state.agents.get(&key) else {
        let hint = if name.contains('/') { String::new() } else { format!(": a card's agent is `<card>/{name}`") };
        return Decision::refused(format!("no agent `{key}`{hint}"));
    };
    if agent.session.is_none() && !agent.session_started {
        return Decision::refused(format!("`{key}` has no session to replace"));
    }
    let running = state.jobs.values().any(|j| j.owner == key && j.settled.is_none());
    let by = match from {
        Sender::Agent(k) => k.as_str().to_owned(),
        Sender::Operator | Sender::Engine => "operator".to_owned(),
        Sender::Orchestrator(_) | Sender::Pa => from.label(),
    };
    let f = Fresh { replaces: agent.session.clone(), by, at: ctx.now, pending: running, vendor: None };
    let mut a = agent.clone();
    if running {
        a.fresh = Some(f);
    } else {
        replace(state, &mut a, f);
    }
    let card = places::card_of(state, &a.place);
    let mut d = Decision::ok(json!({"fresh": {"agent": key.as_str(), "replaces": agent.session, "pending": running}}));
    d.journal(
        "fresh",
        card.as_ref().map(|c| c.as_str()),
        json!({"agent": key.as_str(), "replaces": agent.session, "pending": running}),
    );
    d.changes.push(Change::PutAgent(a));
    d
}

/// Starts the seat a new session for its next turn: at once, or once a turn of its old session still running ends.
pub(crate) fn renew(p: &Poster<'_>, a: &mut Agent, now: i64) {
    let running =
        p.state.jobs.values().any(|j| {
            j.owner == a.key && j.purpose.is_none() && j.settled.is_none() && p.ending.as_ref() != Some(&j.id)
        });
    let f = Fresh { replaces: a.session.clone(), by: Sender::Engine.label(), at: now, pending: running, vendor: None };
    if running {
        a.fresh = Some(f);
    } else {
        replace(p.state, a, f);
    }
}

/// The session is replaced: the next turn starts a new one. A retry or a correction owed for the
/// old one becomes a fresh turn, its news given back, since its prompt was the old session's.
pub(crate) fn replace(state: &State, a: &mut Agent, f: Fresh) {
    if let Some(of) = super::ends::owed_correction(a) {
        super::ends::give_back(state, a, &of);
    }
    // The new session read none of its news.
    a.missed.clear();
    a.session = None;
    a.session_started = false;
    a.needs_specification = false;
    a.held.clear();
    a.last_prompt = None;
    a.context = None;
    a.last_turn_ms = None;
    a.ran = Default::default();
    if matches!(a.owed, Some(Owed::Retry { .. } | Owed::Continue { .. } | Owed::Correction { .. })) {
        reread(a);
    }
    a.fresh = Some(Fresh { pending: false, ..f });
}

/// Owes a fresh turn that rereads its last turn's news with all since: a wake kept for after that turn is part of it,
/// and no verdict or step that covers only the later reports may drop it.
pub(super) fn reread(a: &mut Agent) {
    a.owed = Some(Owed::Wake);
    super::turns::rewind_news(a);
    a.wake_after = false;
    a.report_round = None;
    a.completion_wake = false;
    a.build_wake = false;
}

/// A message restarts a seat stopped between turns: the plain retry or correction it kept joins the message in one
/// fresh turn. A retry noted as cut or failed part-way, and a continuation, run first: a fresh turn would lose that.
pub(crate) fn join_kept(state: &State, a: &mut Agent) {
    let plain = match &a.owed {
        Some(Owed::Correction { .. }) => true,
        Some(Owed::Retry { prompt, .. }) => matches!(super::turns::retry_notes(prompt), (false, false, _)),
        _ => false,
    };
    let between = a.paused && matches!(a.status, AgentStatus::Idle | AgentStatus::Waiting { .. });
    if !plain || !between || a.retiring.is_some() {
        return;
    }
    if let Some(of) = super::ends::owed_correction(a) {
        super::ends::give_back(state, a, &of);
    }
    reread(a);
}

/// A turn ended: a `fresh` waiting for it replaces the session it ran in, after its reply moved the card.
pub(crate) fn turn_ended(p: &Poster<'_>, a: &mut Agent) {
    if let Some(f) = a.fresh.clone().filter(|f| f.pending) {
        let replaces: Option<SessionId> = a.session.clone().or(f.replaces.clone());
        replace(p.state, a, Fresh { replaces, ..f });
    }
}

/// The new session started: its start said what it replaces, once.
pub(super) fn started(a: &mut Agent) {
    if a.fresh.as_ref().is_some_and(|f| !f.pending) {
        a.fresh = None;
    }
}

/// Whether a turn failed for its CLI not finding the session it resumes (fac-140): Claude's words
/// for it, Codex's, or the engine's for agy's.
pub fn session_missing(words: &str) -> bool {
    let missing =
        ["No conversation found with session ID", "no rollout found for thread id", "agy found no conversation"];
    missing.iter().any(|w| words.contains(w))
}

/// An error ask's words for a session its CLI can't find, in place of the CLI's own.
pub(super) fn missing(a: &Agent) -> String {
    let session = a.session.as_ref().map_or_else(String::new, |s| format!(" `{s}`"));
    let cli = a.choice.as_ref().map_or("its CLI", |c| super::models::cli_name(c.cli));
    format!(
        "{} can't go on: {cli} can't find its session{session}. `fresh` starts it a new session on {cli}, which \
         reads the card first; `resume` then runs its turn.",
        a.key
    )
}

/// The line a fresh session's start gives: the session it replaces, and where its turns are.
pub(super) fn line(a: &Agent) -> Option<String> {
    let f = a.fresh.as_ref().filter(|f| !f.pending)?;
    let (y, mo, d, h, mi, _) = crate::state::names::civil_from_ms(f.at);
    let old = f.replaces.as_ref().map_or_else(|| "the session before".to_owned(), |s| format!("session `{s}`"));
    let at = format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02} UTC");
    let place = format!("{}'s conversation", a.place);
    let how = match f.vendor {
        Some(cli) => format!("{}'s switch to {}", f.by, super::models::cli_name(cli)),
        None => format!("`fresh` from {}", f.by),
    };
    Some(format!(
        "This session is fresh: it replaces {old}, which {how} ended at {at}. Its turns are in {place}, before then."
    ))
}

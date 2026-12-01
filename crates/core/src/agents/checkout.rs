//! A full card keeps a writer until its checkout has been captured after the turn.

use mork_types::action::{ActionStatus, ActionWhat};
use mork_types::card::{BuilderDelivery, Card, Mode, Stage};
use mork_types::plan::BuildQuestion;
use mork_types::reply::Role;
use mork_types::state::{Agent, Job, Owed, Sender};
use mork_types::work::Purpose;
use mork_types::{AgentKey, CardId};

use crate::decide::Intent;
use crate::messages::requests::agent_of;
use crate::post::Poster;
use crate::state::State;

fn owns(key: &AgentKey, card: &CardId) -> bool {
    key.as_str().split_once('/').is_some_and(|(owner, _)| owner == card.as_str())
}

fn bundle(w: &Purpose, card: &CardId) -> bool {
    matches!(w, Purpose::Bundle { card: id, refresh: None, .. } if id == card)
}

pub(crate) fn capture_pending(state: &State, card: &CardId) -> bool {
    state.owed_work.values().any(|w| bundle(w, card))
        || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(|w| bundle(w, card)))
        || state.actions.values().any(|a| {
            !a.cancelled
                && matches!(a.status, ActionStatus::Pending | ActionStatus::Started)
                && matches!(&a.what, ActionWhat::Take { card: id, .. } if id == card)
        })
}

fn active_writer(state: &State, card: &CardId, except: &AgentKey) -> bool {
    state.jobs.values().any(|j| j.checkout_writer && j.settled.is_none() && &j.owner != except && owns(&j.owner, card))
}

fn other_writer(state: &State, card: &CardId, except: &AgentKey) -> bool {
    active_writer(state, card, except)
        || state.agents.values().any(|a| {
            a.owed.is_some()
                && &a.key != except
                && owns(&a.key, card)
                && super::seats::last_job(state, &a.key).is_some_and(|j| owed_retry(a, j))
        })
}

fn owed_retry(a: &Agent, job: &Job) -> bool {
    job.checkout_writer
        && (matches!(a.owed, Some(Owed::Retry { .. } | Owed::Correction { .. }))
            || (matches!(a.owed, Some(Owed::Wake))
                && job.interrupted
                && job.settled == Some(mork_types::state::Settlement::Stopped)))
}

/// A builder's build turn requires the checkout. A foreman can still take a read-only turn.
pub(crate) fn launchable(state: &State, a: &Agent) -> bool {
    if a.retiring.is_some() {
        return true;
    }
    let Some(c) = crate::memory::seat_card(state, &a.key) else { return a.role != Role::Builder };
    match a.role {
        Role::Builder => {
            c.stage != Stage::Build
                || assignment(state, c, a).is_none()
                || (writes(state, a) && (retrying(state, a) || !handoff_due(state, c)))
        }
        Role::Foreman if crate::lifecycle::mock::open(c) => !active_writer(state, &c.id, &a.key),
        Role::Foreman if corrects_submission(c, a) => writes(state, a),
        Role::Foreman | Role::Researcher | Role::Baseline | Role::Reviewer | Role::Echo | Role::Side | Role::Judge => {
            true
        }
    }
}

// The correction of a submission needs the same write access as the reply it replaces.
fn corrects_submission(c: &Card, a: &Agent) -> bool {
    c.mode == Mode::Full
        && c.assignment.is_none()
        && matches!(c.stage, Stage::Build | Stage::Checks | Stage::Ready | Stage::Merging)
        && matches!(&a.owed, Some(Owed::Correction { submission: true, .. }))
}

fn retrying(state: &State, a: &Agent) -> bool {
    super::seats::last_job(state, &a.key).is_some_and(|job| owed_retry(a, job))
}

fn handoff_due(state: &State, c: &Card) -> bool {
    let target = agent_of(&c.id, Role::Foreman);
    state.agents.get(&target.key).is_some_and(|a| {
        let waking = matches!(a.owed, Some(Owed::Wake)) || a.wake_after;
        !a.paused && (!c.builder_handoff.is_empty() || (waking && !a.builder_news.is_empty()))
    })
}

fn assignment(state: &State, c: &Card, a: &Agent) -> Option<u64> {
    let work = c.assignment.as_ref().filter(|w| w.builder == a.key && w.reported.is_none())?;
    let previous = || super::seats::last_job(state, &a.key);
    let seq = match a.owed.as_ref()? {
        Owed::Wake if a.seen <= work.request || work.question.is_some_and(|q| answered(state, a, q)) => {
            Some(work.request)
        }
        Owed::Wake => previous().filter(|j| owed_retry(a, j)).and_then(|j| j.assignment_request),
        Owed::Retry { .. } => previous().and_then(|j| j.assignment_request),
        Owed::Correction { of, .. } => state.jobs.get(of).and_then(|j| j.assignment_request),
        Owed::Survey | Owed::Lesson => None,
    };
    seq.filter(|seq| *seq == work.request)
}

fn answered(state: &State, a: &Agent, question: BuildQuestion) -> bool {
    let BuildQuestion::Asked(question) = question else { return true };
    state.messages.iter().rev().take_while(|m| m.seq > question && m.seq >= a.seen).any(|m| {
        m.place == a.place
            && matches!(&m.from, Sender::Agent(key) if Some(key) == a.parent.as_ref())
            && m.intent == Some(mork_types::reply::Intent::Response)
            && super::prompt::eligible(a, m, true)
    })
}

pub(crate) fn resume_after_live_answer(p: &mut Poster<'_>, who: &crate::messages::places::Who) {
    let Some(mut c) = crate::messages::places::card_of(p.state, &who.place).and_then(|id| p.card(&id)) else { return };
    let Some(work) = c.assignment.as_mut().filter(|w| w.builder == who.key && w.reported.is_none()) else { return };
    if matches!(work.question, Some(BuildQuestion::Asked(_))) {
        work.question = Some(BuildQuestion::AnsweredDuringReadOnlyTurn);
        p.put_card(c);
        p.wake(who, &Sender::Engine);
    }
}

/// Whether this full-card turn receives the writable checkout mount.
pub fn writes(state: &State, a: &Agent) -> bool {
    let Some(c) = crate::memory::seat_card(state, &a.key) else { return false };
    let room_foreman = a.role == Role::Foreman && a.place.as_str() == c.id.as_str();
    let building =
        c.stage == Stage::Build || (room_foreman && matches!(c.stage, Stage::Checks | Stage::Ready | Stage::Merging));
    c.mode == Mode::Full
        && building
        && !crate::lifecycle::mock::open(c)
        && ((a.role == Role::Builder && assignment(state, c, a).is_some()) || (room_foreman && c.assignment.is_none()))
        && a.retiring.is_none()
        && !capture_pending(state, &c.id)
        && !other_writer(state, &c.id, &a.key)
}

pub(super) fn starting(p: &mut Poster<'_>, agent: &Agent, job: &mut Job) {
    if !job.checkout_writer || agent.role != Role::Builder {
        return;
    }
    let Some(mut c) = crate::memory::seat_card(p.state, &agent.key).and_then(|c| p.card(&c.id)) else { return };
    job.assignment_request = assignment(p.state, &c, agent);
    if let Some(work) = c.assignment.as_mut() {
        if work.start.is_none() {
            work.start.clone_from(&job.checkout_start);
        }
        if matches!(agent.owed, Some(Owed::Wake)) && work.question.is_some_and(|q| answered(p.state, agent, q)) {
            work.question = None;
        }
        p.put_card(c);
    }
}

pub(super) fn notice(state: &State, a: &Agent) -> &'static str {
    if !crate::memory::seat_card(state, &a.key).is_some_and(|c| {
        a.role == Role::Foreman
            && a.place.as_str() == c.id.as_str()
            && c.stage == Stage::Build
            && !crate::lifecycle::mock::open(c)
            && !writes(state, a)
    }) {
        return "";
    }
    "This turn has a read-only checkout. Coordinate the assignment and verify the captured work. Submit the completed card from a writable turn.

"
}

pub(crate) fn settled(p: &mut Poster<'_>, job: &Job) {
    if !job.checkout_writer {
        return;
    }
    let Some(c) = crate::memory::seat_card(p.state, &job.owner).and_then(|c| p.card(&c.id)) else { return };
    if c.stage == Stage::Brief || !c.stage.is_live() {
        return;
    }
    p.intent(Intent::StartJob {
        purpose: Purpose::Bundle {
            card: c.id,
            base_in: None,
            recover: None,
            refresh: None,
            writer: Some(job.id.clone()),
        },
    });
}

pub(super) fn hold_delivery(p: &mut Poster<'_>, mut c: Card, job: &Job, seq: u64, completion: bool, question: bool) {
    if let Some(work) =
        c.assignment.as_mut().filter(|w| Some(w.request) == job.assignment_request && w.builder == job.owner)
    {
        if completion {
            work.reported = Some(job.id.clone());
            work.captured = None;
        } else if question {
            work.question = Some(BuildQuestion::Asked(seq));
        }
    }
    c.builder_handoff.push(BuilderDelivery { seq, completion });
    p.put_card(c);
}

pub(crate) fn release_handoffs(p: &mut Poster<'_>) {
    for c in p.state.cards.values().filter(|c| !c.builder_handoff.is_empty()) {
        let target = agent_of(&c.id, Role::Foreman);
        if c.stage.is_live() && (capture_pending(p.state, &c.id) || other_writer(p.state, &c.id, &target.key)) {
            continue;
        }
        let Some(mut c) = p.card(&c.id) else { continue };
        let pending = std::mem::take(&mut c.builder_handoff);
        if c.stage.is_live() {
            let completion = pending.iter().all(|m| m.completion);
            if super::children::builder_news(p, &target, pending.into_iter().map(|m| m.seq)) {
                super::children::wake_for_child(p, &target, &Sender::Engine, None, completion);
            }
        }
        p.put_card(c);
    }
}

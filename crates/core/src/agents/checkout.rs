//! A full card's builder writes its checkout from its plan's approval on, one writer at a time, until its head has been
//! captured after the turn.

use mork_types::action::{ActionStatus, ActionWhat};
use mork_types::card::{Card, Mode, Stage};
use mork_types::reply::Role;
use mork_types::state::{Agent, Job, Owed};
use mork_types::work::Purpose;
use mork_types::{AgentKey, CardId};

use crate::decide::Intent;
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

// The card's own builder in its room, past the approval of its plan.
fn building(c: &Card, a: &Agent) -> bool {
    c.mode == Mode::Full
        && a.role == Role::Builder
        && a.place.as_str() == c.id.as_str()
        && matches!(c.stage, Stage::Build | Stage::Checks | Stage::Ready | Stage::Merging)
}

/// A full card's builder waits while its head is captured: a turn then could only read the checkout, and could race the
/// capture's rollover into a fresh session. A reopened mock's turn waits for any other writer to finish.
pub(crate) fn launchable(state: &State, a: &Agent) -> bool {
    if a.retiring.is_some() {
        return true;
    }
    let Some(c) = crate::memory::seat_card(state, &a.key) else { return true };
    if !building(c, a) {
        return true;
    }
    if crate::lifecycle::mock::open(c) {
        return !active_writer(state, &c.id, &a.key);
    }
    !capture_pending(state, &c.id) && (!corrects_submission(c, a) || writes(state, a))
}

// The correction of a submission needs the same write access as the reply it replaces.
fn corrects_submission(c: &Card, a: &Agent) -> bool {
    matches!(&a.owed, Some(Owed::Correction { submission: true, .. })) && building(c, a)
}

/// Whether this full-card turn receives the writable checkout mount.
pub fn writes(state: &State, a: &Agent) -> bool {
    let Some(c) = crate::memory::seat_card(state, &a.key) else { return false };
    building(c, a)
        && !crate::lifecycle::mock::open(c)
        && a.retiring.is_none()
        && !capture_pending(state, &c.id)
        && !other_writer(state, &c.id, &a.key)
}

/// A writable turn's end captures the checkout's head.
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

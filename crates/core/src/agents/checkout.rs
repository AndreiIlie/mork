//! A full card's builder writes its checkout from its plan's approval on, one writer at a time, until its head has been
//! captured after the turn.

use mork_types::CardId;
use mork_types::action::{Action, ActionStatus, ActionWhat};
use mork_types::card::{Card, Mode, Stage};
use mork_types::reply::Role;
use mork_types::state::{Agent, Job};
use mork_types::work::Purpose;

use crate::container::clones;
use crate::decide::Intent;
use crate::post::Poster;
use crate::state::State;

fn bundle(w: &Purpose, card: &CardId) -> bool {
    matches!(w, Purpose::Bundle { card: id, refresh: None, .. } if id == card)
}

// A failed head bundle leaves the checkout uncaptured; a failed join import doesn't, and its fix request still runs.
fn failed_capture(w: &Purpose, card: &CardId) -> bool {
    matches!(w, Purpose::Bundle { base_in: None, .. }) && bundle(w, card)
}

pub(crate) fn capture_pending(state: &State, card: &CardId) -> bool {
    state.owed_work.values().any(|w| bundle(w, card))
        || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(|w| bundle(w, card)))
        || state.cards.get(card).is_some_and(|c| c.failed_job.as_ref().is_some_and(|w| failed_capture(w, card)))
        || state.actions.values().any(|a| taking(a, card))
}

fn taking(a: &Action, card: &CardId) -> bool {
    !a.cancelled
        && !a.withdrawn
        && matches!(a.status, ActionStatus::Pending | ActionStatus::Started | ActionStatus::Held)
        && matches!(&a.what, ActionWhat::Take { card: id, .. } if id == card)
}

/// Whether a stopped turn of the card's builder or its capture, this decision's included, may still bring a newer head.
pub(crate) fn head_coming(p: &Poster<'_>, card: &CardId) -> bool {
    let of = |j: &Job| crate::memory::seat_card(p.state, &j.owner).is_some_and(|c| c.id == *card);
    let stopping = |j: &Job| j.settled.is_none() && j.stop_requested && j.checkout_writer && of(j);
    p.state.jobs.values().any(stopping)
        || crate::queue::refresh::pending(p, |w| bundle(w, card))
        || p.all_actions().any(|a| taking(a, card))
}

// The card's own builder in its room, past the approval of its plan.
fn building(c: &Card, a: &Agent) -> bool {
    c.mode == Mode::Full
        && a.role == Role::Builder
        && a.place.as_str() == c.id.as_str()
        && matches!(c.stage, Stage::Build | Stage::Checks | Stage::Ready | Stage::Merging)
}

/// A full card's builder waits while its head is captured: a turn then could only read the checkout, and could race the
/// capture's rollover into a fresh session.
pub(crate) fn launchable(state: &State, a: &Agent) -> bool {
    let Some(c) = crate::memory::seat_card(state, &a.key) else { return true };
    a.retiring.is_some() || !building(c, a) || !capture_pending(state, &c.id)
}

/// Whether this full-card turn receives the writable checkout mount.
pub fn writes(state: &State, a: &Agent) -> bool {
    let Some(c) = crate::memory::seat_card(state, &a.key) else { return false };
    building(c, a) && c.gates.opening.is_none() && a.retiring.is_none() && !capture_pending(state, &c.id)
}

/// A writable turn's end captures the checkout's head.
pub(crate) fn settled(p: &mut Poster<'_>, job: &Job) {
    clones::turn_ended(p, job);
    // With its container gone, what it wrote since the last capture is gone too.
    if !job.checkout_writer || clones::is_gone(p.state, &job.owner) {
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
            pushed: false,
        },
    });
}

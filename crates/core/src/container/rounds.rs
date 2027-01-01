//! The review of a container card: which round each of its seats' clones belongs to, which foreman a round waits for,
//! and what follows once a clone stands at its round's commit. Only findings' folders are ever read back from one.

use mork_types::card::{Card, Mode};
use mork_types::container::Container;
use mork_types::reply::Role;
use mork_types::review::{Review, Round};
use mork_types::state::{Agent, AgentStatus};
use mork_types::work::Cloned;
use mork_types::{AgentKey, CardId, Sha};
use serde_json::json;

use super::{clones, of_seat, put};
use crate::agents::closing;
use crate::decide::Ctx;
use crate::messages::requests;
use crate::post::Poster;
use crate::state::State;

/// Whether the card is a review each of whose seats has a clone of its own: not one that ended on the host.
pub fn reviews(card: &Card) -> bool {
    clones::owns(card) && card.mode == Mode::Review
}

/// The agent key of `card`'s review foreman.
pub fn foreman(card: &CardId) -> AgentKey {
    requests::agent_of(card, Role::Foreman).key
}

/// The round every clone of the review belongs to: its latest, whatever became of it.
pub(super) fn latest(card: &Card) -> Option<&Round> {
    card.review.as_deref().filter(|_| reviews(card))?.rounds.last()
}

/// The commit and the round that a review seat's clone has yet to be made at. Either may change alone: a round not
/// asked yet takes a newer commit, and a new round may read the same one.
pub(super) fn lacks(card: &Card, c: &Container) -> Option<(Sha, Option<u32>)> {
    let r = latest(card)?;
    let there = c.stands.as_ref() == Some(&r.commit) && c.round == Some(r.n);
    (!there).then(|| (r.commit.clone(), Some(r.n)))
}

fn waits(card: &Card) -> bool {
    let open = card.review.as_deref().and_then(Review::open);
    reviews(card) && card.stage.is_live() && !card.paused && open.is_some_and(|r| r.asked.is_none())
}

fn free(a: &Agent) -> bool {
    !a.paused && closing::kept(a) && !matches!(a.status, AgentStatus::Working { .. } | AgentStatus::Cut)
}

/// The foremen whose round is asked once their clone stands at its commit: no turn of theirs is owed before that.
pub(super) fn asking(state: &State) -> impl Iterator<Item = &Agent> {
    let foremen = state.cards.values().filter(|c| waits(c)).filter_map(|c| state.agents.get(&foreman(&c.id)));
    foremen.filter(|a| free(a))
}

/// Whether the seat is such a foreman, as this decision leaves it and its card.
pub(super) fn asks(p: &Poster<'_>, card: &CardId, a: &Agent) -> bool {
    a.key == foreman(card) && free(a) && p.card(card).is_some_and(|c| waits(&c))
}

/// A round was opened. Its request waits for the foreman's clone, so a foreman whose turn failed or was stopped is
/// started for that.
pub(crate) fn opened(p: &mut Poster<'_>, rc: &Card) {
    let stopped = |a: &Agent| a.paused && !matches!(a.status, AgentStatus::Working { .. } | AgentStatus::Cut);
    let Some(mut a) = p.agent(&foreman(&rc.id)).filter(|a| waits(rc) && stopped(a)) else { return };
    if !super::gone(p.state, &a) {
        a.paused = false;
        // One stopped while it waited for a limit keeps that wait.
        if !matches!(a.status, AgentStatus::Waiting { .. }) {
            a.status = AgentStatus::Idle;
        }
        p.put_agent(a);
    }
}

/// A review seat's clone was made at `cloned.at` for round `n`. The foreman's brings the round's request.
pub(crate) fn made(p: &mut Poster<'_>, card: Card, (key, n): (&AgentKey, u32), cloned: &Cloned, ctx: Ctx<'_>) {
    let Some(c) = p.state.agents.get(key).and_then(|a| of_seat(p.state, a)).cloned() else { return };
    let (at, data) = (&cloned.at, json!({"name": c.name, "agent": key, "at": cloned.at, "round": n}));
    p.journal("container.cloned", Some(card.id.as_str()), data);
    put(p, Container { stands: Some(at.clone()), given: Some(at.clone()), round: Some(n), ..c });
    // A round opened meanwhile gets a clone of its own first, even on the same commit.
    if *key == foreman(&card.id) && latest(&card).is_some_and(|r| r.n == n) {
        crate::reviews::gate::ready(p, card, cloned, ctx);
    }
}

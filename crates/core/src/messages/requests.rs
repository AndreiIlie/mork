//! The engine's requests and updates to a card's agents, in each one's room: a request wakes its agent,
//! but for a foreman whose recap waits on the operator (fac-228).

use mork_types::card::Stage;
use mork_types::reply::Role;
use mork_types::state::{MessageKind, ORCHESTRATOR, Sender};
use mork_types::{AgentKey, CardId};

use super::places::Who;
use crate::post::Poster;

/// A card's agent in a role, by key, in its room (no check: the card may be new in this decision).
pub fn agent_of(card: &CardId, role: Role) -> Who {
    Who {
        key: AgentKey::new(format!("{card}/{}", role.as_str())),
        seat: role.as_str().into(),
        role,
        place: card.as_str().into(),
    }
}

/// The engine's request to a card's agent: posted in its room, waking it. Its message's seq.
pub fn ask_agent(p: &mut Poster<'_>, card: &CardId, role: Role, headline: &str, text: &str) -> u64 {
    ask(p, card, role, headline, text, false)
}

/// A full card's foreman can start fresh when its next turn takes this request.
pub(crate) fn ask_fix_or_join(p: &mut Poster<'_>, card: &CardId, headline: &str, text: &str) {
    let seq = ask_agent(p, card, Role::Foreman, headline, text);
    if let Some(mut foreman) = p.agent(&agent_of(card, Role::Foreman).key) {
        foreman.fix_or_join = Some(seq);
        p.put_agent(foreman);
    }
}

/// `ask_agent` for the "Build it" request (fac-328): its wake is dropped once the card leaves build or the agent's
/// `built` is accepted.
pub(crate) fn ask_build(p: &mut Poster<'_>, card: &CardId, text: &str) -> u64 {
    ask(p, card, Role::Foreman, "Build it", text, true)
}

/// `ask_build` for the request to continue the build after a reopened mock (fac-591).
pub(crate) fn ask_continue(p: &mut Poster<'_>, card: &CardId, text: &str) -> u64 {
    ask(p, card, Role::Foreman, "Continue the build", text, true)
}

fn ask(p: &mut Poster<'_>, card: &CardId, role: Role, headline: &str, text: &str, build: bool) -> u64 {
    let who = agent_of(card, role);
    let seq = p.post(who.place.as_str(), Sender::Engine, Some(role.as_str()), MessageKind::Request, headline, text);
    if !recap_waits(p, card, role) {
        if build {
            p.wake_for_build(&who);
        } else {
            p.wake(&who, &Sender::Engine);
        }
    }
    seq
}

// A foreman woken while its recap or checked specification waits would withdraw it (fac-228):
// the request stays in the room for the turn the operator's answer brings.
fn recap_waits(p: &Poster<'_>, card: &CardId, role: Role) -> bool {
    p.card(card).is_some_and(|c| {
        role == Role::Foreman
            && matches!(c.stage, Stage::Starting | Stage::Brief)
            && c.draft.is_some()
            && !crate::lifecycle::mock::open(&c)
    })
}

/// The engine's update to a card's agent, in its room: posted, waking nobody. Its message's seq.
pub fn tell_agent(p: &mut Poster<'_>, card: &CardId, role: Role, headline: &str, text: &str) -> u64 {
    p.post(card.as_str(), Sender::Engine, Some(role.as_str()), MessageKind::Update, headline, text)
}

pub(crate) fn ask_orchestrator(p: &mut Poster<'_>, place: &str, to: &str, headline: &str, text: &str) {
    p.post(place, Sender::Engine, Some(to), MessageKind::Request, headline, text);
    if let Some(message) = p.last_message() {
        message.intent = Some(mork_types::reply::Intent::Request);
    }
}

pub(crate) fn ask_for_pick(p: &mut Poster<'_>, target: &AgentKey, by: &str, place: &str, reason: &str) {
    let headline = "Pick a model and effort again";
    let words = format!(
        "{target} {reason}. Pick it again with `mork ctl pick {target} --model <model> --effort <effort> --cli <cli>`."
    );
    if by.starts_with(ORCHESTRATOR) {
        ask_orchestrator(p, place, by, headline, &words);
    } else if by != "operator"
        && let Some(owner) = p.remaining_agent(&AgentKey::new(by))
    {
        let who = Who { key: owner.key, place: owner.place, role: owner.role, seat: owner.seat };
        p.post(who.place.as_str(), Sender::Engine, Some(who.role.as_str()), MessageKind::Request, headline, &words);
        p.wake(&who, &Sender::Engine);
    }
}

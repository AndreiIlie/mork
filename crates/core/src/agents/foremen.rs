use mork_types::card::Card;
use mork_types::reply::Role;
use mork_types::state::{Agent, Choice};
use mork_types::{AgentKey, CardId};

use crate::messages::places::Who;
use crate::post::Poster;

pub(crate) fn foreman(id: &CardId, review: bool) -> Agent {
    let mut who = crate::messages::requests::agent_of(id, Role::Foreman);
    who.seat = mork_types::config::foreman_seat(review).into();
    crate::post::new_agent(&who)
}

/// A card's own seat as its start makes it: a full card's builder, else its foreman.
pub(crate) fn seat(id: &CardId, mode: mork_types::card::Mode) -> Agent {
    match mode {
        mork_types::card::Mode::Full => crate::post::new_agent(&crate::messages::requests::agent_of(id, Role::Builder)),
        mork_types::card::Mode::Light | mork_types::card::Mode::Report | mork_types::card::Mode::Review => {
            foreman(id, false)
        }
    }
}

pub(crate) fn start_foreman(p: &mut Poster<'_>, card: &Card, mut a: Agent) {
    a.seen = card.first_seq;
    a.seen_before = a.seen;
    p.put_agent(a);
}

pub(crate) fn new_dm(p: &Poster<'_>, who: &Who) -> Agent {
    let mut a = crate::post::new_agent(who);
    if let Some(room) = who.key.as_str().strip_suffix("/dm").and_then(|key| p.agent(&AgentKey::new(key))) {
        a.choice = rooms_pair(&room);
        a.difficulty = room.difficulty;
    }
    a
}

/// The pair a card seat's DM inherits: its room's next pair, a queued one before the one it runs.
pub(crate) fn rooms_pair(room: &Agent) -> Option<Choice> {
    room.pending.clone().or_else(|| room.choice.clone())
}

pub(crate) fn put_picked(p: &mut Poster<'_>, a: Agent) {
    let key = AgentKey::new(format!("{}/dm", a.key));
    if let Some(mut dm) = p.remaining_agent(&key).filter(|dm| dm.choice.is_none() && dm.pending.is_none()) {
        dm.choice = rooms_pair(&a);
        dm.difficulty.clone_from(&a.difficulty);
        p.put_agent(dm);
    }
    p.put_agent(a);
}

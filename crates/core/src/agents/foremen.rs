use mork_types::card::Card;
use mork_types::reply::Role;
use mork_types::state::Agent;
use mork_types::{AgentKey, CardId};

use crate::messages::places::Who;
use crate::post::Poster;

pub(crate) fn foreman(id: &CardId, review: bool) -> Agent {
    let mut who = crate::messages::requests::agent_of(id, Role::Foreman);
    who.seat = mork_types::config::foreman_seat(review).into();
    crate::post::new_agent(&who)
}

pub(crate) fn start_foreman(p: &mut Poster<'_>, card: &Card, mut a: Agent) {
    a.seen = card.first_seq;
    a.seen_before = a.seen;
    if a.choice.is_none() && a.pending.is_none() {
        return await_pick(p, card, a);
    }
    p.put_agent(a);
}

pub(crate) fn await_pick(p: &mut Poster<'_>, card: &Card, mut a: Agent) {
    a.awaiting_orchestrator = true;
    let words = format!(
        "Pick a model and effort for {}. Read `mork ctl usage` for its menu, then run `mork ctl pick {} --model <model> --effort <effort> --cli <cli>`.",
        card.id, a.key
    );
    crate::messages::requests::ask_orchestrator(
        p,
        card.id.as_str(),
        &format!("orchestrator:{}", card.project),
        "Pick the foreman",
        &words,
    );
    p.put_agent(a);
}

pub(crate) fn new_dm(p: &Poster<'_>, who: &Who) -> Agent {
    let mut a = crate::post::new_agent(who);
    if let Some(room) = who.key.as_str().strip_suffix("/dm").and_then(|key| p.agent(&AgentKey::new(key))) {
        a.choice = room.choice.or(room.pending);
        a.difficulty = room.difficulty;
    }
    a
}

pub(crate) fn put_picked(p: &mut Poster<'_>, a: Agent) {
    let key = AgentKey::new(format!("{}/dm", a.key));
    if let Some(mut dm) = p.remaining_agent(&key).filter(|dm| dm.choice.is_none() && dm.pending.is_none()) {
        dm.choice = a.choice.clone().or_else(|| a.pending.clone());
        dm.difficulty.clone_from(&a.difficulty);
        p.put_agent(dm);
    }
    p.put_agent(a);
}

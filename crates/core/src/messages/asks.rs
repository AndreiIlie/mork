//! Asks (3.5.5, 3.9, 4.4.5, 2.6): raised with their colour and words, joined when one decision
//! raises two, claimed for one desktop notice, closed by what answers them.

use mork_types::ask::{Ask, AskKind, Color};
use mork_types::card::Card;
use mork_types::state::Sender;
use mork_types::{AgentKey, CardId, ProjectId};
use serde_json::json;

use crate::decide::{Ctx, Decision, Intent};
use crate::post::Poster;
use crate::state::State;

/// The kind's word, as ids and the screen use it.
pub fn word(k: AskKind) -> &'static str {
    match k {
        AskKind::ApproveBrief => "approve-brief",
        AskKind::Answer => "answer",
        AskKind::Merge => "merge",
        AskKind::ApprovePr => "approve-pr",
        AskKind::Done => "done",
        AskKind::Stuck => "stuck",
        AskKind::Checks => "checks",
        AskKind::Blocked => "blocked",
        AskKind::Error => "error",
        AskKind::Cut => "cut",
        AskKind::Held => "held",
        AskKind::Alarm => "alarm",
        AskKind::Token => "token",
        AskKind::NewPr => "new-pr",
        AskKind::Door => "door",
        AskKind::Mock => "mock",
        AskKind::Triage => "triage",
    }
}

#[derive(Debug, Clone)]
pub struct Raise {
    pub seq: Option<u64>,
    pub place: mork_types::PlaceId,
    pub kind: AskKind,
    pub color: Color,
    pub text: String,
    pub detail: String,
    pub agent: Option<AgentKey>,
    pub action: Option<mork_types::ActionId>,
    /// A foreman's design question (fac-233).
    pub design: bool,
    /// Its hand's options and pick (fac-696).
    pub choices: Option<mork_types::ask::Choices>,
    /// A door ask's masked command (fac-847).
    pub door: Option<mork_types::ask::DoorCommand>,
}

impl Raise {
    pub fn new(place: &str, kind: AskKind, color: Color, text: impl Into<String>) -> Self {
        Self {
            seq: None,
            place: place.into(),
            kind,
            color,
            text: text.into(),
            detail: String::new(),
            agent: None,
            action: None,
            design: false,
            choices: None,
            door: None,
        }
    }
}

/// Whether a card's room seat's own hand marks its ask a design question (fac-233).
pub fn marked(state: &State, who: &super::places::Who, r: &mork_types::reply::Reply) -> bool {
    let child = state.agents.get(&who.key).is_some_and(crate::agents::children::is_child);
    r.hand.ask
        && r.hand.design
        && matches!(who.role, mork_types::reply::Role::Foreman | mork_types::reply::Role::Builder)
        && !child
}

/// Reuses an open headline, matching the action too for door approvals; otherwise notifies once.
/// Returns the ask's `<place>/<kind>/<n>` id (2.6.4, fac-124).
pub fn raise(p: &mut Poster<'_>, r: Raise) -> mork_types::AskId {
    let same = p
        .all_asks()
        .find(|a| {
            a.open
                && a.place == r.place
                && a.kind == r.kind
                && a.text == r.text
                && (r.kind != AskKind::Answer || a.agent == r.agent)
                && (r.kind != AskKind::Door || a.action == r.action)
                && a.design == r.design
                && a.choices == r.choices
        })
        .cloned();
    if let Some(mut ask) = same {
        let id = ask.id.clone();
        if r.seq.is_some() && r.seq != ask.seq {
            ask.seq = r.seq;
            p.put_ask(ask);
        }
        return id;
    }
    // Above every number stored, the unloaded asks' included (fac-336): a count would reuse one.
    let prefix = format!("{}/{}", r.place, word(r.kind));
    let stored = p.state.unloaded.asks.get(&prefix).copied().unwrap_or(0);
    let here = p.all_asks().filter(|a| a.place == r.place && a.kind == r.kind);
    let n = here.filter_map(|a| a.id.as_str().rsplit_once('/')?.1.parse().ok()).fold(stored, u64::max) + 1;
    let id = mork_types::AskId::new(format!("{prefix}/{n}"));
    let card = super::places::card_of(p.state, &r.place);
    let mut a = Ask::new(id.clone(), &r.place, card.clone(), r.kind, r.color, &r.text);
    a.seq = Some(r.seq.unwrap_or_else(|| {
        p.post(
            &r.place,
            mork_types::state::Sender::Engine,
            Some("operator"),
            mork_types::state::MessageKind::Engine,
            word(r.kind),
            &r.text,
        )
    }));
    a.agent = r.agent;
    a.action = r.action;
    a.detail = r.detail;
    a.design = r.design;
    a.choices = r.choices;
    a.door = r.door;
    a.raised_ms = p.now;
    if p.notices {
        a.notice = true;
        p.intent(Intent::Notify { ask: id.clone() });
    }
    p.journal("ask", card.as_ref().map(|c| c.as_str()), json!({"id": id, "kind": word(r.kind), "open": true}));
    p.put_ask(a);
    id
}

/// Closes the open asks of a place of these kinds.
pub fn close(p: &mut Poster<'_>, place: &str, kinds: &[AskKind]) {
    let open: Vec<Ask> =
        p.all_asks().filter(|a| a.open && a.place == place && kinds.contains(&a.kind)).cloned().collect();
    for mut a in open {
        a.close();
        a.answered_ms = Some(p.now);
        p.put_ask(a);
    }
}

pub fn close_one(p: &mut Poster<'_>, id: &str) {
    if let Some(mut a) = p.get_ask(id).filter(|a| a.open) {
        a.close();
        a.answered_ms = Some(p.now);
        p.put_ask(a);
    }
}

/// Closes the open asks of a place of this kind that no agent raised.
pub(crate) fn close_unowned(p: &mut Poster<'_>, place: &str, kind: AskKind) {
    let unowned = |a: &&Ask| a.open && a.place == place && a.kind == kind && a.agent.is_none();
    let open: Vec<_> = p.all_asks().filter(unowned).map(|a| a.id.clone()).collect();
    for id in open {
        close_one(p, id.as_str());
    }
}

/// Closes an agent's own open asks of these kinds, wherever they were raised.
pub(crate) fn close_of_agent(p: &mut Poster<'_>, key: &AgentKey, kinds: &[AskKind]) {
    let mine = |a: &&Ask| a.open && kinds.contains(&a.kind) && a.agent.as_ref() == Some(key);
    let open: Vec<_> = p.all_asks().filter(mine).map(|a| a.id.clone()).collect();
    for id in open {
        close_one(p, id.as_str());
    }
}

/// Every open ask of a card (its room and DMs).
pub fn open_of_card(p: &Poster<'_>, card: &str) -> Vec<Ask> {
    p.all_asks().filter(|a| a.open && a.card.as_ref().is_some_and(|c| c.as_str() == card)).cloned().collect()
}

/// `ack`: answers a `new-pr` or `answer` ask without acting on it (4.4.5); closes an alarm unless
/// it holds a merge (fac-157), and an ended card's error ask (fac-264).
pub(super) fn ack(state: &State, id: &str, ctx: Ctx<'_>) -> Decision {
    let Some(a) = state.asks.get(id).filter(|a| a.open) else {
        return Decision::refused(format!("no open ask `{id}`"));
    };
    if a.kind == AskKind::Alarm && a.action.is_some() {
        return Decision::refused(format!("`{id}` holds a merge: its retry or drop answers it, not `ack`"));
    }
    // An ended card's error ask has nothing left to resume: else only a rerun clears it (fac-264).
    let ended = a.card.as_ref().and_then(|c| state.cards.get(c)).is_some_and(crate::lifecycle::gates::ended);
    if !matches!(a.kind, AskKind::NewPr | AskKind::Answer | AskKind::Alarm) && !(a.kind == AskKind::Error && ended) {
        return Decision::refused(format!(
            "`ack` answers a new-pr, answer or alarm ask, or an ended card's error ask; `{id}` is a {} ask",
            word(a.kind)
        ));
    }
    let mut p = Poster::for_ctx(state, ctx);
    close_one(&mut p, id);
    if a.kind == AskKind::Alarm
        && let Some(c) = a.card.as_ref().and_then(|c| p.card(c))
    {
        crate::queue::landing::alarm_closed(&mut p, c, ctx);
    }
    let mut d = Decision::ok(json!({"ack": {"ask": id}}));
    p.finish(&mut d);
    d
}

/// Whether `from` (`None` for internal replacement) may act on `a`, resolving card asks without falling back to `mork`.
/// A project's orchestrator owns its cards' routed asks, and an ask the operator gave it that isn't reserved.
pub(crate) fn owns_ask(
    state: &State,
    card: impl FnOnce(&CardId) -> Option<Card>,
    mork: Option<&ProjectId>,
    a: &Ask,
    from: Option<&Sender>,
) -> bool {
    match from {
        Some(Sender::Orchestrator(p)) => {
            let card = a.card.clone().or_else(|| super::places::card_of(state, &a.place)).map(|id| card(&id));
            let project = match &card {
                Some(c) => c.as_ref().map(|c| &c.project),
                None => mork,
            };
            let c = card.as_ref().and_then(Option::as_ref);
            project == Some(p)
                && (c.is_some_and(|c| super::delegate::routed(a, c)) || (a.given && !super::delegate::reserved(a, c)))
        }
        Some(Sender::Operator) | None => true,
        Some(_) => false,
    }
}

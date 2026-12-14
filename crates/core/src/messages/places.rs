//! Places and who is in them (3.3, 3.4): main, card rooms, DMs and archived places. The agent a
//! name reaches from a place. The route a reply's message takes is `routes`'.

use mork_types::card::{Card, Mode};
use mork_types::config::Config;
use mork_types::reply::Role;
use mork_types::state::{ORCHESTRATOR, Sender};
use mork_types::{AgentKey, CardId, PlaceId, ProjectId, SeatName};

use crate::decide::Ctx;
use crate::state::State;

pub use super::routes::{Route, recipients, route};

pub const MAIN: &str = "main";

/// Every configured project's orchestrator but the sender's: a recipient only an orchestrator names, in main (fac-668).
pub const ORCHESTRATORS: &str = "orchestrators";

/// Whether a message's `to` names an orchestrator: `orchestrator`, `orchestrator:<project>` or `orchestrators`.
pub fn names_orchestrator(to: &str) -> bool {
    to.starts_with(ORCHESTRATOR) || matches!(to, "orchestrator" | ORCHESTRATORS)
}

/// The projects whose orchestrators `orchestrators` reaches from `from`: every configured one but its own (fac-668).
pub fn other_orchestrators<'a>(config: &'a Config, from: &'a Sender) -> impl Iterator<Item = &'a ProjectId> {
    config.projects.keys().filter(move |p| !matches!(from, Sender::Orchestrator(own) if own == *p))
}

/// A place, by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceKind {
    Main,
    /// `<card>`: its build room, the operator's and its seat's: a full card's builder, another card's foreman.
    Room(CardId),
    /// `<card>/spec`: a retired spec room, kept for history.
    Spec(CardId),
    /// `<card>/challenge`: a retired challenge place, kept for history.
    Challenge(CardId),
    /// `<card>/<role>/dm`.
    Dm(CardId, Role),
    /// `<card>/<child>/dm`: a foreman's child (fac-94), whose place is its DM.
    Child(CardId, AgentKey),
    /// A place the tests make (1.10.4), or one that is no more.
    Other(String),
}

/// A card's roles that have agents in its room (3.3.2).
pub const CARD_ROLES: [Role; 3] = [Role::Builder, Role::Foreman, Role::Reviewer];

/// The role of a card's own seat in its room: a full card's builder, or a report or review card's foreman.
pub fn primary_role(mode: Mode) -> Role {
    match mode {
        Mode::Full => Role::Builder,
        Mode::Light | Mode::Report | Mode::Review => Role::Foreman,
    }
}

/// The role of a card's own seat in its room, by the card's mode; a foreman for a card no longer in the state.
pub fn room_role(state: &State, card: &CardId) -> Role {
    state.cards.get(card).map_or(Role::Foreman, |c| primary_role(c.mode))
}

fn card_role(name: &str) -> Option<Role> {
    CARD_ROLES.iter().copied().find(|r| r.as_str() == name)
}

/// What a place id names, in this state.
pub fn kind(state: &State, place: &str) -> PlaceKind {
    if place == MAIN {
        return PlaceKind::Main;
    }
    let parts: Vec<&str> = place.split('/').collect();
    // An ended card the state doesn't hold is still a card (fac-336).
    let known = |card: &str| {
        let id = CardId::new(card);
        state.cards.contains_key(&id) || state.unloaded.cards.contains_key(&id)
    };
    match parts.as_slice() {
        [card] if known(card) => PlaceKind::Room(CardId::new(*card)),
        [card, "spec"] if known(card) && state.places.contains_key(place) => PlaceKind::Spec(CardId::new(*card)),
        [card, "challenge"] if known(card) && state.places.contains_key(place) => {
            PlaceKind::Challenge(CardId::new(*card))
        }
        [card, role, "dm"] if known(card) => match card_role(role) {
            Some(r) => PlaceKind::Dm(CardId::new(*card), r),
            None if crate::agents::children::child_name(role) => {
                PlaceKind::Child(CardId::new(*card), AgentKey::new(format!("{card}/{role}")))
            }
            None => PlaceKind::Other(place.to_owned()),
        },
        _ => PlaceKind::Other(place.to_owned()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    pub key: AgentKey,
    pub seat: SeatName,
    pub role: Role,
    pub place: PlaceId,
}

impl Who {
    fn new(key: String, seat: &str, role: Role, place: &str) -> Self {
        Self { key: AgentKey::new(key), seat: SeatName::new(seat), role, place: PlaceId::new(place) }
    }
}

/// The card a place belongs to: its rooms, its challenge place, or one of its DMs.
pub fn card_of(state: &State, place: &str) -> Option<CardId> {
    match kind(state, place) {
        PlaceKind::Room(c)
        | PlaceKind::Spec(c)
        | PlaceKind::Challenge(c)
        | PlaceKind::Dm(c, _)
        | PlaceKind::Child(c, _) => Some(c),
        PlaceKind::Main | PlaceKind::Other(_) => None,
    }
}

/// A card's spec room, `<card>/spec`.
pub fn spec_room(card: &CardId) -> String {
    format!("{card}/spec")
}

/// The room where the seat's asks are raised.
pub fn asks_room(state: &State, who: &Who) -> String {
    card_of(state, &who.place).map_or_else(|| who.place.to_string(), |card| card.to_string())
}

/// Whether a place is a card's that is done or closed: one the state doesn't hold is (fac-336).
pub fn ended(state: &State, place: &str) -> bool {
    card_of(state, place)
        .is_some_and(|c| state.cards.get(&c).map_or(state.unloaded.cards.contains_key(&c), |c| !c.stage.is_live()))
}

fn card_has(card: &Card, role: Role) -> Result<(), String> {
    if role == primary_role(card.mode) { Ok(()) } else { Err(format!("{} has no {}", card.id, role.as_str())) }
}

/// A card's seat in a role, in its own room.
pub fn card_agent(state: &State, card: &CardId, role: Role) -> Result<Who, String> {
    let c = state.cards.get(card).ok_or_else(|| format!("no card `{card}`"))?;
    card_has(c, role)?;
    Ok(Who::new(format!("{card}/{}", role.as_str()), seat_of(Some(c), role), role, card.as_str()))
}

pub fn dm_agent(state: &State, card: &CardId, role: Role) -> Result<Who, String> {
    let c = state.cards.get(card).ok_or_else(|| format!("no card `{card}`"))?;
    card_has(c, role)?;
    let place = format!("{card}/{}/dm", role.as_str());
    Ok(Who::new(place.clone(), seat_of(Some(c), role), role, &place))
}

/// The seat a new agent of a role takes on a card: a review card's foreman has its own (fac-246).
pub fn seat_of(card: Option<&Card>, role: Role) -> &'static str {
    if role == Role::Foreman {
        mork_types::config::foreman_seat(card.is_some_and(|c| c.mode == Mode::Review))
    } else {
        role.as_str()
    }
}

// An agent of main by name: only the tests' echo agent (fac-119 removed the assistant and the
// advisors).
pub(super) fn main_agent(name: &str, ctx: Ctx<'_>) -> Result<Who, String> {
    match name {
        "echo" if ctx.faults => Ok(Who::new(format!("{MAIN}/echo"), "echo", Role::Echo, MAIN)),
        n => Err(format!("no agent `{n}` in main")),
    }
}

/// The leading `@name` of the operator's words, if any (3.4.5, 5.10.1).
pub(super) fn addressee(text: &str) -> Option<&str> {
    let first = text.split_whitespace().next()?;
    first.strip_prefix('@').filter(|n| !n.is_empty())
}

/// The agent the operator's words (or a `say`) in a place reach: `to` when given, else a leading
/// `@name`, else the place's own (3.4.5).
pub(super) fn addressed(state: &State, place: &str, to: Option<&str>, text: &str, ctx: Ctx<'_>) -> Result<Who, String> {
    let named = to.or_else(|| addressee(text));
    match kind(state, place) {
        PlaceKind::Main => match named {
            Some(n) => main_agent(n, ctx),
            None => Err("The operator's words in main reach nobody: name an agent".into()),
        },
        PlaceKind::Room(card) => in_room(state, &card, named),
        PlaceKind::Spec(_) | PlaceKind::Challenge(_) => Err(format!("`{place}` is read-only history")),
        PlaceKind::Child(card, key) => {
            let own = key.as_str().rsplit('/').next().unwrap_or_default();
            match (named, crate::agents::children::named(state, &card, own)) {
                (Some(n), _) if n != own && n != key.as_str() => Err(format!("a DM holds only its agent, not `{n}`")),
                (_, Some(who)) => Ok(who),
                (_, None) => Err(format!("no agent `{own}` in {card}")),
            }
        }
        PlaceKind::Dm(card, role) => match named {
            None => dm_agent(state, &card, role),
            Some(n) if n == role.as_str() => dm_agent(state, &card, role),
            Some(n) => Err(format!("a DM holds only its agent, not `{n}`")),
        },
        PlaceKind::Other(p) => Err(format!(
            "no place `{p}`: use `main`, a card's room `<card>` (one of its agents with `--to <name>`), or a DM `<card>/<name>/dm`"
        )),
    }
}

fn in_room(state: &State, card: &CardId, named: Option<&str>) -> Result<Who, String> {
    let own = room_role(state, card);
    let n = named.unwrap_or(own.as_str());
    let n = n.strip_prefix(card.as_str()).and_then(|s| s.strip_prefix('/')).unwrap_or(n);
    match card_role(n) {
        Some(role) => card_agent(state, card, role),
        None => crate::agents::children::named(state, card, n).ok_or_else(|| format!("no agent `{n}` in {card}")),
    }
}

// The names that once posted for the operator or a room, and its aliases: direct messages are refused (fac-390).
const TO_OPERATOR: [&str; 4] = ["operator", "room", "runner", "mork"];

/// Why an agent's words for the operator go nowhere: where its flagged hand message takes them instead (fac-390).
pub fn hand_only(child: bool) -> String {
    if child {
        "your flagged hand message reaches the seat that tasked you as a request, and it carries unanswered work questions to the project's orchestrator"
            .into()
    } else {
        "raise work questions and blockers in your flagged hand for the project's orchestrator, then end your turn and wait for its answer".into()
    }
}

/// Whether a name is one of those the router refuses for the operator's sake.
pub fn for_operator(name: &str) -> bool {
    TO_OPERATOR.contains(&name.trim().to_lowercase().as_str())
}

/// Who an existing agent is, from its key.
pub fn who_of(state: &State, key: &AgentKey) -> Option<Who> {
    let a = state.agents.get(key)?;
    Some(Who { key: key.clone(), seat: a.seat.clone(), role: a.role, place: a.place.clone() })
}

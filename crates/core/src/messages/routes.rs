//! The route a message takes from its sender's place.

use mork_types::CardId;
use mork_types::card::Mode;
use mork_types::reply::Role;

use super::places::{self, MAIN, PlaceKind, Who, card_agent, card_of, kind};
use crate::decide::Ctx;
use crate::state::State;

/// Where a reply's message goes (3.4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Posted in a place, to the `orchestrator` label, waking nobody.
    Post { place: String, to: String },
    /// Posted in a place, reaching an agent: it wakes it.
    Agent { place: String, to: String, who: Who },
    /// A recipient the router can't place: posted nowhere, its sender told why. `why` is the router's reason.
    Unplaced { to: String, why: String },
}

/// The route of a reply's message from an agent: every recipient has one.
pub fn route(state: &State, from: &Who, to: &str, ctx: Ctx<'_>) -> Route {
    placed(state, from, to, ctx).unwrap_or_else(|why| Route::Unplaced { to: to.to_owned(), why })
}

// Why a name isn't placed is kept for the journal's `message.unplaced`.
fn placed(state: &State, from: &Who, to: &str, ctx: Ctx<'_>) -> Result<Route, String> {
    let own = card_of(state, &from.place);
    let name = recipient_name(state, own.as_ref(), to.trim());
    let orchestrator = own.as_ref().and_then(|c| state.cards.get(c)).map(|c| format!("orchestrator:{}", c.project));
    let name = if orchestrator.is_some_and(|o| o.to_lowercase() == name) { "orchestrator" } else { &name };
    if places::for_operator(name) {
        return Err(places::hand_only(matches!(kind(state, &from.place), PlaceKind::Child(..))));
    }
    let post = |place: &str, to: &str| Ok(Route::Post { place: place.to_owned(), to: to.to_owned() });
    match kind(state, &from.place) {
        PlaceKind::Dm(..) => match name {
            "orchestrator" => post(&from.place, name),
            n => Err(format!("a DM's messages go to `orchestrator`, not `{n}`")),
        },
        // A child reaches its parent in the parent's room, by the parent's role (fac-94).
        PlaceKind::Child(_, _) => match name {
            "orchestrator" => post(&from.place, name),
            n => child_parent(state, from, n),
        },
        PlaceKind::Room(card) => match name {
            "orchestrator" => post(&from.place, name),
            n => in_card(state, &card, n),
        },
        PlaceKind::Spec(_) | PlaceKind::Challenge(_) => Err("historical places are read-only".into()),
        PlaceKind::Main => match name {
            "orchestrator" => post(MAIN, name),
            n => match seat_of_card(state, n) {
                Some((other, role)) => other_seat(state, &other, role, n),
                None => places::main_agent(n, ctx)
                    .map(|who| Route::Agent { place: MAIN.into(), to: n.into(), who })
                    .map_err(|e| format!("`{to}` isn't a recipient in main: {e}")),
            },
        },
        PlaceKind::Other(p) => match name {
            "orchestrator" => post(&p, name),
            _ => Err(format!("`{to}` isn't a recipient in {p}")),
        },
    }
}

fn recipient_name(state: &State, own: Option<&CardId>, to: &str) -> String {
    let Some((card, seat)) = to.split_once('/') else { return to.to_lowercase() };
    let known = |id: &str| state.cards.contains_key(id) || state.unloaded.cards.contains_key(id);
    let exact = known(card);
    let lower = card.to_lowercase();
    let target = if exact { card } else { &lower };
    let seat = seat.to_lowercase();
    // A qualified name can reach the sender's own seat, but an existing card has priority over case folding.
    if own.is_some_and(|own| own.as_str() == target || (!known(target) && own.as_str().to_lowercase() == lower)) {
        return seat;
    }
    format!("{target}/{seat}")
}

fn in_card(state: &State, card: &CardId, n: &str) -> Result<Route, String> {
    if let Some(role) = places::CARD_ROLES.into_iter().find(|r| r.as_str() == n) {
        return card_agent(state, card, role).map(room_route);
    }
    if let Some((other, role)) = seat_of_card(state, n) {
        return other_seat(state, &other, role, n);
    }
    let who = crate::agents::children::named(state, card, n)
        .ok_or_else(|| format!("`{n}` isn't a recipient in a card room"))?;
    Ok(Route::Agent { place: who.place.to_string(), to: n.into(), who })
}

fn room_route(who: Who) -> Route {
    Route::Agent { place: who.place.to_string(), to: who.role.as_str().into(), who }
}

fn child_parent(state: &State, from: &Who, n: &str) -> Result<Route, String> {
    let parent = state
        .agents
        .get(&from.key)
        .and_then(|a| a.parent.as_ref())
        .and_then(|k| places::who_of(state, k))
        .ok_or_else(|| format!("{} has no parent seat to reach", from.key))?;
    if parent.role.as_str() != n {
        let own = parent.role.as_str();
        return Err(format!("a child's messages go to its parent `{own}` or `orchestrator`, not `{n}`"));
    }
    Ok(room_route(parent))
}

// Only the router's own names, then another live card's seats: `recipients` keeps those `placed` takes from where
// the sender is.
fn names(state: &State, from: &Who, ctx: Ctx<'_>) -> (Vec<String>, Vec<String>) {
    let own = card_of(state, &from.place);
    let mut out: Vec<String> = vec!["orchestrator".to_owned()];
    out.extend(places::CARD_ROLES.iter().map(|r| r.as_str().to_owned()));
    if ctx.faults {
        out.push("echo".to_owned());
    }
    let live = state.cards.values().filter(|c| c.stage.is_live() && Some(&c.id) != own.as_ref());
    (out, live.map(|c| format!("{}/{}", c.id, places::primary_role(c.mode).as_str())).collect())
}

/// Whom an agent's messages reach from where it is, as `route` places them, a room seat's spawned children included:
/// the line its prompt shows. Each name says the others reaching the same and whether it is the agent itself.
pub fn recipients(state: &State, from: &Who, ctx: Ctx<'_>) -> Vec<String> {
    let own = card_of(state, &from.place);
    let reached = |n: &str| !matches!(route(state, from, n, ctx), Route::Unplaced { .. });
    let (mine, others) = names(state, from, ctx);
    let mut out: Vec<String> = mine.iter().filter_map(|n| described(state, from, n, ctx)).collect();
    if let PlaceKind::Room(card) = kind(state, &from.place) {
        out.extend(state.cards.get(&card).map(|c| spawned(c.mode)));
    }
    out.extend(others.iter().filter_map(|n| described(state, from, n, ctx)));
    let other: Vec<&mork_types::card::Card> = state.cards.values().filter(|c| Some(&c.id) != own.as_ref()).collect();
    for (role, cards) in [(Role::Builder, "full card"), (Role::Foreman, "report or review card")] {
        let seat = |c: &&mork_types::card::Card| format!("{}/{}", c.id, role.as_str());
        if other.iter().map(seat).any(|f| reached(&f)) {
            out.push(format!("`<card>/{}` for any other {cards}", role.as_str()));
        }
    }
    out
}

// A room seat reaches each child it spawns by name, before and after it exists: a review card's reviewers too.
fn spawned(mode: Mode) -> String {
    match mode {
        Mode::Review => "`reviewer-<n>` and `researcher-<n>` for each reviewer and researcher you spawn".into(),
        Mode::Full | Mode::Light | Mode::Report => "`researcher-<n>` for each researcher you spawn".into(),
    }
}

// One name as the prompt shows it, with the names that reach the same seat, or none when `route` can't place it.
fn described(state: &State, from: &Who, n: &str, ctx: Ctx<'_>) -> Option<String> {
    let own = card_of(state, &from.place);
    let reached = |n: &str| match route(state, from, n, ctx) {
        Route::Agent { who, .. } => Some(Some(who)),
        Route::Post { .. } => Some(None),
        Route::Unplaced { .. } => None,
    };
    let target = reached(n)?;
    let mut also: Vec<String> = Vec::new();
    if let Some(c) = own.as_ref().filter(|_| n == "foreman" || n == "builder") {
        also.extend(Some(format!("{c}/{n}")).filter(|f| reached(f).is_some()));
    }
    if let Some(c) = own.as_ref().filter(|_| n == "orchestrator").and_then(|c| state.cards.get(c)) {
        also.push(format!("orchestrator:{}", c.project));
    }
    let mut notes: Vec<String> = Vec::new();
    if !also.is_empty() {
        notes.push(format!("or {}", also.iter().map(|a| format!("`{a}`")).collect::<Vec<_>>().join(", ")));
    }
    if target.is_some_and(|w| w.key == from.key) {
        notes.push("yourself: it wakes you after this turn".into());
    }
    Some(if notes.is_empty() { format!("`{n}`") } else { format!("`{n}` ({})", notes.join("; ")) })
}

fn seat_of_card(state: &State, name: &str) -> Option<(CardId, Role)> {
    let (card, role) = name.rsplit_once('/')?;
    let role = [Role::Builder, Role::Foreman].into_iter().find(|r| r.as_str() == role)?;
    let id = CardId::new(card);
    state.cards.contains_key(&id).then_some((id, role))
}

// Another card's seat hears it in that card's build room.
fn other_seat(state: &State, card: &CardId, role: Role, name: &str) -> Result<Route, String> {
    let who = card_agent(state, card, role)?;
    Ok(Route::Agent { place: card.as_str().to_owned(), to: name.to_owned(), who })
}

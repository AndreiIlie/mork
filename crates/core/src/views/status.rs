//! Where things stand, in the lights and words the views and `mork status` show: a card's light (4.4.4), its
//! stage's word, an agent's state and what it does.

use mork_types::AgentKey;
use mork_types::ask::Color;
use mork_types::card::{Card, Landing, Stage};
use mork_types::view::{AgentLight, Doing, SlotState};

use super::findings::folded_review;
use super::outside::Outside;
use super::pipeline::short_word;
use crate::queue::leases::ENGINE;
use crate::state::State;

/// The card's light reflects open asks held by the operator, including its folded review's.
/// With none, merging is green, other live stages grey, and ended cards have no light.
pub fn card_light(state: &State, card: &Card) -> Option<Color> {
    if !card.stage.is_live() {
        return None;
    }
    let folded = folded_review(state, card).map(|rc| &rc.id);
    let open: Vec<Color> = state
        .asks
        .values()
        .filter(|a| a.open && !a.given)
        .filter(|a| a.card.as_ref() == Some(&card.id) || (folded.is_some() && a.card.as_ref() == folded))
        .map(|a| a.color)
        .collect();
    Some(if open.contains(&Color::Red) {
        Color::Red
    } else if !open.is_empty() {
        Color::Yellow
    } else if card.stage == Stage::Merging {
        Color::Green
    } else {
        Color::Grey
    })
}

pub fn color_word(c: Color) -> &'static str {
    match c {
        Color::Grey => "grey",
        Color::Green => "green",
        Color::Yellow => "yellow",
        Color::Red => "red",
    }
}

/// `mork status` (1.7): one line per live card in start order; the engine's answer and the offline read of the state
/// both print these (M5.24).
pub fn status_lines(state: &State) -> Vec<String> {
    let mut live: Vec<&Card> = state.cards.values().filter(|c| c.stage.is_live()).collect();
    live.sort_by_key(|c| (c.started_ms, c.id.to_string()));
    live.into_iter()
        .map(|c| {
            let asks = state.asks.values().filter(|a| a.open && a.card.as_ref() == Some(&c.id)).count();
            let paused = if c.paused { " (paused)" } else { "" };
            let light = card_light(state, c).map_or("none", color_word);
            let carries: String = c.carries.iter().map(|k| format!(" {}", k.id)).collect();
            let carries = if carries.is_empty() { carries } else { format!("  carries{carries}") };
            let runs = verifying(state, c).map(|w| format!(" ({w})")).unwrap_or_default();
            format!("{}  {}{runs}{paused}  {light}  asks {asks}  {}{carries}", c.id, c.stage.as_str(), c.title)
        })
        .collect()
}

// What a card's verification is at, ahead of the merge queue.
fn verifying(state: &State, card: &Card) -> Option<&'static str> {
    if card.stage != Stage::Merging || crate::queue::order::in_queue(card) {
        return None;
    }
    let review = card.review.as_deref().or_else(|| folded_review(state, card).and_then(|rc| rc.review.as_deref()));
    let round = review.is_some_and(|r| r.pending().is_some());
    match card.landing.as_ref()? {
        Landing::Queued { .. } | Landing::Fetch { .. } | Landing::Prepare(_) => Some("checks"),
        Landing::Test(k) if !k.checked => Some("checks"),
        Landing::Test(_) if round => Some("review and suite"),
        Landing::Test(_) => Some("suite"),
        Landing::Review(_) => Some("review"),
        Landing::HandMerged
        | Landing::Passed(_)
        | Landing::Published { .. }
        | Landing::Approval { .. }
        | Landing::Merge { .. } => None,
    }
}

/// What an agent row says it does (5.7.4).
pub fn doing(state: &State, agent: &AgentKey, outside: &Outside) -> Doing {
    let Some(a) = state.agents.get(agent) else { return Doing::Idle };
    match agent_light(state, agent) {
        AgentLight::Working => {
            let seen = outside.agents.get(agent);
            let step = seen.and_then(|s| s.doing.clone().or_else(|| s.steps.last().cloned())).unwrap_or_default();
            Doing::Working { step }
        }
        AgentLight::Asking => Doing::WaitingOnYou,
        AgentLight::Error => Doing::Error { words: error_words(a) },
        AgentLight::Waiting | AgentLight::Idle => Doing::Idle,
    }
}

fn error_words(a: &mork_types::state::Agent) -> String {
    use mork_types::state::AgentStatus;
    match &a.status {
        AgentStatus::Error { words } => words.clone(),
        AgentStatus::Cut => "its last turn was lost".into(),
        AgentStatus::Idle | AgentStatus::Working { .. } | AgentStatus::Stopped | AgentStatus::Waiting { .. } => {
            String::new()
        }
    }
}

/// An agent's state, as its square and icon draw it (5.6.1).
pub fn agent_light(state: &State, agent: &AgentKey) -> AgentLight {
    use mork_types::state::AgentStatus;
    let Some(a) = state.agents.get(agent) else { return AgentLight::Idle };
    // A seat stopped alone goes on only once resumed or messaged, whatever it waits for or is owed.
    let card = crate::messages::places::card_of(state, &a.place).and_then(|c| state.cards.get(&c));
    let stopped = a.paused && !card.is_some_and(|c| c.paused);
    let asking = state.asks.values().any(|k| k.open && k.agent.as_ref() == Some(agent));
    match &a.status {
        AgentStatus::Error { .. } | AgentStatus::Cut => AgentLight::Error,
        _ if asking => AgentLight::Asking,
        AgentStatus::Working { .. } => AgentLight::Working,
        _ if stopped => AgentLight::Idle,
        AgentStatus::Waiting { .. } => AgentLight::Waiting,
        AgentStatus::Idle | AgentStatus::Stopped if a.owed.is_some() => AgentLight::Waiting,
        AgentStatus::Idle | AgentStatus::Stopped => AgentLight::Idle,
    }
}

/// A card's short human step word for sidebar, board rows, and room rows (fac-680).
pub fn stage_word(state: &State, card: &Card) -> String {
    short_word(state, card)
}

/// Where a card stands on the test slots: running when the engine holds a lease for it, else waiting when it isn't
/// paused and its engine run is parked for a slot.
pub fn slot_state(state: &State, card: &Card) -> Option<SlotState> {
    let engine_holds = state.leases.values().any(|l| l.holder.as_str() == ENGINE && l.card.as_ref() == Some(&card.id));
    if engine_holds {
        return Some(SlotState::Running);
    }
    let parked = card.gates.slot_wait.is_some();
    (parked && !card.paused).then_some(SlotState::Waiting)
}

//! The images still needed from where their messages name them: a cleanup that removes any other loses nothing a seat
//! has yet to read, nor what an open ask shows.

use std::collections::BTreeSet;

use mork_types::state::{Agent, AgentStatus, Owed};

use super::{prompt, seats, turns};
use crate::messages::places;
use crate::state::State;

/// The paths of the images that a live seat's next turn, a turn that can still run again, an unsettled job or an open
/// ask needs.
pub fn needed(state: &State) -> BTreeSet<String> {
    let live = state.agents.values().filter(|a| a.retiring.is_some() || !places::ended(state, a.place.as_str()));
    let mut images: BTreeSet<String> = live.flat_map(|a| of_seat(state, a)).collect();
    let unsettled = state.jobs.values().filter(|j| j.settled.is_none());
    images.extend(unsettled.flat_map(|j| j.io_copies.values().cloned()));
    let asked: BTreeSet<u64> = state.asks.values().filter(|a| a.open).filter_map(|a| a.seq).collect();
    images.extend(state.messages.iter().filter(|m| asked.contains(&m.seq)).flat_map(|m| m.images.iter().cloned()));
    images
}

fn of_seat(state: &State, a: &Agent) -> Vec<String> {
    let mut a = a.clone();
    // What a stopped or cut seat would run again is what its `resume` would have it owe.
    if matches!(a.status, AgentStatus::Stopped | AgentStatus::Cut) {
        seats::resumed(state, &mut a);
    }
    let mut images = prompt::news_images(state, &a);
    if let Some(Owed::Retry { prompt, .. }) = &a.owed {
        let carried = turns::carried(state, &a.key, prompt, turns::opening_retry(state, &a));
        images
            .extend(carried.and_then(|id| state.jobs.get(&id)).into_iter().flat_map(|j| j.io_copies.values().cloned()));
    }
    // Its news moved on when that turn launched, and goes back if the turn fails or a new session replaces its own.
    let again = matches!(a.owed, Some(Owed::Retry { .. } | Owed::Continue { .. } | Owed::Correction { .. }));
    if again || matches!(a.status, AgentStatus::Working { .. }) {
        turns::rewind_news(&mut a);
        a.taken.clear();
        images.extend(prompt::news_images(state, &a));
    }
    images
}

//! Agents and their turns (1.4, 3.3): a seat's turns planned, prepared and settled, its replies checked, its session,
//! model and prompts, a foreman's children, its closing turn, and its DM, stop and resume (4.13.7).

pub mod cache;
pub mod checkout;
pub mod children;
pub mod choice;
pub mod closing;
pub mod costs;
pub mod ends;
pub(crate) mod foremen;
pub mod fresh;
pub mod held;
pub mod lesson;
pub mod models;
pub mod pools;
pub mod prompt;
pub mod recovery;
pub mod reply;
pub mod required;
pub mod seats;
pub mod stalled;
pub mod stance;
pub mod subagents;
pub mod turns;
pub mod usage;

use mork_types::Command;
use mork_types::reply::Role;
use mork_types::state::Sender;

use crate::decide::{Ctx, Decision};
use crate::state::State;

/// `dm`, `spawn`, `fresh`, `pick` or `stance`, past the buzz.
pub fn command(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    if let Command::Dm { card, role } = cmd {
        seats::dm(state, card, *role, ctx)
    } else if matches!(cmd, Command::Spawn { .. }) {
        children::spawn(state, from, cmd, ctx)
    } else if let Command::Fresh { agent } = cmd {
        fresh::fresh(state, from, agent, ctx)
    } else if matches!(cmd, Command::Stance { .. }) {
        stance::command(state, from, cmd, ctx)
    } else if matches!(cmd, Command::Pick { .. }) {
        models::pick(state, from, cmd, ctx)
    } else {
        Decision::refused(format!("`{}` isn't an agent's command", cmd.name()))
    }
}

fn may_pick(state: &State, from: &Sender, target: &mork_types::state::Agent) -> bool {
    use crate::messages::places::{PlaceKind, kind};
    if *from == Sender::Operator {
        return true;
    }
    let place = kind(state, target.place.as_str());
    if target.awaiting_orchestrator {
        return matches!((from, place), (Sender::Orchestrator(project), PlaceKind::Room(id))
            if state.cards.get(&id).is_some_and(|c| c.project == *project));
    }
    if matches!(target.role, Role::Builder | Role::Baseline) {
        return from.is_orchestrator() || matches!(from, Sender::Agent(k) if Some(k) == target.parent.as_ref());
    }
    if target.role == Role::Foreman
        && let PlaceKind::Room(id) = place
        && let Some(subject) = state.cards.get(&id).and_then(crate::reviews::gate::subject_of)
    {
        let owner = crate::messages::requests::agent_of(subject, Role::Foreman);
        return from.is_orchestrator() || matches!(from, Sender::Agent(k) if *k == owner.key);
    }
    true
}

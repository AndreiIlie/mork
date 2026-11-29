//! Agents and their turns (1.4, 3.3): a seat's turns planned, prepared and settled, its replies checked, its session,
//! model and prompts, a foreman's children, its closing turn, and its DM, stop and resume (4.13.7).

pub mod cache;
pub mod checkout;
pub mod children;
pub mod closing;
pub mod costs;
pub mod ends;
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
    } else if let Command::Pick { agent, .. } = cmd {
        match builder_of(state, from, agent) {
            Some(e) => Decision::refused(e),
            None => models::pick(state, from, cmd, ctx),
        }
    } else {
        Decision::refused(format!("`{}` isn't an agent's command", cmd.name()))
    }
}

// A builder's model is the router's, the operator's or an orchestrator's choice: every seat is refused (fac-633).
fn builder_of(state: &State, from: &Sender, agent: &str) -> Option<String> {
    let Sender::Agent(_) = from else { return None };
    let name = agent.trim();
    let key = if name.contains('/') {
        mork_types::AgentKey::new(name)
    } else {
        mork_types::AgentKey::new(format!("{}/{name}", crate::messages::places::MAIN))
    };
    let target = state.agents.get(&key)?;
    (target.role == Role::Builder).then(|| {
        format!("{} is a card's builder, whose model the router, the operator or an orchestrator picks", target.key)
    })
}

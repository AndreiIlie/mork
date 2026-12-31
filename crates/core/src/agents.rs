//! Agents and their turns (1.4, 3.3): a seat's turns planned, prepared and settled, its replies checked, its session,
//! model and prompts, a foreman's children, its closing turn, and its DM, stop and resume (4.13.7).

pub mod cache;
pub mod checkout;
pub mod children;
pub mod choice;
pub mod closing;
pub mod costs;
pub(crate) mod credits;
pub mod ends;
pub mod expiry;
pub(crate) mod foremen;
pub mod fresh;
pub mod held;
pub mod lesson;
pub mod models;
pub mod needed_images;
pub mod pools;
pub mod prompt;
pub mod recovery;
pub mod reply;
pub mod resets;
pub mod seats;
pub mod stalled;
pub mod stance;
pub mod turns;
pub mod usage;
pub mod vibe_quota;

use mork_types::Command;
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
    } else if let Command::PoolReset { pool, timestamp } = cmd {
        resets::command(state, from, pool, timestamp, ctx)
    } else if matches!(cmd, Command::Stance { .. }) {
        stance::command(state, from, cmd, ctx)
    } else if matches!(cmd, Command::Pick { .. }) {
        models::pick(state, from, cmd, ctx)
    } else {
        Decision::refused(format!("`{}` isn't an agent's command", cmd.name()))
    }
}

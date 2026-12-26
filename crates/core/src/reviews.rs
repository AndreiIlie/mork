//! Review cards, of a colleague's PR or branch, and our cards' PR reviews.

pub mod cards;
pub(crate) mod checks;
pub mod end;
pub mod findings;
pub mod gate;
pub(crate) mod history;
pub(crate) mod picks;
pub mod registry;
pub(crate) mod responses;
pub mod results;
pub(crate) mod retire;
pub mod reword;
pub mod rounds;
// The standard colleague bar filters these ESLint core rules as house style.
mod style_rules;
mod threads;
pub mod tickets;
pub mod triage;
pub mod verdict;
pub mod watch;

use mork_types::Command;
use mork_types::state::Sender;

use crate::decide::{Ctx, Decision};
use crate::state::State;

/// One of the reviews' commands, past the buzz.
pub fn command(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    if let Command::Review { project, pr, difficulty } = cmd {
        cards::review(state, project, *pr, false, difficulty, ctx)
    } else if let Command::ReviewMerge { project, pr, difficulty } = cmd {
        cards::review(state, project, *pr, true, difficulty, ctx)
    } else if let Command::ReviewBranch { project, branch, difficulty } = cmd {
        cards::branch(state, project, branch, difficulty, ctx)
    } else if let Command::Post { card } = cmd {
        findings::post(state, card.as_str(), ctx)
    } else if let Command::Resolve { card, n, declined, dropped } = cmd {
        match (declined.unwrap_or(false), dropped.as_deref()) {
            (true, Some(_)) => Decision::refused("`declined` and `dropped` are different resolutions: choose one"),
            (false, Some(text)) => responses::respond(state, from, card, (*n, text, true), ctx),
            (declined, None) => findings::resolve(state, from, card, *n, declined, ctx),
        }
    } else if let Command::Answer { card, n, text } = cmd {
        responses::respond(state, from, card, (*n, text, false), ctx)
    } else if let Command::Reword { card, n, summary, proof } = cmd {
        let words = reword::Words { summary: summary.as_deref(), proof: proof.as_deref() };
        reword::reword(state, from, card, *n, &words, ctx)
    } else if let Command::Rereview { card, difficulty } = cmd {
        cards::rereview(state, card, difficulty.as_deref(), ctx)
    } else if let Command::Triage { card, fix, decline, builder } = cmd {
        triage::answer(state, from, card, fix, decline, builder, ctx)
    } else {
        Decision::refused(format!("`{}` isn't a review's command", cmd.name()))
    }
}

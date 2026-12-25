//! What follows when a container seat has no login to start on, or its pool's login becomes another account's while its
//! turn runs.

use std::collections::BTreeMap;

use mork_types::state::{MessageKind, Sender, Settlement};
use mork_types::{AgentKey, JobId};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::messages::places::card_of;
use crate::post::Poster;
use crate::state::{Change, State};

/// The seat's turn stays owed behind a red ask until `resume`; a closing turn is given up.
pub(crate) fn held(state: &State, key: &AgentKey, reason: &str, ctx: Ctx<'_>) -> Decision {
    let mut d = Decision::default();
    let Some(a) = state.agents.get(key).cloned() else { return d };
    let mut p = Poster::for_ctx(state, ctx);
    p.journal("login.held", None, json!({"agent": key.as_str(), "reason": reason}));
    if a.retiring.is_some() {
        crate::agents::closing::settled(&mut p, a, &Settlement::Failed { words: reason.to_owned() });
    } else {
        let text = format!("{key}'s turn wasn't started: {reason}. `resume --agent {key}` tries again.");
        crate::container::held(&mut p, a, reason, text);
    }
    p.finish(&mut d);
    d
}

/// Marks the running turns, whose readings and refusals are no longer their pool's, and tells each card once.
pub(crate) fn replaced(state: &State, account: &str, jobs: &[JobId], ctx: Ctx<'_>) -> Decision {
    let mut d = Decision::default();
    let mut p = Poster::for_ctx(state, ctx);
    let mut cards: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    let running = |id: &JobId| state.jobs.get(id).filter(|j| j.settled.is_none() && !j.login_replaced);
    for job in jobs.iter().filter_map(running) {
        let mut marked = job.clone();
        marked.login_replaced = true;
        d.changes.push(Change::PutJob(Box::new(marked)));
        let card = state.agents.get(&job.owner).and_then(|a| card_of(state, &a.place));
        cards.entry(card.map(|c| c.to_string()).unwrap_or_default()).or_default().push(job.owner.as_str());
    }
    let label = ctx.config.pool_label(account);
    for (card, seats) in cards.iter().filter(|(card, _)| !card.is_empty()) {
        p.journal("login.replaced", Some(card), json!({"account": account, "agents": seats}));
        let text = format!(
            "Claude pool `{label}` was signed in to another account during a turn of {}. A running turn \
             finishes on the account it started with, its later usage readings are left out, and the next turn uses the \
             new account.",
            seats.join(" and ")
        );
        p.post(card, Sender::Engine, Some("operator"), MessageKind::Engine, "", &text);
    }
    p.finish(&mut d);
    d
}

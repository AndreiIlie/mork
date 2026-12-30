//! What follows when a container seat has no login to start on, or its pool's login becomes another account's while its
//! turn runs.

use std::collections::BTreeMap;

use mork_types::config::Cli;
use mork_types::job::Live;
use mork_types::state::{Job, MessageKind, Sender, Settlement};
use mork_types::{AgentKey, JobId};
use serde_json::json;

use crate::decide::{Ctx, Decision, SessionSeen};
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
        let text = if crate::agents::expiry::goes_on(&a).is_some() {
            let then = crate::agents::expiry::resume_words(&a);
            format!("{key}'s turn stopped when its access ended, and it wasn't gone on with: {reason}. {then}")
        } else {
            format!("{key}'s turn wasn't started: {reason}. `resume --agent {key}` tries again.")
        };
        crate::container::held(&mut p, a, reason, text);
    }
    p.finish(&mut d);
    d
}

/// Whether a turn that ended in error isn't run again: it would go on under the account that replaced its own. Codex's
/// stream doesn't tell a reached limit from another error.
pub(crate) fn final_error(job: &Job, session: &SessionSeen) -> bool {
    job.login_replaced && (session.refused() || matches!(job.spec.live, Some(Live::Codex { .. })))
}

/// Marks the running turns, whose readings and refusals may no longer be their pool's, and tells each card once.
/// `confirmed` when the pool is known to be another account's.
pub(crate) fn replaced(
    state: &State,
    (cli, account, confirmed): (Cli, Option<&str>, bool),
    jobs: &[JobId],
    ctx: Ctx<'_>,
) -> Decision {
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
    let named = |name: &str| format!("Claude pool `{}`", ctx.config.pool_label(name));
    let login = account.map_or_else(|| crate::agents::models::cli_name(cli).to_owned(), named);
    let (what, next) = if confirmed {
        (format!("{login} was signed in to another account"), "the new account")
    } else {
        (format!("The login of {login} changed, and Mork can't tell whether to another account,"), "the login of then")
    };
    for (card, seats) in cards.iter().filter(|(card, _)| !card.is_empty()) {
        p.journal(
            "login.replaced",
            Some(card),
            json!({"cli": cli.as_str(), "account": account, "agents": seats, "confirmed": confirmed}),
        );
        let text = format!(
            "{what} during a turn of {}. A running turn finishes on the account it started with, \
             its later usage readings are left out, and the next turn uses {next}.",
            seats.join(" and ")
        );
        p.post(card, Sender::Engine, Some("operator"), MessageKind::Engine, "", &text);
    }
    p.finish(&mut d);
    d
}

// A retry or a correction runs its turn's prompt again (fac-18), with what changed since it was asked: today's
// contract and, after a compaction, every standing section (fac-620).

use std::collections::BTreeMap;

use mork_types::JobId;
use mork_types::reply::Role;
use mork_types::state::Agent;

use super::held::{self, Sections};
use super::{fixed, reply_reminder};
use crate::maintenance::manuals::CONTRACT;
use crate::state::State;

/// The turn a rerun asks again: a retry's, its session's opening request when named (fac-626), else the agent's last
/// settled one; or the job a correction corrects.
#[derive(Clone, Copy)]
pub(in crate::agents) enum Asked<'j> {
    Retry(Option<&'j JobId>),
    Correction(&'j JobId),
}

/// A retry's or a correction's prompt (fac-18): it runs under this build's reply schema, so a turn asked under another
/// is given today's contract.
pub(in crate::agents) fn rerun(
    state: &State,
    a: &Agent,
    (asked, resume): (Asked<'_>, bool),
    asked_prompt: &str,
) -> (String, BTreeMap<String, String>) {
    let last = || state.jobs.values().filter(|j| j.owner == a.key && j.settled.is_some()).max_by_key(|j| j.settled_ms);
    let (of, correction) = match asked {
        Asked::Retry(of) => (of, false),
        Asked::Correction(of) => (Some(of), true),
    };
    let asked = of.map_or_else(last, |j| state.jobs.get(j));
    let restore = resume && held::lost(a, asked);
    let prompt = if restore { without_again(asked_prompt) } else { asked_prompt };
    let mut text = asked.and_then(contract_since).map_or_else(|| prompt.to_owned(), |c| format!("{prompt}\n\n{c}"));
    text.push_str(&crate::attachments::current(state, a, prompt));
    // A retry's session holds what its earlier prompt sent, unless it lost it: then only what is given again counts.
    let mut staged = if restore || correction { BTreeMap::new() } else { held::retried(state, a, asked_prompt) };
    let mut s = Sections::holding(a, (correction && !restore).then_some(&a.held));
    // A session that lost its sections reads them again.
    if restore {
        text.push_str(AGAIN);
        fixed(state, a, &mut s, &mut text);
        reply_reminder(state, a, &mut s, &mut text);
    } else if a.role == Role::Builder {
        // A builder's outcomes follow its card, which may have moved since the turn run again was asked (fac-872).
        let mut holds = a.held.clone();
        holds.extend(staged.clone());
        let mut told = Sections::holding(a, Some(&holds));
        reply_reminder(state, a, &mut told, &mut text);
        s.staged.append(&mut told.staged);
    }
    staged.append(&mut s.staged);
    (text, staged)
}

const AGAIN: &str = "\n\n# Your standing sections, again\n\nYour session may no longer hold the sections it was given, as after a compaction of its context: here they are as they stand.\n";

// A rerun's repeated sections replace the ones an earlier rerun added (fac-620).
fn without_again(prompt: &str) -> &str {
    prompt.rsplit_once(AGAIN).map_or(prompt, |(original, _)| original)
}

// The contract it runs under now, replacing the one the turn was asked with; none for this schema's.
fn contract_since(asked: &mork_types::state::Job) -> Option<String> {
    let schema = asked.io_files.get("schema.json").and_then(|s| serde_json::from_str(s).ok())?;
    let (was, now) = (mork_types::reply::version_of(&schema), mork_types::reply::SCHEMA_VERSION);
    (was != now).then(|| {
        format!(
            "The reply contract changed after this turn was first asked, under reply schema {was}; this turn's is {now}. Its whole text replaces the one you were given:\n\n{CONTRACT}\n\n`schema` is {now}."
        )
    })
}

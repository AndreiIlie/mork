//! A reply must pass validation before its hand or messages can be posted.

use mork_types::card::{Mode, Stage};
use mork_types::config::Cli;
use mork_types::reply::{Offered, Outcome, Reply, Role};
use mork_types::state::{Agent, Job};
use serde_json::Value;

use crate::state::State;

// A refusal quotes no more of the CLI's words than this, in characters: they can be a whole answer.
const QUOTED: usize = 300;

/// Parses a reply and scrubs it.
pub(crate) fn read(value: &Value) -> Result<Reply, String> {
    let mut r = parse(value)?;
    clean(&mut r);
    Ok(r)
}

/// Checks a role's reply by its rules, its outcome among those its turn had at launch.
pub(super) fn check(role: Role, r: &Reply, job: &Job) -> Result<(), String> {
    rules(role, allowed(role, job), r)
}

/// A seat's reply schema, the same at every turn of its session, its closing turn included (fac-872).
pub fn schema_of(state: &State, a: &Agent, cli: Cli, with_mork: bool) -> Value {
    let (child, accepts) = (super::children::is_child(a), crate::reviews::registry::accepts(state, a));
    let looks_back = a.role == Role::Foreman
        && crate::messages::places::card_of(state, &a.place)
            .and_then(|id| state.cards.get(&id))
            .is_some_and(|c| c.lookback.is_some());
    mork_types::reply::schema_for(a.role, Offered { child, cli, with_mork, accepts, looks_back })
}

/// The outcomes an agent's turn may end with now: its role's, a builder's `built` only in a writing turn, and its
/// `brief-ready` at brief (fac-616, fac-688).
pub fn outcomes(state: &State, a: &Agent) -> Vec<Outcome> {
    let mut all = a.role.outcomes().to_vec();
    if a.role != Role::Builder {
        return all;
    }
    let room = state.cards.get(a.place.as_str()).filter(|c| c.mode == Mode::Full);
    if !super::checkout::writes(state, a) {
        all.retain(|outcome| *outcome != Outcome::Built);
    }
    if room.filter(|c| c.stage == Stage::Brief).is_none() {
        all.retain(|outcome| *outcome != Outcome::BriefReady);
    }
    all
}

// The turn may end only as it could at launch: the card may have moved since. A job with none recorded takes its
// role's.
fn allowed(role: Role, job: &Job) -> &[Outcome] {
    if job.outcomes.is_empty() { role.outcomes() } else { &job.outcomes }
}

// A CLI's answer that wasn't JSON comes as the CLI's words on it, a string.
fn parse(value: &Value) -> Result<Reply, String> {
    if let Value::String(words) = value {
        let quoted: String = words.chars().take(QUOTED).collect();
        return Err(format!("the reply doesn't parse: {quoted}"));
    }
    serde_json::from_value(value.clone()).map_err(|e| format!("the reply doesn't parse: {e}"))
}

fn rules(role: Role, outcomes: &[Outcome], r: &Reply) -> Result<(), String> {
    if !outcomes.contains(&r.outcome) {
        let allowed: Vec<&str> = outcomes.iter().map(|o| o.as_str()).collect();
        return Err(format!(
            "the outcome `{}` isn't one of the {}'s ({})",
            r.outcome.as_str(),
            role.as_str(),
            allowed.join(", ")
        ));
    }
    for (i, f) in r.findings.iter().enumerate() {
        let n = i + 1;
        if f.file.is_empty() {
            return Err(format!("finding {n} names no file"));
        }
        if f.line < 1 {
            return Err(format!("the finding in {} has line {}, not a whole number from 1", f.file, f.line));
        }
        if f.proof.is_empty() {
            return Err(format!("the finding at {}:{} has no proof", f.file, f.line));
        }
    }
    if let Some((i, m)) = r.messages.iter().enumerate().find(|(_, m)| m.kind.is_none()) {
        return Err(format!("message {}, to `{}`, has no kind: request, response or update", i + 1, m.to));
    }
    Ok(())
}

// Removes terminal control characters and bidirectional overrides, and trims (3.5.3).
pub(crate) fn scrub(s: &str) -> String {
    let kept: String = s
        .chars()
        .filter(|c| !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'))
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect();
    kept.trim().to_owned()
}

fn clean(r: &mut Reply) {
    let h = &mut r.hand;
    for s in [&mut h.headline, &mut h.message, &mut h.reason] {
        *s = scrub(s);
    }
    for s in h.options.iter_mut().chain(&mut h.changes).chain(&mut h.code_shape) {
        *s = scrub(s);
    }
    for s in
        r.handoff.iter_mut().chain(&mut r.fix_difficulty).chain(&mut r.accepted).chain(r.unread.iter_mut().flatten())
    {
        *s = scrub(s);
    }
    // Only a closing turn's feedback is read, from its raw reply: an ordinary turn's is dropped, never stored.
    (r.feedback, r.mork_feedback) = (None, None);
    for m in &mut r.messages {
        m.to = scrub(&m.to);
        m.text = scrub(&m.text);
    }
    for f in &mut r.findings {
        for s in [&mut f.file, &mut f.summary, &mut f.proof] {
            *s = scrub(s);
        }
    }
}

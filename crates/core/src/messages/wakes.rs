//! What wakes a project's orchestrator (fac-265): one line Mork writes for each stream event it relays and for a
//! card that ended. The haiku's prompt is made of these lines alone, so no seat's words may be in one.

use mork_types::action::{ActionStatus, ActionWhat};
use mork_types::card::Card;
use mork_types::note::{Note, NoteWhat};
use mork_types::orchestrator::OrchestratorWhat;
use mork_types::state::ORCHESTRATOR;
use mork_types::{AskId, ProjectId};
use serde::{Deserialize, Serialize};

use crate::state::State;

const GIVEN: &str = "ask given to you: ";

// Given lines already carry their ID verbatim. Opinions name only a place, which can have several asks.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub enum Entry {
    Line(String),
    Opinion { ask: AskId, text: String },
}

impl Entry {
    pub fn from_event(what: &OrchestratorWhat) -> Option<Self> {
        let text = line(what)?;
        if let OrchestratorWhat::Opinion { ask, .. } = what {
            Some(Self::Opinion { ask: ask.ask.clone(), text })
        } else {
            Some(Self::Line(text))
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Self::Line(text) | Self::Opinion { text, .. } => text,
        }
    }

    pub fn live(&self, state: &State) -> bool {
        let id = match self {
            Self::Line(text) => text.strip_prefix(GIVEN),
            Self::Opinion { ask, .. } => Some(ask.as_str()),
        };
        // Startup loads all open asks, even for ended cards.
        id.is_none_or(|id| state.asks.get(id).is_some_and(|ask| ask.open))
    }
}

/// The line for `what`, in engine text alone, or none: an ask given to the orchestrators, an `opinion`, a review,
/// a request (fac-474) and any other message from an orchestrator (fac-668).
pub fn line(what: &OrchestratorWhat) -> Option<String> {
    Some(match what {
        OrchestratorWhat::Given(a) => format!("{GIVEN}{}", a.ask),
        OrchestratorWhat::Opinion { ask, text } => format!("{} Ask in {}.", one_line(text), ask.place),
        OrchestratorWhat::Review { text, .. } => one_line(text),
        OrchestratorWhat::Message { from, place, request: true, .. } => format!("request from {from} in {place}"),
        // An orchestrator is a stream message's sender only to the others; one not a request gives its `message from` line.
        OrchestratorWhat::Message { from, place, .. } if from.starts_with(ORCHESTRATOR) => {
            format!("message from {from} in {place}")
        }
        OrchestratorWhat::Message { .. } | OrchestratorWhat::AskOpened(_) | OrchestratorWhat::AskClosed(_) => {
            return None;
        }
    })
}

/// Whether a card that ended has settled (fac-287): its seats' closing turns ended and its clone, or its builder's
/// container, gone, its handoff copied first. Only then does its line say all it left.
pub fn settled(state: &State, card: &Card) -> bool {
    let id = card.id.as_str();
    let closing = state.agents.values().any(|a| a.retiring.is_some() && a.key.as_str().split('/').next() == Some(id));
    // A held removal is its handoff not yet copied: retried it runs again, dropped or done by hand it ends.
    let held = state.actions.values().any(|x| {
        matches!(&x.what, ActionWhat::RemoveClone { card: c, run, .. } if *c == card.id && *run == card.run)
            && matches!(x.status, ActionStatus::Held)
    });
    // So is its sandbox, which may hold a handoff of its own.
    let boxed = state.sandboxes.get(&card.id).is_some_and(|s| s.run == card.run);
    // And the container of its builder, whose clone's handoff is copied as it goes.
    let builder = crate::container::clones::builder(&card.id);
    let contained = crate::container::clones::owns(card)
        && state.containers.values().any(|c| c.agent == builder && c.run == card.run);
    !closing && !held && !boxed && !contained && !crate::agents::closing::clone_going(state, id)
}

/// The line for a card whose run ended, done or closed, and what it left among the notes `notes` lists under its
/// project (fac-592), Mork's a seat of another project's card filed not counted; no title, a seat's words.
pub fn ended(state: &State, card: &Card, mork: Option<&ProjectId>) -> String {
    let mut counts = [0usize; 5];
    let kept = |n: &&Note| n.card.as_ref() == Some(&card.id) && crate::memory::under(n, mork) == Some(&card.project);
    for n in state.notes.values().filter(kept) {
        // A survey answer is kept from before the closing turn: no card ends leaving one now.
        let kind = match n.what {
            NoteWhat::Feedback { .. } => 0,
            NoteWhat::Lesson { .. } => 1,
            NoteWhat::Smell { .. } => 2,
            NoteWhat::Handoff { .. } => 3,
            NoteWhat::Proposal { .. } => 4,
            NoteWhat::Survey { .. } => continue,
        };
        counts[kind] += 1;
    }
    let names = [
        ("a feedback", "feedbacks"),
        ("a lesson", "lessons"),
        ("a code smell", "code smells"),
        ("a handoff", "handoffs"),
        ("a proposal", "proposals"),
    ];
    let left: Vec<String> = counts
        .iter()
        .zip(names)
        .filter(|(n, _)| **n > 0)
        .map(|(n, (one, many))| if *n == 1 { one.to_owned() } else { format!("{n} {many}") })
        .collect();
    let line = format!("{} is {}", card.id, card.stage.as_str());
    match left.split_last() {
        None => line,
        Some((last, [])) => format!("{line}, left {last}"),
        Some((last, rest)) => format!("{line}, left {} and {last}", rest.join(", ")),
    }
}

// An engine's text, whole, on one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

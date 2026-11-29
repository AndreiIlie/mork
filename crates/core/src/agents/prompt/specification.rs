use std::fmt::Write as _;

use mork_types::card::Mode;
use mork_types::reply::Role;
use mork_types::state::Agent;

use super::card_of;
use super::held::Sections;
use crate::state::State;

const SPECIFICATION: &str = "You hold this card's specification. Raise open questions in your flagged hand under the card's delegation and record every settled decision.";
const RECAP: &str = "Before recapping, cut the deliverables and spawn a builder for each with its axes. End `brief-ready` with the plan and sketch. The builders challenge it before it can be offered. Settle objections with their builders. Raise an objection a builder still holds after your refusal in your flagged hand with both positions.";

pub(super) fn specification(state: &State, a: &Agent, s: &mut Sections<'_>, out: &mut String) {
    let Some(c) = card_of(state, a).filter(|c| c.mode == Mode::Full && a.role == Role::Foreman) else { return };
    if a.place.as_str() != c.id.as_str() {
        if crate::lifecycle::mock::open(c) {
            out.push_str(
                "\nThe card's room foreman makes and offers the mock. This DM waits for the mock's approval.\n",
            );
        }
        return;
    }
    if crate::lifecycle::mock::open(c) {
        return crate::lifecycle::mock::standing(c, s, out);
    }
    if crate::lifecycle::mock::baseline(c) {
        out.push_str("\n## The baseline\n\nThis visual card is at its baseline step.\n");
        return;
    }
    if s.sends("specification", SPECIFICATION) {
        let _ = writeln!(out, "\n## The specification\n\n{SPECIFICATION}");
    }
    if !crate::lifecycle::facts::agreeing(c) {
        return;
    }
    if s.sends("recap", RECAP) {
        let _ = writeln!(out, "\n{RECAP}");
    }
    if let Some(challenge) = &c.builder_challenge {
        let owed = challenge.pending.keys().map(|k| k.as_str()).collect::<Vec<_>>().join(", ");
        let _ = writeln!(out, "\nWaiting for challenge answers from {owed}.");
    } else if c.recap {
        out.push_str("\nThe plan waits for approval.\n");
    }
    if c.draft.is_none() {
        latest_ask(state, a, c.first_seq, out);
    }
    if let Some(draft) = c.draft.as_deref().filter(|d| s.sends("plan", d)) {
        let _ = writeln!(out, "\n{draft}");
    }
    if crate::lifecycle::mock::briefing(c) {
        crate::lifecycle::mock::at_brief(s, out);
    }
}

fn latest_ask(state: &State, a: &Agent, first: u64, out: &mut String) {
    use mork_types::ask::AskKind;
    let last = state
        .asks
        .values()
        .filter(|ask| {
            ask.kind == AskKind::Answer && ask.agent.as_ref() == Some(&a.key) && ask.seq.is_some_and(|seq| seq >= first)
        })
        .max_by_key(|ask| ask.seq);
    if let Some(ask) = last {
        let status = if ask.open {
            "open"
        } else if ask.answered_ms.is_some() {
            "answered"
        } else {
            "closed"
        };
        let _ = writeln!(out, "Your latest ask is {status}: {}", ask.text);
    }
}

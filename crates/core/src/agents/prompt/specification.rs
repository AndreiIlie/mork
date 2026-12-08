use std::fmt::Write as _;

use mork_types::ask::Ask;
use mork_types::card::Mode;
use mork_types::reply::Role;
use mork_types::state::{Agent, Message, Sender};

use super::card_of;
use super::held::Sections;
use crate::state::State;

const SPECIFICATION: &str = "You hold this card's specification. Raise open questions in your flagged hand under the card's delegation and record every settled decision.";
const RECAP: &str = "Record the ordered outline with `deliverables`. Read the base, or the finished deliverables' committed diff and handoffs, settle the current deliverable’s questions and end `brief-ready` with its standalone plan, proof and sketch.";
const WALK: &str = "Delegation is off: before any recap, walk the operator through the plan one piece per flagged hand, bottom-up, as step 3 of the `agreeing-a-specification` skill says, a piece needing no fork to be asked. Name tables, columns, modules, routes and functions by their exact names, and answer a why about the design with your own engineering opinion first. Once every piece is settled, record the ordered outline with `deliverables` and end `brief-ready` with the current deliverable's standalone plan, proof and sketch, repeating the settled pieces and adding nothing.";

pub(super) fn specification(state: &State, a: &Agent, s: &mut Sections<'_>, out: &mut String) {
    let Some(c) = card_of(state, a).filter(|c| c.mode == Mode::Full && a.role == Role::Builder) else { return };
    if a.place.as_str() != c.id.as_str() {
        if crate::lifecycle::mock::open(c) {
            out.push_str(
                "\nThe card's room builder makes and offers the mock. This DM waits for the mock's approval.\n",
            );
        }
        return;
    }
    if crate::lifecycle::mock::open(c) {
        return crate::lifecycle::mock::standing(c, s, out);
    }
    if s.sends("specification", SPECIFICATION) {
        let _ = writeln!(out, "\n## The specification\n\n{SPECIFICATION}");
    }
    finished(c, s, out);
    if let Some(current) = c.plan.as_ref().and_then(|p| p.deliverable()) {
        let _ = writeln!(out, "\nCurrent deliverable: {}. {}", current.name, current.intent);
    }
    if !crate::lifecycle::facts::agreeing(c) {
        return;
    }
    let recap = if c.delegated { RECAP } else { WALK };
    if s.sends("recap", recap) {
        let _ = writeln!(out, "\n{recap}");
    }
    if c.recap {
        out.push_str("\nThe plan waits for approval.\n");
    }
    if c.draft.is_none() {
        latest_ask(state, a, c.first_seq, out);
    }
    if let Some(draft) = c.draft.as_deref().filter(|d| s.sends("plan", d)) {
        let _ = writeln!(out, "\n{draft}");
    }
    if crate::lifecycle::mock::briefing(c) {
        crate::lifecycle::mock::at_brief(c, s, out);
    }
}

// The finished deliverables' handoffs, which a fresh session after a rollover reads beside the committed diff.
fn finished(c: &mork_types::card::Card, s: &mut Sections<'_>, out: &mut String) {
    let mut text = String::new();
    for d in c.plan.iter().flat_map(|p| &p.deliverables) {
        let (Some(handoff), Some(head)) = (&d.handoff, d.approved.as_ref().and_then(|a| a.verified.as_ref())) else {
            continue;
        };
        let _ = write!(text, "\n### {} (finished at {head})\n\n{}\n", d.name, handoff.trim());
    }
    if !text.is_empty() && s.sends("handoffs", &text) {
        let _ = write!(out, "\n## Finished deliverables\n{text}");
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
    let Some(ask) = last else { return };
    if ask.open {
        let _ = writeln!(out, "Your latest ask is open: {}", ask.text);
    } else if let Some(at) = ask.answered_ms {
        // The ask's own words are labelled apart: after "answered:" a seat read them as the answer (fac-913).
        let _ = writeln!(out, "Your latest ask is answered.\nYou asked: {}", ask.text);
        if let Some(m) = closing_reply(state, ask, at) {
            let chose = m.choice.map(|n| format!(" (option {n} of your ask)")).unwrap_or_default();
            let _ = writeln!(out, "{} answered: {}{chose}", super::author(m), m.text);
        }
    } else {
        let _ = writeln!(out, "Your latest ask is closed: {}", ask.text);
    }
}

// The message that answered an ask: the operator's or an orchestrator's, posted in the decision that closed it.
fn closing_reply<'s>(state: &'s State, ask: &Ask, at: i64) -> Option<&'s Message> {
    let after = ask.seq.unwrap_or_default();
    state
        .messages_in(ask.place.as_str())
        .find(|m| m.seq > after && m.time == at && (m.from == Sender::Operator || m.from.is_orchestrator()))
}

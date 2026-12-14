use std::fmt::Write as _;

use mork_types::ask::Ask;
use mork_types::card::Mode;
use mork_types::reply::Role;
use mork_types::state::{Agent, Message, Sender};

use super::card_of;
use super::held::Sections;
use crate::state::State;

const SPECIFICATION: &str = "You hold this card's specification. Raise open questions and challenges in your flagged hand, which reaches the project's orchestrator, and record every settled decision.";
const FIRST_SESSION: &str = "This first session checks the agreed specification on the card against the code, with no layer-by-layer co-design and no per-deliverable plan yet. Look for missed cases, failure paths and conflicts with existing code; propose a simpler alternative or recommend dropping the approach if warranted. Resolve each challenge as an ask in your flagged hand to the project's orchestrator and record each settled decision with `card.change --decision` citing the ask (a question, reaction, suggestion or notification settles nothing). Cut the card into ordered deliverables with `deliverables` (`Title | Intent | Difficulty`, rating every deliverable per builder topic; one deliverable by default), then end `brief-ready` with the outline recap and sketch and what the first deliverable's fresh session must know in `handoff` (`review` null).";
const RECAP: &str = "Read the base, or the finished deliverables' committed diff and handoffs, settle any remaining questions for the current deliverable and write its plan as its board with `board.write`: one node for each choice the operator could correct, using one lane per storage technology (such as MySQL, Redis, DuckDB, Local disk / object storage) and terse node text (no essay prose: a Markdown `Column | Type | Key / Notes` table for a DB table, a `Key | Value | TTL` table for Redis, short lines otherwise) holding the mechanism, what it removes, its proof and its risk. The outline is settled: `deliverables` is refused now, and only `brief` sends the card back to cut it again.";
const DELIVERABLE_DESIGN: &str = "Settle implementation details yourself. Ask in your flagged hand only a genuine choice between defensible options that is expensive to undo (persisted data or its format, a public interface, money, permissions or security), foundational to later decisions, a proposed departure from the agreed specification or a standing decision, or a factual claim about existing code or behavior the repository refutes. Record each default that sets aside a defensible alternative in the plan node it concerns.";
const END: &str = "Once every touched layer is on the board and its nodes hold the plan whole, each with its proof, end `brief-ready` with a short note in `message`, `changes` and `code_shape` empty, and `review` and `handoff` null. The engine generates the plan's text from the board. Nothing outside a node reaches it.";
const NAMES: &str = "Name tables, columns, modules, routes and functions by their exact names in every ask and answer, and answer a why about the design with your own engineering opinion first. Open an ask whose question is about existing code, config or schema with those lines in a code block of 5 to 15 lines, the file and line numbers on the line above it, then at most 2 sentences, the question one of them.";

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
    let planned = crate::lifecycle::facts::outline_approved(c);
    if let Some(current) = c.plan.as_ref().and_then(|p| p.deliverable()).filter(|_| planned) {
        let _ = writeln!(out, "\nCurrent deliverable: {}. {}", current.name, current.intent);
    }
    if !crate::lifecycle::facts::agreeing(c) {
        return;
    }
    let recap = walk(planned, c.visual);
    if s.sends("recap", &recap) {
        let _ = writeln!(out, "\n{recap}");
    }
    if c.recap {
        let _ = writeln!(out, "\nThe {} waits for approval.", if planned { "plan" } else { "outline" });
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

// What a brief asks of its session (fac-964, fac-974, fac-982): checking the agreed spec and cutting rated
// deliverables in the first session, then planning each deliverable on its board once the outline is approved.
fn walk(planned: bool, visual: bool) -> String {
    if !planned {
        return format!("{FIRST_SESSION} {NAMES}");
    }
    let approval = if visual {
        "The engine offers the plan with the mock for the operator's approval."
    } else {
        "The engine records the plan under the outline's approval and starts the build with no further approve."
    };
    format!("{RECAP} {DELIVERABLE_DESIGN} {NAMES} {END} {approval}")
}

// The outline's handoff and the finished deliverables', which a fresh session reads beside the committed diff.
fn finished(c: &mork_types::card::Card, s: &mut Sections<'_>, out: &mut String) {
    let outline =
        c.plan.as_ref().and_then(|p| p.handoff.as_deref()).filter(|_| crate::lifecycle::facts::outline_approved(c));
    let outline = outline.map(|first| format!("\n## The outline's handoff\n\n{}\n", first.trim())).unwrap_or_default();
    let mut text = String::new();
    for d in c.plan.iter().flat_map(|p| &p.deliverables) {
        let (Some(handoff), Some(head)) = (&d.handoff, d.approved.as_ref().and_then(|a| a.verified.as_ref())) else {
            continue;
        };
        let _ = write!(text, "\n### {} (finished at {head})\n\n{}\n", d.name, handoff.trim());
    }
    if !text.is_empty() {
        text = format!("\n## Finished deliverables\n{text}");
    }
    let text = format!("{outline}{text}");
    if !text.is_empty() && s.sends("handoffs", &text) {
        out.push_str(&text);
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
        // The ask's own words are labelled apart from the reply: run together, a seat read them as the answer (fac-913).
        let _ = writeln!(out, "Your latest ask closed on a reply.\nYou asked: {}", ask.text);
        if let Some(m) = closing_reply(state, ask, at) {
            let chose = m.choice.map(|n| format!(" (option {n} of your ask)")).unwrap_or_default();
            let _ = writeln!(out, "{} replied: {}{chose}", super::author(m), m.text);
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

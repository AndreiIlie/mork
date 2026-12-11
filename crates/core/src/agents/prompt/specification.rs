use std::fmt::Write as _;

use mork_types::ask::Ask;
use mork_types::card::Mode;
use mork_types::reply::Role;
use mork_types::state::{Agent, Message, Sender};

use super::card_of;
use super::held::Sections;
use crate::state::State;

const SPECIFICATION: &str = "You hold this card's specification. Raise open questions in your flagged hand under the card's delegation and record every settled decision.";
const SPEC_RECAP: &str = "This is Spec: settle the card's rough outline and plan no deliverable. Cut the card into ordered deliverables with `deliverables`, one by default, then end `brief-ready` with the outline's recap and sketch, the first deliverable's difficulty per builder topic in `next_difficulty` and what its fresh session must know in `handoff`.";
const RECAP: &str = "Read the base, or the finished deliverables' committed diff and handoffs, settle the current deliverable’s questions and write its plan as its board with `board.write`: one node for each choice the operator could correct, using one lane per storage technology (such as MySQL, Redis, DuckDB, Local disk / object storage) and terse node text (no essay prose: a Markdown `Column | Type | Key / Notes` table for a DB table, a `Key | Value | TTL` table for Redis, short lines otherwise) holding the mechanism, what it removes, its proof and its risk. Then end `brief-ready` with a short note in `message` and `changes` and `code_shape` empty: the engine generates the plan's text from the board, records it under the outline's approval, and starts the build with no further approve. The outline is settled: `deliverables` is refused now, and only `brief` sends the card back to cut it again.";
const VISUAL_RECAP: &str = "Read the base, or the finished deliverables' committed diff and handoffs, settle the current deliverable’s questions and write its plan as its board with `board.write`: one node for each choice the operator could correct, using one lane per storage technology (such as MySQL, Redis, DuckDB, Local disk / object storage) and terse node text (no essay prose: a Markdown `Column | Type | Key / Notes` table for a DB table, a `Key | Value | TTL` table for Redis, short lines otherwise) holding the mechanism, what it removes, its proof and its risk. Then end `brief-ready` with a short note in `message` and `changes` and `code_shape` empty: the engine generates the plan's text from the board and offers it with the mock for the operator's approval, and nothing outside a node reaches it. The outline is settled: `deliverables` is refused now, and only `brief` sends the card back to cut it again.";
const SPAR: &str = "Delegation is off: before any recap, spar the design with the operator as step 3 of the `agreeing-a-specification` skill says.";
const LAYERS: &str = "choosing them from the suggested list (UI for the visual part alone, UI controller for frontend work that is not visual, Route / Network, Validation, Service, Concurrency, one lane per storage technology such as MySQL, Redis, DuckDB or Local disk / object storage, Third party) and adding another when the operator asks for one";
const SPEC_WALK: &str = "This is Spec: take the layers the card touches bottom-up, one per flagged hand, at the card's level (what each holds and how they connect, leaving exact names and proof to the deliverables)";
const WALK: &str = "Take the layers the current deliverable touches bottom-up, one per flagged hand, in exact names, sparring again a layer the card already settles only where this plan changes it";
const PLAN_TAIL: &str = "Do not spar test verification or ask the operator what tests to write: tests and proof belong to you under the repository's `AGENTS.md`, written directly into each node's plan text. Spar production validation after the layers, the same way with a flagged hand, only when this deliverable introduces a production outcome check, rollout verification, or monitoring surface.";
const METHOD: &str = "Open a layer with only the existing code's facts that bear on it and one open question asking for his design of that layer, with no design, recommendation or leaning of yours and with `options` empty, `pick` 0 and `reason` empty: a layer ask keeps this open form whatever the output style says of questions. What the card's words already give for a layer is his attempt at it: open that layer with the facts and your review. Review his attempt for real faults (races, locking, query paths, partial failures, a simpler design, canonical terms), each stated as the concrete case that breaks it, with no flattery and no objection you do not hold. When he answers `propose`, draft that layer yourself and put the draft to him for correction. Record each layer as a decision when it settles, and draw it with `board.write` (the board keeps layers top-down while sparring stays bottom-up, with terse nodes: Markdown `Column | Type | Key / Notes` tables for DB tables, `Key | Value | TTL` tables for Redis, short lines otherwise), which lands on the board of the row the card is in. On a visual card, spar the layers below the screens first, reproduce today's pages in the mock, open the UI layer with their screenshots and change the mock only from his attempt or his `propose`. Name tables, columns, modules, routes and functions by their exact names, and answer a why about the design with your own engineering opinion first.";
const SPEC_END: &str = "Once every touched layer and the split are settled, record the ordered outline with `deliverables` and end `brief-ready` with the outline's recap and sketch, the first deliverable's difficulty per builder topic in `next_difficulty` and what its fresh session must know in `handoff`, repeating the settled layers and adding nothing.";
const END: &str = "Once every touched layer is settled and its nodes hold the plan whole, each with its proof, end `brief-ready` with a short note in `message` and `changes` and `code_shape` empty: the engine generates the plan's text from the board (repeating the settled layers and adding nothing), records it under the outline's approval, and starts the build with no further approve.";
const VISUAL_END: &str = "Once every touched layer is settled and its nodes hold the plan whole, each with its proof, end `brief-ready` with a short note in `message` and `changes` and `code_shape` empty: the engine generates the plan's text from the board (repeating the settled layers and adding nothing) and offers it with the mock for the operator's approval.";
const NAMES: &str = "Name tables, columns, modules, routes and functions by their exact names in every ask and answer, and answer a why about the design with your own engineering opinion first.";

/// Whether `a` spars a card's design with the operator: a full card's builder in the card's own room, its card
/// agreeing its plan with delegation off.
pub(super) fn sparring(state: &State, a: &Agent) -> bool {
    card_of(state, a).is_some_and(|c| {
        c.mode == Mode::Full
            && a.role == Role::Builder
            && a.place.as_str() == c.id.as_str()
            && crate::lifecycle::facts::agreeing(c)
            && !c.delegated
    })
}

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
    let recap = walk(sparring(state, a), planned, c.gives_asks(), c.visual);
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

// What a brief asks of its session (fac-964, fac-974): the outline in Spec, the current deliverable's plan once the
// outline is approved, sparred layer by layer with delegation off.
fn walk(sparring: bool, planned: bool, gives_asks: bool, visual: bool) -> String {
    let recap = if planned { if visual { VISUAL_RECAP } else { RECAP } } else { SPEC_RECAP };
    if !sparring {
        return if gives_asks { recap.to_owned() } else { format!("{recap} {NAMES}") };
    }
    if planned {
        let end = if visual { VISUAL_END } else { END };
        format!("{SPAR} {WALK}, {LAYERS}. {PLAN_TAIL} {METHOD} {end}")
    } else {
        format!("{SPAR} {SPEC_WALK}, {LAYERS}; then, sparred the same way, the deliverable split. {METHOD} {SPEC_END}")
    }
}

// The outline's handoff and the finished deliverables', which a fresh session reads beside the committed diff.
fn finished(c: &mork_types::card::Card, s: &mut Sections<'_>, out: &mut String) {
    let outline =
        c.plan.as_ref().and_then(|p| p.handoff.as_ref()).filter(|_| crate::lifecycle::facts::outline_approved(c));
    let outline =
        outline.map(|first| format!("\n## The outline's handoff\n\n{}\n", first.handoff.trim())).unwrap_or_default();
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

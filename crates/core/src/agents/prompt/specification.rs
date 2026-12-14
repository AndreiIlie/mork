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
const RECAP: &str = "Read the base, or the finished deliverables' committed diff and handoffs, settle the current deliverable’s questions and write its plan as its board with `board.write`: one node for each choice the operator could correct, using one lane per storage technology (such as MySQL, Redis, DuckDB, Local disk / object storage) and terse node text (no essay prose: a Markdown `Column | Type | Key / Notes` table for a DB table, a `Key | Value | TTL` table for Redis, short lines otherwise) holding the mechanism, what it removes, its proof and its risk. The outline is settled: `deliverables` is refused now, and only `brief` sends the card back to cut it again.";
const SPAR: &str = "Delegation is off: before any recap, spar the design with the operator as step 3 of the `agreeing-a-specification` skill says.";
const LAYERS: &str = "choosing them from the suggested list (UI for the visual part alone, UI controller for frontend work that is not visual, Route / Network, Validation, Service, Concurrency, one lane per storage technology such as MySQL, Redis, DuckDB or Local disk / object storage, Third party) and adding another when the operator asks for one";
const SPEC_WALK: &str = "This is Spec: take the layers the card touches bottom-up, one flagged hand per layer that holds a real fork, at the card's level (what each holds and how they connect, leaving exact names and proof to the deliverables)";
const WALK: &str = "Take the layers the current deliverable touches bottom-up, one flagged hand per layer that holds a real fork, in exact names, sparring again a layer the card already settles only where this plan changes it";
const PLAN_TAIL: &str = "Do not spar test verification or ask the operator what tests to write: tests and proof belong to you under the repository's `AGENTS.md`, written directly into each node's plan text. Spar production validation after the layers, the same way with a flagged hand, only when this deliverable introduces a production outcome check, rollout verification, or monitoring surface.";
const METHOD: &str = "A touched layer with no real fork (fixed by a standard, a repository convention or plain plumbing) gets no ask and no decision note: write it on the board as one node of one line naming what fixes it, with its proof too in a deliverable's plan, and raise your hand at the next layer that holds a fork. Open a layer's ask with the existing code, config or schema lines its question is about, in a code block of 5 to 15 lines with the file and line numbers on the line above it, then at most 2 sentences, one of them the open question asking for his design of that layer, with no design, recommendation or leaning of yours and with `options` empty, `pick` 0 and `reason` empty: a layer ask keeps this open form whatever the output style says of questions. Every other ask at this brief whose question is about existing code, config or schema opens with its lines the same way and keeps the decision form. Only the card's problem is his words: what the card proposes for a layer is the card's proposal, never his attempt, so open that layer with the lines, your judgement of the proposal on its merit and the question, and say the card proposes it, never that he asked for it. Review his attempt for real faults (races, locking, query paths, partial failures, a simpler design, canonical terms), each stated as the concrete case that breaks it, with no flattery and no objection you do not hold. When he answers `propose`, draft that layer yourself and put the draft to him for correction. Record each sparred layer as a decision when it settles, and draw it with `board.write` (the board keeps layers top-down while sparring stays bottom-up, with terse nodes: Markdown `Column | Type | Key / Notes` tables for DB tables, `Key | Value | TTL` tables for Redis, short lines otherwise), which lands on the board of the row the card is in. On a visual card, spar the layers below the screens first, reproduce today's pages in the mock, open the UI layer with their screenshots and change the mock only from his attempt or his `propose`. Name tables, columns, modules, routes and functions by their exact names, and answer a why about the design with your own engineering opinion first.";
const SPEC_END: &str = "Once every touched layer that holds a fork and the split are settled, record the ordered outline with `deliverables` and end `brief-ready` with the outline's recap and sketch, the first deliverable's difficulty per builder topic in `next_difficulty` and what its fresh session must know in `handoff`, repeating the settled layers and the no-fork layers' lines and adding nothing.";
const END: &str = "Once every touched layer is settled or, holding no fork, written on the board, and its nodes hold the plan whole, each with its proof, end `brief-ready` with a short note in `message` and `changes` and `code_shape` empty. The engine generates the plan's text from the board. Nothing outside a node reaches it.";
/// What a brief asks of the builder that leads its design, at Delegated and Self-sustained: when to ask, and the
/// defaults it tells the operator as it settles them.
pub(crate) const LEADS: &str = "At this level you lead the design. Ask only a genuine choice between defensible options that is expensive to undo (persisted data or its format, a public interface, money, permissions or security), foundational to later decisions, or one the operator could reasonably be expected to explain and defend professionally (a storage or schema choice, what users see on conflicting edits; rarely an internal mechanism such as how browser tabs coordinate), a proposed departure from the card or a standing decision, or a factual claim about existing code or behavior the repository refutes. Settle every other implementation detail yourself. The moment you settle a default that sets aside a defensible alternative or a behaviour he might expect, tell him in one or two sentences (the choice, its why and the alternative set aside) with `mork ctl say <card> --to operator --kind update`: it wakes nobody and settles nothing, so never word it as options, never end a turn for it and record no decision note; a default a standard, a repository convention or plain plumbing fixes is not told. Record each default told in the outline's sketch or in the plan node it concerns, and keep the outline recap's `message` to a sentence or two on what the card will do, repeating no default told and no recorded decision.";
/// What Spec asks of the builder at every delegation level: the operator's explicit scope changes are carried into
/// the deliverables, and the outline's approval binds the agreed scope.
pub(crate) const SPEC_SCOPE: &str = "In Spec the initial card is a starting point: when the operator explicitly changes or widens the scope in his own words, record it with `card.change --decision`, naming its departure from the initial card, and carry it into the deliverables, never asking again only because it goes beyond the card's original wording and never sending him to another card. Challenge a concrete consequence and raise each choice his words leave open one ask at a time. His question or reaction still settles nothing, a widening you or an orchestrator propose is still his to decide, and the outline's approval binds the agreed scope for the build.";
const NAMES: &str = "Name tables, columns, modules, routes and functions by their exact names in every ask and answer, and answer a why about the design with your own engineering opinion first. Open an ask whose question is about existing code, config or schema with those lines in a code block of 5 to 15 lines, the file and line numbers on the line above it, then at most 2 sentences, the question one of them. Say of a solution detail in the card that the card proposes it, never that the operator asked for it.";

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
    let recap = walk(sparring(state, a), planned, c.visual);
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
// outline is approved, sparred layer by layer with delegation off and led by the builder at the other levels.
fn walk(sparring: bool, planned: bool, visual: bool) -> String {
    let instructions = if !sparring {
        format!("{} {LEADS} {NAMES}", if planned { RECAP } else { SPEC_RECAP })
    } else if planned {
        format!("{SPAR} {WALK}, {LAYERS}. {PLAN_TAIL} {METHOD}")
    } else {
        format!("{SPAR} {SPEC_WALK}, {LAYERS}; then, sparred the same way, the deliverable split. {METHOD} {SPEC_END}")
    };
    if !planned {
        return format!("{instructions} {SPEC_SCOPE}");
    }
    let approval = if visual {
        "The engine offers the plan with the mock for the operator's approval."
    } else {
        "The engine records the plan under the outline's approval and starts the build with no further approve."
    };
    format!("{instructions} {END} {approval}")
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

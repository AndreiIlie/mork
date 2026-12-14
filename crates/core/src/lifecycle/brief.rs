//! A full card's builder recaps its outline in Spec for one Build gate, then plans each deliverable on its board:
//! non-visual deliverables proceed under the outline's approval; visual ones wait for the operator's plan and mock approve.

use mork_types::ask::{AskKind, Color};
use mork_types::card::{Approval, ApprovedVia, Card, MockStep, Mode, Stage};
use mork_types::reply::{Intent as MessageIntent, Outcome, Reply, Role};
use mork_types::state::{Job, Message, Sender};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::messages::asks::{self, Raise};
use crate::messages::places::{self, Who};
use crate::post::Poster;
use crate::state::State;

/// `approve <card>` accepts an offered outline or plan, or an offered mock.
pub(super) fn approve(
    state: &State,
    from: &Sender,
    id: &str,
    ask: Option<&mork_types::AskId>,
    ctx: Ctx<'_>,
) -> Decision {
    let c = match super::card(state, id) {
        Ok(c) => c,
        Err(d) => return d,
    };
    let kind = if super::mock::open(&c) { AskKind::Mock } else { AskKind::ApproveBrief };
    if ask.is_some_and(|id| {
        !state.asks.get(id).is_some_and(|a| a.open && a.card.as_ref() == Some(&c.id) && a.kind == kind)
    }) {
        return Decision::refused("this approval offer has been withdrawn");
    }
    if super::mock::open(&c) {
        return super::mock::approve(state, c, ctx);
    }
    if c.draft.is_none() || c.stage != Stage::Brief || !c.recap {
        return Decision::refused(format!("{id} has no brief to approve: it is at {}", c.stage.as_str()));
    }
    let mut p = Poster::for_ctx(state, ctx);
    let cid = c.id.clone();
    let approval = Approval { by: from.clone(), via: ApprovedVia::Approve, at_ms: ctx.now };
    if super::facts::outline_approved(&c) {
        approved(&mut p, c, approval, ctx);
    } else if c.plan.as_ref().is_some_and(|plan| {
        plan.handoff.is_some()
            && !plan.deliverables.is_empty()
            && plan.deliverables.iter().all(|d| d.difficulty.is_some())
    }) {
        super::handoff::outlined(&mut p, c, approval, ctx);
    } else {
        return Decision::refused(format!(
            "{id}'s outline lacks a deliverable rating or handoff for its first deliverable: its builder cuts and recaps the outline"
        ));
    }
    let mut d = Decision::ok(json!({"approve": {"card": cid.as_str()}}));
    p.finish(&mut d);
    d
}

/// Approves a non-visual deliverable's waiting plan under the standing outline approval (fac-974).
pub(super) fn auto_approve(p: &mut Poster<'_>, c: Card, approval: Approval, ctx: Ctx<'_>) {
    approved(p, c, Approval { at_ms: ctx.now, ..approval }, ctx);
}

/// Withdraws the recap when the room builder still has a question that could change the deliverable's plan.
pub(super) fn withhold_for_answer(p: &mut Poster<'_>, c: &mut Card) -> bool {
    let builder = crate::messages::requests::agent_of(&c.id, Role::Builder);
    if !p.all_asks().any(|a| a.open && a.kind == AskKind::Answer && a.agent.as_ref() == Some(&builder.key)) {
        return false;
    }
    redraft(p, c);
    crate::messages::requests::tell_agent(
        p,
        &c.id,
        Role::Builder,
        "Recap withheld",
        "Your specification question is still open. Recap again after settling it.",
    );
    true
}

// The approval and the builder's build request commit together.
fn approved(p: &mut Poster<'_>, mut c: Card, approval: Approval, ctx: Ctx<'_>) {
    let Some(draft) = c.draft.take() else { return };
    let cid = c.id.clone();
    let record = json!({"brief": draft, "by": approval.by.label(), "via": approval.via});
    if let Some(plan) = c.plan.as_mut()
        && let Some(d) = plan.deliverables.get_mut(plan.current)
    {
        d.approved = Some(mork_types::plan::ApprovedPlan {
            text: draft.clone(),
            approval: approval.clone(),
            risks: c.risks.clone(),
            verified: None,
        });
    }
    for risk in c.plan.iter().flat_map(|p| &p.deliverables).filter_map(|d| d.approved.as_ref()).flat_map(|a| &a.risks) {
        if !c.risks.contains(risk) {
            c.risks.push(*risk);
        }
    }
    if c.plan.as_ref().is_some_and(|p| p.deliverables.iter().all(|d| d.approved.is_some())) {
        c.previous_plan = None;
    }
    c.approval = Some(approval);
    c.recap = false;
    c.recaps.clear();
    c.stage = Stage::Build;
    let mocked = end_mock(&mut c);
    hand_over(p, &c, ctx);
    p.put_card(c);
    asks::close(p, cid.as_str(), &[AskKind::ApproveBrief]);
    if let Some(c) = p.card(&cid) {
        if let Some(notes) = c.rebrief.filter(|r| r.continued.is_none()).map(|r| r.notes) {
            super::reopen::continued(p, c, notes, super::reopen::Back::Brief);
        } else {
            build(p, c);
        }
    }
    crate::messages::announce::brief_approved(p, &cid, &draft);
    p.journal("brief.approved", Some(cid.as_str()), record);
    if mocked {
        p.journal("mock.ended", Some(cid.as_str()), json!({"step": MockStep::Approved}));
    }
}

// The plan's approve approves a visual card's brief-time mock with it (fac-636): whether one was open.
fn end_mock(c: &mut Card) -> bool {
    let Some(m) = c.mock.as_mut().filter(|m| m.step == MockStep::Open) else {
        return false;
    };
    m.step = MockStep::Approved;
    m.offered = false;
    true
}

// An approve, the outline's or a plan's, releases the researchers its session scouted with and their held reports.
pub(super) fn hand_over(p: &mut Poster<'_>, c: &Card, ctx: Ctx<'_>) {
    if c.mode == Mode::Full {
        let key = crate::messages::requests::agent_of(&c.id, Role::Builder).key;
        crate::agents::children::release_researchers(p, &key, ctx.config);
        if let Some(mut a) = p.agent(&key) {
            a.held_reports = None;
            p.put_agent(a);
        }
    }
}

// Asks the builder to build the approved plan, its checkout now writable, without another recap.
fn build(p: &mut Poster<'_>, c: Card) {
    let cid = c.id.clone();
    let text = build_words(&c);
    p.put_card(c);
    crate::messages::requests::ask_build(p, &cid, &text);
}

// What the request to build the current deliverable asks, ending with the `built` that finishes it.
fn build_words(c: &Card) -> String {
    let name = c.plan.as_ref().and_then(|p| p.deliverable()).map_or("the approved deliverable", |d| d.name.as_str());
    format!(
        "Your checkout is writable now. Implement {name} as approved, publish and mark its tasks with \
         `plan` and `plan.task`, commit it, run the checks gate and the tests of what you touched, then {}.",
        finish_words(c)
    )
}

/// The `built` that finishes the current deliverable: the card's submission after its last, else its rollover.
pub(super) fn finish_words(c: &Card) -> &'static str {
    if super::submission::rolls_over(c) {
        "answer `built` with what the next deliverable's fresh session must know in `handoff` (files changed, \
         helpers and invariants, gotchas) and `review` null"
    } else {
        "answer `built` with the review foreman's difficulty in `review`: it submits the combined change"
    }
}

/// The approver's name and any delegation.
pub(crate) fn approval_label(by: &Sender) -> String {
    match by {
        Sender::Operator => "the operator".to_owned(),
        Sender::Orchestrator(project) => format!("orchestrator:{project}, on the operator's delegation,"),
        by @ (Sender::Agent(_) | Sender::Engine | Sender::Pa) => by.label(),
    }
}

/// A clear, nonempty plan counts from the specification holder in its room at brief.
pub(super) fn recaps(who: &Who, r: &Reply, card: &Card) -> bool {
    r.outcome == Outcome::BriefReady
        && holds_spec(who, card)
        && !r.hand.ask
        && r.hand.color != Color::Red
        && !r.hand.message.trim().is_empty()
}

/// Whether this seat can recap its card's brief: its holder, in its own room.
pub(crate) fn holds_spec(who: &Who, card: &Card) -> bool {
    card.stage == Stage::Brief && who.role == Role::Builder && who.place.as_str() == card.id.as_str()
}

/// A recap, the outline's or a deliverable's plan's, needs the recorded outline with every deliverable rated.
pub(super) fn outlined(c: &Card) -> Result<(), String> {
    c.plan
        .as_ref()
        .filter(|p| {
            !p.deliverables.is_empty() && p.deliverables.iter().all(|d| !d.intent.is_empty() && d.difficulty.is_some())
        })
        .map(|_| ())
        .ok_or_else(|| {
            "record each deliverable's title, intent and builder difficulty with `deliverables` before recapping".into()
        })
}

/// A deliverable's plan is its board (fac-964): its recap needs a drawn board and carries no sketch.
pub(super) fn drawn(c: &Card, r: &Reply) -> Result<(), String> {
    if !super::facts::outline_approved(c) {
        return Ok(());
    }
    let Some(plan) = c.plan.as_ref() else { return Ok(()) };
    let name = plan.deliverable().map_or("the deliverable", |d| d.name.as_str());
    if r.hand.sketch().is_some() {
        return Err(format!(
            "{name}'s plan is its board: leave `changes` and `code_shape` empty and write each in the node it concerns"
        ));
    }
    if super::whiteboard::board_of(c, plan.current).is_empty() {
        return Err(format!(
            "{name}'s plan is its board, and it holds no node: draw the plan with `board.write`, then recap"
        ));
    }
    Ok(())
}

/// An `answer` ask its holder newly raised withdraws its waiting recap, so an approve can't take
/// the older version (fac-391); a `blocked` one doesn't.
pub fn hand_raised(p: &mut Poster<'_>, who: &Who) {
    let Some(mut card) = crate::messages::places::card_of(p.state, &who.place).and_then(|c| p.card(&c)) else {
        return;
    };
    if holds_spec(who, &card) && redraft(p, &mut card) {
        p.put_card(card);
    }
}

/// Offers the outline or a visual plan for approval. Approves a non-visual deliverable under the outline's approval
/// once its builder has read corrections and settled its questions.
pub(super) fn recapped(
    p: &mut Poster<'_>,
    mut card: Card,
    (who, job): (&Who, &Job),
    (r, handoff): (&Reply, Option<String>),
    ctx: Ctx<'_>,
) {
    if outdated(p, who, &card) {
        let id = card.id.clone();
        if redraft(p, &mut card) {
            p.put_card(card);
        }
        let text = "Read the latest specification message and handle it first. While it is only a question, answer \
                    that alone in your flagged hand without recapping, and recap again on the first message that \
                    is not a question; otherwise handle it and recap again once settled.";
        crate::messages::requests::tell_agent(p, &id, who.role, "Recap withheld", text);
        return;
    }
    let planned = super::facts::outline_approved(&card);
    if planned && !card.visual && withhold_for_answer(p, &mut card) {
        p.put_card(card);
        return;
    }
    // A plan's text is its board's (fac-964), its hand's message only the room's note; the outline's typed sketch
    // heads its text for every reader of words (fac-696).
    let board = card.plan.as_ref().filter(|_| planned).map(|p| super::whiteboard::board_of(&card, p.current).words());
    card.sketch = if planned { None } else { r.hand.sketch() };
    let draft = match (board, &card.sketch) {
        (Some(words), _) => words,
        (None, Some(s)) => format!("{}\n\n{}", s.words(), r.hand.message.trim()),
        (None, None) => r.hand.message.clone(),
    };
    card.draft = Some(draft.clone());
    card.recaps.extend(p.posted_hand(&Sender::Agent(who.key.clone())));
    card.risks = r.risks.clone();
    card.recap = false;
    // In the first session the recap is the outline's: its handoff waits with it for the approve (fac-964, fac-982).
    if !planned && let Some(plan) = card.plan.as_mut() {
        plan.handoff = handoff;
    }
    let id = card.id.clone();
    // Its session wrote the recap, so it holds it as the plan (fac-623).
    if let Some(mut a) = p.agent(&who.key) {
        crate::agents::prompt::held::wrote(&mut a, job, "plan", draft.trim());
        p.put_agent(a);
    }
    p.journal("brief.planned", Some(id.as_str()), json!({}));
    // Non-visual deliverables proceed under the outline's approval without a second approve gate (fac-974).
    if planned
        && !card.visual
        && let Some(approval) = card.approval.clone()
    {
        auto_approve(p, card, approval, ctx);
        return;
    }
    let seq = card.recaps.last().copied();
    offer(p, &mut card, ctx, seq);
    p.put_card(card);
}

/// Offers the standing plan for approval; mutates `c` in place for its caller to stage.
pub(crate) fn offer(p: &mut Poster<'_>, c: &mut Card, ctx: Ctx<'_>, seq: Option<u64>) {
    // A visual card's plan, its mock included, is the operator's alone to approve: an offered one stays as it is (fac-636).
    if c.stage != Stage::Brief || c.draft.is_none() || (c.visual && c.recap) {
        return;
    }
    let words = approve_words(c, ctx.config);
    c.recap = true;
    let room = c.id.as_str();
    asks::close(p, room, &[AskKind::ApproveBrief]);
    let mut raise = Raise::new(room, AskKind::ApproveBrief, Color::Yellow, words);
    raise.seq = seq;
    raise.agent = Some(crate::messages::requests::agent_of(&c.id, Role::Builder).key);
    asks::raise(p, raise);
}

// The approve ask's words: the ordered deliverable list for the outline gate (fac-974) or a visual deliverable's
// name, followed by a visual card's mock link, which the approve approves with it (fac-636).
pub(super) fn approve_words(c: &Card, config: &mork_types::config::Config) -> String {
    let link = super::mock::link(c, config).filter(|_| super::mock::briefing(c));
    let mock = link.map(|l| format!("\n\nmock: {l}")).unwrap_or_default();
    if super::facts::outline_approved(c) {
        let name = c.plan.as_ref().and_then(|p| p.deliverable()).map_or("the deliverable", |d| &d.name);
        return format!("Approve {name}{mock}");
    }
    let list = outline_list(c);
    let body = if list.is_empty() { String::new() } else { format!("\n\n{list}") };
    format!("Approve the outline{body}{mock}")
}

fn outline_list(c: &Card) -> String {
    c.plan
        .iter()
        .flat_map(|p| &p.deliverables)
        .enumerate()
        .map(|(i, d)| {
            if d.intent.is_empty() {
                format!("{}. {}", i + 1, d.name)
            } else {
                format!("{}. {}: {}", i + 1, d.name, d.intent)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// Whether a message is addressed to the agent holding the specification, by its name or its key.
fn to_it(who: &Who, card: &Card, m: &Message) -> bool {
    let name = who.role.as_str();
    m.to.as_deref().is_some_and(|t| t == name || t == format!("{}/{name}", card.id))
}

// An orchestrator's answer to the spec holder's own unanswered mechanical request keeps its recap (fac-649).
fn answering_request(state: &State, card: &Card, who: &Who, from: &Sender, intent: Option<MessageIntent>) -> bool {
    matches!(from, Sender::Orchestrator(project) if *project == card.project)
        && matches!(intent, None | Some(MessageIntent::Response))
        && crate::agents::stalled::unanswered_orchestrator_request(state, card, &who.key, who.place.as_str()).is_some()
}

/// Whether `from` is the card's project's orchestrator answering `who`'s own unanswered mechanical request (fac-901).
pub(crate) fn answering_mechanical(p: &Poster<'_>, who: &Who, from: &Sender, intent: Option<MessageIntent>) -> bool {
    let Some(id) = places::card_of(p.state, &who.place) else { return false };
    let Some(c) = p.card(&id) else { return false };
    answering_request(p.state, &c, who, from, intent)
}

/// Whether words to the card's specification holder withdraw its standing recap: the operator's always; the card's
/// project's orchestrator's only while its outline ask is given and not answering a mechanical request (fac-391, fac-649).
pub fn withdraws(state: &State, card: &Card, who: &Who, from: &Sender, intent: Option<MessageIntent>) -> bool {
    *from == Sender::Operator
        || (given_plan_holder(state, from, card) && !answering_request(state, card, who, from, intent))
}

/// Whether `a` is an open `approve-brief` ask of `card`: its project's orchestrator's while the card isn't visual.
pub(crate) fn is_given_plan(a: &mork_types::ask::Ask, card: &Card) -> bool {
    a.open
        && a.kind == AskKind::ApproveBrief
        && a.card.as_ref() == Some(&card.id)
        && crate::messages::delegate::routed(a, card)
}

/// Whether `from` is `card`'s project's orchestrator and `card`, not visual, has an open `approve-brief` ask.
pub(crate) fn given_plan_holder(state: &State, from: &Sender, card: &Card) -> bool {
    matches!(from, Sender::Orchestrator(p) if *p == card.project) && state.asks.values().any(|a| is_given_plan(a, card))
}

/// Closes an open given `approve-brief` ask when its project's orchestrator writes to the spec holder in its room,
/// unless it is answering the spec holder's own unanswered mechanical request (fac-649).
pub(crate) fn close_given_plan(
    p: &mut Poster<'_>,
    who: &Who,
    from: &Sender,
    intent: Option<MessageIntent>,
) -> Vec<mork_types::AskId> {
    let Some(id) = places::card_of(p.state, &who.place) else { return Vec::new() };
    let Some(c) = p.card(&id) else { return Vec::new() };
    if who.role != Role::Builder
        || who.place.as_str() != id.as_str()
        || !given_plan_holder(p.state, from, &c)
        || answering_request(p.state, &c, who, from, intent)
    {
        return Vec::new();
    }
    let open: Vec<_> = p.all_asks().filter(|a| is_given_plan(a, &c)).cloned().collect();
    let mut ids = Vec::new();
    for mut a in open {
        ids.push(a.id.clone());
        a.close();
        a.answered_ms = Some(p.now);
        p.put_ask(a);
    }
    ids.sort();
    ids
}

// Whether a recap was made without the operator's or a delegated answer's latest word to its agent (fac-16, fac-649):
// authoritative words reached it, in its own room or its DM, after its turn's news was read, and weren't taken.
fn outdated(p: &Poster<'_>, who: &Who, card: &Card) -> bool {
    let Some(a) = p.agent(&who.key) else { return false };
    let (room, dm) = (card.id.as_str(), format!("{}/{}/dm", card.id, who.role.as_str()));
    let unread = |m: &Message| m.seq >= a.seen && !a.taken.contains(&m.seq);
    let authoritative = |m: &Message| m.from == Sender::Operator || (m.from.is_orchestrator() && m.delegated.is_some());
    [room, dm.as_str()]
        .iter()
        .any(|place| p.state.messages_in(place).any(|m| unread(m) && authoritative(m) && to_it(who, card, m)))
}

/// Withdraws a waiting recap at `brief` and closes its `approve-brief` ask; mutates `c` in place and returns
/// whether `c` changed for its caller to stage (fac-16, fac-644).
pub fn redraft(p: &mut Poster<'_>, c: &mut Card) -> bool {
    if c.stage != Stage::Brief {
        return false;
    }
    asks::close(p, c.id.as_str(), &[AskKind::ApproveBrief]);
    if c.draft.is_some() || c.recap {
        c.draft = None;
        c.recap = false;
        return true;
    }
    false
}

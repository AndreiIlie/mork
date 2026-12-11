//! A deliverable another follows ends with its `built`: its head and handoff kept, the card goes back to brief and a
//! fresh builder session, rated by that `built`, plans the next. The outline's approve starts the first one's alike.

use mork_types::ask::AskKind;
use mork_types::card::{Approval, Card, PendingRollover, Stage};
use mork_types::choice::Difficulty;
use mork_types::reply::Role;
use mork_types::{CardId, Sha};
use serde_json::json;

use crate::decide::Ctx;
use crate::messages::requests::{agent_of, ask_agent};
use crate::post::Poster;

pub(super) const HEADLINE: &str = "Plan the next deliverable";

/// Finishes the current deliverable at the card's captured head and asks the fresh session for the next one's plan.
pub(super) fn rollover(p: &mut Poster<'_>, mut card: Card, next: PendingRollover, ctx: Ctx<'_>) {
    let (Some(head), id) = (card.head.clone(), card.id.clone()) else { return };
    let from = started_at(&card);
    let Some(plan) = card.plan.as_mut() else { return };
    let i = plan.current;
    let Some(done) = plan.deliverables.get_mut(i) else { return };
    if let Some(approved) = done.approved.as_mut() {
        approved.verified = Some(head.clone());
    }
    done.handoff = Some(next.handoff.clone());
    let name = done.name.clone();
    plan.current = i + 1;
    let following = plan.deliverables.get(i + 1).map_or_else(String::new, |d| d.name.clone());
    card.stage = Stage::Brief;
    (card.draft, card.sketch, card.recap) = (None, None, false);
    card.recaps.clear();
    (card.gates.built_pending, card.gates.review_difficulty) = (false, None);
    super::fix_rating::raise_peak(&mut card, &next.next_difficulty);
    let visual = card.visual;
    super::visual::planning(p, card, ctx);
    let range = from.as_ref().map_or_else(|| head.to_string(), |f| format!("{f}..{head}"));
    record_completed(p, &id, &name, &head, from.as_ref());
    let next_step = if visual {
        "draw its plan on its board with `board.write` and recap it with `brief-ready` for the operator's approval with its mock"
    } else {
        "draw its plan on its board with `board.write` and end `brief-ready`: the engine records the plan under the outline's approval and starts the build with no further approve"
    };
    let text = format!(
        "{name} is finished at {head}, its commits `{range}`. This session is fresh for {following}: read the card, its \
         outline, its standing decisions and the finished deliverables' handoffs, and the committed diff (`git log -p \
         {range}`). Settle {following}'s questions, {next_step}.\n\n\
         {name}'s handoff:\n\n{}",
        next.handoff
    );
    plan_next(p, &id, next.next_difficulty, &text, ctx);
}

/// The outline's approve: the Spec session's recap joins the card's outline, and a fresh session at the rating that
/// recap gave plans the first deliverable, the card still at brief with its mock as it stands.
pub(super) fn outlined(p: &mut Poster<'_>, mut card: Card, approval: Approval, ctx: Ctx<'_>) {
    let id = card.id.clone();
    let Some(next) = card.plan.as_ref().and_then(|plan| plan.handoff.clone()) else { return };
    let Some(draft) = card.draft.take() else { return };
    let name = card.plan.as_ref().and_then(|plan| plan.deliverable()).map_or_else(String::new, |d| d.name.clone());
    let by = super::brief::approval_label(&approval.by);
    let record = json!({"brief": draft, "by": approval.by.label(), "via": approval.via});
    card.brief = Some(card.brief.take().map_or_else(|| draft.clone(), |rows| format!("{rows}\n\n{draft}")));
    card.approval = Some(approval);
    (card.sketch, card.recap) = (None, false);
    card.recaps.clear();
    super::fix_rating::start_peak(&mut card, &next.next_difficulty);
    super::brief::hand_over(p, &card, ctx);
    let visual = card.visual;
    // The card goes first: a request to a builder whose draft still waits is held back.
    p.put_card(card);
    crate::messages::asks::close(p, id.as_str(), &[AskKind::ApproveBrief]);
    p.journal("outline.approved", Some(id.as_str()), record);
    let next_step = if visual {
        "draw its plan on its board with `board.write` and recap it with `brief-ready` for the operator's approval with its mock"
    } else {
        "draw its plan on its board with `board.write` and end `brief-ready`: the engine records the plan under the outline's approval and starts the build with no further approve"
    };
    let text = format!(
        "{by} approved {id}'s outline. This session is fresh for {name}: read the card, its outline and its standing \
         decisions, and the checkout as it stands. Settle {name}'s questions, {next_step}.\n\nThe outline's handoff:\n\n{}",
        next.handoff
    );
    plan_next(p, &id, next.next_difficulty, &text, ctx);
}

// A fresh session of the builder, rated for the deliverable it now plans, asked for that plan.
fn plan_next(p: &mut Poster<'_>, id: &CardId, rating: Difficulty, text: &str, ctx: Ctx<'_>) {
    roll(p, id, rating, ctx);
    ask_agent(p, id, Role::Builder, HEADLINE, text);
}

/// Journals a finished deliverable with its builder session's pick so later re-ratings never overwrite it.
pub(super) fn record_completed(p: &mut Poster<'_>, id: &CardId, name: &str, head: &Sha, from: Option<&Sha>) {
    let mut row = json!({"deliverable": name, "head": head, "from": from});
    if let Some(a) = p.agent(&agent_of(id, Role::Builder).key) {
        if let Some(c) = &a.choice {
            row["cli"] = json!(c.cli);
            (row["model"], row["effort"]) = (json!(c.model), json!(c.effort));
        }
        row["difficulty"] = json!(a.difficulty);
    }
    p.journal("deliverable.completed", Some(id.as_str()), row);
}

// Where the current deliverable's commits begin: the previous deliverable's finished head, or the card's fork.
pub(super) fn started_at(card: &Card) -> Option<Sha> {
    let plan = card.plan.as_ref()?;
    let previous = plan.current.checked_sub(1).and_then(|i| plan.deliverables.get(i));
    previous.and_then(|d| d.approved.as_ref()?.verified.clone()).or_else(|| card.fork.clone())
}

// The builder's next turn starts a fresh session, its pair chosen again at the new rating, its DM rated alike.
fn roll(p: &mut Poster<'_>, id: &CardId, next: Difficulty, ctx: Ctx<'_>) {
    let key = agent_of(id, Role::Builder).key;
    let Some(mut a) = p.agent(&key) else { return };
    crate::agents::fresh::renew(p, &mut a, ctx.now);
    p.put_agent(a);
    super::fix_rating::rate_builder(p, id, next, ctx);
}

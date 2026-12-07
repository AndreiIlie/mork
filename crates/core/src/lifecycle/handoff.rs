//! A deliverable another follows ends with its builder's `built`: once captured clean, its head and handoff are kept,
//! the card goes back to brief for the next one, and the builder starts a fresh session at the rating its `built` gave.

use mork_types::card::{Card, PendingRollover, Stage};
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
    // The next deliverable's `built` passes plat verify of its own plan, its head moved or not (fac-945).
    (card.gates.plat_verifying, card.gates.plat_verified) = (None, None);
    super::fix_rating::raise_peak(&mut card, &next.next_difficulty);
    let plat = super::plat::brief_words(&card, ctx.config);
    super::visual::planning(p, card, ctx);
    let range = from.as_ref().map_or_else(|| head.to_string(), |f| format!("{f}..{head}"));
    record_completed(p, &id, &name, &head, from.as_ref());
    roll(p, &id, next.next_difficulty, ctx);
    let text = format!(
        "{name} is finished at {head}, its commits `{range}`. This session is fresh for {following}: read the card, its \
         outline, its standing decisions and the finished deliverables' handoffs, and the committed diff (`git log -p \
         {range}`). Settle {following}'s questions and recap its standalone plan with `brief-ready`.{plat}\n\n\
         {name}'s handoff:\n\n{}",
        next.handoff
    );
    ask_agent(p, &id, Role::Builder, HEADLINE, &text);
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

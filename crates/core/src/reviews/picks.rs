use mork_types::CardId;
use mork_types::card::{Card, Mode};
use mork_types::choice::{Difficulty, Rating};
use mork_types::reply::{Outcome, Reply, Role};
use mork_types::state::{Agent, AgentStatus, Job};

use super::gate;
use crate::agents::choice::{self, Why};
use crate::agents::foremen;
use crate::decide::Ctx;
use crate::lifecycle::{reopen, replies};
use crate::messages::places::Who;
use crate::post::Poster;

pub(crate) fn for_submission(p: &Poster<'_>, who: &Who, reply: &Reply, job: &Job) -> Result<Option<Rating>, String> {
    if who.role != Role::Foreman || reply.outcome != Outcome::Built {
        return Ok(None);
    }
    let id = CardId::new(who.place.as_str());
    let Some(card) = p.card(&id).filter(|c| c.mode == Mode::Full && replies::can_submit(c)) else {
        return Ok(None);
    };
    if !reopen::read_continuation(&card, job) {
        return Ok(None);
    }
    reply.review.map(Some).ok_or_else(|| "a build submission needs the review foreman's difficulty in `review`".into())
}

pub(crate) fn submitted(p: &mut Poster<'_>, subject: &mut Card, ctx: Ctx<'_>) {
    let Some(rating) = subject.gates.review_difficulty.take() else { return };
    if let Some(review) = gate::card_for(p, subject) {
        assign(p, &review.id, Some(rating), ctx);
    }
    subject.review_difficulty = Some(rating);
}

pub(crate) fn assign(p: &mut Poster<'_>, id: &CardId, rating: Option<Rating>, ctx: Ctx<'_>) {
    let Some(rating) = rating else { return };
    let new = foremen::foreman(id, true);
    let mut a = p.remaining_agent(&new.key).unwrap_or(new);
    let _ = rate(p, &mut a, rating, ctx);
    foremen::put_picked(p, a);
}

pub(super) fn rate(p: &mut Poster<'_>, a: &mut Agent, rating: Rating, ctx: Ctx<'_>) -> Result<(), String> {
    a.difficulty = Some(Difficulty::Bare(rating));
    if a.pending.as_ref().or(a.choice.as_ref()).is_some_and(|c| c.by == "operator") {
        return Ok(());
    }
    let chosen = choice::assign(p, a, Why::Start, None, ctx);
    if chosen.is_ok() && a.retiring.is_none() && matches!(a.status, AgentStatus::Waiting { .. }) {
        a.status = AgentStatus::Idle;
        a.not_before = None;
    } else if chosen.is_err() {
        // Keep the launched pair for session continuity while the tick waits for an eligible pair.
        a.pending = a.choice.clone().map(|mut c| {
            c.by = choice::ENGINE.into();
            c
        });
    }
    chosen
}

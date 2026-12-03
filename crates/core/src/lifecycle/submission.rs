//! What a full card's builder's `built` carries: the review foreman's difficulty when it submits the card, or the
//! next deliverable's difficulty and handoff when it finishes a deliverable another follows.

use mork_types::CardId;
use mork_types::card::{Card, Mode, PendingRollover, Stage};
use mork_types::choice::{Difficulty, Rating};
use mork_types::reply::{Outcome, Reply, Role};
use mork_types::state::Job;

use crate::messages::places::{self, Who};
use crate::post::Poster;
use crate::reviews::verdict;

/// An accepted `built`'s fields, for the card's gates once its checkout is captured.
#[derive(Debug, Default)]
pub(crate) struct Submission {
    pub review: Option<Rating>,
    pub rollover: Option<PendingRollover>,
}

/// Whether the card's `built` now finishes a deliverable another follows, rather than submitting the card.
pub(crate) fn rolls_over(c: &Card) -> bool {
    c.stage == Stage::Build && !super::mock::open(c) && another_follows(c)
}

/// Whether another deliverable of the card's plan follows its current one.
pub(crate) fn another_follows(c: &Card) -> bool {
    c.plan.as_ref().is_some_and(|p| p.current + 1 < p.deliverables.len())
}

const NULLS: &str =
    "`review`, `next_difficulty` and `handoff` are null unless a `built` finishes a deliverable or submits the card";

/// Checks a reply's submission fields against what its `built` does now: each one is null where it does nothing.
pub(crate) fn fields(p: &Poster<'_>, who: &Who, r: &Reply, job: &Job) -> Result<Submission, String> {
    fix_rating(p, who, r)?;
    let empty = r.review.is_none() && r.next_difficulty.is_none() && r.handoff.is_none();
    let Some(card) = submitted(p, who, r, job) else {
        // A builder's `built` the card can't take now meant to submit: its fields go unused, and the reply is told why.
        let baseline =
            p.card(&CardId::new(who.place.as_str())).is_some_and(|c| super::baseline::ends(p, &c, who, r, job));
        let stale = who.role == Role::Builder && r.outcome == Outcome::Built && !baseline;
        return if empty || stale { Ok(Submission::default()) } else { Err(NULLS.into()) };
    };
    if !rolls_over(&card) {
        if r.next_difficulty.is_some() || r.handoff.is_some() {
            return Err("this `built` submits the card: `next_difficulty` and `handoff` are null".into());
        }
        let review = r.review.ok_or("a build submission needs the review foreman's difficulty in `review`")?;
        return Ok(Submission { review: Some(review), rollover: None });
    }
    if r.review.is_some() {
        return Err("this `built` finishes a deliverable another follows: `review` is null until the last".into());
    }
    let words = r.next_difficulty.as_deref().ok_or("finishing a deliverable needs the next one's `next_difficulty`")?;
    let next_difficulty = Difficulty::for_seat("builder", words)?;
    let handoff = r.handoff.as_deref().map(str::trim).filter(|h| !h.is_empty());
    let handoff = handoff.ok_or("finishing a deliverable needs its `handoff` for the next one's fresh session")?;
    Ok(Submission { review: None, rollover: Some(PendingRollover { next_difficulty, handoff: handoff.to_owned() }) })
}

// A review card's verdict rates the builder's fix on a `review-fail` a full card fixes; every other reply can't.
fn fix_rating(p: &Poster<'_>, who: &Who, r: &Reply) -> Result<(), String> {
    let rc = places::card_of(p.state, &who.place).and_then(|c| p.card(&c));
    let failed = rc.filter(|rc| r.outcome == Outcome::ReviewFail && verdict::gives_verdict(who, rc));
    let fixer = failed.and_then(|rc| verdict::rated_fixer(p, &rc));
    match (r.fix_difficulty.as_deref(), fixer) {
        (None, None) => Ok(()),
        (Some(_), None) => Err(
            "`fix_difficulty` is null unless a review card's `review-fail` returns its round to a full card's builder"
                .into(),
        ),
        (None, Some(card)) => Err(format!(
            "this `review-fail` returns its round to {card}'s builder: rate that fix in `fix_difficulty`, per builder topic"
        )),
        (Some(words), Some(_)) => Difficulty::for_seat("builder", words).map(|_| ()),
    }
}

// The card a builder's `built` acts on: approved, no mock open, from a turn that read any request to continue.
fn submitted(p: &Poster<'_>, who: &Who, r: &Reply, job: &Job) -> Option<Card> {
    if who.role != Role::Builder || r.outcome != Outcome::Built {
        return None;
    }
    let card = p.card(&CardId::new(who.place.as_str()))?;
    let acts =
        card.mode == Mode::Full && super::replies::can_submit(&card) && super::reopen::read_continuation(&card, job);
    acts.then_some(card)
}

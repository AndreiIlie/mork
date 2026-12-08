//! What a full card's builder's `built` carries: the review foreman's difficulty when it submits the card, or the
//! next deliverable's difficulty and handoff when it finishes a deliverable another follows. Its `brief-ready` that
//! recaps the outline carries the first deliverable's.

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

const NULLS: &str = "`review`, `next_difficulty` and `handoff` are null unless a `built` finishes a deliverable or \
                     submits the card, or a `brief-ready` recaps the outline";
const OUTLINE: &str = "this `brief-ready` recaps the outline: give the first deliverable's difficulty per builder topic \
                       in `next_difficulty` and what its session must know in `handoff`, with `review` null; a fresh \
                       session plans it after the outline's approve";

/// Checks a reply's submission fields against what its `built` or outline recap does now: each one is null where it
/// does nothing.
pub(crate) fn fields(p: &Poster<'_>, who: &Who, r: &Reply, job: &Job) -> Result<Submission, String> {
    fix_rating(p, who, r)?;
    if outlines(p, who, r) {
        let next = if r.review.is_none() { handed(r, OUTLINE, OUTLINE)? } else { return Err(OUTLINE.into()) };
        return Ok(Submission { review: None, rollover: Some(next) });
    }
    let empty = r.review.is_none() && r.next_difficulty.is_none() && r.handoff.is_none();
    let Some(card) = submitted(p, who, r, job) else {
        // A builder's `built` the card can't take now meant to submit: its fields go unused, and the reply is told why.
        let stale = who.role == Role::Builder && r.outcome == Outcome::Built;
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
    let next = handed(
        r,
        "finishing a deliverable needs the next one's `next_difficulty`",
        "finishing a deliverable needs its `handoff` for the next one's fresh session",
    )?;
    Ok(Submission { review: None, rollover: Some(next) })
}

// The rating and handoff a reply gives the next deliverable's fresh session, or which of the two it lacks.
fn handed(r: &Reply, unrated: &str, bare: &str) -> Result<PendingRollover, String> {
    let next_difficulty = Difficulty::for_seat("builder", r.next_difficulty.as_deref().ok_or(unrated)?)?;
    let handoff = r.handoff.as_deref().map(str::trim).filter(|h| !h.is_empty()).ok_or(bare)?;
    Ok(PendingRollover { next_difficulty, handoff: handoff.to_owned() })
}

// A full card's builder recapping its outline in Spec (fac-964): that `brief-ready` rates and hands off the first
// deliverable, as a `built` does the next one at a rollover.
fn outlines(p: &Poster<'_>, who: &Who, r: &Reply) -> bool {
    p.card(&CardId::new(who.place.as_str())).is_some_and(|c| {
        c.mode == Mode::Full && !super::facts::outline_approved(&c) && super::brief::recaps(who, r, &c)
    })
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

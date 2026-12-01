//! What a card agent's reply moves (4.4.2): the specification's recap, the reviews, the report,
//! `blocked`, and the foreman's head.

use mork_types::ask::{AskKind, Color};
use mork_types::card::{Card, Mode, Stage};
use mork_types::choice::Rating;
use mork_types::reply::{Intent, Outcome, Reply, Role};
use mork_types::state::{Agent, Job, ORCHESTRATOR};

use crate::decide::Ctx;
use crate::messages::asks::{self, Raise};
use crate::messages::places::{self, Route, Who};
use crate::post::Poster;

/// Refuses an ineffective foreman outcome only where the card waits on it and nothing brings another turn.
pub fn check_outcome(
    p: &Poster<'_>,
    who: &Who,
    r: &Reply,
    job: &Job,
    a: &Agent,
    routes: &[Route],
) -> Result<(), String> {
    if crate::agents::children::is_child(a) || matches!(r.outcome, Outcome::Working | Outcome::Blocked) {
        return Ok(());
    }
    let card = places::card_of(p.state, &who.place).and_then(|c| p.card(&c));
    let Some(card) = card.filter(|c| {
        who.place.as_str() == c.id.as_str() && who.role == Role::Foreman && matches!(c.mode, Mode::Full | Mode::Report)
    }) else {
        return Ok(());
    };
    if r.outcome == Outcome::Built
        && matches!(card.stage, Stage::Build | Stage::Checks | Stage::Ready | Stage::Merging)
        && card.mode == Mode::Full
        && !job.checkout_writer
    {
        if super::mock::open(&card) {
            return Err("the reopened mock is still open; offer it for approval with `brief-ready`".into());
        }
        return Err("this turn began with a read-only checkout; submit in a writable turn".into());
    }
    if super::brief::recaps(who, r, &card) && !super::mock::baseline(&card) && super::rebrief::read_request(&card, job)
    {
        crate::agents::required::outlined(&card)?;
    }
    if r.outcome == Outcome::Built
        && card.stage == Stage::Build
        && !super::mock::open(&card)
        && !super::handoff::complete(&card)
    {
        return Err("verify the captured deliverable before submitting the card".into());
    }
    let Some((at, expected)) = waiting_for(&card) else { return Ok(()) };
    if late(&card, who, r, job)
        || effective(p, &card, who, r, job)
        || !crate::agents::stalled::waits_after(p, &card, a, job)
        || brings_turn(p, who, r, routes)
    {
        return Ok(());
    }
    Err(format!("the outcome `{}` has no effect at {at}; {} waits for {expected}", r.outcome.as_str(), card.id))
}

fn waiting_for(card: &Card) -> Option<(&'static str, &'static str)> {
    match card.stage {
        Stage::Brief if super::mock::baseline(card) => {
            Some(("brief", "`built` to end the baseline step, or a question in a flagged hand message"))
        }
        Stage::Brief => Some(("brief", "`brief-ready` with a recap, or a question in a flagged hand message")),
        Stage::Build if super::mock::open(card) => {
            Some(("build", "`brief-ready` with a mock offer, or a question in a flagged hand message"))
        }
        Stage::Build => Some(("build", "`built`")),
        Stage::Report if card.mode == Mode::Report => Some(("report", "`report-ready`")),
        Stage::Starting
        | Stage::Checks
        | Stage::Review
        | Stage::Second
        | Stage::Ready
        | Stage::Merging
        | Stage::Report
        | Stage::Done
        | Stage::Closed => None,
    }
}

fn late(card: &Card, who: &Who, r: &Reply, job: &Job) -> bool {
    (r.outcome == Outcome::BriefReady
        && super::brief::holds_spec(who, card)
        && !super::rebrief::read_request(card, job))
        || (r.outcome == Outcome::Built && !super::reopen::read_continuation(card, job))
}

fn effective(p: &Poster<'_>, card: &Card, who: &Who, r: &Reply, job: &Job) -> bool {
    match r.outcome {
        Outcome::BriefReady => {
            (super::brief::recaps(who, r, card) && super::rebrief::read_request(card, job))
                || super::mock::clear_offer(p, card, who, r, job)
        }
        Outcome::Built => {
            super::baseline::ends(p, card, who, r, job)
                || (makes(who, card, r) && can_submit(card) && super::reopen::read_continuation(card, job))
        }
        Outcome::ReportReady => card.stage == Stage::Report,
        Outcome::ReviewPass
        | Outcome::ReviewFail
        | Outcome::Working
        | Outcome::Blocked
        | Outcome::Reported
        | Outcome::None
        | Outcome::VoteA
        | Outcome::VoteB
        | Outcome::Tie => false,
    }
}

fn brings_turn(p: &Poster<'_>, who: &Who, r: &Reply, routes: &[Route]) -> bool {
    if r.hand.ask || (r.hand.color == Color::Red && !r.hand.withdraw_ask) {
        return true;
    }
    r.messages.iter().zip(routes).any(|(m, route)| {
        let request = m.kind == Some(Intent::Request);
        match route {
            Route::Agent { who: target, .. } => {
                (request || target.key == who.key) && !places::ended(p.state, &target.place)
            }
            Route::Post { to, .. } => request && (to == "orchestrator" || to.starts_with(ORCHESTRATOR)),
            // A delivery failure instead owes its sender a turn to read the notice.
            Route::Unplaced { .. } => request,
        }
    })
}

/// What a reply's shape needs before its messages are posted: whether it raises a gate's ask
/// the agent's own ask joins.
pub fn raises_gate(p: &Poster<'_>, who: &Who, r: &Reply) -> bool {
    let Some(card) = places::card_of(p.state, &who.place).and_then(|c| p.card(&c)) else { return false };
    super::brief::recaps(who, r, &card)
        || (matches!((who.role, r.outcome, card.stage), (Role::Foreman, Outcome::ReportReady, Stage::Report))
            && !super::lookback::self_finishes(&card))
        || r.outcome == Outcome::Blocked
}

pub(super) fn joined(base: &str, who: &Who, r: &Reply) -> String {
    if !r.hand.ask { base.to_owned() } else { format!("{base} · {}: {}", who.role.as_str(), r.hand.ask_words()) }
}

/// An agent that answers again, not blocked, has carried on: its `blocked` and `error` asks are
/// answered, at the latest now (M5.35).
pub fn carried_on(p: &mut Poster<'_>, who: &Who, r: &Reply) {
    if r.outcome == Outcome::Blocked {
        return;
    }
    let mine: Vec<String> = p
        .all_asks()
        .filter(|a| a.open && matches!(a.kind, AskKind::Blocked | AskKind::Error) && a.agent.as_ref() == Some(&who.key))
        .map(|a| a.id.to_string())
        .collect();
    for id in mine {
        asks::close_one(p, &id);
    }
}

/// What an accepted reply of a card's agent moves.
pub fn outcome(p: &mut Poster<'_>, who: &Who, r: &Reply, job: &Job, rating: Option<Rating>, ctx: Ctx<'_>) {
    let Some(mut card) = places::card_of(p.state, &who.place).and_then(|c| p.card(&c)) else { return };
    let dm = who.key.as_str().ends_with("/dm");
    if crate::agents::required::replied(p, &mut card, who, r, job, ctx) {
        p.put_card(card);
        return;
    }
    if super::mock::replied(p, &card, who, r, job)
        || crate::agents::children::replied(p, &card, who, r, job)
        || super::baseline::built(p, &card, (who, r, job), ctx)
    {
        return;
    }

    match (who.role, r.outcome) {
        (_, Outcome::Blocked) => blocked(p, who, r),
        (_, Outcome::BriefReady)
            if super::brief::holds_spec(who, &card) && !super::rebrief::read_request(&card, job) => {}
        (_, Outcome::BriefReady) if super::brief::recaps(who, r, &card) => {
            if !super::baseline::recap_withheld(p, &card, who, job) {
                super::brief::recapped(p, card.clone(), (who, job), r, ctx);
            }
        }
        (Role::Foreman, Outcome::ReportReady) if card.stage == Stage::Report => {
            report_ready(p, card, who, r, ctx);
            return;
        }
        // A gate round's verdict counts for its round only, as `reviews::verdict` guards (fac-95).
        (Role::Foreman, Outcome::ReviewPass | Outcome::ReviewFail) if !dm && card.mode == Mode::Review => {
            crate::reviews::verdict::verdict(p, card.clone(), r, job, ctx);
        }
        // Guards decide the arms above, so this one stands for every reply that moves no stage: `working`, `built`
        // a review out of turn, or a full card's reply that takes no head (fac-652).
        _ => {}
    }
    if makes(who, &card, r) && (job.checkout_writer || r.outcome == Outcome::Built) {
        foreman_replied(p, &card, who, r, job, rating);
    }
}

fn report_ready(p: &mut Poster<'_>, card: Card, who: &Who, r: &Reply, ctx: Ctx<'_>) {
    if super::lookback::self_finishes(&card) {
        // The reply already applied its hand, so check asks with this reply's changes included.
        let waiting = p.all_asks().any(|a| a.open && a.kind == AskKind::Answer && a.card.as_ref() == Some(&card.id));
        if !waiting {
            super::lookback::completed(p, &card);
            super::stops::ended(p, card, ctx);
        }
        return;
    }
    let mut raise = Raise::new(
        card.id.as_str(),
        AskKind::Done,
        Color::Yellow,
        joined("the report is ready; /done ends the card", who, r),
    );
    raise.seq = p.posted_hand(&mork_types::state::Sender::Agent(who.key.clone()));
    raise.design = asks::marked(p.state, who, r);
    asks::raise(p, raise);
}

fn blocked(p: &mut Poster<'_>, who: &Who, r: &Reply) {
    let text = joined(&format!("{} is blocked: {}", who.key, r.hand.headline), who, r);
    let mut raise = Raise::new(&places::asks_room(p.state, who), AskKind::Blocked, Color::Red, text);
    raise.agent = Some(who.key.clone());
    raise.seq = p.posted_hand(&mork_types::state::Sender::Agent(who.key.clone()));
    raise.design = asks::marked(p.state, who, r);
    asks::raise(p, raise);
}

fn makes(who: &Who, card: &Card, r: &Reply) -> bool {
    who.role == Role::Foreman
        && who.place.as_str() == card.id.as_str()
        && card.mode == Mode::Full
        && (r.outcome == Outcome::Built || card.stage == Stage::Build)
}

// Only replies after the plan's approval and the mock can submit a build (fac-413); after a reopened mock, only
// those of a turn that read the request to continue it (fac-591).
fn foreman_replied(p: &mut Poster<'_>, card: &Card, who: &Who, r: &Reply, job: &Job, rating: Option<Rating>) {
    if !can_submit(card) {
        if r.outcome == Outcome::Built {
            crate::messages::requests::tell_agent(
                p,
                &card.id,
                who.role,
                "not yet: the specification first",
                if super::mock::open(card) {
                    "The mock is still open: its approve or visual mode off starts the build."
                } else if super::rebrief::back_at(card) {
                    "The card is back at brief: `built` submits nothing until its new plan's approve asks you to continue the build."
                } else {
                    NOT_STARTED
                },
            );
        }
        return;
    }
    let submits = r.outcome == Outcome::Built && super::reopen::read_continuation(card, job);
    if r.outcome == Outcome::Built && !submits {
        crate::messages::requests::tell_agent(p, &card.id, who.role, "not submitted: the build continues", BEFORE);
    }
    let mut c = p.card(&card.id).unwrap_or(card.clone());
    if submits {
        p.journal("build.requested", Some(card.id.as_str()), serde_json::json!({"job": job.id}));
        c.gates.built_pending = true;
        c.gates.review_difficulty = rating;
        crate::reviews::triage::withdraw(p, &mut c);
    }
    p.put_card(c);
}

const BEFORE: &str = "This turn began before the engine's request to continue the build, after the reopened mock or the new plan: its `built` submits nothing. Your next turn reads that request.";

// A full card submits only after its plan is approved and no mock is open.
pub(crate) fn can_submit(card: &Card) -> bool {
    !super::facts::agreeing(card)
        && !super::mock::open(card)
        && (card.mode != Mode::Full || (card.approval.is_some() && super::handoff::complete(card)))
}

// Why a `built` at the brief started nothing: a card's recap starts its build, not a `built`.
const NOT_STARTED: &str = "The specification isn't agreed yet: `built` starts nothing until its plan is approved. A delegated plan never approves itself: it waits for `approve` from the operator, or its project's orchestrator while its open approve-brief ask is given to it; a visual card's waits for the operator's own.";

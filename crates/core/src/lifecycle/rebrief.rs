//! `brief <card> [words]` (fac-638, fac-877): an approved full card sent back to brief in the same run by the operator,
//! its builder or its project's orchestrator, its submission withdrawn, its build held until a new plan agreed afresh.

use mork_types::CardId;
use mork_types::ask::AskKind;
use mork_types::card::{Card, Mode};
use mork_types::reply::Role;
use mork_types::state::{Agent, AgentStatus, Job, Owed, Sender};
use serde_json::json;

use super::reopen::Back;
use crate::decide::{Ctx, Decision};
use crate::messages::asks;
use crate::post::Poster;
use crate::state::State;

/// `brief <card> [words]`, past the buzz: withdraws the card's submission and asks its specification's holder for a
/// new plan, carrying the words.
pub(super) fn back(state: &State, from: &Sender, card: &CardId, words: Option<&str>, ctx: Ctx<'_>) -> Decision {
    let id = CardId::new(card.as_str().to_lowercase());
    let Some(c) = state.cards.get(&id).cloned() else { return Decision::refused(format!("no card `{card}`")) };
    if let Err(why) = briefable(state, &c) {
        return Decision::refused(why);
    }
    let mut p = Poster::for_ctx(state, ctx);
    let was = c.stage;
    let c = super::reopen::withdraw(&mut p, c, Back::Brief, ctx);
    p.put_card(c.clone());
    let boundary = p.next_seq;
    let builder = crate::messages::requests::agent_of(&id, Role::Builder);
    drop_old_work(&mut p, &builder.key, boundary);
    renew(&mut p, &builder.key, ctx);
    let asked = ask(&mut p, &c, from, words.map(str::trim).filter(|w| !w.is_empty()));
    if let Some(mut c) = p.card(&id) {
        c.rebrief.iter_mut().for_each(|r| r.asked = Some(asked));
        super::visual::planning(&mut p, c, ctx);
    }
    let by = from.label();
    p.journal("card.rebriefed", Some(id.as_str()), json!({"from": was.as_str(), "by": by, "seq": asked}));
    let mut d = Decision::ok(json!({"brief": {"card": id.as_str()}}));
    p.finish(&mut d);
    d
}

/// Why the card can't go back to brief now, or `Ok`: a live full card with an approved outline, no mock open, until
/// its final landing starts.
pub fn briefable(state: &State, c: &Card) -> Result<(), String> {
    let id = &c.id;
    if c.mode != Mode::Full {
        return Err(format!("{id} isn't a full card: it has no plan to agree again"));
    }
    if !c.stage.is_live() {
        return Err(format!("{id} has ended: it is {}", c.stage.as_str()));
    }
    if back_at(c) && !super::facts::outline_approved(c) {
        return Err(format!("{id} is already back at brief"));
    }
    if !super::facts::outline_approved(c) {
        return Err(format!("{id} has no approved outline yet: it is at {}", c.stage.as_str()));
    }
    if super::mock::open(c) {
        return Err(format!("{id}'s mock is open: its approve comes first"));
    }
    if super::reopen::landing_started(state, c) {
        return Err(format!("{id}'s final landing has started: it can't go back to brief"));
    }
    Ok(())
}

/// Whether the card is back at brief: sent there after its plan's approval, its new plan not approved yet.
pub fn back_at(c: &Card) -> bool {
    c.rebrief.is_some_and(|r| r.continued.is_none()) && super::facts::agreeing(c)
}

/// Whether a recap counts: back at brief, only one of a turn whose news reached the request to agree the new plan.
pub fn read_request(c: &Card, job: &Job) -> bool {
    let asked = c.rebrief.filter(|_| super::facts::agreeing(c)).and_then(|r| r.asked);
    asked.is_none_or(|seq| job.seen.is_some_and(|seen| seq < seen))
}

fn drop_old_work(p: &mut Poster<'_>, key: &mork_types::AgentKey, asked: u64) {
    let Some(mut a) = p.agent(key).filter(|a| a.retiring.is_none()) else { return };
    let retry_seen = match &a.owed {
        Some(Owed::Retry { seen, .. }) => Some(*seen),
        Some(Owed::Correction { of, .. }) => p.state.jobs.get(of).map(|j| j.seen),
        _ if matches!(a.status, AgentStatus::Stopped | AgentStatus::Error { .. } | AgentStatus::Cut) => {
            crate::agents::seats::last_job(p.state, key).map(|j| j.seen)
        }
        _ => None,
    };
    if retry_seen.is_some_and(|seen| before(asked, seen)) {
        discard(p, &mut a);
        p.put_agent(a);
    }
}

// The replacement plan is agreed in a new session, not the one anchored on the old plan (fac-877).
fn renew(p: &mut Poster<'_>, key: &mork_types::AgentKey, ctx: Ctx<'_>) {
    let Some(mut a) = p.agent(key).filter(|a| a.retiring.is_none()) else { return };
    crate::agents::fresh::renew(p, &mut a, ctx.now);
    p.put_agent(a);
}

fn before(asked: u64, seen: Option<u64>) -> bool {
    seen.is_none_or(|seen| seen <= asked)
}

/// An old build may finish, but its retry must give way to the new brief's requests.
pub fn ended_stale(p: &mut Poster<'_>, a: &mut Agent, job: &Job) {
    if a.role != Role::Builder || a.retiring.is_some() {
        return;
    }
    let card = crate::messages::places::card_of(p.state, &a.place).and_then(|id| p.state.cards.get(&id));
    let Some(c) = card.filter(|c| a.place.as_str() == c.id.as_str()) else { return };
    if c.rebrief.and_then(|r| r.asked).is_some_and(|asked| before(asked, job.seen)) {
        discard(p, a);
    }
}

fn discard(p: &mut Poster<'_>, a: &mut Agent) {
    let state = p.state;
    let corrected = crate::agents::ends::owed_correction(a);
    let returned = corrected.is_some_and(|of| crate::agents::ends::give_back(state, a, &of));
    let wake = a.wake_after
        || matches!(a.owed, Some(Owed::Wake))
        || returned
        || crate::agents::prompt::unread_request(state, a);
    (a.owed, a.last_prompt, a.not_before, a.wake_after, a.cuts) = (wake.then_some(Owed::Wake), None, None, false, 0);
    // Nothing of the cut turn is replayed. A request lifts a pause only from a stopped seat.
    if matches!(a.status, AgentStatus::Cut) {
        asks::close_of_agent(p, &a.key, &[AskKind::Cut]);
        a.status = if a.paused { AgentStatus::Stopped } else { AgentStatus::Idle };
    } else if !matches!(a.status, AgentStatus::Working { .. } | AgentStatus::Stopped) {
        a.status = AgentStatus::Idle;
    }
}

// The builder replaces the approved plan in its own room.
fn ask(p: &mut Poster<'_>, c: &Card, from: &Sender, words: Option<&str>) -> u64 {
    let id = &c.id;
    let who = match from {
        Sender::Operator => "the operator".to_owned(),
        Sender::Orchestrator(_) => from.label(),
        Sender::Agent(_) | Sender::Engine | Sender::Pa => "its builder".to_owned(),
    };
    let said = words.map(|w| format!("\n\nThe words it was sent back with:\n\n{w}")).unwrap_or_default();
    let text = format!(
        "{id} is back at brief: {who} sent it back after its outline's approval. Its submission is withdrawn and its build held until its replacement outline is approved and its first deliverable's plan starts the build; its commits stay, and you check and replace the outline in a fresh session. Use its withdrawn outline and standalone plans, standing decisions, and the build and review results to resolve any challenges with the project's orchestrator. Only a recap from a turn that read this request counts. Record the replacement outline and each deliverable's builder topic ratings with `deliverables` (`Title | Intent | Difficulty`) and recap it with `handoff` (what the first deliverable's fresh session must know) and `review` null, planning no deliverable: after that outline's approve a fresh session plans the first one at its `deliverables` rating (proceeding to build on `brief-ready` on a non-visual card, or waiting for the operator's plan and mock approve on a visual card). On visual cards, each deliverable's session updates the shared mock.{said}"
    );
    crate::messages::requests::ask_agent(p, id, Role::Builder, "Agree the new plan", &text)
}

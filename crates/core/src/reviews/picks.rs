use mork_types::card::{Card, Mode};
use mork_types::config::ReviewKind;
use mork_types::reply::{Outcome, Reply, Role};
use mork_types::state::{Agent, Choice, Job, MessageKind, Sender};
use mork_types::{AgentKey, CardId};

use super::gate;
use crate::agents::foremen;
use crate::agents::{models, pools, turns};
use crate::decide::Ctx;
use crate::lifecycle::{reopen, replies};
use crate::messages::places::Who;
use crate::post::Poster;
use crate::state::State;

pub(crate) fn for_submission(
    p: &Poster<'_>,
    who: &Who,
    reply: &Reply,
    job: &Job,
    ctx: Ctx<'_>,
) -> Result<Option<Choice>, String> {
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
    let named =
        reply.review.as_ref().ok_or("a build submission needs the review foreman's model and effort in `review`")?;
    let cli = (!named.cli.trim().is_empty()).then_some(named.cli.as_str());
    let pair = (Some(named.model.as_str()), Some(named.effort.as_str()), cli);
    let target = foremen::foreman(&gate::id_of(&card), true);
    let choice =
        models::explicit_pair(ctx.config, &target, Some(ReviewKind::Inside), pair, &Sender::Agent(who.key.clone()))?;
    if !pools::open(p.state, ctx, choice.cli, &choice.model) {
        return Err("the review foreman's pool is closed: choose an open pair from Allowed models".into());
    }
    Ok(Some(choice))
}

pub(crate) fn submitted(p: &mut Poster<'_>, subject: &mut Card) {
    let Some(choice) = subject.gates.review_pick.take() else { return };
    if let Some(review) = gate::card_for(p, subject) {
        assign(p, &review.id, Some(choice.clone()));
    }
    subject.review_pick = Some(choice);
}

pub(crate) fn assign(p: &mut Poster<'_>, id: &CardId, choice: Option<Choice>) {
    let Some(choice) = choice else { return };
    let new = foremen::foreman(id, true);
    let mut a = p.remaining_agent(&new.key).unwrap_or(new);
    models::apply_pick(&mut a, choice);
    foremen::put_picked(p, a);
}

fn closed_choice<'a>(state: &State, a: &'a Agent, ctx: Ctx<'_>) -> Option<&'a Choice> {
    if a.seat.as_str() != "review-foreman" || a.retiring.is_some() {
        return None;
    }
    let card = state.cards.get(a.place.as_str())?;
    gate::subject_of(card)?;
    let choice = a.pending.as_ref().or_else(|| a.choice.as_ref().filter(|_| !a.session_started))?;
    (choice.by != "operator" && !pools::open(state, ctx, choice.cli, &choice.model)).then_some(choice)
}

pub(crate) fn holds(state: &State, a: &Agent, ctx: Ctx<'_>) -> bool {
    closed_choice(state, a, ctx).is_some()
}

pub(crate) fn request_if_closed(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    let owed = p.agents_where(|a| turns::ready_for_turn(a, ctx.now) && a.seat.as_str() == "review-foreman");
    for mut a in owed {
        let Some(choice) = closed_choice(p.state, &a, ctx) else { continue };
        if !a.review_repick_asked {
            request(p, &a.key, &choice.by, a.place.as_str());
            a.review_repick_asked = true;
            p.put_agent(a);
        }
    }
}

fn request(p: &mut Poster<'_>, target: &AgentKey, by: &str, place: &str) {
    let words = format!(
        "{target}'s pool closed before launch. Pick it again with `mork ctl pick {target} --model <model> --effort <effort> --cli <cli>`."
    );
    if by.starts_with(mork_types::state::ORCHESTRATOR) {
        crate::messages::requests::ask_orchestrator(p, place, by, "Pick the review foreman again", &words);
    } else if let Some(owner) = p.agent(&AgentKey::new(by)) {
        let who = Who { key: owner.key, place: owner.place, role: owner.role, seat: owner.seat };
        p.post(
            who.place.as_str(),
            Sender::Engine,
            Some(who.role.as_str()),
            MessageKind::Request,
            "Pick the review foreman again",
            &words,
        );
        p.wake(&who, &Sender::Engine);
    }
}

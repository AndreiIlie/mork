//! `say` (3.4.5): the operator's or a seat's words, posted where they reach and waking the agent they address.

use mork_types::ask::AskKind;
use mork_types::card::{Card, Stage};
use mork_types::command::Delivery;
use mork_types::reply::{Intent, Role};
use mork_types::state::{Agent, MessageKind, ORCHESTRATOR, Sender};
use mork_types::{CardId, Command};
use serde_json::json;

use super::places::{self, MAIN};
use crate::decide::{Ctx, Decision};
use crate::post::Poster;
use crate::state::State;

/// `say`: a request to the agent it addresses, which wakes it (3.4.5). A seat's `say` is the
/// same as the operator's; its kind, which the buzz asks of a seat (fac-18), is kept with the message.
pub(super) fn say(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    let Command::Say { place, to, text, images, kind, delivery, choice } = cmd else { return Decision::default() };
    let (place, to, images, kind) = (place.as_str(), to.as_deref(), images.as_deref().unwrap_or_default(), *kind);
    let (delivery, choice) = (*delivery, *choice);
    if choice.is_some() && !(*from == Sender::Operator || from.is_orchestrator()) {
        return Decision::refused("only the operator or an orchestrator answers with a choice");
    }
    // The window's image-only message is a message (fac-321).
    if text.trim().is_empty() && images.is_empty() {
        return Decision::invalid("`text` is empty: a message needs words or an image");
    }
    if let Some(d) = for_operator(state, from, (place, to, kind), (text, images), ctx) {
        return d;
    }
    if place == MAIN && to.is_none() && places::addressee(text).is_none() && choice.is_none() {
        return unwoken(state, from, (MAIN, None, MessageKind::Request), text, images, kind, ctx);
    }
    if let Some(label) = to_orchestrators(from, place, to.or_else(|| places::addressee(text)), (delivery, choice), ctx)
    {
        let post = |l: String| unwoken(state, from, (MAIN, Some(&l), MessageKind::Update), text, images, kind, ctx);
        return label.map_or_else(Decision::refused, post);
    }
    if let Some((post_place, label)) = to_orchestrator(state, from, to, ctx) {
        return unwoken(state, from, (&post_place, Some(&label), MessageKind::Update), text, images, kind, ctx);
    }
    let (place, who) = match seat_routed(state, from, place, to.or_else(|| places::addressee(text)), ctx) {
        Some(Ok(routed)) => routed,
        Some(Err(e)) => return Decision::refused(e),
        None => match places::addressed(state, place, to, text, ctx) {
            // A child named in the room is posted to in its own DM (fac-191).
            Ok(w) => (w.place.as_str().to_owned(), w),
            Err(e) => return Decision::refused(e),
        },
    };
    if delivery == Some(Delivery::Now)
        && let Some(e) = crate::decide::buzz::stopping(state, from, Some(&who.key), true)
    {
        return crate::decide::buzz::buzzed(from, cmd, e);
    }
    if let Err(e) = super::images::allowed(state, from, images).and_then(|()| chosen(state, from, &who, choice, ctx)) {
        return Decision::refused(e);
    }
    let label = who.key.as_str().rsplit('/').find(|p| *p != "dm").unwrap_or("");
    let mut p = Poster::for_ctx(state, ctx);
    let seq = super::posted(&mut p, (&place, from.clone(), Some(label)), MessageKind::Request, text, (images, kind));
    if let Some(m) = p.last_message().filter(|_| choice.is_some()) {
        m.choice = choice;
    }
    // His words are only ever a message: no engine question is answered by reading them (fac-335).
    if delivery.is_some() || !p.deliver(&who, from, seq) {
        p.wake(&who, from);
    }
    if delivery == Some(Delivery::Now) {
        super::interrupts::cut(&mut p, &who.key);
    }
    heard(&mut p, from, &who, kind);
    let mut d = Decision::ok(json!({"say": {"seq": seq, "to": who.key.as_str()}}));
    p.finish(&mut d);
    d
}

// An answer's chosen option names one the addressed seat's open ask offers (fac-696): an orchestrator's, one the
// ask given to it on its own project offers, as its message answers only that.
fn chosen(state: &State, from: &Sender, who: &places::Who, choice: Option<u32>, ctx: Ctx<'_>) -> Result<(), String> {
    let Some(n) = choice else { return Ok(()) };
    let offers = |c: &mork_types::ask::Choices| usize::try_from(n).is_ok_and(|n| (1..=c.options.len()).contains(&n));
    let given_to = |a: &mork_types::ask::Ask| {
        super::asks::owns_ask(
            state,
            |id| state.cards.get(id).map(|c| c.project.clone()),
            ctx.config.mork.project.as_ref(),
            a,
            Some(from),
        )
    };
    let open = state
        .asks
        .values()
        .filter(|a| a.open && a.kind == AskKind::Answer && a.agent.as_ref() == Some(&who.key) && given_to(a));
    if open.filter_map(|a| a.choices.as_ref()).any(offers) {
        Ok(())
    } else {
        let whose = if from.is_orchestrator() { "open ask given you" } else { "open ask" };
        Err(format!("{}'s {whose} offers no option {n}", who.key))
    }
}

// A seat's words for the operator: its default update at a led brief is posted, anything else refused.
fn for_operator(
    state: &State,
    from: &Sender,
    (place, to, kind): (&str, Option<&str>, Option<Intent>),
    (text, images): (&str, &[String]),
    ctx: Ctx<'_>,
) -> Option<Decision> {
    if default_update(state, from, place, to, kind) {
        return Some(unwoken(state, from, (place, Some("operator"), MessageKind::Update), text, images, kind, ctx));
    }
    to_operator(state, from, place, to.or_else(|| places::addressee(text))).map(Decision::refused)
}

// At a delegated or self-sustained brief the builder leads the design, so the operator hears each default it settles
// without a raised hand: only its room's own update to him, which nothing else may imitate (fac-979).
fn default_update(state: &State, from: &Sender, place: &str, to: Option<&str>, kind: Option<Intent>) -> bool {
    let Sender::Agent(key) = from else { return false };
    let room_builder = |a: &Agent| a.role == Role::Builder && a.place.as_str() == place;
    let led_brief = |c: &Card| c.leads_design() && c.stage == Stage::Brief;
    to == Some("operator")
        && kind == Some(Intent::Update)
        && state.agents.get(key).is_some_and(room_builder)
        && state.cards.get(&CardId::new(place)).is_some_and(led_brief)
}

// A seat's words for the operator, its plain words in main or a name that once posted for him, are refused (fac-390).
fn to_operator(state: &State, from: &Sender, place: &str, named: Option<&str>) -> Option<String> {
    let Sender::Agent(key) = from else { return None };
    if !named.map_or(place == MAIN, places::for_operator) {
        return None;
    }
    let child = places::who_of(state, key)
        .is_some_and(|me| matches!(places::kind(state, &me.place), places::PlaceKind::Child(..)));
    Some(places::hand_only(child))
}

// A seat's `say --to orchestrator` is placed as its reply's message to it is: posted where it is, waking nobody itself.
fn to_orchestrator(state: &State, from: &Sender, to: Option<&str>, ctx: Ctx<'_>) -> Option<(String, String)> {
    let Sender::Agent(key) = from else { return None };
    let me = places::who_of(state, key)?;
    match places::route(state, &me, to?, ctx) {
        places::Route::Post { place, to } if to == "orchestrator" => Some((place, to)),
        places::Route::Post { .. } | places::Route::Agent { .. } | places::Route::Unplaced { .. } => None,
    }
}

// An orchestrator in main naming another project's orchestrator, or `orchestrators` for every other one (fac-668): the
// label its message is posted with, or why it is refused. It reaches no seat; its stream lines go to its recipients.
fn to_orchestrators(
    from: &Sender,
    place: &str,
    named: Option<&str>,
    (delivery, choice): (Option<Delivery>, Option<u32>),
    ctx: Ctx<'_>,
) -> Option<Result<String, String>> {
    let Sender::Orchestrator(own) = from else { return None };
    let name = named.filter(|n| place == MAIN && places::names_orchestrator(n))?;
    let projects = &ctx.config.projects;
    Some(match name.strip_prefix(ORCHESTRATOR) {
        _ if choice.is_some() => {
            Err("a message to an orchestrator chooses no option: `choice` answers a seat's ask".into())
        }
        _ if delivery.is_some() => {
            Err("`delivery` is for a seat's turn: a message to an orchestrator takes none".into())
        }
        None if name == "orchestrator" => Err(format!(
            "name the orchestrator: `{ORCHESTRATOR}<project>`, or `{}` for every other one",
            places::ORCHESTRATORS
        )),
        None if places::other_orchestrators(ctx.config, from).next().is_some() => Ok(name.to_owned()),
        None => Err(format!("no other project is configured: `{name}` would reach nobody")),
        Some(p) if p == own.as_str() => Err(format!("`{name}` is you: name another project's orchestrator")),
        Some(p) if projects.contains_key(p) => Ok(name.to_owned()),
        Some(p) => Err(format!("no project `{p}`: `{ORCHESTRATOR}<project>` names a configured project")),
    })
}

fn seat_routed(
    state: &State,
    from: &Sender,
    place: &str,
    to: Option<&str>,
    ctx: Ctx<'_>,
) -> Option<Result<(String, places::Who), String>> {
    let Sender::Agent(key) = from else { return None };
    let me = places::who_of(state, key)?;
    let to = to.filter(|n| matches!(*n, "foreman" | "builder"))?;
    if !matches!(places::kind(state, place), places::PlaceKind::Child(_, k) if k == *key) {
        return None;
    }
    Some(match places::route(state, &me, to, ctx) {
        places::Route::Agent { place, who, .. } => Ok((place, who)),
        places::Route::Unplaced { why, .. } => Err(why),
        places::Route::Post { .. } => Err("the message has no parent seat to reach".into()),
    })
}

// Posted, waking no seat: plain words in main (fac-119), a seat's to its orchestrator, or an orchestrator's to the others
// (fac-668), whose stream lines wake those with waking enabled.
fn unwoken(
    state: &State,
    from: &Sender,
    (place, to, kind): (&str, Option<&str>, MessageKind),
    text: &str,
    images: &[String],
    intent: Option<Intent>,
    ctx: Ctx<'_>,
) -> Decision {
    if let Err(e) = super::images::allowed(state, from, images) {
        return Decision::refused(e);
    }
    let mut p = Poster::for_ctx(state, ctx);
    let seq = super::posted(&mut p, (place, from.clone(), to), kind, text, (images, intent));
    let mut d = Decision::ok(json!({"say": {"seq": seq, "to": to}}));
    p.finish(&mut d);
    d
}

fn heard(p: &mut Poster<'_>, from: &Sender, who: &places::Who, kind: Option<Intent>) {
    let Some(card) = places::card_of(p.state, &who.place) else { return };
    if !(*from == Sender::Operator || from.is_orchestrator()) {
        return;
    }
    // Words in a separate DM leave the room’s recap standing (fac-633).
    if who.place.as_str() == card.as_str()
        && let Some(mut c) = p
            .card(&card)
            .filter(|c| who.role == Role::Builder && crate::lifecycle::brief::withdraws(p.state, c, who, from, kind))
        && crate::lifecycle::brief::redraft(p, &mut c)
    {
        p.put_card(c);
    }
}

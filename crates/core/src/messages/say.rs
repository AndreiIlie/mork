//! `say` (3.4.5): the operator's or a seat's words, posted where they reach and waking the agent they address.

use mork_types::Command;
use mork_types::ask::AskKind;
use mork_types::command::Delivery;
use mork_types::reply::{Intent, Role};
use mork_types::state::{AgentStatus, MessageKind, ORCHESTRATOR, Sender};
use serde_json::json;

use super::places::{self, MAIN};
use crate::decide::{Ctx, Decision};
use crate::post::Poster;
use crate::state::State;

/// `say`: a request to the agent it addresses, which wakes it (3.4.5). A seat's `say` is the
/// same as the operator's; its kind, which the buzz asks of a seat (fac-18), is kept with the message.
pub(super) fn say(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    let Command::Say { place, to, text, images, kind, delivery, ask, choice } = cmd else { return Decision::default() };
    let (place, to, images, kind) = (place.as_str(), to.as_deref(), images.as_deref().unwrap_or_default(), *kind);
    let (delivery, choice) = (*delivery, *choice);
    let named = to.or_else(|| places::addressee(text));
    if ask.is_some() && !(*from == Sender::Operator || from.is_orchestrator()) {
        return Decision::refused("only the operator or an orchestrator answers an ask");
    }
    if choice.is_some() && ask.is_none() {
        return Decision::refused("a choice needs the answer ask ID: use --ask");
    }
    // The window's image-only message is a message (fac-321).
    if text.trim().is_empty() && images.is_empty() {
        return Decision::invalid("`text` is empty: a message needs words or an image");
    }
    if let Some(words) = to_operator(state, from, place, named) {
        return Decision::refused(words);
    }
    if place == MAIN && named.is_none() && ask.is_none() {
        return unwoken(state, from, (MAIN, None, MessageKind::Request), text, images, kind, ctx);
    }
    if let Some(label) = to_orchestrators(from, place, named, (delivery, ask.is_some()), ctx) {
        let post = |l: String| unwoken(state, from, (MAIN, Some(&l), MessageKind::Update), text, images, kind, ctx);
        return label.map_or_else(Decision::refused, post);
    }
    if let Some((post_place, label)) = to_orchestrator(state, from, to) {
        return unwoken(state, from, (&post_place, Some(&label), MessageKind::Update), text, images, kind, ctx);
    }
    let (place, who) = match recipient(state, from, place, to, text) {
        Ok(routed) => routed,
        Err(e) => return Decision::refused(e),
    };
    if let Err(e) =
        super::images::allowed(state, from, images).and_then(|()| chosen(state, from, &who, ask.as_ref(), choice, ctx))
    {
        return Decision::refused(e);
    }
    if delivery == Some(Delivery::Now)
        && let Some(e) = crate::decide::buzz::stopping(state, from, Some(&who.key), true)
    {
        return crate::decide::buzz::buzzed(state, from, cmd, e);
    }
    let label = who.key.as_str().rsplit('/').find(|p| *p != "dm").unwrap_or("");
    let mut p = Poster::for_ctx(state, ctx);
    let seq = super::posted(&mut p, (&place, from.clone(), Some(label)), MessageKind::Request, text, (images, kind));
    if let Some(m) = p.last_message().filter(|_| choice.is_some()) {
        m.choice = choice;
    }
    p.answer = ask.clone();
    if !only_news(state, from, &who) && (delivery.is_some() || !p.deliver(&who, from, seq)) {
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

fn recipient(
    state: &State,
    from: &Sender,
    place: &str,
    to: Option<&str>,
    text: &str,
) -> Result<(String, places::Who), String> {
    let routed = seat_routed(state, from, place, to.or_else(|| places::addressee(text)));
    // A child named in the room is posted to in its own DM (fac-191).
    let (place, who) = routed
        .unwrap_or_else(|| places::addressed(state, place, to, text).map(|who| (who.place.as_str().to_owned(), who)))?;
    match crate::reviews::retire::fenced_to(state, from, &who) {
        Some(why) => Err(why),
        None => Ok((place, who)),
    }
}

fn chosen(
    state: &State,
    from: &Sender,
    who: &places::Who,
    ask: Option<&mork_types::AskId>,
    choice: Option<u32>,
    ctx: Ctx<'_>,
) -> Result<(), String> {
    let Some(id) = ask else { return Ok(()) };
    let Some(a) = state.asks.get(id).filter(|a| {
        a.open
            && a.kind == AskKind::Answer
            && a.agent.as_ref() == Some(&who.key)
            && super::asks::owns_ask(
                state,
                |id| state.cards.get(id).cloned(),
                ctx.config.mork.project.as_ref(),
                a,
                Some(from),
            )
    }) else {
        return Err(format!("ask {id} is no longer open for you to answer here"));
    };
    if let Some(n) = choice
        && !a.choices.as_ref().is_some_and(|c| usize::try_from(n).is_ok_and(|n| (1..=c.options.len()).contains(&n)))
    {
        return Err(format!("ask {id} offers no option {n}"));
    }
    Ok(())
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
fn to_orchestrator(state: &State, from: &Sender, to: Option<&str>) -> Option<(String, String)> {
    let Sender::Agent(key) = from else { return None };
    let me = places::who_of(state, key)?;
    match places::route(state, &me, to?) {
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
    (delivery, answering): (Option<Delivery>, bool),
    ctx: Ctx<'_>,
) -> Option<Result<String, String>> {
    let Sender::Orchestrator(own) = from else { return None };
    let name = named.filter(|n| place == MAIN && places::names_orchestrator(n))?;
    let projects = &ctx.config.projects;
    Some(match name.strip_prefix(ORCHESTRATOR) {
        _ if answering => Err("a message to an orchestrator cannot answer a seat's ask".into()),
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
) -> Option<Result<(String, places::Who), String>> {
    let Sender::Agent(key) = from else { return None };
    let me = places::who_of(state, key)?;
    let to = to.filter(|n| matches!(*n, "foreman" | "builder"))?;
    if !matches!(places::kind(state, place), places::PlaceKind::Child(_, k) if k == *key) {
        return None;
    }
    Some(match places::route(state, &me, to) {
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

// A background script cannot restart its own stopped, failed or paused seat.
fn only_news(state: &State, from: &Sender, who: &places::Who) -> bool {
    let Some(a) = state.agents.get(&who.key).filter(|a| matches!(from, Sender::Agent(k) if *k == a.key)) else {
        return false;
    };
    let card = places::card_of(state, &a.place).and_then(|c| state.cards.get(&c));
    card.is_some_and(|c| {
        c.contained && (c.paused || a.paused || matches!(a.status, AgentStatus::Error { .. } | AgentStatus::Stopped))
    })
}

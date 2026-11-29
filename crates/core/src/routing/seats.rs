use mork_types::card::{Card, Mode};
use mork_types::config::{RoutingMode, SeatPhase, Standing};
use mork_types::reply::Role;
use mork_types::routing::{Axes, hardness};
use mork_types::state::Agent;
use serde_json::Value;

use super::choose::{Inputs, Request};
use crate::agents::children::is_child;
use crate::agents::models::{phase_of, standing_on};
use crate::decide::{Ctx, Decision};
use crate::lifecycle::lookback;
use crate::state::{Change, State};

pub(crate) fn role(name: &str, phase: SeatPhase) -> &str {
    match (name, phase) {
        ("foreman", SeatPhase::Report) => "foreman.report",
        ("foreman", _) => "foreman.work",
        _ => name,
    }
}

// A start may create the card and foreman in the same decision.
// Numbered children route at spawn while their subtask axes are available.
pub(crate) fn created(state: &State, d: &mut Decision, ctx: Ctx<'_>) {
    if !d.changes.iter().any(|c| matches!(c, Change::PutAgent(a) if !is_child(a))) {
        return;
    }
    let mut changes = std::mem::take(&mut d.changes);
    let cards = changes
        .iter()
        .filter_map(|c| {
            let Change::PutCard(card) = c else { return None };
            Some((&card.id, card.as_ref()))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut updates = Vec::new();
    for (i, change) in changes.iter().enumerate() {
        let Change::PutAgent(a) = change else { continue };
        let Some((id, _)) = a.key.as_str().split_once('/') else { continue };
        let card = cards.get(&mork_types::CardId::new(id)).copied().or_else(|| state.cards.get(id));
        let Some(card) = card.filter(|c| c.stage.is_live()) else { continue };
        let at = standing_on(state, card, a);
        if is_child(a)
            || (ctx.config.routing_mode(a.seat.as_str(), at) == RoutingMode::Fixed)
            || crate::lifecycle::lookback::automatic(card)
        {
            continue;
        }
        let moved = |old: &Card| old.run != card.run || phase_of(old, a) != at.phase;
        if state.cards.get(id).is_none_or(moved) || !state.agents.contains_key(&a.key) {
            updates.push((i, card, a.clone(), at));
        }
    }
    if updates.is_empty() {
        d.changes = changes;
        return;
    }
    let mut inputs = Inputs::new(state, ctx);
    let mut applied = Vec::new();
    for (i, card, mut a, at) in updates {
        inputs.reserved.0.remove(a.key.as_str());
        if let Some(row) = route(state, card, &mut a, at, (&[], None), ctx, &inputs) {
            d.journal("route", Some(card.id.as_str()), row);
        }
        if let Some(s) = crate::agents::models::launching_at(ctx.config, &a, at) {
            let arm = mork_types::routing::Arm { cli: s.cli, model: s.model, effort: s.effort };
            super::reservations::reserve(&mut inputs.reserved, ctx.routing, card, &a, at, arm);
        }
        applied.push((i, a));
    }
    for (i, a) in applied {
        changes[i] = Change::PutAgent(a);
    }
    d.changes = changes;
}

pub(crate) fn spawned(
    state: &State,
    card: &Card,
    a: &mut Agent,
    at: Standing,
    axes: Option<&Axes>,
    ctx: Ctx<'_>,
) -> Option<Value> {
    if ctx.config.routing_mode(a.seat.as_str(), at) == RoutingMode::Fixed {
        return None;
    }
    let partner = match a.role {
        Role::Builder => {
            let key = format!("{}/foreman", card.id);
            state.agents.get(key.as_str()).and_then(|a| effective(a, Standing::WORK, ctx)).into_iter().collect()
        }
        Role::Reviewer => review_partner(state, card).unwrap_or_default(),
        Role::Foreman | Role::Researcher | Role::Baseline | Role::Echo => Vec::new(),
    };
    route(state, card, a, at, (&partner, axes), ctx, &Inputs::new(state, ctx))
}

fn effective(a: &Agent, at: Standing, ctx: Ctx<'_>) -> Option<String> {
    a.pending
        .as_ref()
        .or(a.choice.as_ref())
        .filter(|c| c.phase == Some(at.phase))
        .map(|c| c.model.clone())
        .or_else(|| ctx.config.seat_in(a.seat.as_str(), at).map(|s| s.model))
}

fn review_partner(state: &State, card: &Card) -> Option<Vec<String>> {
    let id = crate::reviews::gate::reviewed_card_id(state, card)?;
    let subject = state.cards.get(id)?;
    let (head, models) = subject.gates.builder_models.as_ref()?;
    let reviewed = card.review.as_ref()?.open()?.submitted.as_ref()?;
    (head == reviewed).then(|| models.iter().cloned().collect())
}

fn route(
    state: &State,
    card: &Card,
    a: &mut Agent,
    at: Standing,
    (partners, axes): (&[String], Option<&Axes>),
    ctx: Ctx<'_>,
    inputs: &Inputs<'_>,
) -> Option<Value> {
    let name = a.seat.as_str();
    let mode = ctx.config.routing_mode(name, at);
    let explicit = a.pending.iter().chain(&a.choice).any(|c| c.phase == Some(at.phase));
    if mode == RoutingMode::Fixed || mode == RoutingMode::Auto && explicit {
        return None;
    }
    let seat = ctx.config.seat_in(name, at)?;
    let leaf = if a.role == Role::Reviewer { a.topic.as_deref().map(super::lens) } else { Some(card.project.as_str()) };
    let subject = if card.mode == Mode::Review {
        crate::reviews::gate::reviewed_card_id(state, card).and_then(|id| state.cards.get(id))
    } else {
        Some(card)
    };
    let empty = Axes::new();
    let axes = axes.or(subject.map(|c| &c.axes)).unwrap_or(&empty);
    let size = card.review.as_ref().and_then(|r| r.first_size(card.first_seq));
    let audit = card.lookback.as_ref().and_then(|run| lookback::audit(run.read, a.role, Some(axes)));
    let req = Request {
        agent: a.key.as_str(),
        run: card.run,
        mode,
        role: role(name, at.phase),
        audit: audit.is_some(),
        leaf,
        partners,
        hardness: audit.unwrap_or_else(|| seat_hardness(a.role, mode, leaf, subject, axes)),
        size,
    };
    let rec = inputs.choose(&req, &seat, ctx.config.router_list(name, at).1, false);
    let row = rec.row(&req, is_child(a).then_some(axes), a.topic.as_deref());
    if mode == RoutingMode::Auto
        && let Some(best) = rec.best()
    {
        let choice = best.offer.choice(at.phase, &rec.why);
        if a.session_started {
            a.pending = Some(choice);
        } else {
            a.choice = Some(choice);
        }
    }
    Some(row)
}

fn seat_hardness(role: Role, mode: RoutingMode, leaf: Option<&str>, subject: Option<&Card>, axes: &Axes) -> f64 {
    let hardness = hardness(axes.values());
    if mode == RoutingMode::Auto
        && role == Role::Reviewer
        && (leaf == Some("integrity") || subject.is_some_and(|c| !c.risks.is_empty()))
    {
        hardness.max(0.55)
    } else {
        hardness
    }
}

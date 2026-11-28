use super::{posterior::Population, seats::role};
use crate::{
    agents::{models, pools::Reservations},
    decide::Ctx,
    state::State,
};
use mork_types::{
    card::Card,
    config::Standing,
    cost::Selection,
    routing::{Arm, Metric, Statistics},
    state::Agent,
};
use std::collections::BTreeMap;

pub(super) fn snapshot(state: &State, ctx: Ctx<'_>) -> Reservations {
    let jobs = state
        .jobs
        .values()
        .filter(|j| j.purpose.is_none() && j.settled.is_none())
        .map(|j| (&j.owner, j))
        .collect::<BTreeMap<_, _>>();
    let mut reserved = Reservations::default();
    for a in state.agents.values() {
        let Some(c) = crate::memory::seat_card(state, &a.key) else { continue };
        let job = jobs.get(&a.key);
        let unlaunched = a.pending.is_some() || a.io.is_none() && a.choice.is_some();
        if job.is_none() && (a.owed.is_none() && !unlaunched || !c.stage.is_live() && a.retiring.is_none()) {
            continue;
        }
        let picked = job
            .and_then(|j| Selection::from_argv(&j.spec.argv))
            .map(|s| Arm { cli: s.cli, model: s.model, effort: s.effort })
            .or_else(|| {
                models::launching(state, ctx.config, a).map(|s| Arm { cli: s.cli, model: s.model, effort: s.effort })
            });
        if let Some(arm) = picked {
            reserve(&mut reserved, ctx.routing, c, a, models::standing_on(state, c, a), arm);
        }
    }
    reserved
}

pub(super) fn reserve(
    reserved: &mut Reservations,
    stats: Option<&Statistics>,
    c: &Card,
    a: &Agent,
    at: Standing,
    arm: Arm,
) {
    let empty = Statistics::default();
    let role = role(a.seat.as_str(), at.phase);
    let pop = Population { stats: stats.unwrap_or(&empty), role, mean_index: 55.0 };
    let leaf = if role == "reviewer" { a.topic.as_deref().map(super::lens) } else { Some(c.project.as_str()) };
    let expected = pop.levels(Metric::Cost, &arm, leaf)[1].mean;
    let spent = a.costs.values().map(|v| *v as f64 / 1e6).sum::<f64>();
    reserved.0.insert(a.key.to_string(), (arm.cli, arm.model, (expected - spent).max(0.0)));
}

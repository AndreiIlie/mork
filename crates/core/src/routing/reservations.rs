use crate::{
    agents::{models, pools::Reservations},
    decide::Ctx,
    state::State,
};
use mork_types::{cost::Selection, routing::Arm, state::Agent};
use std::collections::BTreeMap;

pub(crate) fn snapshot(state: &State, ctx: Ctx<'_>) -> Reservations {
    snapshot_of(state, state.agents.values(), |a| crate::memory::seat_card(state, &a.key), ctx)
}

/// The reservations of `agents` on the cards `card_of` finds, a decision's pending view of both, against the state's
/// jobs: a decision makes no turn's job.
pub(crate) fn snapshot_of<'a, 'c>(
    state: &State,
    agents: impl Iterator<Item = &'a Agent>,
    card_of: impl Fn(&Agent) -> Option<&'c mork_types::card::Card>,
    ctx: Ctx<'_>,
) -> Reservations {
    let jobs = state
        .jobs
        .values()
        .filter(|j| j.purpose.is_none() && j.settled.is_none())
        .map(|j| (&j.owner, j))
        .collect::<BTreeMap<_, _>>();
    let mut reserved = Reservations::default();
    for a in agents {
        let Some(c) = card_of(a) else { continue };
        let job = jobs.get(&a.key);
        let unlaunched = a.pending.is_some() || a.io.is_none() && a.choice.is_some();
        if job.is_none() && (a.owed.is_none() && !unlaunched || !c.stage.is_live() && a.retiring.is_none()) {
            continue;
        }
        let picked = job
            .and_then(|j| {
                Selection::from_argv(&j.spec.argv)
                    .map(|s| (Arm { cli: s.cli, model: s.model, effort: s.effort }, j.account.clone()))
            })
            .or_else(|| {
                models::turn_pair_on(state, ctx.config, a, Some(c))
                    .map(|ch| (Arm { cli: ch.cli, model: ch.model.clone(), effort: ch.effort }, ch.account.clone()))
            });
        let Some((arm, account)) = picked else { continue };
        let role = match a.seat.as_str() {
            "foreman" if c.mode == mork_types::card::Mode::Report => "foreman.report",
            "foreman" => "foreman.work",
            other => other,
        };
        let expected = ctx.reservation_costs.map_or(0.0, |costs| costs.expected(role, &arm));
        let spent = a.costs.values().map(|v| *v as f64 / 1e6).sum::<f64>();
        reserved.0.insert(a.key.to_string(), (arm.cli, account, arm.model, (expected - spent).max(0.0)));
    }
    reserved
}

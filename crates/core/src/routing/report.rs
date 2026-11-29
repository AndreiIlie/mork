use mork_types::config::{Config, PickModel, RoutingMode, SEAT_ROWS, Standing};
use mork_types::routing::{Arm, Metric, Statistics};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

use super::{
    choose::{Inputs, mean_index, suite},
    metric,
    posterior::Population,
    seats::role,
};
use crate::agents::pools;

pub fn answer(config: &Config, inputs: &Inputs<'_>, stats: &Statistics) -> Value {
    let mut roles = Vec::new();
    let mut pools = BTreeMap::new();
    for &(name, at) in SEAT_ROWS {
        let (table, list) = config.router_list(name, at);
        let mode = config.routing_mode(name, at);
        roles.push(profile(config, inputs, stats, (name, at), (table, list, mode), &mut pools));
    }
    if let Some(picks) = &config.picks
        && !picks.pass.is_empty()
    {
        for (name, at) in [("foreman", Standing::REPORT), ("researcher", Standing::WORK)] {
            roles.push(profile(
                config,
                inputs,
                stats,
                (name, at),
                ("picks.pass", &picks.pass, RoutingMode::Auto),
                &mut pools,
            ));
        }
    }
    let synergy: Vec<_> = stats
        .partners
        .iter()
        .map(|((role, model, partner), effect)| {
            json!({"role":role, "model":model, "partner":partner, "weight":effect.weight, "synergy":effect.synergy})
        })
        .collect();
    let picks: Vec<_> = stats.recent.iter().map(|(_, row)| row).collect();
    let shadow: BTreeMap<_, _> =
        stats.shadow.iter().map(|(role, [matched, total])| (role, json!({"matched":matched,"total":total}))).collect();
    let spend = stats
        .rework
        .iter()
        .map(|((cli, model), cost)| json!({"cli":cli,"model":model,"cost":cost}))
        .collect::<Vec<_>>();
    let usual = SEAT_ROWS
        .iter()
        .map(|&(name, at)| role(name, at.phase))
        .map(|r| (r, super::choose::usual(stats, r)))
        .collect::<BTreeMap<_, _>>();
    json!({"routing":{"fits":stats.fits,"usual":usual,"review_round_spend":spend,"roles":roles,"pools":pools,"synergy":synergy,"picks":picks,"shadow":shadow}})
}

fn profile(
    config: &Config,
    inputs: &Inputs<'_>,
    stats: &Statistics,
    (name, at): (&str, Standing),
    (table, list, mode): (&str, &[PickModel], RoutingMode),
    pools: &mut BTreeMap<String, Value>,
) -> Value {
    let Some(seat) = config.seat_in(name, at) else { return Value::Null };
    let default;
    let list = if list.is_empty() {
        default = PickModel {
            cli: seat.cli,
            model: seat.model.clone(),
            label: seat.label.clone(),
            efforts: vec![seat.effort],
        };
        std::slice::from_ref(&default)
    } else {
        list
    };
    let offers =
        pools::offers(inputs.limits, inputs.now, inputs.account, inputs.stances, &seat, list, &inputs.reserved);
    let role = role(name, at.phase);
    let pop = Population { stats, role, mean_index: mean_index(&offers) };
    let mut arms = BTreeSet::new();
    for offer in offers {
        let pool = pools.entry(offer.pool.clone()).or_insert_with(|| json!({}));
        pool[&offer.model] = json!(&offer.quote);
        arms.insert(Arm { cli: offer.cli, model: offer.model, effort: offer.effort });
    }
    for ((r, _), rows) in &stats.outcomes {
        if r == role {
            arms.extend(rows.keys().cloned());
        }
    }
    if let Some(fit) = stats.fits.get(role) {
        arms.extend(super::fit::arms(fit));
    }
    let estimates: Vec<_> = arms
        .into_iter()
        .filter(|a| mork_types::config::bench::benchmark(&a.model, a.effort).is_some())
        .map(|a| arm_report(&pop, &a))
        .collect();
    json!({"role":role,"mode":mode,"list":table,"kind":at.review.map(|_| at.part()),"arms":estimates})
}

fn arm_report(pop: &Population<'_>, a: &Arm) -> Value {
    let mut outcomes = Vec::new();
    let mut metrics = vec![Metric::Cost];
    if metric(pop.role) != Metric::Quality {
        metrics.push(metric(pop.role));
    }
    if metric(pop.role) == Metric::Catch {
        metrics.push(Metric::Precision);
    }
    for metric in metrics {
        let levels = pop.stats.outcomes.get(&(pop.role.to_owned(), metric)).and_then(|r| r.get(a));
        let leaves: BTreeMap<_, _> = levels
            .into_iter()
            .flat_map(|l| l.leaves.keys())
            .map(|leaf| (leaf, pop.levels(metric, a, Some(leaf))[1]))
            .collect();
        outcomes.push(json!({"metric":metric,"global":pop.levels(metric,a,None)[0],"leaves":leaves}));
    }
    let mut result = json!({"arm":a,"posteriors":outcomes});
    if pop.role == "foreman.work" {
        result["suite"] = json!({
            "pass": suite(pop.stats, a, |counts| counts.pass),
            "given_clean": suite(pop.stats, a, |counts| counts.given_clean),
        });
    }
    result
}

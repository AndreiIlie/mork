use std::collections::BTreeMap;

use mork_types::routing::{Arm, Costs};

use super::{History, arm, decay, ran, runs, seats::role};

#[derive(Default)]
struct Spend {
    pair: Option<Arm>,
    mixed: bool,
    unknown: bool,
    micros: u128,
}

/// Estimates whole-seat costs from measured work in completed runs.
pub fn reservation_costs(now: i64, histories: &BTreeMap<String, History>) -> Costs {
    let mut costs = Costs::default();
    for history in histories.values() {
        for run in runs::runs(history) {
            let Some(end) = run.rows.iter().find(|e| {
                matches!(e.kind.as_str(), "card.landed" | "review.ended" | "lookback.done")
                    || (run.mode != "full" && e.kind == "card.stage" && e.text("stage") == Some("done"))
            }) else {
                continue;
            };
            let weight = decay(now, end.time);
            if weight > 0.0 {
                observe_run(&mut costs, &run, weight);
            }
        }
    }
    costs
}

fn observe_run(costs: &mut Costs, run: &runs::Run<'_>, weight: f64) {
    let mut seats = BTreeMap::<&str, Spend>::new();
    for row in run.rows.iter().filter(|row| row.kind == "cost" && ran(row)) {
        let Some(agent) = row.text("agent") else { continue };
        let spend = seats.entry(agent).or_default();
        let picked = arm(row);
        spend.mixed |= spend.pair.is_some() && picked != spend.pair;
        spend.unknown |= row.data["unknown"] == true || row.data["delta"].as_u64().is_none() || picked.is_none();
        spend.pair = spend.pair.take().or(picked);
        spend.micros += u128::from(row.data["delta"].as_u64().unwrap_or_default());
    }
    for (agent, spend) in seats.into_iter().filter(|(_, spend)| !spend.unknown) {
        let role = role(run, agent);
        let weighted = weight * spend.micros as f64 / 1e6;
        costs.roles.entry(role.to_owned()).or_default().add(weighted, weight);
        if let Some(pair) = spend.pair.filter(|_| !spend.mixed) {
            costs.pairs.entry(role.to_owned()).or_default().entry(pair).or_default().add(weighted, weight);
        }
    }
}

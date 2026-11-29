use super::{Event, Observer, arm, decay, ran, runs::Run};
use crate::routing::{OVERRIDE, lens, metric};
use crate::views::burn::role_of;
use mork_types::routing::{Arm, Metric, RecentRoute};
use serde_json::json;
use std::collections::BTreeMap;

fn role<'a>(run: &Run<'_>, agent: &'a str) -> &'a str {
    match (role_of(agent), run.mode) {
        ("planner", _) => "foreman.work",
        ("foreman", "full") if !super::builders::has_seats(run.rows) => "builder",
        ("foreman", "full") => "foreman.work",
        ("foreman", "report") => "foreman.report",
        ("foreman", "review") => "review-foreman",
        (other, _) => other,
    }
}

#[derive(Default)]
struct SeatRun<'a> {
    topic: Option<&'a str>,
    route: Option<&'a Event>,
    last: Option<Arm>,
    tools: BTreeMap<Arm, (u64, u64, i64)>,
}

pub(super) fn turns(obs: &mut Observer, run: &Run<'_>, project: &str) {
    let mut seats = BTreeMap::<&str, SeatRun>::new();
    let ctx = (project, super::outcomes::hardness(run));
    for e in run.rows {
        let Some(id) = e.text("agent") else { continue };
        let seat = seats.entry(id).or_default();
        let role = role(run, id);
        match e.kind.as_str() {
            "child.spawned" => seat.topic = e.text("topic"),
            "route" if decay(obs.now, e.time) > 0.0 => {
                if let Some(route) = seat.route.take() {
                    finish_route(obs, route, None);
                }
                seat.route = Some(e);
            }
            "cost" if ran(e) => record_turn(obs, seat, role, ctx, e),
            _ => {}
        }
    }
    for (id, seat) in seats {
        if let Some(route) = seat.route {
            finish_route(obs, route, None);
        }
        let role = role(run, id);
        for (arm, (calls, failed, time)) in seat.tools {
            if calls == 0 || metric(role) != Metric::Reliability {
                continue;
            }
            let weight = decay(obs.now, time);
            obs.add(
                role,
                Metric::Reliability,
                &arm,
                Some(project),
                weight * (1.0 - failed.min(calls) as f64 / calls as f64),
                weight,
            );
        }
    }
}

fn record_turn(obs: &mut Observer, seat: &mut SeatRun<'_>, role: &str, ctx: (&str, Option<f64>), e: &Event) {
    let Some(a) = arm(e) else { return };
    if let Some(route) = seat.route.take() {
        finish_route(obs, route, Some(&a));
    }
    if let Some(old) = seat.last.as_ref().filter(|last| **last != a && e.text("by") == Some("operator")) {
        let weight = OVERRIDE * decay(obs.now, e.time);
        // A supporting seat's reliability is its measured tool calls alone: a re-pick says nothing of them.
        match metric(role) {
            Metric::Quality => obs.learn(role, old, ctx, &[], 0.0, weight),
            Metric::Catch => obs.add(role, Metric::Catch, old, seat.topic.map(lens), 0.0, weight),
            Metric::Precision | Metric::Reliability | Metric::Cost => {}
        }
    }
    seat.last = Some(a.clone());
    if let Some(calls) = e.data["tools"]["calls"].as_u64() {
        let totals = seat.tools.entry(a).or_default();
        totals.0 += calls;
        totals.1 += e.data["tools"]["failed"].as_u64().unwrap_or_default();
        totals.2 = e.time;
    }
}

fn finish_route(obs: &mut Observer, route: &Event, actual: Option<&Arm>) {
    let launched = json!(actual);
    if route.text("mode") == Some("shadow") && actual.is_some() {
        let role = route.text("role").unwrap_or_default();
        let count = obs.stats.shadow.entry(role.to_owned()).or_default();
        count[0] += usize::from(route.data["pick"] == launched);
        count[1] += 1;
    }
    let recent = &mut obs.stats.recent;
    let pos = recent.partition_point(|row| row.seq > route.seq);
    if pos < 20 {
        let mut row = route.data.clone();
        row["launched"] = launched;
        recent.insert(pos, RecentRoute { seq: route.seq, time_ms: route.time, data: row });
        recent.truncate(20);
    }
}

pub(super) fn costs(obs: &mut Observer, run: &Run<'_>, project: &str, builder: Option<&Arm>) {
    let ended = run.rows.iter().find(|e| {
        matches!(e.kind.as_str(), "card.landed" | "review.ended" | "lookback.done")
            || (run.mode != "full" && e.kind == "card.stage" && e.text("stage") == Some("done"))
    });
    let Some(end) = ended else { return };
    let weight = decay(obs.now, end.time);
    let mut costs = BTreeMap::<&str, (Option<Arm>, u128, bool)>::new();
    let mut topics = BTreeMap::new();
    for e in run.rows {
        let Some(agent) = e.text("agent") else { continue };
        if e.kind == "child.spawned" {
            topics.insert(agent, e.text("topic").map(lens));
        }
        if e.kind != "cost" || !ran(e) {
            continue;
        }
        let total = costs.entry(agent).or_default();
        if total.0.is_none() {
            total.0 = arm(e);
        }
        total.1 += u128::from(e.data["delta"].as_u64().unwrap_or_default());
        total.2 |= e.data["unknown"] == true;
    }
    for (agent, (first, micros, unknown)) in costs {
        let role = role(run, agent);
        let arm = if role == "builder" && !super::builders::has_seats(run.rows) { builder } else { first.as_ref() };
        let leaf = if role == "reviewer" { topics.get(agent).copied().flatten() } else { Some(project) };
        if let Some(a) = arm.filter(|_| !unknown) {
            let sum = weight * micros as f64 / 1_000_000.0;
            obs.stats.usual.entry(role.into()).or_default().add(sum * super::outcomes::scale(a), weight);
            obs.add(role, Metric::Cost, a, leaf, sum, weight);
        }
    }
}

use super::{Event, Observer, arm, decay, ran, runs::Run};
use crate::routing::{OVERRIDE, lens};
use crate::views::burn::role_of;
use mork_types::routing::{Arm, Metric, RecentRoute};
use serde_json::json;
use std::collections::BTreeMap;

pub(super) fn role<'a>(run: &Run<'_>, agent: &'a str) -> &'a str {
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
}

pub(super) fn turns(obs: &mut Observer, run: &Run<'_>, project: &str) {
    let mut seats = BTreeMap::<&str, SeatRun>::new();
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
            "cost" if ran(e) => record_turn(obs, seat, role, project, e),
            _ => {}
        }
    }
    for route in seats.into_values().filter_map(|seat| seat.route) {
        finish_route(obs, route, None);
    }
}

fn record_turn(obs: &mut Observer, seat: &mut SeatRun<'_>, role: &str, project: &str, e: &Event) {
    let Some(a) = arm(e) else { return };
    if let Some(route) = seat.route.take() {
        finish_route(obs, route, Some(&a));
    }
    if let Some(old) = seat.last.as_ref().filter(|last| **last != a && e.text("by") == Some("operator")) {
        let weight = OVERRIDE * decay(obs.now, e.time);
        match role {
            "foreman.work" | "builder" => obs.learn(role, old, project, &[], 0.0, weight),
            "reviewer" => obs.add(role, Metric::Catch, old, seat.topic.map(lens), 0.0, weight),
            _ => {}
        }
    }
    seat.last = Some(a);
}

fn finish_route(obs: &mut Observer, route: &Event, actual: Option<&Arm>) {
    let launched = json!(actual);
    let recent = &mut obs.stats.recent;
    let pos = recent.partition_point(|row| row.seq > route.seq);
    if pos < 20 {
        let mut row = route.data.clone();
        row["launched"] = launched;
        recent.insert(pos, RecentRoute { seq: route.seq, time_ms: route.time, data: row });
        recent.truncate(20);
    }
}

use super::{Event, History, Observer, approved, arm, decay, ran, runs};
use mork_types::routing::{Arm, Metric};
use std::collections::{BTreeMap, BTreeSet};

// None for a run whose start logged no axes object: an empty object is logged neutral hardness.
pub(super) fn hardness(run: &runs::Run<'_>) -> Option<f64> {
    let axes = run.rows.iter().find(|e| e.kind == "card.start")?.data["axes"].as_object()?;
    Some(mork_types::routing::hardness(axes.values().filter_map(|v| v.as_number())))
}

pub(super) fn scale(a: &Arm) -> f64 {
    crate::agents::pools::cost_scale(a.cli, &a.model)
}

pub(super) fn reports<'a>(rows: &[&'a Event], round: Option<u64>, before: i64, passed: bool) -> BTreeMap<&'a str, Arm> {
    let mut jobs = BTreeMap::new();
    let mut out = BTreeMap::new();
    for &e in rows.iter().take_while(|e| e.seq < before) {
        let Some(job) = e.text("job") else { continue };
        if e.kind == "cost"
            && ran(e)
            && let Some(a) = arm(e)
        {
            jobs.insert(job, a);
        }
        if e.kind != "reply" || !matches!(e.text("outcome"), Some("review-pass" | "review-fail")) {
            continue;
        }
        let Some(n) = e.data["round"].as_u64() else { continue };
        let Some(id) = e.text("agent").filter(|id| id.contains("/reviewer-")) else { continue };
        if round.is_some_and(|r| r != n) {
            continue;
        }
        if passed && e.text("outcome") != Some("review-pass") {
            out.remove(id);
        } else if let Some(a) = jobs.get(job) {
            out.insert(id, a.clone());
        }
    }
    out
}

pub(super) fn suite(obs: &mut Observer, run: &runs::Run<'_>, a: &Arm, ask: &Event, clean: bool, w: f64) {
    let (Some(head), Some(commit)) = (ask.text("submitted"), ask.text("commit")) else { return };
    let Some(result) = run
        .rows
        .iter()
        .find(|e| e.kind == "suite.result" && e.text("head") == Some(head) && e.text("commit") == Some(commit))
        .and_then(|e| e.data["passed"].as_bool())
    else {
        return;
    };
    let counts = obs.stats.suites.entry(a.clone()).or_default();
    counts.pass.add(w * f64::from(result), w);
    if clean {
        counts.given_clean.add(w * f64::from(result), w);
    }
}

pub(super) fn spend(obs: &mut Observer, rows: &[&Event]) {
    let Some(end) = rows.iter().rev().find(|e| e.kind == "review.ended") else { return };
    let n = rows.iter().filter(|e| e.kind == "review.verdict").count();
    let w = decay(obs.now, end.time);
    if n == 0 || w <= 0.0 {
        return;
    }
    let mut measured = false;
    for e in rows.iter().filter(|e| e.kind == "cost" && ran(e) && e.data["unknown"] != true) {
        let (Some(a), Some(delta)) = (arm(e), e.data["delta"].as_u64()) else { continue };
        let amount = scale(&a) * delta as f64 / 1e6 * w / n as f64;
        *obs.stats.rework.entry((a.cli, a.model)).or_default() += amount;
        measured = true;
    }
    if measured {
        obs.review_weight += w;
    }
}

type Fixes = BTreeMap<(String, u64), f64>;

pub(super) fn fixes(cards: &BTreeMap<String, History>, now: i64) -> Fixes {
    let mut fixes = Fixes::new();
    for c in cards.values() {
        let mut counted = BTreeSet::new();
        for e in c.rows.iter().filter(|e| e.kind == "card.start") {
            let link = &e.data["fixes"];
            let (Some(id), Some(n)) = (link["card"].as_str(), link["run"].as_u64()) else { continue };
            if counted.insert((id, n)) {
                *fixes.entry((id.into(), n)).or_default() += decay(now, e.time);
            }
        }
    }
    fixes
}

fn satisfied(verdict: &Event, rows: &[&Event], end: i64) -> bool {
    if verdict.data["passed"] == true {
        return true;
    }
    verdict.data["named"].as_array().is_some_and(|named| {
        !named.is_empty()
            && named.iter().all(|f| {
                rows.iter().any(|r| {
                    r.seq > verdict.seq
                        && r.seq < end
                        && r.kind == "review.resolved"
                        && r.data["declined"] == true
                        && r.data["n"] == f["n"]
                })
            })
    })
}

fn evidence<'a>(land: &'a Event, run: &'a runs::Run<'_>, reviews: &[&'a Event]) -> (Option<&'a str>, Option<u64>) {
    if land.data.get("submitted").is_some() || land.data.get("round").is_some() {
        return (land.text("submitted"), land.data["round"].as_u64());
    }
    let Some(after) = land.text("after") else { return (None, None) };
    let mut matches = reviews
        .iter()
        .copied()
        .filter(|e| e.seq < land.seq && e.kind == "review.asked" && e.text("commit") == Some(after));
    let ask = matches.next().filter(|_| matches.next().is_none());
    let submission = run
        .rows
        .iter()
        .any(|e| e.seq < land.seq && e.kind == "build.submitted" && e.text("head") == Some(after))
        .then_some(after)
        .or_else(|| ask?.text("submitted"));
    let round = ask.and_then(|a| {
        a.round().filter(|n| {
            reviews.iter().any(|v| {
                v.seq > a.seq
                    && v.seq < land.seq
                    && v.kind == "review.verdict"
                    && v.round() == Some(*n)
                    && satisfied(v, reviews, land.seq)
            })
        })
    });
    (submission, round)
}

pub(super) fn penalties(
    obs: &mut Observer,
    (id, project): (&str, &str),
    run: &runs::Run<'_>,
    reviews: &[&Event],
    fixes: &Fixes,
) {
    let ctx = (project, hardness(run));
    if let Some(close) = run.rows.iter().find(|e| e.kind == "card.closed") {
        let w = decay(obs.now, close.time);
        let rows = &run.rows[..run.rows.partition_point(|e| e.seq < close.seq)];
        let last = |suffix: &str| {
            rows.iter()
                .rev()
                .find(|e| e.kind == "cost" && ran(e) && e.text("agent").is_some_and(|a| a.ends_with(suffix)))
                .and_then(arm)
        };
        match close.text("fault") {
            Some("planner" | "foreman") => {
                if let Some(a) = approved(rows)
                    .or_else(|| last(if close.text("fault") == Some("planner") { "/planner" } else { "/foreman" }))
                {
                    obs.learn("foreman.work", &a, ctx, &[], 0.0, w);
                }
            }
            Some("builder") => {
                if super::builders::has_seats(rows) {
                    super::builders::penalty(obs, project, rows, w);
                } else if let Some(a) = last("/foreman") {
                    obs.learn("builder", &a, ctx, &[], 0.0, w);
                }
            }
            Some("review") => penalise_review(obs, reviews, None, close.seq, false, w),
            _ => {}
        }
    }
    let n = run.rows.iter().find(|e| e.kind == "card.start").and_then(|e| e.data["run"].as_u64()).unwrap_or(1);
    let Some(&w) = fixes.get(&(id.into(), n)).filter(|w| **w > 0.0) else { return };
    let Some(land) = run.rows.iter().find(|e| e.kind == "card.landed") else { return };
    let (head, round) = evidence(land, run, reviews);
    if head.is_some() && super::builders::has_seats(run.rows) {
        super::builders::penalty(obs, project, &run.rows[..run.rows.partition_point(|e| e.seq < land.seq)], w);
    } else if let Some(a) = head.and_then(|h| runs::submitted(run.rows, Some(h), land.seq)).and_then(arm) {
        obs.learn("builder", &a, ctx, &[], 0.0, w);
    }
    if round.is_some() {
        penalise_review(obs, reviews, round, land.seq, true, w);
    }
}

fn penalise_review(obs: &mut Observer, rows: &[&Event], round: Option<u64>, end: i64, passing: bool, w: f64) {
    for (id, a) in reports(rows, round, end, passing) {
        let topic = rows
            .iter()
            .rev()
            .find(|e| e.seq < end && e.kind == "child.spawned" && e.text("agent") == Some(id))
            .and_then(|e| e.text("topic"))
            .map(crate::routing::lens);
        obs.add("reviewer", Metric::Catch, &a, topic, 0.0, w);
    }
}

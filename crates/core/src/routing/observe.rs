mod builders;
mod outcomes;
mod reviewers;
mod seats;

use std::collections::BTreeMap;

use mork_types::config::{Cli, Effort};
use mork_types::routing::{Arm, Metric, Statistics};

use super::{HALF_LIFE, LEGACY, WINDOW};
use crate::views::quality::{Event, History, runs};

pub(super) fn decay(now: i64, time: i64) -> f64 {
    let age = now.saturating_sub(time).max(0);
    if age > WINDOW { 0.0 } else { (-((age as f64) / HALF_LIFE)).exp2() }
}

fn arm(row: &Event) -> Option<Arm> {
    Some(Arm {
        cli: Cli::parse(row.text("cli")?)?,
        model: row.text("model")?.to_owned(),
        effort: Effort::parse(row.text("effort")?)?,
    })
}

fn ran(row: &Event) -> bool {
    row.data["ran"].as_bool().unwrap_or_else(|| {
        row.data["delta"].as_u64().unwrap_or(0) > 0
            || row.data["tokens"].as_object().is_some_and(|t| t.values().any(|v| v.as_u64().unwrap_or(0) > 0))
    })
}

struct Observer {
    now: i64,
    stats: Statistics,
    samples: BTreeMap<String, Vec<super::fit::Row>>,
    review_weight: f64,
}

// Runs started before hardness was logged count for less in the quality fits.
fn legacy(hardness: Option<f64>) -> f64 {
    if hardness.is_some() { 1.0 } else { LEGACY }
}

impl Observer {
    fn learn(&mut self, role: &str, a: &Arm, ctx: (&str, Option<f64>), judges: &[Arm], y: f64, w: f64) {
        let w = w * legacy(ctx.1);
        if w <= 0.0 {
            return;
        }
        self.samples.entry(role.into()).or_default().push(super::fit::Row::new(a, ctx.0, ctx.1, judges, y, w));
    }

    fn add(&mut self, role: &str, metric: Metric, arm: &Arm, leaf: Option<&str>, sum: f64, weight: f64) {
        if weight <= 0.0 {
            return;
        }
        let levels = self.stats.outcomes.entry((role.to_owned(), metric)).or_default().entry(arm.clone()).or_default();
        levels.global.add(sum, weight);
        if let Some(leaf) = leaf {
            levels.leaves.entry(leaf.to_owned()).or_default().add(sum, weight);
        }
    }
}

/// Builds a snapshot from complete, sequenced histories for outcomes in the observation window.
pub fn aggregate(now: i64, cards: &BTreeMap<String, History>) -> Statistics {
    let mut obs = Observer { now, stats: Statistics::default(), samples: Default::default(), review_weight: 0.0 };
    let fixes = outcomes::fixes(cards, now);
    runs::with_runs(cards, |id, run, reviews| {
        let asked = reviews.iter().copied().filter(|r| r.kind == "review.asked");
        let verdict = reviews.iter().copied().find(|e| e.kind == "review.verdict");
        let judged = verdict.and_then(|v| asked.clone().rfind(|a| a.seq < v.seq && a.round() == v.round()));
        let legacy = !builders::has_seats(run.rows);
        let builder = legacy.then(|| runs::builder(run.rows, judged).and_then(arm)).flatten();
        let project = cards[id].project.as_str();
        seats::costs(&mut obs, run, project, builder.as_ref());
        outcomes::penalties(&mut obs, (id, project), run, reviews, &fixes);
        outcomes::spend(&mut obs, reviews);
        verified(&mut obs, project, run, reviews, verdict, (judged, builder.as_ref()));
    });
    let mut rounds = Vec::new();
    for card in cards.values() {
        for run in runs::runs(card) {
            seats::turns(&mut obs, &run, &card.project);
            if run.mode != "full" {
                seats::costs(&mut obs, &run, &card.project, None);
            }
        }
        reviewers::collect(&mut obs, card, &mut rounds);
    }
    reviewers::catch(&mut obs, &rounds);
    for (role, rows) in obs.samples {
        obs.stats.fits.insert(role, super::fit::learn(&rows));
    }
    for v in obs.stats.rework.values_mut() {
        *v /= obs.review_weight;
    }
    obs.stats
}

fn verified(
    obs: &mut Observer,
    project: &str,
    run: &runs::Run<'_>,
    reviews: &[&Event],
    verdict: Option<&Event>,
    submission: (Option<&Event>, Option<&Arm>),
) {
    let Some((event, first_pass)) = runs::verified(run, reviews) else { return };
    let weight = decay(obs.now, event.time);
    let verdict = verdict.filter(|v| v.seq < event.seq);
    let clean = first_pass || verdict.is_some_and(|v| v.data["passed"] == true);
    let first = f64::from(clean);
    let ctx = (project, outcomes::hardness(run));
    let rows = &run.rows[..run.rows.partition_point(|e| e.seq < event.seq)];
    if builders::has_seats(rows) {
        builders::verified(obs, project, rows, reviews, event.seq, submission.0, weight);
    } else if let (Some(v), (Some(ask), Some(builder))) = (verdict, submission) {
        let judges = outcomes::reports(reviews, ask.round(), v.seq, false).into_values().collect::<Vec<_>>();
        obs.learn("builder", builder, ctx, &judges, first, weight);
        outcomes::suite(obs, run, builder, ask, clean, weight * legacy(ctx.1));
    }
    if let Some(planner) = approved(rows) {
        obs.learn("foreman.work", &planner, ctx, &[], first, weight);
    }
}

fn approved(rows: &[Event]) -> Option<Arm> {
    let approval = rows.iter().rposition(|r| r.kind == "brief.approved")?;
    let suffix = if builders::has_seats(rows) { "/foreman" } else { "/planner" };
    let planner = |e: &Event| e.text("agent").is_some_and(|a| a.ends_with(suffix));
    let recap = rows[..approval]
        .iter()
        .rposition(|e| e.kind == "reply" && e.text("outcome") == Some("brief-ready") && planner(e))?;
    rows[..recap].iter().rev().find(|e| e.kind == "cost" && planner(e)).and_then(arm)
}

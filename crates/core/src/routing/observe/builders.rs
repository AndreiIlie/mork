use std::collections::{BTreeMap, BTreeSet};

use mork_types::routing::{Arm, hardness};

use super::{Event, Observer, arm, outcomes, ran};

use crate::views::quality::runs::builder_spawn;

pub(super) fn has_seats(rows: &[Event]) -> bool {
    rows.iter().any(builder_spawn)
}

struct Builder {
    difficulty: Option<f64>,
    built: Option<Arm>,
    ran: Option<Arm>,
}

fn seats(rows: &[Event]) -> BTreeMap<&str, Builder> {
    let mut out = BTreeMap::new();
    for e in rows {
        let Some(id) = e.text("agent") else { continue };
        if builder_spawn(e) {
            let difficulty =
                e.data["axes"].as_object().map(|axes| hardness(axes.values().filter_map(|v| v.as_number())));
            out.insert(id, Builder { difficulty, built: None, ran: None });
        } else if e.kind == "cost"
            && ran(e)
            && let Some(b) = out.get_mut(id)
        {
            if b.built.is_none() && e.data["checkout_writer"] == true {
                b.built = arm(e);
            }
            if b.ran.is_none() {
                b.ran = arm(e);
            }
        }
    }
    out
}

fn suite<'a>(first: Option<&Event>, rows: &'a [Event]) -> Option<&'a Event> {
    let first = first?;
    let (head, commit) = (first.text("submitted")?, first.text("commit")?);
    rows.iter().find(|e| e.kind == "suite.result" && e.text("head") == Some(head) && e.text("commit") == Some(commit))
}

fn fixers(rows: &[Event], failures: impl Iterator<Item = i64>) -> BTreeSet<&str> {
    let mut fixed = BTreeSet::new();
    for failed in failures {
        let tail = &rows[rows.partition_point(|e| e.seq <= failed)..];
        let Some(next) = tail.iter().position(|e| e.kind == "build.submitted") else { continue };
        fixed.extend(
            tail[..next]
                .iter()
                .filter(|e| e.kind == "cost" && e.data["checkout_writer"] == true && ran(e))
                .filter_map(|e| e.text("agent")),
        );
    }
    fixed
}

pub(super) fn verified(
    obs: &mut Observer,
    project: &str,
    rows: &[Event],
    reviews: &[&Event],
    before: i64,
    first: Option<&Event>,
    weight: f64,
) {
    let suite = suite(first, rows);
    let failed_suite = suite.filter(|e| e.data["passed"] == false);
    let failed_reviews =
        reviews.iter().filter(|e| e.seq < before && e.kind == "review.verdict" && e.data["passed"] == false);
    let review_fixes = fixers(rows, failed_reviews.map(|e| e.seq));
    let suite_fixes = fixers(rows, failed_suite.into_iter().map(|e| e.seq));
    let judges = first.map_or_else(Vec::new, |ask| {
        let verdict = reviews.iter().find(|e| e.seq < before && e.kind == "review.verdict" && e.round() == ask.round());
        verdict.map_or_else(Vec::new, |e| outcomes::reports(reviews, ask.round(), e.seq, false).into_values().collect())
    });
    let builders = seats(rows);
    let w = weight / builders.len().max(1) as f64;
    for (id, b) in builders {
        let Some(a) = b.built.or(b.ran) else { continue };
        let clean_review = !review_fixes.contains(id);
        let clean_suite = !suite_fixes.contains(id);
        let clean = f64::from(clean_review && clean_suite);
        obs.learn("builder", &a, (project, b.difficulty), &judges, clean, w);
        if suite.is_some() {
            let counts = obs.stats.suites.entry(a).or_default();
            counts.pass.add(w * clean, w);
            if clean_review {
                counts.given_clean.add(w * f64::from(clean_suite), w);
            }
        }
    }
}

pub(super) fn penalty(obs: &mut Observer, project: &str, rows: &[Event], weight: f64) {
    let builders = seats(rows);
    let w = weight / builders.len().max(1) as f64;
    for b in builders.into_values() {
        if let Some(a) = b.built.or(b.ran) {
            obs.learn("builder", &a, (project, b.difficulty), &[], 0.0, w);
        }
    }
}

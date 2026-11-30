use std::collections::{BTreeMap, BTreeSet};

use mork_types::config::bench::benchmark;
use mork_types::quality::{
    QualityInterval, QualityLeaderboard, QualityPick, RankedQuality, RankedReviewer, ReviewerRanking,
};
use mork_types::routing::{Arm, Estimate, Metric, RecentRoute, Statistics};

use crate::routing::{LENSES, PRIOR, WINDOW, fit, posterior::Population};
use crate::views::{burn::parent_of, quality::History};

const INTERVAL_Z: f64 = 1.281_551_565_544_600_4;

/// Scopes the source histories before fitting so every metric uses the same project's evidence.
pub fn scope(cards: &mut BTreeMap<String, History>, project: Option<&str>, now: i64) -> BTreeSet<String> {
    let linked = cards
        .iter()
        .filter_map(|(id, card)| {
            if card.project != "unknown" {
                return None;
            }
            let owner = card.rows.iter().rev().find_map(|row| parent_of(&row.kind, &row.data))?;
            Some((id.clone(), cards.get(owner)?.project.clone()))
        })
        .collect::<BTreeMap<_, _>>();
    for (id, name) in linked {
        if let Some(card) = cards.get_mut(&id) {
            card.project = name;
        }
    }
    let since = now.saturating_sub(WINDOW);
    let projects = cards
        .values()
        .filter(|card| {
            card.rows.iter().any(|row| {
                row.time >= since
                    && matches!(
                        row.kind.as_str(),
                        "merge.tested" | "card.landed" | "review.verdict" | "card.closed" | "route" | "cost"
                    )
            })
        })
        .map(|card| card.project.clone())
        .collect();
    if let Some(project) = project {
        cards.retain(|_, card| card.project == project);
    }
    projects
}

/// Ranks models by observed outcomes and the benchmark prior.
pub fn leaderboard(stats: &Statistics, project: Option<&str>) -> QualityLeaderboard {
    QualityLeaderboard {
        foremen: ranked_fit(stats, project, "foreman.work"),
        builders: ranked_fit(stats, project, "builder"),
        reviewers: [None]
            .into_iter()
            .chain(LENSES.iter().map(|&(name, _)| Some(name)))
            .chain([Some("other")])
            .map(|lens| reviewer_ranking(stats, lens))
            .collect(),
        picks: stats.recent.iter().filter_map(pick).collect(),
    }
}

fn ranked_fit(stats: &Statistics, project: Option<&str>, role: &str) -> Vec<RankedQuality> {
    let Some(fit) = stats.fits.get(role) else { return Vec::new() };
    let mut rows = fit::arms(fit)
        .filter_map(|arm| {
            let index = benchmark(&arm.model, arm.effort)?;
            let suite = if role == "builder" { suite(stats, &arm) } else { 1.0 };
            let prediction = fit::predict(Some(fit), &arm, index, project, suite);
            let (low, high) = prediction.bounds(suite, INTERVAL_Z);
            let weight = fit::fitted_weight(fit, &arm);
            Some(RankedQuality { arm, rate: QualityInterval { mean: prediction.mean, low, high, weight } })
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| b.rate.mean.total_cmp(&a.rate.mean).then_with(|| a.arm.cmp(&b.arm)));
    rows
}

fn reviewer_ranking(stats: &Statistics, lens: Option<&str>) -> ReviewerRanking {
    let arms: BTreeMap<&Arm, f64> = [Metric::Catch, Metric::Precision]
        .into_iter()
        .filter_map(|metric| stats.outcomes.get(&("reviewer".into(), metric)))
        .flat_map(BTreeMap::keys)
        .filter_map(|arm| benchmark(&arm.model, arm.effort).map(|index| (arm, index)))
        .collect();
    let mean_index = arms.values().sum::<f64>() / arms.len().max(1) as f64;
    let pop = Population { stats, role: "reviewer", mean_index };
    let interval = |metric, arm| {
        let estimate = pop.levels(metric, arm, lens)[1];
        let spread = INTERVAL_Z * estimate.variance().sqrt();
        QualityInterval {
            mean: estimate.mean,
            low: (estimate.mean - spread).max(0.0),
            high: (estimate.mean + spread).min(1.0),
            weight: estimate.observed_weight(),
        }
    };
    let mut rows = arms
        .into_keys()
        .filter_map(|arm| {
            let catch_rate = interval(Metric::Catch, arm);
            let precision = interval(Metric::Precision, arm);
            (catch_rate.weight > 0.0 || precision.weight > 0.0).then(|| RankedReviewer {
                arm: arm.clone(),
                catch_rate,
                precision,
            })
        })
        .collect::<Vec<_>>();
    let score = |r: &RankedReviewer| r.catch_rate.mean * r.precision.mean;
    rows.sort_by(|a, b| score(b).total_cmp(&score(a)).then_with(|| a.arm.cmp(&b.arm)));
    ReviewerRanking { lens: lens.map(str::to_owned), rows }
}

fn pick(row: &RecentRoute) -> Option<QualityPick> {
    Some(QualityPick {
        seq: row.seq,
        time_ms: row.time_ms,
        agent: row.data["agent"].as_str()?.into(),
        mode: row.data["mode"].as_str()?.to_owned(),
        pick: serde_json::from_value(row.data["pick"].clone()).ok(),
        launched: serde_json::from_value(row.data["launched"].clone()).ok(),
    })
}

fn suite(stats: &Statistics, arm: &Arm) -> f64 {
    let mut all = Estimate { sum: PRIOR * 0.95, weight: PRIOR };
    for count in stats.suites.values() {
        all.add(count.sum, count.weight);
    }
    let count = stats.suites.get(arm).copied().unwrap_or_default();
    (count.sum + PRIOR * all.mean(0.95)) / (count.weight + PRIOR)
}

use mork_types::config::{Cli, PickModel, RoutingMode, Seat, SeatPhase, Standing, bench};
use mork_types::review::DiffSize;
use mork_types::routing::{Arm, Axes, Estimate, Metric, NEUTRAL_HARDNESS, Statistics, SuiteCounts};
use mork_types::usage::Limit;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::{fit, metric, posterior::Population, sample::Draw};
use crate::agents::pools::{self, Offer, Reservations, Stances};
use crate::{decide::Ctx, state::State};

pub struct Request<'a> {
    pub agent: &'a str,
    pub run: u32,
    pub phase: SeatPhase,
    pub mode: RoutingMode,
    pub role: &'a str,
    pub leaf: Option<&'a str>,
    pub partner: Option<&'a str>,
    pub hardness: f64,
    pub size: Option<DiffSize>,
}

#[derive(Clone, Serialize)]
pub struct Candidate {
    #[serde(flatten)]
    pub offer: Offer,
    pub mean: f64,
    pub draw: f64,
    pub cost: f64,
    pub relative_cost: f64,
    pub synergy: f64,
    pub score: f64,
    pub clean: f64,
    pub suite: f64,
    pub upper: Option<f64>,
    pub neutral: Option<f64>,
    pub eligible: bool,
    pub own: f64,
    quality_part: f64,
    price_part: f64,
}

impl Candidate {
    pub fn arm(&self) -> Arm {
        Arm { cli: self.offer.cli, model: self.offer.model.clone(), effort: self.offer.effort }
    }
    fn label(&self) -> String {
        format!("{}/{}/{}", self.offer.cli.as_str(), self.offer.model, self.offer.effort.as_str())
    }
}

#[derive(Clone)]
pub struct Recommendation {
    pub candidates: Vec<Candidate>,
    pub winner: Option<usize>,
    pub why: String,
    pub rework: f64,
    pub usual: f64,
}

impl Recommendation {
    pub fn best(&self) -> Option<&Candidate> {
        self.candidates.get(self.winner?)
    }
    pub fn row(&self, req: &Request<'_>, axes: Option<&Axes>, topic: Option<&str>) -> Value {
        let mut row = json!({"agent":req.agent,"run":req.run,"role":req.role,"leaf":req.leaf,"partner":req.partner,"mode":req.mode,
        "hardness":req.hardness,"why":self.why,"R":self.rework,"usual":self.usual,"candidates":self.candidates,"pick":self.best().map(Candidate::arm)});
        if let Some(axes) = axes {
            row["axes"] = json!(axes);
        }
        if let Some(topic) = topic {
            row["topic"] = json!(topic);
        }
        row
    }
}

pub struct Inputs<'a> {
    pub limits: &'a BTreeMap<String, Limit>,
    pub now: i64,
    pub account: Option<&'a str>,
    /// The stances held on pools, read by every quote so no caller can miss one (fac-794).
    pub stances: &'a Stances,
    pub stats: Option<&'a Statistics>,
    pub reserved: Reservations,
    pub reviewer: Option<(Cli, String)>,
}

impl<'a> Inputs<'a> {
    pub fn new(state: &'a State, ctx: Ctx<'a>) -> Self {
        let reviewer = ctx.config.seat_in("reviewer", Standing::INSIDE).map(|s| (s.cli, s.model));
        Self {
            limits: &state.limits,
            now: ctx.now,
            account: ctx.claude_account,
            stances: &state.stances,
            stats: ctx.routing,
            reserved: super::reservations::snapshot(state, ctx),
            reviewer,
        }
    }

    fn round_price(&self, stats: &Statistics) -> f64 {
        let price = |cli, m: &str| {
            pools::quote(self.limits, self.now, self.account, self.stances, cli, m, &self.reserved).price
        };
        if stats.rework.is_empty() {
            return 12.0 * self.reviewer.as_ref().map_or(bench::PRICE, |(cli, m)| price(*cli, m));
        }
        stats.rework.iter().map(|((cli, m), g)| price(*cli, m) * g).sum()
    }

    pub fn choose(&self, req: &Request<'_>, seat: &Seat, list: &[PickModel], need_spare: bool) -> Recommendation {
        let offers = pools::offers(self.limits, self.now, self.account, self.stances, seat, list, &self.reserved);
        let empty = Statistics::default();
        let stats = self.stats.unwrap_or(&empty);
        let pop = Population { stats, role: req.role, mean_index: mean_index(&offers) };
        let usual = usual(stats, req.role);
        let rework = self.round_price(stats);
        let seed = format!("{}:{}:{:?}", req.agent, req.run, req.phase);
        let mut candidates =
            offers.into_iter().map(|o| candidate(o, req, &pop, &seed, usual, rework)).collect::<Vec<_>>();
        let eligible = |c: &Candidate| c.offer.quote.open && (!need_spare || c.offer.quote.spare > 0);
        let best = candidates.iter().filter(|c| eligible(c)).filter_map(|c| c.neutral).reduce(f64::max);
        let margin = fit::margin(stats.fits.get(req.role), req.hardness);
        for c in &mut candidates {
            c.eligible = eligible(c) && c.upper.zip(best).is_none_or(|(u, b)| u >= b - margin);
        }
        if req.mode == RoutingMode::Auto
            && let Some(family) = req.partner.and_then(model_family)
        {
            prefer_other_family(&mut candidates, family);
        }
        let mut ranked = candidates.iter().enumerate().filter(|(_, c)| c.eligible).collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.1.score.total_cmp(&a.1.score));
        let winner = ranked.first().map(|(i, _)| *i);
        let why = explanation(req, &ranked);
        Recommendation { candidates, winner, why, rework, usual }
    }
}

fn model_family(model: &str) -> Option<&str> {
    let (prefix, _) = model.split_once('-')?;
    matches!(prefix, "gpt" | "claude" | "gemini").then_some(prefix)
}

fn prefer_other_family(candidates: &mut [Candidate], partner_family: &str) {
    let other = |c: &Candidate| model_family(&c.offer.model).is_some_and(|family| family != partner_family);
    if candidates.iter().any(|c| c.eligible && other(c)) {
        for candidate in candidates {
            candidate.eligible &= other(candidate);
        }
    }
}

fn explanation(req: &Request<'_>, ranked: &[(usize, &Candidate)]) -> String {
    let prefix = format!("{} at hardness {:.2}", req.agent, req.hardness);
    let Some((_, winner)) = ranked.first() else { return format!("{prefix}: no eligible choice") };
    let Some((_, next)) = ranked.get(1) else {
        return format!("{prefix}: {} is the only eligible choice", winner.label());
    };
    let parts = [
        ("clean chance", winner.quality_part - next.quality_part),
        ("price", next.price_part - winner.price_part),
        ("synergy", winner.synergy - next.synergy),
    ];
    let reason = parts.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).map_or("score", |v| v.0);
    format!("{prefix}: {} over {} on {reason}", winner.label(), next.label())
}

pub(super) fn mean_index(offers: &[Offer]) -> f64 {
    offers.iter().map(|o| o.index).sum::<f64>() / offers.len().max(1) as f64
}

pub(super) fn usual(stats: &Statistics, role: &str) -> f64 {
    stats.usual.get(role).map(|e| e.mean(0.0)).filter(|v| *v > 0.0).unwrap_or(bench::USUAL_COST)
}

pub(super) fn suite(stats: &Statistics, a: &Arm, select: fn(&SuiteCounts) -> Estimate) -> f64 {
    let mut all = Estimate { sum: super::PRIOR * 0.95, weight: super::PRIOR };
    for counts in stats.suites.values() {
        let count = select(counts);
        all.add(count.sum, count.weight);
    }
    let counts = stats.suites.get(a).map(select).unwrap_or_default();
    (counts.sum + super::PRIOR * all.mean(0.95)) / (counts.weight + super::PRIOR)
}

fn stake(hardness: f64, size: Option<DiffSize>) -> f64 {
    let size = size.map_or(0.0, |DiffSize { lines, files }| {
        0.6 * ((lines as f64).ln_1p() - 4.8) / 1.75 + 0.3 * ((files as f64).ln_1p() - 2.2)
    });
    2.0 * fit::sigmoid(4.0 * (hardness - NEUTRAL_HARDNESS) + size)
}

fn candidate(offer: Offer, req: &Request<'_>, pop: &Population<'_>, seed: &str, usual: f64, rework: f64) -> Candidate {
    let arm = Arm { cli: offer.cli, model: offer.model.clone(), effort: offer.effort };
    let metric = metric(req.role);
    let suite = if req.role == "foreman.work" { suite(pop.stats, &arm, |counts| counts.given_clean) } else { 1.0 };
    let (mean, draw, bounds, quality_part, cost_weight) = if metric == Metric::Quality {
        let p = fit::predict(pop.stats.fits.get(req.role), &arm, offer.index, req, suite, seed);
        (
            p.mean,
            p.draw,
            Some((p.upper, p.neutral)),
            (1.0 + 2.0 * rework / usual) * p.draw.max(f64::MIN_POSITIVE).ln(),
            2.0,
        )
    } else {
        let outcome = pop.levels(metric, &arm, req.leaf)[1];
        let mut rng = Draw::new(&format!("{seed}:{}", fit::arm_key(&arm)));
        let mut draw = rng.beta(outcome.mean, outcome.weight);
        let mut mean = outcome.mean;
        if metric == Metric::Catch {
            let p = pop.levels(Metric::Precision, &arm, req.leaf)[1];
            draw *= rng.beta(p.mean, p.weight);
            mean *= p.mean;
        } else {
            draw *= offer.index / 100.0;
            mean *= offer.index / 100.0;
        }
        let stake = match req.role {
            "reviewer" => stake(req.hardness, req.size),
            "researcher" => stake(req.hardness, None),
            _ => 1.0,
        };
        (mean, draw, None, stake * draw, 1.0)
    };
    let cost = pop.levels(Metric::Cost, &arm, req.leaf)[1].mean;
    let relative_cost = cost * offer.scale / usual;
    let synergy = pop.synergy(&arm.model, req.partner);
    let own = offer.quote.price * cost * offer.scale;
    let price_part = cost_weight * own / usual;
    Candidate {
        offer,
        mean,
        draw,
        cost,
        relative_cost,
        synergy,
        score: quality_part + synergy - price_part,
        clean: draw,
        suite,
        upper: bounds.map(|b| b.0),
        neutral: bounds.map(|b| b.1),
        eligible: false,
        own,
        quality_part,
        price_part,
    }
}

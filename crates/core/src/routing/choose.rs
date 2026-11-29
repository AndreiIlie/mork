use mork_types::config::{Cli, PickModel, RoutingMode, Seat, Standing, bench};
use mork_types::review::DiffSize;
use mork_types::routing::{Arm, Axes, Estimate, Metric, NEUTRAL_HARDNESS, Statistics, SuiteCounts};
use mork_types::usage::Limit;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::{fit, metric, posterior::Population};
use crate::agents::pools::{self, Offer, Reservations, Stances};
use crate::{decide::Ctx, state::State};

pub struct Request<'a> {
    pub agent: &'a str,
    pub run: u32,
    pub mode: RoutingMode,
    pub role: &'a str,
    pub audit: bool,
    pub leaf: Option<&'a str>,
    pub partners: &'a [String],
    pub hardness: f64,
    pub size: Option<DiffSize>,
}

/// The signed parts of a candidate's score, which they sum to.
#[derive(Clone, Copy, Default, Serialize)]
pub struct Terms {
    pub quality: f64,
    pub exploration: f64,
    pub rework: f64,
    pub spend: f64,
}

impl Terms {
    fn parts(self) -> [(&'static str, f64); 4] {
        [
            ("quality", self.quality),
            ("exploration", self.exploration),
            ("rework", self.rework),
            ("direct spend", self.spend),
        ]
    }
}

#[derive(Clone, Serialize)]
pub struct Candidate {
    #[serde(flatten)]
    pub offer: Offer,
    pub mean: f64,
    pub adjusted: f64,
    pub sd: f64,
    pub cost: f64,
    pub relative_cost: f64,
    #[serde(flatten)]
    pub terms: Terms,
    pub score: f64,
    pub suite: f64,
    pub upper: Option<f64>,
    pub neutral: Option<f64>,
    pub reliability: Option<f64>,
    pub eligible: bool,
    pub own: f64,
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
    pub any_supported: bool,
}

impl Recommendation {
    pub fn best(&self) -> Option<&Candidate> {
        self.candidates.get(self.winner?)
    }
    pub fn row(&self, req: &Request<'_>, axes: Option<&Axes>, topic: Option<&str>) -> Value {
        let mut row = json!({"agent":req.agent,"run":req.run,"role":req.role,"leaf":req.leaf,"partners":req.partners,"mode":req.mode,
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
        let mut candidates = offers.into_iter().map(|o| candidate(o, req, &pop, usual, rework)).collect::<Vec<_>>();
        let floor = index_floor(req);
        let any_supported = candidates.iter().any(|c| supports(c, floor));
        let eligible =
            |c: &Candidate| c.offer.quote.open && (!need_spare || c.offer.quote.spare > 0) && supports(c, floor);
        let best = candidates.iter().filter(|c| eligible(c)).filter_map(|c| c.neutral).reduce(f64::max);
        let margin = fit::margin(stats.fits.get(req.role), req.hardness);
        for c in &mut candidates {
            c.eligible = eligible(c) && c.upper.zip(best).is_none_or(|(u, b)| u >= b - margin);
        }
        let narrowed = req.mode == RoutingMode::Auto && prefer_other_family(&mut candidates, req.partners);
        let mut ranked = candidates.iter().enumerate().filter(|(_, c)| c.eligible).collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.1.score.total_cmp(&a.1.score));
        let winner = ranked.first().map(|(i, _)| *i);
        let why = explanation(req, &ranked, narrowed);
        Recommendation { candidates, winner, why, rework, usual, any_supported }
    }
}

fn model_family(model: &str) -> Option<&str> {
    let (prefix, _) = model.split_once('-')?;
    matches!(prefix, "gpt" | "claude" | "gemini").then_some(prefix)
}

// True when it set aside eligible candidates of the partner's family.
fn prefer_other_family(candidates: &mut [Candidate], partners: &[String]) -> bool {
    let families: std::collections::BTreeSet<_> = partners.iter().filter_map(|m| model_family(m)).collect();
    if families.is_empty() {
        return false;
    }
    let other = |c: &Candidate| model_family(&c.offer.model).is_some_and(|family| !families.contains(family));
    if !candidates.iter().any(|c| c.eligible && other(c)) {
        return false;
    }
    let before = candidates.iter().filter(|c| c.eligible).count();
    for candidate in candidates.iter_mut() {
        candidate.eligible &= other(candidate);
    }
    before > candidates.iter().filter(|c| c.eligible).count()
}

// A supporting seat's pair qualifies on its benchmark index and measured tool reliability.
fn supports(c: &Candidate, floor: f64) -> bool {
    // The shrunk mean of runs at exactly the floor can round a few ulps under it.
    c.reliability.is_none_or(|r| r >= bench::TOOL_RELIABILITY - 1e-12 && c.offer.index >= floor)
}

fn index_floor(req: &Request<'_>) -> f64 {
    let above = if req.role == "researcher" { (req.hardness - NEUTRAL_HARDNESS).max(0.0) } else { 0.0 };
    bench::SUPPORT_INDEX + bench::RESEARCH_INDEX_RISE * above
}

fn explanation(req: &Request<'_>, ranked: &[(usize, &Candidate)], narrowed: bool) -> String {
    let prefix = format!("{} at hardness {:.2}", req.agent, req.hardness);
    let family =
        if narrowed { format!(", outside the model families of {}", req.partners.join(", ")) } else { String::new() };
    let Some((_, winner)) = ranked.first() else { return format!("{prefix}: no eligible choice") };
    let Some((_, next)) = ranked.get(1) else {
        return format!("{prefix}: {} is the only eligible choice{family}", winner.label());
    };
    let role = if req.audit { Metric::Catch } else { metric(req.role) };
    // The deltas are winner minus runner-up and sum to the score gap; a part the role never scores is left out.
    let scored = |i: usize| match role {
        Metric::Quality => true,
        Metric::Catch => i != 2,
        Metric::Precision | Metric::Reliability | Metric::Cost => i == 3,
    };
    let deltas = winner
        .terms
        .parts()
        .into_iter()
        .zip(next.terms.parts())
        .enumerate()
        .filter(|(i, _)| scored(*i))
        .map(|(_, ((name, w), (_, n)))| format!("{name} {:+}", w - n))
        .collect::<Vec<_>>()
        .join(", ");
    let floors = if req.audit || role == Metric::Reliability {
        ", among pairs meeting the benchmark and tool reliability floors"
    } else {
        ""
    };
    format!("{prefix}: {} over {}: {deltas}{floors}{family}", winner.label(), next.label())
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

// Reviewers on these lenses explore at neutral hardness too: a miss there costs least.
const SECONDARY: [&str; 2] = ["design", "performance"];

fn candidate(offer: Offer, req: &Request<'_>, pop: &Population<'_>, usual: f64, rework: f64) -> Candidate {
    let arm = Arm { cli: offer.cli, model: offer.model.clone(), effort: offer.effort };
    let cost = pop.levels(Metric::Cost, &arm, req.leaf)[1].mean;
    let own = offer.quote.price * cost * offer.scale;
    let mut c = Candidate {
        mean: 1.0,
        adjusted: 1.0,
        sd: 0.0,
        cost,
        relative_cost: cost * offer.scale / usual,
        terms: Terms { spend: -own / usual, ..Terms::default() },
        score: 0.0,
        suite: 1.0,
        upper: None,
        neutral: None,
        reliability: None,
        eligible: false,
        own,
        offer,
    };
    match metric(req.role) {
        Metric::Quality => fitted(&mut c, &arm, req, pop, rework / usual),
        Metric::Catch => reviewed(&mut c, &arm, req, pop, req.leaf),
        Metric::Precision | Metric::Reliability | Metric::Cost => {
            let reliability = pop.levels(Metric::Reliability, &arm, req.leaf)[1].mean;
            c.reliability = Some(reliability);
            if req.audit {
                let reviewer = Population { role: "reviewer", ..*pop };
                reviewed(&mut c, &arm, req, &reviewer, None);
            } else {
                (c.mean, c.adjusted) = (reliability, reliability);
            }
        }
    }
    c.score = c.terms.parts().iter().map(|part| part.1).sum();
    c
}

fn fitted(c: &mut Candidate, arm: &Arm, req: &Request<'_>, pop: &Population<'_>, round: f64) {
    if req.role == "builder" {
        c.suite = suite(pop.stats, arm, |counts| counts.given_clean);
    }
    let p = fit::predict(pop.stats.fits.get(req.role), arm, c.offer.index, req.leaf, req.hardness, c.suite);
    let ln = |p: f64| p.max(f64::MIN_POSITIVE).ln();
    (c.mean, c.adjusted, c.sd) = (p.mean, p.adjusted, p.sd);
    (c.upper, c.neutral) = (Some(p.upper), Some(p.neutral));
    c.terms.quality = ln(p.mean);
    c.terms.exploration = ln(p.adjusted) - ln(p.mean);
    c.terms.rework = 2.0 * round * ln(p.adjusted);
    c.terms.spend *= 2.0;
}

fn reviewed(c: &mut Candidate, arm: &Arm, req: &Request<'_>, pop: &Population<'_>, leaf: Option<&str>) {
    let catch = pop.levels(Metric::Catch, arm, leaf)[1];
    let precision = pop.levels(Metric::Precision, arm, leaf)[1];
    let second = |p: super::posterior::Posterior| p.variance() + p.mean * p.mean;
    c.mean = catch.mean * precision.mean;
    c.sd = (second(catch) * second(precision) - c.mean * c.mean).max(0.0).sqrt();
    let wider = if leaf.is_some_and(|lens| SECONDARY.contains(&lens)) { 0.5 } else { 0.0 };
    c.adjusted = (c.mean + (1.0 + wider - 2.0 * req.hardness) * c.sd).clamp(0.0, 1.0);
    let stake = stake(req.hardness, req.size);
    c.terms.quality = stake * c.mean;
    c.terms.exploration = stake * (c.adjusted - c.mean);
}

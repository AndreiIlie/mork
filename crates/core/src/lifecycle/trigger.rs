use std::cell::OnceCell;

use mork_types::ProjectId;
use mork_types::config::{RoutingMode, Standing};
use mork_types::lookback::{AutoView, Baseline, Counts, PassConfig, Read, Trigger};
use mork_types::note::NoteWhat;
use mork_types::routing::{Axes, NEUTRAL_HARDNESS, hardness};
use serde::Serialize;

use super::lookback::{self, Start};
use crate::agents::turns;
use crate::decide::Ctx;
use crate::post::Poster;
use crate::routing::choose::{Candidate as Pair, Inputs, Request};
use crate::state::{Change, State};

#[derive(Clone)]
pub(crate) struct Offer {
    pub pair: Pair,
    pub row: serde_json::Value,
}

pub(crate) enum OfferCheck {
    Ready(Offer),
    NoSpareQuota,
    NoEligibleModel,
}

fn evaluate_offer(
    state: &State,
    project: &ProjectId,
    key: &str,
    name: &str,
    at: Standing,
    axes: Option<&Axes>,
    ctx: Ctx<'_>,
) -> OfferCheck {
    let (Some(seat), Some(picks)) = (ctx.config.seat_in(name, at), ctx.config.picks.as_ref()) else {
        return OfferCheck::NoEligibleModel;
    };
    let req = Request {
        agent: key,
        run: 1,
        mode: RoutingMode::Auto,
        role: crate::routing::seats::role(name, at.phase),
        leaf: Some(project.as_str()),
        partner: None,
        hardness: axes.map_or(NEUTRAL_HARDNESS, |axes| hardness(axes.values())),
        size: None,
    };
    let rec = Inputs::new(state, ctx).choose(&req, &seat, &picks.pass, name == "foreman");
    match rec.best() {
        Some(best) => OfferCheck::Ready(Offer { pair: best.clone(), row: rec.row(&req, axes, None) }),
        None if rec.any_supported => OfferCheck::NoSpareQuota,
        None => OfferCheck::NoEligibleModel,
    }
}

pub(crate) fn offer(
    state: &State,
    project: &ProjectId,
    key: &str,
    name: &str,
    at: Standing,
    axes: Option<&Axes>,
    ctx: Ctx<'_>,
) -> Option<Offer> {
    match evaluate_offer(state, project, key, name, at, axes, ctx) {
        OfferCheck::Ready(offer) => Some(offer),
        OfferCheck::NoSpareQuota | OfferCheck::NoEligibleModel => None,
    }
}

pub(crate) fn starting_check(state: &State, project: &ProjectId, ctx: Ctx<'_>) -> OfferCheck {
    let key = format!("{}/foreman", lookback::next_id(state, project.as_str()));
    evaluate_offer(state, project, &key, "foreman", Standing::REPORT, None, ctx)
}

pub(crate) fn starting_offer(state: &State, project: &ProjectId, ctx: Ctx<'_>) -> Option<Offer> {
    match starting_check(state, project, ctx) {
        OfferCheck::Ready(offer) => Some(offer),
        OfferCheck::NoSpareQuota | OfferCheck::NoEligibleModel => None,
    }
}

pub(crate) fn bar(pair: &Offer) -> u32 {
    100 - pair.pair.offer.quote.spare
}

fn any_auto_live(state: &State) -> bool {
    state.cards.values().any(|c| c.stage.is_live() && lookback::automatic(c))
}

fn any_real_busy(state: &State) -> bool {
    turns::real_running(state) || state.agents.values().any(|a| turns::real_owed(state, a))
}

fn idle(state: &State) -> bool {
    !any_auto_live(state) && !any_real_busy(state)
}

struct Candidate<'a> {
    project: &'a ProjectId,
    read: Read,
    score: Score,
    margin: f64,
    pair: Offer,
}

pub(crate) fn due(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    let mut winner = None;
    for project in ctx.config.ordered_projects() {
        let passes = &ctx.config.projects[project].passes;
        if passes.is_empty() || lookback::live(p.state, project).is_some() {
            continue;
        }
        let offer = OnceCell::new();
        let mut scheduled = None;
        let mut candidate = None;
        for (&read, pass) in passes.iter().filter(|(_, pass)| pass.mode != Trigger::Manual) {
            let base = baseline(p.state, project, read, ctx.now);
            if !p.state.baselines.contains_key(&(project.clone(), read)) {
                p.other.push(Change::PutBaseline(base.clone()));
            }
            if pass.mode == Trigger::Scheduled {
                if let Some(met) = threshold(p.state, &base, pass, ctx) {
                    scheduled.get_or_insert((read, met));
                }
            } else if let Some(pair) =
                offer.get_or_init(|| idle(p.state).then(|| starting_offer(p.state, project, ctx)).flatten())
            {
                let score = score(p.state, &base, ctx);
                let margin = score.total - f64::from(bar(pair));
                if score.active() && margin > 0.0 {
                    prefer(&mut candidate, Candidate { project, read, score, margin, pair: pair.clone() });
                }
            }
        }
        if let Some((read, met)) = scheduled {
            lookback::begin(p, project, read, Start::Scheduled(met), ctx);
        } else if let Some(c) = candidate {
            prefer(&mut winner, c);
        }
    }
    if let Some(c) = winner {
        lookback::begin(p, c.project, c.read, Start::Auto(&c.pair, &c.score), ctx);
    }
}

fn prefer<'a>(best: &mut Option<Candidate<'a>>, next: Candidate<'a>) {
    if best.as_ref().is_none_or(|b| next.margin > b.margin) {
        *best = Some(next);
    }
}

pub(crate) fn baseline(state: &State, project: &ProjectId, read: Read, now: i64) -> Baseline {
    if let Some(b) = state.baselines.get(&(project.clone(), read)) {
        return b.clone();
    }
    let cursor = state.lookbacks.get(project).and_then(|reads| reads.get(&read));
    Baseline {
        project: project.clone(),
        read,
        at_ms: cursor.map_or(now, |c| c.ended_ms),
        counts: lookback::counts(state, project),
    }
}

fn notes<'a>(state: &'a State, base: &'a Baseline, ctx: Ctx<'a>) -> impl Iterator<Item = ()> + 'a {
    state
        .notes
        .range((std::ops::Bound::Excluded(base.counts.note), std::ops::Bound::Unbounded))
        .filter(|(_, n)| {
            matches!(n.what, NoteWhat::Lesson { .. })
                && crate::memory::under(n, ctx.config.mork.project.as_ref()) == Some(&base.project)
        })
        .map(|_| ())
}

fn threshold(state: &State, base: &Baseline, pass: &PassConfig, ctx: Ctx<'_>) -> Option<&'static str> {
    let Counts { landings, memory_edits, .. } = lookback::counts(state, &base.project);
    let days = ctx.now.saturating_sub(base.at_ms).max(0).unsigned_abs() / 86_400_000;
    for (name, count, limit) in [
        ("landings", landings.saturating_sub(base.counts.landings), pass.landings),
        ("edits", memory_edits.saturating_sub(base.counts.memory_edits), pass.edits),
        ("days", days, pass.days),
    ] {
        if limit.is_some_and(|n| count >= n) {
            return Some(name);
        }
    }
    let needed = usize::try_from(pass.notes?).ok()?;
    (notes(state, base, ctx).take(needed).count() == needed).then_some("notes")
}

fn scheduled_due(state: &State, project: &ProjectId, ctx: Ctx<'_>) -> bool {
    ctx.config.projects[project]
        .passes
        .iter()
        .filter(|(_, pass)| pass.mode == Trigger::Scheduled)
        .any(|(&read, pass)| threshold(state, &baseline(state, project, read, ctx.now), pass, ctx).is_some())
}

fn project_best_auto(state: &State, project: &ProjectId, ctx: Ctx<'_>) -> Option<(Read, f64)> {
    if lookback::live(state, project).is_some() || scheduled_due(state, project, ctx) {
        return None;
    }
    let OfferCheck::Ready(pair) = starting_check(state, project, ctx) else { return None };
    let target = f64::from(bar(&pair));
    ctx.config.projects[project]
        .passes
        .iter()
        .filter(|(_, pass)| pass.mode == Trigger::Auto)
        .filter_map(|(&read, _)| {
            let sc = score(state, &baseline(state, project, read, ctx.now), ctx);
            let margin = sc.total - target;
            (sc.active() && margin > 0.0).then_some((read, margin))
        })
        .fold(None, |best, next| if best.as_ref().is_none_or(|b| next.1 > b.1) { Some(next) } else { best })
}

fn winning_auto(state: &State, ctx: Ctx<'_>) -> Option<(ProjectId, Read)> {
    ctx.config
        .ordered_projects()
        .filter_map(|project| project_best_auto(state, project, ctx).map(|(read, m)| (project.clone(), read, m)))
        .fold(None::<(ProjectId, Read, f64)>, |best, next| {
            if best.as_ref().is_none_or(|b| next.2 > b.2) { Some(next) } else { best }
        })
        .map(|(p, r, _)| (p, r))
}

fn read_label(read: Read) -> &'static str {
    match read {
        Read::Pulse => "Pulse",
        Read::DeepSweep => "Deep sweep",
        Read::Dream => "Dream",
    }
}

fn waiting_reason(state: &State, project: &ProjectId, read: Read, target: u32, sc: &Score, ctx: Ctx<'_>) -> String {
    if sc.total <= f64::from(target) {
        return "below target".into();
    }
    if !sc.active() {
        return "waiting for activity".into();
    }
    if let Some((_, active)) = lookback::live(state, project) {
        return format!("waiting for {}", read_label(active));
    }
    if any_real_busy(state) {
        return "waiting for idle".into();
    }
    if any_auto_live(state) {
        return "another auto pass running".into();
    }
    if scheduled_due(state, project, ctx) {
        return "scheduled pass due".into();
    }
    if winning_auto(state, ctx).is_some_and(|(p, r)| &p != project || r != read) {
        return "behind higher-scoring pass".into();
    }
    "ready".into()
}

pub(crate) fn auto_view(
    state: &State,
    project: &ProjectId,
    read: Read,
    offer: &OfferCheck,
    ctx: Ctx<'_>,
) -> AutoView {
    let base = baseline(state, project, read, ctx.now);
    let sc = score(state, &base, ctx);
    // Floor so a score just under target never displays equal to the integer bar before crossing.
    let score_val = sc.total.clamp(0.0, f64::from(u32::MAX)).floor() as u32;
    let active = sc.active();
    match offer {
        OfferCheck::Ready(pair) => {
            let target = bar(pair);
            let waiting = Some(waiting_reason(state, project, read, target, &sc, ctx));
            AutoView { score: score_val, target: Some(target), active, waiting }
        }
        OfferCheck::NoSpareQuota => {
            AutoView { score: score_val, target: None, active, waiting: Some("no spare quota".into()) }
        }
        OfferCheck::NoEligibleModel => {
            AutoView { score: score_val, target: None, active, waiting: Some("no eligible pass model".into()) }
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Score {
    #[serde(skip_serializing_if = "Option::is_none")]
    landings: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    edits: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<f64>,
    days: f64,
    total: f64,
}

impl Score {
    fn active(&self) -> bool {
        [self.landings, self.edits, self.notes].into_iter().flatten().any(|part| part > 0.0)
    }
}

pub(crate) fn score(state: &State, base: &Baseline, ctx: Ctx<'_>) -> Score {
    let counts = lookback::counts(state, &base.project);
    let elapsed = ctx.now.saturating_sub(base.at_ms).max(0) as f64 / 86_400_000.0;
    let part = |x, half| 100.0 * x / (x + half);
    let landed = counts.landings.saturating_sub(base.counts.landings) as f64;
    let (landings, edits, notes, days) = match base.read {
        Read::Pulse => (Some(part(landed, 20.0)), None, None, part(elapsed, 7.0)),
        Read::DeepSweep => (Some(part(landed, 200.0)), None, None, part(elapsed, 30.0)),
        Read::Dream => {
            let edits = counts.memory_edits.saturating_sub(base.counts.memory_edits) as f64;
            let new_notes = notes(state, base, ctx).count() as f64;
            (None, Some(part(edits, 20.0)), Some(part(new_notes, 5.0)), part(elapsed, 14.0))
        }
    };
    let total = days + landings.unwrap_or_default() + edits.unwrap_or_default() + notes.unwrap_or_default();
    Score { landings, edits, notes, days, total }
}

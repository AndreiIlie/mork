use mork_types::ProjectId;
use mork_types::card::Card;
use mork_types::config::{RoutingMode, Standing};
use mork_types::lookback::{AutoView, Baseline, Counts, PassConfig, Read, Trigger};
use mork_types::note::NoteWhat;
use mork_types::reply::Role;
use mork_types::routing::{Axes, NEUTRAL_HARDNESS, hardness};
use mork_types::state::Agent;
use serde::Serialize;

use super::lookback::{self, Start};
use crate::agents::turns;
use crate::decide::Ctx;
use crate::post::Poster;
use crate::routing::choose::{Candidate as Pair, Inputs, Request};
use crate::state::{Change, State};

pub(crate) struct Offer {
    pub pair: Pair,
    pub row: serde_json::Value,
}

pub(crate) enum OfferCheck {
    Ready(Box<Offer>),
    NoSpareQuota,
    NoEligibleModel,
}

fn evaluate_offer(
    state: &State,
    (project, read): (&ProjectId, Read),
    key: &str,
    role: Role,
    at: Standing,
    axes: Option<&Axes>,
    ctx: Ctx<'_>,
) -> OfferCheck {
    let name = role.as_str();
    let (Some(seat), Some(picks)) = (ctx.config.seat_in(name, at), ctx.config.picks.as_ref()) else {
        return OfferCheck::NoEligibleModel;
    };
    let audit = lookback::audit(read, role, axes);
    let req = Request {
        agent: key,
        run: 1,
        mode: RoutingMode::Auto,
        role: crate::routing::seats::role(name, at.phase),
        audit: audit.is_some(),
        leaf: Some(project.as_str()),
        partner: None,
        hardness: audit.unwrap_or_else(|| axes.map_or(NEUTRAL_HARDNESS, |axes| hardness(axes.values()))),
        size: None,
    };
    let rec = Inputs::new(state, ctx).choose(&req, &seat, &picks.pass, role == Role::Foreman);
    match rec.best() {
        Some(best) => OfferCheck::Ready(Box::new(Offer { pair: best.clone(), row: rec.row(&req, axes, None) })),
        None if rec.any_supported => OfferCheck::NoSpareQuota,
        None => OfferCheck::NoEligibleModel,
    }
}

pub(crate) fn offer(
    state: &State,
    card: &Card,
    key: &str,
    role: Role,
    at: Standing,
    axes: Option<&Axes>,
    ctx: Ctx<'_>,
) -> Option<Offer> {
    let read = card.lookback.as_ref()?.read;
    match evaluate_offer(state, (&card.project, read), key, role, at, axes, ctx) {
        OfferCheck::Ready(offer) => Some(*offer),
        OfferCheck::NoSpareQuota | OfferCheck::NoEligibleModel => None,
    }
}

pub(crate) fn starting_check(state: &State, project: &ProjectId, read: Read, ctx: Ctx<'_>) -> OfferCheck {
    let key = format!("{}/foreman", lookback::next_id(state, project.as_str()));
    evaluate_offer(state, (project, read), &key, Role::Foreman, Standing::REPORT, None, ctx)
}

pub(crate) fn starting_offer(state: &State, project: &ProjectId, read: Read, ctx: Ctx<'_>) -> Option<Offer> {
    match starting_check(state, project, read, ctx) {
        OfferCheck::Ready(offer) => Some(*offer),
        OfferCheck::NoSpareQuota | OfferCheck::NoEligibleModel => None,
    }
}

pub(crate) fn bar(pair: &Offer) -> u32 {
    100 - pair.pair.offer.quote.spare
}

fn any_auto_live(state: &State) -> bool {
    state.cards.values().any(|c| c.stage.is_live() && lookback::automatic(c))
}

fn any_real_busy<'a>(state: &State, agents: impl IntoIterator<Item = &'a Agent>) -> bool {
    turns::real_running(state) || agents.into_iter().any(|a| turns::real_owed(state, a))
}

fn idle(p: &Poster<'_>) -> bool {
    !any_auto_live(p.state) && !any_real_busy(p.state, p.all_agents())
}

struct Candidate<'a> {
    project: &'a ProjectId,
    read: Read,
    score: Score,
    margin: f64,
    pair: Offer,
}

struct Pick<'a> {
    scheduled: Vec<(&'a ProjectId, Read, &'static str)>,
    auto: Option<Candidate<'a>>,
}

fn first_scheduled_due(state: &State, project: &ProjectId, ctx: Ctx<'_>) -> Option<(Read, &'static str)> {
    ctx.config.projects[project].passes.iter().filter(|(_, pass)| pass.mode == Trigger::Scheduled).find_map(
        |(&read, pass)| threshold(state, &baseline(state, project, read, ctx.now), pass, ctx).map(|met| (read, met)),
    )
}

fn pick_project_auto<'a>(state: &State, project: &'a ProjectId, ctx: Ctx<'a>, auto: &mut Option<Candidate<'a>>) {
    let passes = &ctx.config.projects[project].passes;
    for (&read, _) in passes.iter().filter(|(_, pass)| pass.mode == Trigger::Auto) {
        let sc = score(state, &baseline(state, project, read, ctx.now), ctx);
        if !sc.active() {
            continue;
        }
        let Some(pair) = starting_offer(state, project, read, ctx) else { continue };
        let margin = sc.total - f64::from(bar(&pair));
        if margin > 0.0 {
            prefer(auto, Candidate { project, read, score: sc, margin, pair });
        }
    }
}

fn pick<'a>(state: &State, include_auto: bool, ctx: Ctx<'a>) -> Pick<'a> {
    let mut scheduled = Vec::new();
    let mut auto = None;
    for project in ctx.config.ordered_projects() {
        let passes = &ctx.config.projects[project].passes;
        if passes.is_empty() || lookback::live(state, project).is_some() {
            continue;
        }
        if let Some((read, met)) = first_scheduled_due(state, project, ctx) {
            scheduled.push((project, read, met));
            continue;
        }
        if include_auto {
            pick_project_auto(state, project, ctx, &mut auto);
        }
    }
    Pick { scheduled, auto }
}

fn record_baselines(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    for project in ctx.config.ordered_projects() {
        if lookback::live(p.state, project).is_some() {
            continue;
        }
        for (&read, pass) in &ctx.config.projects[project].passes {
            if pass.mode != Trigger::Manual && !p.state.baselines.contains_key(&(project.clone(), read)) {
                p.other.push(Change::PutBaseline(baseline(p.state, project, read, ctx.now)));
            }
        }
    }
}

pub(crate) fn due(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    record_baselines(p, ctx);
    let picked = pick(p.state, idle(p), ctx);
    for (project, read, met) in picked.scheduled {
        lookback::begin(p, project, read, Start::Scheduled(met), ctx);
    }
    if let Some(c) = picked.auto {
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

fn read_label(read: Read) -> &'static str {
    match read {
        Read::Pulse => "Pulse",
        Read::DeepSweep => "Deep sweep",
        Read::Dream => "Dream",
    }
}

fn waiting_reason(state: &State, project: &ProjectId, target: u32, sc: &Score, ctx: Ctx<'_>) -> String {
    if sc.total <= f64::from(target) {
        return "below target".into();
    }
    if !sc.active() {
        return "waiting for activity".into();
    }
    if let Some((_, active)) = lookback::live(state, project) {
        return format!("waiting for {}", read_label(active));
    }
    if any_real_busy(state, state.agents.values()) {
        return "waiting for idle".into();
    }
    if any_auto_live(state) {
        return "another auto pass running".into();
    }
    let picked = pick(state, true, ctx);
    if picked.scheduled.iter().any(|(p, _, _)| *p == project) {
        return "scheduled pass due".into();
    }
    let margin = sc.total - f64::from(target);
    if picked.auto.is_some_and(|w| w.margin > margin) {
        return "behind higher-scoring pass".into();
    }
    "ready".into()
}

pub(crate) fn auto_view(state: &State, project: &ProjectId, read: Read, offer: &OfferCheck, ctx: Ctx<'_>) -> AutoView {
    let base = baseline(state, project, read, ctx.now);
    let sc = score(state, &base, ctx);
    // Floor so a score just under target never displays equal to the integer bar before crossing.
    let score_val = sc.total.clamp(0.0, f64::from(u32::MAX)).floor() as u32;
    let active = sc.active();
    match offer {
        OfferCheck::Ready(pair) => {
            let target = bar(pair);
            let waiting = Some(waiting_reason(state, project, target, &sc, ctx));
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

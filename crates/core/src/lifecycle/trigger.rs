use mork_types::ProjectId;
use mork_types::config::ProjectConfig;
use mork_types::lookback::{AutoView, Baseline, Counts, PassConfig, Read, Trigger};
use mork_types::note::NoteWhat;
use serde::Serialize;
use serde_json::{Value, json};

use super::lookback::{self, Start};
use crate::agents::{
    choice::{Eligible, eligible, pool_accounts},
    pools::{self, Reservations},
};
use crate::decide::Ctx;
use crate::post::Poster;
use crate::state::{Change, State};

const PULSE_FLOOR: u32 = 50;
const DREAM_FLOOR: u32 = 5;
const SWEEP_PULSES: u32 = 6;
const SWEEP_COOLDOWN_MS: i64 = 7 * 86_400_000;

pub(crate) struct Headroom {
    pub(crate) pool: String,
    pub(crate) spare: u32,
}

/// The spare of the roomiest pool a look-back's foreman can run on, read once per decision or view; none when no project
/// has an auto pass.
pub(crate) fn auto_headroom(state: &State, ctx: Ctx<'_>) -> Option<Headroom> {
    let auto = |p: &ProjectConfig| p.passes.values().any(|x| x.mode == Trigger::Auto);
    if !ctx.config.projects.values().any(auto) {
        return None;
    }
    headroom(state, &crate::routing::reservations::snapshot(state, ctx), ctx)
}

fn headroom(state: &State, reserved: &Reservations, ctx: Ctx<'_>) -> Option<Headroom> {
    ctx.scores
        .rows("foreman", None)
        .flat_map(|(key, _)| pool_accounts(ctx.config, key.cli).into_iter().map(move |account| (key, account)))
        .filter_map(|(key, account)| {
            let pool = pools::pool(key.cli, &key.model, account);
            match eligible(state, ctx, key, account, &pool, reserved, None) {
                Eligible::Runs { quote } => Some(Headroom { pool, spare: quote.spare }),
                Eligible::Barred
                | Eligible::Unpriced
                | Eligible::NoVibeRate(_)
                | Eligible::Closed
                | Eligible::FiveHourClosed => None,
            }
        })
        .max_by_key(|headroom| headroom.spare)
}

fn any_auto_live(state: &State) -> bool {
    state.cards.values().any(|c| c.stage.is_live() && lookback::automatic(c))
}

struct Candidate<'a> {
    project: &'a ProjectId,
    read: Read,
    progress: Progress,
    priority: f64,
    quota: &'a Headroom,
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

fn pick_project_auto<'a>(
    state: &State,
    project: &'a ProjectId,
    quota: &'a Headroom,
    ctx: Ctx<'a>,
    auto: &mut Option<Candidate<'a>>,
) {
    let passes = &ctx.config.projects[project].passes;
    for (&read, _) in passes.iter().filter(|(_, pass)| pass.mode == Trigger::Auto) {
        let progress = progress(state, project, read, ctx);
        if !progress.active() {
            continue;
        }
        let target = progress.target_for_spare(quota.spare);
        if progress.blocking(target).is_none() {
            let priority = progress.priority(target);
            prefer(auto, Candidate { project, read, progress, priority, quota });
        }
    }
}

// A project's auto passes compete only with a headroom: none when one runs already or none of its foreman's pools is open.
fn pick<'a>(state: &State, quota: Option<&'a Headroom>, ctx: Ctx<'a>) -> Pick<'a> {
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
        if let Some(quota) = quota {
            pick_project_auto(state, project, quota, ctx, &mut auto);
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
    let quota = if any_auto_live(p.state) { None } else { auto_headroom(p.state, ctx) };
    let picked = pick(p.state, quota.as_ref(), ctx);
    for (project, read, met) in picked.scheduled {
        let _ = lookback::begin(p, project, read, Start::Scheduled(met), ctx);
    }
    if let Some(c) = picked.auto {
        let _ = lookback::begin(p, c.project, c.read, Start::Auto(c.quota, &c.progress), ctx);
    }
}

fn prefer<'a>(best: &mut Option<Candidate<'a>>, next: Candidate<'a>) {
    if best.as_ref().is_none_or(|b| next.priority > b.priority) {
        *best = Some(next);
    }
}

fn baseline(state: &State, project: &ProjectId, read: Read, now: i64) -> Baseline {
    if let Some(b) = state.baselines.get(&(project.clone(), read)) {
        return b.clone();
    }
    let cursor = state.lookbacks.get(project).and_then(|reads| reads.get(&read));
    Baseline {
        project: project.clone(),
        read,
        at_ms: cursor.map_or(now, |c| c.ended_ms),
        counts: lookback::counts(state, project),
        unfinished: Vec::new(),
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

fn waiting_reason(
    state: &State,
    project: &ProjectId,
    quota: &Headroom,
    target: u32,
    progress: &Progress,
    ctx: Ctx<'_>,
) -> String {
    if let Some(reason) = progress.blocking(target) {
        return reason.into();
    }
    if let Some((_, active)) = lookback::live(state, project) {
        return format!("waiting for {}", read_label(active));
    }
    if any_auto_live(state) {
        return "another auto pass running".into();
    }
    let picked = pick(state, Some(quota), ctx);
    if picked.scheduled.iter().any(|(p, _, _)| *p == project) {
        return "scheduled pass due".into();
    }
    let priority = progress.priority(target);
    if let Some(next) = picked.auto.filter(|w| w.priority > priority) {
        return if next.read == Read::DeepSweep { "behind Deep sweep" } else { "behind higher-scoring pass" }.into();
    }
    "ready".into()
}

pub(crate) fn auto_view(
    state: &State,
    project: &ProjectId,
    read: Read,
    quota: Option<&Headroom>,
    ctx: Ctx<'_>,
) -> AutoView {
    let progress = progress(state, project, read, ctx);
    let target = progress.target(quota.map(|q| q.spare));
    let waiting = match (quota, target) {
        (Some(quota), Some(target)) => waiting_reason(state, project, quota, target, &progress, ctx),
        _ => "no spare quota".into(),
    };
    AutoView {
        score: progress.displayed(),
        target,
        target_met: target.is_some_and(|target| progress.blocking(target).is_none()),
        waiting: Some(waiting),
    }
}

pub(crate) enum Progress {
    Scored { score: Score, floor: u32 },
    Sweep { pulses: u32, cooling_down: bool },
}

impl Progress {
    fn target_for_spare(&self, spare: u32) -> u32 {
        match self {
            Self::Scored { floor, .. } => (100 - spare).max(*floor),
            Self::Sweep { .. } => SWEEP_PULSES,
        }
    }

    fn target(&self, spare: Option<u32>) -> Option<u32> {
        match self {
            Self::Scored { .. } => spare.map(|spare| self.target_for_spare(spare)),
            Self::Sweep { .. } => Some(SWEEP_PULSES),
        }
    }

    fn displayed(&self) -> u32 {
        match self {
            // Truncate so a fractional score below target cannot display as equal.
            Self::Scored { score, .. } => score.total as u32,
            Self::Sweep { pulses, .. } => *pulses,
        }
    }

    fn active(&self) -> bool {
        match self {
            Self::Scored { score, floor } => score.total >= f64::from(*floor),
            Self::Sweep { .. } => self.blocking(SWEEP_PULSES).is_none(),
        }
    }

    fn blocking(&self, target: u32) -> Option<&'static str> {
        match self {
            Self::Scored { score, floor } => {
                let margin = score.total - f64::from(target);
                (margin < 0.0 || (margin == 0.0 && target > *floor)).then_some("below target")
            }
            Self::Sweep { pulses, .. } if *pulses < SWEEP_PULSES => Some("waiting for completed Pulses"),
            Self::Sweep { cooling_down, .. } => cooling_down.then_some("waiting for seven days since last Deep sweep"),
        }
    }

    fn priority(&self, target: u32) -> f64 {
        match self {
            Self::Scored { score, .. } => score.total - f64::from(target),
            // A due sweep wins over scored passes without assigning it a churn score.
            Self::Sweep { .. } => f64::INFINITY,
        }
    }

    pub(crate) fn record(&self, data: &mut Value, spare: Option<u32>) {
        let target = self.target(spare);
        match self {
            Self::Scored { score, .. } => {
                data["score"] = json!(score);
                data["bar"] = json!(target);
            }
            Self::Sweep { pulses, .. } => {
                data["pulses"] = json!(pulses);
                data["target"] = json!(target);
            }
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
    total: f64,
}

pub(crate) fn progress(state: &State, project: &ProjectId, read: Read, ctx: Ctx<'_>) -> Progress {
    let base = baseline(state, project, read, ctx.now);
    let counts = lookback::counts(state, project);
    let part = |x: u64, half| 100.0 * x as f64 / (x as f64 + half);
    match read {
        Read::Pulse => {
            let total = part(counts.landings.saturating_sub(base.counts.landings), 20.0);
            Progress::Scored {
                score: Score { landings: Some(total), edits: None, notes: None, total },
                floor: PULSE_FLOOR,
            }
        }
        Read::DeepSweep => {
            let pulses = state.deep_sweep_pulses.get(project).copied().unwrap_or_default();
            let cooling_down = state
                .lookbacks
                .get(project)
                .and_then(|reads| reads.get(&Read::DeepSweep))
                .is_some_and(|c| ctx.now.saturating_sub(c.ended_ms) < SWEEP_COOLDOWN_MS);
            Progress::Sweep { pulses, cooling_down }
        }
        Read::Dream => {
            let edits = part(counts.memory_edits.saturating_sub(base.counts.memory_edits), 20.0);
            let lessons = part(notes(state, &base, ctx).count() as u64, 5.0);
            let score = Score { landings: None, edits: Some(edits), notes: Some(lessons), total: edits + lessons };
            Progress::Scored { score, floor: DREAM_FLOOR }
        }
    }
}

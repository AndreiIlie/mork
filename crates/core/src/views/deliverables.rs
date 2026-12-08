// A full card's Build as its deliverables (fac-859): one stage each, one builder session each, in outline order.

use mork_types::AgentKey;
use mork_types::card::{Card, Mode, Stage};
use mork_types::plan::Plan;
use mork_types::view::{OverviewDeliverable, OverviewStage, OverviewStageAt, OverviewStageKind, SessionPick};

use super::timeline::{Mark, Point};

/// The Build phase the deliverables stand in for: its window and where it stands; none before it starts.
#[derive(Debug, Clone, Copy)]
pub(super) struct Phase {
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub at: OverviewStageAt,
}

struct Rolled<'a> {
    name: &'a str,
    at: i64,
    pick: Option<&'a SessionPick>,
}

// A full card's Specs list the seats spawned in their windows. With an outline, the Build its deliverables ran in
// (`build`, after the last Spec) stands as them; before it starts they follow the last Spec, to come.
pub(super) fn split_build(
    card: &Card,
    rail: &mut Vec<OverviewStage>,
    spec: Option<usize>,
    build: Option<usize>,
    points: &[Point],
) {
    if card.mode != Mode::Full {
        return;
    }
    for st in rail.iter_mut().filter(|st| matches!(st.kind, OverviewStageKind::Spec | OverviewStageKind::Fix)) {
        st.seats = spawned(points, st.start_ms, st.end_ms);
    }
    let Some(plan) = card.plan.as_ref().filter(|p| !p.deliverables.is_empty()) else { return };
    match build {
        Some(b) => {
            let st = &rail[b];
            let phase = Phase { start_ms: st.start_ms, end_ms: st.end_ms, at: st.at };
            let parts = stages(card, plan, Some(phase), points);
            rail.splice(b..=b, parts);
        }
        None => {
            let at = spec.map_or(rail.len(), |s| s + 1);
            let parts = stages(card, plan, None, points);
            rail.splice(at..at, parts);
        }
    }
}

/// One stage per deliverable of the card's plan: those before `plan.current` finished at their rollover, the current
/// one standing as its phase does, the rest to come. A deliverable's seats are those spawned inside its window.
pub(super) fn stages(card: &Card, plan: &Plan, phase: Option<Phase>, points: &[Point]) -> Vec<OverviewStage> {
    let rolled: Vec<Rolled<'_>> = points
        .iter()
        .filter_map(|p| {
            let Mark::Rolled { name, pick } = &p.mark else { return None };
            Some(Rolled { name, at: p.at, pick: pick.as_ref() })
        })
        .collect();
    let counts = super::pipeline::plan_view(card, plan).deliverables;
    let mut start = phase.map(|ph| ph.start_ms);
    let mut out = Vec::with_capacity(plan.deliverables.len());
    for (i, d) in counts.iter().enumerate() {
        let started = phase.filter(|_| i <= plan.current);
        let finished =
            started.and_then(|ph| rolled.iter().rev().find(|r| r.name == d.deliverable.name && r.at >= ph.start_ms));
        let rolled_out = finished.filter(|_| i < plan.current);
        let end = rolled_out.map(|r| r.at).or_else(|| started.and_then(|ph| ph.end_ms).filter(|_| i == plan.current));
        let at = match started {
            None => OverviewStageAt::ToCome,
            Some(_) if i < plan.current => OverviewStageAt::Passed,
            Some(ph) => ph.at,
        };
        // An older journal's rollover without its row leaves that deliverable, and the next one's start, untimed.
        let timed = started.is_some() && (i == plan.current || rolled_out.is_some());
        let from = start.filter(|_| timed).map(|s| end.map_or(s, |e| s.min(e)));
        let planning = i == plan.current && at == OverviewStageAt::Current && matches!(card.stage, Stage::Brief);
        let total = d.deliverable.tasks.len();
        let summary = if planning {
            "plan".to_owned()
        } else if started.is_none() || total == 0 {
            String::new()
        } else {
            format!("{}/{total}", d.done)
        };
        out.push(OverviewStage {
            kind: OverviewStageKind::Deliverable,
            label: d.deliverable.name.clone(),
            at,
            start_ms: from.unwrap_or(0),
            end_ms: end.filter(|_| timed),
            summary,
            round: None,
            deliverable: Some(OverviewDeliverable {
                n: u32::try_from(i + 1).unwrap_or(u32::MAX),
                pick: finished.and_then(|r| r.pick.cloned()),
            }),
            seats: from.map(|f| spawned(points, f, end)).unwrap_or_default(),
        });
        start = end;
    }
    out
}

fn spawned(points: &[Point], from: i64, to: Option<i64>) -> Vec<AgentKey> {
    let mut seats: Vec<AgentKey> = points
        .iter()
        .filter(|p| p.at >= from && to.is_none_or(|t| p.at < t))
        .filter_map(|p| if let Mark::Spawned(agent) = &p.mark { Some(agent.clone()) } else { None })
        .collect();
    crate::agents::children::sort_keys(&mut seats);
    seats
}

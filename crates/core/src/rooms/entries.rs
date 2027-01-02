//! What a room hears of the projects it covers, each entry stored in the commit of the change it tells. An entry says
//! that something happened, never where a card stands now: that is read from the card.

use std::collections::BTreeMap;

use mork_types::card::Card;
use mork_types::orchestrator::{OrchestratorAsk, OrchestratorWhat};
use mork_types::pa_room::{Noted, RoomEvent, RoomSource};
use mork_types::{AskId, CardId, ProjectId};

use crate::decide::{Ctx, Decision};
use crate::messages::streams::{message_projects, on_stream};
use crate::state::{Change, State};

type Line = (ProjectId, RoomSource, String);

/// Adds the entries of a decision whose streams are already recorded, for every room that covers their project.
pub fn record(state: &State, d: &mut Decision, ctx: Ctx<'_>) {
    if state.rooms.is_empty() {
        return;
    }
    let mut lines = stages(state, &d.changes);
    lines.extend(streams(state, &d.changes, ctx));
    for (project, source, line) in lines {
        for room in state.rooms.values().filter(|r| r.projects.contains(&project)) {
            let data =
                Noted::Event { time: ctx.now, project: project.clone(), source: source.clone(), line: line.clone() };
            d.changes.push(Change::AddRoomEvent(RoomEvent { room: room.id.clone(), data }));
        }
    }
}

// A card's stage as the whole commit leaves it, so one written twice, or only paused, adds no more than its one change.
fn stages(state: &State, changes: &[Change]) -> Vec<Line> {
    let mut last: BTreeMap<&CardId, &Card> = BTreeMap::new();
    for c in changes {
        if let Change::PutCard(card) = c {
            last.insert(&card.id, card);
        }
    }
    let moved = last.into_values().filter_map(|card| {
        let to = card.stage.as_str();
        let line = match state.cards.get(&card.id) {
            Some(was) if was.stage == card.stage => return None,
            Some(was) => format!("{} moved from {} to {to}", card.id, was.stage.as_str()),
            // An ended card left in the store is written again with its end unchanged.
            None if state.unloaded.cards.contains_key(&card.id) && !card.stage.is_live() => return None,
            None => format!("{} is {to}", card.id),
        };
        let source = RoomSource::Card { card: card.id.clone(), finding: None };
        Some((card.project.clone(), source, line))
    });
    moved.collect()
}

fn streams(state: &State, changes: &[Change], ctx: Ctx<'_>) -> Vec<Line> {
    let mut lines = Vec::new();
    for c in changes {
        if let Change::AddMessage(m) = c
            && on_stream(m)
        {
            let to = m.to.as_deref().unwrap_or_default();
            let line = format!("message from {} to {to} in {}", m.from.label(), m.place);
            let source = RoomSource::Message { place: m.place.clone(), seq: m.seq };
            let projects = message_projects(state, changes, m, ctx.config);
            lines.extend(projects.into_iter().map(|p| (p, source.clone(), line.clone())));
        } else if let Change::AddOrchestratorEvent(e) = c
            && let Some((ask, line)) = asked(&e.what, &e.project, changes)
        {
            lines.push((e.project.clone(), RoomSource::Ask { ask }, line));
        }
    }
    lines
}

// An ask's line. Its opening already tells the `given` that comes with it, and a `review` has no source to name.
fn asked(what: &OrchestratorWhat, project: &ProjectId, changes: &[Change]) -> Option<(AskId, String)> {
    let line = |a: &OrchestratorAsk, happened: &str| Some((a.ask.clone(), format!("ask {} {happened}", a.ask)));
    match what {
        OrchestratorWhat::AskOpened(a) => line(a, "opened"),
        OrchestratorWhat::AskClosed(a) => line(a, "closed"),
        OrchestratorWhat::Given(a) if opens(changes, &a.ask) => None,
        OrchestratorWhat::Given(a) => line(a, &format!("given to orchestrator:{project}")),
        OrchestratorWhat::Opinion { ask, .. } => line(ask, &format!("sent to orchestrator:{project} for an opinion")),
        OrchestratorWhat::Message { .. } | OrchestratorWhat::Review { .. } => None,
    }
}

fn opens(changes: &[Change], ask: &AskId) -> bool {
    changes.iter().any(|c| {
        matches!(c, Change::AddOrchestratorEvent(e) if matches!(&e.what, OrchestratorWhat::AskOpened(a) if a.ask == *ask))
    })
}

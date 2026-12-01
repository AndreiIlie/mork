// The Arena's tasks (fac-836): each builder deliverable of a landed full card whose builder carries a rating, the
// commit its build started from, and the request both sides get. Read from the store's records; nothing new is kept.

use std::fmt::Write as _;

use mork_types::action::{ActionStatus, ActionWhat};
use mork_types::arena::Task;
use mork_types::card::Card;
use mork_types::choice::{Rating, Topic};
use mork_types::{ActionId, CardId};
use serde_json::Value;

use crate::git::mirror;
use crate::paths::Home;
use crate::store::{JournalRow, Store};

/// A task, and the request its sides are given.
pub struct Replay {
    pub task: Task,
    pub request: String,
}

/// The commit a builder's first build turn started from: the head of the latest take done before that turn was made,
/// else the run's base.
pub fn start_commit(base_at: &str, first_turn_ms: i64, takes: &[(i64, String)]) -> String {
    let before = takes.iter().filter(|(made, _)| *made < first_turn_ms);
    before.max_by_key(|(made, _)| *made).map_or_else(|| base_at.to_owned(), |(_, head)| head.clone())
}

// A builder of a card's latest run, as its records tell it.
#[derive(Default)]
struct Builder {
    agent: String,
    deliverable: String,
    rated: Option<(Topic, Rating)>,
    first_turn: Option<String>,
}

// The latest run's rows, from its `card.base`: its base commit, its builders and its actions.
struct Run {
    base_at: String,
    builders: Vec<Builder>,
    actions: Vec<ActionId>,
}

fn run_of(rows: &[JournalRow], run: u32) -> Option<Run> {
    let from = rows.iter().rposition(|r| r.2 == "card.base" && r.3["run"].as_u64() == Some(u64::from(run)))?;
    let base_at = rows[from].3["at"].as_str()?.to_owned();
    let mut out = Run { base_at, builders: Vec::new(), actions: Vec::new() };
    for (_, _, kind, data) in &rows[from + 1..] {
        let agent = data["agent"].as_str().unwrap_or_default();
        let builder = out.builders.iter_mut().find(|b| b.agent == agent);
        match (kind.as_str(), builder) {
            ("child.spawned", None) if data["role"] == "builder" => out.builders.push(Builder {
                agent: agent.to_owned(),
                deliverable: data["deliverable"].as_str().unwrap_or_default().to_owned(),
                ..Builder::default()
            }),
            ("seat.choice", Some(b)) => b.rated = rated(data).or(b.rated),
            ("cost", Some(b)) if b.first_turn.is_none() && data["checkout_writer"] == true => {
                b.first_turn = data["job"].as_str().map(str::to_owned);
            }
            ("action", _) => out.actions.extend(data["id"].as_str().map(ActionId::from)),
            _ => {}
        }
    }
    Some(out)
}

// The deciding topic and the rating given for it, as the engine's choice recorded them.
fn rated(data: &Value) -> Option<(Topic, Rating)> {
    let topic = serde_json::from_value(data["topic"].clone()).ok()?;
    Some((topic, serde_json::from_value(data["given"].clone()).ok()?))
}

/// Every replayable task, newest landed first; a card whose records can't be read is left out.
pub fn tasks(store: &Store, home: &Home) -> Vec<Task> {
    let cards = store.landed_full_cards().unwrap_or_default();
    let mut out: Vec<Task> =
        cards.iter().flat_map(|c| replays(store, home, c).unwrap_or_default()).map(|r| r.task).collect();
    out.sort_by(|a, b| b.landed_ms.cmp(&a.landed_ms).then(a.card.cmp(&b.card)).then(a.deliverable.cmp(&b.deliverable)));
    out
}

/// One task, by its card and its deliverable's number from 1, with its request; why not when it isn't replayable.
pub fn task(store: &Store, home: &Home, card: &CardId, deliverable: u64) -> Result<Replay, String> {
    let cards = store.landed_full_cards().map_err(|e| e.to_string())?;
    let c = cards.iter().find(|c| c.id == *card).ok_or_else(|| format!("{card} is no landed full card"))?;
    let all = replays(store, home, c)?;
    let n = c.plan.as_ref().map_or(0, |p| p.deliverables.len());
    all.into_iter().find(|r| r.task.deliverable == deliverable).ok_or_else(|| {
        format!(
            "{card}'s deliverable {deliverable} of {n} isn't replayable: its builder must carry a rating and have \
             built, and the mirror must still hold the commit its build started from"
        )
    })
}

fn replays(store: &Store, home: &Home, c: &Card) -> Result<Vec<Replay>, String> {
    let rows = store.card_events(c.id.as_str()).map_err(|e| e.to_string())?;
    let Some(run) = run_of(&rows, c.run) else { return Ok(Vec::new()) };
    let actions = store.actions_of(&run.actions.iter().cloned().collect()).map_err(|e| e.to_string())?;
    let done = actions.iter().filter(|a| a.status == ActionStatus::Done);
    let takes: Vec<(i64, String)> = done
        .clone()
        .filter_map(|a| match &a.what {
            ActionWhat::Take { head, .. } => Some((a.created_ms, head.0.clone())),
            _ => None,
        })
        .collect();
    let boards: Vec<(i64, &str)> = done
        .filter_map(|a| match &a.what {
            ActionWhat::ChangeBoardCard { after, .. } => Some((a.created_ms, after.as_str())),
            _ => None,
        })
        .collect();
    let landed_ms = store.landed_ms(c.id.as_str()).map_err(|e| e.to_string())?.unwrap_or_default();
    let mirror = mirror::ensure(home, c.project.as_str()).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for b in &run.builders {
        let (Some((topic, rating)), Some(job)) = (b.rated, b.first_turn.as_deref()) else { continue };
        let Some(made) = store.job_made_ms(job).map_err(|e| e.to_string())? else { continue };
        let Some((n, d)) = deliverable(c, &b.deliverable) else { continue };
        let start = start_commit(&run.base_at, made, &takes);
        if mirror::rev(home, &mirror, &start).is_none() {
            continue;
        }
        let board = boards.iter().filter(|(at, _)| *at < made).max_by_key(|(at, _)| *at).map(|(_, text)| *text);
        let task = Task {
            project: c.project.clone(),
            card: c.id.clone(),
            title: c.title.clone(),
            deliverable: n,
            name: d.name.clone(),
            topic,
            rating,
            start,
            landed_ms,
            tasks: d.tasks.clone(),
        };
        out.push(Replay { request: request(c, &d.name, board), task });
    }
    Ok(out)
}

fn deliverable<'a>(c: &'a Card, name: &str) -> Option<(u64, &'a mork_types::plan::Deliverable)> {
    let all = &c.plan.as_ref()?.deliverables;
    let i = all.iter().position(|d| d.name == name)?;
    Some((u64::try_from(i).ok()? + 1, &all[i]))
}

// The card, its approved brief, its plan with the side's deliverable named, and the decisions standing on its board
// card before the build began.
fn request(c: &Card, name: &str, board: Option<&str>) -> String {
    let mut out = format!("Build the deliverable \"{name}\" of this card, alone, in your clone.\n\n## The card\n\n");
    let _ = writeln!(out, "{}\n\n{}", c.title, c.description.trim());
    if let Some(brief) = &c.brief {
        let _ = write!(out, "\n## The approved brief\n\n{}\n", brief.trim());
    }
    out.push_str("\n## The plan\n\nIts deliverables, in order; yours is marked.\n");
    for d in c.plan.iter().flat_map(|p| &p.deliverables) {
        let mark = if d.name == name { " (yours)" } else { "" };
        let _ = write!(out, "\n### {}{mark}\n\n", d.name);
        out.extend(d.tasks.iter().map(|t| format!("- {t}\n")));
    }
    let notes = board.and_then(|text| mork_core::board::parse(text).ok()).map(|f| f.notes).unwrap_or_default();
    out.push_str(&mork_core::agents::prompt::standing_decisions(&notes, "## Decisions recorded before its build"));
    out
}

#[cfg(test)]
mod tests {
    use super::start_commit;

    #[test]
    fn a_build_starts_from_the_latest_take_made_before_its_first_turn() {
        let takes = [(100, "a".to_owned()), (300, "c".to_owned()), (200, "b".to_owned())];
        assert_eq!(start_commit("base", 250, &takes), "b");
        assert_eq!(start_commit("base", 301, &takes), "c");
    }

    #[test]
    fn a_build_with_no_earlier_take_starts_from_the_run_base() {
        assert_eq!(start_commit("base", 50, &[(100, "a".to_owned())]), "base");
        assert_eq!(start_commit("base", 100, &[(100, "a".to_owned())]), "base");
        assert_eq!(start_commit("base", 10, &[]), "base");
    }
}

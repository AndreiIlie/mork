// The Arena's tasks (fac-836): each builder deliverable of a landed full card whose builder carries a rating, the
// commit its build started from, and the request both sides get. Read from the store's records; nothing new is kept.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use mork_types::action::{Action, ActionStatus, ActionWhat};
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

// The latest run's rows, from its `card.base`: its base commit, its builders, its actions, and the takes the card
// withdrew (`(job, head)`), whose heads it never kept.
#[derive(Default)]
struct Run {
    base_at: String,
    builders: Vec<Builder>,
    actions: Vec<ActionId>,
    withdrawn: BTreeSet<(String, String)>,
    // A spawn's choice is journaled before its `child.spawned`: each seat's latest rating, until its builder is named.
    chosen: BTreeMap<String, (Topic, Rating)>,
}

impl Run {
    fn read(&mut self, kind: &str, data: &Value) {
        let agent = data["agent"].as_str().unwrap_or_default();
        let text = |key: &str| data[key].as_str().unwrap_or_default().to_owned();
        match kind {
            "child.spawned" if data["role"] == "builder" && !self.builders.iter().any(|b| b.agent == agent) => {
                let rated = self.chosen.get(agent).copied();
                self.builders.push(Builder {
                    agent: agent.to_owned(),
                    deliverable: text("deliverable"),
                    rated,
                    first_turn: None,
                });
            }
            "seat.choice" => {
                let Some(r) = rated(data) else { return };
                self.chosen.insert(agent.to_owned(), r);
                self.builders.iter_mut().filter(|b| b.agent == agent).for_each(|b| b.rated = Some(r));
            }
            "cost" if data["checkout_writer"] == true => {
                let first = self.builders.iter_mut().find(|b| b.agent == agent && b.first_turn.is_none());
                first.into_iter().for_each(|b| b.first_turn = data["job"].as_str().map(str::to_owned));
            }
            "action" => self.actions.extend(data["id"].as_str().map(ActionId::from)),
            "take.retired" | "take.superseded" => {
                self.withdrawn.insert((text("job"), text("head")));
            }
            _ => {}
        }
    }
}

fn run_of(rows: &[JournalRow], run: u32) -> Option<Run> {
    let from = rows.iter().rposition(|r| r.2 == "card.base" && r.3["run"].as_u64() == Some(u64::from(run)))?;
    let mut out = Run { base_at: rows[from].3["at"].as_str()?.to_owned(), ..Run::default() };
    for (_, _, kind, data) in &rows[from + 1..] {
        out.read(kind, data);
    }
    Some(out)
}

// The deciding topic and the rating given for it, as the engine's choice recorded them.
fn rated(data: &Value) -> Option<(Topic, Rating)> {
    let topic = serde_json::from_value(data["topic"].clone()).ok()?;
    Some((topic, serde_json::from_value(data["given"].clone()).ok()?))
}

/// Every replayable task, newest landed first; a card whose records can't be read is left out. Each project's
/// mirror is asked once for all its start commits.
pub fn tasks(store: &Store, home: &Home) -> Vec<Task> {
    let cards = store.landed_full_cards().unwrap_or_default();
    let mut by_project: BTreeMap<String, Vec<Replay>> = BTreeMap::new();
    for c in &cards {
        by_project.entry(c.project.to_string()).or_default().extend(candidates(store, c).unwrap_or_default());
    }
    let mut out: Vec<Task> = by_project.into_iter().flat_map(|(p, all)| held(home, &p, all)).map(|r| r.task).collect();
    out.sort_by(|a, b| b.landed_ms.cmp(&a.landed_ms).then(a.card.cmp(&b.card)).then(a.deliverable.cmp(&b.deliverable)));
    out
}

/// One task, by its card and its deliverable's number from 1, with its request; why not when it isn't replayable.
pub fn task(store: &Store, home: &Home, card: &CardId, deliverable: u64) -> Result<Replay, String> {
    let cards = store.landed_full_cards().map_err(|e| e.to_string())?;
    let c = cards.iter().find(|c| c.id == *card).ok_or_else(|| format!("{card} is no landed full card"))?;
    let one = candidates(store, c)?.into_iter().filter(|r| r.task.deliverable == deliverable).collect();
    let n = c.plan.as_ref().map_or(0, |p| p.deliverables.len());
    held(home, c.project.as_str(), one).into_iter().next().ok_or_else(|| {
        format!(
            "{card}'s deliverable {deliverable} of {n} isn't replayable: its builder must carry a rating and have \
             built, and the mirror must still hold the commit its build started from"
        )
    })
}

// The replays whose start commit the project's mirror still holds; none when it can't be read.
fn held(home: &Home, project: &str, all: Vec<Replay>) -> Vec<Replay> {
    let starts: Vec<&str> = all.iter().map(|r| r.task.start.as_str()).collect();
    let present = mirror::ensure(home, project).and_then(|m| mirror::present(home, &m, &starts)).unwrap_or_default();
    all.into_iter().filter(|r| present.contains(&r.task.start)).collect()
}

// A landed card's rated builders that built, each with its start commit and request, the mirror not yet asked.
fn candidates(store: &Store, c: &Card) -> Result<Vec<Replay>, String> {
    let rows = store.card_replay_events(c.id.as_str()).map_err(|e| e.to_string())?;
    let Some(run) = run_of(&rows, c.run) else { return Ok(Vec::new()) };
    let actions = store.actions_of(&run.actions.iter().cloned().collect()).map_err(|e| e.to_string())?;
    let (takes, boards) = kept(&actions, &run.withdrawn);
    let landed_ms = store.landed_ms(c.id.as_str()).map_err(|e| e.to_string())?.unwrap_or_default();
    let mut out = Vec::new();
    for b in &run.builders {
        let (Some((topic, rating)), Some(job)) = (b.rated, b.first_turn.as_deref()) else { continue };
        let Some(made) = store.job_made_ms(job).map_err(|e| e.to_string())? else { continue };
        let Some((n, d)) = deliverable(c, &b.deliverable) else { continue };
        let board = boards.iter().filter(|(at, _)| *at < made).max_by_key(|(at, _)| *at).map(|(_, text)| *text);
        let task = Task {
            project: c.project.clone(),
            card: c.id.clone(),
            title: c.title.clone(),
            deliverable: n,
            name: d.name.clone(),
            topic,
            rating,
            start: start_commit(&run.base_at, made, &takes),
            landed_ms,
            tasks: d.tasks.clone(),
        };
        out.push(Replay { request: request(c, &d.name, board), task });
    }
    Ok(out)
}

// Each with when its action was made.
type Stamped<T> = Vec<(i64, T)>;

// The run's done takes whose heads the card kept, and the board file's text after each of its done writes; each
// with when its action was made.
fn kept<'a>(actions: &'a [Action], withdrawn: &BTreeSet<(String, String)>) -> (Stamped<String>, Stamped<&'a str>) {
    let (mut takes, mut boards) = (Vec::new(), Vec::new());
    for a in actions.iter().filter(|a| a.status == ActionStatus::Done) {
        match &a.what {
            ActionWhat::Take { head, job, .. } if !withdrawn.contains(&(job.to_string(), head.0.clone())) => {
                takes.push((a.created_ms, head.0.clone()));
            }
            ActionWhat::ChangeBoardCard { text, .. } if !text.is_empty() => boards.push((a.created_ms, text.as_str())),
            _ => {}
        }
    }
    (takes, boards)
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
    use mork_types::action::{Action, ActionStatus, ActionWhat, BoardEdit};
    use serde_json::{Value, json};

    use super::{kept, request, run_of, start_commit};

    fn row(kind: &str, data: Value) -> crate::store::JournalRow {
        (0, Some("fac-1".into()), kind.into(), data)
    }

    fn done(what: &ActionWhat, created_ms: i64) -> Action {
        let status = serde_json::to_value(ActionStatus::Done).unwrap();
        let a = json!({"id": format!("a{created_ms}"), "what": what, "key": "k", "status": status, "attempts": 1,
                       "created_ms": created_ms, "cancelled": false});
        serde_json::from_value(a).unwrap()
    }

    fn take(head: &str, job: &str) -> ActionWhat {
        ActionWhat::Take { card: "fac-1".into(), head: mork_types::Sha::new(head), job: job.into() }
    }

    #[test]
    fn a_builder_keeps_the_rating_its_spawn_chose_before_it_was_named() {
        let rows = [
            row("card.base", json!({"run": 1, "at": "base1"})),
            row("seat.choice", json!({"agent": "fac-1/builder-1", "topic": "ui", "given": 3.5})),
            row("child.spawned", json!({"agent": "fac-1/builder-1", "role": "builder", "deliverable": "Filter"})),
            row("cost", json!({"agent": "fac-1/builder-1", "job": "job-1", "checkout_writer": true})),
        ];
        let run = run_of(&rows, 1).unwrap();
        let b = &run.builders[0];
        assert_eq!(
            (b.rated.map(|(t, r)| (t.as_str(), r.to_string())), b.first_turn.as_deref()),
            (Some(("ui", "3.5".into())), Some("job-1"))
        );
    }

    #[test]
    fn a_take_the_card_withdrew_is_no_start_commit() {
        let rows = [
            row("card.base", json!({"run": 1, "at": "base1"})),
            row("take.superseded", json!({"head": "h2", "job": "job-2"})),
            row("take.retired", json!({"head": "h3", "job": "job-3"})),
        ];
        let run = run_of(&rows, 1).unwrap();
        let actions = [done(&take("h1", "job-1"), 10), done(&take("h2", "job-2"), 20), done(&take("h3", "job-3"), 30)];
        let (takes, _) = kept(&actions, &run.withdrawn);
        assert_eq!(takes, [(10, "h1".to_owned())]);
        assert_eq!(start_commit(&run.base_at, 40, &takes), "h1");
    }

    #[test]
    fn a_replays_request_holds_the_decisions_its_board_file_held_before_the_build() {
        let (_, text) = mork_core::board::new_card("FAC-1", "Filter", "Filter the page.", "2026-11-21 10:00").unwrap();
        let text =
            mork_core::board::add_note(&text, "fac-1/foreman 01.12: Decision: Filter per project.", "2026-11-21 10:00")
                .unwrap();
        let edit = BoardEdit::Note { who: "fac-1/foreman".into(), text: "Decision: Filter per project.".into() };
        let write = ActionWhat::ChangeBoardCard {
            project: "fac".into(),
            file: "tasks/fac-1.md".into(),
            edit,
            before: "d0".into(),
            after: "d1".into(),
            text: text.clone(),
            dest: String::new(),
            card: None,
            lands: None,
        };
        let actions = [done(&write, 10)];
        let (_, boards) = kept(&actions, &Default::default());
        assert_eq!(boards, [(10, text.as_str())]);
        let mut c = mork_types::card::Card::new("fac-1".into(), "fac", "Filter", mork_types::card::Mode::Full, 1, 0);
        c.plan = Some(mork_types::plan::Plan::whole_card(vec!["Add it".into()], 0));
        let asked = request(&c, mork_types::card::WHOLE_CARD, Some(boards[0].1));
        assert!(
            asked.contains("## Decisions recorded before its build") && asked.contains("Filter per project."),
            "{asked}"
        );
    }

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

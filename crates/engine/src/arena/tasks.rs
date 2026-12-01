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

/// Every replayable task, newest landed first, with no request; a card whose records can't be read is left out.
/// Each project's mirror is asked once for all its start commits.
pub fn tasks(store: &Store, home: &Home) -> Vec<Task> {
    let cards = store.landed_full_cards().unwrap_or_default();
    let mut by_project: BTreeMap<String, Vec<(Task, i64)>> = BTreeMap::new();
    for c in &cards {
        by_project.entry(c.project.to_string()).or_default().extend(candidates(store, c).unwrap_or_default());
    }
    let mut out: Vec<Task> = by_project.into_iter().flat_map(|(p, all)| held(home, &p, all)).map(|(t, _)| t).collect();
    out.sort_by(|a, b| b.landed_ms.cmp(&a.landed_ms).then(a.card.cmp(&b.card)).then(a.deliverable.cmp(&b.deliverable)));
    out
}

/// One task, by its card and its deliverable's number from 1, with its request; why not when it isn't replayable.
/// `files` holds each board card's file, as the board was last read: a card no longer on it gets no decisions.
pub fn task(
    store: &Store,
    home: &Home,
    card: &CardId,
    deliverable: u64,
    files: &BTreeMap<CardId, String>,
) -> Result<Replay, String> {
    let cards = store.landed_full_cards().map_err(|e| e.to_string())?;
    let c = cards.iter().find(|c| c.id == *card).ok_or_else(|| format!("{card} is no landed full card"))?;
    let one = candidates(store, c)?.into_iter().filter(|(t, _)| t.deliverable == deliverable).collect();
    let n = c.plan.as_ref().map_or(0, |p| p.deliverables.len());
    let (task, made) = held(home, c.project.as_str(), one).into_iter().next().ok_or_else(|| {
        format!(
            "{card}'s deliverable {deliverable} of {n} isn't replayable: its builder must carry a rating and have \
             built, and the mirror must still hold the commit its build started from"
        )
    })?;
    let ids = std::iter::once(&c.id).chain(c.carries.iter().map(|k| &k.id));
    let mut boards = Boards::new();
    for (id, file) in ids.filter_map(|id| Some((id, files.get(id)?))) {
        let name = mork_core::board::writes::name(file);
        let writes = store.board_writes_naming(c.project.as_str(), name).map_err(|e| e.to_string())?;
        boards.insert(id.to_string(), (file.clone(), of_file(writes, file)));
    }
    Ok(Replay { request: request(c, &task.name, &boards, made), task })
}

// The tasks whose start commit the project's mirror still holds, each with when its first build turn was made; none
// when it can't be read.
fn held(home: &Home, project: &str, all: Vec<(Task, i64)>) -> Vec<(Task, i64)> {
    let starts: Vec<&str> = all.iter().map(|(t, _)| t.start.as_str()).collect();
    let present = mirror::ensure(home, project).and_then(|m| mirror::present(home, &m, &starts)).unwrap_or_default();
    all.into_iter().filter(|(t, _)| present.contains(&t.start)).collect()
}

// The writes to a board file, whatever card each was made for: by its name, in the folder it was in or a close
// moved it to, as a board card's notes are told apart.
fn of_file(writes: Vec<Action>, file: &str) -> Vec<Action> {
    let name = |f: &str| mork_core::board::writes::name(f).to_owned();
    let own = |a: &Action| matches!(&a.what, ActionWhat::ChangeBoardCard { file: f, dest, .. } if name(f) == name(file) || name(dest) == name(file));
    writes.into_iter().filter(own).collect()
}

// A landed card's rated builders that built, each task with when its first build turn was made, the mirror not yet
// asked.
fn candidates(store: &Store, c: &Card) -> Result<Vec<(Task, i64)>, String> {
    let rows = store.card_replay_events(c.id.as_str()).map_err(|e| e.to_string())?;
    let Some(run) = run_of(&rows, c.run) else { return Ok(Vec::new()) };
    let actions = store.actions_of(&run.actions.iter().cloned().collect()).map_err(|e| e.to_string())?;
    let takes = kept(&actions, &run.withdrawn);
    let landed_ms = store.landed_ms(c.id.as_str()).map_err(|e| e.to_string())?.unwrap_or_default();
    let mut out = Vec::new();
    for b in &run.builders {
        let (Some((topic, rating)), Some(job)) = (b.rated, b.first_turn.as_deref()) else { continue };
        let Some(made) = store.job_made_ms(job).map_err(|e| e.to_string())? else { continue };
        let Some((n, d)) = deliverable(c, &b.deliverable) else { continue };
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
        out.push((task, made));
    }
    Ok(out)
}

// The run's done takes whose heads the card kept, each with when its action was made: as the card reads one, its
// result a head taken that rewrites nothing pushed, and none the card withdrew or retired.
fn kept(actions: &[Action], withdrawn: &BTreeSet<(String, String)>) -> Vec<(i64, String)> {
    let done = actions.iter().filter(|a| a.status == ActionStatus::Done && !a.withdrawn);
    let taken = |a: &Action| {
        let t = a.result.as_ref().and_then(|r| serde_json::from_value::<mork_types::work::Taken>(r.clone()).ok());
        t.is_some_and(|t| !t.rewrites_pushed)
    };
    done.filter(|a| taken(a))
        .filter_map(|a| match &a.what {
            ActionWhat::Take { head, job, .. } if !withdrawn.contains(&(job.to_string(), head.0.clone())) => {
                Some((a.created_ms, head.0.clone()))
            }
            _ => None,
        })
        .collect()
}

// Each card's board file and the recorded writes to it, by its id.
type Boards = BTreeMap<String, (String, Vec<Action>)>;

// A board file's notes when `made` came: those of its text after the latest write landed before then, which landed on
// the file it was made from, under each note landed there since with no text kept (written over the file as found).
fn notes_before(writes: &[Action], made: i64) -> Vec<String> {
    let landed = |a: &Action| a.done_ms.unwrap_or(a.created_ms);
    let mut before: Vec<&Action> =
        writes.iter().filter(|a| a.status == ActionStatus::Done && landed(a) < made).collect();
    before.sort_by_key(|a| std::cmp::Reverse(landed(a)));
    let at = before.iter().position(|a| file_text(a).is_some()).unwrap_or(before.len());
    let mut notes: Vec<String> = before[..at].iter().filter_map(|a| mork_core::board::writes::note_of(a)).collect();
    let file = before.get(at).and_then(|a| file_text(a)).and_then(|t| mork_core::board::parse(t).ok());
    notes.extend(file.map(|f| f.notes).unwrap_or_default());
    notes
}

// The whole file a board write left, when it was made from the file as last read.
fn file_text(a: &Action) -> Option<&str> {
    match &a.what {
        ActionWhat::ChangeBoardCard { text, .. } => Some(text.as_str()).filter(|t| !t.is_empty()),
        _ => None,
    }
}

fn deliverable<'a>(c: &'a Card, name: &str) -> Option<(u64, &'a mork_types::plan::Deliverable)> {
    let all = &c.plan.as_ref()?.deliverables;
    let i = all.iter().position(|d| d.name == name)?;
    Some((u64::try_from(i).ok()? + 1, &all[i]))
}

// The card, its approved brief, its plan with the side's deliverable named, each card the run carried, and the
// decisions standing on each one's board file before the build began; each description without its dated notes.
fn request(c: &Card, name: &str, boards: &Boards, made: i64) -> String {
    let body = |id: &CardId, description: &str| {
        let (file, writes) = boards.get(id.as_str()).map_or(("", &[][..]), |(f, w)| (f.as_str(), w.as_slice()));
        mork_core::board::writes::without_notes(writes, file, description).trim().to_owned()
    };
    let mut out = format!("Build the deliverable \"{name}\" of this card, alone, in your clone.\n\n## The card\n\n");
    let _ = writeln!(out, "{}\n\n{}", c.title, body(&c.id, &c.description));
    if let Some(brief) = &c.brief {
        let _ = write!(out, "\n## The approved brief\n\n{}\n", brief.trim());
    }
    out.push_str("\n## The plan\n\nIts deliverables, in order; yours is marked.\n");
    for d in c.plan.iter().flat_map(|p| &p.deliverables) {
        let mark = if d.name == name { " (yours)" } else { "" };
        let _ = write!(out, "\n### {}{mark}\n\n", d.name);
        out.extend(d.tasks.iter().map(|t| format!("- {t}\n")));
    }
    let standing = |id: &CardId, heading: &str| {
        let notes = boards.get(id.as_str()).map(|(_, w)| notes_before(w, made)).unwrap_or_default();
        mork_core::agents::prompt::standing_decisions(&notes, heading)
    };
    out.push_str(&standing(&c.id, "## Decisions recorded before its build"));
    for k in &c.carries {
        let _ =
            write!(out, "\n## A card this run carried\n\n{}: {}\n\n{}\n", k.id, k.title, body(&k.id, &k.description));
        if !k.acceptance.is_empty() {
            out.push_str("\nAcceptance:\n");
            out.extend(k.acceptance.iter().map(|line| format!("- {line}\n")));
        }
        out.push_str(&standing(&k.id, "Its decisions recorded before the build, newest first:"));
    }
    out
}

#[cfg(test)]
mod tests {
    use mork_types::action::{Action, ActionStatus, ActionWhat, BoardEdit};
    use serde_json::{Value, json};

    use super::{Boards, kept, notes_before, of_file, request, run_of, start_commit};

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

    // A note written on `file`, made for `card`: over the file's whole `text` when given, else with none kept.
    fn note(file: &str, card: Option<&str>, words: &str, text: &str) -> ActionWhat {
        written(file, card, &format!("Decision: {words}"), text)
    }

    fn written(file: &str, card: Option<&str>, note: &str, text: &str) -> ActionWhat {
        ActionWhat::ChangeBoardCard {
            project: "fac".into(),
            file: file.into(),
            edit: BoardEdit::Note { who: "fac-1/foreman".into(), text: note.into() },
            before: String::new(),
            after: String::new(),
            text: text.into(),
            dest: String::new(),
            card: card.map(Into::into),
            lands: None,
        }
    }

    // A board file's text holding `decisions`, the last given newest.
    fn file(id: &str, decisions: &[&str]) -> String {
        let (_, mut text) = mork_core::board::new_card(id, "Filter", "Filter the page.", "2026-11-21 10:00").unwrap();
        for d in decisions {
            let line = format!("fac-1/foreman 01.12: Decision: {d}");
            text = mork_core::board::add_note(&text, &line, "2026-11-21 10:00").unwrap();
        }
        text
    }

    fn card() -> mork_types::card::Card {
        let mut c = mork_types::card::Card::new("fac-1".into(), "fac", "Filter", mork_types::card::Mode::Full, 1, 0);
        c.plan = Some(mork_types::plan::Plan::whole_card(vec!["Add it".into()], 0));
        c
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
        let heads = [("h1", 10), ("h2", 20), ("h3", 30), ("h4", 32), ("h5", 34), ("h6", 36)];
        let mut actions: Vec<Action> = heads
            .iter()
            .map(|(h, at)| {
                let mut a = done(&take(h, &format!("job-{}", &h[1..])), *at);
                a.result = Some(json!({"head": h, "fork": "f", "changed": [], "lines": 0, "rewrites_pushed": false,
                                       "base_tip": "t"}));
                a
            })
            .collect();
        // The card turned h4 down for rewriting pushed commits, h5's take was withdrawn with its submission, and h6's
        // was marked done by hand, its result no head taken.
        actions[3].result.as_mut().unwrap()["rewrites_pushed"] = json!(true);
        actions[4].withdrawn = true;
        actions[5].result = Some(json!({"by_hand": true}));
        let takes = kept(&actions, &run.withdrawn);
        assert_eq!(takes, [(10, "h1".to_owned())]);
        assert_eq!(start_commit(&run.base_at, 40, &takes), "h1");
    }

    #[test]
    fn a_replays_request_holds_the_decisions_each_cards_own_file_held_before_the_build() {
        // The run card's file is named without its id.
        let own = "tasks/filter.md";
        let carried = "completed/FAC-2 - Other.md";
        let writes = vec![
            done(&note(own, Some("fac-1"), "Filter per project.", &file("FAC-1", &["Filter per project."])), 10),
            // A carried card's decision, its write made for the run's card.
            done(&note(carried, Some("fac-1"), "Keep the old URL.", &file("FAC-2", &["Keep the old URL."])), 15),
            // A standalone decision, made for no card, retried with its text cleared.
            done(&note(own, None, "Show the filter in the URL.", ""), 20),
            // Made after the build began.
            done(&note(own, None, "Drop the filter.", ""), 60),
        ];
        assert_eq!(of_file(writes.clone(), own).len(), 3, "the carried card's write is its own file's");
        let boards: Boards = [("fac-1", own), ("fac-2", carried)]
            .iter()
            .map(|(id, f)| (id.to_string(), (f.to_string(), of_file(writes.clone(), f))))
            .collect();
        let mut c = card();
        let k = mork_types::card::Carried { id: "fac-2".into(), title: "Other".into(), ..Default::default() };
        c.carries.push(k);
        let asked = request(&c, mork_types::card::WHOLE_CARD, &boards, 50);
        let (own_part, carried_part) = asked.split_once("## A card this run carried").unwrap();
        for words in ["## Decisions recorded before its build", "Filter per project.", "Show the filter in the URL."] {
            assert!(own_part.contains(words), "{words}: {asked}");
        }
        assert!(carried_part.contains("fac-2: Other") && carried_part.contains("Keep the old URL."), "{asked}");
        assert!(!own_part.contains("Keep the old URL.") && !asked.contains("Drop the filter."), "{asked}");
    }

    #[test]
    fn a_held_note_that_lands_after_a_later_snapshot_keeps_its_decision() {
        let f = "tasks/filter.md";
        let mut held = done(&note(f, None, "Show the filter in the URL.", ""), 10);
        held.done_ms = Some(30);
        let mut snapshot = done(&note(f, Some("fac-1"), "Per project.", &file("FAC-1", &["Per project."])), 20);
        snapshot.done_ms = Some(25);
        let notes = notes_before(&[held, snapshot], 50);
        assert_eq!(mork_types::decisions::standing(&notes).len(), 2, "{notes:?}");
    }

    #[test]
    fn a_decision_withdrawn_before_the_build_reaches_no_request_through_its_description() {
        let f = "tasks/filter.md";
        let decided = done(&note(f, Some("fac-1"), "Filter per project.", ""), 10);
        let withdrawn = mork_types::decisions::withdrawal(1, "Filter per project.");
        let writes = vec![decided.clone(), done(&written(f, Some("fac-1"), &withdrawn, ""), 20)];
        let mut c = card();
        let notes = [&writes[1], &decided].map(|a| mork_core::board::writes::note_of(a).unwrap());
        c.description = format!("{}\n{}\n\nFilter the page.", notes[0], notes[1]);
        let boards: Boards = [("fac-1".to_owned(), (f.to_owned(), writes))].into_iter().collect();
        let asked = request(&c, mork_types::card::WHOLE_CARD, &boards, 50);
        assert!(asked.contains("Filter the page.") && !asked.contains("Filter per project"), "{asked}");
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

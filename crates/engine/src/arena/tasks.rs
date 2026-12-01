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
pub fn task(store: &Store, home: &Home, card: &CardId, deliverable: u64) -> Result<Replay, String> {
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
    let all = store.board_writes(Some(&c.project)).map_err(|e| e.to_string())?;
    let ids = std::iter::once(&c.id).chain(c.carries.iter().map(|k| &k.id));
    let boards: Boards = ids.map(|id| (id.clone(), writes_of(&all, id))).collect();
    Ok(Replay { request: request(c, &task.name, &boards, made), task })
}

// The tasks whose start commit the project's mirror still holds, each with when its first build turn was made; none
// when it can't be read.
fn held(home: &Home, project: &str, all: Vec<(Task, i64)>) -> Vec<(Task, i64)> {
    let starts: Vec<&str> = all.iter().map(|(t, _)| t.start.as_str()).collect();
    let present = mirror::ensure(home, project).and_then(|m| mirror::present(home, &m, &starts)).unwrap_or_default();
    all.into_iter().filter(|(t, _)| present.contains(&t.start)).collect()
}

// A card's recorded board writes, whatever card each was made for: each whose whole text is a board file with its
// id, and each with no text into a path one of those went into, as a close moved it or not.
fn writes_of(all: &[Action], id: &CardId) -> Vec<Action> {
    let whole = mork_core::board::writes::whole_text;
    let theirs: Vec<bool> = all.iter().map(|a| whole(a).is_some_and(|t| names(t, id))).collect();
    let mut paths = BTreeSet::new();
    for a in all.iter().zip(&theirs).filter_map(|(a, t)| t.then_some(a)) {
        let ActionWhat::ChangeBoardCard { file, dest, .. } = &a.what else { continue };
        paths.extend([file, dest].into_iter().filter(|p| !p.is_empty()).map(String::as_str));
    }
    let into =
        |a: &Action| matches!(&a.what, ActionWhat::ChangeBoardCard { file, .. } if paths.contains(file.as_str()));
    all.iter().zip(theirs).filter(|(a, t)| *t || (whole(a).is_none() && into(a))).map(|(a, _)| a.clone()).collect()
}

// Whether a board file's text has this card's front-matter id, case aside: the text searched for the id before it is
// read, as most writes are other cards'.
fn names(text: &str, id: &CardId) -> bool {
    let id = id.as_str().as_bytes();
    let near = !id.is_empty() && text.as_bytes().windows(id.len()).any(|w| w.eq_ignore_ascii_case(id));
    near && mork_core::board::parse(text).is_ok_and(|f| f.id.as_bytes().eq_ignore_ascii_case(id))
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

// The run's done takes whose heads the card kept, each with when it landed, as a board write counts: as the card reads
// one, its result a head taken that rewrites nothing pushed, and none the card withdrew or retired.
fn kept(actions: &[Action], withdrawn: &BTreeSet<(String, String)>) -> Vec<(i64, String)> {
    let done = actions.iter().filter(|a| a.status == ActionStatus::Done && !a.withdrawn);
    let taken = |a: &Action| {
        let t = a.result.as_ref().and_then(|r| serde_json::from_value::<mork_types::work::Taken>(r.clone()).ok());
        t.is_some_and(|t| !t.rewrites_pushed)
    };
    done.filter(|a| taken(a))
        .filter_map(|a| match &a.what {
            ActionWhat::Take { head, job, .. } if !withdrawn.contains(&(job.to_string(), head.0.clone())) => {
                Some((a.landed_ms(), head.0.clone()))
            }
            _ => None,
        })
        .collect()
}

// Each card's recorded board writes, by its id.
type Boards = BTreeMap<CardId, Vec<Action>>;

// A card as its board file stood when the build began: its title, its description under the dated notes, its
// acceptance and its notes, newest first.
struct AsBuilt {
    title: String,
    description: String,
    acceptance: Vec<String>,
    notes: Vec<String>,
}

impl AsBuilt {
    // As its writes left its file before `made`; else, with no whole text landed by then, as the run saved it, its
    // notes those landed before then.
    fn of(writes: &[Action], made: i64, title: &str, description: &str, acceptance: &[String]) -> Self {
        use mork_core::board::writes::{landed_before, left_before, note_of, without_notes};
        if let Some(f) = left_before(writes, made) {
            return Self { title: f.title, description: f.body, acceptance: f.acceptance, notes: f.notes };
        }
        Self {
            title: title.to_owned(),
            description: without_notes(writes, description).trim().to_owned(),
            acceptance: acceptance.to_vec(),
            notes: landed_before(writes, made).into_iter().rev().filter_map(note_of).collect(),
        }
    }
}

fn deliverable<'a>(c: &'a Card, name: &str) -> Option<(u64, &'a mork_types::plan::Deliverable)> {
    let all = &c.plan.as_ref()?.deliverables;
    let i = all.iter().position(|d| d.name == name)?;
    Some((u64::try_from(i).ok()? + 1, &all[i]))
}

// The shared brief can describe the whole card. Later standalone plans can give away the selected build.
fn request(c: &Card, name: &str, boards: &Boards, made: i64) -> String {
    let built = |id: &CardId, title: &str, description: &str, acceptance: &[String]| {
        AsBuilt::of(boards.get(id).map_or(&[][..], Vec::as_slice), made, title, description, acceptance)
    };
    let own = built(&c.id, &c.title, &c.description, &c.acceptance);
    let mut out = format!("Build the deliverable \"{name}\" of this card, alone, in your clone.\n\n## The card\n\n");
    let _ = writeln!(out, "{}\n\n{}", own.title, own.description);
    mork_core::agents::prompt::accepts(&own.acceptance, &mut out);
    if let Some(brief) = &c.brief {
        let _ = writeln!(out, "\n## The shared brief\n\n{brief}");
    }
    out.push_str("\n## Deliverable plans\n");
    for d in c.plan.iter().flat_map(|p| &p.deliverables) {
        let selected = d.name == name;
        let mark = if selected { " (yours)" } else { "" };
        let _ = write!(out, "\n### {}{mark}\n\n", d.name);
        if let Some(plan) = &d.approved {
            let _ = writeln!(out, "{}", plan.text);
        } else {
            out.extend(d.tasks.iter().map(|t| format!("- {t}\n")));
        }
        if selected {
            break;
        }
    }
    let standing = mork_core::agents::prompt::standing_decisions;
    out.push_str(&standing(&own.notes, "## Decisions recorded before its build"));
    for k in &c.carries {
        let b = built(&k.id, &k.title, &k.description, &k.acceptance);
        let _ = write!(out, "\n## A card this run carried\n\n{}: {}\n\n{}\n", k.id, b.title, b.description);
        mork_core::agents::prompt::accepts(&b.acceptance, &mut out);
        out.push_str(&standing(&b.notes, "Its decisions recorded before the build, newest first:"));
    }
    out
}

#[cfg(test)]
mod tests {
    use mork_types::action::{Action, ActionStatus, ActionWhat, BoardEdit};
    use serde_json::{Value, json};

    use super::{Boards, kept, request, run_of, start_commit, writes_of};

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
        edit(file, card, BoardEdit::Note { who: "fac-1/foreman".into(), text: note.into() }, text)
    }

    fn edit(file: &str, card: Option<&str>, edit: BoardEdit, text: &str) -> ActionWhat {
        ActionWhat::ChangeBoardCard {
            project: "fac".into(),
            file: file.into(),
            edit,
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
        titled(id, "Filter", "Filter the page.", decisions)
    }

    fn titled(id: &str, title: &str, description: &str, decisions: &[&str]) -> String {
        let (_, mut text) = mork_core::board::new_card(id, title, description, "2026-11-21 10:00").unwrap();
        for d in decisions {
            let line = format!("fac-1/foreman 01.12: Decision: {d}");
            text = mork_core::board::add_note(&text, &line, "2026-11-21 10:00").unwrap();
        }
        text
    }

    fn boards(writes: &[Action], ids: &[&str]) -> Boards {
        ids.iter().map(|id| (mork_types::CardId::from(*id), writes_of(writes, &(*id).into()))).collect()
    }

    fn card() -> mork_types::card::Card {
        let mut c = mork_types::card::Card::new("fac-1".into(), "fac", "Filter", mork_types::card::Mode::Full, 1, 0);
        c.plan = Some(mork_types::plan::Plan::whole_card(vec!["Add it".into()], 0));
        c
    }

    fn planned_card(brief: &str, deliverables: Value) -> mork_types::card::Card {
        let mut c = card();
        c.brief = Some(brief.to_owned());
        c.plan = Some(serde_json::from_value(json!({"current": 1, "deliverables": deliverables})).unwrap());
        c
    }

    #[test]
    fn an_older_first_replay_keeps_the_whole_brief_and_only_its_own_task_list() {
        let brief = "    Filter the rows.\n    Export later uses the filtered rows.\n";
        let c = planned_card(
            brief,
            json!([
                {"name": "Filter", "tasks": ["Read the query.", "Select matching rows."], "current": 1},
                {"name": "Export", "tasks": ["Write the CSV."], "current": 0}
            ]),
        );
        let first = request(&c, "Filter", &Boards::new(), 50);
        assert!(first.contains(&format!("\n{brief}\n")), "{first}");
        assert!(first.contains("### Filter (yours)\n\n- Read the query.\n- Select matching rows."), "{first}");
        assert!(!first.contains("### Export") && !first.contains("Write the CSV."), "{first}");
    }

    #[test]
    fn serial_replays_keep_the_outline_and_approved_plans_through_the_selected_one() {
        let outline = "- Filter visible rows\n- Export matching rows";
        let row = |name: &str, text: &str| {
            json!({
                "name": name, "tasks": ["Builder progress"], "current": 0,
                "approved": {"text": text, "approval": {"by": "operator", "via": "approve", "at_ms": 1}}
            })
        };
        let filter = "Read the query.\nKeep matching rows.";
        let export = "Write the CSV.";
        let c = planned_card(outline, json!([row("Filter", filter), row("Export", export)]));
        let first = request(&c, "Filter", &Boards::new(), 50);
        let last = request(&c, "Export", &Boards::new(), 80);
        for replay in [&first, &last] {
            assert!(replay.contains(outline) && !replay.contains("Builder progress"), "{replay}");
        }
        assert!(first.contains(&format!("### Filter (yours)\n\n{filter}")), "{first}");
        assert!(!first.contains("### Export") && !first.contains(export), "{first}");
        let (before, selected) = last.split_once("### Export (yours)\n\n").unwrap();
        assert!(before.contains(&format!("### Filter\n\n{filter}")) && selected.starts_with(export), "{last}");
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
            done(
                &note(
                    carried,
                    Some("fac-1"),
                    "Keep the old URL.",
                    &titled("FAC-2", "Other", "Filter the page.", &["Keep the old URL."]),
                ),
                15,
            ),
            // A standalone decision, made for no card, retried with its text cleared.
            done(&note(own, None, "Show the filter in the URL.", ""), 20),
            // Made after the build began.
            done(&note(own, None, "Drop the filter.", ""), 60),
        ];
        assert_eq!(writes_of(&writes, &"fac-1".into()).len(), 3, "the carried card's write is its own file's");
        let mut c = card();
        let k = mork_types::card::Carried { id: "fac-2".into(), title: "Other".into(), ..Default::default() };
        c.carries.push(k);
        let asked = request(&c, mork_types::card::WHOLE_CARD, &boards(&writes, &["fac-1", "fac-2"]), 50);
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
        let notes = mork_core::board::writes::left_before(&[held, snapshot], 50).unwrap().notes;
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
        let boards: Boards = [("fac-1".into(), writes)].into_iter().collect();
        let asked = request(&c, mork_types::card::WHOLE_CARD, &boards, 50);
        assert!(asked.contains("Filter the page.") && !asked.contains("Filter per project"), "{asked}");
    }

    #[test]
    fn a_quoted_file_name_keeps_its_cards_decisions() {
        let f = "tasks/fac-1 - Say \"it\" twice.md";
        let writes = [
            done(&note(f, Some("fac-1"), "Per project.", &file("FAC-1", &["Per project."])), 10),
            done(&note(f, None, "Show it in the URL.", ""), 20),
        ];
        let asked = request(&card(), mork_types::card::WHOLE_CARD, &boards(&writes, &["fac-1"]), 50);
        assert!(asked.contains("Per project.") && asked.contains("Show it in the URL."), "{asked}");
    }

    #[test]
    fn a_card_no_longer_on_the_board_keeps_what_its_writes_left_before_the_build() {
        let f = "tasks/fac-1 - Filter.md";
        let close = BoardEdit::Close { done: true, who: "fac-1/foreman".into(), note: "landed".into() };
        let writes = [
            done(&note(f, Some("fac-1"), "Per project.", &file("FAC-1", &["Per project."])), 10),
            done(&note(f, None, "Show it in the URL.", ""), 20),
            // Closed and moved off the board's tasks once it landed, long after its build began.
            done(&edit(f, Some("fac-1"), close, ""), 90),
        ];
        let asked = request(&card(), mork_types::card::WHOLE_CARD, &boards(&writes, &["fac-1"]), 50);
        assert!(asked.contains("Per project.") && asked.contains("Show it in the URL."), "{asked}");
        assert!(!asked.contains("landed"), "{asked}");
    }

    #[test]
    fn two_files_of_one_name_in_two_folders_keep_their_own_cards_decisions() {
        let (open, dropped) = ("tasks/Filter.md", "archive/tasks/Filter.md");
        let writes = [
            done(&note(open, Some("fac-1"), "Per project.", &file("FAC-1", &["Per project."])), 10),
            done(&note(dropped, None, "Old page.", &file("FAC-2", &["Old page."])), 12),
            done(&note(open, None, "Show it in the URL.", ""), 20),
            done(&note(dropped, None, "Keep the old URL.", ""), 22),
        ];
        let asked = request(&card(), mork_types::card::WHOLE_CARD, &boards(&writes, &["fac-1"]), 50);
        assert!(asked.contains("Per project.") && asked.contains("Show it in the URL."), "{asked}");
        assert!(!asked.contains("Old page.") && !asked.contains("Keep the old URL."), "{asked}");
    }

    #[test]
    fn a_description_edited_before_the_build_is_the_one_its_request_holds() {
        let f = "tasks/filter.md";
        let edited = titled("FAC-1", "Filter by project", "Filter the list by project.", &["Per project."]);
        let criterion =
            mork_core::board::Fields { acceptance: Some("The filter persists.".into()), ..Default::default() };
        let fields = |f: mork_core::board::Fields| BoardEdit::Fields {
            title: f.title,
            status: f.status,
            priority: f.priority,
            labels: f.labels,
            parent: f.parent,
            acceptance: f.acceptance,
            description: f.description,
            note: None,
        };
        let writes = [
            done(&note(f, Some("fac-1"), "Per project.", &file("FAC-1", &["Per project."])), 10),
            // Edited during the brief, from the file as read, then a criterion added over the file as found.
            done(&edit(f, Some("fac-1"), fields(mork_core::board::Fields::default()), &edited), 20),
            done(&edit(f, None, fields(criterion), ""), 30),
            done(&note(f, None, "Show it in the URL.", ""), 40),
        ];
        let mut c = card();
        c.acceptance = vec!["The old criterion.".into()];
        let asked = request(&c, mork_types::card::WHOLE_CARD, &boards(&writes, &["fac-1"]), 50);
        for words in
            ["Filter by project\n", "Filter the list by project.", "- The filter persists.", "Show it in the URL."]
        {
            assert!(asked.contains(words), "{words}: {asked}");
        }
        assert!(!asked.contains("Filter the page.") && !asked.contains("The old criterion."), "{asked}");
    }

    #[test]
    fn a_take_that_lands_during_the_first_build_turn_is_no_start_commit() {
        let mut a = done(&take("h1", "job-1"), 10);
        a.done_ms = Some(60);
        a.result = Some(json!({"head": "h1", "fork": "f", "changed": [], "lines": 0, "rewrites_pushed": false,
                               "base_tip": "t"}));
        let takes = kept(&[a], &std::collections::BTreeSet::new());
        assert_eq!(start_commit("base", 50, &takes), "base");
        assert_eq!(start_commit("base", 61, &takes), "h1");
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

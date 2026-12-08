// why: missing fixture data or a refused setup command fails the test.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Sim, reply};
use mork_core::agents::turns;
use mork_core::views::search::{Found, Search};
use mork_types::action::ActionWhat;
use mork_types::card::Stage;
use mork_types::state::{Retiring, Sender};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";

fn seat(key: &str) -> Sender {
    Sender::Agent(key.into())
}

fn write(memory: &str, name: &str, description: &str, text: &str) -> Value {
    json!({"memory.write": {"memory": memory, "name": name, "description": description, "text": text}})
}

fn delete(name: &str) -> Value {
    json!({"memory.delete": {"memory": "web", "name": name}})
}

fn closing(s: &mut Sim, key: &str) {
    s.state.agents.get_mut(key).unwrap().retiring = Some(Retiring { asked: true, remove: true, resumed: false });
}

fn close(s: &mut Sim, id: &str) {
    s.operator(json!({"close": {"card": id, "why": "Finished"}})).unwrap();
    assert_eq!(s.stage(id), Stage::Closed);
}

fn names(s: &mut Sim, from: Sender, words: &str) -> Vec<String> {
    let result = s.cmd(from, json!({"memory.search": {"words": words}})).unwrap();
    let row = |f: &Value| f.as_str().unwrap().split_once(": ").unwrap().0.split_once('/').unwrap().1.to_owned();
    result["memory.search"]["files"].as_array().unwrap().iter().map(row).collect()
}

fn rows(s: &Sim, kind: &str, card: Option<&str>) -> Vec<Value> {
    s.journal.iter().filter(|(_, k, c, _)| k == kind && c.as_deref() == card).map(|(_, _, _, d)| d.clone()).collect()
}

#[test]
fn bm25_uses_whole_words_field_weights_and_rarity_within_scope() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    for (name, desc, body) in [
        ("door", "common", "one"),
        ("desc", "door", "common"),
        ("body", "plain", "door"),
        ("doorway", "common", "rare"),
    ] {
        s.operator(write("web", name, desc, body)).unwrap();
    }
    s.operator(write("ex", "hidden", "door", "rare")).unwrap();
    assert_eq!(names(&mut s, seat(BUILDER), "DOOR-door"), ["door", "desc", "body"]);
    s.operator(write("web", "rarely", "plain", "scarce")).unwrap();
    s.operator(write("web", "often", "plain", "common")).unwrap();
    assert_eq!(names(&mut s, seat(BUILDER), "scarce common")[0], "rarely");
    assert!(names(&mut s, Sender::Operator, "door").contains(&"hidden".to_owned()));
    s.config.projects.insert("ex-a".into(), s.config.projects["ex"].clone());
    for (memory, name) in [("ex-a", "alpha"), ("ex", "omega"), ("ex", "beta")] {
        s.operator(write(memory, name, "Equal", "weights")).unwrap();
    }
    assert_eq!(names(&mut s, Sender::Operator, "equal"), ["beta", "omega", "alpha"]);
}

#[test]
fn search_puts_duplicate_write_matches_ahead_of_body_hits() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let description = "Review prompt timing and proof comparisons";
    s.operator(write("web", "round-notes", description, &"unrelated ".repeat(100))).unwrap();
    s.operator(write("web", "prompt-timing", "Other", "proof")).unwrap();
    s.operator(write("ex", "hidden", "Prompt timing proof", "example")).unwrap();
    assert_eq!(names(&mut s, seat(BUILDER), "prompt timing proof"), ["round-notes", "prompt-timing"]);
    closing(&mut s, BUILDER);
    let err = s.cmd(seat(BUILDER), write("web", "prompt-proof", "Timing", "example")).unwrap_err();
    assert!(err.message.contains("round-notes") && err.message.contains(description), "{}", err.message);
}

#[test]
fn search_and_stats_answer_one_line_per_file_unless_full() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.operator(write("web", "door", "Door quirks", "body")).unwrap();
    let search = |s: &mut Sim, full| s.operator(json!({"memory.search": {"words": "door", "full": full}})).unwrap();
    assert_eq!(search(&mut s, false)["memory.search"]["files"], json!(["web/door: Door quirks"]));
    let whole = json!([{"memory": "web", "name": "door", "description": "Door quirks"}]);
    assert_eq!(search(&mut s, true)["memory.search"]["files"], whole);
    let stats = |s: &mut Sim, full| s.operator(json!({"memory.stats": {"memory": "web", "full": full}})).unwrap();
    let compact = stats(&mut s, false);
    assert_eq!(compact["memory.stats"]["memories"][0]["files"], json!(["door: Door quirks"]));
    assert_eq!(compact["memory.stats"]["memories"][0]["written"], json!(1));
    let file = &stats(&mut s, true)["memory.stats"]["memories"][0]["files"][0];
    assert_eq!((&file["name"], &file["reads"], &file["last_read_ms"]), (&json!("door"), &json!(0), &Value::Null));
}

#[test]
fn closing_permissions_and_journaled_changes_after_card_end() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let initial = write("web", "lesson", "First", "One");
    assert!(s.cmd(seat(BUILDER), initial.clone()).is_err());
    closing(&mut s, BUILDER);
    for memory in ["general", "ex"] {
        for cmd in [write(memory, "lesson", "First", "One"), json!({"memory.delete":{"memory":memory,"name":"lesson"}})]
        {
            let refusal = s.cmd(seat(BUILDER), cmd).unwrap_err();
            assert!(refusal.message.contains("only the `web` project memory"), "{}", refusal.message);
        }
    }
    s.state.agents.get_mut(BUILDER).unwrap().retiring.as_mut().unwrap().resumed = true;
    assert!(s.cmd(seat(BUILDER), initial.clone()).is_err());
    closing(&mut s, BUILDER);
    close(&mut s, CARD);
    let answer = s.cmd(seat(BUILDER), initial).unwrap();
    assert_eq!(answer["memory.write"], json!({"memory":"web","name":"lesson","rewrote":false}));
    let rewrite = write("web", "lesson", "Second", "Two");
    s.cmd(Sender::Orchestrator("web".into()), rewrite).unwrap();
    s.operator(delete("lesson")).unwrap();
    let first = json!({"description":"First","text":"One"});
    let second = json!({"description":"Second","text":"Two"});
    let create = &rows(&s, "memory.write", Some(CARD))[0];
    assert_eq!(create, &json!({"memory":"web","name":"lesson","by":BUILDER,"before":null,"after":first}));
    let change = &rows(&s, "memory.write", None)[0];
    assert_eq!((&change["before"], &change["after"], &change["by"]), (&first, &second, &json!("orchestrator:web")));
    let remove = &rows(&s, "memory.delete", None)[0];
    assert_eq!(
        remove,
        &json!({"memory":"web","name":"lesson","by":"operator","why":"deleted","before":second,"after":null})
    );
}

fn assert_held_history(s: &Sim) {
    let mut search = Search::new("withheld", Default::default(), &[]);
    search.offer(Found::Card(Box::new(s.card(CARD))));
    for (time, kind, c, data) in &s.journal {
        if c.as_deref() == Some(CARD) {
            assert!(!data.to_string().to_lowercase().contains("withheld"));
            search.offer(Found::Event { card: CARD.into(), time: *time, kind: kind.clone(), data: data.clone() });
        }
    }
    assert_eq!(search.answer()["history.search"]["hits"], json!([]));
    assert_eq!(rows(s, "memory.staged", Some(CARD)), [json!({"by":BUILDER,"op":"write"})]);
}

fn assert_builder_opening_index(s: &mut Sim) {
    // The build runs in the session that planned it (fac-964): a fresh one reads the index at its opening.
    s.operator(json!({"fresh": {"agent": BUILDER}})).unwrap();
    let opening = turns::plan(&s.state, &BUILDER.into(), s.ctx(), false).unwrap();
    assert!(!opening.resume);
    assert!(opening.prompt.contains(
        "general/shared: Visible description\nweb/alpha: Visible description\nweb/zulu: Visible description\n"
    ));
    assert!(!opening.prompt.contains("ex/elsewhere") && !opening.prompt.contains("withheld"));
}

fn assert_reviewer_opening(s: &Sim, reviewer: &str) {
    let prompt = turns::plan(&s.state, &reviewer.into(), s.ctx(), false).unwrap().prompt;
    assert!(prompt.contains("# The reviewer\n") && prompt.contains("## Under review\n"));
    assert!(prompt.contains("## Verification and the merge queue\n") && prompt.contains("Review tests"));
    assert!(prompt.contains("mork ctl memory.search") && prompt.contains("mork ctl <command> --help"));
    for absent in ["## A card's life\n", "general/shared:", "web/alpha:", "ex/elsewhere", "withheld"] {
        assert!(!prompt.contains(absent), "unexpected {absent:?} in reviewer opening");
    }
}

#[test]
fn review_openings_use_memory_search_and_exclude_held_lessons_until_landing() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    for (memory, name) in [("general", "shared"), ("web", "zulu"), ("web", "alpha"), ("ex", "elsewhere")] {
        s.operator(write(memory, name, "Visible description", "Body")).unwrap();
    }
    closing(&mut s, BUILDER);
    let edit = write("web", "withheld", "Withheld detail", "Withheld body");
    assert_eq!(s.cmd(seat(BUILDER), edit).unwrap()["memory.write"]["staged"], true);
    // The seat that staged the lesson builds on; only its staged edit waits for the landing.
    s.state.agents.get_mut(BUILDER).unwrap().retiring = None;
    assert_builder_opening_index(&mut s);
    s.built(CARD, "head", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.suite(CARD, 0);
    s.round_asked(CARD);
    let review = s.review_card(CARD);
    let foreman = format!("{review}/foreman");
    let reviewer = format!("{review}/reviewer-1");
    let prompt = turns::plan(&s.state, &foreman.as_str().into(), s.ctx(), false).unwrap().prompt;
    assert!(prompt.contains("# The foreman\n") && prompt.contains("## The card is the memory\n"));
    assert!(prompt.contains("## Under review\n") && prompt.contains("mork ctl memory.search"));
    assert!(!prompt.contains("## A card's life\n") && !prompt.contains("general/shared:"));
    s.turn_sending(
        &foreman,
        &[json!({"spawn": {"card":review,"role":"reviewer","topic":"tests","task":"Review tests", "difficulty": "correctness=3.5"}})],
        reply("working", "Review"),
    );
    assert_reviewer_opening(&s, &reviewer);
    assert_eq!(names(&mut s, seat(&reviewer), "Visible description"), ["shared", "alpha", "zulu"]);
    assert!(names(&mut s, seat(&reviewer), "withheld").is_empty());
    assert!(s.cmd(seat(&reviewer), json!({"memory.read":{"memory":"web","name":"withheld"}})).is_err());
    for cmd in [json!({"memory.stats":{"memory":"web"}}), json!({"card.show":{"card":CARD}})] {
        assert!(!s.cmd(seat(&reviewer), cmd).unwrap().to_string().contains("withheld"));
    }
    assert_held_history(&s);
    s.turn(&reviewer, reply("review-pass", "Passed"));
    s.round_ends(CARD, &[], &[]);
    let moved = s.action_of(|w| matches!(w, ActionWhat::MoveBase { card, .. } if card.as_str() == CARD));
    s.returned(&moved.id, Ok(json!({})));
    assert_eq!(s.stage(CARD), Stage::Done);
    assert_eq!(s.state.memory_files["web/withheld"].text, "Withheld body");
    assert!(s.card(CARD).staged_memory.is_empty());
}

#[test]
fn linked_reviewer_stages_on_subject_even_after_review_card_closes() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "head", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let rc = s.review_card(CARD);
    let reviewer = format!("{rc}/reviewer-1");
    s.turn_sending(
        &format!("{rc}/foreman"),
        &[json!({"spawn": {"card":rc,"role":"reviewer","topic":"tests","task":"Review tests", "difficulty": "correctness=3.5"}})],
        reply("working", "Review"),
    );
    closing(&mut s, &reviewer);
    s.cmd(seat(&reviewer), write("web", "one", "First", "Earlier")).unwrap();
    close(&mut s, &rc);
    s.cmd(seat(&reviewer), write("web", "two", "Second", "Later")).unwrap();
    assert!(s.state.memory_files.is_empty());
    assert!(s.card(&rc).staged_memory.is_empty());
    assert_eq!(s.card(CARD).staged_memory.len(), 2);
    close(&mut s, CARD);
    assert_eq!(rows(&s, "memory.write", Some(&rc)).len(), 2);
    assert_eq!(s.state.memory_files["web/two"].writer, reviewer);
}

#[test]
fn held_create_rewrite_delete_share_validation_diffs_and_counts() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    closing(&mut s, BUILDER);
    let name = "pending";
    s.cmd(seat(BUILDER), write("web", name, "First", "One")).unwrap();
    assert_eq!(s.cmd(seat(BUILDER), write("web", name, "Next", "Two")).unwrap()["memory.write"]["rewrote"], true);
    assert_eq!(s.cmd(seat(BUILDER), delete(name)).unwrap()["memory.delete"]["staged"], true);
    assert!(s.cmd(seat(BUILDER), delete(name)).is_err());
    close(&mut s, CARD);
    assert!(!s.state.memory_files.contains_key("web/pending"));
    let writes = rows(&s, "memory.write", Some(CARD));
    let deletes = rows(&s, "memory.delete", Some(CARD));
    assert_eq!(writes[0]["before"], Value::Null);
    assert_eq!(writes[0]["after"], json!({"description":"First","text":"One"}));
    assert_eq!(writes[1]["before"], writes[0]["after"]);
    assert_eq!(writes[1]["after"], json!({"description":"Next","text":"Two"}));
    assert_eq!(deletes[0]["before"], writes[1]["after"]);
    assert_eq!(deletes[0].get("after"), Some(&Value::Null));
    let tally = &s.state.memory_tallies["web"];
    assert_eq!((tally.written, tally.deleted), (2, 1));
}

#[test]
fn conflicts_survive_deletion_and_ignore_stale_edits_in_validation() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    closing(&mut s, BUILDER);
    s.operator(write("web", "old", "First", "One")).unwrap();
    s.cmd(seat(BUILDER), delete("old")).unwrap();
    s.operator(write("web", "old", "New", "Two")).unwrap();
    s.cmd(seat(BUILDER), delete("old")).unwrap();
    s.cmd(seat(BUILDER), write("web", "absent", "Held", "Later")).unwrap();
    s.operator(write("web", "absent", "External", "Interim")).unwrap();
    s.operator(delete("absent")).unwrap();
    close(&mut s, CARD);
    let skips = rows(&s, "memory.skipped", Some(CARD));
    assert_eq!(skips.len(), 2);
    assert_eq!(skips[0]["name"], "old");
    assert_eq!(skips[1]["after"], json!({"description":"Held","text":"Later"}));
    assert_eq!(rows(&s, "memory.delete", Some(CARD))[0]["before"]["text"], "Two");
    assert!(s.state.memory_files.is_empty());
}

#[test]
fn first_cards_commit_marks_the_other_cards_pending_edit() {
    let mut s = Sim::new();
    for card in [CARD, "web-2"] {
        s.through_brief(card, "web");
        let key = format!("{card}/builder");
        closing(&mut s, &key);
        s.cmd(seat(&key), write("web", "shared", "From card", card)).unwrap();
    }
    close(&mut s, CARD);
    close(&mut s, "web-2");
    assert_eq!(s.state.memory_files["web/shared"].text, CARD);
    assert_eq!(rows(&s, "memory.skipped", Some("web-2"))[0]["after"]["text"], "web-2");
}

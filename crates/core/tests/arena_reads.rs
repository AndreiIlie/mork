// fac-836: the Arena's reads in memory: the suggestion's flips over fixture tables, a match blind until both sides'
// results are in and its pairs, cost and time hidden until the verdict, and the count waiting for one.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

mod common;

use common::Sim;
use mork_core::arena::{Step, suggest, view};
use mork_core::decide::Event;
use mork_types::arena::{
    Checks, End, Match, Pair, Score, Side, SideName, Standing, Status, Submission, Suite, Task, Vote,
};
use mork_types::choice::{Rating, Scores, Topic};
use mork_types::usage::{Held, Stance};
use serde_json::{Value, json};

// Codex rows cost 0.21 points a dollar, agy Gemini's 0.11; under the harness's burn stance every factor is 0.2.
// Demand slides from 2500 at 2.0 to 475 at 2.9 and holds at 250 from step 3, so every flip sits in step 2.
const C: &str = "codex gpt-6.2-sol low";
const D: &str = "agy gemini-4-neon high";
const E: &str = "codex gpt-6.2-sol high";

fn pair(words: &str) -> Pair {
    Pair::parse(words).unwrap()
}

fn row(seat: &str, words: &str, elo: f64, price: f64) -> Value {
    let p = pair(words);
    json!({"seat": seat, "cli": p.cli.as_str(), "model": p.model, "effort": p.effort.as_str(), "elo": elo, "price": price})
}

// UI: the engine picks C up to 2.5 and D from 2.6; E beats C only where D beats E, so it is never picked while D's
// pool is open. Text: C up to 2.5 and E from 2.6, fifty Elo apart.
fn table() -> Scores {
    let rows = [
        row("builder.ui", C, 1000.0, 1.0),
        row("builder.ui", D, 1100.0, 10.0),
        row("builder.ui", E, 1040.0, 3.0),
        row("builder.text", C, 1000.0, 1.0),
        row("builder.text", E, 1050.0, 3.0),
    ];
    let t = json!({"demand": {"default": [2500, 2500, 250, 250, 250]},
                   "fixed": {"pulse": 2.5, "deep-sweep": 3.5, "dream": 2.5, "pr-review": 3.0}, "scores": rows});
    Scores::parse(&t.to_string()).unwrap()
}

fn sim() -> Sim {
    let mut s = Sim::new();
    s.config.pool_prices.insert("agy gemini".into(), 200);
    s.scores = table();
    s
}

// The table with these pairs' own rows at their shipped Elo and price, each with its matches.
fn matched(s: &mut Sim, own: &[(&str, Topic, u32)]) {
    let rows: Vec<Score> = own
        .iter()
        .map(|(words, topic, matches)| {
            let key = pair(words).key(*topic);
            let r = table().row(&key).copied().unwrap();
            Score::of(&key, Standing { elo: r.elo, price: r.price, matches: *matches })
        })
        .collect();
    s.scores = table().overlay(&rows);
}

fn task(card: &str, topic: Topic, tenths: u8, landed_ms: i64) -> Task {
    Task {
        project: "web".into(),
        card: card.into(),
        title: format!("{card}'s title"),
        deliverable: 1,
        name: "The deliverable".into(),
        topic,
        rating: Rating::of_tenths(tenths).unwrap(),
        start: "start1".into(),
        landed_ms,
        tasks: vec!["Its task".into()],
    }
}

// A match of `t` already in the state, on `a` and `b`.
fn replayed(s: &mut Sim, n: u64, t: &Task, (a, b): (&str, &str), cancelled: bool) {
    let id = Match::id_of(n);
    let m = Match {
        id: id.clone(),
        task: t.clone(),
        started_ms: 1,
        a: Side::new(pair(a), Standing { elo: 1000.0, price: 1.0, matches: 0 }),
        b: Side::new(pair(b), Standing { elo: 1000.0, price: 1.0, matches: 0 }),
        judges: Vec::new(),
        verdict: None,
        cancelled_ms: cancelled.then_some(2),
    };
    s.state.matches.insert(id, m);
}

fn suggested(s: &Sim, tasks: &[Task]) -> Option<(String, [Pair; 2])> {
    suggest::suggest(&s.state, s.ctx(), tasks).map(|g| (g.task.card.to_string(), g.pairs))
}

fn both(x: &str, y: &str) -> [Pair; 2] {
    [pair(x), pair(y)]
}

#[test]
fn only_two_pairs_the_engine_picks_within_one_step_are_suggested_on_its_newest_unreplayed_task() {
    let mut s = sim();
    // Step 3's task sits where nothing flips, backend has no rows, and UI's E never reaches a pick.
    let tasks = [
        task("web-1", Topic::Ui, 25, 10),
        task("web-2", Topic::Ui, 23, 20),
        task("web-3", Topic::Ui, 35, 30),
        task("web-4", Topic::Backend, 25, 40),
    ];
    assert_eq!(suggested(&s, &tasks), Some(("web-2".into(), both(C, D))));
    replayed(&mut s, 1, &tasks[1], (D, C), true);
    assert_eq!(suggested(&s, &tasks), Some(("web-2".into(), both(C, D))), "a cancelled match replays nothing");
    replayed(&mut s, 2, &tasks[1], (D, C), false);
    assert_eq!(suggested(&s, &tasks), Some(("web-1".into(), both(C, D))));
    replayed(&mut s, 3, &tasks[0], (C, D), false);
    assert_eq!(suggested(&s, &tasks), None);
    assert_eq!(suggested(&s, &[]), None);
}

#[test]
fn a_closed_pool_leaves_its_pairs_out_and_the_engines_next_pick_flips_instead() {
    let mut s = sim();
    let held = Held { pool: "agy gemini".into(), stance: Stance::Skip, until_ms: None };
    s.state.stances.insert("agy gemini".into(), held);
    let tasks = [task("web-1", Topic::Ui, 27, 10)];
    assert_eq!(suggested(&s, &tasks), Some(("web-1".into(), both(C, E))));
}

#[test]
fn the_fewest_matches_rank_first_then_the_closest_elo() {
    let mut s = sim();
    let tasks = [task("web-1", Topic::Ui, 25, 10), task("web-2", Topic::Text, 25, 5)];
    // No matches anywhere: text's fifty Elo apart beat UI's hundred, though UI comes first.
    assert_eq!(suggested(&s, &tasks), Some(("web-2".into(), both(C, E))));
    matched(&mut s, &[(C, Topic::Text, 1), (E, Topic::Text, 4)]);
    assert_eq!(suggested(&s, &tasks), Some(("web-1".into(), both(C, D))));
    // UI's rows hold more matches between them, but its less-matched row has none.
    matched(&mut s, &[(C, Topic::Text, 1), (E, Topic::Text, 1), (C, Topic::Ui, 5), (D, Topic::Ui, 0)]);
    assert_eq!(suggested(&s, &tasks), Some(("web-1".into(), both(C, D))));
}

// ---- A match as the reads show it.

fn start(s: &mut Sim) {
    let t = task("web-1", Topic::Ui, 25, 10);
    let step = Step::Start { task: t, a: pair(C), b: pair(D), request: "Build it.".into() };
    s.apply(Event::Arena(Box::new(step))).answer.unwrap().unwrap();
}

fn submit(s: &mut Sim, side: SideName, head: Option<&str>) {
    let submission = Submission {
        end: End::Built,
        head: head.map(str::to_owned),
        files: 2,
        added: 30,
        removed: 4,
        cost_micros: 1_060_000,
        cost_unknown: true,
        ms: 60_000,
    };
    s.apply(Event::Arena(Box::new(Step::Submitted { id: "match-1".into(), side, submission })));
}

fn results(s: &mut Sim, side: SideName) {
    let checks = Checks::Ran { passed: true, findings: Vec::new() };
    s.apply(Event::Arena(Box::new(Step::Checked { id: "match-1".into(), side, checks })));
    let suite = Suite::Ran { passed: false, failures: vec!["a.rs · it_works".into()], tail: Vec::new(), tests: None };
    s.apply(Event::Arena(Box::new(Step::Tested { id: "match-1".into(), side, suite })));
}

fn shown(s: &Sim) -> Value {
    serde_json::to_value(view::detail(&s.state, "match-1").unwrap()).unwrap()
}

// Nothing a read carries names a side's pair, its cost or its time.
fn blind(v: &Value) {
    let text = v.to_string();
    for word in ["gpt-6.2-sol", "gemini-4-neon", "cost", "\"ms\"", "waiting", "cut"] {
        assert!(!text.contains(word), "{word} in {text}");
    }
}

#[test]
fn a_matchs_sides_show_once_both_results_are_in_and_who_each_was_only_after_the_verdict() {
    let mut s = sim();
    start(&mut s);
    submit(&mut s, SideName::B, Some("headB"));
    results(&mut s, SideName::B);
    let v = shown(&s);
    assert_eq!(
        (v["status"].clone(), v["submitted"].clone(), v["a"].clone(), v["b"].clone()),
        (json!("building"), json!(1), Value::Null, Value::Null)
    );
    blind(&v);
    submit(&mut s, SideName::A, None);
    assert_eq!(s.state.matches["match-1"].status(), Status::ToJudge);
    assert_eq!(view::to_judge(&s.state), 1);
    let v = shown(&s);
    assert_eq!((v["a"]["committed"].clone(), v["a"]["checks"].clone()), (json!(false), Value::Null));
    assert_eq!(
        (v["b"]["committed"].clone(), v["b"]["suite"]["failures"][0].clone()),
        (json!(true), json!("a.rs · it_works"))
    );
    assert_eq!((v["b"]["files"].clone(), v["b"]["revealed"].clone()), (json!(2), Value::Null));
    blind(&v);
    let row = &serde_json::to_value(view::overview(&s.state, s.ctx(), Vec::new())).unwrap()["matches"][0];
    assert_eq!((row["status"].clone(), row["verdict"].clone()), (json!("to-judge"), Value::Null));
    blind(row);

    s.operator(json!({"arena.verdict": {"match": "match-1", "verdict": "b"}})).unwrap();
    assert_eq!(view::to_judge(&s.state), 0);
    let v = shown(&s);
    assert_eq!(v["verdict"]["vote"], json!(Vote::B.as_str()));
    let b = &v["b"]["revealed"];
    assert_eq!(
        (b["pair"]["model"].clone(), b["cost_micros"].clone(), b["cost_unknown"].clone(), b["ms"].clone()),
        (json!("gemini-4-neon"), json!(1_060_000), json!(true), json!(60_000))
    );
    assert_eq!((b["moved"]["after"]["matches"].clone(), b["moved"]["blended"].clone()), (json!(1), json!(false)));
    assert_eq!(v["a"]["revealed"]["pair"]["model"], json!("gpt-6.2-sol"));
}

#[test]
fn a_cancel_keeps_results_shown_and_its_pairs_hidden_for_good() {
    let mut s = sim();
    start(&mut s);
    submit(&mut s, SideName::A, Some("headA"));
    s.operator(json!({"arena.cancel": {"match": "match-1"}})).unwrap();
    let v = shown(&s);
    assert_eq!((v["status"].clone(), v["a"].clone()), (json!("cancelled"), Value::Null));
    assert!(view::diffed(&s.state, "match-1", "a").unwrap_err().contains("once both sides'"));

    let mut s = sim();
    start(&mut s);
    for side in SideName::BOTH {
        submit(&mut s, side, Some("head"));
        results(&mut s, side);
    }
    s.operator(json!({"arena.cancel": {"match": "match-1"}})).unwrap();
    let v = shown(&s);
    assert_eq!((v["a"]["end"].clone(), v["b"]["added"].clone()), (json!("built"), json!(30)));
    blind(&v);
    assert_eq!(view::diffed(&s.state, "match-1", "b").unwrap().head.as_deref(), Some("refs/arena/match-1/b"));
}

#[test]
fn a_diff_is_refused_until_both_results_are_in_and_empty_for_a_side_that_committed_nothing() {
    let mut s = sim();
    start(&mut s);
    submit(&mut s, SideName::A, Some("headA"));
    results(&mut s, SideName::A);
    assert!(view::diffed(&s.state, "match-1", "a").unwrap_err().contains("once both sides'"));
    submit(&mut s, SideName::B, None);
    let a = view::diffed(&s.state, "match-1", "a").unwrap();
    assert_eq!(
        (a.project.as_str(), a.start.as_str(), a.head.as_deref()),
        ("web", "start1", Some("refs/arena/match-1/a"))
    );
    assert_eq!(view::diffed(&s.state, "match-1", "b").unwrap().head, None);
    assert!(view::diffed(&s.state, "match-1", "c").unwrap_err().contains("isn't a side"));
    assert!(view::diffed(&s.state, "match-9", "a").unwrap_err().contains("no match"));
}

#[test]
fn the_overview_lists_matches_newest_first_and_each_topics_scores_highest_elo_first() {
    let mut s = sim();
    matched(&mut s, &[(D, Topic::Ui, 3)]);
    let t = task("web-1", Topic::Ui, 35, 10);
    for n in [2, 10, 1] {
        replayed(&mut s, n, &t, (C, E), false);
    }
    let v = serde_json::to_value(view::overview(&s.state, s.ctx(), vec![t])).unwrap();
    let ids: Vec<&str> = v["matches"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["match-10", "match-2", "match-1"]);
    assert_eq!(v["suggestion"], Value::Null, "nothing flips at step 3");
    let ui = &v["scores"][0];
    assert_eq!((ui["topic"].clone(), ui["rows"].as_array().unwrap().len()), (json!("ui"), 3));
    let top = &ui["rows"][0];
    assert_eq!((top["pair"]["model"].clone(), top["vendor"].clone()), (json!("gemini-4-neon"), json!("google")));
    assert_eq!(
        (top["elo"].clone(), top["shipped"].clone(), top["matches"].clone()),
        (json!(1100.0), json!(1100.0), json!(3))
    );
    assert_eq!(ui["rows"][1]["vendor"], json!("openai"));
    let topics: Vec<&Value> = v["scores"].as_array().unwrap().iter().map(|t| &t["topic"]).collect();
    assert_eq!(topics, [&json!("ui"), &json!("backend"), &json!("data"), &json!("text")]);
    assert!(v["choices"].as_array().unwrap().iter().any(|c| c["label"] == "sol"));
    assert_eq!(v["efforts"].as_array().unwrap().len(), 5);
}

#[test]
fn the_screens_arena_value_grows_with_each_change_the_pages_show_and_not_with_one_sides_results() {
    let mut s = sim();
    let screen = |s: &Sim| mork_core::views::screen::screen(&s.state, &Default::default(), s.ctx()).arena_changes;
    assert_eq!(screen(&s), 0);
    start(&mut s);
    let mut seen = vec![screen(&s)];
    submit(&mut s, SideName::A, Some("headA"));
    seen.push(screen(&s));
    results(&mut s, SideName::A);
    assert_eq!(screen(&s), seen[1], "one side's results show nothing until both are in");
    submit(&mut s, SideName::B, Some("headB"));
    seen.push(screen(&s));
    results(&mut s, SideName::B);
    seen.push(screen(&s));
    s.operator(json!({"arena.judge": {"match": "match-1", "cli": "codex", "model": "gpt-6.2-sol", "effort": "high"}}))
        .unwrap();
    seen.push(screen(&s));
    s.operator(json!({"arena.verdict": {"match": "match-1", "verdict": "tie"}})).unwrap();
    seen.push(screen(&s));
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "{seen:?}");
}

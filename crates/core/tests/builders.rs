// fac-863: a full card's one seat, its builder, plans each deliverable read-only, builds it writable in the same
// session, and rolls over into a fresh session for the next deliverable.

// why: a refused setup command, a missing job or an unexpected owed turn fails the fixture.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{Sim, reply, sha};
use mork_core::agents::{reply::outcomes, turns};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::card::{Mock, MockStep, Stage};
use mork_types::choice::{Difficulty, Rating, Topic};
use mork_types::reply::Outcome;
use mork_types::state::{Owed, Sender};
use mork_types::work::Purpose;
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
const HANDOFF: &str = "src/engine.rs parses the input; keep its errors typed.";

fn start(s: &mut Sim) {
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { .. }))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
}

fn as_builder(s: &mut Sim, cmd: Value) -> Result<Value, mork_types::protocol::ErrorBody> {
    s.cmd(Sender::Agent(BUILDER.into()), cmd)
}

fn cut(s: &mut Sim, names: &[&str]) {
    let names: Vec<_> = names.iter().map(|name| format!("{name} | Implement {name}")).collect();
    as_builder(s, json!({"deliverables": {"card": CARD, "names": names}})).unwrap();
}

fn draft() -> Value {
    let mut r = reply("brief-ready", "Plan");
    r["hand"]["message"] = json!("Build the approved deliverable.");
    r
}

// The card at build, its outline cut into `names` and the first deliverable's plan approved.
fn building(names: &[&str]) -> Sim {
    let mut s = Sim::new();
    start(&mut s);
    cut(&mut s, names);
    s.turn(BUILDER, draft());
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert_eq!(s.stage(CARD), Stage::Build);
    s
}

fn finish(s: &mut Sim, id: mork_types::JobId, reply: Value) {
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply), session: SessionSeen::default() } });
}

// A writable turn's capture that read no committed head: it takes nothing and releases the checkout.
fn settle_empty_bundle(s: &mut Sim) {
    let job = s.open_jobs(|p| matches!(p, Purpose::Bundle { .. }))[0].clone();
    s.end_job(&job, json!({"branch": CARD, "clean": true, "dirty": [], "bundle": false}));
    s.settle_actions();
}

// The builder's `built` refused, its reason, with the turn's capture settled.
fn refusal(s: &mut Sim, r: Value) -> String {
    s.turn(BUILDER, r);
    settle_empty_bundle(s);
    match &s.state.agents[BUILDER].owed {
        Some(Owed::Correction { reason, .. }) => reason.clone(),
        other => panic!("the `built` wasn't refused: {other:?}"),
    }
}

fn rollover(review: Value, next: Value, handoff: Value) -> Value {
    let mut r = reply("built", "Engine done");
    (r["review"], r["next_difficulty"], r["handoff"]) = (review, next, handoff);
    r
}

fn offers(s: &Sim, outcome: Outcome) -> bool {
    outcomes(&s.state, &s.state.agents[BUILDER]).contains(&outcome)
}

#[test]
fn a_full_card_starts_its_builder_with_a_bare_rating_as_its_reasoning() {
    let mut s = Sim::new();
    start(&mut s);
    assert!(!s.state.agents.contains_key("web-1/foreman"));
    let a = &s.state.agents[BUILDER];
    assert_eq!(a.seat.as_str(), "builder");
    let reasoning = std::collections::BTreeMap::from([(Topic::Reasoning, Rating::of_tenths(35).unwrap())]);
    assert_eq!(a.difficulty, Some(Difficulty::Topics(reasoning)));
    assert!(s.owed(BUILDER));
}

#[test]
fn the_builder_plans_read_only_and_builds_writable_in_the_same_session() {
    let mut s = Sim::new();
    start(&mut s);
    assert!(offers(&s, Outcome::BriefReady) && !offers(&s, Outcome::Built));
    let planning = s.turn_started(BUILDER);
    assert!(!s.state.jobs[&planning].checkout_writer);
    finish(&mut s, planning, draft());
    assert!(s.card(CARD).draft.is_none(), "a recap needs its outline first");
    cut(&mut s, &["Engine"]);
    s.turn(BUILDER, draft());
    assert!(s.card(CARD).draft.is_some() && s.card(CARD).recap);
    assert!(s.open_jobs(|p| matches!(p, Purpose::Bundle { .. })).is_empty(), "a read-only turn captures nothing");
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert!(offers(&s, Outcome::Built) && !offers(&s, Outcome::BriefReady));
    let build = s.turn_started(BUILDER);
    let job = &s.state.jobs[&build];
    assert!(job.checkout_writer && !job.opening, "the build resumes the planning session, writable");
    assert!(job.stdin.contains("Your checkout is writable now."));
}

fn spawn(role: &str, difficulty: &str) -> Value {
    json!({"spawn": {"card": CARD, "role": role, "task": "Read the parser.", "difficulty": difficulty}})
}

#[test]
fn the_builder_spawns_researchers_but_no_other_card_seat() {
    let mut s = Sim::new();
    start(&mut s);
    for (role, difficulty) in [("builder", "backend=3.5"), ("foreman", "3.5"), ("reviewer", "correctness=3.5")] {
        assert!(as_builder(&mut s, spawn(role, difficulty)).is_err(), "{role}");
    }
    let spawned = as_builder(&mut s, spawn("researcher", "code=3.0")).unwrap();
    let child = spawned["spawn"]["agent"].as_str().unwrap().to_owned();
    assert_eq!(s.state.agents[child.as_str()].parent.as_ref().map(|k| k.as_str()), Some(BUILDER));
    assert!(s.operator(spawn("researcher", "code=3.0")).is_err());
}

#[test]
fn the_last_deliverables_built_needs_its_review_rating_and_nothing_else() {
    let cases = [
        (rollover(Value::Null, Value::Null, Value::Null), "review foreman's difficulty"),
        (rollover(json!(3.5), json!("reasoning=3.0"), Value::Null), "submits the card"),
        (rollover(json!(3.5), Value::Null, json!(HANDOFF)), "submits the card"),
    ];
    for (r, why) in cases {
        let mut s = building(&["Engine"]);
        let reason = refusal(&mut s, r);
        assert!(reason.contains(why), "{reason}");
        assert!(!s.card(CARD).gates.built_pending);
        s.turn(BUILDER, reply("built", "Engine done"));
        s.take(CARD, "h1", "base1", &["src/engine.rs"]);
        assert_eq!(s.stage(CARD), Stage::Checks);
        assert_eq!(s.card(CARD).plan.unwrap().deliverables[0].handoff, None);
    }
}

#[test]
fn a_deliverable_another_follows_needs_its_next_rating_and_handoff() {
    let cases = [
        (rollover(json!(3.5), json!("reasoning=3.0"), json!(HANDOFF)), "`review` is null"),
        (rollover(Value::Null, Value::Null, json!(HANDOFF)), "next_difficulty"),
        (rollover(Value::Null, json!("reasoning=3.0"), Value::Null), "handoff"),
        (rollover(Value::Null, json!("reasoning=3.0"), json!("  ")), "handoff"),
        (rollover(Value::Null, json!("correctness=3.0"), json!(HANDOFF)), "isn't a builder topic"),
    ];
    for (r, why) in cases {
        let mut s = building(&["Engine", "Window"]);
        let reason = refusal(&mut s, r);
        assert!(reason.contains(why), "{why}: {reason}");
        assert!(s.card(CARD).gates.rollover.is_none() && s.stage(CARD) == Stage::Build);
    }
}

#[test]
fn a_finished_deliverable_rolls_over_into_a_fresh_session_at_brief() {
    let mut s = building(&["Engine", "Window"]);
    s.turn(BUILDER, rollover(Value::Null, json!("ui=4.2,reasoning=3.8"), json!(HANDOFF)));
    assert!(s.card(CARD).gates.rollover.is_some());
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    let c = s.card(CARD);
    let plan = c.plan.unwrap();
    assert_eq!((c.stage, plan.current), (Stage::Brief, 1));
    assert!(c.draft.is_none() && !c.recap && c.gates.rollover.is_none() && !c.gates.built_pending);
    let done = &plan.deliverables[0];
    assert_eq!(done.approved.as_ref().unwrap().verified, Some(sha("h1")));
    assert_eq!(done.handoff.as_deref(), Some(HANDOFF));
    let a = &s.state.agents[BUILDER];
    assert!(a.session.is_none() && a.fresh.as_ref().is_some_and(|f| f.replaces.is_some()));
    assert_eq!(a.difficulty, Some(Difficulty::for_seat("builder", "ui=4.2,reasoning=3.8").unwrap()));
    let asked = s.engine_to(CARD, "builder").pop().unwrap();
    assert_eq!(asked.headline, "Plan the next deliverable");
    assert!(asked.text.contains(&format!("{}..{}", sha("base1"), sha("h1"))), "{}", asked.text);
    assert!(asked.text.contains(HANDOFF));
    assert!(offers(&s, Outcome::BriefReady) && !offers(&s, Outcome::Built));
}

#[test]
fn the_next_deliverable_is_planned_fresh_and_its_built_submits_the_card() {
    let mut s = building(&["Engine", "Window"]);
    s.turn(BUILDER, rollover(Value::Null, json!("reasoning=3.8"), json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    let (planning, prompt) = s.turn_started_with_argv(BUILDER, &["x"]);
    let job = &s.state.jobs[&planning];
    assert!(job.opening && !job.checkout_writer, "the next plan starts a fresh, read-only session");
    assert!(prompt.contains("## Finished deliverables") && prompt.contains(HANDOFF));
    finish(&mut s, planning, draft());
    assert!(s.card(CARD).recap);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    let request = s.engine_to(CARD, "builder").pop().unwrap().text;
    assert!(request.contains("Implement Window") && request.contains("`review`"), "{request}");
    let last = rollover(json!(3.5), json!("reasoning=3.0"), json!(HANDOFF));
    assert!(refusal(&mut s, last).contains("submits the card"));
    s.turn(BUILDER, reply("built", "Window done"));
    s.take(CARD, "h2", "base1", &["src/engine.rs", "src/window.rs"]);
    let c = s.card(CARD);
    assert_eq!((c.stage, c.plan.unwrap().current), (Stage::Checks, 1));
    assert_eq!(c.head, Some(sha("h2")));
}

#[test]
fn builder_turns_wait_while_the_checkout_is_captured() {
    let mut s = building(&["Engine"]);
    s.turn(BUILDER, reply("working", "Halfway"));
    s.operator(json!({"say": {"place": CARD, "text": "How far along?"}})).unwrap();
    assert!(s.state.agents[BUILDER].owed.is_some());
    assert!(!s.owed(BUILDER), "a turn now could only read the checkout being captured");
    assert!(turns::plan(&s.state, &BUILDER.into(), s.ctx(), false).is_none());
    settle_empty_bundle(&mut s);
    assert!(s.owed(BUILDER));
    let next = s.turn_started(BUILDER);
    assert!(s.state.jobs[&next].checkout_writer);
}

#[test]
fn a_reopened_mock_makes_the_builders_turn_read_only_until_its_approve() {
    let mut s = building(&["Engine"]);
    let c = s.state.cards.get_mut(CARD).unwrap();
    c.visual = true;
    c.mock = Some(Mock { step: MockStep::Approved, ..Mock::default() });
    s.operator(json!({"mock": {"card": CARD}})).unwrap();
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Open);
    assert!(offers(&s, Outcome::BriefReady) && !offers(&s, Outcome::Built));
    let mocking = s.turn_started(BUILDER);
    assert!(!s.state.jobs[&mocking].checkout_writer);
    finish(&mut s, mocking, reply("built", "Engine done"));
    assert!(matches!(s.state.agents[BUILDER].owed, Some(Owed::Correction { .. })));
    assert!(!s.card(CARD).gates.built_pending);
    assert!(s.open_jobs(|p| matches!(p, Purpose::Bundle { .. })).is_empty());
}

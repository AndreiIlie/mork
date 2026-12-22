// fac-863, fac-964: a full card's one seat, its builder, recaps the outline in Spec, then a fresh session per
// deliverable plans it read-only and builds it writable.

// why: a refused setup command, a missing job or an unexpected owed turn fails the fixture.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{Sim, reply, sha};
use mork_core::agents::{reply::outcomes, turns};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::views::outside::Outside;
use mork_core::views::place::place;
use mork_types::action::ActionWhat;
use mork_types::ask::{Ask, AskKind};
use mork_types::card::{Mock, MockStep, Stage};
use mork_types::choice::{Difficulty, Rating, Topic};
use mork_types::reply::Outcome;
use mork_types::state::{Owed, Sender};
use mork_types::view::{OverviewStage, OverviewStageAt, SessionPick, StageAt};
use mork_types::work::{Purpose, Taken};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
const HANDOFF: &str = "src/engine.rs parses the input; keep its errors typed.";
const OUTLINE: &str = "The parser comes first; nothing is written yet.";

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
    let rated: Vec<_> = names.iter().map(|&name| (name, "reasoning=3.4")).collect();
    cut_rated(s, &rated);
}

fn cut_rated(s: &mut Sim, specs: &[(&str, &str)]) {
    let names: Vec<_> = specs.iter().map(|(name, diff)| format!("{name} | Implement {name} | {diff}")).collect();
    as_builder(s, json!({"deliverables": {"card": CARD, "names": names}})).unwrap();
}

#[test]
fn deliverables_require_separate_entries_for_comma_joined_strings() {
    let mut s = Sim::new();
    start(&mut s);
    let full = |names| json!({"deliverables": {"card": CARD, "names": names}});
    let err = as_builder(&mut s, full(json!("Read | Load | reasoning=3.5, Show | Render | ui=3.0"))).unwrap_err();
    assert!(err.message.contains("give each 'Title | Intent | Difficulty' separately"), "{}", err.message);
    for (bad, why) in [
        (json!("Read | Load"), "Title | Intent | Difficulty"),
        (json!("Read | Load | 3.5"), "rated per topic"),
        (json!("Read | Load | correctness=3.5"), "isn't a builder topic"),
        (json!("Read | Load | "), "Title | Intent | Difficulty"),
    ] {
        let err = as_builder(&mut s, full(bad)).unwrap_err();
        assert!(err.message.contains(why), "{why}: {}", err.message);
    }
    as_builder(&mut s, full(json!("Read, compare | Load, validate, and compare | backend=3.5,reasoning=3.4"))).unwrap();
    let plan = s.card(CARD).plan.unwrap();
    assert_eq!(plan.deliverables.len(), 1);
    assert_eq!(plan.deliverables[0].name, "Read, compare");
    assert_eq!(plan.deliverables[0].intent, "Load, validate, and compare");
    assert_eq!(plan.deliverables[0].difficulty, Some(builder_rating("backend=3.5,reasoning=3.4")));

    s.board("web-2", "web");
    s.operator(json!({"start": {"card": "web-2", "mode": "report", "difficulty": "2.0"}})).unwrap();
    s.settle_actions();
    let plain = |names| json!({"deliverables": {"card": "web-2", "names": names}});
    let err = s.operator(plain(json!("Read, Show"))).unwrap_err();
    assert!(err.message.contains("use a JSON array"));
    s.operator(plain(json!(["Read, compare", "Show"]))).unwrap();
    let report_plan = s.card("web-2").plan.unwrap();
    assert_eq!(report_plan.deliverables[0].name, "Read, compare");
    assert_eq!(report_plan.deliverables[0].difficulty, None);
}

fn draft() -> Value {
    let mut r = reply("brief-ready", "Plan");
    r["hand"]["message"] = json!("Build the approved deliverable.");
    r
}

// The outline's recap in the first session: it hands off what the first deliverable's fresh session must know.
fn outline() -> Value {
    let mut r = reply("brief-ready", "Outline");
    r["hand"]["message"] = json!("The parser, then what shows it.");
    r["handoff"] = json!(OUTLINE);
    r
}

// The card leaves the first session: cut into `names`, its outline recapped and approved, its first deliverable planned next.
fn outlined(s: &mut Sim, names: &[&str]) {
    cut(s, names);
    s.turn(BUILDER, outline());
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert!(s.stage(CARD) == Stage::Brief && s.card(CARD).approval.is_some());
}

fn outlined_rated(s: &mut Sim, specs: &[(&str, &str)]) {
    cut_rated(s, specs);
    s.turn(BUILDER, outline());
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert!(s.stage(CARD) == Stage::Brief && s.card(CARD).approval.is_some());
}

// The card at build, its outline cut into `names` and the first deliverable's plan recorded under the outline approval.
fn building(names: &[&str]) -> Sim {
    let rated: Vec<_> = names.iter().map(|&name| (name, "reasoning=3.4")).collect();
    building_rated(&rated)
}

fn building_rated(specs: &[(&str, &str)]) -> Sim {
    let mut s = Sim::new();
    start(&mut s);
    outlined_rated(&mut s, specs);
    s.turn(BUILDER, draft());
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

fn rollover(review: Value, handoff: Value) -> Value {
    let mut r = reply("built", "Engine done");
    (r["review"], r["handoff"]) = (review, handoff);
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

// The Spec session's recap refused, its reason.
fn recap_refused(s: &mut Sim, r: Value) -> String {
    s.turn(BUILDER, r);
    assert!(s.card(CARD).draft.is_none());
    match &s.state.agents[BUILDER].owed {
        Some(Owed::Correction { reason, .. }) => reason.clone(),
        other => panic!("the recap wasn't refused: {other:?}"),
    }
}

fn journaled(s: &Sim, kind: &str) -> usize {
    s.journal.iter().filter(|(_, k, c, _)| k == kind && c.as_deref() == Some(CARD)).count()
}

#[test]
fn the_spec_session_recaps_the_outline_with_its_first_deliverables_rating_and_handoff() {
    let mut s = Sim::new();
    start(&mut s);
    assert!(offers(&s, Outcome::BriefReady) && !offers(&s, Outcome::Built));
    assert!(s.card(CARD).peak_difficulty.is_none(), "the first session's rating is no deliverable's");
    let spec = s.turn_started(BUILDER);
    assert!(!s.state.jobs[&spec].checkout_writer);
    finish(&mut s, spec, outline());
    assert!(s.card(CARD).draft.is_none(), "a recap needs its outline first");
    cut(&mut s, &["Engine"]);
    s.turn(BUILDER, outline());
    let c = s.card(CARD);
    assert!(c.draft.is_some() && c.recap && c.approval.is_none());
    let plan = c.plan.unwrap();
    assert_eq!(plan.handoff.as_deref(), Some(OUTLINE));
    assert_eq!(plan.deliverables[0].difficulty, Some(builder_rating("reasoning=3.4")));
    assert!(offered(&s).text.starts_with("Approve the outline"), "{}", offered(&s).text);
    assert!(s.open_jobs(|p| matches!(p, Purpose::Bundle { .. })).is_empty(), "a read-only turn captures nothing");

    let mut rated = outline();
    rated["review"] = json!(3.5);
    let mut bare = outline();
    bare["handoff"] = json!(" ");
    for r in [draft(), rated, bare] {
        let mut s = Sim::new();
        start(&mut s);
        cut(&mut s, &["Engine"]);
        let reason = recap_refused(&mut s, r);
        assert!(reason.contains("recaps the outline") && reason.contains("`handoff`"), "{reason}");
        assert!(reason.contains("`review` null"), "{reason}");
    }
    let mut legacy = outline();
    legacy["next_difficulty"] = json!("reasoning=3.4");
    let mut s = Sim::new();
    start(&mut s);
    cut(&mut s, &["Engine"]);
    let reason = recap_refused(&mut s, legacy);
    assert!(reason.contains("next_difficulty"), "unknown field refused at schema 13: {reason}");
}

#[test]
fn a_cut_while_the_outline_waits_keeps_its_rating_and_handoff_only_with_its_recap() {
    let mut s = Sim::new();
    start(&mut s);
    cut(&mut s, &["Engine"]);
    s.turn(BUILDER, outline());
    cut(&mut s, &["Engine"]);
    let c = s.card(CARD);
    assert!(c.draft.is_some() && c.recap && c.plan.unwrap().handoff.is_some(), "the same cut withdraws nothing");
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert!(s.card(CARD).approval.is_some());

    let mut s = Sim::new();
    start(&mut s);
    cut(&mut s, &["Engine"]);
    s.turn(BUILDER, outline());
    cut(&mut s, &["Engine", "Window"]);
    let c = s.card(CARD);
    assert!(c.draft.is_none() && !c.recap && c.plan.unwrap().handoff.is_none(), "another cut drops both");
    assert!(!s.state.asks.values().any(|a| a.open && a.kind == AskKind::ApproveBrief));

    let mut s = Sim::new();
    start(&mut s);
    cut_rated(&mut s, &[("Engine", "reasoning=3.4")]);
    s.turn(BUILDER, outline());
    cut_rated(&mut s, &[("Engine", "backend=4.0")]);
    let c = s.card(CARD);
    assert!(c.draft.is_none() && !c.recap && c.plan.unwrap().handoff.is_none(), "a rating change withdraws the recap");
}

#[test]
fn the_outlines_approve_starts_the_fresh_session_that_plans_and_builds_the_first_deliverable() {
    let mut s = Sim::new();
    start(&mut s);
    let spawned = as_builder(&mut s, spawn("researcher", "code=3.0")).unwrap();
    let researcher = spawned["spawn"]["agent"].as_str().unwrap().to_owned();
    outlined(&mut s, &["Engine"]);
    let c = s.card(CARD);
    assert!(c.draft.is_none() && !c.recap && c.mock.is_none());
    assert!(c.brief.unwrap().ends_with("The parser, then what shows it."), "the recap joins the card's outline");
    assert!(c.plan.unwrap().handoff.is_some(), "the handoff stays for every later session");
    assert_eq!(c.peak_difficulty, Some(builder_rating("reasoning=3.4")), "the first deliverable's, not the start's");
    assert_eq!((journaled(&s, "outline.approved"), journaled(&s, "brief.approved")), (1, 0));
    assert!(!s.state.agents.contains_key(researcher.as_str()), "the Spec session's researcher is released");
    let a = &s.state.agents[BUILDER];
    assert!(a.session.is_none() && a.fresh.as_ref().is_some_and(|f| f.replaces.is_some()));
    assert_eq!(rated(&s), builder_rating("reasoning=3.4"));
    let asked = s.engine_to(CARD, "builder").pop().unwrap();
    assert_eq!(asked.headline, "Plan the next deliverable");
    assert!(asked.text.contains("This session is fresh for Engine") && asked.text.contains(OUTLINE), "{}", asked.text);
    assert!(offers(&s, Outcome::BriefReady) && !offers(&s, Outcome::Built));
    let again =
        json!({"deliverables": {"card": CARD, "names": ["Engine | Parse | reasoning=3.4", "Window | Show | ui=3.0"]}});
    assert!(as_builder(&mut s, again).unwrap_err().message.contains("sending the card back to brief"));

    let (planning, prompt) = agy_turn(&mut s);
    let job = &s.state.jobs[&planning];
    assert!(job.opening && !job.checkout_writer, "the first plan starts a fresh, read-only session");
    assert!(prompt.contains("## The outline's handoff") && prompt.contains(OUTLINE));
    ended(&mut s, planning, Ok(draft()), None);
    assert!(!s.card(CARD).recap && !s.state.asks.values().any(|a| a.open && a.kind == AskKind::ApproveBrief));
    assert_eq!((s.stage(CARD), journaled(&s, "brief.approved")), (Stage::Build, 1));
    assert!(offers(&s, Outcome::Built) && !offers(&s, Outcome::BriefReady));
    let (build, prompt) = agy_turn(&mut s);
    let job = &s.state.jobs[&build];
    assert!(job.checkout_writer && !job.opening, "the session that planned the deliverable builds it, writable");
    assert!(prompt.contains("Your checkout is writable now. Implement Engine as approved"));
    assert!(!prompt.contains("This session is fresh for it"));
}

// fac-964, fac-974: a card goes back to brief from its outline's approve on, and back there it is in Spec again.
#[test]
fn back_at_brief_the_card_is_in_spec_until_a_replacement_outlines_approve() {
    let mut s = Sim::new();
    start(&mut s);
    cut(&mut s, &["Engine", "Window"]);
    let early = s.operator(json!({"brief": {"card": CARD}})).unwrap_err();
    assert!(early.message.contains("has no approved outline yet"), "{}", early.message);
    s.turn(BUILDER, outline());
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    s.turn(BUILDER, draft());
    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    let c = s.card(CARD);
    assert!(c.stage == Stage::Brief && c.approval.is_none() && c.plan.is_none() && c.draft.is_none());
    let again = s.operator(json!({"brief": {"card": CARD}})).unwrap_err();
    assert!(again.message.contains("already back at brief"), "{}", again.message);
    let asked = s.engine_to(CARD, "builder").pop().unwrap();
    assert!(asked.headline == "Agree the new plan" && asked.text.contains("planning no deliverable"), "{}", asked.text);
    cut(&mut s, &["Window"]);
    assert!(recap_refused(&mut s, draft()).contains("recaps the outline"));
    s.turn(BUILDER, outline());
    assert!(offered(&s).text.starts_with("Approve the outline"));
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert_eq!((s.stage(CARD), journaled(&s, "outline.approved")), (Stage::Brief, 2));
    let planning = s.turn_started(BUILDER);
    assert!(s.state.jobs[&planning].opening && !s.state.jobs[&planning].checkout_writer);
    finish(&mut s, planning, draft());
    assert_eq!(s.stage(CARD), Stage::Build);
    assert_eq!(s.engine_to(CARD, "builder").pop().unwrap().headline, "Continue the build");
}

// A turn's end in the builder's resumable session: an agy conversation, tracked, so it holds what it was sent.
fn ended(s: &mut Sim, id: mork_types::JobId, reply: Result<Value, String>, limit_reset: Option<i64>) {
    let thread = Some("conversation-1".to_owned());
    let session = SessionSeen {
        started: true,
        tools: true,
        answered: reply.is_ok(),
        thread,
        limit_reached: limit_reset.is_some(),
        limit_reset,
        ..SessionSeen::default()
    };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply, session } });
}

fn agy_turn(s: &mut Sim) -> (mork_types::JobId, String) {
    s.turn_started_with_argv(BUILDER, &["agy"])
}

// A visual deliverable's brief turn resuming the session its recap was offered in, the brief's outcomes held as its
// reply's reminder; with the session's schema.
fn resumed_brief_turn(s: &mut Sim) -> (mork_types::JobId, String) {
    start(s);
    let c = s.state.cards.get_mut(CARD).unwrap();
    c.visual = true;
    c.mock = Some(Mock { step: MockStep::Open, port: Some(4401), ..Mock::default() });
    outlined(s, &["Engine"]);
    let planning = agy_turn(s).0;
    let schema = s.state.jobs[&planning].io_files["schema.json"].clone();
    let mut recap = draft();
    recap["messages"] = json!([{"to": "builder", "kind": "update", "text": "Read the parser again."}]);
    ended(s, planning, Ok(recap), None);
    let (reading, prompt) = agy_turn(s);
    assert!(!s.state.jobs[&reading].opening, "the brief turn resumes its session");
    assert!(prompt.contains("Your outcomes: working, brief-ready, blocked."), "{prompt}");
    assert_eq!(s.state.jobs[&reading].outcomes, [Outcome::Working, Outcome::BriefReady, Outcome::Blocked]);
    (reading, schema)
}

// fac-872: one reply schema at brief, at build and in the closing turn keeps each resumed turn's prompt cache; what a
// turn may end with is read at its launch and checked on its reply.
#[test]
fn the_builders_schema_holds_for_its_session_and_its_outcomes_are_read_at_launch() {
    let mut s = Sim::new();
    let (reading, schema) = resumed_brief_turn(&mut s);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    ended(&mut s, reading, Ok(reply("built", "Built before the build")), None);
    assert!(!s.card(CARD).gates.built_pending, "a `built` launched at brief is refused");
    let refused = s.journal.iter().rev().find(|(_, kind, ..)| kind == "reply.refused").unwrap();
    let reason = refused.3["reason"].as_str().unwrap();
    assert!(reason.contains("(working, brief-ready, blocked)"), "refused by its launch-time outcomes: {reason}");
    let (building, prompt) = agy_turn(&mut s);
    assert!(!s.state.jobs[&building].opening, "the deliverable builds in the session that planned it");
    assert!(prompt.contains("Your outcomes: working, built, blocked."), "the build says what it may end with now");
    assert_eq!(s.state.jobs[&building].outcomes, [Outcome::Working, Outcome::Built, Outcome::Blocked]);
    assert_eq!(s.state.jobs[&building].io_files["schema.json"], schema, "the build keeps the brief's schema");
    ended(&mut s, building, Ok(reply("working", "Building")), None);
    settle_empty_bundle(&mut s);
    // Two more turns earn the build session its closing turn.
    for words in ["Go on", "Finish it"] {
        s.operator(json!({"say": {"place": CARD, "text": words}})).unwrap();
        let id = agy_turn(&mut s).0;
        ended(&mut s, id, Ok(reply("working", "Building")), None);
        settle_empty_bundle(&mut s);
    }
    s.operator(json!({"close": {"card": CARD, "why": "Done."}})).unwrap();
    s.settle_actions();
    for id in s.open_jobs(|_| true) {
        s.end_job(&id, json!({}));
    }
    s.settle_actions();
    let closing = agy_turn(&mut s).0;
    assert!(s.state.agents[BUILDER].retiring.is_some(), "the turn is the builder's closing turn");
    assert_eq!(s.state.jobs[&closing].io_files["schema.json"], schema, "the closing turn keeps the session's schema");
}

// fac-872: a brief turn run again after a limit's reset, its plan approved meanwhile, is told the build's outcomes.
#[test]
fn a_retry_after_its_plan_is_approved_is_told_the_builds_outcomes() {
    let mut s = Sim::new();
    let (reading, _) = resumed_brief_turn(&mut s);
    let reset = s.now + 60_000;
    ended(&mut s, reading, Err("quota".into()), Some(reset / 1000));
    assert!(matches!(s.state.agents[BUILDER].owed, Some(Owed::Retry { .. })));
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    s.now = reset + 1000;
    s.apply(Event::Tick);
    let (retry, prompt) = agy_turn(&mut s);
    assert!(prompt.contains("Your outcomes: working, built, blocked."), "{prompt}");
    assert_eq!(s.state.jobs[&retry].outcomes, [Outcome::Working, Outcome::Built, Outcome::Blocked]);
}

fn spawn(role: &str, difficulty: &str) -> Value {
    json!({"spawn": {"card": CARD, "role": role, "task": "Read the parser.", "difficulty": difficulty}})
}

#[test]
fn the_builder_spawns_researchers_but_no_other_card_seat() {
    let mut s = Sim::new();
    start(&mut s);
    for (memory, name) in [("general", "shared"), ("web", "local")] {
        s.operator(json!({"memory.write": {"memory": memory, "name": name, "description": "Lesson", "text": "Body"}}))
            .unwrap();
    }
    let entries = "general/shared: Lesson\nweb/local: Lesson\n";
    let prompt = turns::plan(&s.state, &BUILDER.into(), s.ctx(), false).unwrap().prompt;
    assert!(prompt.contains(entries) && prompt.contains("## A card's life\n"));
    assert!(!prompt.contains("## Places\n"));
    for (role, difficulty) in [("builder", "backend=3.5"), ("foreman", "3.5"), ("reviewer", "correctness=3.5")] {
        assert!(as_builder(&mut s, spawn(role, difficulty)).is_err(), "{role}");
    }
    let spawned = as_builder(&mut s, spawn("researcher", "code=3.0")).unwrap();
    let child = spawned["spawn"]["agent"].as_str().unwrap().to_owned();
    assert_eq!(s.state.agents[child.as_str()].parent.as_ref().map(|k| k.as_str()), Some(BUILDER));
    let prompt = turns::plan(&s.state, &child.as_str().into(), s.ctx(), false).unwrap().prompt;
    assert!(prompt.contains(entries) && prompt.contains("# The researcher\n"));
    assert!(!prompt.contains("## A card's life\n") && !prompt.contains("## Verification and the merge queue\n"));
    assert!(s.operator(spawn("researcher", "code=3.0")).is_err());
}

#[test]
fn the_last_deliverables_built_needs_its_review_rating_and_nothing_else() {
    let cases = [
        (rollover(Value::Null, Value::Null), "review foreman's difficulty"),
        (rollover(json!(3.5), json!(HANDOFF)), "submits the card"),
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
fn a_deliverable_another_follows_needs_its_handoff_alone() {
    let cases = [
        (rollover(json!(3.5), json!(HANDOFF)), "`review` is null"),
        (rollover(Value::Null, Value::Null), "handoff"),
        (rollover(Value::Null, json!("  ")), "handoff"),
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
    let mut s = building_rated(&[("Engine", "reasoning=3.4"), ("Window", "ui=4.2,reasoning=3.8")]);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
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
    let mut s = building_rated(&[("Engine", "reasoning=3.4"), ("Window", "reasoning=3.8")]);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    let (planning, prompt) = s.turn_started_with_argv(BUILDER, &["x"]);
    let job = &s.state.jobs[&planning];
    assert!(job.opening && !job.checkout_writer, "the next plan starts a fresh, read-only session");
    assert!(prompt.contains("## Finished deliverables") && prompt.contains(HANDOFF));
    finish(&mut s, planning, draft());
    assert_eq!(s.stage(CARD), Stage::Build);
    assert!(!s.card(CARD).recap);
    let request = s.engine_to(CARD, "builder").pop().unwrap().text;
    assert!(request.contains("Implement Window") && request.contains("`review`"), "{request}");
    let last = rollover(json!(3.5), json!(HANDOFF));
    assert!(refusal(&mut s, last).contains("submits the card"));
    s.turn(BUILDER, reply("built", "Window done"));
    s.take(CARD, "h2", "base1", &["src/engine.rs", "src/window.rs"]);
    let c = s.card(CARD);
    let plan = c.plan.unwrap();
    assert_eq!((c.stage, plan.current), (Stage::Checks, 1));
    assert_eq!(c.head, Some(sha("h2")));
    assert_eq!(plan.deliverables[1].approved.as_ref().unwrap().verified, Some(sha("h2")));
}

#[test]
fn the_last_deliverables_session_starts_fresh_at_its_first_fix_and_keeps_warm_after_it() {
    let mut s = building_rated(&[("Engine", "reasoning=3.4"), ("Window", "reasoning=3.8")]);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    s.turn(BUILDER, draft());
    s.turn(BUILDER, reply("built", "Window done"));
    s.take(CARD, "h2", "base1", &["src/engine.rs", "src/window.rs"]);
    let finding = json!({"file": "src/engine.rs", "line": 1, "summary": "Bad value", "proof": "Mismatch"});
    let resume = |s: &Sim| turns::plan(&s.state, &mork_types::AgentKey::new(BUILDER), s.ctx(), false).unwrap().resume;
    s.checks(CARD, 1, std::slice::from_ref(&finding));
    assert!(!resume(&s), "the session that built only the last deliverable starts fresh, warm as it is");
    s.turn(BUILDER, reply("built", "Fixed"));
    assert!(s.state.agents[BUILDER].ran.took_fix_or_join);
    s.take(CARD, "h3", "base1", &["src/engine.rs", "src/window.rs"]);
    s.checks(CARD, 1, &[finding]);
    assert!(resume(&s), "the warm session past its first fix keeps the next one");
}

#[test]
fn a_session_started_new_before_its_first_fix_keeps_a_warm_session_at_the_next() {
    let mut s = building_rated(&[("Engine", "reasoning=3.4"), ("Window", "reasoning=3.8")]);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    s.turn(BUILDER, draft());
    s.built(CARD, "h2", "base1");
    let finding = json!({"file": "src/engine.rs", "line": 1, "summary": "Bad value", "proof": "Mismatch"});
    let resume = |s: &Sim| turns::plan(&s.state, &mork_types::AgentKey::new(BUILDER), s.ctx(), false).unwrap().resume;
    s.checks(CARD, 1, std::slice::from_ref(&finding));
    s.operator(json!({"fresh": {"agent": BUILDER}})).unwrap();
    assert!(!resume(&s));
    s.built(CARD, "h3", "base1");
    s.checks(CARD, 1, &[finding]);
    assert!(resume(&s), "the new session that took the first fix keeps the second");
}

fn builder_rating(words: &str) -> Difficulty {
    Difficulty::for_seat("builder", words).unwrap()
}

fn rated(s: &Sim) -> Difficulty {
    s.state.agents[BUILDER].difficulty.clone().unwrap()
}

fn engine_finding() -> Value {
    json!({"file": "src/engine.rs", "line": 1, "summary": "Bad value", "proof": "Mismatch"})
}

// The highest rating per topic of `last_built`'s three deliverables: the first one's reasoning, the middle one's
// backend, and never the Spec session's 3.5.
fn peak() -> Difficulty {
    builder_rating("backend=3.3,reasoning=3.4,ui=1.5")
}

// A three-deliverable card, each rated in `deliverables`, all built.
fn last_built() -> Sim {
    let mut s = building_rated(&[
        ("Engine", "reasoning=3.4"),
        ("Window", "backend=3.3,reasoning=2.0"),
        ("Docs", "backend=2.4,reasoning=2.0,ui=1.5"),
    ]);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    s.turn(BUILDER, draft());
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h2", "base1", &["src/engine.rs", "src/window.rs"]);
    s.turn(BUILDER, draft());
    s.built(CARD, "h3", "base1");
    assert_eq!(rated(&s), builder_rating("backend=2.4,reasoning=2.0,ui=1.5"));
    s
}

// `last_built`'s round 1 failed with one finding rated `ui=4.4`, its suite ending with `suite_exit`.
fn round_failed(suite_exit: i32) -> Sim {
    let mut s = last_built();
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_rated(CARD, &[], &[engine_finding()], json!("ui=4.4"));
    s.proofs_copied();
    s.suite(CARD, suite_exit);
    assert_eq!(rated(&s), builder_rating("backend=2.4,reasoning=2.0,ui=1.5"), "triage holds the fix request");
    s
}

#[test]
fn a_non_review_fix_on_the_last_deliverable_rates_the_builder_at_its_deliverables_highest() {
    let mut s = last_built();
    s.checks(CARD, 1, &[engine_finding()]);
    assert_eq!(rated(&s), peak());
}

#[test]
fn a_triage_declining_every_finding_ends_its_rating_before_a_suite_only_fix() {
    // Round 2 repeats the finding unresolved, so the review stalls and its red triage holds the fix request.
    let mut s = round_failed(0);
    s.imported(CARD);
    s.built(CARD, "h4", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let mut again = engine_finding();
    again["summary"] = json!(format!("#1 {}", again["summary"].as_str().unwrap()));
    s.round_rated(CARD, &[], &[again], json!("ui=4.4"));
    s.proofs_copied();
    s.suite(CARD, 1);
    assert!(s.card(CARD).triage.is_some_and(|t| t.stalemate));
    s.operator(json!({"triage": {"card": CARD, "decline": ["1"]}})).unwrap();
    s.imported(CARD);
    assert_eq!(s.engine_to(CARD, "builder").pop().unwrap().headline, "Returned from verification");
    assert!(s.card(CARD).fix_difficulty.is_none());
    assert_eq!(rated(&s), peak());
}

#[test]
fn a_failed_rounds_fix_rating_rates_the_builder_until_its_next_submission() {
    let mut s = round_failed(0);
    s.imported(CARD);
    assert_eq!(s.engine_to(CARD, "builder").pop().unwrap().headline, "Returned from verification");
    assert_eq!(rated(&s), builder_rating("ui=4.4"));
    s.built(CARD, "h4", "base1");
    assert!(s.card(CARD).fix_difficulty.is_none());
    s.checks(CARD, 1, &[engine_finding()]);
    assert_eq!(rated(&s), peak());
}

#[test]
fn a_review_fail_returning_its_round_to_a_builder_needs_its_fix_rating() {
    let mut s = last_built();
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let foreman = format!("{}/foreman", s.review_card(CARD));
    let mut r = reply("review-fail", "The round");
    r["findings"] = json!([engine_finding()]);
    s.turn(&foreman, r);
    match &s.state.agents[foreman.as_str()].owed {
        Some(Owed::Correction { reason, .. }) => assert!(reason.contains("`fix_difficulty`"), "{reason}"),
        other => panic!("the `review-fail` wasn't refused: {other:?}"),
    }
}

// The card room's stages and pipeline, its timeline read from the Sim's journal as the engine reads it.
fn rail(s: &Sim) -> (Vec<OverviewStage>, Vec<mork_types::view::StageMark>) {
    let rows: Vec<(i64, &str, &Value)> = s
        .journal
        .iter()
        .filter(|(_, _, c, _)| c.as_deref() == Some(CARD))
        .map(|(t, k, _, d)| (*t, k.as_str(), d))
        .collect();
    let mut o = Outside::default();
    o.timelines.insert(CARD.into(), mork_core::views::timeline::points(&rows).0);
    let view = place(&s.state, CARD, None, &o, s.ctx());
    (view.overview.unwrap().stages, view.card.unwrap().pipeline)
}

fn rows(stages: &[OverviewStage]) -> Vec<(&str, OverviewStageAt, &str)> {
    stages.iter().map(|st| (st.label.as_str(), st.at, st.summary.as_str())).collect()
}

fn tasks(s: &mut Sim, deliverable: &str, at: &str) {
    as_builder(s, json!({"plan": {"card": CARD, "deliverable": deliverable, "tasks": "Parse\nType the errors"}}))
        .unwrap();
    as_builder(s, json!({"plan.task": {"card": CARD, "deliverable": deliverable, "task": at}})).unwrap();
}

#[test]
fn the_rail_lists_each_deliverable_as_its_builder_session_with_its_seats() {
    let (passed, current) = (OverviewStageAt::Passed, OverviewStageAt::Current);
    let mut s = Sim::new();
    start(&mut s);
    outlined_rated(&mut s, &[("Engine", "reasoning=3.4"), ("Window", "ui=4.2")]);
    // The outline's approve ends Spec: the first deliverable's plan is the Build's first step (fac-964).
    let (stages, pipeline) = rail(&s);
    assert_eq!(
        rows(&stages),
        [("Spec", passed, "2 deliverables"), ("Engine", current, "plan"), ("Window", OverviewStageAt::ToCome, "")]
    );
    let step = pipeline.iter().find(|m| m.at == StageAt::Current).unwrap();
    assert_eq!((step.label.as_str(), step.sub.as_deref()), ("Build", Some("Plan")));
    s.turn(BUILDER, draft());
    tasks(&mut s, "Engine", "2");
    let spawned = as_builder(&mut s, spawn("researcher", "code=3.0")).unwrap();
    let child = spawned["spawn"]["agent"].as_str().unwrap().to_owned();
    let (stages, _) = rail(&s);
    assert_eq!(
        rows(&stages),
        [("Spec", passed, "2 deliverables"), ("Engine", current, "1/2"), ("Window", OverviewStageAt::ToCome, "")]
    );
    let view = place(&s.state, CARD, None, &Outside::default(), s.ctx());
    let seat = view.sessions.iter().find(|r| r.agent.as_str() == BUILDER).unwrap();
    let picked =
        SessionPick { label: seat.label.clone(), effort: seat.effort.clone(), difficulty: seat.difficulty.clone() };
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    let (stages, pipeline) = rail(&s);
    assert_eq!(
        rows(&stages),
        [("Spec", passed, "2 deliverables"), ("Engine", passed, "2/2"), ("Window", current, "plan")]
    );
    assert_eq!(stages[1].seats.iter().map(|a| a.as_str()).collect::<Vec<_>>(), [child.as_str()]);
    let engine = stages[1].deliverable.as_ref().unwrap();
    assert_eq!(engine.pick.as_ref(), Some(&picked), "the finished session's pick, not the next one's rating");
    let step = pipeline.iter().find(|m| m.at == StageAt::Current).unwrap();
    assert_eq!((step.label.as_str(), step.sub.as_deref()), ("Build", Some("Plan")));
    let (planning, _) = s.turn_started_with_argv(BUILDER, &["x"]);
    finish(&mut s, planning, draft());
    tasks(&mut s, "Window", "1");
    let (stages, pipeline) = rail(&s);
    assert_eq!(
        rows(&stages),
        [("Spec", passed, "2 deliverables"), ("Engine", passed, "2/2"), ("Window", current, "0/2")]
    );
    assert!(pipeline.iter().any(|m| m.at == StageAt::Current && m.label == "Build" && m.sub.is_none()));
}

#[test]
fn back_to_brief_while_planning_a_later_deliverable_starts_a_new_spec() {
    let mut s = Sim::new();
    start(&mut s);
    let spawned = as_builder(&mut s, spawn("researcher", "code=3.0")).unwrap();
    outlined_rated(&mut s, &[("Engine", "reasoning=3.4"), ("Window", "ui=4.2")]);
    s.turn(BUILDER, draft());
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    let (stages, pipeline) = rail(&s);
    let labels: Vec<_> = stages.iter().map(|st| (st.label.as_str(), st.at)).collect();
    let (passed, current) = (OverviewStageAt::Passed, OverviewStageAt::Current);
    // The plan is withdrawn with the submission, so the Build it ran in stands whole.
    assert_eq!(labels, [("Spec", passed), ("Build", passed), ("Spec", current)]);
    // The Spec's researcher, ended at the outline's approve, stays under the Spec it was spawned in.
    assert_eq!(
        stages[0].seats.iter().map(|a| a.as_str()).collect::<Vec<_>>(),
        [spawned["spawn"]["agent"].as_str().unwrap()]
    );
    assert_eq!(pipeline.iter().find(|m| m.at == StageAt::Current).map(|m| m.label.as_str()), Some("Spec"));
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

// The capture's take of `head`, refused for rewriting commits already pushed.
fn rewritten_take(s: &mut Sim, head: &str) {
    let job = s.open_jobs(|p| matches!(p, Purpose::Bundle { .. }))[0].clone();
    s.end_job(&job, json!({"branch": CARD, "head": sha(head), "clean": true, "dirty": [], "bundle": true}));
    let a = s.action_of(|w| matches!(w, ActionWhat::Take { .. }));
    let changed = ["src/engine.rs"];
    let taken = Taken {
        head: sha(head),
        fork: sha("base1"),
        changed: changed.iter().map(|f| (*f).to_owned()).collect(),
        lines: 10,
        rewrites_pushed: true,
        base_tip: sha(s.tip),
        internals: None,
        conflict_marker: None,
        contents: common::contents(head, &changed),
    };
    s.returned(&a.id, Ok(serde_json::to_value(taken).unwrap()));
    s.settle_actions();
}

// The card stays at the finished deliverable's build, its rollover gone, and the builder asked to fix the capture.
fn rolled_nothing_over(s: &Sim, asked: &str) {
    let c = s.card(CARD);
    assert!(c.gates.rollover.is_none() && !c.gates.built_pending, "{:?}", c.gates);
    assert_eq!((c.stage, c.plan.unwrap().current), (Stage::Build, 0));
    assert_eq!(s.engine_to(CARD, "builder").pop().unwrap().headline, asked);
    assert!(s.state.agents[BUILDER].fresh.is_none(), "the session stays warm for the fix");
}

#[test]
fn a_rollover_built_on_a_dirty_tree_or_a_rewritten_push_rolls_nothing_over() {
    let mut s = building(&["Engine", "Window"]);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    let job = s.open_jobs(|p| matches!(p, Purpose::Bundle { .. }))[0].clone();
    s.end_job(&job, json!({"branch": CARD, "clean": false, "dirty": ["src/engine.rs"], "bundle": false}));
    s.settle_actions();
    rolled_nothing_over(&s, "Commit your changes");

    let mut s = building(&["Engine", "Window"]);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    rewritten_take(&mut s, "h1");
    rolled_nothing_over(&s, "Add commits on top");
}

// The builder's next pair, as its next turn would run on it.
fn next_pair(s: &Sim, key: &str) -> mork_types::state::Choice {
    let a = &s.state.agents[key];
    a.pending.clone().or_else(|| a.choice.clone()).unwrap()
}

#[test]
fn a_rollover_keeps_the_operators_pick_and_rates_the_dm_alike() {
    let mut s = building_rated(&[("Engine", "reasoning=3.4"), ("Window", "ui=4.6,reasoning=2.1")]);
    s.operator(json!({"dm": {"card": CARD, "role": "builder"}})).unwrap();
    s.operator(json!({"pick": {"agent": BUILDER, "model": "claude-fable-5-2", "effort": "max"}})).unwrap();
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    assert_eq!(s.stage(CARD), Stage::Brief);
    let pair = next_pair(&s, BUILDER);
    assert_eq!((pair.by.as_str(), pair.model.as_str()), ("operator", "claude-fable-5-2"));
    let rated = Difficulty::for_seat("builder", "ui=4.6,reasoning=2.1").unwrap();
    assert_eq!(s.state.agents[BUILDER].difficulty.as_ref(), Some(&rated));
    let dm = format!("{BUILDER}/dm");
    assert_eq!(s.state.agents[dm.as_str()].difficulty.as_ref(), Some(&rated));
    assert_eq!(next_pair(&s, &dm).model, "claude-fable-5-2");
}

#[test]
fn a_rollover_keeps_an_orchestrators_pick_and_rates_the_dm_alike() {
    let mut s = building_rated(&[("Engine", "reasoning=3.4"), ("Window", "ui=4.6,reasoning=2.1")]);
    s.operator(json!({"dm": {"card": CARD, "role": "builder"}})).unwrap();
    let pick = json!({"pick": {"agent": BUILDER, "model": "claude-fable-5-2", "effort": "max"}});
    s.cmd(Sender::Orchestrator("web".into()), pick).unwrap();
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    assert_eq!(s.stage(CARD), Stage::Brief);
    let pair = next_pair(&s, BUILDER);
    assert_eq!((pair.by.as_str(), pair.model.as_str()), ("orchestrator:web", "claude-fable-5-2"));
    let dm = format!("{BUILDER}/dm");
    let dm_pair = next_pair(&s, &dm);
    assert_eq!((dm_pair.by.as_str(), dm_pair.model.as_str()), ("orchestrator:web", "claude-fable-5-2"));
}

#[test]
fn a_rollover_on_a_closed_pool_keeps_the_launched_pair_waiting_for_an_open_one() {
    let mut s = building_rated(&[("Engine", "reasoning=3.4"), ("Window", "reasoning=3.8")]);
    let launched = next_pair(&s, BUILDER);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.state.stances.get_mut("codex").unwrap().stance = mork_types::usage::Stance::Skip;
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    assert_eq!(s.stage(CARD), Stage::Brief, "the rollover itself waits for no pool");
    let a = &s.state.agents[BUILDER];
    let pending = a.pending.as_ref().expect("the launched pair stays pending");
    assert_eq!(pending.by, mork_core::agents::choice::ENGINE);
    assert_eq!((pending.cli, &pending.model, pending.effort), (launched.cli, &launched.model, launched.effort));
    assert!(a.fresh.is_some() && !s.owed(BUILDER), "the fresh session waits for an open pool");
}

// The card's open plan offer.
fn offered(s: &Sim) -> Ask {
    s.state.asks.values().find(|a| a.open && a.kind == AskKind::ApproveBrief).unwrap().clone()
}

fn approve_by(ask: &Ask) -> Value {
    json!({"approve": {"card": CARD, "ask": ask.id}})
}

// A card in Spec cut into Engine and Window, visual with its shared mock open or not.
fn self_sustained_at_brief(visual: bool) -> Sim {
    let mut s = Sim::new();
    start(&mut s);
    let c = s.state.cards.get_mut(CARD).unwrap();
    c.visual = visual;
    c.mock = visual.then(|| Mock { step: MockStep::Open, port: Some(4401), ..Mock::default() });
    cut(&mut s, &["Engine", "Window"]);
    s
}

// The outline offered and approved, by the orchestrator it is given to or, on a visual card, the operator alone
// (fac-964): its approve click. The mock stays as it was.
fn outline_approved(s: &mut Sim, visual: bool) -> Value {
    s.turn(BUILDER, outline());
    let ask = offered(s);
    assert!(ask.text.starts_with("Approve the outline"), "{}", ask.text);
    assert_eq!(ask.given, !visual, "a visual outline is the operator's alone");
    let click = approve_by(&ask);
    assert_eq!(s.cmd(Sender::Orchestrator("web".into()), click.clone()).is_ok(), !visual);
    if visual {
        s.operator(click.clone()).unwrap();
    }
    let c = s.card(CARD);
    assert!(c.stage == Stage::Brief && c.approval.is_some());
    assert_eq!(c.mock.map(|m| m.step), visual.then_some(MockStep::Open));
    click
}

// Visual Engine's plan offered, revised at the operator's words, and approved: both offers' approve clicks.
fn engine_approved(s: &mut Sim) -> [Value; 2] {
    s.turn(BUILDER, draft());
    let first = offered(s);
    assert!(!first.given, "a visual plan is the operator's alone");
    let buttons = mork_core::views::offers::on_hand(&s.state, first.id.as_str(), s.ctx());
    let button = buttons.into_iter().find(|o| o.label == "approve").unwrap();
    let old = serde_json::to_value(button.command).unwrap();
    s.operator(json!({"say": {"place": CARD, "text": "Revise the proof"}})).unwrap();
    s.turn(BUILDER, draft());
    let refused = s.operator(old.clone()).unwrap_err();
    assert!(refused.message.contains("withdrawn"), "{}", refused.message);
    let second = offered(s);
    assert_ne!(first.id, second.id);
    s.operator(approve_by(&second)).unwrap();
    [old, approve_by(&second)]
}

// Engine rolled over: Window's plan starts fresh, a visual card's approved mock open again for it.
fn window_planned(s: &mut Sim, visual: bool) {
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/a.rs"]);
    assert_eq!(s.card(CARD).mock.map(|m| m.step), visual.then_some(MockStep::Open));
    let planning = s.turn_started(BUILDER);
    let rule = "update the screens Window changes.";
    assert_eq!(s.state.jobs[&planning].stdin.contains(rule), visual);
    finish(s, planning, draft());
}

#[test]
fn a_delayed_click_cannot_approve_a_replacement_or_the_next_mock_stage() {
    // Non-visual: single end-of-Spec Build gate (with "Build" button); deliverables proceed without further approve.
    let mut s = self_sustained_at_brief(false);
    s.turn(BUILDER, outline());
    let first = offered(&s);
    let buttons = mork_core::views::offers::on_hand(&s.state, first.id.as_str(), s.ctx());
    let old = serde_json::to_value(buttons.into_iter().find(|o| o.label == "Build").unwrap().command).unwrap();
    s.operator(json!({"say": {"place": CARD, "text": "Revise the split"}})).unwrap();
    let outline_click = outline_approved(&mut s, false);
    assert!(s.operator(old.clone()).unwrap_err().message.contains("withdrawn"));
    s.turn(BUILDER, draft());
    assert_eq!(s.stage(CARD), Stage::Build);
    assert!(!s.state.asks.values().any(|a| a.open && a.kind == AskKind::ApproveBrief));
    window_planned(&mut s, false);
    assert_eq!((s.stage(CARD), s.card(CARD).plan.unwrap().current), (Stage::Build, 1));
    for click in [old, outline_click] {
        assert!(s.operator(click).unwrap_err().message.contains("withdrawn"));
    }

    // Visual: outline gate and every deliverable plan wait for the operator's approve.
    let mut sv = self_sustained_at_brief(true);
    let outline_click = outline_approved(&mut sv, true);
    let [old, engine] = engine_approved(&mut sv);
    window_planned(&mut sv, true);
    let next = offered(&sv);
    assert!(next.text.contains("Window"), "{}", next.text);
    for click in [outline_click, old, engine] {
        let refused = sv.operator(click).unwrap_err();
        assert!(refused.message.contains("withdrawn"), "{}", refused.message);
    }
    assert!(!offered(&sv).given);
    assert!(sv.cmd(Sender::Orchestrator("web".into()), approve_by(&next)).is_err());
    sv.operator(approve_by(&next)).unwrap();
    assert_eq!(sv.card(CARD).mock.unwrap().step, MockStep::Approved);
    assert_eq!((sv.stage(CARD), sv.card(CARD).plan.unwrap().current), (Stage::Build, 1));
}

#[test]
fn non_visual_deliverable_stops_on_asks_and_outdated_messages_and_preserves_reviewer_plans() {
    let mut s = Sim::new();
    start(&mut s);
    outlined(&mut s, &["Engine", "Window"]);
    // Stops on an open Answer ask before brief-ready.
    let mut ask = reply("working", "Question");
    ask["hand"]["ask"] = json!(true);
    ask["hand"]["message"] = json!("Keep the old parser?");
    s.turn(BUILDER, ask);
    assert_eq!(s.stage(CARD), Stage::Brief);
    assert!(s.state.asks.values().any(|a| a.open && a.kind == AskKind::Answer));
    let id = s.state.asks.values().find(|a| a.open && a.kind == AskKind::Answer).unwrap().id.clone();
    s.operator(json!({"say": {"place": CARD, "ask": id, "text": "Yes"}})).unwrap();
    // Outdated recap (operator wrote while planning turn ran) does not self-approve.
    let planning = s.turn_started(BUILDER);
    let mut engine_plan = draft();
    engine_plan["hand"]["message"] = json!("Engine plan.");
    s.operator(json!({"say": {"place": CARD, "text": "Wait, check edge case"}})).unwrap();
    finish(&mut s, planning, engine_plan.clone());
    assert_eq!(s.stage(CARD), Stage::Brief, "outdated non-visual deliverable recap must not self-approve");
    assert_eq!(s.engine_to(CARD, "builder").pop().unwrap().headline, "Recap withheld");
    // Next turn reads the message and self-approves under the outline approval.
    s.turn(BUILDER, engine_plan);
    assert_eq!(s.stage(CARD), Stage::Build);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    let mut window_plan = draft();
    window_plan["hand"]["message"] = json!("Window plan.");
    s.turn(BUILDER, window_plan);
    assert_eq!(s.stage(CARD), Stage::Build);
    s.built(CARD, "h2", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let rc = s.review_card(CARD);
    let prompt =
        turns::plan(&s.state, &mork_types::AgentKey::new(format!("{rc}/foreman")), s.ctx(), false).unwrap().prompt;
    assert!(prompt.contains("The parser, then what shows it."), "reviewer sees outline: {prompt}");
    assert!(prompt.contains("Engine plan."), "reviewer sees Deliverable 1 plan: {prompt}");
    assert!(prompt.contains("Window plan."), "reviewer sees Deliverable 2 plan: {prompt}");
}

// Visual mode turned on during Engine's build, then Window planned: the operator sends the card back to brief before
// Engine's rollover (`early`), after it (`after`), or neither.
fn visual_at_the_next_plan(early: bool, after: bool) -> Sim {
    let mut s = building(&["Engine", "Window"]);
    s.config.mork.vite = Some("vite".into());
    s.operator(json!({"visual": {"card": CARD}})).unwrap();
    assert!(s.card(CARD).visual && s.card(CARD).mock.is_none(), "the build goes on without a mock");
    if early {
        s.operator(json!({"brief": {"card": CARD}})).unwrap();
        cut(&mut s, &["Window"]);
        return s;
    }
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    if after {
        let opened = s.card(CARD).mock.unwrap();
        s.operator(json!({"brief": {"card": CARD}})).unwrap();
        assert_eq!(s.card(CARD).mock.unwrap(), opened, "going back to brief keeps the mock open");
        cut(&mut s, &["Window"]);
    }
    s
}

#[test]
fn visual_mode_enabled_during_build_opens_the_mock_at_the_next_plan() {
    for (early, after) in [(false, false), (true, false), (false, true)] {
        let mut s = visual_at_the_next_plan(early, after);
        let opened = s.card(CARD).mock.unwrap();
        assert_eq!((s.stage(CARD), opened.step), (Stage::Brief, MockStep::Open));
        let port = opened.port.unwrap();
        let link = format!("mock: http://{CARD}.localhost:{port}/");
        // Sent back to brief, the card is in Spec: the replacement outline's approve leaves the mock open (fac-964).
        if early || after {
            s.turn(BUILDER, outline());
            let offer = offered(&s);
            assert!(offer.text.starts_with("Approve the outline") && offer.text.contains(&link), "{}", offer.text);
            assert!(!offer.given);
            s.operator(json!({"approve": {"card": CARD}})).unwrap();
            assert_eq!((s.stage(CARD), s.card(CARD).mock.unwrap().step), (Stage::Brief, MockStep::Open));
        }
        s.turn(BUILDER, draft());
        let offer = offered(&s);
        assert!(offer.text.contains("Window") && offer.text.contains(&link) && !offer.given, "{}", offer.text);
        s.operator(json!({"approve": {"card": CARD}})).unwrap();
        let mock = s.card(CARD).mock.unwrap();
        assert_eq!((s.stage(CARD), mock.step, mock.port), (Stage::Build, MockStep::Approved, Some(port)));
    }
}

#[test]
fn failed_capture_and_held_take_block_writable_turns_and_dropped_take_clears_rollover() {
    use mork_types::action::{ActionStatus, ActionWhat};

    // A failed capture bundle holds writable turns while rollover stays armed until resumed.
    let mut s = building(&["Engine", "Window"]);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    let bundle = s.open_jobs(|p| matches!(p, mork_types::work::Purpose::Bundle { card, .. } if card.as_str() == CARD));
    assert_eq!(bundle.len(), 1);
    s.apply(Event::JobEnded { id: bundle[0].clone(), end: JobEnd::Failed { words: "disk full".into() } });
    assert!(s.card(CARD).gates.rollover.is_some());
    assert!(!mork_core::agents::checkout::writes(&s.state, &s.state.agents[BUILDER]));
    s.operator(json!({"say": {"place": CARD, "text": "ping"}})).unwrap();
    assert!(!s.owed(BUILDER), "builder waits while capture bundle is failed");

    // A held take also blocks writable turns, and dropping it clears built_pending and rollover.
    let mut s = building(&["Engine", "Window"]);
    s.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    let bundle = s.open_jobs(|p| matches!(p, mork_types::work::Purpose::Bundle { card, .. } if card.as_str() == CARD));
    s.end_job(&bundle[0], json!({"branch": CARD, "head": sha("h1"), "clean": true, "dirty": [], "bundle": true}));
    let take_id = s
        .state
        .actions
        .values()
        .find(|a| matches!(&a.what, ActionWhat::Take { card, .. } if card.as_str() == CARD))
        .unwrap()
        .id
        .clone();
    s.state.actions.get_mut(&take_id).unwrap().status = ActionStatus::Held;
    assert!(!mork_core::agents::checkout::writes(&s.state, &s.state.agents[BUILDER]));
    s.operator(json!({"say": {"place": CARD, "text": "ping"}})).unwrap();
    assert!(!s.owed(BUILDER), "builder waits while take is held");
    s.operator(json!({"action.drop": {"action": take_id}})).unwrap();
    assert!(!s.card(CARD).gates.built_pending && s.card(CARD).gates.rollover.is_none());
    assert!(mork_core::agents::checkout::writes(&s.state, &s.state.agents[BUILDER]));
    assert!(s.owed(BUILDER));
}

#[test]
fn archived_numbered_builder_turns_stay_out_of_card_room() {
    let mut s = building(&["Engine"]);
    let archived = mork_types::AgentKey::new(format!("{CARD}/builder-1"));
    let mut job = s.state.jobs.values().find(|j| j.kind == mork_types::job::JobKind::Turn).unwrap().clone();
    job.id = mork_types::JobId::new("archived-turn");
    job.owner = archived.clone();
    job.settled = Some(mork_types::state::Settlement::Applied);
    job.settled_ms = Some(s.now + 10);
    s.state.jobs.insert(job.id.clone(), job);

    let room_turns = mork_core::views::conversation::turns(&s.state, CARD, &[], None);
    assert!(room_turns.iter().all(|t| t.agent != archived), "archived builder-1 turn leaked into card room");
    let dm = format!("{CARD}/builder-1/dm");
    let dm_turns = mork_core::views::conversation::turns(&s.state, &dm, &[], None);
    assert!(dm_turns.iter().any(|t| t.agent == archived), "archived builder-1 turn stays in its DM");
}

#[test]
fn reopen_continuation_keeps_commit_and_checks_instructions_on_intermediate_deliverable() {
    let mut s = visual_at_the_next_plan(true, false);
    outlined(&mut s, &["Engine", "Window"]);
    s.turn(BUILDER, draft());
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    s.operator(json!({"mock": {"card": CARD}})).unwrap();
    s.turn(BUILDER, draft());
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    let request = s.engine_to(CARD, "builder").pop().unwrap().text;
    assert!(request.contains("commit your changes and run the checks"), "{request}");
    assert!(!request.contains("Before a `built` that submits the card"), "{request}");
}

#[test]
fn a_held_fix_whose_join_import_failed_still_runs() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.suite(CARD, 1);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], &[]);
    assert!(!s.owed(BUILDER), "the fix request waits for the base's import");
    let ids = s.open_jobs(|p| matches!(p, Purpose::Bundle { base_in: Some(_), .. }));
    assert_eq!(ids.len(), 1, "one import; jobs {:?}", s.pending_jobs());
    s.apply(Event::JobRunning { id: ids[0].clone() });
    s.apply(Event::JobEnded { id: ids[0].clone(), end: JobEnd::Failed { words: "disk full".into() } });
    s.settle_actions();
    // The held fix request goes anyway (fac-144) and, unlike a failed head capture, a failed import doesn't hold it.
    // The failed import's engine ask also posts the orchestrator its own request, after the builder's.
    let request = |m: &mork_types::state::Message| m.kind == mork_types::state::MessageKind::Request;
    let last = s.engine_to(CARD, "builder").into_iter().rfind(request).unwrap();
    assert!(last.text.contains("couldn't be brought into its clone"), "{}", last.text);
    assert!(s.owed(BUILDER));
}

#[test]
fn stage_seats_are_sorted_by_role_then_number() {
    let mut s = Sim::new();
    start(&mut s);
    let t = s.now + 100;
    for seat in ["researcher-2", "researcher-1", "researcher-10"] {
        s.now = t;
        s.journal.push((s.now, "child.spawned".into(), Some(CARD.into()), json!({"agent": format!("{CARD}/{seat}")})));
    }
    let (stages, _) = rail(&s);
    let got: Vec<&str> = stages[0].seats.iter().map(|a| a.as_str()).collect();
    assert_eq!(got, [format!("{CARD}/researcher-1"), format!("{CARD}/researcher-2"), format!("{CARD}/researcher-10"),]);
}

#[test]
fn last_deliverable_keeps_its_recorded_pick_after_post_verify_fix_rerates_builder() {
    let mut s = round_failed(0);
    let before = place(&s.state, CARD, None, &Outside::default(), s.ctx());
    let seat = before.sessions.iter().find(|r| r.agent.as_str() == BUILDER).unwrap();
    let last_pick =
        SessionPick { label: seat.label.clone(), effort: seat.effort.clone(), difficulty: seat.difficulty.clone() };
    s.imported(CARD);
    let _fix_job = s.turn_started(BUILDER);

    let (stages, _) = rail(&s);
    let last = stages.iter().rfind(|st| st.deliverable.is_some()).unwrap();
    assert_eq!(last.deliverable.as_ref().unwrap().pick.as_ref(), Some(&last_pick));
    let after = place(&s.state, CARD, None, &Outside::default(), s.ctx());
    let live = after.sessions.iter().find(|r| r.agent.as_str() == BUILDER).unwrap();
    assert_ne!(live.difficulty, last_pick.difficulty, "builder was re-rated for post-verify Fix");
}

#[test]
fn closed_mid_work_marks_unfinished_spec_build_and_report_neutrally() {
    use mork_types::view::OverviewStageAt::{Closed, Passed, ToCome};

    let mut at_spec = Sim::new();
    start(&mut at_spec);
    at_spec.operator(json!({"close": {"card": CARD, "why": "dropped"}})).unwrap();
    let (stages, pipeline) = rail(&at_spec);
    assert_eq!(stages[0].at, Closed);
    assert_eq!(pipeline[0].at, StageAt::ToCome);

    let mut at_build = building_rated(&[("Engine", "reasoning=3.4"), ("Window", "ui=3.0"), ("Polish", "ui=2.0")]);
    at_build.turn(BUILDER, rollover(Value::Null, json!(HANDOFF)));
    at_build.take(CARD, "h1", "base1", &["src/engine.rs"]);
    let (planning, _) = at_build.turn_started_with_argv(BUILDER, &["x"]);
    finish(&mut at_build, planning, draft());
    at_build.operator(json!({"close": {"card": CARD, "why": "superseded"}})).unwrap();
    let (stages, pipeline) = rail(&at_build);
    assert_eq!(
        stages.iter().map(|st| (st.label.as_str(), st.at)).collect::<Vec<_>>(),
        [("Spec", Passed), ("Engine", Passed), ("Window", Closed), ("Polish", ToCome)]
    );
    assert_eq!(pipeline[0].at, StageAt::Passed);
    assert_eq!(pipeline[1].at, StageAt::ToCome);

    let mut at_report = Sim::new();
    at_report.board(CARD, "web");
    at_report.operator(json!({"start": {"card": CARD, "mode": "report", "difficulty": "2.0"}})).unwrap();
    at_report.settle_actions();
    at_report.operator(json!({"close": {"card": CARD, "why": "not needed"}})).unwrap();
    let (r_stages, r_pipeline) = rail(&at_report);
    assert_eq!((r_stages[0].at, r_stages[0].summary.as_str()), (Closed, "closed"));
    assert_eq!(r_pipeline[0].at, StageAt::ToCome);
}

// fac-982: the first session checks the agreed specification against the code, cuts rated deliverables, and carries no
// sparring, co-design or `next_difficulty` prompt wording.
#[test]
fn a_builders_spec_prompt_routes_its_asks_to_the_orchestrator_and_spars_nothing() {
    let mut s = Sim::new();
    start(&mut s);
    let (_, _, prompt) = s.turn_planned(BUILDER, &["x"]);
    let rule = "## Your asks\n\nRaise open work questions and blockers in your flagged hand: the engine routes each ask to the project's orchestrator";
    assert_eq!(prompt.matches(rule).count(), 1, "{prompt}");
    assert!(
        prompt.contains("This first session checks the agreed specification on the card against the code"),
        "{prompt}"
    );
    assert!(prompt.contains("`Title | Intent | Difficulty`"), "{prompt}");
    assert!(prompt.contains("approves no build and grants no reserved action"), "{prompt}");
    // Words only the removed level, sparring, co-design and `next_difficulty` prompt texts held.
    let told = "never word it as options, never end a turn for it";
    for gone in [
        "Current level:",
        "Delegation is off: before any recap",
        "gets no ask and no decision note",
        told,
        "You lead the design.",
        "This is Spec: settle the card's rough outline",
        "first deliverable's difficulty per builder topic in `next_difficulty`",
    ] {
        assert!(!prompt.contains(gone), "{gone}: {prompt}");
    }
    let ask = s.engine_to(CARD, "builder").pop().unwrap();
    assert_eq!(ask.headline, "Check the specification");
    assert!(ask.text.contains("propose a simpler alternative or recommend dropping the approach"), "{}", ask.text);
    assert!(!ask.text.contains("next_difficulty"), "{}", ask.text);

    outlined(&mut s, &["Engine", "Window"]);
    s.turn(BUILDER, draft());
    let build_req = s.engine_to(CARD, "builder").pop().unwrap();
    assert!(build_req.text.contains("`handoff`") && !build_req.text.contains("next_difficulty"), "{}", build_req.text);

    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    let rebrief = s.engine_to(CARD, "builder").pop().unwrap();
    assert!(
        rebrief.text.contains("`Title | Intent | Difficulty`") && !rebrief.text.contains("next_difficulty"),
        "{}",
        rebrief.text
    );
}

// fac-983: a deliverable's plan is its written brief-ready recap (sketch heading message), with no board commands.
#[test]
fn a_deliverable_plan_recap_keeps_its_sketch_and_message_without_a_board() {
    let mut plan = reply("brief-ready", "Plan");
    plan["hand"]["changes"] = json!(["Drop the Layers band from Card Room."]);
    plan["hand"]["code_shape"] = json!(["CardRoom.tsx removes LayersBoard."]);
    plan["hand"]["message"] = json!("Keep written plans in brief-ready.");
    let expected = "What changes\n- Drop the Layers band from Card Room.\n\nCode shape\n- CardRoom.tsx removes LayersBoard.\n\nKeep written plans in brief-ready.";

    // Non-visual deliverable records its sketch and message under the outline's approval with no board.
    let mut s = Sim::new();
    start(&mut s);
    outlined(&mut s, &["Implementation"]);
    let mut blank = reply("brief-ready", "Empty");
    blank["hand"]["message"] = json!("   ");
    s.turn(BUILDER, blank);
    assert_eq!(s.stage(CARD), Stage::Brief, "an empty plan message is refused");
    s.turn(BUILDER, plan.clone());
    let c = s.card(CARD);
    assert_eq!(c.stage, Stage::Build);
    let approved = c.plan.as_ref().and_then(|p| p.deliverables[0].approved.as_ref()).expect("auto-approved plan");
    assert_eq!(approved.text, expected);
    let row = s.journal.iter().find(|(_, k, _, _)| k == "brief.approved").expect("brief.approved row");
    assert_eq!(row.3["brief"], expected);
    let show = s.operator(json!({"card.show": {"card": CARD, "full": true}})).unwrap()["card.show"].clone();
    assert!(show.get("board").is_none() && show["deliverables"][0].get("board").is_none());

    // Visual deliverable offers its sketch and detail, then records the full plan on operator approve.
    let mut sv = Sim::new();
    sv.config.mork.vite = Some("vite".into());
    sv.board(CARD, "web");
    sv.operator(json!({"start": {"card": CARD, "visual": true, "difficulty": "3.5"}})).unwrap();
    sv.settle_actions();
    let clone = sv.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    sv.end_job(&clone, json!({}));
    sv.settle_actions();
    outlined(&mut sv, &["Implementation"]);
    sv.turn(BUILDER, plan);
    let ask = offered(&sv);
    assert!(ask.text.starts_with("Approve Implementation\n\nWhat changes\n- Drop the Layers band"));
    assert!(ask.text.contains("\n\nmock:"));
    let show_full = sv.operator(json!({"card.show": {"card": CARD, "full": true}})).unwrap()["card.show"].clone();
    assert_eq!(show_full["brief"]["message"], expected);
    assert!(
        show_full["asks"][0]["text"].as_str().is_some_and(|t| t.starts_with("Approve Implementation\n\nmock:")),
        "{}",
        show_full["asks"][0]["text"]
    );
    sv.operator(json!({"approve": {"card": CARD}})).unwrap();
    let vc = sv.card(CARD);
    let approved = vc.plan.as_ref().and_then(|p| p.deliverables[0].approved.as_ref()).expect("visual approved plan");
    assert_eq!((vc.stage, approved.text.as_str()), (Stage::Build, expected));

    // board.write and board.delete are gone from the command catalog and wire enum.
    for gone in ["board.write", "board.delete"] {
        assert!(mork_types::catalog::find(gone, true).is_none(), "{gone} left in catalog");
        let raw = json!({gone: {"card": CARD, "layer": "UI", "node": "Band"}});
        assert!(serde_json::from_value::<mork_types::Command>(raw).is_err(), "{gone} still parses");
    }
}

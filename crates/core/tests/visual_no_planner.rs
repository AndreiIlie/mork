// fac-688: visual mode on full cards: baseline step, brief mock, reopen, toggles, and prior-run inheritance.

mod common;

use common::{Sim, reply};
use mork_core::agents::reply::outcomes;
use mork_core::agents::turns;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::lifecycle::{baseline, mock};
use mork_types::ask::AskKind;
use mork_types::card::{MockStep, Stage};
use mork_types::protocol::ErrorCode;
use mork_types::reply::Outcome;
use mork_types::state::{MessageKind, Owed, Sender};
use mork_types::work::Purpose;
use mork_types::{AgentKey, JobId};
use serde_json::{Value, json};

const CARD: &str = "web-1";

fn finish_turn(s: &mut Sim, id: &JobId, reply: Value) {
    let session = SessionSeen { started: true, ..SessionSeen::default() };
    s.apply(Event::JobEnded { id: id.clone(), end: JobEnd::Finished { reply: Ok(reply), session } });
}

// why: test helper: a refused start or missing clone job is a test failure.
#[allow(clippy::unwrap_used)]
fn start_brief(s: &mut Sim, extra: Value) {
    s.config.mork.vite = Some("vite".into());
    s.board(CARD, "web");
    let mut start = json!({"card": CARD, "difficulty": "3.5"});
    if let (Some(dst), Some(src)) = (start.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    s.operator(json!({"start": start})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Brief);
}

// A `built` that submits nothing carries no review difficulty: the reply's `review` is null there.
fn unrated(headline: &str) -> Value {
    let mut r = reply("built", headline);
    r["review"] = Value::Null;
    r
}

fn recap_reply() -> Value {
    let mut r = reply("brief-ready", "The plan");
    r["hand"]["message"] = json!("- where: src\n---\nThe plan.");
    r
}

#[test]
fn preview_and_mock_ports_skip_web_and_tunnels_until_exhausted() {
    let mut s = Sim::new();
    s.config.mork.port_range = "41000-41003".into();
    s.config.mork.web_port = Some(41000);
    s.config.tunnels.insert(
        "local".into(),
        mork_types::config::TunnelConfig {
            auto_open: false,
            alias: "box".into(),
            port: 41002,
            remote_port: 41001,
            url: "http://localhost:41002".into(),
        },
    );
    start_brief(&mut s, json!({"visual": true}));
    let card = s.card(CARD);
    assert_eq!(card.port, Some(41001));
    assert_eq!(card.mock.and_then(|m| m.port), Some(41003));

    s.board("web-2", "web");
    assert!(s.operator(json!({"start": {"card": "web-2", "difficulty": "3.5"}})).is_ok());
    assert_eq!(s.card("web-2").port, None);
}

fn mock_offer_reply() -> Value {
    let mut r = reply("brief-ready", "Mock ready");
    r["hand"]["message"] = json!("Mock ready at http://web-1.localhost:41001/");
    r
}

fn request_headlines(s: &Sim) -> Vec<String> {
    s.engine_to(CARD, "builder").into_iter().filter(|m| m.kind == MessageKind::Request).map(|m| m.headline).collect()
}

// why: test helper: a missing expected ask is a test failure.
#[allow(clippy::unwrap_used)]
fn open_ask(s: &Sim, kind: AskKind) -> &mork_types::ask::Ask {
    s.state.asks.values().find(|a| a.open && a.kind == kind).unwrap()
}

fn spawn_baseline(s: &mut Sim, builder: &str) {
    let baseline_turn = s.turn_started(builder);
    assert!(s.state.jobs[&baseline_turn].stdin.contains("## The baseline"));
    assert!(
        s.cmd(
            Sender::Agent(builder.to_owned().into()),
            json!({"spawn": {"card": CARD, "role": "baseline", "task": "Reproduce the page", "difficulty": "3.5"}}),
        )
        .is_ok()
    );
    let base_seat = format!("{CARD}/baseline-1");
    assert!(s.owed(&base_seat), "baseline seat must run while builder is mid-turn during Baseline");
    let base_job = s.turn_started(&base_seat);
    let prompt = &s.state.jobs[&base_job].stdin;
    assert!(prompt.contains("# The baseline seat\n") && prompt.contains("## Verification and the merge queue\n"));
    assert!(!prompt.contains("## A card's life\n"));
    finish_turn(s, &baseline_turn, reply("working", "Spawned baseline"));
    finish_turn(s, &base_job, unrated("Baseline reproduced"));
}

fn assert_visual_plan_stays_operators(s: &mut Sim, builder: &str) {
    let ask = open_ask(s, AskKind::ApproveBrief);
    assert_eq!(ask.place.as_str(), CARD);
    assert!(ask.text.contains("mock:"), "approve-brief ask must include mock link: {}", ask.text);
    assert!(!ask.given, "visual plan ask must never be auto-given");
    let refused = s.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}}));
    assert!(matches!(refused, Err(e) if e.code == ErrorCode::Buzz));
    assert!(s.operator(json!({"approve": {"card": CARD}})).is_ok());
    assert_eq!(s.stage(CARD), Stage::Build);
    assert_eq!(s.card(CARD).mock.map(|m| m.step), Some(MockStep::Approved));
    assert!(s.owed(builder));
}

#[test]
fn visual_runs_baseline_then_brief_and_operators_approve() {
    let mut s = Sim::new();
    let builder = format!("{CARD}/builder");
    start_brief(&mut s, json!({"visual": true, "delegated": true}));

    assert!(!s.state.agents.contains_key(format!("{CARD}/planner").as_str()));
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Baseline);
    assert_eq!(request_headlines(&s), vec![baseline::HEADLINE]);
    assert!(!outcomes(&s.state, &s.state.agents[builder.as_str()]).contains(&Outcome::BriefReady));

    spawn_baseline(&mut s, &builder);
    s.turn(&builder, unrated("Baseline done"));
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Open);
    assert!(!s.state.agents.contains_key(format!("{CARD}/baseline-1").as_str()));
    assert_eq!(request_headlines(&s), vec![baseline::HEADLINE, "Agree the specification"]);
    assert!(outcomes(&s.state, &s.state.agents[builder.as_str()]).contains(&Outcome::BriefReady));

    s.outline(CARD);
    let brief_turn = s.turn_started(&builder);
    let brief_prompt = &s.state.jobs[&brief_turn].stdin;
    assert!(brief_prompt.contains("## The mock"));
    assert!(brief_prompt.contains("Edit no tracked repository files before approval"));
    assert!(!brief_prompt.contains("Write, edit and commit nothing before approval"));
    finish_turn(&mut s, &brief_turn, recap_reply());
    assert_visual_plan_stays_operators(&mut s, &builder);
}

fn approve_visual(s: &mut Sim, builder: &str) {
    start_brief(s, json!({"visual": true}));
    s.turn(builder, unrated("No existing page"));
    s.recap(CARD, recap_reply());
    assert!(s.operator(json!({"approve": {"card": CARD}})).is_ok());
}

fn assert_offer_retracted_and_approved(s: &mut Sim, builder: &str) {
    let ask = open_ask(s, AskKind::Mock);
    assert_eq!(ask.place.as_str(), CARD);
    assert!(ask.text.contains("comment in its room"));
    assert!(s.card(CARD).mock.is_some_and(|m| m.offered));

    assert!(s.operator(json!({"say": {"place": CARD, "text": "Tighten the header spacing"}})).is_ok());
    let next = s.turn_started(builder);
    assert!(s.card(CARD).mock.is_some_and(|m| !m.offered));
    let refused = s.operator(json!({"approve": {"card": CARD}}));
    assert!(matches!(refused, Err(e) if e.message.contains("its builder offers it")));

    finish_turn(s, &next, mock_offer_reply());
    assert!(s.operator(json!({"approve": {"card": CARD}})).is_ok());
    assert_eq!(s.card(CARD).mock.map(|m| m.step), Some(MockStep::Approved));
    assert!(s.engine_to(CARD, "builder").iter().any(|m| m.headline == "Continue the build"));
}

#[test]
fn reopened_mock_on_card_uses_builder_in_card_room() {
    let mut s = Sim::new();
    let builder = format!("{CARD}/builder");
    approve_visual(&mut s, &builder);

    let pre_reopen = s.turn_started(&builder);
    s.operator(json!({"mock": {"card": CARD}})).unwrap();
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Open);
    finish_turn(&mut s, &pre_reopen, reply("built", "Finished old build turn"));
    assert!(!s.card(CARD).gates.built_pending);
    assert!(s.engine_to(CARD, "builder").iter().any(|m| m.text.contains("The mock is still open")));

    assert!(s.owed(&builder), "builder must not be held by mock::holds");
    assert!(outcomes(&s.state, &s.state.agents[builder.as_str()]).contains(&Outcome::BriefReady));
    let first = s.turn_started(&builder);
    assert!(s.state.jobs[&first].stdin.contains("Edit no tracked repository files"));
    finish_turn(&mut s, &first, reply("built", "Tried to submit while mock open"));
    assert!(matches!(s.state.agents[builder.as_str()].owed, Some(Owed::Correction { .. })));

    s.turn(&builder, mock_offer_reply());
    assert_offer_retracted_and_approved(&mut s, &builder);
}

#[test]
fn reopened_mock_refuses_empty_offer_and_holds_builder_dm() {
    let mut s = Sim::new();
    let builder = format!("{CARD}/builder");
    approve_visual(&mut s, &builder);

    let dm = format!("{CARD}/builder/dm");
    s.operator(json!({"say": {"place": dm, "text": "Check the DM"}})).unwrap();
    let dm_job = s.turn_started(&dm);
    s.operator(json!({"mock": {"card": CARD}})).unwrap();
    assert!(mock::holds(&s.state, &s.state.agents[dm.as_str()]));
    let dm_plan = turns::plan(&s.state, &AgentKey::new(&dm), s.ctx(), false);
    assert!(dm_plan.is_none());

    let mut empty = reply("brief-ready", "Empty offer");
    empty["hand"]["message"] = json!("   ");
    s.turn(&builder, empty);
    assert!(matches!(s.state.agents[builder.as_str()].owed, Some(Owed::Correction { .. })));
    assert!(!s.card(CARD).mock.unwrap().offered);

    finish_turn(&mut s, &dm_job, reply("working", "Answered DM"));
    s.operator(json!({"say": {"place": dm, "text": "Follow up in DM"}})).unwrap();
    assert!(!s.owed(&dm), "builder DM seat must wait while the reopened mock is open");
    let dm_plan = turns::plan(&s.state, &AgentKey::new(&dm), s.ctx(), false).unwrap();
    assert!(dm_plan.prompt.contains("The card's room builder makes and offers the mock"));
    assert!(!dm_plan.prompt.contains("Offer the mock with its link"));
}

#[test]
fn visual_toggles_and_prior_inheritance_work_on_cards() {
    let mut s = Sim::new();
    let builder = format!("{CARD}/builder");
    start_brief(&mut s, json!({}));
    let in_flight = s.turn_started(&builder);

    s.operator(json!({"visual": {"card": CARD}})).unwrap();
    assert!(s.card(CARD).visual);
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Baseline);
    finish_turn(&mut s, &in_flight, recap_reply());
    assert!(!s.card(CARD).recap, "recap from turn before baseline must be withheld");

    s.turn(&builder, unrated("Baseline done"));
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Open);
    assert!(s.engine_to(CARD, "builder").iter().any(|m| m.headline == "The baseline is ready"));

    s.operator(json!({"close": {"card": CARD, "why": "restart"}})).unwrap();
    for id in s.open_jobs(|p| matches!(p, Purpose::Bundle { .. })) {
        s.end_job(&id, json!({}));
    }
    s.settle_actions();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    assert!(s.card(CARD).visual, "a later run inherits prior visual mode");
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Baseline);

    s.operator(json!({"visual": {"card": CARD, "off": true}})).unwrap();
    assert!(!s.card(CARD).visual);
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Skipped);
    let last = s.engine_to(CARD, "builder").into_iter().rfind(|m| m.kind == MessageKind::Request).unwrap();
    assert_eq!(last.headline, "Agree the specification");
    assert!(last.text.contains("specification at brief and after approval"));
}

#[test]
fn builder_waits_for_unsettled_baseline_job_once_mock_opens() {
    let mut s = Sim::new();
    let builder = format!("{CARD}/builder");
    start_brief(&mut s, json!({"visual": true}));
    let turn = s.turn_started(&builder);
    s.cmd(
        Sender::Agent(builder.clone().into()),
        json!({"spawn": {"card": CARD, "role": "baseline", "task": "Reproduce the page", "difficulty": "3.5"}}),
    )
    .unwrap();
    let base_job = s.turn_started(&format!("{CARD}/baseline-1"));
    finish_turn(&mut s, &turn, unrated("Ended baseline early"));

    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Open);
    assert!(baseline::waits(&s.state, &s.state.agents[builder.as_str()]));
    assert!(!s.owed(&builder));

    finish_turn(&mut s, &base_job, unrated("Finished late"));
    assert!(!baseline::waits(&s.state, &s.state.agents[builder.as_str()]));
    assert!(s.owed(&builder));
}

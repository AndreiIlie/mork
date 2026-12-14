// fac-688, fac-916: visual mode on full cards: brief mock, reopen, toggles, and prior-run inheritance.

mod common;

use common::{Sim, reply};
use mork_core::agents::reply::outcomes;
use mork_core::agents::turns;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::lifecycle::mock;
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

fn recap_reply() -> Value {
    let mut r = reply("brief-ready", "The plan");
    r["hand"]["message"] = json!("- where: src\n---\nThe plan.");
    r
}

#[test]
fn preview_and_mock_ports_skip_occupied_and_reserved_ports_until_exhausted() {
    let mut s = Sim::new();
    s.config.mork.port_range = "41000-41004".into();
    s.config.mork.web_port = Some(41000);
    s.unavailable_ports.insert(41001);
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
    assert_eq!(card.port, Some(41003));
    assert_eq!(card.mock.and_then(|m| m.port), Some(41004));

    s.board("web-2", "web");
    assert!(s.operator(json!({"start": {"card": "web-2", "difficulty": "3.5"}})).is_ok());
    assert_eq!(s.card("web-2").port, None);
}

#[test]
fn brief_approval_keeps_its_identity_when_the_mock_moves_or_runs_out_of_ports() {
    let mut s = Sim::new();
    s.config.mork.port_range = "41000-41003".into();
    s.unavailable_ports.insert(41002);
    start_brief(&mut s, json!({"visual": true}));
    let old = "http://web-1.localhost:41001/";
    let new = "http://web-1.localhost:41003/";
    let mut recap = recap_reply();
    recap["hand"]["message"] = json!(format!("Ready to approve. Mock at {old}"));
    s.recap(CARD, recap);
    let before = open_ask(&s, AskKind::ApproveBrief).clone();
    let history = s.state.messages.clone();
    let collision = |port| Event::MockPortCollision { card: CARD.into(), port };

    s.apply(collision(41001));
    let ask = open_ask(&s, AskKind::ApproveBrief);
    assert_eq!(*ask, mork_types::ask::Ask { text: before.text.replace(old, new), ..before.clone() });
    assert!(s.card(CARD).draft.unwrap().contains(new));
    assert!(s.state.messages.starts_with(&history));
    assert!(s.state.messages.last().unwrap().text.contains(new));
    assert!(s.apply(collision(41001)).changes.is_empty());

    s.unavailable_ports.insert(41001);
    s.apply(collision(41003));
    let ask = open_ask(&s, AskKind::ApproveBrief);
    assert_eq!(*ask, mork_types::ask::Ask { text: before.text.split("\n\nmock:").next().unwrap().into(), ..before });
    let card = s.card(CARD);
    assert!(card.recap && mock::briefing(&card));
    assert_eq!(card.mock.unwrap().port, None);
    assert!(!card.draft.unwrap().contains(new));
    assert!(s.state.messages.last().unwrap().text.contains("no port in the configured range is available"));
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    let turn = s.turn_started(&format!("{CARD}/builder"));
    assert!(s.state.jobs[&turn].stdin.starts_with("Current mock for web-1. No port in the configured range"));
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
fn visual_brief_opens_its_mock_at_once_and_operators_approve() {
    let mut s = Sim::new();
    let builder = format!("{CARD}/builder");
    start_brief(&mut s, json!({"visual": true}));

    assert!(!s.state.agents.contains_key(format!("{CARD}/planner").as_str()));
    let card = s.card(CARD);
    assert_eq!(card.mock.unwrap().step, MockStep::Open);
    assert!(mock::writes(&card), "the builder writes the mock from the brief's start");
    assert_eq!(request_headlines(&s), vec!["Check the specification"]);
    let agree = s.engine_to(CARD, "builder").pop().unwrap().text;
    assert!(agree.contains("its mock is open in your clone's `.git/mork-mock/`"), "{agree}");
    let rule = "Settle the technical questions first, then make the shared mock yourself";
    assert!(!agree.contains(rule), "{agree}");
    let offered = outcomes(&s.state, &s.state.agents[builder.as_str()]);
    assert!(offered.contains(&Outcome::BriefReady) && !offered.contains(&Outcome::Built));
    let spawn = json!({"spawn": {"card": CARD, "role": "baseline", "task": "Reproduce the page", "difficulty": "3.5"}});
    assert!(s.cmd(Sender::Agent(builder.clone().into()), spawn).is_err(), "no baseline seat is spawned");

    s.outline(CARD);
    let brief_turn = s.turn_started(&builder);
    let brief_prompt = &s.state.jobs[&brief_turn].stdin;
    assert!(brief_prompt.contains("## The mock"));
    assert_eq!(brief_prompt.matches(rule).count(), 1);
    assert!(brief_prompt.contains("Edit no tracked repository files in the first session"));
    assert!(!brief_prompt.contains("Write, edit and commit nothing in the first session"));
    finish_turn(&mut s, &brief_turn, common::outline_recap());
    // A visual card's outline is the operator's alone to approve too, and its approve leaves the mock open (fac-964).
    let ask = open_ask(&s, AskKind::ApproveBrief);
    assert!(ask.text.starts_with("Approve the outline") && ask.text.contains("mock:") && !ask.given, "{}", ask.text);
    let refused = s.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}}));
    assert!(matches!(refused, Err(e) if e.code == ErrorCode::Buzz));
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert_eq!((s.stage(CARD), s.card(CARD).mock.map(|m| m.step)), (Stage::Brief, Some(MockStep::Open)));
    s.draw(CARD, "The plan.");
    s.turn(&builder, recap_reply());
    assert_visual_plan_stays_operators(&mut s, &builder);
}

fn approve_visual(s: &mut Sim) {
    start_brief(s, json!({"visual": true}));
    s.recap(CARD, recap_reply());
    assert!(s.operator(json!({"approve": {"card": CARD}})).is_ok());
}

#[test]
fn a_review_researcher_sees_the_current_approved_mock_before_its_task() {
    let mut s = Sim::new();
    s.config.mork.port_range = "41000-41010".into();
    approve_visual(&mut s);
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let review = s.review_card(CARD);
    let old = "http://web-1.localhost:41001/";
    let task = format!("Inspect the approved mock at {old}");
    let spawn = json!({"spawn": {"card": review, "role": "researcher", "task": task, "difficulty": "code=3.0"}});
    s.turn_sending(&format!("{review}/foreman"), &[spawn], reply("working", "Research requested"));

    s.apply(Event::MockPortCollision { card: CARD.into(), port: 41001 });
    let port = s.card(CARD).mock.and_then(|m| m.port).unwrap();
    assert_ne!(port, 41001);
    let (_, prompt) = s.turn_started_with_argv(&format!("{review}/researcher-1"), &["x"]);
    assert!(prompt.starts_with(&format!("Current mock for {CARD}. Use http://{CARD}.localhost:{port}/ to render it.")));
    assert!(prompt.contains(&task));
}

fn assert_offer_retracted_and_approved(s: &mut Sim, builder: &str, url: &str) {
    let ask = open_ask(s, AskKind::Mock);
    assert_eq!(ask.place.as_str(), CARD);
    assert!(ask.text.contains("comment in its room"));
    assert!(s.card(CARD).mock.is_some_and(|m| m.offered));

    assert!(s.operator(json!({"say": {"place": CARD, "text": "Tighten the header spacing"}})).is_ok());
    let next = s.turn_started(builder);
    assert!(s.state.jobs[&next].stdin.starts_with(&format!("Current mock for {CARD}. Use {url}")));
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
    s.config.mork.port_range = "41000-41002".into();
    let builder = format!("{CARD}/builder");
    approve_visual(&mut s);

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
    let ask = open_ask(&s, AskKind::Mock).id.clone();
    s.apply(Event::MockPortCollision { card: CARD.into(), port: 41001 });
    let url = "http://web-1.localhost:41002/";
    assert_eq!(open_ask(&s, AskKind::Mock).id, ask);
    assert!(open_ask(&s, AskKind::Mock).text.contains(url));
    assert!(s.card(CARD).draft.unwrap().contains(url));
    assert_offer_retracted_and_approved(&mut s, &builder, url);
}

#[test]
fn reopened_mock_refuses_empty_offer_and_holds_builder_dm() {
    let mut s = Sim::new();
    let builder = format!("{CARD}/builder");
    approve_visual(&mut s);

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
    s.outline(CARD);
    let in_flight = s.turn_started(&builder);

    s.operator(json!({"visual": {"card": CARD}})).unwrap();
    assert!(s.card(CARD).visual);
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Open);
    assert!(s.engine_to(CARD, "builder").iter().any(|m| m.headline == "The mock is open"));
    finish_turn(&mut s, &in_flight, common::outline_recap());
    assert!(!s.card(CARD).recap, "recap from a turn begun before the mock opened must be withheld");
    assert!(s.engine_to(CARD, "builder").iter().any(|m| m.headline == "recap not offered: the mock first"));
    s.turn(&builder, common::outline_recap());
    assert!(s.card(CARD).recap, "a turn that read the opened mock recaps");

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
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Open);

    s.operator(json!({"visual": {"card": CARD, "off": true}})).unwrap();
    assert!(!s.card(CARD).visual);
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Skipped);
    let last = s.engine_to(CARD, "builder").into_iter().rfind(|m| m.kind == MessageKind::Request).unwrap();
    assert_eq!(last.headline, "Check the specification");
    assert!(last.text.contains("This first session checks it against the code"));
}

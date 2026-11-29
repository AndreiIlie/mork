// fac-670: closing turns keep the session's effort, skip cold seats, run for warm seats at card end, and
// expose cache expiry to views.

// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply};
use mork_core::agents::cache;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::views::{outside::Outside, place::place, screen::screen};
use mork_types::state::Agent;
use mork_types::view::CacheState;
use mork_types::work::Purpose;
use mork_types::{AgentKey, JobId};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const FOREMAN: &str = "web-1/foreman";

fn agent(s: &Sim, key: &str) -> Agent {
    s.state.agents.get(&AgentKey::new(key)).cloned().unwrap_or_else(|| panic!("no agent {key}"))
}

fn finish_with_tools(s: &mut Sim, id: &JobId, reply: Value) {
    let session = SessionSeen { started: true, tools: true, answered: true, ..SessionSeen::default() };
    s.apply(Event::JobEnded { id: id.clone(), end: JobEnd::Finished { reply: Ok(reply), session } });
}

fn run_with_tools(s: &mut Sim, key: &str, reply: Value) {
    let id = s.turn_started(key);
    finish_with_tools(s, &id, reply);
}

#[test]
fn cold_seat_at_card_end_skips_closing_turn() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.state.agents.get_mut(FOREMAN).unwrap().last_turn_ms = Some(s.now);
    s.now += cache::CLAUDE_MS + 1000;
    s.operator(json!({"close": {"card": CARD, "why": "Done."}})).unwrap();
    assert!(!s.state.agents.contains_key(&AgentKey::new(FOREMAN)), "cold removed seat goes immediately");

    // Report card ended (`done`, remove = false): cold seat stays without retiring.
    let mut s = Sim::new();
    s.board("web-2", "web");
    s.operator(json!({"start": {"card": "web-2", "mode": "report"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == "web-2"))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    for _ in 0..3 {
        run_with_tools(&mut s, "web-2/foreman", reply("working", "Step"));
        s.operator(json!({"say": {"place": "web-2", "text": "More."}})).unwrap();
    }
    s.now += cache::CODEX_MS + 1000;
    s.operator(json!({"done": {"card": "web-2"}})).unwrap();
    let f = agent(&s, "web-2/foreman");
    assert!(f.retiring.is_none(), "cold kept seat skips closing turn");
}

#[test]
fn last_turn_ms_stamps_only_model_turns_clears_on_fresh_and_round_trips() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();

    // First turn fails before starting a session: last_turn_ms remains None.
    let id = s.turn_started(FOREMAN);
    s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: "boom".into() } });
    assert_eq!(agent(&s, FOREMAN).last_turn_ms, None);

    // Turn reaches the model: last_turn_ms is stamped and survives serde round trip.
    s.operator(json!({"resume": {"agent": FOREMAN}})).unwrap();
    run_with_tools(&mut s, FOREMAN, reply("working", "Ran"));
    let stamped = agent(&s, FOREMAN).last_turn_ms.expect("stamped on completed turn");
    let raw = serde_json::to_string(&agent(&s, FOREMAN)).unwrap();
    let back: Agent = serde_json::from_str(&raw).unwrap();
    assert_eq!(back.last_turn_ms, Some(stamped));

    // Cold seat fails immediately without answering or tools: last_turn_ms does not advance.
    s.now += cache::CLAUDE_MS + 1000;
    s.operator(json!({"say": {"place": CARD, "text": "Wake."}})).unwrap();
    let id = s.turn_started(FOREMAN);
    let failed = JobEnd::Finished { reply: Err("limit".into()), session: SessionSeen::default() };
    s.apply(Event::JobEnded { id, end: failed });
    assert_eq!(agent(&s, FOREMAN).last_turn_ms, Some(stamped), "immediate failure does not warm a cold seat");

    // `fresh` clears last_turn_ms.
    s.operator(json!({"fresh": {"agent": FOREMAN}})).unwrap();
    assert_eq!(agent(&s, FOREMAN).last_turn_ms, None);
}

#[test]
fn views_report_cache_state_and_waiting_hand_cold_at() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();

    let outside = Outside::default();
    let pv = place(&s.state, CARD, None, &outside, s.ctx());
    let row = pv.sessions.iter().find(|r| r.agent.as_str() == FOREMAN).unwrap();
    assert_eq!(row.cache, None, "no cache status before a first turn");

    // Running turn shows CacheState::Running.
    let id = s.turn_started(FOREMAN);
    let pv = place(&s.state, CARD, None, &outside, s.ctx());
    let row = pv.sessions.iter().find(|r| r.agent.as_str() == FOREMAN).unwrap();
    assert_eq!(row.cache, Some(CacheState::Running));

    // Idle with an open ask shows Idle { cold_at_ms } in Context and cold_at_ms on HandView.
    let mut ask = reply("working", "Question");
    ask["hand"]["message"] = json!("Proceed?");
    ask["hand"]["ask"] = json!(true);
    finish_with_tools(&mut s, &id, ask);
    let expected = agent(&s, FOREMAN).last_turn_ms.unwrap() + cache::CLAUDE_MS;

    let pv = place(&s.state, CARD, None, &outside, s.ctx());
    let row = pv.sessions.iter().find(|r| r.agent.as_str() == FOREMAN).unwrap();
    assert_eq!(row.cache, Some(CacheState::Idle { cold_at_ms: expected }));

    let sv = screen(&s.state, &outside, s.ctx());
    let hand = sv.hands.iter().find(|h| h.place.as_str() == CARD).unwrap();
    assert_eq!(hand.cold_at_ms, Some(expected), "waiting seat's hand carries cold_at_ms");
}

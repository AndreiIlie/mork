// fac-509: resuming a failed turn runs a fresh turn on today's news, each item read once.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use common::{Sim, reply};
use mork_core::decide::{Event, JobEnd};
use mork_types::CardId;
use mork_types::card::Stage;
use mork_types::state::Owed;
use mork_types::work::Purpose;
use serde_json::json;

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";

#[test]
fn resumed_failed_turn_reads_later_news_and_the_next_turn_none_again() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let id = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&id, json!({}));
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Brief);
    s.turn(BUILDER, reply("working", "Reading"));

    s.operator(json!({"say": {"place": CARD, "text": "Join request."}})).unwrap();
    let (id, failed) = s.turn_started_with_argv(BUILDER, &["x"]);
    assert!(failed.contains("Join request."));
    s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: "bwrap: no clone".into() } });

    // Announced after the failure, waking nobody: the old prompt lacks it.
    let mut edited = s.state.board[&CardId::new(CARD)].clone();
    edited.title = "Later announcement.".into();
    s.apply(Event::BoardsRead { cards: vec![edited], prefixes: BTreeMap::new() });
    assert!(!s.owed(BUILDER), "the announcement must not wake the errored seat");
    s.operator(json!({"resume": {"agent": BUILDER}})).unwrap();
    assert!(matches!(s.state.agents[BUILDER].owed, Some(Owed::Wake)));
    let (id, resumed) = s.turn_started_with_argv(BUILDER, &["x"]);
    assert!(resumed.contains("Join request."), "the failed turn's news is given back");
    assert!(resumed.contains("Later announcement."), "the resumed turn reads news posted since");
    let session = mork_core::decide::SessionSeen { started: true, ..Default::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply("working", "Joined")), session } });

    s.operator(json!({"say": {"place": CARD, "text": "Next words."}})).unwrap();
    let (_, next) = s.turn_started_with_argv(BUILDER, &["x"]);
    assert!(next.contains("Next words."));
    assert!(!next.contains("Join request."), "news already read is not given again");
}

#[test]
fn only_a_cut_turns_retry_names_the_job_it_reruns() {
    use mork_core::decide::SessionSeen;
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let id = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&id, json!({}));
    s.settle_actions();
    s.turn(BUILDER, reply("working", "Reading"));

    s.operator(json!({"say": {"place": CARD, "text": "Join request."}})).unwrap();
    let cut = s.turn_started(BUILDER);
    s.apply(Event::JobEnded { id: cut.clone(), end: JobEnd::Cut { session: SessionSeen::default() } });
    let Some(Owed::Retry { retries, .. }) = &s.state.agents[BUILDER].owed else { panic!("a cut turn owes its retry") };
    assert_eq!(retries.as_ref(), Some(&cut));
    let key = mork_types::AgentKey::new(BUILDER);
    let plan = mork_core::agents::turns::plan(&s.state, &key, s.ctx(), false).unwrap();
    assert_eq!(plan.retry_of, Some(cut));

    // A retry after a usage limit is a turn of its own to the door.
    let id = s.turn_started(BUILDER);
    let reset = (s.now + 30 * 60_000) / 1000;
    let session = SessionSeen { limit_reached: true, limit_reset: Some(reset), ..SessionSeen::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("rate limit".into()), session } });
    let Some(Owed::Retry { retries, .. }) = &s.state.agents[BUILDER].owed else { panic!("a limit owes a retry") };
    assert_eq!(*retries, None);
}

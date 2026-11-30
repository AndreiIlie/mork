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
const FOREMAN: &str = "web-1/foreman";

#[test]
fn resumed_failed_turn_reads_later_news_and_the_next_turn_none_again() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "model": "claude-opus-5-5", "effort": "xhigh"}})).unwrap();
    s.settle_actions();
    let id = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&id, json!({}));
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Brief);
    s.turn(FOREMAN, reply("working", "Reading"));

    s.operator(json!({"say": {"place": CARD, "text": "Join request."}})).unwrap();
    let (id, failed) = s.turn_started_with_argv(FOREMAN, &["x"]);
    assert!(failed.contains("Join request."));
    s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: "bwrap: no clone".into() } });

    // Announced after the failure, waking nobody: the old prompt lacks it.
    let mut edited = s.state.board[&CardId::new(CARD)].clone();
    edited.title = "Later announcement.".into();
    s.apply(Event::BoardsRead { cards: vec![edited], prefixes: BTreeMap::new() });
    assert!(!s.owed(FOREMAN), "the announcement must not wake the errored seat");
    s.operator(json!({"resume": {"agent": FOREMAN}})).unwrap();
    assert!(matches!(s.state.agents[FOREMAN].owed, Some(Owed::Wake)));
    let (id, resumed) = s.turn_started_with_argv(FOREMAN, &["x"]);
    assert!(resumed.contains("Join request."), "the failed turn's news is given back");
    assert!(resumed.contains("Later announcement."), "the resumed turn reads news posted since");
    let session = mork_core::decide::SessionSeen { started: true, ..Default::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply("working", "Joined")), session } });

    s.operator(json!({"say": {"place": CARD, "text": "Next words."}})).unwrap();
    let (_, next) = s.turn_started_with_argv(FOREMAN, &["x"]);
    assert!(next.contains("Next words."));
    assert!(!next.contains("Join request."), "news already read is not given again");
}

// fac-590: resuming a card wakes each live seat whose open `blocked` ask `resume <card>` closes.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply};
use mork_types::ask::AskKind;
use mork_types::card::Stage;
use mork_types::state::{AgentStatus, MessageKind, Owed};
use mork_types::work::Purpose;
use serde_json::json;

const CARD: &str = "web-1";

fn start_brief(s: &mut Sim) {
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let id = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&id, json!({}));
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Brief);
}

fn open_blocked(s: &Sim, card: &str) -> usize {
    s.state.asks.values().filter(|a| a.open && a.kind == AskKind::Blocked && a.card.as_deref() == Some(card)).count()
}

fn resumed_requests(s: &Sim, place: &str, to: &str) -> usize {
    s.engine_to(place, to).into_iter().filter(|m| m.kind == MessageKind::Request && m.headline == "Resumed").count()
}

#[test]
fn resume_wakes_builder_at_brief_and_build() {
    let mut s = Sim::new();
    start_brief(&mut s);
    let builder = format!("{CARD}/builder");

    let mut blk = reply("blocked", "Need spec");
    blk["hand"]["message"] = json!("Clarify requirement");
    blk["hand"]["ask"] = json!(true);
    s.turn(&builder, blk);
    assert_eq!(open_blocked(&s, CARD), 1);
    assert!(!s.owed(&builder));

    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    assert_eq!(open_blocked(&s, CARD), 0);
    assert!(s.owed(&builder), "resumed blocked builder must be owed a turn");
    assert_eq!(resumed_requests(&s, CARD, "builder"), 1);

    let mut recap = reply("brief-ready", "The plan");
    recap["hand"]["message"] = json!("- module: src\n---\nThe plan.");
    s.recap(CARD, recap);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Build);

    let mut build_blk = reply("blocked", "Missing tool");
    build_blk["hand"]["message"] = json!("Install tool");
    build_blk["hand"]["ask"] = json!(true);
    s.turn(&builder, build_blk);
    // A writable turn's end is captured before the builder's next turn may start.
    s.take(CARD, "h1", "base1", &["src/a.rs"]);
    assert_eq!(open_blocked(&s, CARD), 1);
    assert!(!s.owed(&builder));

    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    assert_eq!(open_blocked(&s, CARD), 0);
    assert!(s.owed(&builder), "resumed blocked builder at build must be owed a turn");
    assert_eq!(resumed_requests(&s, CARD, "builder"), 2);
}

#[test]
fn resume_does_not_double_wake_blocked_seat_already_owed_a_turn() {
    let mut s = Sim::new();
    start_brief(&mut s);
    let builder = format!("{CARD}/builder");

    let mut blk = reply("blocked", "Blocked");
    blk["hand"]["message"] = json!("Need help");
    blk["hand"]["ask"] = json!(true);
    s.turn(&builder, blk);
    assert_eq!(open_blocked(&s, CARD), 1);

    // An errored seat with a saved prompt is owed a fresh turn by `seats::resumed` (fac-509).
    let a = s.state.agents.get_mut(builder.as_str()).unwrap();
    a.status = AgentStatus::Error { words: "boom".into() };
    a.last_prompt = Some("previous prompt".into());

    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    assert_eq!(open_blocked(&s, CARD), 0);
    let a = &s.state.agents[builder.as_str()];
    assert!(matches!(a.owed, Some(Owed::Wake)), "error seat should get a fresh turn");
    assert!(!a.wake_after, "already-owed seat must not get an extra wake_after");
    assert_eq!(resumed_requests(&s, CARD, "builder"), 0, "no extra Resumed message when retry is already owed");
}

#[test]
fn resume_wakes_blocked_seat_with_stale_wake_after() {
    let mut s = Sim::new();
    start_brief(&mut s);
    let builder = format!("{CARD}/builder");

    let mut blk = reply("blocked", "Blocked");
    blk["hand"]["message"] = json!("Need help");
    blk["hand"]["ask"] = json!(true);
    s.turn(&builder, blk);
    assert_eq!(open_blocked(&s, CARD), 1);

    // `stop --agent` clears `owed` without clearing `wake_after`, which cannot launch a turn on its own.
    let a = s.state.agents.get_mut(builder.as_str()).unwrap();
    a.wake_after = true;

    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    assert_eq!(open_blocked(&s, CARD), 0);
    assert!(s.owed(&builder), "stale wake_after must not suppress waking a resumed blocked seat");
    assert!(!s.state.agents[builder.as_str()].wake_after, "stale wake_after must be cleared when waking");
    assert_eq!(resumed_requests(&s, CARD, "builder"), 1);

    s.turn(&builder, reply("working", "Continuing"));
    assert!(!s.owed(&builder), "settling the resumed turn must not queue a second turn");
}

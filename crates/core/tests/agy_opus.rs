// fac-661: Opus 5.5 on agy, unnamed-CLI tie-break, per-model efforts, pool notices and group-scoped quota waits.

// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::Sim;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::PlaceId;
use mork_types::config::{AGY_3P_BUCKET, Cli, Effort, OPUS};
use mork_types::state::AgentStatus;
use mork_types::usage::Limit;
use serde_json::json;

const CARD: &str = "web-1";
const FOREMAN: &str = "web-1/foreman";

fn limit(bucket: &str, window: &str, resets_at: i64, reached: bool, seen_ms: i64) -> Limit {
    Limit {
        cli: Cli::Agy,
        account: None,
        bucket: bucket.into(),
        window: window.into(),
        percent: Some(if reached { 100 } else { 10 }),
        resets_at: Some(resets_at),
        reached,
        seen_ms,
    }
}

#[test]
fn agy_opus_picks_at_high_refuses_xhigh_and_unnamed_cli_stays_claude() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.operator(json!({"pick": {"agent": FOREMAN, "model": "opus", "effort": "high"}})).unwrap();
    let picked = s.state.agents[FOREMAN].pending.as_ref().expect("foreman pick pending");
    assert_eq!((picked.cli, picked.model.as_str(), picked.effort), (Cli::Claude, OPUS, Effort::High));

    s.operator(json!({"pick": {"agent": FOREMAN, "cli": "agy", "model": OPUS, "effort": "high"}})).unwrap();
    let agy = s.state.agents[FOREMAN].pending.as_ref().expect("agy pick pending");
    assert_eq!((agy.cli, agy.model.as_str(), agy.effort), (Cli::Agy, OPUS, Effort::High));

    let err =
        s.operator(json!({"pick": {"agent": FOREMAN, "cli": "agy", "model": OPUS, "effort": "xhigh"}})).unwrap_err();
    assert!(err.message.contains("takes no `xhigh`") && err.message.contains("low, medium or high"), "{}", err.message);
}

#[test]
fn agy_reached_notices_name_both_pools_and_resetless_wait_filters_by_group() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.operator(json!({"pick": {"agent": FOREMAN, "cli": "agy", "model": OPUS, "effort": "high"}})).unwrap();
    let gemini_reset = s.now / 1000 + 3600;
    let third_party_reset = s.now / 1000 + 7200;

    s.apply(Event::LimitsSeen {
        limits: vec![limit("account", "5h", gemini_reset, true, s.now)],
        at: None,
        whole: Some(Cli::Agy),
    });
    let main = s.messages(PlaceId::new("main").as_str());
    assert!(main.last().unwrap().text.contains("agy gemini 5h"), "{}", main.last().unwrap().text);

    // An Opus seat rejected without a reset ignores the reached Gemini window and falls back to +60s.
    let id = s.turn_started(FOREMAN);
    let session = SessionSeen { started: true, limit_reached: true, ..SessionSeen::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("quota".into()), session: session.clone() } });
    assert_eq!(s.state.agents[FOREMAN].status, AgentStatus::Waiting { pool: None, until: s.now + 60_000 });

    // A turn in flight when the 3p group is reached waits until its reset.
    s.now += 61_000;
    let id = s.turn_started(FOREMAN);
    s.apply(Event::LimitsSeen {
        limits: vec![
            limit("account", "5h", gemini_reset, true, s.now),
            limit(AGY_3P_BUCKET, "5h", third_party_reset, true, s.now),
        ],
        at: None,
        whole: Some(Cli::Agy),
    });
    let main = s.messages(PlaceId::new("main").as_str());
    assert!(main.last().unwrap().text.contains("agy 3p 5h"), "{}", main.last().unwrap().text);

    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("quota".into()), session } });
    assert_eq!(s.state.agents[FOREMAN].status, AgentStatus::Waiting { pool: None, until: third_party_reset * 1000 });
}

#[test]
fn effort_only_pick_keeps_the_explicit_report_cli_and_model() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "mode": "report", "difficulty": "3.5"}})).unwrap();
    s.operator(json!({"pick": {"agent": FOREMAN, "model": OPUS, "effort": "high", "cli": "agy"}})).unwrap();
    s.operator(json!({"pick": {"agent": FOREMAN, "effort": "medium"}})).unwrap();
    let next = mork_core::agents::models::launching(&s.state, &s.config, &s.state.agents[FOREMAN]).unwrap();
    assert_eq!((next.cli, next.model.as_str(), next.effort), (Cli::Agy, OPUS, Effort::Medium));
}

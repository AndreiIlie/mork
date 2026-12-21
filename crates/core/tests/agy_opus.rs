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
use mork_types::work::Purpose;
use serde_json::json;

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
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

fn capture_settles(s: &mut Sim) {
    let job = s.open_jobs(|p| matches!(p, Purpose::Bundle { .. }))[0].clone();
    s.end_job(&job, json!({"branch": CARD, "clean": true, "dirty": [], "bundle": false}));
    s.settle_actions();
}

#[test]
fn agy_opus_picks_at_high_refuses_xhigh_and_unnamed_cli_stays_claude() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.operator(json!({"pick": {"agent": BUILDER, "model": "claude-opus-5-5", "effort": "high"}})).unwrap();
    let picked = s.state.agents[BUILDER].pending.as_ref().expect("builder pick pending");
    assert_eq!((picked.cli, picked.model.as_str(), picked.effort), (Cli::Claude, OPUS, Effort::High));

    s.operator(json!({"pick": {"agent": BUILDER, "cli": "agy", "model": OPUS, "effort": "high"}})).unwrap();
    let agy = s.state.agents[BUILDER].pending.as_ref().expect("agy pick pending");
    assert_eq!((agy.cli, agy.model.as_str(), agy.effort), (Cli::Agy, OPUS, Effort::High));

    let err =
        s.operator(json!({"pick": {"agent": BUILDER, "cli": "agy", "model": OPUS, "effort": "xhigh"}})).unwrap_err();
    assert!(err.message.contains("takes no `xhigh`") && err.message.contains("low, medium or high"), "{}", err.message);
}

#[test]
fn agy_reached_notices_name_both_pools_and_resetless_wait_filters_by_group() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.operator(json!({"pick": {"agent": BUILDER, "cli": "agy", "model": OPUS, "effort": "high"}})).unwrap();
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
    let id = s.turn_started(BUILDER);
    let session = SessionSeen { started: true, limit_reached: true, ..SessionSeen::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("quota".into()), session: session.clone() } });
    assert_eq!(s.state.agents[BUILDER].status, AgentStatus::Waiting { pool: None, until: s.now + 60_000 });
    // The builder's writable turn is captured before its next turn may start.
    capture_settles(&mut s);

    // A turn in flight when the 3p group is reached waits until its reset.
    s.now += 61_000;
    let id = s.turn_started(BUILDER);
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
    assert_eq!(s.state.agents[BUILDER].status, AgentStatus::Waiting { pool: None, until: third_party_reset * 1000 });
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

#[test]
fn claude_56_is_not_offered_on_agy_while_55_remains_capped_at_high() {
    use mork_core::messages::places::Who;
    use mork_types::config::offered;
    use mork_types::reply::Role;

    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    for model in ["claude-opus-5-6", "claude-sonnet-5-6"] {
        assert!(!offered(Cli::Agy, model), "{model}");
        assert!(offered(Cli::Claude, model), "{model}");
        assert!(
            s.operator(json!({"pick": {"agent": BUILDER, "cli": "agy", "model": model, "effort": "high"}})).is_err()
        );
    }
    for model in [OPUS, "claude-sonnet-5-5"] {
        assert!(offered(Cli::Agy, model), "{model}");
        assert!(offered(Cli::Claude, model), "{model}");
        s.operator(json!({"pick": {"agent": BUILDER, "cli": "agy", "model": model, "effort": "high"}})).unwrap();
        let err = s
            .operator(json!({"pick": {"agent": BUILDER, "cli": "agy", "model": model, "effort": "xhigh"}}))
            .unwrap_err();
        assert!(err.message.contains("takes no `xhigh`"), "{model}: {}", err.message);
    }
    assert!(offered(Cli::Claude, "claude-haiku-5-5"));
    let echo = mork_core::post::new_agent(&Who {
        key: "echo".into(),
        seat: "echo".into(),
        role: Role::Echo,
        place: "main".into(),
    });
    assert_eq!(echo.choice.as_ref().map(|c| c.model.as_str()), Some("claude-sonnet-5-5"));
}

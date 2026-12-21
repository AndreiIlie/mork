// fac-670: closing turns keep the session's effort, skip cold seats, run for warm seats at card end, and
// expose cache expiry to views.

// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply};
use mork_core::agents::{cache, closing, models};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::views::{outside::Outside, place::place, screen::screen};
use mork_types::config::{Cli, Effort};
use mork_types::state::{Agent, Owed};
use mork_types::view::CacheState;
use mork_types::work::Purpose;
use mork_types::{AgentKey, JobId};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const FOREMAN: &str = "web-1/foreman";
const BUILDER: &str = "web-1/builder";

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

fn warm_report() -> Sim {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "mode": "report", "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { .. }))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    for _ in 0..3 {
        run_with_tools(&mut s, FOREMAN, reply("working", "Step"));
        s.operator(json!({"say": {"place": CARD, "text": "Continue."}})).unwrap();
    }
    s
}

fn done(s: &mut Sim) {
    s.operator(json!({"done": {"card": CARD}})).unwrap();
    s.settle_actions();
    assert!(closing::ending_turn(&agent(s, FOREMAN)));
    assert!(s.owed(FOREMAN));
}

#[test]
fn closing_turn_keeps_session_effort_and_ignores_pending_pick() {
    let mut s = warm_report();
    s.operator(json!({"pick": {"agent": FOREMAN, "effort": "low"}})).unwrap();
    done(&mut s);
    let f = agent(&s, FOREMAN);
    assert!(f.pending.is_some());
    let seat = models::seat(&s.config, &f).unwrap();
    assert_eq!((seat.cli, seat.effort), (Cli::Codex, Effort::Xhigh));
}

#[test]
fn owed_closing_turn_and_correction_expire_when_cold() {
    for correction in [false, true] {
        let mut s = warm_report();
        done(&mut s);
        if correction {
            let id = s.turn_started(FOREMAN);
            finish_with_tools(&mut s, &id, json!({"feedback": ""}));
            assert!(matches!(agent(&s, FOREMAN).owed, Some(Owed::Correction { .. })));
        }
        s.now += cache::CODEX_MS + 1000;
        assert!(!s.owed(FOREMAN));
        s.apply(Event::Tick);
        let f = agent(&s, FOREMAN);
        assert!(f.retiring.is_none() && f.owed.is_none());
    }
}

#[test]
fn a_cold_closing_turn_expires_while_waiting_on_a_limit() {
    let mut s = warm_report();
    s.state.agents.get_mut(FOREMAN).unwrap().choice.as_mut().unwrap().by = "orchestrator:web".into();
    done(&mut s);
    let id = s.turn_started(FOREMAN);
    s.now += cache::CODEX_MS + 1000;
    let reset = (s.now + 30 * 60_000) / 1000;
    let session = SessionSeen { limit_reached: true, limit_reset: Some(reset), ..SessionSeen::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("rate limit".into()), session } });
    assert!(s.engine_to(CARD, "orchestrator:web").iter().all(|m| !m.text.contains("usage limit")));
    assert_eq!(agent(&s, FOREMAN).not_before, Some(reset * 1000));
    assert!(!s.owed(FOREMAN));
    s.apply(Event::Tick);
    let f = agent(&s, FOREMAN);
    assert!(f.retiring.is_none() && f.owed.is_none() && f.not_before.is_none());
}

fn live_week_reached(early: i64) -> mork_types::usage::Limit {
    mork_types::usage::Limit {
        cli: Cli::Claude,
        account: Some(mork_types::usage::Account { id: "live".into(), plan: "max".into() }),
        bucket: "account".into(),
        window: "week".into(),
        percent: Some(100),
        resets_at: Some(early + 3_600_000),
        seen_ms: early,
        reached: true,
    }
}

#[test]
fn only_the_rejecting_account_can_retry_an_ordinary_or_closing_quota_wait() {
    for closing in [false, true] {
        let mut s = warm_report();
        s.operator(json!({"pick":{"agent":FOREMAN,"model":"claude-opus-5-5","cli":"claude","effort":"high"}})).unwrap();
        for _ in 0..2 {
            run_with_tools(&mut s, FOREMAN, reply("working", "Step"));
            s.operator(json!({"say":{"place":CARD,"text":"Continue."}})).unwrap();
        }
        run_with_tools(&mut s, FOREMAN, reply("working", "Step"));
        if closing {
            done(&mut s);
        } else {
            s.operator(json!({"say":{"place":CARD,"text":"Continue."}})).unwrap();
        }
        let job = s.turn_started(FOREMAN);
        let early = s.now + 60_000;
        let session = SessionSeen {
            limit_reached: true,
            limit_reset: Some((early + 3_600_000) / 1000),
            rejected_pool: Some("claude live".into()),
            ..Default::default()
        };
        s.add_claude_pool("other", Some(200), None);
        s.operator(json!({"stance": {"pool": "claude other", "stance": "skip"}})).unwrap();
        s.apply(Event::JobEnded { id: job, end: JobEnd::Finished { reply: Err("quota".into()), session } });
        s.operator(common::reset_command("claude other", early - 10_000)).unwrap();
        s.operator(common::reset_command("claude live", early)).unwrap();
        let pick = |s: &mut Sim, account| s.operator(json!({"pick": {"agent": FOREMAN, "account": account}})).unwrap();
        if closing {
            s.claude_accounts.remove("live");
            s.now = early - 10_000;
            assert!(!s.owed(FOREMAN));
            s.now = early;
            assert!(!s.owed(FOREMAN));
            s.claude_accounts.insert("live".into(), mork_types::usage::ClaudeAccountStatus::ready_with("stamp-live"));
        } else {
            // A pick onto another pool leaves the rejecting pool's wait at once (fac-890); the old pool's own
            // reading holds the seat again only once it reports the limit.
            pick(&mut s, "other");
            assert!(s.owed(FOREMAN));
            pick(&mut s, "live");
        }
        assert!(s.owed(FOREMAN));
        let limit = live_week_reached(early);
        s.apply(Event::LimitsSeen { limits: vec![limit], at: None, whole: None });
        assert!(!s.owed(FOREMAN));
        let next = early + 20_000;
        s.operator(common::reset_command("claude live", next)).unwrap();
        if !closing {
            // The pick left the wait, so only the pool's own reading holds the seat now: no timed retry follows.
            continue;
        }
        s.now = next - 1000;
        s.apply(Event::Tick);
        assert!(s.owed(FOREMAN));
    }
}

#[test]
fn stopping_and_resuming_a_closing_turn_never_replays_feedback() {
    for resume_before_settle in [false, true] {
        let mut s = warm_report();
        done(&mut s);
        let id = s.turn_started(FOREMAN);
        s.operator(json!({"stop": {"agent": FOREMAN}})).unwrap();
        if resume_before_settle {
            s.operator(json!({"resume": {"agent": FOREMAN}})).unwrap();
        }
        s.apply(Event::JobEnded { id, end: JobEnd::Stopped });
        if !resume_before_settle {
            s.operator(json!({"resume": {"agent": FOREMAN}})).unwrap();
        }
        let f = agent(&s, FOREMAN);
        assert!(f.retiring.is_none() && f.owed.is_none() && !f.paused);
    }
}

#[test]
fn cold_seat_at_card_end_skips_closing_turn() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.state.agents.get_mut(BUILDER).unwrap().last_turn_ms = Some(s.now);
    s.now += cache::CLAUDE_MS + 1000;
    s.operator(json!({"close": {"card": CARD, "why": "Done."}})).unwrap();
    assert!(!s.state.agents.contains_key(&AgentKey::new(BUILDER)), "cold removed seat goes immediately");

    // Report card ended (`done`, remove = false): cold seat stays without retiring.
    let mut s = Sim::new();
    s.board("web-2", "web");
    s.operator(json!({"start": {"card": "web-2", "mode": "report", "difficulty": "3.5"}})).unwrap();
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
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();

    // First turn fails before starting a session: last_turn_ms remains None.
    let id = s.turn_started(BUILDER);
    s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: "boom".into() } });
    assert_eq!(agent(&s, BUILDER).last_turn_ms, None);

    // Turn reaches the model: last_turn_ms is stamped and survives serde round trip.
    s.operator(json!({"resume": {"agent": BUILDER}})).unwrap();
    run_with_tools(&mut s, BUILDER, reply("working", "Ran"));
    let stamped = agent(&s, BUILDER).last_turn_ms.expect("stamped on completed turn");
    let raw = serde_json::to_string(&agent(&s, BUILDER)).unwrap();
    let back: Agent = serde_json::from_str(&raw).unwrap();
    assert_eq!(back.last_turn_ms, Some(stamped));

    // Cold seat fails immediately without answering or tools: last_turn_ms does not advance.
    s.now += cache::CLAUDE_MS + 1000;
    s.operator(json!({"say": {"place": CARD, "text": "Wake."}})).unwrap();
    let id = s.turn_started(BUILDER);
    let failed = JobEnd::Finished { reply: Err("limit".into()), session: SessionSeen::default() };
    s.apply(Event::JobEnded { id, end: failed });
    assert_eq!(agent(&s, BUILDER).last_turn_ms, Some(stamped), "immediate failure does not warm a cold seat");

    // `fresh` clears last_turn_ms.
    s.operator(json!({"fresh": {"agent": BUILDER}})).unwrap();
    assert_eq!(agent(&s, BUILDER).last_turn_ms, None);
}

#[test]
fn views_report_cache_state_and_waiting_hand_cold_at() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();

    let outside = Outside::default();
    let pv = place(&s.state, CARD, None, &outside, s.ctx());
    let row = pv.sessions.iter().find(|r| r.agent.as_str() == BUILDER).unwrap();
    assert_eq!(row.cache, None, "no cache status before a first turn");

    // Running turn shows CacheState::Running.
    let id = s.turn_started(BUILDER);
    let pv = place(&s.state, CARD, None, &outside, s.ctx());
    let row = pv.sessions.iter().find(|r| r.agent.as_str() == BUILDER).unwrap();
    assert_eq!(row.cache, Some(CacheState::Running));

    // Idle with an open ask shows Idle { cold_at_ms } in Context and cold_at_ms on HandView.
    let mut ask = reply("working", "Question");
    ask["hand"]["message"] = json!("Proceed?");
    ask["hand"]["ask"] = json!(true);
    finish_with_tools(&mut s, &id, ask);
    let expected = agent(&s, BUILDER).last_turn_ms.unwrap() + cache::CODEX_MS;

    let pv = place(&s.state, CARD, None, &outside, s.ctx());
    let row = pv.sessions.iter().find(|r| r.agent.as_str() == BUILDER).unwrap();
    assert_eq!(row.cache, Some(CacheState::Idle { cold_at_ms: expected }));

    let sv = screen(&s.state, &outside, s.ctx());
    let hand = sv.hands.iter().find(|h| h.place.as_str() == CARD).unwrap();
    assert_eq!(hand.cold_at_ms, Some(expected), "waiting seat's hand carries cold_at_ms");
}

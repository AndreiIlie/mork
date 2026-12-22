// Isolated Sim regression tests for stored Codex limit fallback classification in `usage::limit_reset`.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply};
use mork_core::agents::{choice, closing};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::ask::AskKind;
use mork_types::choice::{Difficulty, Scores};
use mork_types::config::{Cli, Effort};
use mork_types::cost::Selection;
use mork_types::state::{Agent, AgentStatus, Choice, Owed, Sender};
use mork_types::usage::{Account, LIMIT_WINDOW, Limit, VibeBudget, VibeIdentity, VibePoolStatus};
use mork_types::work::Purpose;
use mork_types::{AgentKey, JobId};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
const FOREMAN: &str = "web-1/foreman";
const R1: &str = "web-1/researcher-1";
const SOL: &str = "gpt-6.2-sol";
const ASTRA: &str = "gpt-6.3-astra";
const NEON: &str = "gemini-4-neon";
const OPUS: &str = "claude-opus-5-5";
const MIN_MS: i64 = 60_000;
const HOUR_MS: i64 = 3_600_000;

fn codex_choice(model: &str, by: &str) -> Choice {
    Choice { cli: Cli::Codex, account: None, model: model.into(), effort: Effort::Xhigh, by: by.into() }
}

fn put(s: &mut Sim, bucket: &str, window: &str, resets_at: Option<i64>) {
    let row = Limit {
        cli: Cli::Codex,
        account: None,
        bucket: bucket.into(),
        window: window.into(),
        percent: None,
        resets_at,
        reached: true,
        seen_ms: s.now,
    };
    s.state.limits.insert(row.key(), row);
}

fn card_on(model: &str, by: &str) -> Sim {
    let mut s = Sim::new();
    s.now -= s.now.rem_euclid(1000);
    s.through_brief(CARD, "web");
    s.price_pool("agy gemini", 200);
    s.journal.clear();
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.difficulty = Some(Difficulty::parse("backend=1.4,reasoning=1.2").unwrap());
    a.choice = Some(codex_choice(model, by));
    a.pending = None;
    a.owed = Some(Owed::Wake);
    s
}

fn warm_report() -> Sim {
    let mut s = Sim::new();
    s.now -= s.now.rem_euclid(1000);
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "mode": "report", "difficulty": "1.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { .. }))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    for _ in 0..3 {
        let id = s.turn_started(FOREMAN);
        let session = SessionSeen { started: true, tools: true, answered: true, ..Default::default() };
        s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply("working", "Step")), session } });
        s.operator(json!({"say": {"place": CARD, "text": "Continue."}})).unwrap();
    }
    s.state.agents.get_mut(FOREMAN).unwrap().choice = Some(codex_choice(SOL, "operator"));
    s.operator(json!({"done": {"card": CARD}})).unwrap();
    s.settle_actions();
    assert!(closing::ending_turn(&s.state.agents[FOREMAN]));
    assert!(s.owed(FOREMAN));
    s
}

// `Sim::apply` advances `s.now` by 1000ms before calling `decide`.
fn next_now(s: &Sim) -> i64 {
    s.now + 1000
}

fn end_failed(s: &mut Sim, id: JobId, words: &str) {
    let expected = next_now(s);
    s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: words.into() } });
    assert_eq!(s.now, expected);
}

fn end_finished_err(s: &mut Sim, id: JobId, words: &str, session: SessionSeen) {
    let expected = next_now(s);
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err(words.into()), session } });
    assert_eq!(s.now, expected);
}

fn error_asks(s: &Sim) -> usize {
    s.state.asks.values().filter(|a| a.open && a.kind == AskKind::Error).count()
}

fn choices(s: &Sim) -> Vec<Value> {
    s.journal.iter().filter(|(_, kind, _, _)| kind == "seat.choice").map(|(_, _, _, data)| data.clone()).collect()
}

fn agent<'a>(s: &'a Sim, key: &str) -> &'a Agent {
    s.state.agents.get(&AgentKey::new(key)).unwrap()
}

fn assert_ordinary_error(s: &Sim, key: &str) {
    let a = agent(s, key);
    assert_eq!(error_asks(s), 1);
    assert!(matches!(a.status, AgentStatus::Error { .. }), "{:?}", a.status);
    assert_eq!(a.not_before, None);
    assert_eq!(a.owed, None);
    assert!(choices(s).is_empty());
}

fn assert_waiting_until(s: &Sim, key: &str, expected: i64) {
    let a = agent(s, key);
    assert_eq!(error_asks(s), 0);
    assert!(matches!(a.status, AgentStatus::Waiting { until, .. } if until == expected), "{:?}", a.status);
    assert_eq!(a.not_before, Some(expected));
    assert!(matches!(a.owed, Some(Owed::Retry { .. })), "{:?}", a.owed);
}

#[test]
fn unrelated_codex_model_limit_does_not_hide_ordinary_failure() {
    for finished in [false, true] {
        let mut s = card_on(SOL, "operator");
        let id = s.turn_started(BUILDER);
        let reset = next_now(&s) + HOUR_MS;
        put(&mut s, ASTRA, "5h", Some(reset));
        if finished {
            let selection = Some(Selection { cli: Cli::Codex, model: SOL.into(), effort: Effort::Xhigh });
            end_finished_err(&mut s, id, "boom", SessionSeen { started: true, selection, ..Default::default() });
        } else {
            end_failed(&mut s, id, "boom");
        }
        assert_ordinary_error(&s, BUILDER);
    }
}

#[test]
fn non_matching_account_window_does_not_hide_ordinary_failure() {
    let mut s = card_on(SOL, "operator");
    let id = s.turn_started(BUILDER);
    let reset = next_now(&s) + HOUR_MS;
    put(&mut s, "account", "60m", Some(reset));
    end_failed(&mut s, id, "boom");
    assert_ordinary_error(&s, BUILDER);
}

#[test]
fn expired_codex_account_and_model_limits_do_not_hide_ordinary_failure() {
    for bucket in ["account", SOL] {
        for boundary in ["past-ms", "exact-ms", "exact-sec"] {
            let mut s = card_on(SOL, "operator");
            let id = s.turn_started(BUILDER);
            let at = next_now(&s);
            let raw = match boundary {
                "past-ms" => at - 1,
                "exact-ms" => at,
                _ => at / 1000,
            };
            put(&mut s, bucket, "week", Some(raw));
            end_failed(&mut s, id, "boom");
            assert_ordinary_error(&s, BUILDER);
        }
    }
}

#[test]
fn active_codex_account_limits_wait_or_rechoose_and_ignore_expired_reset() {
    for window in ["5h", "week", LIMIT_WINDOW, "five_hour", "seven_day"] {
        let mut s = card_on(SOL, "operator");
        let id = s.turn_started(BUILDER);
        let reset = next_now(&s) + 15 * MIN_MS;
        put(&mut s, "account", window, Some(reset));
        end_failed(&mut s, id, "boom");
        assert_waiting_until(&s, BUILDER, reset);
    }

    // Active matching row 1ms past ctx.now still counts as unexpired.
    let mut s = card_on(SOL, "operator");
    let id = s.turn_started(BUILDER);
    let reset = next_now(&s) + 1;
    put(&mut s, "account", "5h", Some(reset));
    end_failed(&mut s, id, "boom");
    assert_waiting_until(&s, BUILDER, reset);

    // Active resets_at=None keeps waiting 60s even when an expired reached row is present.
    let mut s = card_on(SOL, "operator");
    let id = s.turn_started(BUILDER);
    let at = next_now(&s);
    put(&mut s, "account", "5h", Some(at - MIN_MS));
    put(&mut s, "account", "week", None);
    end_failed(&mut s, id, "boom");
    assert_waiting_until(&s, BUILDER, at + MIN_MS);

    // Engine-chosen seat re-chooses off Codex when an active account limit applies.
    let mut s = card_on(SOL, choice::ENGINE);
    let table = json!({
        "demand": {"default": [100, 100, 100, 100, 100]},
        "fixed": {"pulse": 2.5, "deep-sweep": 3.5, "dream": 2.5, "pr-review": 3.0},
        "scores": [
            {"seat": "builder.backend", "cli": "codex", "model": SOL, "effort": "xhigh", "elo": 1000, "price": 1},
            {"seat": "builder.backend", "cli": "agy", "model": NEON, "effort": "high", "elo": 990, "price": 1}
        ]
    });
    s.scores = Scores::parse(&table.to_string()).unwrap();
    let id = s.turn_started(BUILDER);
    let reset = next_now(&s) + HOUR_MS;
    put(&mut s, "account", "week", Some(reset));
    end_failed(&mut s, id, "boom");
    let a = agent(&s, BUILDER);
    assert_eq!(error_asks(&s), 0);
    assert!(matches!(a.status, AgentStatus::Idle) && a.not_before.is_none());
    assert_eq!(a.pending.as_ref().map(|c| (c.cli, c.model.as_str())), Some((Cli::Agy, NEON)));
    assert_eq!(choices(&s)[0]["why"], json!("pool closed"));
}

#[test]
fn active_codex_matching_model_limit_ignores_unrelated_reset_and_follows_selection() {
    let mut s = card_on(SOL, "operator");
    let id = s.turn_started(BUILDER);
    let at = next_now(&s);
    let matching = at + 10 * MIN_MS;
    put(&mut s, SOL, "60m", Some(matching));
    put(&mut s, ASTRA, "week", Some(at + HOUR_MS));
    end_failed(&mut s, id, "boom");
    assert_waiting_until(&s, BUILDER, matching);

    // session.selection overrides a.choice when the launched model differs from the stored choice.
    let mut s = card_on(ASTRA, "operator");
    let id = s.turn_started(BUILDER);
    let reset = next_now(&s) + HOUR_MS;
    put(&mut s, ASTRA, "5h", Some(reset));
    let selection = Some(Selection { cli: Cli::Codex, model: SOL.into(), effort: Effort::Xhigh });
    end_finished_err(&mut s, id, "boom", SessionSeen { started: true, selection, ..Default::default() });
    assert_ordinary_error(&s, BUILDER);

    let mut s = card_on(SOL, "operator");
    let id = s.turn_started(BUILDER);
    let astra_reset = next_now(&s) + 20 * MIN_MS;
    put(&mut s, ASTRA, "5h", Some(astra_reset));
    let selection = Some(Selection { cli: Cli::Codex, model: ASTRA.into(), effort: Effort::Xhigh });
    end_finished_err(&mut s, id, "boom", SessionSeen { started: true, selection, ..Default::default() });
    assert_waiting_until(&s, BUILDER, astra_reset);
}

#[test]
fn closing_turn_failure_ignores_unrelated_and_expired_limits_and_waits_on_active() {
    for case in ["unrelated", "expired-past", "expired-exact"] {
        let mut s = warm_report();
        let id = s.turn_started(FOREMAN);
        let at = next_now(&s);
        let (bucket, window, resets_at) = match case {
            "unrelated" => (ASTRA, "week", at + HOUR_MS),
            "expired-past" => ("account", "week", at - 1),
            _ => ("account", "5h", at),
        };
        put(&mut s, bucket, window, Some(resets_at));
        end_failed(&mut s, id, "boom");
        let f = agent(&s, FOREMAN);
        assert!(f.retiring.is_none() && f.owed.is_none() && f.not_before.is_none(), "{case}: {f:?}");
    }

    let mut s = warm_report();
    let id = s.turn_started(FOREMAN);
    let reset = next_now(&s) + 15 * MIN_MS;
    put(&mut s, "account", "week", Some(reset));
    end_failed(&mut s, id, "boom");
    let f = agent(&s, FOREMAN);
    assert!(f.retiring.is_some());
    assert!(matches!(f.owed, Some(Owed::Lesson)));
    assert_eq!(f.not_before, Some(reset));
    assert!(matches!(f.status, AgentStatus::Waiting { until, .. } if until == reset));
}

#[test]
fn preserved_failure_paths_stay_unchanged() {
    // Explicit provider limit without stored limits, with and without reset.
    for reported in [Some(30 * MIN_MS), None] {
        let mut s = card_on(SOL, "operator");
        let id = s.turn_started(BUILDER);
        let at = next_now(&s);
        let expected = at + reported.unwrap_or(MIN_MS);
        let session = SessionSeen {
            started: true,
            limit_reached: true,
            limit_reset: reported.map(|d| (at + d) / 1000),
            ..Default::default()
        };
        end_finished_err(&mut s, id, "rate limit", session);
        assert_waiting_until(&s, BUILDER, expected);
    }

    // Child policy refusal routes to parent with no error ask.
    let mut s = card_on(SOL, choice::ENGINE);
    s.price_pool("claude live", 200);
    let extra =
        [json!({"seat": "researcher.code", "cli": "claude", "model": OPUS, "effort": "high", "elo": 990, "price": 1})];
    s.scores = common::scores_with(&extra);
    let task = json!({"spawn": {"card": CARD, "role": "researcher", "task": "Look", "difficulty": "code=3.0"}});
    s.cmd(Sender::Agent(BUILDER.into()), task).unwrap();
    let id = s.turn_started(R1);
    let selection = Some(Selection { cli: Cli::Codex, model: SOL.into(), effort: Effort::Xhigh });
    end_finished_err(
        &mut s,
        id,
        "flagged",
        SessionSeen { started: true, policy_refused: true, selection, ..Default::default() },
    );
    assert_eq!(error_asks(&s), 0);
    assert!(matches!(agent(&s, R1).status, AgentStatus::Error { .. }));
    assert_eq!(agent(&s, R1).refused_clis, [Cli::Codex].into());
    assert_eq!(agent(&s, R1).pending.as_ref().map(|c| c.cli), Some(Cli::Claude));

    // Claude and Vibe auth_expired wait for sign-in.
    let mut s = card_on(SOL, "operator");
    s.price_pool("claude live", 200);
    s.state.agents.get_mut(BUILDER).unwrap().choice = Some(Choice {
        cli: Cli::Claude,
        account: Some("live".into()),
        model: OPUS.into(),
        effort: Effort::High,
        by: "operator".into(),
    });
    let id = s.turn_started(BUILDER);
    end_finished_err(&mut s, id, "auth", SessionSeen { started: true, auth_expired: true, ..Default::default() });
    assert_eq!(agent(&s, BUILDER).not_before, Some(i64::MAX));
    assert!(
        matches!(&agent(&s, BUILDER).status, AgentStatus::Waiting { pool: Some(w), .. } if w.pool == "claude live")
    );

    let mut s = card_on(SOL, "operator");
    let now = s.now;
    s.price_pool("vibe", 15);
    let vibe_id = VibeIdentity { account_id: "a".into(), organization_id: "o".into(), workspace_id: "w".into() };
    s.vibe_status = VibePoolStatus::ready_with(
        vibe_id.clone(),
        "stamp",
        VibeBudget { amount: 300.0, currency: Some("USD".into()), reset_ms: now + HOUR_MS, seen_ms: now },
    );
    let month = Limit {
        cli: Cli::Vibe,
        account: Some(Account { id: vibe_id.key(), plan: "pro".into() }),
        bucket: "account".into(),
        window: "month".into(),
        percent: Some(20),
        resets_at: Some((now + HOUR_MS) / 1000),
        reached: false,
        seen_ms: now,
    };
    s.state.limits.insert(month.key(), month);
    s.state.agents.get_mut(BUILDER).unwrap().choice = Some(Choice {
        cli: Cli::Vibe,
        account: None,
        model: "mistral-5-flash".into(),
        effort: Effort::Max,
        by: "operator".into(),
    });
    let id = s.turn_started(BUILDER);
    let selection = Some(Selection { cli: Cli::Vibe, model: "mistral-5-flash".into(), effort: Effort::Max });
    end_finished_err(
        &mut s,
        id,
        "auth",
        SessionSeen { started: true, auth_expired: true, selection, ..Default::default() },
    );
    assert_eq!(agent(&s, BUILDER).not_before, Some(i64::MAX));
    assert!(matches!(&agent(&s, BUILDER).status, AgentStatus::Waiting { pool: Some(w), .. } if w.pool == "vibe"));

    // credit_rejected retries immediately.
    let mut s = card_on(SOL, "operator");
    let id = s.turn_started(BUILDER);
    end_finished_err(
        &mut s,
        id,
        "credits",
        SessionSeen { started: true, credit_rejected: Some(None), ..Default::default() },
    );
    let a = agent(&s, BUILDER);
    assert_eq!(error_asks(&s), 0);
    assert!(matches!(a.status, AgentStatus::Idle) && a.not_before.is_none());
    assert!(matches!(a.owed, Some(Owed::Retry { .. })));
}

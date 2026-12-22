// fac-856: concurrent Claude subscription pools in config, routing, stickiness, auth-expiry failover, pick, and burn.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;

use common::{Sim, reply};
use mork_core::agents::choice::{self, Why};
use mork_core::agents::pools;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::views::burn;
use mork_types::choice::{Difficulty, Scores};
use mork_types::config::{Cli, Effort, OPUS, SOL};
use mork_types::lookback::Read;
use mork_types::state::{Agent, AgentStatus, Choice, Owed, Sender};
use mork_types::usage::{Account, ClaudeAccountStatus, ClaudeAuth, Limit};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
const FABLE: &str = "claude-fable-5-2";
const DAY_MS: i64 = 24 * 3600 * 1000;

fn claude_scores(rows: &[(&str, &str, &str, &str, f64, f64)]) -> Scores {
    let entries: Vec<Value> = rows
        .iter()
        .map(|(seat, cli, model, effort, elo, price)| {
            json!({"seat": seat, "cli": cli, "model": model, "effort": effort, "elo": elo, "price": price})
        })
        .collect();
    let table = json!({
        "demand": {"default": [100, 100, 100, 100, 100]},
        "fixed": {"pulse": 2.5, "deep-sweep": 3.5, "dream": 2.5, "pr-review": 3.0},
        "scores": entries
    });
    Scores::parse(&table.to_string()).unwrap()
}

fn two_claude_sim() -> Sim {
    let mut s = Sim::new();
    s.state.stances.retain(|pool, _| pool == "codex");
    s.config.pools.remove("live");
    s.config.pool_order.retain(|p| p != "live");
    s.claude_accounts.clear();
    s.add_claude_pool("max", Some(200), Some("claude max"));
    s.add_claude_pool("team", Some(200), Some("claude team"));
    s
}

fn claude_week(s: &mut Sim, account: &str, window: &str, percent: u32, reached: bool) {
    let limit = Limit {
        cli: Cli::Claude,
        account: Some(Account { id: account.into(), plan: "max".into() }),
        bucket: "account".into(),
        window: window.into(),
        percent: Some(percent),
        resets_at: Some((s.now + 7 * DAY_MS / 2) / 1000),
        reached,
        seen_ms: s.now,
    };
    s.state.limits.insert(limit.key(), limit);
}

fn rated_builder(s: &Sim, words: &str) -> Agent {
    let mut a = s.state.agents[BUILDER].clone();
    a.difficulty = Some(Difficulty::parse(words).unwrap());
    a
}

#[test]
fn concurrent_claude_pools_score_by_rates_order_stances_and_reservations() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.through_brief("web-2", "web");
    s.state.agents.get_mut("web-2/builder").unwrap().owed = None;
    s.scores = claude_scores(&[
        ("builder.backend", "claude", OPUS, "high", 1200.0, 2.0),
        ("builder.backend", "claude", FABLE, "high", 1200.0, 2.0),
    ]);
    s.config.pools.get_mut("max").unwrap().points_per_dollar = Some(0.05);
    s.config.pools.get_mut("max").unwrap().fable_points_per_dollar = Some(0.08);
    s.config.pools.get_mut("team").unwrap().points_per_dollar = Some(0.15);
    s.config.pools.get_mut("team").unwrap().fable_points_per_dollar = Some(0.02);
    claude_week(&mut s, "max", "week", 20, false);
    claude_week(&mut s, "team", "week", 20, false);
    claude_week(&mut s, "max", "seven_day_overage_included", 20, false);
    claude_week(&mut s, "team", "seven_day_overage_included", 20, false);

    let a = rated_builder(&s, "backend=3.0");
    // Fable on `team` uses `fable_points_per_dollar = 0.02`, cheaper than Opus on `max` (0.05).
    let chosen = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap();
    assert_eq!((chosen.choice.account.as_deref(), chosen.choice.model.as_str()), (Some("team"), FABLE));
    assert_eq!(chosen.record["chosen"]["pool"], "claude team");
    assert_eq!(chosen.record["chosen"]["account"], "team");

    // Equal quota costs break ties by `pool_order`.
    s.scores = claude_scores(&[("builder.backend", "claude", OPUS, "high", 1200.0, 2.0)]);
    s.config.pools.get_mut("max").unwrap().points_per_dollar = Some(0.05);
    s.config.pools.get_mut("team").unwrap().points_per_dollar = Some(0.05);
    assert_eq!(choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap().choice.account.as_deref(), Some("max"));
    s.config.pool_order = vec!["codex".into(), "team".into(), "max".into()];
    let tied = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap();
    assert_eq!(tied.choice.account.as_deref(), Some("team"));

    // Changing only monthly must preserve both candidate scores and the file-order tie.
    s.config.pools.get_mut("max").unwrap().monthly = Some(50);
    assert_eq!(choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap().record, tied.record);

    // A live seat's $1,300 reservation on `team` leaves it 15% of its week: its pace, 1.38, clears the floor of 1 that
    // both pools hold, raising only `team`'s factor and routing the next seat to `max`.
    let other = s.state.agents.get_mut("web-2/builder").unwrap();
    other.choice = Some(Choice {
        cli: Cli::Claude,
        account: Some("team".into()),
        model: OPUS.into(),
        effort: Effort::High,
        by: choice::ENGINE.into(),
    });
    other.pending = None;
    other.status = AgentStatus::Idle;
    other.owed = Some(Owed::Wake);
    s.reservation_costs = Some(mork_types::routing::Costs {
        pairs: BTreeMap::new(),
        roles: [("builder".into(), mork_types::routing::Estimate { sum: 1300.0, weight: 1.0 })].into(),
    });
    let balanced = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap();
    assert_eq!(balanced.choice.account.as_deref(), Some("max"));
    let team = balanced.record["candidates"].as_array().unwrap().iter().find(|c| c["account"] == "team").unwrap();
    assert!((team["factor"].as_f64().unwrap() - 1.38).abs() < 0.01, "{team}");

    // Per-pool Skip closes `max` while leaving `team` open.
    s.operator(json!({"stance": {"pool": "claude max", "stance": "skip"}})).unwrap();
    let skipped = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap();
    assert_eq!(skipped.choice.account.as_deref(), Some("team"));
}

#[test]
fn unread_authenticated_claude_opens_neutral_for_opus_and_fable() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.state.stances.clear();
    s.scores = claude_scores(&[
        ("builder.backend", "claude", FABLE, "high", 1200.0, 1.0),
        ("builder.backend", "claude", OPUS, "high", 1200.0, 10.0),
    ]);
    claude_week(&mut s, "team", "fable", 100, true);

    let q_opus = pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, OPUS, &Default::default(), None);
    assert_eq!((q_opus.open, q_opus.spare, q_opus.factor, q_opus.auth_blocked), (true, 0, 1.0, false));
    let q_fable = pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, FABLE, &Default::default(), None);
    assert_eq!((q_fable.open, q_fable.spare, q_fable.factor, q_fable.auth_blocked), (true, 0, 1.0, false));
    let a = rated_builder(&s, "backend=3.0");
    let chosen = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap();
    assert_eq!((chosen.choice.account.as_deref(), chosen.choice.model.as_str()), (Some("max"), FABLE));

    claude_week(&mut s, "max", "fable", 100, true);
    let q_fable = pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, FABLE, &Default::default(), None);
    assert!(!q_fable.open && q_fable.reached);
    assert!(pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, OPUS, &Default::default(), None).open);
    assert_eq!(choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap().choice.model, OPUS);

    s.operator(json!({"stance": {"pool": "claude max", "stance": "burn"}})).unwrap();
    assert!(!pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, FABLE, &Default::default(), None).open);

    // Missing, Expired, and Duplicate Claude accounts stay closed even under Burn.
    for auth in [ClaudeAuth::Missing, ClaudeAuth::Expired, ClaudeAuth::Duplicate] {
        s.claude_accounts.insert("max".into(), ClaudeAccountStatus { auth, stamp: Some("s1".into()) });
        let q = pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, OPUS, &Default::default(), None);
        assert_eq!((q.open, q.auth_blocked), (false, true), "{auth:?} must close even under Burn");
    }

    // Non-Claude unread pools remain closed without Burn.
    assert!(!pools::quote(&s.state, s.ctx(), None, Cli::Codex, SOL, &Default::default(), None).open);
}

#[test]
fn claude_seat_is_sticky_until_limit_then_switches_account_with_fresh_session() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.scores = claude_scores(&[("builder.reasoning", "claude", OPUS, "high", 1200.0, 2.0)]);
    claude_week(&mut s, "max", "week", 20, false);
    claude_week(&mut s, "team", "week", 20, false);
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.difficulty = Some(Difficulty::parse("reasoning=3.5").unwrap());
    a.choice = Some(Choice {
        cli: Cli::Claude,
        account: Some("max".into()),
        model: OPUS.into(),
        effort: Effort::High,
        by: choice::ENGINE.into(),
    });
    a.pending = None;
    a.session_started = true;
    a.owed = Some(Owed::Wake);

    // Even if `team` uses fewer points and `max` crosses the 5h ceiling (unreached), the launched seat stays on `max`.
    s.config.pools.get_mut("team").unwrap().points_per_dollar = Some(0.01);
    let short = Limit {
        cli: Cli::Claude,
        account: Some(Account { id: "max".into(), plan: "max".into() }),
        bucket: "account".into(),
        window: "5h".into(),
        percent: Some(95),
        resets_at: Some((s.now + 3_600_000) / 1000),
        reached: false,
        seen_ms: s.now,
    };
    s.state.limits.insert(short.key(), short);
    s.apply(Event::Tick);
    assert!(!choice::held(&s.state, &s.state.agents[BUILDER], s.ctx()));
    assert_eq!(s.state.agents[BUILDER].choice.as_ref().and_then(|c| c.account.as_deref()), Some("max"));
    assert!(s.state.agents[BUILDER].pending.is_none());

    // Reaching a limit on `max` fails over the engine-chosen seat to `team`.
    let j1 = s.turn_started(BUILDER);
    assert_eq!(s.state.jobs[&j1].account.as_deref(), Some("max"));
    claude_week(&mut s, "max", "week", 100, true);
    let session = SessionSeen {
        started: true,
        limit_reached: true,
        limit_reset: Some((s.now + 3_600_000) / 1000),
        rejected_pool: Some("claude max".into()),
        ..Default::default()
    };
    s.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Err("quota".into()), session } });
    s.take(CARD, "h1", "base1", &[]);
    let pending = s.state.agents[BUILDER].pending.as_ref().unwrap();
    assert_eq!((pending.cli, pending.account.as_deref()), (Cli::Claude, Some("team")));
    assert_eq!(s.state.agents[BUILDER].status, AgentStatus::Idle);

    // Launching on `team` starts a fresh session and posts a room line naming both Claude pool labels.
    let j2 = s.turn_started(BUILDER);
    assert_eq!(s.state.jobs[&j2].account.as_deref(), Some("team"));
    assert!(!s.state.agents[BUILDER].session_started);
    let switch_msg = s.messages(CARD).into_iter().rev().find(|m| m.text.contains("fresh session")).unwrap();
    assert!(switch_msg.text.contains("claude max") && switch_msg.text.contains("claude team"), "{}", switch_msg.text);
    assert!(s.journal.iter().any(|(_, kind, _, data)| kind == "pick.switch" && data["account"] == "team"));

    same_account_pick_resumes(&mut s, j2);
}

// Changing effort on the same Claude account resumes without starting fresh.
fn same_account_pick_resumes(s: &mut Sim, j2: mork_types::JobId) {
    let session = SessionSeen { started: true, ..Default::default() };
    s.apply(Event::JobEnded { id: j2, end: JobEnd::Finished { reply: Ok(reply("working", "Done")), session } });
    s.take(CARD, "h2", "base1", &[]);
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.session = Some(mork_types::SessionId::new("team-session"));
    a.session_started = true;
    a.owed = Some(Owed::Wake);
    let same = s.operator(json!({"pick": {"agent": BUILDER, "effort": "max"}})).unwrap();
    assert_eq!(same["pick"]["fresh"], false);
    assert_eq!(same["pick"]["account"], "team");
    let switches = |s: &Sim| s.messages(CARD).iter().filter(|m| m.text.contains("fresh session")).count();
    let before = switches(s);
    let j3 = s.turn_started(BUILDER);
    let a = &s.state.agents[BUILDER];
    assert_eq!(
        (s.state.jobs[&j3].account.as_deref(), a.choice.as_ref().map(|c| c.effort)),
        (Some("team"), Some(Effort::Max))
    );
    assert_eq!((a.session.as_ref().map(|x| x.as_str()), switches(s)), (Some("team-session"), before));
}

fn set_claude_seat(s: &mut Sim, agent: &str, account: &str, by: &str) {
    let a = s.state.agents.get_mut(agent).unwrap();
    a.difficulty = Some(Difficulty::parse("reasoning=3.5").unwrap());
    a.choice = Some(Choice {
        cli: Cli::Claude,
        account: Some(account.into()),
        model: OPUS.into(),
        effort: Effort::High,
        by: by.into(),
    });
    a.pending = None;
    a.session_started = true;
    a.owed = Some(Owed::Wake);
}

fn fable_seat(s: &mut Sim, agent: &str, by: &str) {
    set_claude_seat(s, agent, "max", by);
    s.state.agents.get_mut(agent).unwrap().choice.as_mut().unwrap().model = FABLE.into();
}

#[test]
fn manual_reset_releases_the_owed_fable_turn_after_stop_and_resume() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    fable_seat(&mut s, BUILDER, "operator");
    let job = s.turn_started(BUILDER);
    claude_week(&mut s, "max", "seven_day_overage_included", 100, true);
    let session = SessionSeen {
        started: true,
        limit_reached: true,
        limit_reset: Some((s.now + DAY_MS) / 1000),
        ..Default::default()
    };
    s.apply(Event::JobEnded { id: job, end: JobEnd::Finished { reply: Err("quota".into()), session } });
    s.take(CARD, "h1", "base1", &[]);
    assert!(matches!(s.state.agents[BUILDER].status, AgentStatus::Waiting { .. }));
    s.operator(json!({"stop": {"card": CARD}})).unwrap();
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    let seat = &s.state.agents[BUILDER];
    assert_eq!(seat.status, AgentStatus::Idle);
    assert!(seat.owed.is_some());
    assert!(!s.owed(BUILDER));

    let at = s.now + 60_000;
    s.operator(common::reset_command("claude max", at)).unwrap();
    s.now = at - 1;
    assert!(!s.owed(BUILDER));
    s.now = at;
    let retry = s.turn_started(BUILDER);
    assert_eq!(s.state.jobs[&retry].account.as_deref(), Some("max"));
}

#[test]
fn manual_reset_opens_fresh_choices_only_on_its_account_until_a_new_rejection() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.scores = claude_scores(&[("builder.reasoning", "claude", FABLE, "high", 1300.0, 1.0)]);
    for account in ["max", "team"] {
        claude_week(&mut s, account, "seven_day_overage_included", 100, true);
    }
    let seat = rated_builder(&s, "reasoning=3.5");
    let choose = |s: &Sim| choice::choose(&s.state, s.ctx(), &seat, Why::Start, None);
    let first = s.now + 60_000;
    let at = first + 60_000;
    s.operator(common::reset_command("claude max", first)).unwrap();
    s.operator(common::reset_command("claude max", at)).unwrap();
    s.now = first;
    assert!(choose(&s).is_err());
    s.now = at;
    let chosen = choose(&s).unwrap();
    assert_eq!(chosen.choice.account.as_deref(), Some("max"));
    assert_eq!(chosen.record["candidates"].as_array().unwrap().len(), 1);

    s.apply(Event::Tick);
    assert_eq!(s.state.claude_reset_cutoffs["max"], at);
    assert_eq!(choose(&s).unwrap().choice.account.as_deref(), Some("max"));
    let cap = &s.state.limits["claude/max/account/seven_day_overage_included"];
    assert!(cap.reached && cap.seen_ms < at);
    let rejection = Limit { seen_ms: at, ..cap.clone() };
    s.apply(Event::LimitsSeen { limits: vec![rejection], at: None, whole: None });
    assert!(choose(&s).is_err());
}

fn availability_scores(s: &mut Sim) {
    s.scores = claude_scores(&[
        ("builder.reasoning", "claude", FABLE, "high", 1300.0, 1.0),
        ("builder.reasoning", "claude", OPUS, "high", 1200.0, 1.0),
    ]);
}

fn credit_failure(s: &mut Sim, id: mork_types::JobId, reset: Option<i64>) {
    let session = SessionSeen { credit_rejected: Some(reset), started: true, ..Default::default() };
    let end = mork_core::agents::recovery::end_of(false, Some((false, None)), None, session, || "credits".into());
    s.apply(Event::JobEnded { id, end });
}

#[test]
fn configured_exclusion_refuses_picks_and_holds_an_existing_override() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    availability_scores(&mut s);
    fable_seat(&mut s, BUILDER, "operator");
    s.config.pools.get_mut("max").unwrap().exclude_models = Some(vec![FABLE.into()]);
    assert!(!s.owed(BUILDER));
    let pick = |account: &str| json!({"pick": {"agent": BUILDER, "account": account}});
    assert!(s.operator(pick("claude max")).unwrap_err().message.contains("excludes"));
    assert!(
        s.operator(json!({"pick": {"agent": BUILDER, "model": FABLE, "effort": "high"}}))
            .unwrap_err()
            .message
            .contains("--account")
    );
    s.operator(pick("claude team")).unwrap();
    assert!(s.owed(BUILDER));

    s.config.pools.get_mut("team").unwrap().exclude_models = Some(vec![FABLE.into()]);
    assert!(!s.owed(BUILDER));
    fable_seat(&mut s, BUILDER, choice::ENGINE);
    s.apply(Event::Tick);
    assert_eq!(s.state.agents[BUILDER].pending.as_ref().unwrap().model, OPUS);
    assert!(s.owed(BUILDER));
}

#[test]
fn credit_rejection_blocks_a_second_seat_and_allows_same_pool_retry() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.through_brief("web-2", "web");
    availability_scores(&mut s);
    s.config.pools.get_mut("team").unwrap().monthly = None;
    fable_seat(&mut s, BUILDER, choice::ENGINE);
    let second = "web-2/builder";
    fable_seat(&mut s, second, "operator");
    assert!(s.owed(second));
    let reset = s.now / 1000 + 60;
    let (id, _) = s.turn_started_with_argv(BUILDER, &["claude", "--model", FABLE, "--effort", "high"]);
    credit_failure(&mut s, id, Some(reset));
    assert!(!s.owed(second));
    let quote_open = |s: &Sim, account, model| {
        pools::quote(&s.state, s.ctx(), Some(account), Cli::Claude, model, &Default::default(), None).open
    };
    assert!(!quote_open(&s, "max", FABLE));
    assert!(quote_open(&s, "max", OPUS));
    assert!(quote_open(&s, "team", FABLE));
    s.take(CARD, "h1", "base1", &[]);
    s.apply(Event::Tick);
    let retry = s.state.agents[BUILDER].pending.as_ref().unwrap();
    assert_eq!((retry.account.as_deref(), retry.model.as_str()), (Some("max"), OPUS));
    assert!(s.owed(BUILDER));
    s.now = reset * 1000;
    assert!(s.owed(second));
}

#[test]
fn credit_rejection_with_no_reset_follows_launch_credentials_and_model() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    fable_seat(&mut s, BUILDER, "operator");
    let (id, _) = s.turn_started_with_argv(BUILDER, &["claude", "--model", FABLE, "--effort", "high"]);
    s.operator(json!({"pick": {"agent": BUILDER, "account": "team", "model": OPUS}})).unwrap();
    credit_failure(&mut s, id, None);
    assert_eq!(s.state.credit_closures["max"][FABLE].reset_ms, None);
    assert_eq!(s.state.credit_closures["max"].len(), 1);
    assert!(!s.state.credit_closures.contains_key("team"));
    s.take(CARD, "h1", "base1", &[]);
    assert!(s.owed(BUILDER));
    s.operator(json!({"pick": {"agent": BUILDER, "account": "max", "model": FABLE}})).unwrap();
    s.now += DAY_MS;
    assert!(!s.owed(BUILDER));
    s.claude_accounts.insert("max".into(), ClaudeAccountStatus::ready_with("refreshed"));
    assert!(s.owed(BUILDER));
}

#[test]
fn another_in_flight_credit_rejection_does_not_lose_the_known_reset() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.through_brief("web-2", "web");
    let second = "web-2/builder";
    fable_seat(&mut s, BUILDER, "operator");
    fable_seat(&mut s, second, "operator");
    let argv = ["claude", "--model", FABLE, "--effort", "high"];
    let (a, _) = s.turn_started_with_argv(BUILDER, &argv);
    let (b, _) = s.turn_started_with_argv(second, &argv);
    let reset = s.now / 1000 + 60;
    credit_failure(&mut s, a, Some(reset));
    credit_failure(&mut s, b, None);
    assert_eq!(s.state.credit_closures["max"][FABLE].reset_ms, Some(reset * 1000));
}

#[test]
fn in_flight_credit_rejection_cannot_close_a_refreshed_login() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    fable_seat(&mut s, BUILDER, "operator");
    let (id, _) = s.turn_started_with_argv(BUILDER, &["claude", "--model", FABLE, "--effort", "high"]);
    s.claude_accounts.insert("max".into(), ClaudeAccountStatus::ready_with("refreshed"));
    credit_failure(&mut s, id, None);
    assert!(s.state.credit_closures.is_empty());
    s.take(CARD, "h1", "base1", &[]);
    assert!(s.owed(BUILDER));
}

#[test]
fn credit_rejection_in_dm_can_change_the_rooms_model_without_changing_pool() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    availability_scores(&mut s);
    s.config.pools.get_mut("team").unwrap().monthly = None;
    fable_seat(&mut s, BUILDER, choice::ENGINE);
    s.state.agents.get_mut(BUILDER).unwrap().owed = None;
    s.operator(json!({"dm": {"card": CARD, "role": "builder"}})).unwrap();
    let dm = "web-1/builder/dm";
    s.state.agents.get_mut(dm).unwrap().owed = Some(Owed::Wake);
    let (id, _) = s.turn_started_with_argv(dm, &["claude", "--model", FABLE, "--effort", "high"]);
    credit_failure(&mut s, id, None);
    s.apply(Event::Tick);
    let room_pick = s.state.agents[BUILDER].pending.as_ref().unwrap();
    assert_eq!((room_pick.account.as_deref(), room_pick.model.as_str()), (Some("max"), OPUS));
    assert_eq!(s.state.agents[dm].pending.as_ref(), Some(room_pick));
}

#[test]
fn a_child_waiting_for_credits_releases_its_siblings_report() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    let spawn = |task| json!({"spawn": {"card": CARD, "role": "researcher", "task": task, "difficulty": "code=3.0"}});
    s.turn_sending(BUILDER, &[spawn("First"), spawn("Second")], reply("working", "Delegated"));
    s.take(CARD, "h1", "base1", &[]);
    let (first, second) = ("web-1/researcher-1", "web-1/researcher-2");
    fable_seat(&mut s, first, "operator");
    let (id, _) = s.turn_started_with_argv(first, &["claude", "--model", FABLE, "--effort", "high"]);
    s.turn(second, reply("reported", "Found"));
    assert!(s.state.agents[BUILDER].held_reports.is_some() && !s.owed(BUILDER));
    credit_failure(&mut s, id, None);
    assert!(!s.owed(first) && s.owed(BUILDER));
}

#[test]
fn auth_expiry_notifies_once_fails_over_engine_holds_picked_and_reopens_on_refresh() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.scores = claude_scores(&[("builder.reasoning", "claude", OPUS, "high", 1200.0, 2.0)]);
    claude_week(&mut s, "max", "week", 20, false);
    claude_week(&mut s, "team", "week", 20, false);

    // Engine-chosen builder on `max` plus operator-picked second card builder on `max`.
    s.through_brief("web-2", "web");
    set_claude_seat(&mut s, BUILDER, "max", choice::ENGINE);
    set_claude_seat(&mut s, "web-2/builder", "max", "operator");

    let (j_eng, j_op) = (s.turn_started(BUILDER), s.turn_started("web-2/builder"));
    let expired = SessionSeen { started: true, auth_expired: true, ..Default::default() };
    s.apply(Event::JobEnded {
        id: j_eng,
        end: JobEnd::Finished { reply: Err("401".into()), session: expired.clone() },
    });
    s.apply(Event::JobEnded { id: j_op, end: JobEnd::Finished { reply: Err("401".into()), session: expired } });
    s.take("web-2", "h1", "base1", &[]);

    // Stored stamp, one `main` notice, engine seat failed over to `team`, operator seat waiting.
    assert_eq!(s.state.auth_expired.get("max").map(String::as_str), Some("stamp-max"));
    let notices = s.messages("main").into_iter().filter(|m| m.text.contains("mork login claude max")).count();
    assert_eq!(notices, 1);
    assert_eq!(
        (s.state.agents[BUILDER].pending.as_ref().and_then(|c| c.account.as_deref()), &s.state.agents[BUILDER].status),
        (Some("team"), &AgentStatus::Idle)
    );
    let op = &s.state.agents["web-2/builder"];
    assert!(matches!(&op.status, AgentStatus::Waiting { pool: Some(w), .. } if w.pool == "claude max"));
    assert_eq!((op.not_before, s.owed("web-2/builder")), (Some(i64::MAX), false));

    // Refreshing credentials on disk clears `auth_expired`, reopens the pool, and wakes the waiting seat.
    s.claude_accounts.insert("max".into(), ClaudeAccountStatus::ready_with("stamp-max-refreshed"));
    s.apply(Event::Tick);
    let op = &s.state.agents["web-2/builder"];
    assert!(!s.state.auth_expired.contains_key("max"));
    assert_eq!((&op.status, op.not_before, s.owed("web-2/builder")), (&AgentStatus::Idle, None, true));
    assert!(pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, OPUS, &Default::default(), None).open);
}

#[test]
fn pick_account_defaults_resolves_labels_refuses_ambiguity_and_drops_claude_account_cmd() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    // Sole Claude pool defaults automatically.
    let sole = s
        .operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "model": "claude-opus-5-5", "effort": "high"}}))
        .unwrap();
    assert_eq!(sole["pick"]["account"], "live");

    // With two Claude pools, picking Claude from Codex without `--account` is refused.
    s.add_claude_pool("work", Some(200), Some("Claude Work"));
    s.operator(json!({"pick": {"agent": BUILDER, "cli": "codex", "model": SOL, "effort": "xhigh"}})).unwrap();
    let ambig = s
        .operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "model": "claude-opus-5-5", "effort": "high"}}))
        .unwrap_err();
    assert!(ambig.message.contains("live") && ambig.message.contains("work"), "{}", ambig.message);

    // Accepting a label, switching account alone, and refusing `--account` on Codex.
    let by_label = s
        .operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "account": "Claude Work", "model": "claude-opus-5-5", "effort": "high"}}))
        .unwrap();
    assert_eq!(by_label["pick"]["account"], "work");
    s.turn_started(BUILDER);
    let switch_only = s.operator(json!({"pick": {"agent": BUILDER, "account": "live"}})).unwrap();
    assert_eq!(
        (switch_only["pick"]["account"].as_str(), switch_only["pick"]["fresh"].as_bool()),
        (Some("live"), Some(true))
    );
    let bad_cli = s
        .operator(
            json!({"pick": {"agent": BUILDER, "cli": "codex", "model": SOL, "effort": "xhigh", "account": "work"}}),
        )
        .unwrap_err();
    assert!(bad_cli.message.contains("applies only to Claude"), "{}", bad_cli.message);
    let unknown = s.operator(json!({"pick": {"agent": BUILDER, "account": "nope"}})).unwrap_err();
    assert!(unknown.message.contains("no Claude pool"), "{}", unknown.message);

    // `claude.account` is gone from the command catalog.
    assert!(mork_types::Command::parse(&json!({"claude.account": {"name": "work"}}), false).is_err());
}

#[test]
fn orchestrator_pick_reuses_pool_resolution_and_leaves_ambiguity_to_operator() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let web = Sender::Orchestrator("web".into());

    // Sole eligible Claude pool resolves automatically when switching from Codex.
    let sole = s
        .cmd(
            web.clone(),
            json!({"pick": {"agent": BUILDER, "cli": "claude", "model": "claude-opus-5-5", "effort": "high"}}),
        )
        .unwrap();
    assert_eq!(sole["pick"]["account"], "live");
    assert_eq!(s.state.agents[BUILDER].pending.as_ref().unwrap().by, "orchestrator:web");

    // `--cli` disambiguation with a model works for an orchestrator.
    let agy = s
        .cmd(
            web.clone(),
            json!({"pick": {"agent": BUILDER, "cli": "agy", "model": "claude-opus-5-5", "effort": "high"}}),
        )
        .unwrap();
    assert_eq!((agy["pick"]["cli"].as_str(), agy["pick"]["account"].is_null()), (Some("agy"), true));

    // With two Claude pools allowing the model, an orchestrator is told the operator must choose the account.
    s.add_claude_pool("work", Some(200), Some("Claude Work"));
    s.config.pools.get_mut("work").unwrap().exclude_models = Some(vec![FABLE.into()]);
    let before = s.state.agents[BUILDER].clone();
    let ambig = s
        .cmd(
            web.clone(),
            json!({"pick": {"agent": BUILDER, "cli": "claude", "model": "claude-opus-5-5", "effort": "high"}}),
        )
        .unwrap_err();
    assert!(ambig.message.contains("the operator must choose an account"), "{}", ambig.message);
    assert!(!ambig.message.contains("pass `--account"), "{}", ambig.message);
    assert_eq!(s.state.agents[BUILDER], before);
    let op_ambig = s
        .operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "model": "claude-opus-5-5", "effort": "high"}}))
        .unwrap_err();
    assert!(op_ambig.message.contains("pass `--account <name>`"), "{}", op_ambig.message);

    // An excluded current Claude pool never silently switches to another pool for an orchestrator.
    s.operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "account": "work", "model": "claude-opus-5-5", "effort": "high"}}))
        .unwrap();
    let before = s.state.agents[BUILDER].clone();
    let excluded = s.cmd(web, json!({"pick": {"agent": BUILDER, "model": FABLE, "effort": "high"}})).unwrap_err();
    assert!(excluded.message.contains("the operator must choose an account"), "{}", excluded.message);
    assert!(!excluded.message.contains("pass `--account"), "{}", excluded.message);
    assert_eq!(s.state.agents[BUILDER], before);
}

fn claude_burn_pool(id: &str, now: i64) -> burn::QuotaPool {
    burn::QuotaPool {
        id: id.into(),
        name: id.into(),
        window: "week".into(),
        cli: Cli::Claude,
        bucket: "account".into(),
        percent: Some(50),
        reached: false,
        stale: false,
        signed_out: false,
        reset_ms: Some(now + DAY_MS),
        length_ms: Some(7 * DAY_MS),
    }
}

#[test]
fn auto_pass_headroom_and_burn_separate_concurrent_claude_pools() {
    let mut s = two_claude_sim();
    s.state.stances.clear();
    s.scores = claude_scores(&[("builder.reasoning", "claude", OPUS, "high", 1200.0, 2.0)]);
    let pass: mork_types::lookback::PassConfig = serde_json::from_value(json!({"mode": "auto"})).unwrap();
    s.config.projects.get_mut("web").unwrap().passes.insert(Read::Pulse, pass);
    s.apply(Event::Tick);
    s.state.landings.insert("web".into(), 100);
    claude_week(&mut s, "max", "week", 20, false);
    claude_week(&mut s, "team", "week", 5, false);
    s.apply(Event::Tick);
    let start = &s.journal.iter().find(|(_, kind, _, _)| kind == "card.start").unwrap().3;
    assert_eq!(start["pool"], "claude team");

    // Cost rows record `"account"` and `"pool"`, and burn attributes cards_left per Claude pool separately.
    for card in [CARD, "web-2", "web-3"] {
        s.through_brief(card, "web");
    }
    s.journal.clear();
    for (agent, account, micros) in
        [(BUILDER, "max", 3_000_000_u64), ("web-2/builder", "max", 2_000_000), ("web-3/builder", "team", 1_000_000)]
    {
        set_claude_seat(&mut s, agent, account, "operator");
        let j = s.turn_started(agent);
        let selection =
            Some(mork_types::cost::Selection { cli: Cli::Claude, model: OPUS.into(), effort: Effort::High });
        let session = SessionSeen { started: true, cost_micros: Some(micros), selection, ..Default::default() };
        s.apply(Event::JobEnded { id: j, end: JobEnd::Finished { reply: Ok(reply("working", "Done")), session } });
    }
    let costs: Vec<_> = s.journal.iter().filter(|(_, kind, _, _)| kind == "cost").collect();
    assert_eq!(costs.len(), 3);
    assert_eq!((costs[0].3["account"].as_str(), costs[0].3["pool"].as_str()), (Some("max"), Some("claude max")));
    assert_eq!((costs[2].3["account"].as_str(), costs[2].3["pool"].as_str()), (Some("team"), Some("claude team")));

    let rows: Vec<burn::Row<'_>> = s.journal.iter().map(|(t, k, c, d)| (*t, c.as_deref(), k.as_str(), d)).collect();
    let max_only =
        burn::recent(0, &rows, &[], &BTreeMap::new(), &BTreeMap::new(), &[claude_burn_pool("claude max", s.now)]);
    let team_only =
        burn::recent(0, &rows, &[], &BTreeMap::new(), &BTreeMap::new(), &[claude_burn_pool("claude team", s.now)]);
    assert_eq!(max_only.total_cents, 600);
    assert_eq!(max_only.cards_left.as_ref().map(|c| (c.pool_id.as_str(), c.cards)), Some(("claude max", 2)));
    assert_eq!(team_only.cards_left.as_ref().map(|c| (c.pool_id.as_str(), c.cards)), Some(("claude team", 1)));
}

#[test]
fn auth_expired_child_holds_no_sibling_report_and_removed_pool_clears_stamp() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    let builder = Sender::Agent(BUILDER.into());
    for task in ["First", "Second"] {
        s.cmd(
            builder.clone(),
            json!({"spawn": {"card": CARD, "role": "researcher", "task": task, "difficulty": "code=3.0"}}),
        )
        .unwrap();
    }
    let (r1, r2) = ("web-1/researcher-1", "web-1/researcher-2");
    s.operator(
        json!({"pick": {"agent": r1, "cli": "claude", "account": "max", "model": "claude-opus-5-5", "effort": "high"}}),
    )
    .unwrap();
    let j1 = s.turn_started(r1);
    let j2 = s.turn_started(r2);
    let expired = SessionSeen { started: true, auth_expired: true, ..Default::default() };
    s.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Err("401".into()), session: expired } });
    assert_eq!(s.state.agents[r1].not_before, Some(i64::MAX));

    // Sibling report wakes builder immediately despite r1 waiting on expired auth.
    let ok = SessionSeen { started: true, ..Default::default() };
    s.apply(Event::JobEnded { id: j2, end: JobEnd::Finished { reply: Ok(reply("reported", "Found")), session: ok } });
    assert!(s.state.agents[BUILDER].held_reports.is_none());
    assert!(s.owed(BUILDER));

    // Removing `max` from config cleans up its stored auth-expired stamp on the next tick.
    s.config.pools.remove("max");
    s.config.pool_order.retain(|p| p != "max");
    s.apply(Event::Tick);
    assert!(!s.state.auth_expired.contains_key("max"));
}

#[test]
fn room_row_lists_claude_pools_in_order_and_names_the_seat_pool() {
    use mork_core::views::outside::Outside;
    use mork_types::view::AccountChoice;

    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    set_claude_seat(&mut s, BUILDER, "max", "operator");
    let row = |s: &Sim| {
        let room = mork_core::views::place::place(&s.state, CARD, Some(0), &Outside::default(), s.ctx());
        room.sessions.into_iter().find(|a| a.agent == BUILDER).unwrap()
    };
    let pool =
        |name: &str, label: &str| AccountChoice { name: name.into(), label: label.into(), exclude_models: vec![] };
    let first = row(&s);
    assert_eq!(first.accounts, [pool("max", "claude max"), pool("team", "claude team")]);
    assert_eq!(first.setting.and_then(|x| x.account), Some(pool("max", "claude max")));

    s.operator(json!({"pick": {"agent": BUILDER, "account": "team"}})).unwrap();
    assert_eq!(row(&s).pending.and_then(|x| x.account), Some(pool("team", "claude team")));
}

#[test]
fn sign_in_waits_follow_their_own_credentials_and_leave_quota_waits_alone() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.through_brief("web-2", "web");
    s.scores = claude_scores(&[("builder.reasoning", "claude", OPUS, "high", 1200.0, 2.0)]);
    claude_week(&mut s, "max", "week", 20, false);
    claude_week(&mut s, "team", "week", 20, false);
    set_claude_seat(&mut s, BUILDER, "max", "operator");
    let expired = SessionSeen { started: true, auth_expired: true, ..Default::default() };

    // A refusal of credentials the operator has since replaced expires nothing: the turn just runs again.
    let j1 = s.turn_started(BUILDER);
    s.claude_accounts.insert("max".into(), ClaudeAccountStatus::ready_with("s2"));
    let end = JobEnd::Finished { reply: Err("401".into()), session: expired.clone() };
    s.apply(Event::JobEnded { id: j1, end });
    s.take(CARD, "h1", "base1", &[]);
    assert!(s.state.auth_expired.is_empty());
    assert_eq!((&s.state.agents[BUILDER].status, s.owed(BUILDER)), (&AgentStatus::Idle, true));

    // Another seat's quota wait on the same pool keeps its reset through a re-login.
    let reset = s.now + DAY_MS;
    let quota = mork_types::state::PoolWait { pool: "claude max".into(), since_ms: s.now, retry_ms: None };
    let other = s.state.agents.get_mut("web-2/builder").unwrap();
    other.status = AgentStatus::Waiting { until: reset, pool: Some(quota) };
    // Its build session launched on that pool: the first deliverable's approve renewed the brief's (fac-916).
    (other.not_before, other.session_started) = (Some(reset), true);
    let j2 = s.turn_started(BUILDER);
    s.apply(Event::JobEnded { id: j2, end: JobEnd::Finished { reply: Err("401".into()), session: expired } });
    assert_eq!(s.state.auth_expired.get("max").map(String::as_str), Some("s2"));
    assert_eq!(s.state.agents[BUILDER].not_before, Some(i64::MAX));

    // Picking a pool not yet signed in leaves the sign-in wait; that pool's own login holds the turn.
    s.claude_accounts.insert("team".into(), ClaudeAccountStatus { auth: ClaudeAuth::Missing, stamp: None });
    s.operator(json!({"pick": {"agent": BUILDER, "account": "team"}})).unwrap();
    assert_eq!((&s.state.agents[BUILDER].status, s.state.agents[BUILDER].not_before), (&AgentStatus::Idle, None));
    s.claude_accounts.insert("max".into(), ClaudeAccountStatus::ready_with("s3"));
    s.apply(Event::Tick);
    assert!(s.state.auth_expired.is_empty());
    let other = &s.state.agents["web-2/builder"];
    assert!(matches!(other.status, AgentStatus::Waiting { .. }) && other.not_before == Some(reset));
}

#[test]
fn unknown_launch_credentials_expire_nothing_and_a_queued_pick_waits_on_its_own_login() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.scores = claude_scores(&[("builder.reasoning", "claude", OPUS, "high", 1200.0, 2.0)]);
    claude_week(&mut s, "max", "week", 20, false);
    claude_week(&mut s, "team", "week", 20, false);
    set_claude_seat(&mut s, BUILDER, "max", "operator");
    let expired = SessionSeen { started: true, auth_expired: true, ..Default::default() };

    // A turn launched while its credentials' stamp was unreadable expires no login written since.
    s.claude_accounts.insert("max".into(), ClaudeAccountStatus { auth: ClaudeAuth::Ready, stamp: None });
    let j1 = s.turn_started(BUILDER);
    s.claude_accounts.insert("max".into(), ClaudeAccountStatus::ready_with("s2"));
    let end = JobEnd::Finished { reply: Err("401".into()), session: expired.clone() };
    s.apply(Event::JobEnded { id: j1, end });
    s.take(CARD, "h1", "base1", &[]);
    assert!(s.state.auth_expired.is_empty());
    assert_eq!((&s.state.agents[BUILDER].status, s.owed(BUILDER)), (&AgentStatus::Idle, true));

    // A pick queued on a pool not yet signed in, while its turn's login is refused, waits for that pool alone.
    let j2 = s.turn_started(BUILDER);
    s.claude_accounts.insert("team".into(), ClaudeAccountStatus { auth: ClaudeAuth::Missing, stamp: None });
    s.operator(json!({"pick": {"agent": BUILDER, "account": "team"}})).unwrap();
    s.apply(Event::JobEnded { id: j2, end: JobEnd::Finished { reply: Err("401".into()), session: expired } });
    s.take(CARD, "h2", "base1", &[]);
    assert_eq!(s.state.auth_expired.get("max").map(String::as_str), Some("s2"));
    assert_eq!((&s.state.agents[BUILDER].status, s.state.agents[BUILDER].not_before), (&AgentStatus::Idle, None));
    assert!(!s.owed(BUILDER));
    s.claude_accounts.insert("team".into(), ClaudeAccountStatus::ready_with("t1"));
    s.apply(Event::Tick);
    assert!(s.owed(BUILDER));
}

#[test]
fn moving_a_quota_waiting_seat_to_another_closed_pool_clears_its_old_wait() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    s.scores = claude_scores(&[("builder.reasoning", "claude", OPUS, "high", 1200.0, 2.0)]);
    claude_week(&mut s, "max", "week", 10, false);
    claude_week(&mut s, "team", "week", 100, true);
    set_claude_seat(&mut s, BUILDER, "max", "operator");

    // A quota-waiting seat picked onto another closed pool drops the old wait and runs once the new pool opens.
    let reset = s.now + DAY_MS;
    let j1 = s.turn_started(BUILDER);
    claude_week(&mut s, "max", "week", 100, true);
    let limited =
        SessionSeen { started: true, limit_reached: true, limit_reset: Some(reset / 1000), ..Default::default() };
    s.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Err("429".into()), session: limited.clone() } });
    s.take(CARD, "h1", "base1", &[]);
    assert_eq!(s.state.agents[BUILDER].not_before, Some(reset));
    s.operator(json!({"pick": {"agent": BUILDER, "account": "team"}})).unwrap();
    assert_eq!((&s.state.agents[BUILDER].status, s.state.agents[BUILDER].not_before), (&AgentStatus::Idle, None));
    assert!(!s.owed(BUILDER), "team is still reached");
    claude_week(&mut s, "team", "week", 10, false);
    assert!(s.owed(BUILDER), "runs as soon as team opens, before max's reset");

    // A turn that hits a quota limit while a pick is already queued on another closed pool leaves no stale wait.
    let j2 = s.turn_started(BUILDER);
    claude_week(&mut s, "max", "week", 100, true);
    s.operator(json!({"pick": {"agent": BUILDER, "account": "max"}})).unwrap();
    s.apply(Event::JobEnded { id: j2, end: JobEnd::Finished { reply: Err("429".into()), session: limited } });
    s.take(CARD, "h2", "base1", &[]);
    assert_eq!((&s.state.agents[BUILDER].status, s.state.agents[BUILDER].not_before), (&AgentStatus::Idle, None));
    assert!(!s.owed(BUILDER), "max is still reached");
    claude_week(&mut s, "max", "week", 10, false);
    assert!(s.owed(BUILDER));
}

#[test]
fn claude_56_models_share_account_quota_and_honor_exclusions_across_efforts() {
    let mut s = two_claude_sim();
    s.through_brief(CARD, "web");
    claude_week(&mut s, "max", "week", 60, false);
    claude_week(&mut s, "team", "week", 60, false);
    s.config.pools.get_mut("max").unwrap().exclude_models =
        Some(vec!["claude-opus-5-6".into(), "claude-sonnet-5-6".into(), FABLE.into()]);

    for model in ["claude-opus-5-6", "claude-sonnet-5-6"] {
        assert_eq!(choice::maker(model), Some("anthropic"));
        for effort in Effort::ALL {
            assert!(Cli::Claude.takes(model, effort));
            let err = s
                .operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "account": "max", "model": model, "effort": effort.as_str()}}))
                .unwrap_err();
            assert!(err.message.contains("excludes"), "{model} {effort:?}: {}", err.message);
            s.operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "account": "team", "model": model, "effort": effort.as_str()}}))
                .unwrap();
        }
    }

    s.config.pools.get_mut("max").unwrap().exclude_models = Some(vec![FABLE.into()]);
    let empty = pools::Reservations::default();
    let held_56 = pools::Reservations(
        [("web-2/builder".to_owned(), (Cli::Claude, Some("max".to_owned()), "claude-opus-5-6".to_owned(), 200.0))]
            .into_iter()
            .collect(),
    );
    let max_before = pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, OPUS, &empty, None);
    let team_before = pools::quote(&s.state, s.ctx(), Some("team"), Cli::Claude, OPUS, &empty, None);
    let team_after = pools::quote(&s.state, s.ctx(), Some("team"), Cli::Claude, OPUS, &held_56, None);
    assert_eq!((team_after.spare, team_after.factor), (team_before.spare, team_before.factor));
    let expected = pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, OPUS, &held_56, None);
    assert!(expected.open && expected.factor > max_before.factor, "before={max_before:?} after={expected:?}");
    for model in [OPUS, "claude-sonnet-5-5", "claude-opus-5-6", "claude-sonnet-5-6"] {
        let q = pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, model, &held_56, None);
        assert!(q.open && q.factor == expected.factor && q.spare == expected.spare, "{model}: {q:?}");
    }
    let fable_limit = mork_types::usage::Limit {
        cli: Cli::Claude,
        account: Some(Account { id: "max".into(), plan: "max".into() }),
        bucket: "fable".into(),
        window: "week".into(),
        percent: Some(100),
        resets_at: Some((s.now + DAY_MS) / 1000),
        reached: true,
        seen_ms: s.now,
    };
    s.state.limits.insert(fable_limit.key(), fable_limit);
    assert!(!pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, FABLE, &empty, None).open);
    for model in ["claude-opus-5-6", "claude-sonnet-5-6"] {
        assert!(pools::quote(&s.state, s.ctx(), Some("max"), Cli::Claude, model, &empty, None).open);
    }
}

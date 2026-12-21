// Vibe catalog, monthly quota gating, 13/3 ranking conversion, fail-closed checks, and switching.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use common::Sim;
use mork_core::agents::cache;
use mork_core::agents::choice::{self, Why};
use mork_core::agents::pools::{self, Reservations};
use mork_core::agents::resets;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::views::burn::{self, QuotaPool};
use mork_types::choice::{Difficulty, Scores};
use mork_types::config::{Cli, Effort, MISTRAL_5_0_FLASH, MISTRAL_5_FLASH, Wall, cli_of_model};
use mork_types::cost::Tokens;
use mork_types::state::{Agent, AgentStatus, Choice, Owed, Retiring};
use mork_types::usage::{
    Account, Held, LIMIT_WINDOW, Limit, Stance, VibeAuth, VibeBudget, VibeIdentity, VibePoolStatus,
};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
const DAY_MS: i64 = 24 * 3600 * 1000;
const SOL: (&str, &str, &str) = ("codex", "gpt-6.2-sol", "xhigh");
const FLASH: (&str, &str, &str) = ("vibe", MISTRAL_5_FLASH, "max");

fn identity(suffix: &str) -> VibeIdentity {
    VibeIdentity {
        account_id: format!("acct-{suffix}"),
        organization_id: format!("org-{suffix}"),
        workspace_id: format!("ws-{suffix}"),
    }
}

fn vibe_month(id: &VibeIdentity, percent: Option<u32>, reset_ms: Option<i64>, seen_ms: i64, reached: bool) -> Limit {
    Limit {
        cli: Cli::Vibe,
        account: Some(Account { id: id.key(), plan: "pro".into() }),
        bucket: "account".into(),
        window: "month".into(),
        percent,
        resets_at: reset_ms.map(|ms| ms / 1000),
        reached,
        seen_ms,
    }
}

type ScoreRow<'a> = (&'a str, (&'a str, &'a str, &'a str), f64, f64);

fn vibe_table(rows: &[ScoreRow<'_>]) -> Scores {
    let scores: Vec<Value> = rows
        .iter()
        .map(|(seat, (cli, model, effort), elo, price)| {
            json!({"seat": seat, "cli": cli, "model": model, "effort": effort, "elo": elo, "price": price})
        })
        .collect();
    let table = json!({
        "demand": {"default": [100, 100, 100, 100, 100]},
        "fixed": {"pulse": 2.5, "deep-sweep": 3.5, "dream": 2.5, "pr-review": 3.0},
        "scores": scores,
    });
    Scores::parse(&table.to_string()).unwrap()
}

fn budget(amount: f64, currency: Option<&str>, reset_ms: i64, seen_ms: i64) -> VibeBudget {
    VibeBudget { amount, currency: currency.map(str::to_owned), reset_ms, seen_ms }
}

fn setup_vibe(amount: f64, currency: Option<&str>) -> (Sim, VibeIdentity) {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.price_pool("vibe", 15);
    let id = identity("1");
    let reset = s.now + 15 * DAY_MS;
    s.vibe_status = VibePoolStatus::ready_with(id.clone(), "vibe-stamp-1", budget(amount, currency, reset, s.now));
    let lim = vibe_month(&id, Some(20), Some(reset), s.now, false);
    s.state.limits.insert(lim.key(), lim);
    (s, id)
}

fn rated_builder(s: &Sim, words: &str) -> Agent {
    let mut a = s.state.agents[BUILDER].clone();
    a.difficulty = Some(Difficulty::parse(words).unwrap());
    a
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

// Card synthetic examples: USD 300 and EUR 255 yield 1/3 monthly pt/USD; $0.67 costs ~0.223333 monthly and
// ~0.967778 weekly-equivalent; USD 150 doubles both; 50% usage leaves the rate unchanged; mid-period updates apply at once.
#[test]
fn synthetic_allowance_rate_examples_reservations_and_ranking_once_by_13_over_3() {
    assert_eq!(mork_types::config::vibe_units_per_usd("USD"), Some(1.0));
    assert_eq!(mork_types::config::vibe_units_per_usd("EUR"), Some(0.85));
    assert_eq!(mork_types::config::vibe_units_per_usd("GBP"), None);
    assert_eq!(mork_types::config::vibe_units_per_usd("JPY"), None);
    assert_eq!(mork_types::config::vibe_units_per_usd(""), None);

    let (mut s, id) = setup_vibe(300.0, Some("USD"));
    let reset = s.now + 15 * DAY_MS;
    let start = mork_types::usage::prev_month_ms(reset).unwrap();
    let length = reset - start;
    s.now = start + length / 2;
    s.vibe_status = VibePoolStatus::ready_with(id.clone(), "vibe-stamp-1", budget(300.0, Some("USD"), reset, s.now));
    let lim = vibe_month(&id, Some(50), Some(reset), s.now, false);
    s.state.limits.insert(lim.key(), lim);
    s.scores = vibe_table(&[("builder.backend", FLASH, 1200.0, 0.67)]);

    let usd_rate = mork_core::agents::vibe_quota::rate(&s.vibe_status, s.now).unwrap();
    assert!(near(usd_rate, 1.0 / 3.0), "got {usd_rate}");
    assert!(near(0.67 * usd_rate, 0.22333333333333333), "monthly {}", 0.67 * usd_rate);
    assert!((0.67 * usd_rate * (13.0 / 3.0) - 0.967778).abs() < 1e-6);

    // EUR 255 gives the exact same rate, and legacy points_per_dollar cannot override it.
    s.config.pools.get_mut("vibe").unwrap().points_per_dollar = Some(99.0);
    let eur_status = VibePoolStatus::ready_with(id.clone(), "vibe-stamp-1", budget(255.0, Some("EUR"), reset, s.now));
    let eur_rate = mork_core::agents::vibe_quota::rate(&eur_status, s.now).unwrap();
    assert!(near(eur_rate, 1.0 / 3.0), "got {eur_rate}");
    s.config.pools.get_mut("vibe").unwrap().points_per_dollar = None;

    let a = rated_builder(&s, "backend=3.0");
    let picked = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap();
    let cand = &picked.record["candidates"][0];
    assert!(near(cand["price"].as_f64().unwrap(), 0.67 / 3.0 * (13.0 / 3.0)), "{cand}");
    assert!(near(cand["factor"].as_f64().unwrap(), 1.0), "{cand}");
    assert_eq!(picked.record["price_unit"], "weekly_quota_points");

    // Existing $30 reservation holds 10.0 monthly points at USD 300 (quota left 40% => factor 0.5/0.4 = 1.25).
    let res = Reservations(BTreeMap::from([("other/builder".into(), (Cli::Vibe, None, MISTRAL_5_FLASH.into(), 30.0))]));
    let q_300 = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &res, None);
    assert!(q_300.open && near(q_300.factor, 1.25), "got factor {}", q_300.factor);

    // Mid-period allowance cut to USD 150 doubles rate, ranking price, and existing reservation immediately.
    s.vibe_status = VibePoolStatus::ready_with(id, "vibe-stamp-1", budget(150.0, Some("USD"), reset, s.now));
    let rate_150 = mork_core::agents::vibe_quota::rate(&s.vibe_status, s.now).unwrap();
    assert!(near(rate_150, 2.0 / 3.0), "got {rate_150}");
    let picked_150 = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap();
    let cand_150 = &picked_150.record["candidates"][0];
    assert!(near(cand_150["price"].as_f64().unwrap(), cand["price"].as_f64().unwrap() * 2.0), "{cand_150}");
    // $30 reservation now holds 20.0 monthly points (quota left 30% => factor 0.5/0.3 = 5/3).
    let q_150 = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &res, None);
    assert!(q_150.open && near(q_150.factor, 5.0 / 3.0), "got factor {}", q_150.factor);
}

#[test]
fn vibe_fails_closed_for_auth_billing_staleness_and_burn_never_waives_it() {
    let (mut s, id) = setup_vibe(300.0, Some("USD"));
    let reset = s.now + 15 * DAY_MS;
    s.scores = vibe_table(&[("builder.backend", FLASH, 1500.0, 0.5), ("builder.backend", SOL, 1000.0, 1.0)]);
    s.state.stances.insert("vibe".into(), Held { pool: "vibe".into(), stance: Stance::Burn, until_ms: None });
    let a = rated_builder(&s, "backend=3.0");
    let empty = Reservations::default();

    for auth in [
        VibeAuth::Missing,
        VibeAuth::Expired,
        VibeAuth::Unavailable,
        VibeAuth::NotPro,
        VibeAuth::PaygBlocked,
        VibeAuth::IdentityChanged,
    ] {
        s.vibe_status = VibePoolStatus {
            auth,
            identity: Some(id.clone()),
            stamp: Some("s".into()),
            detail: None,
            budget: Some(budget(300.0, Some("USD"), reset, s.now)),
        };
        let q = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &empty, None);
        assert!(!q.open && q.auth_blocked, "{auth:?} must fail closed even under Burn");
        assert_eq!(choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap().choice.cli, Cli::Codex);
    }

    // Ready status with blank or missing identity still fails closed.
    s.vibe_status = VibePoolStatus {
        auth: VibeAuth::Ready,
        identity: None,
        stamp: Some("s".into()),
        detail: None,
        budget: Some(budget(300.0, Some("USD"), reset, s.now)),
    };
    assert!(!pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &empty, None).open);

    // Restoring Ready with wrong-identity reading fails closed; fresh matching reading opens.
    let other = identity("2");
    s.vibe_status = VibePoolStatus::ready_with(other, "s2", budget(300.0, Some("USD"), reset, s.now));
    assert!(!pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &empty, None).open);
    s.vibe_status = VibePoolStatus::ready_with(id.clone(), "s1", budget(300.0, Some("USD"), reset, s.now));
    assert!(pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &empty, None).open);

    // Missing/stale/expired budget or missing/unsupported currency fail auto-selection even under Burn and old config.
    s.config.pools.get_mut("vibe").unwrap().points_per_dollar = Some(0.30);
    for (bad_budget, needle) in [
        (None, "allowance is missing"),
        (Some(budget(300.0, None, reset, s.now)), "currency is missing"),
        (Some(budget(300.0, Some("JPY"), reset, s.now)), "currency JPY is unsupported"),
        (Some(budget(300.0, Some("bad"), reset, s.now)), "currency BAD is unsupported"),
        (Some(budget(300.0, Some("BAD-X"), reset, s.now)), "currency is missing"),
        (Some(budget(300.0, Some("USD"), reset, s.now - 10 * 60_000 - 1)), "stale"),
        (Some(budget(300.0, Some("USD"), s.now, s.now)), "reset_at has passed"),
    ] {
        s.vibe_status = VibePoolStatus {
            auth: VibeAuth::Ready,
            identity: Some(id.clone()),
            stamp: Some("s1".into()),
            detail: None,
            budget: bad_budget,
        };
        assert_eq!(choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap().choice.cli, Cli::Codex);
        let vibe_only = vibe_table(&[("builder.backend", FLASH, 1500.0, 0.5)]);
        let orig = std::mem::replace(&mut s.scores, vibe_only);
        let err = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).err().unwrap();
        s.scores = orig;
        assert!(err.contains(needle), "expected {needle:?} in {err:?}");
    }
    s.config.pools.get_mut("vibe").unwrap().points_per_dollar = None;
    s.vibe_status = VibePoolStatus::ready_with(id.clone(), "s1", budget(300.0, Some("USD"), reset, s.now));

    // Stale (>10m), missing percent, missing reset, and expired reset all fail closed under Burn.
    let reset = s.now + 15 * DAY_MS;
    for bad in [
        vibe_month(&id, Some(20), Some(reset), s.now - 10 * 60_000 - 1, false),
        vibe_month(&id, None, Some(reset), s.now, false),
        vibe_month(&id, Some(20), None, s.now, false),
        vibe_month(&id, Some(20), Some(s.now), s.now, false),
    ] {
        s.state.limits.insert(bad.key(), bad);
        let q = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &empty, None);
        assert!(!q.open && q.auth_blocked, "bad month reading must fail closed under Burn");
    }

    // Exhausted monthly quota (percent >= 100 even with reached=false) closes Vibe and falls back to Codex.
    let exhausted = vibe_month(&id, Some(100), Some(reset), s.now, false);
    s.state.limits.insert(exhausted.key(), exhausted);
    let q = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &empty, None);
    assert!(!q.open && q.reached);
    assert_eq!(choice::choose(&s.state, s.ctx(), &a, Why::Start, None).unwrap().choice.cli, Cli::Codex);

    // Unattributed 402/limit stop closes Vibe even while the monthly reading shows 20%.
    let ok = vibe_month(&id, Some(20), Some(reset), s.now, false);
    s.state.limits.insert(ok.key(), ok);
    let stop = Limit {
        cli: Cli::Vibe,
        account: None,
        bucket: "account".into(),
        window: LIMIT_WINDOW.into(),
        percent: None,
        resets_at: Some((s.now + 3_600_000) / 1000),
        reached: true,
        seen_ms: s.now,
    };
    s.state.limits.insert(stop.key(), stop);
    let q = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &empty, None);
    assert!(!q.open && q.reached);
}

#[test]
fn fresh_zero_percent_month_gives_no_untouched_spare_and_missing_monthly_takes_priority() {
    let (mut s, id) = setup_vibe(300.0, None);
    s.scores = vibe_table(&[("builder.backend", FLASH, 1500.0, 0.5)]);
    let a = rated_builder(&s, "backend=3.0");
    // Missing [pools.vibe].monthly reports the missing monthly price without adding a Vibe rate note.
    s.config.pools.remove("vibe");
    let err_unpriced = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).err().unwrap();
    assert!(err_unpriced.contains("[pools] has no monthly price for vibe"), "{err_unpriced}");
    assert!(!err_unpriced.contains("currency is missing"), "{err_unpriced}");

    // With monthly set and currency missing, choice fails with the currency reason.
    s.price_pool("vibe", 15);
    let err = choice::choose(&s.state, s.ctx(), &a, Why::Start, None).err().unwrap();
    assert!(err.contains("Vibe billing currency is missing"), "{err}");

    // At the exact start of a fresh month (elapsed == 0), spare is 0 (never 50) while remaining open.
    let reset = s.now + 31 * DAY_MS;
    let start = mork_types::usage::prev_month_ms(reset).unwrap();
    s.now = start;
    s.vibe_status = VibePoolStatus::ready_with(id.clone(), "vibe-stamp-1", budget(300.0, Some("USD"), reset, s.now));
    let fresh = vibe_month(&id, Some(0), Some(reset), s.now, false);
    s.state.limits.insert(fresh.key(), fresh);
    let q = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &Reservations::default(), None);
    assert!(q.open && q.spare == 0 && near(q.factor, 1.0));
}

#[test]
fn launched_and_manual_vibe_seats_hold_when_eligibility_breaks_and_discard_old_identity() {
    let (mut s, id) = setup_vibe(300.0, Some("USD"));
    let reset = s.now + 15 * DAY_MS;
    s.scores = vibe_table(&[("builder.backend", FLASH, 1500.0, 0.5), ("builder.backend", SOL, 1000.0, 1.0)]);
    let b = s.state.agents.get_mut(BUILDER).unwrap();
    b.difficulty = Some(Difficulty::parse("backend=3.0").unwrap());
    b.choice = Some(Choice {
        cli: Cli::Vibe,
        account: None,
        model: MISTRAL_5_FLASH.into(),
        effort: Effort::Max,
        by: choice::ENGINE.into(),
    });
    b.pending = None;
    b.session_started = true;
    b.owed = Some(Owed::Wake);
    assert!(!choice::held(&s.state, &s.state.agents[BUILDER], s.ctx()));

    // PAYG turning on holds even an already-launched engine-chosen Vibe seat.
    s.vibe_status.auth = VibeAuth::PaygBlocked;
    assert!(choice::held(&s.state, &s.state.agents[BUILDER], s.ctx()));

    // Manual pick still runs when Ready with missing/unsupported currency, and stops when monthly billing is stale.
    s.vibe_status = VibePoolStatus::ready_with(id.clone(), "s1", budget(300.0, None, reset, s.now));
    let b = s.state.agents.get_mut(BUILDER).unwrap();
    b.choice.as_mut().unwrap().by = "operator".into();
    assert!(mork_core::agents::turns::due(&s.state, s.ctx()).contains(&BUILDER.into()));
    let stale = vibe_month(&id, Some(20), Some(reset), s.now - 11 * 60_000, false);
    s.state.limits.insert(stale.key(), stale);
    assert!(!mork_core::agents::turns::due(&s.state, s.ctx()).contains(&BUILDER.into()));

    // Whole Vibe read carrying a new identity removes the prior identity's Limit row.
    let new_id = identity("new");
    let fresh = vibe_month(&new_id, Some(5), Some(s.now + 25 * DAY_MS), s.now, false);
    let old_key = vibe_month(&id, Some(20), Some(s.now + 15 * DAY_MS), s.now, false).key();
    s.apply(Event::LimitsSeen { limits: vec![fresh.clone()], at: None, whole: Some(Cli::Vibe) });
    assert!(!s.state.limits.contains_key(&old_key));
    assert_eq!(s.state.limits.get(&fresh.key()), Some(&fresh));
}

#[test]
fn stance_until_reset_uses_month_early_reset_stays_refused_and_switches_start_fresh() {
    let (mut s, id) = setup_vibe(300.0, Some("USD"));
    let reset = s.now + 12 * DAY_MS;
    let lim = vibe_month(&id, Some(10), Some(reset), s.now, false);
    s.state.limits.insert(lim.key(), lim);
    let answer = s.operator(json!({"stance": {"pool": "vibe", "stance": "save", "until-reset": true}})).unwrap();
    assert_eq!(answer["stance"]["until_ms"], reset / 1000 * 1000);
    assert!(!resets::supported("vibe"));
    let refused = s.operator(common::reset_command("vibe", reset)).unwrap_err();
    assert!(refused.message.contains("early resets are supported only"), "{refused:?}");

    // Single-effort error omits a leading "or"; maker & cli_of_model handle both ids; cache lifetime is 0.
    let bad_effort =
        s.operator(json!({"pick": {"agent": BUILDER, "model": MISTRAL_5_FLASH, "effort": "high"}})).unwrap_err();
    assert!(bad_effort.message.contains("name an effort, max"), "{bad_effort:?}");
    assert!(!bad_effort.message.contains(" or max"), "{bad_effort:?}");
    assert_eq!(choice::maker(MISTRAL_5_FLASH), Some("mistral"));
    assert_eq!(choice::maker(MISTRAL_5_0_FLASH), Some("mistral"));
    assert_eq!(cli_of_model(MISTRAL_5_FLASH), Some(Cli::Vibe));
    assert_eq!(cli_of_model(MISTRAL_5_0_FLASH), Some(Cli::Vibe));
    assert_eq!(cache::lifetime_ms(Cli::Vibe), 0);
    s.config.seats.entry("builder".into()).or_default().wall = Some(Wall::None);
    assert!(
        mork_core::agents::models::choices_for(&s.state, &s.config, &s.state.agents[BUILDER])
            .iter()
            .all(|m| m.cli != Cli::Vibe)
    );
    s.config.seats.entry("builder".into()).or_default().wall = Some(Wall::Full);

    // Re-picking Vibe with a different model triggers a fresh session flag.
    let b = s.state.agents.get_mut(BUILDER).unwrap();
    b.choice = Some(Choice {
        cli: Cli::Vibe,
        account: None,
        model: MISTRAL_5_0_FLASH.into(),
        effort: Effort::Max,
        by: "operator".into(),
    });
    b.pending = None;
    let picked = s.operator(json!({"pick": {"agent": BUILDER, "model": MISTRAL_5_FLASH, "effort": "max"}})).unwrap();
    assert_eq!(picked["pick"]["fresh"], true);

    // Token pricing applies VIBE_PRICES to both catalog and resolved model ids.
    let tokens = Tokens { input: 1_000_000, cache_read: 1_000_000, cache_write: 0, output: 1_000_000 };
    let mut sim = Sim::new();
    sim.through_brief(CARD, "web");
    let (job_id, _) = sim.turn_started_with_argv(BUILDER, &["vibe", "--model", MISTRAL_5_0_FLASH, "--effort", "max"]);
    let b = sim.state.agents.get_mut(BUILDER).unwrap();
    b.retiring = Some(Retiring { remove: false, asked: false, resumed: false });
    b.status = AgentStatus::Idle;
    let session = SessionSeen {
        started: true,
        answered: true,
        token_totals: BTreeMap::from([("t1".into(), tokens)]),
        ..SessionSeen::default()
    };
    sim.apply(Event::JobEnded { id: job_id.clone(), end: JobEnd::Finished { reply: Ok(json!({})), session } });
    // $0.21 + $0.025 + $0.60 = $0.835 = 835_000 micro-dollars.
    let cost = sim.journal.iter().find(|(_, k, _, d)| k == "cost" && d["job"] == job_id.as_str()).unwrap();
    assert_eq!(cost.3["delta"], 835_000);
}

#[test]
fn burn_cards_left_reads_full_month_while_keeping_seven_day_totals() {
    let now = 1_800_000_000_000_i64;
    let since = now - 7 * DAY_MS;
    let reset = now + 5 * DAY_MS;
    let month_len = 30 * DAY_MS;
    let old_cost_data = json!({"cli": "vibe", "model": MISTRAL_5_FLASH, "delta": 50_000, "agent": "c1/builder"});
    let recent_cost_data = json!({"cli": "vibe", "model": MISTRAL_5_FLASH, "delta": 100_000, "agent": "c2/builder"});
    let old = (now - 20 * DAY_MS, Some("c1"), "cost", &old_cost_data);
    let recent = (now - 2 * DAY_MS, Some("c2"), "cost", &recent_cost_data);
    let vibe_pool = QuotaPool {
        id: "vibe".into(),
        name: "vibe".into(),
        window: "month".into(),
        cli: Cli::Vibe,
        bucket: "account".into(),
        percent: Some(25),
        reached: false,
        stale: false,
        signed_out: false,
        reset_ms: Some(reset),
        length_ms: Some(month_len),
    };
    let out = burn::recent_with_pool_costs(
        since,
        &[recent],
        &[old, recent],
        &[],
        &BTreeMap::new(),
        &BTreeMap::new(),
        &[vibe_pool],
    );
    // Rolling 7-day total sees only c2 ($0.10 = 10 cents); cards_left sees both c1 and c2: 2 * 75 / 25 = 6.
    assert_eq!(out.total_cents, 10);
    let left = out.cards_left.unwrap();
    assert_eq!((left.pool_id.as_str(), left.window.as_str(), left.cards), ("vibe", "month", 6));
}

#[test]
fn vibe_auth_expired_falls_back_or_waits_and_wakes_on_ready() {
    let mut s = Sim::new();
    let now = s.now;
    s.through_brief(CARD, "web");
    s.scores = vibe_table(&[("builder.reasoning", FLASH, 1158.0, 0.23)]);
    s.config.pools.clear();
    s.config.pools.insert("vibe".into(), mork_types::config::PoolConfig { monthly: Some(15), ..Default::default() });
    s.vibe_status = VibePoolStatus::ready_with(identity("a"), "s1", budget(300.0, Some("USD"), now + 10 * DAY_MS, now));
    s.apply(Event::LimitsSeen {
        limits: vec![vibe_month(&identity("a"), Some(10), Some(now + 10 * DAY_MS), now, false)],
        at: None,
        whole: None,
    });
    s.state.agents.get_mut(&mork_types::AgentKey::new(BUILDER)).unwrap().choice = Some(Choice {
        cli: Cli::Vibe,
        account: None,
        model: MISTRAL_5_FLASH.into(),
        effort: Effort::Max,
        by: "engine".into(),
    });

    let (job_id, _) = s.turn_started_with_argv(BUILDER, &["vibe-app-server", "--disable-external-monitoring"]);
    s.state.jobs.get_mut(&job_id).unwrap().spec.live = Some(mork_types::job::Live::Vibe {
        session: None,
        new_session: Some("11111111-1111-4111-8111-111111111111".into()),
        cwd: "/work/web".into(),
        images: vec![],
        model: MISTRAL_5_FLASH.into(),
        effort: Effort::Max,
        web: false,
        style: None,
    });
    // Mid-turn auth expiry with no other open pool parks the seat waiting on "vibe" sign-in.
    s.vibe_status = VibePoolStatus {
        auth: VibeAuth::Expired,
        identity: Some(identity("a")),
        stamp: Some("s1".into()),
        detail: None,
        budget: None,
    };
    let expired = SessionSeen {
        started: true,
        auth_expired: true,
        selection: mork_types::cost::Selection::from_spec(&s.state.jobs[&job_id].spec),
        ..SessionSeen::default()
    };
    s.apply(Event::JobEnded {
        id: job_id,
        end: JobEnd::Finished { reply: Err("sign_in_expired".into()), session: expired },
    });
    let agent = &s.state.agents[&mork_types::AgentKey::new(BUILDER)];
    assert!(
        matches!(&agent.status, AgentStatus::Waiting { pool: Some(w), .. } if w.pool == "vibe"),
        "{:?}",
        agent.status
    );
    assert_eq!(agent.not_before, Some(i64::MAX));

    // Re-authenticating Vibe wakes the waiting seat on Tick.
    s.vibe_status = VibePoolStatus::ready_with(identity("a"), "s2", budget(300.0, Some("USD"), now + 10 * DAY_MS, now));
    s.apply(Event::Tick);
    let agent = &s.state.agents[&mork_types::AgentKey::new(BUILDER)];
    assert_eq!(agent.status, AgentStatus::Idle);
    assert_eq!(agent.not_before, None);
}

#[test]
fn vibe_selection_from_spec_prices_vibe_app_server_jobs() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let (job_id, _) = s.turn_started_with_argv(BUILDER, &["vibe-app-server", "--disable-external-monitoring"]);
    s.state.jobs.get_mut(&job_id).unwrap().spec.live = Some(mork_types::job::Live::Vibe {
        session: None,
        new_session: Some("22222222-2222-4222-8222-222222222222".into()),
        cwd: "/work/web".into(),
        images: vec![],
        model: MISTRAL_5_FLASH.into(),
        effort: Effort::Max,
        web: false,
        style: None,
    });
    let selection = mork_types::cost::Selection::from_spec(&s.state.jobs[&job_id].spec);
    assert_eq!(
        selection,
        Some(mork_types::cost::Selection { cli: Cli::Vibe, model: MISTRAL_5_FLASH.into(), effort: Effort::Max })
    );
    let tokens = Tokens { input: 1_000_000, cache_read: 0, cache_write: 0, output: 1_000_000 };
    let b = s.state.agents.get_mut(BUILDER).unwrap();
    b.retiring = Some(Retiring { remove: false, asked: false, resumed: false });
    b.status = AgentStatus::Idle;
    let session = SessionSeen {
        started: true,
        answered: true,
        selection,
        token_totals: BTreeMap::from([("s1".into(), tokens)]),
        ..SessionSeen::default()
    };
    s.apply(Event::JobEnded { id: job_id.clone(), end: JobEnd::Finished { reply: Ok(json!({})), session } });
    // $0.21 + $0.60 = $0.81 = 810_000 micro-dollars.
    let cost = s.journal.iter().find(|(_, k, _, d)| k == "cost" && d["job"] == job_id.as_str()).unwrap();
    assert_eq!(cost.3["delta"], 810_000);
    assert_eq!(cost.3["cli"], "vibe");
    assert_eq!(cost.3["model"], MISTRAL_5_FLASH);
}

#[test]
fn unusable_vibe_rate_holds_launched_engine_seat_and_moves_it_off_vibe() {
    let mut s = Sim::new();
    let now = s.now;
    let reset = now + 15 * DAY_MS;
    s.through_brief(CARD, "web");
    s.scores = vibe_table(&[("builder.ui", FLASH, 1672.0, 0.29), ("builder.ui", SOL, 1200.0, 0.50)]);
    s.config.pools.insert("vibe".into(), mork_types::config::PoolConfig { monthly: Some(15), ..Default::default() });
    s.vibe_status = VibePoolStatus::ready_with(identity("a"), "s1", budget(300.0, Some("USD"), reset, now));
    s.apply(Event::LimitsSeen {
        limits: vec![vibe_month(&identity("a"), Some(10), Some(reset), now, false)],
        at: None,
        whole: None,
    });
    let key = mork_types::AgentKey::new(BUILDER);
    {
        let a = s.state.agents.get_mut(&key).unwrap();
        a.difficulty = Some(Difficulty::parse("ui=3.0").unwrap());
        a.session_started = true;
        a.choice = Some(Choice {
            cli: Cli::Vibe,
            account: None,
            model: MISTRAL_5_FLASH.into(),
            effort: Effort::Max,
            by: "engine".into(),
        });
    }
    assert!(!choice::held(&s.state, &s.state.agents[&key], s.ctx()));

    // Unsupported currency holds the already-launched engine-chosen Vibe seat even with legacy points_per_dollar.
    s.config.pools.get_mut("vibe").unwrap().points_per_dollar = Some(0.30);
    s.vibe_status = VibePoolStatus::ready_with(identity("a"), "s1", budget(300.0, Some("GBP"), reset, now));
    assert!(choice::held(&s.state, &s.state.agents[&key], s.ctx()));

    // On Tick, rechoose moves the held seat off Vibe onto Codex instead of running with 0 reserved monthly points.
    s.state.agents.get_mut(&key).unwrap().owed = Some(mork_types::state::Owed::Wake);
    s.apply(Event::Tick);
    let next = s.state.agents[&key].pending.as_ref().or(s.state.agents[&key].choice.as_ref()).unwrap();
    assert_eq!(next.cli, Cli::Codex);
}

#[test]
fn unpriced_or_removed_vibe_pool_moves_launched_engine_seat_and_keeps_manual_pick() {
    let setup = |by: &str| {
        let (mut s, _id) = setup_vibe(300.0, Some("USD"));
        s.scores = vibe_table(&[("builder.ui", FLASH, 1672.0, 0.29), ("builder.ui", SOL, 1200.0, 0.50)]);
        let key = mork_types::AgentKey::new(BUILDER);
        let a = s.state.agents.get_mut(&key).unwrap();
        a.difficulty = Some(Difficulty::parse("ui=3.0").unwrap());
        a.session_started = true;
        a.pending = None;
        a.choice = Some(Choice {
            cli: Cli::Vibe,
            account: None,
            model: MISTRAL_5_FLASH.into(),
            effort: Effort::Max,
            by: by.into(),
        });
        a.owed = Some(Owed::Wake);
        (s, key)
    };

    // Removing [pools.vibe] moves a launched engine-chosen Vibe seat onto Codex.
    let (mut s, key) = setup(choice::ENGINE);
    s.config.pools.remove("vibe");
    assert!(choice::held(&s.state, &s.state.agents[&key], s.ctx()));
    s.apply(Event::Tick);
    assert_eq!(s.state.agents[&key].pending.as_ref().or(s.state.agents[&key].choice.as_ref()).unwrap().cli, Cli::Codex);

    // Dropping only monthly (even with legacy points_per_dollar present) also moves a launched engine-chosen seat.
    let (mut s, key) = setup(choice::ENGINE);
    let pool = s.config.pools.get_mut("vibe").unwrap();
    pool.monthly = None;
    pool.points_per_dollar = Some(0.30);
    assert!(choice::held(&s.state, &s.state.agents[&key], s.ctx()));
    s.apply(Event::Tick);
    assert_eq!(s.state.agents[&key].pending.as_ref().or(s.state.agents[&key].choice.as_ref()).unwrap().cli, Cli::Codex);

    // An operator's manual Vibe pick keeps running without [pools.vibe].
    let (mut s, key) = setup("operator");
    s.config.pools.remove("vibe");
    assert!(!choice::held(&s.state, &s.state.agents[&key], s.ctx()));
}

#[test]
fn vibe_monthly_reservations_cap_spare_in_normal_and_burn_stances() {
    let mut s = Sim::new();
    let now = s.now;
    s.config.pools.insert("vibe".into(), mork_types::config::PoolConfig { monthly: Some(15), ..Default::default() });
    // 80% through a 30-day month (6 days left) with 8% used => projected 10%, unreserved spare = 72.
    let reset = now + 6 * DAY_MS;
    // USD 100 allowance gives 1.0 monthly point per estimated USD.
    s.vibe_status = VibePoolStatus::ready_with(identity("a"), "s1", budget(100.0, Some("USD"), reset, now));
    s.state.limits.insert("vibe/account/month".into(), vibe_month(&identity("a"), Some(8), Some(reset), now, false));

    let q0 = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &Reservations::default(), None);
    assert!(q0.open && q0.spare == 72, "got spare {}", q0.spare);

    let half_reserved =
        Reservations(BTreeMap::from([("c1/builder".into(), (Cli::Vibe, None, MISTRAL_5_FLASH.into(), 50.0))]));
    let q50 = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &half_reserved, None);
    assert!(q50.open && q50.spare == 42, "50 reserved should cap spare at 42, got {}", q50.spare);

    let full_reserved =
        Reservations(BTreeMap::from([("c1/builder".into(), (Cli::Vibe, None, MISTRAL_5_FLASH.into(), 92.0))]));
    let q92 = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &full_reserved, None);
    assert!(q92.open && q92.spare == 0, "92 reserved must reduce spare to 0, got {}", q92.spare);

    // Burn stance still respects monthly headroom after reservations.
    s.state.stances.insert("vibe".into(), Held { pool: "vibe".into(), stance: Stance::Burn, until_ms: None });
    let q_burn = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &full_reserved, None);
    assert!(q_burn.open && q_burn.spare == 0, "Burn must still cap spare by monthly headroom, got {}", q_burn.spare);
}

#[test]
fn in_flight_vibe_poll_cannot_lift_newer_quota_stop() {
    let mut s = Sim::new();
    let now = s.now;
    let id = identity("a");
    let reset = now + 15 * DAY_MS;
    s.vibe_status = VibePoolStatus::ready_with(id.clone(), "s1", budget(300.0, Some("USD"), reset, now));

    // Initial fresh monthly reading opens Vibe.
    s.apply(Event::LimitsSeen {
        limits: vec![vibe_month(&id, Some(40), Some(reset), now - 5_000, false)],
        at: None,
        whole: Some(Cli::Vibe),
    });
    assert!(pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &Reservations::default(), None).open);

    // A turn hits usage_limit (no reset reported) at `now`.
    let stop = Limit {
        cli: Cli::Vibe,
        account: Some(Account { id: id.key(), plan: "pro".into() }),
        bucket: "account".into(),
        window: LIMIT_WINDOW.into(),
        percent: None,
        resets_at: None,
        reached: true,
        seen_ms: now,
    };
    s.apply(Event::LimitsSeen { limits: vec![stop], at: None, whole: None });
    let q = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &Reservations::default(), None);
    assert!(!q.open && q.reached);

    // An in-flight billing poll started before or at the stop must NOT lift the stop.
    s.apply(Event::LimitsSeen {
        limits: vec![vibe_month(&id, Some(45), Some(reset), now - 500, false)],
        at: None,
        whole: Some(Cli::Vibe),
    });
    let q_stale_poll =
        pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &Reservations::default(), None);
    assert!(!q_stale_poll.open && q_stale_poll.reached, "in-flight poll erased newer Vibe quota stop");

    // A later billing poll started strictly after the stop lifts the reset-less stop.
    s.now = now + 60_000;
    s.apply(Event::LimitsSeen {
        limits: vec![vibe_month(&id, Some(45), Some(reset), s.now, false)],
        at: None,
        whole: Some(Cli::Vibe),
    });
    let q_after = pools::quote(&s.state, s.ctx(), None, Cli::Vibe, MISTRAL_5_FLASH, &Reservations::default(), None);
    assert!(q_after.open && !q_after.reached);
}

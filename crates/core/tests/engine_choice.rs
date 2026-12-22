// fac-835: the engine chooses a seat's model and effort from its rating, the score table, the pools' quota rates and pace.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::Sim;
use mork_core::agents::choice::{self, Why};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::choice::{Difficulty, Scores};
use mork_types::config::{Cli, Effort};
use mork_types::reply::Role;
use mork_types::state::{Agent, AgentStatus, Choice, Owed, Retiring, Sender};
use mork_types::usage::{LIMIT_WINDOW, Limit, ResetEntry, ResetSource, Stance};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
const SOL: (&str, &str, &str) = ("codex", "gpt-6.2-sol", "xhigh");
const NEON: (&str, &str, &str) = ("agy", "gemini-4-neon", "high");
const OPUS: (&str, &str, &str) = ("claude", "claude-opus-5-5", "high");
const AGY_OPUS: (&str, &str, &str) = ("agy", "claude-opus-5-5", "high");
const DAY_MS: i64 = 24 * 3600 * 1000;
const HOUR_MS: i64 = 3600 * 1000;

// A score row: its seat key, its CLI, model and effort, its Elo and its API dollars per task.
type ScoreRow<'a> = (&'a str, (&'a str, &'a str, &'a str), f64, f64);

fn table(rows: &[ScoreRow<'_>], extra: Value) -> Scores {
    let rows: Vec<Value> = rows
        .iter()
        .map(|(seat, (cli, model, effort), elo, price)| {
            json!({"seat": seat, "cli": cli, "model": model, "effort": effort, "elo": elo, "price": price})
        })
        .collect();
    let mut t = json!({"demand": {"default": [100, 100, 100, 100, 100]},
                       "fixed": {"pulse": 2.5, "deep-sweep": 3.5, "dream": 2.5, "pr-review": 3.0}, "scores": rows});
    if let (Some(t), Value::Object(extra)) = (t.as_object_mut(), extra) {
        t.extend(extra);
    }
    Scores::parse(&t.to_string()).unwrap()
}

// A card through brief, its builder rated `words` on an engine choice of `pair`, owed a turn.
fn card(words: &str, pair: (&str, &str, &str), by: &str) -> Sim {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.journal.clear();
    s.price_pool("agy gemini", 200);
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.difficulty = Some(Difficulty::parse(words).unwrap());
    a.choice = Some(engine(pair, by));
    a.pending = None;
    a.owed = Some(Owed::Wake);
    s
}

fn engine((cli, model, effort): (&str, &str, &str), by: &str) -> Choice {
    let cli = Cli::parse(cli).unwrap();
    let account = (cli == Cli::Claude).then(|| "live".into());
    Choice { cli, account, model: model.into(), effort: Effort::parse(effort).unwrap(), by: by.into() }
}

fn rated(s: &Sim, words: &str) -> Agent {
    let mut a = s.state.agents[BUILDER].clone();
    a.difficulty = Some(Difficulty::parse(words).unwrap());
    a
}

fn record(s: &Sim, a: &Agent) -> Value {
    choice::choose(&s.state, s.ctx(), a, Why::Start, None).unwrap().record
}

fn refusal(s: &Sim, a: &Agent) -> String {
    choice::choose(&s.state, s.ctx(), a, Why::Start, None).err().unwrap()
}

fn chosen(r: &Value) -> (String, String, String) {
    let c = &r["chosen"];
    let s = |k: &str| c[k].as_str().unwrap().to_owned();
    (s("cli"), s("model"), s("effort"))
}

fn named((cli, model, effort): (&str, &str, &str)) -> (String, String, String) {
    (cli.into(), model.into(), effort.into())
}

fn factor_of(r: &Value, model: &str) -> f64 {
    let candidates = r["candidates"].as_array().unwrap();
    candidates.iter().find(|c| c["model"] == model).unwrap()["factor"].as_f64().unwrap()
}

fn choices(s: &Sim) -> Vec<Value> {
    s.journal.iter().filter(|(_, kind, _, _)| kind == "seat.choice").map(|(_, _, _, data)| data.clone()).collect()
}

fn reading(cli: Cli, window: &str, used: u32, reset_ms: i64, reached: bool, now: i64) -> Limit {
    let bucket = "account".to_owned();
    let (window, percent, resets_at) = (window.to_owned(), Some(used), Some(reset_ms / 1000));
    Limit { cli, account: None, bucket, window, percent, resets_at, reached, seen_ms: now }
}

fn put(s: &mut Sim, l: Limit) {
    s.state.limits.insert(l.key(), l);
}

#[test]
fn the_highest_score_runs_and_a_tie_goes_to_the_earlier_row_of_the_file() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let a = rated(&s, "backend=3.0");
    let terra = ("codex", "gpt-6.1-terra", "high");
    let rows = [("builder.backend", SOL, 1000.0, 1.0), ("builder.backend", terra, 990.0, 0.1)];
    s.scores = table(&rows, json!({}));
    assert_eq!(chosen(&record(&s, &a)), named(SOL));
    // At twenty times the demand, the dearer pair's price outweighs its ten Elo.
    s.scores = table(&rows, json!({"demand": {"default": [2000, 2000, 2000, 2000, 2000]}}));
    assert_eq!(chosen(&record(&s, &a)), named(terra));

    let high = ("codex", "gpt-6.2-sol", "high");
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0), ("builder.backend", high, 1000.0, 1.0)], json!({}));
    assert_eq!(chosen(&record(&s, &a)), named(SOL));
    s.scores = table(&[("builder.backend", high, 1000.0, 1.0), ("builder.backend", SOL, 1000.0, 1.0)], json!({}));
    assert_eq!(chosen(&record(&s, &a)), named(high));
}

#[test]
fn weekly_points_and_pace_decide_across_pools_regardless_of_monthly_price() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let a = rated(&s, "backend=3.6");
    let astra = ("codex", "gpt-6.3-astra", "medium");
    let neon = ("agy", "gemini-4-neon", "medium");
    let rows = [("builder.backend", astra, 1302.0, 1.05), ("builder.backend", neon, 1298.0, 2.02)];
    s.scores = table(&rows, json!({"demand": {"default": [2000, 1300, 700, 300, 60]}}));
    s.price_pool("codex", 100);
    s.price_pool("agy gemini", 200);
    s.config.pools.get_mut("codex").unwrap().points_per_dollar = Some(0.21);
    s.config.pools.get_mut("agy gemini").unwrap().points_per_dollar = Some(0.11);
    s.state.stances.clear();
    let now = s.now;
    for cli in [Cli::Codex, Cli::Agy] {
        put(&mut s, reading(cli, "week", 50, now + 7 * DAY_MS / 2, false, now));
    }
    assert_eq!(chosen(&record(&s, &a)), named(astra));

    // At 60% used with this much time left, the weekly pace rounds to 1.607.
    put(&mut s, reading(Cli::Codex, "week", 60, now + 313_535_000, false, now));
    let r = record(&s, &a);
    assert_eq!(r["price_unit"], "weekly_quota_points");
    let demand = 460.0 * 3.0 / 13.0;
    assert!(near(r["demand"].as_f64().unwrap(), demand));
    for (pair, elo, points, pace) in [(astra, 1302.0, 0.2205, 1.607), (neon, 1298.0, 0.2222, 1.0)] {
        let c = candidate(&r, pair);
        let factor = c["factor"].as_f64().unwrap();
        assert!((factor - pace).abs() < 0.00001, "{c}");
        assert!(near(c["price"].as_f64().unwrap(), points));
        assert!(near(c["score"].as_f64().unwrap(), elo - demand * points * factor));
    }
    assert_eq!(chosen(&r), named(neon));
    s.price_pool("codex", 200);
    s.price_pool("agy gemini", 100);
    assert_eq!(record(&s, &a), r);

    // Twice the API estimate at half the weekly rate consumes the same quota before pace.
    s.scores = table(&[rows[0], ("builder.backend", neon, 1302.0, 2.10)], json!({}));
    s.config.pools.get_mut("agy gemini").unwrap().points_per_dollar = Some(0.105);
    let r = record(&s, &a);
    assert_eq!(candidate(&r, astra)["price"], candidate(&r, neon)["price"]);
}

#[test]
fn an_unscored_pair_never_runs_and_an_unpriced_pool_is_out() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let a = rated(&s, "data=3.0");
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0)], json!({}));
    let e = refusal(&s, &a);
    assert!(e.contains("`web-1/builder` at data 3.0: no model and effort has a score for it"), "{e}");

    let opus = ("claude", "claude-opus-5-5", "high");
    s.scores = table(&[("builder.data", opus, 2000.0, 1.0), ("builder.data", SOL, 1000.0, 1.0)], json!({}));
    assert_eq!(chosen(&record(&s, &a)), named(SOL));
    s.scores = table(&[("builder.data", opus, 2000.0, 1.0)], json!({}));
    let e = refusal(&s, &a);
    assert!(e.contains("none of its 1 scored pairs is on an open, priced pool"), "{e}");
    assert!(e.contains("[pools] has no monthly price for claude live"), "{e}");
}

#[test]
fn each_topic_is_capped_first_and_demand_slides_toward_the_next_step() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let rows = [("builder.ui", SOL, 1000.0, 1.0), ("builder.text", SOL, 1000.0, 1.0)];
    let extra = json!({"caps": {"builder.text": 3.0},
                       "demand": {"default": [100, 200, 300, 400, 500], "builder.ui": [10, 20, 30, 40, 50]}});
    s.scores = table(&rows, extra);

    let r = record(&s, &rated(&s, "text=4.5,ui=3.5"));
    assert_eq!((r["topic"].clone(), r["given"].clone(), r["capped"].clone()), (json!("ui"), json!(3.5), json!(3.5)));
    assert!(near(r["demand"].as_f64().unwrap(), 35.0 * 3.0 / 13.0));
    let r = record(&s, &rated(&s, "text=4.5"));
    assert_eq!((r["topic"].clone(), r["given"].clone(), r["capped"].clone()), (json!("text"), json!(4.5), json!(3.0)));
    assert!(near(r["demand"].as_f64().unwrap(), 300.0 * 3.0 / 13.0));
    assert!(near(record(&s, &rated(&s, "text=2.5"))["demand"].as_f64().unwrap(), 250.0 * 3.0 / 13.0));
    assert!(near(record(&s, &rated(&s, "ui=5.5"))["demand"].as_f64().unwrap(), 50.0 * 3.0 / 13.0));
}

#[test]
fn the_quota_factor_is_the_weeks_pace_bounded_then_weighed_by_the_stance() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0)], json!({}));
    let a = rated(&s, "backend=3.0");
    s.state.stances.remove("codex");
    let mut factor = |used: u32, left: i64| {
        let l = reading(Cli::Codex, "week", used, s.now + left, false, s.now);
        put(&mut s, l);
        factor_of(&record(&s, &a), "gpt-6.2-sol")
    };
    // Half the quota over half the week is normal pace; four fifths outruns a fifth left, and a hundredth caps.
    assert!(near(factor(50, 7 * DAY_MS / 2), 1.0));
    assert!(near(factor(80, 7 * DAY_MS / 2), paced(0.8, 0.5, 0.5)));
    assert!(near(factor(99, 7 * DAY_MS / 2), 4.0));
    // A fresh week holds 1 an hour in at 0% and paces 1.77 six minutes in at 1%; a cool week holds 1 while twice
    // normal pace could spend what is left. Quota that can't be spent ramps down: 90% left with a day to go.
    assert!(near(factor(0, 7 * DAY_MS - HOUR_MS), 1.0));
    assert!(near(factor(1, 7 * DAY_MS - HOUR_MS / 10), paced(0.01, 0.1 / 168.0, 167.9 / 168.0)));
    assert!(near(factor(15, 3 * DAY_MS), 1.0));
    assert!(near(factor(10, DAY_MS), 2.0 / 7.0 / 0.9));

    factor(50, 7 * DAY_MS / 2);
    let held = |stance| mork_types::usage::Held { pool: "codex".into(), stance, until_ms: None };
    s.state.stances.insert("codex".into(), held(Stance::Burn));
    assert!(near(factor_of(&record(&s, &a), "gpt-6.2-sol"), 0.2));
    let high_pace = reading(Cli::Codex, "week", 99, s.now + 7 * DAY_MS / 2, false, s.now);
    put(&mut s, high_pace);
    assert!(near(factor_of(&record(&s, &a), "gpt-6.2-sol"), 0.2));
    let normal_pace = reading(Cli::Codex, "week", 50, s.now + 7 * DAY_MS / 2, false, s.now);
    put(&mut s, normal_pace);
    s.state.stances.insert("codex".into(), held(Stance::Save));
    assert!(near(factor_of(&record(&s, &a), "gpt-6.2-sol"), 2.0));
}

fn near(x: f64, y: f64) -> bool {
    (x - y).abs() < 1e-9
}

// fac-867: the burn rate since the week's start, seeded by two hours at normal pace, over the rate its quota left
// allows; `gone` and `time` left in weeks.
fn paced(used: f64, gone: f64, time: f64) -> f64 {
    let seed = 2.0 / 168.0;
    (used + seed) / (gone + seed) * time / (1.0 - used)
}

#[test]
fn an_early_resets_fresh_window_burns_its_stranded_quota_and_its_pace_rises_smoothly_around_full_use() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0)], json!({}));
    let a = rated(&s, "backend=3.0");
    s.state.stances.remove("codex");
    let factor = |s: &mut Sim, used: u32, gone: i64| {
        put(s, reading(Cli::Codex, "week", used, s.now - gone + 7 * DAY_MS, false, s.now));
        factor_of(&record(s, &a), "gpt-6.2-sol")
    };
    s.operator(common::reset_command("codex", s.now + DAY_MS)).unwrap();
    let fresh = factor(&mut s, 0, HOUR_MS);
    assert!((fresh - 2.0 / 7.0).abs() < 1e-4, "{fresh}");
    // Five hours into a 25-hour window, 19%, 20% and 21% used project 95%, 100% and 105%: 0.71, 0.76 and 0.80.
    s.operator(common::reset_command("codex", s.now + 20 * HOUR_MS)).unwrap();
    for (used, share) in [(19, 0.19), (20, 0.2), (21, 0.21)] {
        let f = factor(&mut s, used, 5 * HOUR_MS);
        assert!((f - paced(share, 5.0 / 168.0, 20.0 / 168.0)).abs() < 1e-4, "{used}: {f}");
    }
}

#[test]
fn a_live_seats_reservation_counts_as_spent_in_the_quota_factor() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0)], json!({}));
    let a = rated(&s, "backend=3.0");
    s.state.stances.remove("codex");
    let week = reading(Cli::Codex, "week", 50, s.now + 7 * DAY_MS / 2, false, s.now);
    put(&mut s, week);
    // The rated seat owes no turn of its own here: only the other seat's reservation counts.
    s.state.agents.get_mut(BUILDER).unwrap().owed = None;
    let mut other = s.state.agents[BUILDER].clone();
    (other.key, other.place) = ("web-1/builder-2".into(), "web-1/builder-2/dm".into());
    (other.owed, other.choice, other.pending) = (Some(Owed::Wake), Some(engine(SOL, choice::ENGINE)), None);
    other.costs.clear();
    s.state.agents.insert(other.key.clone(), other);
    // Half the week over half the quota: the other OpenAI seat raises no factor.
    assert!(near(factor_of(&record(&s, &a), "gpt-6.2-sol"), 1.0));
    // Its $100 expected, at 0.21 points a dollar, leaves 29 of the 50 points.
    let roles = [("builder".to_owned(), mork_types::routing::Estimate { sum: 100.0, weight: 1.0 })].into();
    s.reservation_costs = Some(mork_types::routing::Costs { pairs: Default::default(), roles });
    let f = factor_of(&record(&s, &a), "gpt-6.2-sol");
    assert!(near(f, 0.5 / 0.29), "{f}");
}

// fac-899: a five-hour window's burn since its start, seeded by two hours at normal weekly pace in its own points
// (Codex's 3.6 times 5/168 of the window), over the rate its quota left after `held` allows, with no floor.
fn five_hour_paced(used: f64, gone: f64, time: f64, held: f64) -> f64 {
    let (seed, normal) = (0.4, 3.6 * 5.0 / 168.0);
    (used + seed * normal) / (gone + seed) * time / (1.0 - used - held)
}

#[test]
fn a_pools_five_hour_window_and_its_reservations_raise_its_quota_factor() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0)], json!({}));
    let a = rated(&s, "backend=3.0");
    s.state.stances.remove("codex");
    let week = reading(Cli::Codex, "week", 50, s.now + 7 * DAY_MS / 2, false, s.now);
    put(&mut s, week);
    let five_hour = |s: &mut Sim, used: u32, left: i64| {
        put(s, reading(Cli::Codex, "5h", used, s.now + left, false, s.now));
        factor_of(&record(s, &a), "gpt-6.2-sol")
    };
    // 60% an hour into the window outruns its quota; 5% raises nothing above the week's normal pace.
    let f = five_hour(&mut s, 60, 4 * HOUR_MS);
    assert!(near(f, five_hour_paced(0.6, 0.2, 0.8, 0.0)), "{f}");
    assert!(near(five_hour(&mut s, 5, 4 * HOUR_MS), 1.0));

    // Another seat's $130 holds 27.3 of the week's points but 98.3 of the window's, at 3.6 times the weekly rate.
    s.state.agents.get_mut(BUILDER).unwrap().owed = None;
    let mut other = s.state.agents[BUILDER].clone();
    (other.key, other.place) = ("web-1/builder-2".into(), "web-1/builder-2/dm".into());
    (other.owed, other.choice, other.pending) = (Some(Owed::Wake), Some(engine(SOL, choice::ENGINE)), None);
    other.costs.clear();
    s.state.agents.insert(other.key.clone(), other);
    let hold = |s: &mut Sim, dollars: f64| {
        let roles = [("builder".to_owned(), mork_types::routing::Estimate { sum: dollars, weight: 1.0 })].into();
        s.reservation_costs = Some(mork_types::routing::Costs { pairs: Default::default(), roles });
    };
    hold(&mut s, 130.0);
    assert!(near(five_hour(&mut s, 5, 4 * HOUR_MS), 4.0));
    // A configured five-hour rate equal to the weekly one leaves the week, 0.5 over 0.227, governing.
    s.config.pools.get_mut("codex").unwrap().five_hour_points_per_dollar = Some(0.21);
    let f = five_hour(&mut s, 5, 4 * HOUR_MS);
    assert!(near(f, 0.5 / (0.5 - 1.3 * 0.21)), "{f}");
    s.config.pools.get_mut("codex").unwrap().five_hour_points_per_dollar = None;

    // A window past its reset is fresh, nothing used and its whole length left, and its reservations still weigh.
    hold(&mut s, 128.0);
    let f = five_hour(&mut s, 90, -HOUR_MS);
    assert!(near(f, five_hour_paced(0.0, 0.0, 1.0, 1.28 * 0.21 * 3.6)), "{f}");
}

// fac-860: a reviewer's pair loses 35 Elo when its maker built the reviewed card, and 15 for each other live reviewer
// of its maker on the review card.

// Our card built on SOL, its linked review's round asked, every pool priced, the score table `rows`.
fn in_review(rows: &[ScoreRow<'_>]) -> Sim {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "new-head", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    for pool in ["claude live", "agy gemini", "agy 3p"] {
        s.price_pool(pool, 200);
    }
    s.scores = table(rows, json!({}));
    s
}

// A seat `name` of `role` on the review card, rated `words`, on `pair` once chosen.
fn seat_on(s: &Sim, name: &str, role: Role, words: &str, pair: Option<(&str, &str, &str)>) -> Agent {
    let rc = s.review_card(CARD);
    let mut a = s.state.agents[format!("{rc}/foreman").as_str()].clone();
    (a.key, a.place) = (format!("{rc}/{name}").into(), format!("{rc}/{name}/dm").into());
    (a.role, a.seat) = (role, role.as_str().into());
    a.difficulty = Some(Difficulty::parse(words).unwrap());
    (a.choice, a.pending, a.owed) = (pair.map(|p| engine(p, choice::ENGINE)), None, None);
    a
}

fn reviewer(s: &Sim, n: u32, pair: Option<(&str, &str, &str)>) -> Agent {
    seat_on(s, &format!("reviewer-{n}"), Role::Reviewer, "correctness=3.0", pair)
}

fn seated(s: &mut Sim, a: Agent) {
    s.state.agents.insert(a.key.clone(), a);
}

fn candidate<'r>(r: &'r Value, (cli, model, _): (&str, &str, &str)) -> &'r Value {
    let candidates = r["candidates"].as_array().unwrap();
    candidates.iter().find(|c| c["cli"] == cli && c["model"] == model).expect("a candidate of the pair")
}

fn penalty_of(r: &Value, pair: (&str, &str, &str)) -> f64 {
    candidate(r, pair)["penalty"].as_f64().unwrap()
}

fn reviewer_rows(sol: f64, other: (&'static str, &'static str, &'static str), elo: f64) -> Vec<ScoreRow<'static>> {
    vec![("reviewer.correctness", SOL, sol, 0.0), ("reviewer.correctness", other, elo, 0.0)]
}

#[test]
fn a_reviewer_loses_35_elo_on_a_pair_of_its_reviewed_cards_builders_maker() {
    let rows = [("reviewer.correctness", SOL, 1000.0, 1.0), ("reviewer.correctness", OPUS, 990.0, 1.0)];
    let mut s = in_review(&rows);
    assert_eq!(s.state.agents[BUILDER].makers, ["openai".to_owned()].into());
    // The builder's DM shares its room's seat: whatever its pair, it builds nothing of its own.
    let mut dm = s.state.agents[BUILDER].clone();
    (dm.key, dm.place) = ("web-1/builder/dm".into(), "web-1/builder/dm".into());
    (dm.choice, dm.makers) = (Some(engine(OPUS, choice::ENGINE)), ["anthropic".to_owned()].into());
    seated(&mut s, dm);

    let r = record(&s, &reviewer(&s, 1, None));
    let (sol, opus) = (candidate(&r, SOL), candidate(&r, OPUS));
    assert_eq!((penalty_of(&r, SOL), penalty_of(&r, OPUS)), (35.0, 0.0), "{r}");
    let demand = r["demand"].as_f64().unwrap();
    for c in [sol, opus] {
        let f = |k: &str| c[k].as_f64().unwrap();
        assert!(near(f("factor"), 0.2), "{c}");
        assert!(near(f("score"), f("elo") - f("penalty") - demand * f("price") * f("factor")), "{c}");
    }
    // Unpenalized, SOL would run: the 35 decides.
    assert!(sol["score"].as_f64().unwrap() + 35.0 > opus["score"].as_f64().unwrap(), "{r}");
    assert_eq!(chosen(&r), named(OPUS));
}

#[test]
fn a_reviewer_on_agy_claude_shares_its_maker_with_a_builder_on_claude() {
    let mut s = in_review(&reviewer_rows(990.0, AGY_OPUS, 1000.0));
    // A builder whose makers were never recorded counts its current pair.
    let b = s.state.agents.get_mut(BUILDER).unwrap();
    (b.choice, b.makers) = (Some(engine(OPUS, choice::ENGINE)), Default::default());
    let r = record(&s, &reviewer(&s, 1, None));
    assert_eq!((penalty_of(&r, AGY_OPUS), penalty_of(&r, SOL), chosen(&r)), (35.0, 0.0, named(SOL)), "{r}");
}

#[test]
fn a_pr_review_of_our_live_card_counts_its_builder_and_a_colleagues_review_does_not() {
    let mut s = in_review(&reviewer_rows(1000.0, OPUS, 990.0));
    let rc = s.review_card(CARD);
    s.state.cards.get_mut(CARD).unwrap().pr = Some(7);
    let review = s.state.cards.get_mut(rc.as_str()).unwrap();
    (review.review.as_mut().unwrap().of, review.pr) = (None, Some(7));
    let a = reviewer(&s, 1, None);
    let r = record(&s, &a);
    assert_eq!((penalty_of(&r, SOL), chosen(&r)), (35.0, named(OPUS)), "{r}");
    // A colleague's PR, then a colleague's branch: no builder of ours.
    for pr in [Some(8), None] {
        s.state.cards.get_mut(rc.as_str()).unwrap().pr = pr;
        let r = record(&s, &a);
        assert_eq!((penalty_of(&r, SOL), chosen(&r)), (0.0, named(SOL)), "{pr:?}: {r}");
    }
}

#[test]
fn each_other_live_reviewer_of_a_pairs_maker_costs_it_15_elo_more() {
    let mut s = in_review(&reviewer_rows(1000.0, OPUS, 990.0));
    let rc = s.review_card(CARD);
    let foreman = Sender::Agent(format!("{rc}/foreman").into());
    let spawn = json!({"spawn": {"card": rc, "role": "reviewer", "task": "Review", "difficulty": "correctness=3.0",
                                 "topic": "correctness"}});
    // Each spawn sees the reviewers before it: SOL's builder's 35, then 15 for each reviewer of a maker.
    let expected = [
        (35.0, 0.0, OPUS),
        (35.0, 15.0, OPUS),
        (35.0, 30.0, SOL),
        (50.0, 30.0, OPUS),
        (50.0, 45.0, SOL),
        (65.0, 45.0, OPUS),
    ];
    for (sol, opus, pair) in expected {
        let out = s.cmd(foreman.clone(), spawn.clone()).unwrap();
        let r = choices(&s).pop().unwrap();
        assert_eq!(r["agent"], out["spawn"]["agent"]);
        assert_eq!((penalty_of(&r, SOL), penalty_of(&r, OPUS), chosen(&r)), (sol, opus, named(pair)), "{r}");
    }
}

#[test]
fn only_other_live_reviewers_count_on_a_colleagues_review() {
    let mut s = in_review(&reviewer_rows(1000.0, OPUS, 1000.0));
    let rc = s.review_card(CARD);
    s.state.cards.get_mut(rc.as_str()).unwrap().review.as_mut().unwrap().of = None;
    // Its foreman and a researcher on SOL, and a retiring reviewer: none is another live reviewer.
    let mut retiring = reviewer(&s, 1, Some(SOL));
    retiring.retiring = Some(Retiring { remove: true, asked: false, resumed: false });
    seated(&mut s, retiring);
    let researcher = seat_on(&s, "researcher-1", Role::Researcher, "code=3.0", Some(SOL));
    seated(&mut s, researcher);
    let me = reviewer(&s, 2, Some(SOL));
    seated(&mut s, me.clone());
    let again = |s: &Sim| choice::choose(&s.state, s.ctx(), &me, Why::PoolClosed, None).unwrap().record;
    // Chosen again on its pool's close, it leaves itself out; a tie goes to the earlier row.
    let r = again(&s);
    assert_eq!((penalty_of(&r, SOL), penalty_of(&r, OPUS), chosen(&r)), (0.0, 0.0, named(SOL)), "{r}");
    let other = reviewer(&s, 3, Some(SOL));
    seated(&mut s, other);
    let r = again(&s);
    assert_eq!((penalty_of(&r, SOL), penalty_of(&r, OPUS), chosen(&r)), (15.0, 0.0, named(OPUS)), "{r}");
}

#[test]
fn no_other_seat_is_penalized_and_no_seats_factor_counts_its_makers() {
    let seats = ["builder.backend", "review-foreman", "researcher.code"];
    let rows: Vec<ScoreRow<'_>> =
        seats.iter().flat_map(|seat| [(*seat, SOL, 1000.0, 1.0), (*seat, OPUS, 1000.0, 1.0)]).collect();
    let mut s = in_review(&rows);
    let other = reviewer(&s, 1, Some(SOL));
    seated(&mut s, other);
    let rc = s.review_card(CARD);
    let mut foreman = s.state.agents[format!("{rc}/foreman").as_str()].clone();
    foreman.difficulty = Some(Difficulty::parse("3.0").unwrap());
    let researcher = seat_on(&s, "researcher-1", Role::Researcher, "code=3.0", None);
    for a in [rated(&s, "backend=3.0"), foreman, researcher] {
        let r = record(&s, &a);
        let candidates = r["candidates"].as_array().unwrap();
        assert!(!candidates.is_empty(), "{r}");
        // Burn's fixed 0.2, raised by none of the same-maker seats on the card or its review card.
        assert!(candidates.iter().all(|c| c["penalty"] == 0.0 && c["factor"] == 0.2), "{r}");
    }
}

#[test]
fn a_reviewer_counts_every_maker_its_cards_builder_launched_on_and_never_a_queued_pick() {
    let mut rows = reviewer_rows(1000.0, OPUS, 1000.0);
    rows.extend([("builder.reasoning", SOL, 1000.0, 1.0), ("builder.reasoning", OPUS, 1000.0, 1.0)]);
    let mut s = in_review(&rows);
    // The builder chosen again on OPUS, its pool closed under it, has not launched OPUS yet.
    s.state.agents.get_mut(BUILDER).unwrap().pending = Some(engine(OPUS, choice::ENGINE));
    let a = reviewer(&s, 1, None);
    let r = record(&s, &a);
    assert_eq!((penalty_of(&r, SOL), penalty_of(&r, OPUS)), (35.0, 0.0), "{r}");
    // Its next turn launches OPUS: SOL, which built the earlier work, still counts.
    s.operator(json!({"say": {"place": CARD, "text": "Go on."}})).unwrap();
    s.turn_started(BUILDER);
    let b = &s.state.agents[BUILDER];
    assert_eq!(b.choice, Some(engine(OPUS, choice::ENGINE)));
    assert_eq!(b.makers, ["anthropic".to_owned(), "openai".to_owned()].into());
    let r = record(&s, &a);
    assert_eq!((penalty_of(&r, SOL), penalty_of(&r, OPUS)), (35.0, 35.0), "{r}");
}

fn limit_hit(s: &mut Sim) {
    let id = s.turn_started(BUILDER);
    let session = SessionSeen { limit_reached: true, limit_reset: Some(s.now / 1000 + 3600), ..Default::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("quota".into()), session } });
    capture_settles(s);
}

// The builder's writable turn is captured before its next turn may start.
fn capture_settles(s: &mut Sim) {
    let job = s.open_jobs(|p| matches!(p, mork_types::work::Purpose::Bundle { .. }))[0].clone();
    s.end_job(&job, json!({"branch": CARD, "clean": true, "dirty": [], "bundle": false}));
    s.settle_actions();
}

#[test]
fn replacing_or_clearing_a_prediction_restores_the_original_wait() {
    let mut s = card("backend=3.0", SOL, "operator");
    let first = s.now + 60_000;
    s.operator(common::reset_command("codex", first)).unwrap();
    limit_hit(&mut s);
    let AgentStatus::Waiting { until, .. } = s.state.agents[BUILDER].status else { unreachable!() };
    assert_eq!(s.state.agents[BUILDER].not_before, Some(until));
    s.operator(json!({"pool.reset":{"pool":"codex","timestamp":"clear"}})).unwrap();
    assert_eq!(s.state.agents[BUILDER].not_before, Some(until));
    s.now = first;
    assert!(!s.owed(BUILDER));
    let first = s.now + 60_000;
    let second = first + 60_000;
    s.operator(common::reset_command("codex", first)).unwrap();
    s.operator(common::reset_command("codex", second)).unwrap();
    s.now = first;
    assert!(!s.owed(BUILDER));
    s.now = second - 1000;
    s.apply(Event::Tick);
    assert!(s.owed(BUILDER));
    assert!(s.state.pool_resets.is_empty());
}

#[test]
fn a_reached_window_allows_its_owed_retry_and_a_fresh_rejection_blocks_it() {
    for by in ["operator", choice::ENGINE] {
        let mut s = card("backend=3.0", SOL, by);
        let at = s.now + 30_000;
        limit_hit(&mut s);
        let reached = reading(Cli::Codex, "week", 100, at + DAY_MS, true, s.now);
        put(&mut s, reached.clone());
        s.operator(common::reset_command("codex", at)).unwrap();
        s.now = at - 1;
        assert!(!s.owed(BUILDER));
        s.now = at;
        assert!(s.owed(BUILDER));
        let id = s.turn_started(BUILDER);
        s.apply(Event::LimitsSeen {
            limits: vec![Limit { seen_ms: s.now, ..reached }],
            at: None,
            whole: Some(Cli::Codex),
        });
        s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: "quota".into() } });
        assert!(!s.owed(BUILDER));
        assert_eq!(s.state.agents[BUILDER].not_before, Some(at + DAY_MS));
    }
}

fn asked_to_pick(s: &Sim) -> bool {
    s.state.messages.iter().any(|m| m.headline.starts_with("Pick a model"))
}

#[test]
fn a_limit_hit_chooses_an_engine_choice_again_without_its_pool_and_asks_nobody() {
    let mut s = card("backend=3.0", SOL, choice::ENGINE);
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0), ("builder.backend", NEON, 990.0, 1.0)], json!({}));
    limit_hit(&mut s);

    let a = &s.state.agents[BUILDER];
    assert_eq!(a.pending, Some(engine(NEON, choice::ENGINE)));
    assert!(matches!(a.status, AgentStatus::Idle) && a.not_before.is_none(), "{:?}", a.status);
    let made = choices(&s);
    assert_eq!(made.len(), 1);
    assert_eq!((made[0]["why"].clone(), chosen(&made[0])), (json!("pool closed"), named(NEON)));
    assert!(!asked_to_pick(&s));
}

#[test]
fn the_operators_pair_and_a_pair_from_before_wait_for_the_reset() {
    for by in ["operator", "web-1/foreman"] {
        let mut s = card("backend=3.0", SOL, by);
        s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0), ("builder.backend", NEON, 990.0, 1.0)], json!({}));
        limit_hit(&mut s);
        let a = &s.state.agents[BUILDER];
        assert!(matches!(a.status, AgentStatus::Waiting { .. }), "{by}: {:?}", a.status);
        assert_eq!((a.pending.clone(), choices(&s).len()), (None, 0), "{by}");
        s.apply(Event::Tick);
        assert_eq!((s.state.agents[BUILDER].pending.clone(), choices(&s).len()), (None, 0), "{by}");
    }
}

#[test]
fn the_tick_chooses_a_held_seat_again_once_a_candidate_is_open() {
    let mut s = card("backend=3.0", SOL, choice::ENGINE);
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0), ("builder.backend", NEON, 990.0, 1.0)], json!({}));
    // Its build session launched on SOL: the first deliverable's approve renewed the brief's (fac-916).
    s.state.agents.get_mut(BUILDER).unwrap().session_started = true;
    // A launched choice stays through a five-hour window past its ceiling, never reached.
    let short = reading(Cli::Codex, "5h", 95, s.now + 3600 * 1000, false, s.now);
    put(&mut s, short);
    s.apply(Event::Tick);
    assert_eq!((s.state.agents[BUILDER].pending.clone(), choices(&s).len()), (None, 0));
    // The same choice not yet launched needs an open pool.
    s.state.agents.get_mut(BUILDER).unwrap().pending = Some(engine(SOL, choice::ENGINE));
    s.apply(Event::Tick);
    assert_eq!(s.state.agents[BUILDER].pending, Some(engine(NEON, choice::ENGINE)));

    // A launched choice whose week is reached moves, its limit's wait ended.
    let mut s = card("backend=3.0", SOL, choice::ENGINE);
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0), ("builder.backend", NEON, 990.0, 1.0)], json!({}));
    let week = reading(Cli::Codex, "week", 100, s.now + DAY_MS, true, s.now);
    put(&mut s, week);
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.session_started = true;
    a.status = AgentStatus::Waiting { pool: None, until: s.now + DAY_MS };
    a.not_before = Some(s.now + DAY_MS);
    s.apply(Event::Tick);
    let a = &s.state.agents[BUILDER];
    assert_eq!(a.pending, Some(engine(NEON, choice::ENGINE)));
    assert!(matches!(a.status, AgentStatus::Idle) && a.not_before.is_none());
    assert_eq!(choices(&s)[0]["why"], json!("pool closed"));

    // A rated seat with no pair is held until the tick makes its first choice.
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    (a.choice, a.pending) = (None, None);
    s.apply(Event::Tick);
    assert_eq!(choices(&s).last().unwrap()["why"], json!("start"));
    assert!(!asked_to_pick(&s));
}

#[test]
fn a_builders_dm_takes_its_rooms_rating_and_pair() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let room = s.state.agents.get_mut("web-1/builder").unwrap();
    room.difficulty = Some(Difficulty::parse("reasoning=3.5").unwrap());
    // Its room's next pair: the queued one before the one it runs.
    (room.choice, room.pending) = (Some(engine(NEON, choice::ENGINE)), Some(engine(SOL, choice::ENGINE)));
    s.operator(json!({"dm": {"card": CARD, "role": "builder"}})).unwrap();
    let dm = &s.state.agents["web-1/builder/dm"];
    assert_eq!(dm.difficulty, Some(Difficulty::parse("reasoning=3.5").unwrap()));
    assert_eq!(dm.choice, Some(engine(SOL, choice::ENGINE)));
}

#[test]
fn a_builders_dm_never_chooses_and_holds_until_its_room_has_a_pair() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let room = s.state.agents.get_mut("web-1/builder").unwrap();
    (room.difficulty, room.choice, room.pending, room.owed) =
        (Some(Difficulty::parse("reasoning=3.5").unwrap()), None, None, None);
    s.operator(json!({"dm": {"card": CARD, "role": "builder"}})).unwrap();
    let dm = s.state.agents.get_mut("web-1/builder/dm").unwrap();
    assert_eq!((dm.choice.clone(), dm.pending.clone()), (None, None));
    (dm.owed, dm.status, dm.not_before) = (Some(Owed::Wake), AgentStatus::Idle, None);
    // Owed a turn while its room has no pair, it holds and is scored on nothing.
    s.apply(Event::Tick);
    let dm = &s.state.agents["web-1/builder/dm"];
    assert_eq!((dm.choice.clone(), dm.pending.clone()), (None, None));
    assert!(choices(&s).iter().all(|r| r["agent"] != "web-1/builder/dm"), "{:?}", choices(&s));
    // Once its room has a pair, the next tick gives it that pair and the room's rating.
    let room = s.state.agents.get_mut("web-1/builder").unwrap();
    let (next, running) = (Some(engine(SOL, choice::ENGINE)), Some(engine(NEON, choice::ENGINE)));
    (room.pending, room.choice, room.difficulty) = (next, running, Some(Difficulty::parse("reasoning=4.0").unwrap()));
    s.apply(Event::Tick);
    let dm = &s.state.agents["web-1/builder/dm"];
    assert_eq!(dm.pending.as_ref().or(dm.choice.as_ref()), Some(&engine(SOL, choice::ENGINE)));
    assert_eq!(dm.difficulty, Some(Difficulty::parse("reasoning=4.0").unwrap()));
    // A pair of its own its pool no longer runs gives way to the room's, never to one scored for it.
    let dm = s.state.agents.get_mut("web-1/builder/dm").unwrap();
    (dm.choice, dm.pending, dm.session_started) = (None, Some(engine(NEON, choice::ENGINE)), false);
    s.apply(Event::Tick);
    let dm = &s.state.agents["web-1/builder/dm"];
    assert_eq!(dm.pending.as_ref().or(dm.choice.as_ref()), Some(&engine(SOL, choice::ENGINE)));
    assert!(choices(&s).iter().all(|r| r["agent"] != "web-1/builder/dm"), "{:?}", choices(&s));
}

#[test]
fn passes_started_on_one_tick_count_each_others_reservations() {
    let mut s = Sim::new();
    s.state.stances.clear();
    let week = reading(Cli::Codex, "week", 50, s.now + 7 * DAY_MS / 2, false, s.now);
    put(&mut s, week);
    let roles = [("foreman.report".to_owned(), mork_types::routing::Estimate { sum: 100.0, weight: 1.0 })].into();
    s.reservation_costs = Some(mork_types::routing::Costs { pairs: Default::default(), roles });
    for project in ["web", "ex"] {
        let pass: mork_types::lookback::PassConfig =
            serde_json::from_value(json!({"mode":"scheduled","days":2})).unwrap();
        let read = mork_types::lookback::Read::Pulse;
        s.config.projects.get_mut(project).unwrap().passes.insert(read, pass);
        let ended_ms = s.now - 2 * DAY_MS;
        let cursor =
            mork_types::lookback::Cursor { project: project.into(), read, started_ms: None, ended_ms, commit: None };
        s.state.lookbacks.entry(project.into()).or_default().insert(read, cursor);
    }
    s.apply(Event::Tick);
    let starts = choices(&s);
    assert_eq!(starts.len(), 2, "{starts:?}");
    // The first sees half the week over half the quota; the second sees the first's $100 as spent: 29 points left.
    // The tick's clock moves the week's time left by a few millionths.
    let close = |r: &Value, f: f64| (factor_of(r, "gpt-6.2-sol") - f).abs() < 1e-4;
    assert!(close(&starts[0], 1.0) && close(&starts[1], 0.5 / 0.29), "{starts:?}");
}

const ROOM: &str = "web-1/builder";
const DM: &str = "web-1/builder/dm";

// A card through brief whose idle builder runs an engine choice of SOL, and its DM, on the same pair, owed a turn.
fn dm_on_sol(rows: &[ScoreRow<'_>]) -> Sim {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.price_pool("agy gemini", 200);
    s.scores = table(rows, json!({}));
    let room = s.state.agents.get_mut(ROOM).unwrap();
    (room.difficulty, room.choice, room.pending) =
        (Some(Difficulty::parse("reasoning=3.5").unwrap()), Some(engine(SOL, choice::ENGINE)), None);
    (room.owed, room.status, room.session_started) = (None, AgentStatus::Idle, true);
    s.operator(json!({"dm": {"card": CARD, "role": "builder"}})).unwrap();
    let dm = s.state.agents.get_mut(DM).unwrap();
    (dm.owed, dm.status, dm.not_before) = (Some(Owed::Wake), AgentStatus::Idle, None);
    s.journal.clear();
    s
}

fn dm_limit_hit(s: &mut Sim) {
    let id = s.turn_started(DM);
    let session = SessionSeen { limit_reached: true, limit_reset: Some(s.now / 1000 + 3600), ..Default::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("quota".into()), session } });
}

fn next_of(s: &Sim, key: &str) -> Option<Choice> {
    let a = &s.state.agents[key];
    a.pending.clone().or_else(|| a.choice.clone())
}

#[test]
fn a_dms_closed_pair_chooses_its_idle_room_again_and_the_dm_takes_the_rooms_new_pair() {
    let both = [("builder.reasoning", SOL, 1000.0, 1.0), ("builder.reasoning", NEON, 990.0, 1.0)];
    let mut s = dm_on_sol(&both);
    dm_limit_hit(&mut s);
    // The room is chosen again without the closed pool, at its own rating, and the DM takes its new pair at once.
    let made = choices(&s);
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!((made[0]["agent"].clone(), made[0]["why"].clone()), (json!(ROOM), json!("pool closed")));
    assert_eq!((chosen(&made[0]), made[0]["ratings"].clone()), (named(NEON), json!("reasoning=3.5")));
    assert_eq!((next_of(&s, ROOM), next_of(&s, DM)), (Some(engine(NEON, choice::ENGINE)), next_of(&s, ROOM)));
    let dm = &s.state.agents[DM];
    assert!(matches!(dm.status, AgentStatus::Idle) && dm.not_before.is_none(), "{:?}", dm.status);
    assert!(!asked_to_pick(&s));
}

#[test]
fn a_dm_on_its_working_rooms_reached_pair_queues_the_rooms_new_pair_and_takes_it_at_once() {
    let mut s = dm_on_sol(&[("builder.reasoning", SOL, 1000.0, 1.0), ("builder.reasoning", NEON, 990.0, 1.0)]);
    let id = s.turn_started(DM);
    s.state.agents.get_mut(ROOM).unwrap().owed = Some(Owed::Wake);
    s.turn_started(ROOM);
    let week = reading(Cli::Codex, "week", 100, s.now + DAY_MS, true, s.now);
    put(&mut s, week);
    let session = SessionSeen { limit_reached: true, limit_reset: Some(s.now / 1000 + 3600), ..Default::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("quota".into()), session } });
    // The room's turn runs on; its next turn runs the new pair, which the DM takes now.
    let room = &s.state.agents[ROOM];
    assert!(matches!(room.status, AgentStatus::Working { .. }), "{:?}", room.status);
    let pairs = (room.choice.clone(), room.pending.clone());
    assert_eq!(pairs, (Some(engine(SOL, choice::ENGINE)), Some(engine(NEON, choice::ENGINE))));
    assert_eq!(next_of(&s, DM), Some(engine(NEON, choice::ENGINE)));
    let dm = &s.state.agents[DM];
    assert!(matches!(dm.status, AgentStatus::Idle) && dm.not_before.is_none(), "{:?}", dm.status);
    let made = choices(&s);
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!((made[0]["agent"].clone(), made[0]["why"].clone()), (json!(ROOM), json!("pool closed")));
}

#[test]
fn an_unlaunched_dm_past_a_ceiling_leaves_its_launched_room_on_its_pair() {
    let mut s = dm_on_sol(&[("builder.reasoning", SOL, 1000.0, 1.0), ("builder.reasoning", NEON, 990.0, 1.0)]);
    assert!(!s.state.agents[DM].session_started);
    // Past the five-hour ceiling, unreached: the launched room stays, and the DM's copy holds.
    let short = reading(Cli::Codex, "5h", 95, s.now + 3600 * 1000, false, s.now);
    put(&mut s, short);
    s.apply(Event::Tick);
    assert_eq!((next_of(&s, ROOM), next_of(&s, DM)), (Some(engine(SOL, choice::ENGINE)), next_of(&s, ROOM)));
    assert!(choices(&s).is_empty(), "{:?}", choices(&s));
}

#[test]
fn with_nothing_open_a_dm_and_its_room_hold_until_the_tick_finds_the_room_a_pair() {
    let both = [("builder.reasoning", SOL, 1000.0, 1.0), ("builder.reasoning", NEON, 990.0, 1.0)];
    // With nothing else open, both hold on their pair and the DM waits for the reset.
    let mut s = dm_on_sol(&both[..1]);
    dm_limit_hit(&mut s);
    assert!(choices(&s).is_empty());
    assert_eq!((next_of(&s, ROOM), next_of(&s, DM)), (Some(engine(SOL, choice::ENGINE)), next_of(&s, ROOM)));
    assert!(matches!(s.state.agents[DM].status, AgentStatus::Waiting { .. }));
    // Once another pair opens, the tick chooses the idle room again, though it owes nothing, and frees the DM.
    s.scores = table(&both, json!({}));
    let week = reading(Cli::Codex, "week", 100, s.now + DAY_MS, true, s.now);
    put(&mut s, week);
    s.apply(Event::Tick);
    assert_eq!((next_of(&s, ROOM), next_of(&s, DM)), (Some(engine(NEON, choice::ENGINE)), next_of(&s, ROOM)));
    assert!(choices(&s).iter().all(|r| r["agent"] == ROOM && r["why"] == "pool closed"), "{:?}", choices(&s));
    let dm = &s.state.agents[DM];
    assert!(!matches!(dm.status, AgentStatus::Waiting { .. }) && dm.not_before.is_none(), "{:?}", dm.status);
}

#[test]
fn an_agy_quota_stop_closes_its_bucket_for_every_seat_until_the_reset_it_reported() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.price_pool("agy gemini", 200);
    s.scores = table(&[("builder.backend", NEON, 1100.0, 1.0), ("builder.backend", SOL, 1000.0, 1.0)], json!({}));
    let a = rated(&s, "backend=3.0");
    assert_eq!(chosen(&record(&s, &a)), named(NEON));

    let (later, sooner) = (s.now + DAY_MS, s.now + 3600 * 1000);
    let stop = |reset: Option<i64>, now| Limit {
        resets_at: reset.map(|r| r / 1000),
        percent: None,
        window: LIMIT_WINDOW.into(),
        ..reading(Cli::Agy, "", 0, 0, true, now)
    };
    let seen = |s: &mut Sim, limits: &dyn Fn(i64) -> Vec<Limit>, whole: Option<Cli>| {
        let limits = limits(s.now);
        s.apply(Event::LimitsSeen { limits, at: None, whole });
    };
    let stored = |s: &Sim| s.state.limits["agy/account/limit"].clone();
    seen(&mut s, &|now| vec![stop(Some(later), now)], None);
    assert_eq!(chosen(&record(&s, &a)), named(SOL));
    // A sooner or reset-less stop never shortens the stored one.
    seen(&mut s, &|now| vec![stop(Some(sooner), now)], None);
    seen(&mut s, &|now| vec![stop(None, now)], None);
    assert_eq!((stored(&s).resets_at, stored(&s).reached), (Some(later / 1000), true));
    // agy's poll, which never lists it, leaves it while its reset is ahead.
    let poll = |now| vec![reading(Cli::Agy, "week", 10, now + 3 * DAY_MS, false, now)];
    seen(&mut s, &poll, Some(Cli::Agy));
    assert!(stored(&s).reached);
    assert_eq!(chosen(&record(&s, &a)), named(SOL));
    // Past it, the next poll lifts it, and a later stop with no reset lasts until the poll after.
    s.now = later;
    seen(&mut s, &poll, Some(Cli::Agy));
    assert!(!stored(&s).reached);
    assert_eq!(chosen(&record(&s, &a)), named(NEON));
    seen(&mut s, &|now| vec![stop(None, now)], None);
    assert_eq!((stored(&s).resets_at, stored(&s).reached), (None, true));
    assert_eq!(chosen(&record(&s, &a)), named(SOL));
    seen(&mut s, &poll, Some(Cli::Agy));
    assert_eq!(chosen(&record(&s, &a)), named(NEON));
}

#[test]
fn start_and_spawn_require_a_valid_difficulty_and_an_open_scored_pair() {
    use mork_types::state::Sender;

    let mut s = Sim::new();
    s.board(CARD, "web");
    for start in [json!({"card": CARD}), json!({"card": CARD, "difficulty": "code=3.5"})] {
        assert!(s.operator(json!({"start": start})).unwrap_err().message.contains("difficulty"));
        assert!(!s.state.cards.contains_key(CARD));
    }
    let pools = s.config.pools.clone();
    s.clear_prices();
    let start = json!({"start": {"card": CARD, "difficulty": "3.5"}});
    assert!(s.operator(start).unwrap_err().message.contains("codex"));
    assert!(!s.state.cards.contains_key(CARD));
    s.config.pools = pools;
    s.through_brief(CARD, "web");

    let from = Sender::Agent("web-1/builder".into());
    let mut spawn = json!({"spawn": {"card": CARD, "role": "researcher", "task": "Read"}});
    assert!(s.cmd(from.clone(), spawn.clone()).unwrap_err().message.contains("difficulty"));
    spawn["spawn"]["difficulty"] = json!("ui=4.5");
    assert!(s.cmd(from.clone(), spawn.clone()).unwrap_err().message.contains("researcher topic"));
    spawn["spawn"]["difficulty"] = json!("code=4.5");
    s.clear_prices();
    assert!(s.cmd(from, spawn).unwrap_err().message.contains("codex"));
    assert!(!s.state.agents.contains_key("web-1/researcher-1"));
}

#[test]
fn manual_lookback_requires_an_open_pair_and_uses_its_fixed_rating() {
    let mut s = Sim::new();
    let pools = s.config.pools.clone();
    s.clear_prices();
    let command = json!({"lookback": {"project": "web", "read": "deep-sweep"}});
    assert!(s.operator(command.clone()).unwrap_err().message.contains("codex"));
    assert!(s.state.cards.is_empty());
    s.config.pools = pools;
    let out = s.operator(command).unwrap();
    let card = out["lookback"]["card"].as_str().unwrap();
    let key = format!("{card}/foreman");
    assert_eq!(s.state.agents[key.as_str()].difficulty.as_ref().unwrap().to_string(), "3.5");
    assert!(s.engine_to(card, "orchestrator:web").is_empty());
    assert!(
        s.journal
            .iter()
            .any(|(_, kind, id, row)| { kind == "seat.choice" && id.as_deref() == Some(card) && row["agent"] == key })
    );
}

#[test]
fn operator_override_keeps_the_pair_when_a_review_accepts_a_new_rating() {
    use mork_types::{protocol::ErrorCode, state::Sender};

    let mut s = Sim::new();
    let review =
        |difficulty| json!({"review.branch": {"project": "web", "branch": "feature", "difficulty": difficulty}});
    s.operator(review("2.5")).unwrap();
    let key = "branch-web-feature/foreman";
    let pick = json!({"pick": {"agent": key, "model": "claude-fable-5-2", "effort": "max"}});
    for from in [Sender::Agent(key.into()), Sender::Orchestrator("ex".into())] {
        let err = s.cmd(from, pick.clone()).unwrap_err();
        assert_eq!(err.code, ErrorCode::Buzz);
        assert!(err.message.contains("operator"));
    }
    s.cmd(Sender::Orchestrator("web".into()), pick).unwrap();
    s.clear_prices();
    s.operator(review("4.5")).unwrap();
    let a = &s.state.agents[key];
    assert_eq!(a.difficulty.as_ref().unwrap().to_string(), "4.5");
    let pair = a.pending.as_ref().unwrap();
    assert_eq!(
        (pair.by.as_str(), pair.model.as_str(), pair.effort),
        ("orchestrator:web", "claude-fable-5-2", Effort::Max)
    );
    s.operator(json!({"pick": {"agent": key, "model": "claude-opus-5-5", "effort": "high"}})).unwrap();
    s.operator(review("5.0")).unwrap();
    let a = &s.state.agents[key];
    let pair = a.pending.as_ref().unwrap();
    assert_eq!((pair.by.as_str(), pair.model.as_str(), pair.effort), ("operator", "claude-opus-5-5", Effort::High));
}

#[test]
fn each_manual_review_command_requires_a_difficulty_and_an_open_pool_before_seating() {
    let mut s = Sim::new();
    let pr = serde_json::from_value(json!({"pr": 7, "title": "Change", "author": "colleague", "branch": "feature",
        "dest": "master", "head": common::sha("head"), "ours": false}))
    .unwrap();
    s.state.world.open_prs.insert("ex".into(), vec![pr]);
    s.state.stances.get_mut("codex").unwrap().stance = Stance::Skip;
    for (name, mut args) in [
        ("review", json!({"project": "ex", "pr": 7})),
        ("review.merge", json!({"project": "ex", "pr": 7})),
        ("review.branch", json!({"project": "web", "branch": "feature"})),
    ] {
        let missing = s.operator(json!({(name): args})).unwrap_err();
        assert!(missing.message.contains("difficulty"), "{name}: {missing:?}");
        assert!(s.state.cards.is_empty() && s.state.agents.is_empty() && s.state.actions.is_empty());

        args["difficulty"] = json!("3.5");
        let closed = s.operator(json!({(name): args})).unwrap_err();
        assert_eq!(closed.code, mork_types::protocol::ErrorCode::Refused, "{name}: {closed:?}");
        assert!(closed.message.contains("scored pairs is on an open, priced pool"), "{name}: {closed:?}");
        assert!(s.state.cards.is_empty() && s.state.agents.is_empty() && s.state.actions.is_empty());
    }
}

#[test]
fn a_full_build_submission_requires_the_linked_review_rating() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let mut built = common::reply("built", "Ready");
    built["review"] = Value::Null;
    let refused = s.turn("web-1/builder", built);
    assert!(refused.journal.iter().any(|j| {
        j.kind == "reply.refused"
            && j.data["reason"].as_str().is_some_and(|r| r.contains("review foreman's difficulty"))
    }));
    assert!(!s.card(CARD).gates.built_pending);
}

#[test]
fn resubmitting_rates_the_linked_review_foreman_without_switching_its_open_pair() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "new-head", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let key = format!("{}/foreman", s.review_card(CARD));
    s.turn(&key, common::reply("working", "Reviewing"));
    let before = s.state.agents[key.as_str()].choice.clone().unwrap();

    s.price_pool("agy gemini", 200);
    s.scores = common::scores_with(&[
        json!({"seat": "review-foreman", "cli": "agy", "model": "gemini-4-neon", "effort": "high", "elo": 2000, "price": 1}),
    ]);
    s.operator(json!({"say": {"place": CARD, "text": "Resubmit with the fixes."}})).unwrap();
    let mut built = common::reply("built", "Ready again");
    built["review"] = json!(4.5);
    s.turn("web-1/builder", built);
    let rows = choices(&s).len();
    s.take(CARD, "new-fix", "base1", &["src/a.rs"]);

    let a = &s.state.agents[key.as_str()];
    assert_eq!(a.difficulty.as_ref().unwrap().to_string(), "4.5");
    assert_eq!(a.choice.as_ref(), Some(&before));
    assert!(a.pending.is_none());
    assert_eq!(chosen(&record(&s, a)), named(NEON));
    assert_eq!(choices(&s).len(), rows);
}

#[test]
fn built_reply_rates_the_linked_review_foreman_and_records_its_choice() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "new-head", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let review = s.review_card(CARD);
    let key = format!("{review}/foreman");
    let row = s.journal.iter().find(|(_, kind, _, row)| kind == "seat.choice" && row["agent"] == key);
    assert_eq!(s.state.agents[key.as_str()].difficulty.as_ref().unwrap().to_string(), "3.5");
    let (_, _, card, row) = row.unwrap();
    assert_eq!(card.as_deref(), Some(review.as_str()));
    assert_eq!(row["given"], 3.5);
}

#[test]
fn rereview_reuses_the_kept_rating_and_an_explicit_rating_can_replace_it() {
    use common::sha;
    use mork_types::card::{Card, Mode, Stage};
    use mork_types::review::Finished;

    let mut s = Sim::new();
    let mut subject = Card::new("ex-1".into(), "ex", "Our change", Mode::Full, 1, s.now);
    subject.pr = Some(7);
    s.state.cards.insert(subject.id.clone(), subject);
    let pr = serde_json::from_value(json!({"pr": 7, "title": "Change", "author": "user", "branch": "feature",
        "dest": "master", "head": sha("head"), "ours": true}))
    .unwrap();
    s.state.world.open_prs.insert("ex".into(), vec![pr]);
    s.operator(json!({"review": {"project": "ex", "pr": 7, "difficulty": "2.5"}})).unwrap();
    let key = "pr-ex-7/foreman";
    let failed = |s: &mut Sim| {
        let card = s.state.cards.get_mut("pr-ex-7").unwrap();
        card.stage = Stage::Done;
        card.review.as_mut().unwrap().finished =
            Some(Finished { head: sha("head"), on: sha("base"), clean: true, failed: true });
    };
    failed(&mut s);

    let repeat = json!({"rereview": {"card": "ex-1"}});
    let pools = s.config.pools.clone();
    s.clear_prices();
    assert!(s.operator(repeat.clone()).unwrap_err().message.contains("codex"));
    assert_eq!(s.card("pr-ex-7").run, 1);
    s.config.pools = pools;
    s.operator(repeat.clone()).unwrap();
    assert_eq!(s.state.agents[key].difficulty.as_ref().unwrap().to_string(), "2.5");

    failed(&mut s);
    s.state.agents.get_mut(key).unwrap().difficulty = None;
    assert!(s.operator(repeat).unwrap_err().message.contains("no rating"));
    s.operator(json!({"rereview": {"card": "ex-1", "difficulty": "4.5"}})).unwrap();
    assert_eq!(s.state.agents[key].difficulty.as_ref().unwrap().to_string(), "4.5");
}

const TERRA: (&str, &str, &str) = ("codex", "gpt-6.1-terra", "high");

// Reasoning's and backend's rows each have a pair of their own that outscores the shared one, so the pair tells
// which topic decided.
fn started_at(words: &str) -> Sim {
    let row = |seat: &str, (cli, model, effort): (&str, &str, &str)| json!({"seat": seat, "cli": cli, "model": model, "effort": effort, "elo": 2000, "price": 1});
    let mut s = Sim::new();
    s.price_pool("agy gemini", 200);
    s.scores = common::scores_with(&[row("builder.reasoning", TERRA), row("builder.backend", NEON)]);
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": words}})).unwrap();
    s.settle_actions();
    let cloned = |p: &mork_types::work::Purpose| matches!(p, mork_types::work::Purpose::Clone { card, .. } if card.as_str() == CARD);
    let id = s.open_jobs(cloned)[0].clone();
    s.end_job(&id, json!({}));
    s.settle_actions();
    s
}

// The builder's `seat.choice` record from its start: its deciding topic, that topic's rating, and the pair.
fn start_choice(s: &Sim) -> (Value, Value, (String, String, String)) {
    let made: Vec<Value> = choices(s).into_iter().filter(|r| r["agent"] == BUILDER).collect();
    assert_eq!(made.len(), 1, "{made:?}");
    (made[0]["topic"].clone(), made[0]["given"].clone(), chosen(&made[0]))
}

#[test]
fn a_full_start_whose_reasoning_is_hardest_runs_reasoning_s_pair() {
    let s = started_at("reasoning=4.8,text=2.5");
    let rating = Difficulty::parse("reasoning=4.8,text=2.5").unwrap();
    assert_eq!(s.state.agents[BUILDER].difficulty, Some(rating));
    assert_eq!(next_of(&s, BUILDER), Some(engine(TERRA, choice::ENGINE)));
    assert_eq!(start_choice(&s), (json!("reasoning"), json!(4.8), named(TERRA)));

    // A bare start rating is the reasoning topic's alone.
    let s = started_at("3.5");
    assert_eq!(s.state.agents[BUILDER].difficulty, Some(Difficulty::parse("reasoning=3.5").unwrap()));
    assert_eq!(next_of(&s, BUILDER), Some(engine(TERRA, choice::ENGINE)));
    assert_eq!(start_choice(&s), (json!("reasoning"), json!(3.5), named(TERRA)));
}

#[test]
fn a_full_start_whose_backend_is_hardest_runs_backend_s_pair_over_reasoning_s() {
    let s = started_at("reasoning=3.5,backend=4.8");
    let rating = Difficulty::parse("reasoning=3.5,backend=4.8").unwrap();
    assert_eq!(s.state.agents[BUILDER].difficulty, Some(rating));
    assert_eq!(next_of(&s, BUILDER), Some(engine(NEON, choice::ENGINE)));
    assert_eq!(start_choice(&s), (json!("backend"), json!(4.8), named(NEON)));
}

// fac-843: the feed's announced reset is a prediction of its own beside the manual one, the earliest of all counting.

fn feed(s: &mut Sim, at: Option<i64>) -> mork_core::decide::Decision {
    let entry = at.map(|at_ms| ResetEntry { at_ms, note: Some("banked: x".into()), url: None });
    s.apply(Event::FeedReset { pool: "codex".into(), entry })
}

fn resets(s: &Sim) -> Vec<(ResetSource, i64)> {
    s.state.pool_resets.iter().map(|((_, source), e)| (*source, e.at_ms)).collect()
}

#[test]
fn the_earliest_of_the_reported_manual_and_announced_resets_sets_the_pace() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.scores = table(&[("builder.backend", SOL, 1000.0, 1.0)], json!({}));
    let a = rated(&s, "backend=3.0");
    s.state.stances.remove("codex");
    // Half the quota left: past the reported half week's 1, the stranded-quota floor is four times the share of the
    // week left before the earliest deadline.
    let week = 7 * DAY_MS;
    let at = |s: &Sim, sixteenths: i64| s.now + week * sixteenths / 16;
    let reported = at(&s, 8);
    let week_read = reading(Cli::Codex, "week", 50, reported, false, s.now);
    put(&mut s, week_read);
    let factor = |s: &Sim| factor_of(&record(s, &a), "gpt-6.2-sol");
    assert!((factor(&s) - 1.0).abs() < 1e-3);
    let manual = at(&s, 2);
    s.operator(common::reset_command("codex", manual)).unwrap();
    assert!((factor(&s) - 0.5).abs() < 1e-3);
    let announced = at(&s, 1);
    feed(&mut s, Some(announced));
    assert!((factor(&s) - 0.25).abs() < 1e-3);
    let stance = s.operator(json!({"stance":{"pool":"codex","stance":"save","until-reset":true}})).unwrap();
    assert_eq!(stance["stance"]["until_ms"], announced);
    s.state.stances.clear();
    let after_manual = at(&s, 3);
    feed(&mut s, Some(after_manual));
    assert!((factor(&s) - 0.5).abs() < 1e-3);
    s.operator(json!({"pool.reset":{"pool":"codex","timestamp":"clear"}})).unwrap();
    assert!((factor(&s) - 0.75).abs() < 1e-3);
    feed(&mut s, None);
    assert!((factor(&s) - 1.0).abs() < 1e-3);
}

#[test]
fn the_feed_and_the_manual_reset_change_clear_and_expire_apart() {
    let mut s = Sim::new();
    let (soon, later) = (s.now + 60_000, s.now + DAY_MS);
    s.operator(common::reset_command("codex", later)).unwrap();
    feed(&mut s, Some(soon));
    assert_eq!(resets(&s), [(ResetSource::Manual, later), (ResetSource::Feed, soon)]);
    let row = s.journal.last().unwrap();
    assert_eq!(row.1, "pool.reset");
    let expected = json!({"pool": "codex", "source": "feed", "at_ms": soon, "note": "banked: x", "url": null,
                          "from": "engine"});
    assert_eq!(row.3, expected);
    // An unchanged read changes and journals nothing.
    let rows = s.journal.len();
    let same = feed(&mut s, Some(soon));
    assert!(same.changes.is_empty() && s.journal.len() == rows);
    s.operator(common::reset_command("codex", later + 1000)).unwrap();
    s.operator(json!({"pool.reset":{"pool":"codex","timestamp":"clear"}})).unwrap();
    assert_eq!(resets(&s), [(ResetSource::Feed, soon)]);
    s.operator(common::reset_command("codex", later)).unwrap();
    feed(&mut s, None);
    assert_eq!(resets(&s), [(ResetSource::Manual, later)]);
    assert_eq!(s.journal.last().unwrap().3["at_ms"], Value::Null);
    feed(&mut s, Some(soon));
    s.now = soon;
    s.apply(Event::Tick);
    assert_eq!(resets(&s), [(ResetSource::Manual, later)]);
    // A deadline already passed counts as none.
    let (rows, now) = (s.journal.len(), s.now);
    assert!(feed(&mut s, Some(now)).changes.is_empty() && s.journal.len() == rows);
}

#[test]
fn a_waiting_codex_seat_retries_when_the_announced_reset_passes() {
    let mut s = card("backend=3.0", SOL, "operator");
    let at = s.now + 30_000;
    limit_hit(&mut s);
    let reached = reading(Cli::Codex, "week", 100, at + DAY_MS, true, s.now);
    put(&mut s, reached);
    feed(&mut s, Some(at));
    s.now = at - 1;
    assert!(!s.owed(BUILDER));
    s.now = at;
    assert!(s.owed(BUILDER));
    s.apply(Event::Tick);
    assert!(s.state.pool_resets.is_empty());
    assert!(s.owed(BUILDER));
}

#[test]
fn a_start_with_the_feed_turned_off_clears_only_the_announced_reset() {
    let mut s = Sim::new();
    let (soon, later) = (s.now + 60_000, s.now + DAY_MS);
    s.operator(common::reset_command("codex", later)).unwrap();
    feed(&mut s, Some(soon));
    s.apply(Event::Started);
    assert_eq!(resets(&s), [(ResetSource::Manual, later), (ResetSource::Feed, soon)]);
    s.config.mork.codex_resets_url = String::new();
    s.apply(Event::Started);
    assert_eq!(resets(&s), [(ResetSource::Manual, later)]);
    let cleared = |j: &&(i64, String, Option<String>, Value)| j.3["source"] == "feed" && j.3["at_ms"].is_null();
    assert_eq!(s.journal.iter().filter(cleared).count(), 1);
}

#[test]
fn a_start_with_the_feed_turned_off_drops_a_passed_announced_reset_without_a_retry() {
    let mut s = card("backend=3.0", SOL, "operator");
    let at = s.now + 30_000;
    limit_hit(&mut s);
    let reached = reading(Cli::Codex, "week", 100, at + DAY_MS, true, s.now);
    put(&mut s, reached);
    let later = s.now + DAY_MS / 2;
    s.operator(common::reset_command("codex", later)).unwrap();
    feed(&mut s, Some(at));
    s.now = at;
    // Before a Tick drops it, the passed announced reset would release the waiting seat.
    assert!(s.owed(BUILDER));
    s.config.mork.codex_resets_url = String::new();
    let rows = s.journal.len();
    s.apply(Event::Started);
    assert_eq!(resets(&s), [(ResetSource::Manual, later)]);
    assert_eq!(s.journal.len(), rows);
    assert!(!s.owed(BUILDER));
    s.apply(Event::Tick);
    assert!(!s.owed(BUILDER));
    assert_eq!(resets(&s), [(ResetSource::Manual, later)]);
}

#[test]
fn unoffered_pending_pairs_are_ignored_for_dm_and_reviewer_diversity() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.scores = table(
        &[
            ("builder.reasoning", SOL, 1000.0, 1.0),
            ("review-foreman", SOL, 1000.0, 1.0),
            ("reviewer.correctness", SOL, 1000.0, 1.0),
        ],
        json!({}),
    );

    // A room with an unoffered pending pair passes its offered choice to a newly opened DM.
    let room = s.state.agents.get_mut(BUILDER).unwrap();
    room.choice = Some(engine(SOL, "operator"));
    room.pending = Some(Choice {
        cli: Cli::Claude,
        account: Some("removed".into()),
        model: "claude-opus-4-6".into(),
        effort: Effort::High,
        by: "operator".into(),
    });
    s.operator(json!({"dm": {"card": CARD, "role": "builder"}})).unwrap();
    assert_eq!(s.state.agents[DM].choice.as_ref().map(|c| c.model.as_str()), Some(SOL.1));

    // A reviewer's diversity penalty reads another reviewer's offered next pair, skipping an unoffered pending pick.
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let rc = s.review_card(CARD);
    let r1 = format!("{rc}/reviewer-1");
    let r2 = format!("{rc}/reviewer-2");
    let mut a1 = mork_core::post::new_agent(&mork_core::messages::places::Who {
        key: mork_types::AgentKey::new(&r1),
        seat: mork_types::SeatName::new("reviewer"),
        role: mork_types::reply::Role::Reviewer,
        place: mork_types::PlaceId::new(format!("{r1}/dm")),
    });
    a1.choice = Some(engine(SOL, choice::ENGINE));
    a1.pending = Some(Choice {
        cli: Cli::Claude,
        account: Some("removed".into()),
        model: "claude-opus-4-6".into(),
        effort: Effort::High,
        by: "operator".into(),
    });
    s.state.agents.insert(a1.key.clone(), a1);
    let mut a2 = mork_core::post::new_agent(&mork_core::messages::places::Who {
        key: mork_types::AgentKey::new(&r2),
        seat: mork_types::SeatName::new("reviewer"),
        role: mork_types::reply::Role::Reviewer,
        place: mork_types::PlaceId::new(format!("{r2}/dm")),
    });
    a2.difficulty = Some(Difficulty::for_seat("reviewer", "correctness=3.0").unwrap());
    // The builder moves off SOL so its own maker penalty can't stand in for the reviewer's.
    let room = s.state.agents.get_mut(BUILDER).unwrap();
    (room.choice, room.pending, room.makers) = (Some(engine(NEON, "operator")), None, Default::default());
    let chosen = choice::choose(&s.state, s.ctx(), &a2, Why::Start, None).unwrap();
    let sol_penalty = chosen.record["candidates"][0]["penalty"].as_f64().unwrap();
    assert!(
        (sol_penalty - 15.0).abs() < 1e-9,
        "other reviewer's offered openai choice must penalize SOL: {}",
        chosen.record
    );
}

#[test]
fn a_closing_seat_reserves_its_launched_pair_not_an_unlaunched_pending_one() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.state.stances.clear();
    let week = reading(Cli::Codex, "week", 50, s.now + 7 * DAY_MS / 2, false, s.now);
    put(&mut s, week);
    let roles = [("builder".to_owned(), mork_types::routing::Estimate { sum: 100.0, weight: 1.0 })].into();
    s.reservation_costs = Some(mork_types::routing::Costs { pairs: Default::default(), roles });
    // The builder's closing turn runs on the pair its session launched with, though a later pick waits unlaunched.
    let b = s.state.agents.get_mut(BUILDER).unwrap();
    (b.choice, b.pending, b.owed) = (Some(engine(SOL, choice::ENGINE)), Some(engine(OPUS, "operator")), None);
    (b.status, b.retiring) = (AgentStatus::Idle, Some(Retiring { remove: false, asked: false, resumed: false }));
    // Its build session launched and ran a turn just now: the first deliverable's approve renewed the brief's (fac-916).
    (b.session_started, b.last_turn_ms) = (true, Some(s.now));
    let pass: mork_types::lookback::PassConfig = serde_json::from_value(json!({"mode":"scheduled","days":2})).unwrap();
    let read = mork_types::lookback::Read::Pulse;
    s.config.projects.get_mut("ex").unwrap().passes.insert(read, pass);
    let cursor = mork_types::lookback::Cursor {
        project: "ex".into(),
        read,
        started_ms: None,
        ended_ms: s.now - 2 * DAY_MS,
        commit: None,
    };
    s.state.lookbacks.entry("ex".into()).or_default().insert(read, cursor);
    s.journal.clear();
    s.apply(Event::Tick);
    let starts = choices(&s);
    let start = starts.iter().find(|r| r["agent"] != BUILDER).unwrap_or_else(|| panic!("{starts:?}"));
    // The closing builder's $100 on the codex week leaves 29 points, as the pass sees it.
    assert!((factor_of(start, "gpt-6.2-sol") - 0.5 / 0.29).abs() < 1e-4, "{start}");
}

// fac-850: an unwalled outside review's foreman may run Codex only on its card's Outside standing.
#[test]
fn outside_reviews_started_in_one_poll_count_each_others_reservations() {
    let mut s = Sim::new();
    s.state.stances.clear();
    s.config.seats.entry("review-foreman".into()).or_default().wall = Some(mork_types::config::Wall::None);
    s.scores = table(&[("review-foreman", SOL, 1000.0, 1.0)], json!({}));
    let week = reading(Cli::Codex, "week", 50, s.now + 7 * DAY_MS / 2, false, s.now);
    put(&mut s, week);
    let roles = [("review-foreman".to_owned(), mork_types::routing::Estimate { sum: 100.0, weight: 1.0 })].into();
    s.reservation_costs = Some(mork_types::routing::Costs { pairs: Default::default(), roles });
    let pr = |pr: u64| mork_types::work::OpenPr {
        review_requested: false,
        pr,
        author: "colleague".into(),
        title: format!("PR {pr}"),
        branch: format!("feat-{pr}"),
        head: common::sha(&format!("h{pr}")),
        fork: false,
        ours: false,
        dest: "master".into(),
        updated: String::new(),
        link: String::new(),
        description: String::new(),
        tickets: Vec::new(),
    };
    s.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![pr(7), pr(8)] });
    let starts = choices(&s);
    assert_eq!(starts.len(), 2, "{starts:?}");
    // Neither card is in the state yet: the second sees the first's $100 as spent only from the staged card.
    let close = |r: &Value, f: f64| (factor_of(r, "gpt-6.2-sol") - f).abs() < 1e-4;
    assert!(close(&starts[0], 1.0) && close(&starts[1], 0.5 / 0.29), "{starts:?}");
}

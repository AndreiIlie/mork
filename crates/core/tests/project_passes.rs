// why: an invalid fixture or refused setup command fails the test.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Sim, reply};
use mork_core::agents::pools;
use mork_core::agents::turns::{due, plan};
use mork_core::decide::{Ctx, Event, decide};
use mork_core::lifecycle::lookback::live;
use mork_types::AskId;
use mork_types::ask::AskKind;
use mork_types::card::Stage;
use mork_types::config::{Cli, OPUS, SOL};
use mork_types::lookback::{Cursor, PassConfig, Read, Trigger};
use mork_types::protocol::ErrorCode;
use mork_types::state::{Owed, Retiring, Sender};
use mork_types::usage::{Account, Held, Limit, Stance};
use mork_types::work::Purpose;
use serde_json::{Value, json};

const PROJECT: &str = "web";
const CARD: &str = "lookback-web-1";
const FOREMAN: &str = "lookback-web-1/foreman";
const DAY: i64 = 86_400_000;

fn pass_sim() -> Sim {
    let mut sim = Sim::new();
    sim.state.stances.clear();
    for pool in ["claude live", "agy gemini", "agy 3p"] {
        sim.price_pool(pool, 200);
    }
    sim.scores = common::scores_with(&[
        json!({"seat":"builder.reasoning", "cli":"claude", "model":OPUS, "effort":"xhigh", "elo":1000, "price":1}),
        json!({"seat":"builder.reasoning", "cli":"agy", "model":"gemini-4-neon", "effort":"high", "elo":1000, "price":1}),
        json!({"seat":"builder.reasoning", "cli":"agy", "model":OPUS, "effort":"high", "elo":1000, "price":1}),
    ]);
    sim
}

fn set_pass(s: &mut Sim, project: &str, read: Read, config: Value) {
    let pass: PassConfig = serde_json::from_value(config).unwrap();
    s.config.projects.get_mut(project).unwrap().passes.insert(read, pass);
}

fn tick(s: &mut Sim) {
    s.apply(Event::Tick);
}

fn running(s: &Sim) -> bool {
    live(&s.state, &PROJECT.into()).is_some()
}

fn cloned(s: &mut Sim, card: &str) {
    s.settle_actions();
    s.answer_job(
        "pass clone",
        |p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == card),
        json!({"lookback": {}}),
    );
    assert_eq!(s.stage(card), Stage::Report);
}

fn note(s: &mut Sim, project: &str, kind: &str) -> String {
    s.operator(json!({"notes.add":{"project":project,"kind":kind,"text":"a lesson"}})).unwrap()["notes.add"]["id"]
        .to_string()
}

fn write(name: &str, memory: &str) -> Value {
    json!({"memory.write":{"memory":memory,"name":name,"text":"Content","description":name,"new":true}})
}

fn delete(name: &str) -> Value {
    json!({"memory.delete":{"memory":PROJECT,"name":name}})
}

fn act(s: &mut Sim, cmd: Value) -> Value {
    s.cmd(Sender::Agent(FOREMAN.into()), cmd).unwrap()
}

#[test]
fn scheduled_positive_thresholds_and_manual_override() {
    for mode in ["scheduled", "manual"] {
        for threshold in ["landings", "edits", "notes", "days"] {
            let mut s = pass_sim();
            set_pass(&mut s, PROJECT, Read::Pulse, json!({"mode":mode,threshold:2}));
            s.state.landings.insert(PROJECT.into(), 100);
            s.operator(write("old", PROJECT)).unwrap();
            note(&mut s, PROJECT, "lesson");
            tick(&mut s);
            assert!(!running(&s));
            for n in 1..=2 {
                match threshold {
                    "landings" => *s.state.landings.get_mut(PROJECT).unwrap() += 1,
                    "edits" => {
                        s.operator(write("new", PROJECT)).unwrap();
                    }
                    "notes" => {
                        note(&mut s, PROJECT, "lesson");
                    }
                    _ => s.now += DAY,
                }
                tick(&mut s);
                assert_eq!(running(&s), mode == "scheduled" && n == 2, "{mode} {threshold} {n}");
            }
            tick(&mut s);
            assert_eq!(s.state.cards.len(), usize::from(mode == "scheduled"));
        }
    }
}

#[test]
fn close_and_early_done_rearm_notes_without_moving_last_completion_or_pulse_range() {
    let mut s = Sim::new();
    set_pass(&mut s, PROJECT, Read::Pulse, json!({"mode":"scheduled","notes":1}));
    tick(&mut s);
    note(&mut s, PROJECT, "lesson");
    tick(&mut s);
    s.operator(json!({"close":{"card":CARD,"why":"cancel"}})).unwrap();
    tick(&mut s);
    assert!(!running(&s));
    assert!(s.state.lookbacks.is_empty());
    note(&mut s, PROJECT, "lesson");
    tick(&mut s);
    let second = "lookback-web-2";
    cloned(&mut s, second);
    s.turn(&format!("{second}/foreman"), reply("report-ready", "Ready"));
    assert_eq!(s.stage(second), Stage::Done);
    assert!(!s.state.asks.values().any(|a| a.kind == mork_types::ask::AskKind::Done));
    let cursor = s.state.lookbacks[PROJECT][&Read::Pulse].clone();
    tick(&mut s);
    assert!(!running(&s));
    for dismiss in
        [json!({"close":{"card":"lookback-web-3","why":"cancel"}}), json!({"done":{"card":"lookback-web-4"}})]
    {
        note(&mut s, PROJECT, "lesson");
        tick(&mut s);
        s.operator(dismiss).unwrap();
        tick(&mut s);
        assert!(!running(&s));
        assert_eq!(s.state.lookbacks[PROJECT][&Read::Pulse], cursor);
    }
    note(&mut s, PROJECT, "lesson");
    tick(&mut s);
    assert_eq!(s.card("lookback-web-5").lookback.unwrap().from, cursor.commit);
}

#[test]
fn days_use_existing_completed_cursor_on_first_tick() {
    let mut s = pass_sim();
    let c = Cursor {
        project: PROJECT.into(),
        read: Read::Pulse,
        started_ms: None,
        ended_ms: s.now - 2 * DAY,
        commit: None,
    };
    s.state.lookbacks.entry(PROJECT.into()).or_default().insert(Read::Pulse, c);
    set_pass(&mut s, PROJECT, Read::Pulse, json!({"mode":"scheduled","days":2}));
    tick(&mut s);
    assert!(running(&s));
}

fn auto(s: &mut Sim) {
    set_pass(s, PROJECT, Read::Pulse, json!({"mode":"auto"}));
    tick(s);
}

fn land(s: &mut Sim, project: &str, count: u64) {
    s.state.landings.insert(project.into(), count);
}

fn limit(
    s: &mut Sim,
    cli: Cli,
    bucket: &str,
    window: &str,
    percent: Option<u32>,
    reached: bool,
    account: Option<&str>,
) {
    let length = mork_types::usage::length_ms(window).unwrap();
    let l = Limit {
        cli,
        bucket: bucket.into(),
        window: window.into(),
        percent,
        reached,
        seen_ms: s.now,
        resets_at: Some((s.now + length / 2) / 1000),
        account: account.map(|id| Account { id: id.into(), plan: "max".into() }),
    };
    s.state.limits.insert(l.key(), l);
}

fn pass_with_report_question(trigger: Trigger) -> (Sim, AskId) {
    let mut s = pass_sim();
    if trigger == Trigger::Scheduled {
        limit(&mut s, Cli::Codex, "account", "week", Some(0), false, None);
        set_pass(&mut s, PROJECT, Read::Pulse, json!({"mode":"scheduled", "landings":1}));
        tick(&mut s);
    } else {
        auto(&mut s);
        limit(&mut s, Cli::Codex, "account", "week", Some(0), false, None);
    }
    land(&mut s, PROJECT, 100);
    tick(&mut s);
    cloned(&mut s, CARD);
    let run = s.card(CARD).lookback.unwrap();
    assert_eq!(run.trigger, trigger);
    assert_eq!(run.pool.as_deref(), (trigger == Trigger::Auto).then_some("codex"));

    let mut question = reply("report-ready", "One decision remains");
    question["hand"]["ask"] = json!(true);
    question["hand"]["options"] = json!(["Keep", "Remove"]);
    question["hand"]["pick"] = json!(1);
    s.turn(FOREMAN, question);
    let asks: Vec<_> = s.state.asks.values().filter(|a| a.open).collect();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].kind, AskKind::Answer);
    assert_eq!(asks[0].choices.as_ref().unwrap().options, ["Keep", "Remove"]);
    assert_eq!(s.stage(CARD), Stage::Report);
    assert!(s.state.lookbacks.is_empty());
    let id = asks[0].id.clone();
    (s, id)
}

fn finish_report(s: &mut Sim) {
    s.turn(FOREMAN, reply("report-ready", "Ready"));
    assert_eq!(s.stage(CARD), Stage::Done);
    assert!(s.state.lookbacks[PROJECT].contains_key(&Read::Pulse));
    assert!(s.state.asks.values().all(|a| !a.open && a.kind != AskKind::Done));
}

#[test]
fn a_scheduled_or_auto_report_waits_for_the_answer_raised_with_it() {
    for trigger in [Trigger::Scheduled, Trigger::Auto] {
        let (mut s, ask) = pass_with_report_question(trigger);
        s.operator(json!({"say": {"place": CARD, "text": "1", "ask": ask, "choice": 1}})).unwrap();
        finish_report(&mut s);
    }
}

#[test]
fn acknowledging_a_pass_question_wakes_its_foreman() {
    for trigger in [Trigger::Scheduled, Trigger::Auto] {
        let (mut s, ask) = pass_with_report_question(trigger);
        tick(&mut s);
        assert!(!s.owed(FOREMAN), "{trigger:?} foreman should wait while the ask is open");

        s.operator(json!({"ack": {"ask": ask}})).unwrap();
        tick(&mut s);
        assert!(s.owed(FOREMAN), "{trigger:?} foreman should get another turn after ack");
        assert_eq!(s.stage(CARD), Stage::Report);
        assert!(s.state.lookbacks.is_empty());
        finish_report(&mut s);
    }
}

fn check_start(s: &mut Sim) {
    let view = s.operator(json!({"projects":{}})).unwrap();
    let project = view["projects"]["projects"].as_array().unwrap().iter().find(|p| p["name"] == PROJECT).unwrap();
    let row = s.journal.iter().find(|(_, kind, _, _)| kind == "card.start").unwrap();
    let data = &row.3;
    assert_eq!(row.2.as_deref(), Some(CARD));
    assert_eq!(data["score"]["landings"], project["passes"][0]["score"]["landings"]);
    assert_eq!(data["bar"], project["passes"][0]["bar"]);
    assert_eq!(data["bar"], 70);
    assert_eq!(data["spare"], 30);
    assert_eq!(data["pool"], "codex");
    assert!(data.get("model").is_none() && data.get("effort").is_none());
    assert!(!s.journal.iter().any(|(_, kind, _, _)| kind == "route"));
}

#[test]
fn auto_checks_activity_the_bar_and_each_applicable_window() {
    let mut s = pass_sim();
    auto(&mut s);
    set_pass(&mut s, "ex", Read::Pulse, json!({"mode":"auto"}));
    tick(&mut s);
    s.now += 30 * DAY;
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    tick(&mut s);
    assert!(!running(&s), "elapsed time started a pass");
    land(&mut s, PROJECT, 1);
    limit(&mut s, Cli::Codex, "account", "week", Some(49), false, None);
    tick(&mut s);
    assert!(!running(&s), "activity below the bar started a pass");
    land(&mut s, PROJECT, 100);
    land(&mut s, "ex", 80);
    for (week, short, reached, starts) in [
        (None, None, false, false),
        (Some(50), None, false, false),
        (Some(20), Some(89), false, false),
        (Some(20), None, true, false),
        (Some(20), None, false, true),
    ] {
        limit(&mut s, Cli::Codex, "account", "week", week, false, None);
        limit(&mut s, Cli::Codex, "account", "5h", short, reached, None);
        tick(&mut s);
        assert_eq!(running(&s), starts);
    }
    check_start(&mut s);
    cloned(&mut s, CARD);
    s.turn_started(FOREMAN);
    tick(&mut s);
    assert!(live(&s.state, &"ex".into()).is_none());
}

#[test]
fn dream_beats_an_eligible_pulse_on_new_project_edits_and_lessons() {
    let mut s = pass_sim();
    auto(&mut s);
    for read in [Read::DeepSweep, Read::Dream] {
        set_pass(&mut s, PROJECT, read, json!({"mode":"auto"}));
    }
    tick(&mut s);
    land(&mut s, PROJECT, 20);
    for n in 0..5 {
        note(&mut s, PROJECT, "lesson");
        s.operator(write(&format!("new-{n}"), PROJECT)).unwrap();
    }
    limit(&mut s, Cli::Codex, "account", "week", Some(0), false, None);
    tick(&mut s);
    assert_eq!(s.card(CARD).lookback.unwrap().read, Read::Dream);
    let score = &s.journal.iter().find(|(_, k, _, _)| k == "card.start").unwrap().3["score"];
    assert_eq!(score["notes"], 50.0);
    assert_eq!(score["edits"], 20.0);
    assert_eq!(score["total"], 70.0);
    assert!(score.get("days").is_none());
}

#[test]
fn dream_on_burn_waits_for_more_than_one_memory_edit() {
    let mut s = pass_sim();
    set_pass(&mut s, PROJECT, Read::Dream, json!({"mode":"auto"}));
    stance(&mut s, "codex", "burn");
    tick(&mut s);
    s.operator(write("first", PROJECT)).unwrap();
    s.now += 30 * DAY;
    let before = pass_row(&s, PROJECT, Read::Dream).auto.unwrap();
    assert_eq!((before.score, before.target), (4, Some(5)));
    tick(&mut s);
    assert!(!running(&s));
    s.operator(write("second", PROJECT)).unwrap();
    limit(&mut s, Cli::Codex, "account", "5h", Some(80), false, None);
    let capped = pass_row(&s, PROJECT, Read::Dream).auto.unwrap();
    assert_eq!((capped.score, capped.target), (9, Some(91)));
    tick(&mut s);
    assert!(!running(&s));

    s.now += 3 * 3_600_000;
    tick(&mut s);
    assert_eq!(s.card(CARD).lookback.unwrap().read, Read::Dream);
}

fn complete_manual_pass(s: &mut Sim, read: &str) {
    let started = s.operator(json!({"lookback": {"project":PROJECT, "read":read}})).unwrap();
    let card = started["lookback"]["card"].as_str().unwrap();
    assert!(s.card(card).lookback.unwrap().pool.is_none());
    cloned(s, card);
    s.turn(&format!("{card}/foreman"), reply("report-ready", "Ready"));
    s.operator(json!({"done":{"card":card}})).unwrap();
}

#[test]
fn deep_sweep_waits_for_six_completed_pulses_cooldown_and_quota() {
    let mut s = pass_sim();
    // Claude signed out, so Codex's stance alone gives the quota.
    s.claude_accounts.clear();
    auto(&mut s);
    set_pass(&mut s, PROJECT, Read::DeepSweep, json!({"mode":"auto"}));
    stance(&mut s, "codex", "burn");
    complete_manual_pass(&mut s, "deep-sweep");
    for _ in 0..5 {
        complete_manual_pass(&mut s, "pulse");
    }
    let waiting = pass_row(&s, PROJECT, Read::DeepSweep).auto.unwrap();
    assert_eq!(
        (waiting.score, waiting.target, waiting.target_met, waiting.waiting.as_deref()),
        (5, Some(6), false, Some("waiting for completed Pulses"))
    );
    tick(&mut s);
    assert!(!running(&s));

    complete_manual_pass(&mut s, "pulse");
    let ready_at = s.state.lookbacks[PROJECT][&Read::DeepSweep].ended_ms + 7 * DAY;
    s.now = ready_at - 1_001;
    tick(&mut s);
    assert!(!running(&s));
    let cooling = pass_row(&s, PROJECT, Read::DeepSweep).auto.unwrap();
    assert_eq!(
        (cooling.score, cooling.target, cooling.target_met, cooling.waiting.as_deref()),
        (6, Some(6), false, Some("waiting for seven days since last Deep sweep"))
    );

    s.now += 1;
    assert_eq!(pass_row(&s, PROJECT, Read::DeepSweep).auto.unwrap().waiting.as_deref(), Some("ready"));
    stance(&mut s, "codex", "normal");
    tick(&mut s);
    assert!(!running(&s));
    let no_quota = pass_row(&s, PROJECT, Read::DeepSweep).auto.unwrap();
    assert_eq!(
        (no_quota.target, no_quota.target_met, no_quota.waiting.as_deref()),
        (Some(6), true, Some("no spare quota"))
    );
    stance(&mut s, "codex", "burn");
    land(&mut s, PROJECT, 100);
    let projects = s.operator(json!({"projects":{}})).unwrap();
    let project = projects["projects"]["projects"].as_array().unwrap().iter().find(|p| p["name"] == PROJECT).unwrap();
    let row = &project["passes"][1];
    assert_eq!((&row["pulses"], &row["target"]), (&json!(6), &json!(6)));
    assert!(row.get("score").is_none());

    tick(&mut s);
    let card = live(&s.state, &PROJECT.into()).unwrap().0.clone();
    assert_eq!(s.card(card.as_str()).lookback.unwrap().read, Read::DeepSweep);
    let started = &s.journal.iter().rev().find(|(_, k, _, _)| k == "card.start").unwrap().3;
    assert_eq!((&started["pulses"], &started["target"]), (&row["pulses"], &row["target"]));

    s.operator(json!({"close":{"card":card, "why":"Dismiss the unlocked sweep"}})).unwrap();
    assert_eq!(pass_row(&s, PROJECT, Read::DeepSweep).auto.unwrap().score, 0);
    tick(&mut s);
    assert_eq!(live(&s.state, &PROJECT.into()).unwrap().1, Read::Pulse);
}

#[test]
fn quota_uses_the_signed_in_account_and_any_selectable_pool() {
    let mut s = pass_sim();
    auto(&mut s);
    land(&mut s, PROJECT, 100);
    limit(&mut s, Cli::Claude, "account", "week", Some(5), false, Some("old"));
    tick(&mut s);
    assert!(!running(&s), "another Claude account supplied headroom");
    limit(&mut s, Cli::Agy, "3p", "week", Some(10), false, None);
    tick(&mut s);
    assert!(running(&s), "the agy pool has a selectable pair");
    let start = &s.journal.iter().find(|(_, kind, _, _)| kind == "card.start").unwrap().3;
    assert_eq!(start["pool"], "agy 3p");
}

fn quote(s: &Sim, cli: Cli, model: &str) -> pools::Quote {
    quote_account(s, (cli == Cli::Claude).then_some("live"), cli, model)
}

fn quote_account(s: &Sim, account: Option<&str>, cli: Cli, model: &str) -> pools::Quote {
    pools::quote(&s.state, s.ctx(), account, cli, model, &Default::default(), None)
}

#[test]
fn a_prediction_supplies_missing_weekly_dates_and_bounds_each_fable_week() {
    let mut s = pass_sim();
    let at = s.now + DAY;
    let cmd = common::reset_command("claude live", at);
    s.operator(cmd).unwrap();
    let stance = s.operator(json!({"stance":{"pool":"claude live","stance":"save","until-reset":true}})).unwrap();
    assert_eq!(stance["stance"]["until_ms"], at);
    s.state.stances.clear();
    limit(&mut s, Cli::Claude, "account", "week", Some(20), false, Some("live"));
    limit(&mut s, Cli::Claude, "account", "seven_day_overage_included", Some(80), false, Some("live"));
    let account = s.state.limits.get_mut("claude/live/account/week").unwrap();
    account.resets_at = None;
    // The account week's 80% left can't be spent in the day to its prediction at twice normal pace.
    assert!((quote(&s, Cli::Claude, OPUS).factor - 2.0 / 7.0 / 0.8).abs() < 0.0001);
    let fable = "claude-fable-5-2";
    // Fable's week burned 80% since its start, seeded by two hours at normal pace, against 20% left until the deadline.
    let burn = |gone: f64| (0.8 + 2.0 / 168.0) / (gone + 2.0 / 168.0);
    assert!((quote(&s, Cli::Claude, fable).factor - burn(0.5) / 1.4).abs() < 0.0001);
    let own = s.state.limits.get_mut("claude/live/account/seven_day_overage_included").unwrap();
    own.resets_at = Some(s.now + DAY / 2);
    // Half a day left: its slow pace gives way to the 20% that twice normal pace can't spend.
    assert!((quote(&s, Cli::Claude, fable).factor - 2.0 * 0.5 / 7.0 / 0.2).abs() < 0.0001);
}

#[test]
fn manual_resets_require_stance_authority_a_supported_pool_and_a_future_timestamp() {
    let mut s = pass_sim();
    let command = |pool: &str, timestamp: &str| {
        let spec = mork_types::catalog::find("pool.reset", false).unwrap();
        mork_types::words::command(spec, &[pool.into(), timestamp.into()]).unwrap()
    };
    let offset = "2040-02-29T03:04:05.321+03:00";
    assert!(s.cmd(mork_types::state::Sender::Agent("worker".into()), command("codex", offset)).is_err());
    assert!(s.operator(command("agy gemini", offset)).is_err());
    for invalid in ["2020-01-01T00:00:00Z", "2040-02-30T00:00:00Z", "2040-02-29T00:00:00", "2040-02-29T00:00:00+30:00"]
    {
        assert!(s.operator(command("codex", invalid)).is_err(), "{invalid}");
    }
    let from = mork_types::state::Sender::Orchestrator("web".into());
    let saved = s.cmd(from, command("codex", offset)).unwrap();
    let utc = s.operator(command("codex", "2040-02-29T00:04:05.321Z")).unwrap();
    assert_eq!(saved, utc);
    assert_eq!(saved["pool.reset"]["at_ms"].as_i64().unwrap() % 1000, 321);
}

#[test]
fn a_prediction_keeps_untouched_codex_weeks_open_with_their_spare() {
    let quotes = [None, Some(-1000)].map(|offset| {
        let mut s = pass_sim();
        limit(&mut s, Cli::Codex, "account", "week", Some(0), false, None);
        s.state.limits.get_mut("codex/account/week").unwrap().resets_at = offset.map(|ms| s.now + ms);
        let before = quote(&s, Cli::Codex, SOL);
        assert_eq!((before.open, before.spare, before.factor), (true, 50, 1.0));

        let check_at = s.now + 60_000;
        s.operator(common::reset_command("codex", check_at + 7 * DAY / 2)).unwrap();
        s.now = check_at;
        let after = quote(&s, Cli::Codex, SOL);
        (after.open, after.spare, after.factor)
    });
    assert_eq!(quotes, [(true, 50, 1.0); 2]);
}

#[test]
fn untouched_stale_and_measured_zero_have_distinct_quotes() {
    let mut s = pass_sim();
    auto(&mut s);
    assert!(!quote(&s, Cli::Agy, OPUS).open);
    limit(&mut s, Cli::Agy, "3p", "week", Some(0), false, None);
    s.state.limits.values_mut().next().unwrap().resets_at = None;
    assert_eq!(quote(&s, Cli::Agy, OPUS).spare, 50);
    s.now += 600_001;
    assert!(!quote(&s, Cli::Agy, OPUS).open);
    limit(&mut s, Cli::Agy, "3p", "week", Some(55), false, None);
    let pair = quote(&s, Cli::Agy, OPUS);
    assert!(pair.open);
    assert_eq!(pair.spare, 0);
    limit(&mut s, Cli::Claude, "account", "week", Some(10), false, Some("live"));
    s.now += 7 * DAY / 4;
    assert_eq!(quote(&s, Cli::Claude, OPUS).spare, 60, "80% projected unused times 75% elapsed");
    s.now += 7 * DAY / 4;
    let expired = quote(&s, Cli::Claude, OPUS);
    assert!(expired.open);
    assert_eq!(expired.spare, 0);
    limit(&mut s, Cli::Claude, "account", "week", Some(0), false, Some("live"));
    assert!(quote(&s, Cli::Claude, OPUS).open);
    s.now += 30 * DAY;
    land(&mut s, PROJECT, 100);
    tick(&mut s);
    assert!(!running(&s), "an expired reading supplied spare for an automatic pass");
    limit(&mut s, Cli::Claude, "account", "week", Some(0), false, Some("live"));
    tick(&mut s);
    assert!(running(&s));
}

#[test]
fn claude_resets_reopen_fable_with_zero_spare() {
    let mut s = pass_sim();
    limit(&mut s, Cli::Claude, "account", "week", Some(20), false, Some("live"));
    limit(&mut s, Cli::Claude, "account", "seven_day_overage_included", Some(100), true, Some("live"));
    let fable = "claude-fable-5-2";
    let cap = s.state.limits.values_mut().find(|row| row.window == "seven_day_overage_included").unwrap();
    cap.resets_at = Some(s.now / 1000 + 60);
    assert!(!quote(&s, Cli::Claude, fable).open);

    s.now += 60_000;
    let reopened = quote(&s, Cli::Claude, fable);
    assert!(reopened.open);
    assert_eq!(reopened.spare, 0);

    limit(&mut s, Cli::Claude, "account", "week", Some(100), true, Some("live"));
    assert!(!quote(&s, Cli::Claude, fable).open);
    s.now = s.state.limits.values().find(|row| row.window == "week").and_then(Limit::reset_ms).unwrap();
    let reopened = quote(&s, Cli::Claude, fable);
    assert!(reopened.open);
    assert_eq!(reopened.spare, 0);
}

#[test]
fn auto_pass_bars_use_the_most_spare_open_pool() {
    let mut s = pass_sim();
    auto(&mut s);
    set_pass(&mut s, PROJECT, Read::Dream, json!({"mode":"auto"}));
    limit(&mut s, Cli::Codex, "account", "week", Some(10), false, None);
    limit(&mut s, Cli::Claude, "account", "week", Some(20), false, Some("live"));
    land(&mut s, PROJECT, 100);
    for read in [Read::Pulse, Read::Dream] {
        assert_eq!(pass_row(&s, PROJECT, read).auto.unwrap().target, Some(60));
    }
    limit(&mut s, Cli::Codex, "account", "5h", Some(89), false, None);
    assert_eq!(pass_row(&s, PROJECT, Read::Pulse).auto.unwrap().target, Some(70));
    tick(&mut s);
    let row = &s.journal.iter().find(|(_, kind, _, _)| kind == "card.start").unwrap().3;
    assert_eq!(row["bar"], 70);
    assert_eq!(row["pool"], "claude live");
    assert_eq!(row["spare"], 30);
}

#[test]
fn an_open_operator_model_does_not_set_the_auto_pass_bar() {
    let mut s = pass_sim();
    auto(&mut s);
    let astra = "gpt-6.2-astra";
    limit(&mut s, Cli::Codex, "account", "week", Some(0), false, None);
    for model in [SOL, "gpt-6.1-terra"] {
        limit(&mut s, Cli::Codex, model, "5h", Some(100), true, None);
    }
    limit(&mut s, Cli::Agy, "3p", "week", Some(20), false, None);
    let astra_pool = quote(&s, Cli::Codex, astra);
    assert!(astra_pool.open);
    assert!(astra_pool.spare > quote(&s, Cli::Agy, OPUS).spare);

    land(&mut s, PROJECT, 100);
    assert_eq!(pass_row(&s, PROJECT, Read::Pulse).auto.unwrap().target, Some(70));
    tick(&mut s);
    let row = &s.journal.iter().find(|(_, kind, _, _)| kind == "card.start").unwrap().3;
    assert_eq!(row["pool"], "agy 3p");
}

#[test]
fn auto_pass_starts_and_takes_turns_alongside_other_card_work() {
    let mut s = pass_sim();
    auto(&mut s);
    land(&mut s, PROJECT, 100);
    limit(&mut s, Cli::Codex, "account", "week", Some(10), false, None);
    limit(&mut s, Cli::Claude, "account", "week", Some(50), false, Some("live"));
    s.through_brief("web-1", "web");
    let real = "web-1/builder";
    let job = s.turn_started(real);
    assert_eq!(pass_row(&s, PROJECT, Read::Pulse).auto.unwrap().waiting.as_deref(), Some("ready"));
    tick(&mut s);
    assert!(running(&s));
    cloned(&mut s, CARD);
    let pass_due = |s: &Sim| due(&s.state, s.ctx()).contains(&FOREMAN.into());
    assert!(pass_due(&s));
    s.turn(FOREMAN, reply("working", "Reading"));
    s.operator(json!({"say": {"place": CARD, "text": "Continue."}})).unwrap();
    assert!(pass_due(&s));
    s.end_job(&job, reply("working", "Working"));
    let a = s.state.agents.get_mut(real).unwrap();
    a.ran.turns = 3;
    a.ran.tools = true;
    a.session_started = true;
    a.last_turn_ms = Some(s.now);
    s.operator(json!({"close":{"card":"web-1","why":"cancel"}})).unwrap();
    assert!(matches!(s.state.agents[real].owed, Some(Owed::Lesson)));
    assert!(pass_due(&s));
    s.through_brief("ex-1", "ex");
    assert!(pass_due(&s));
    let pass = s.state.agents.get_mut(FOREMAN).unwrap();
    pass.retiring = Some(Retiring { remove: true, asked: false, resumed: false });
    pass.owed = Some(Owed::Lesson);
    pass.last_turn_ms = Some(s.now);
    assert!(pass_due(&s));
    s.state.cards.get_mut(CARD).unwrap().lookback.as_mut().unwrap().trigger = Trigger::Scheduled;
    assert!(pass_due(&s));
}

fn check_memory_journal(s: &mut Sim) {
    act(s, write("merged", PROJECT));
    assert_eq!(s.state.memory_files["web/merged"].writer, FOREMAN);
    let file = s.state.memory_files["web/merged"].clone();
    act(s, json!({"memory.read":{"memory":PROJECT,"name":"merged"}}));
    assert_eq!(s.state.memory_files["web/merged"], file);
    act(s, delete("merged"));
    assert!(!s.state.memory_files.contains_key("web/merged"));
    let row = s.journal.iter().rev().find(|(_, k, _, _)| k == "memory.delete").unwrap();
    assert_eq!(row.2.as_deref(), Some(CARD));
    assert_eq!(row.3["before"]["text"], "Content");
    assert!(row.3["after"].is_null());
    let row = s.journal.iter().rev().find(|(_, k, _, _)| k == "memory.write").unwrap();
    assert!(row.3["before"].is_null());
    assert_eq!(row.3["after"]["text"], "Content");
}

#[test]
fn dream_changes_project_memory_and_leaves_concurrent_edits_for_the_next_pass() {
    let mut s = Sim::new();
    set_pass(&mut s, PROJECT, Read::Dream, json!({"mode":"scheduled","edits":2}));
    s.operator(write("rewritten", PROJECT)).unwrap();
    s.operator(write("removed", PROJECT)).unwrap();
    s.operator(json!({"lookback": {"project":PROJECT,"read":"dream"}})).unwrap();
    cloned(&mut s, CARD);
    let prompt = plan(&s.state, &FOREMAN.into(), s.ctx(), false).unwrap().prompt;
    assert!(prompt.contains("# The foreman\n") && prompt.contains("mork ctl memory.search"));
    assert!(!prompt.contains("## A card's life\n") && !prompt.contains("web/rewritten:"));
    check_memory_journal(&mut s);
    for memory in ["general", "ex"] {
        assert!(s.cmd(Sender::Agent(FOREMAN.into()), write("other", memory)).is_err());
    }
    let start = s.card(CARD).started_ms;
    s.now = start - 1000;
    s.operator(write("rewritten", PROJECT)).unwrap();
    assert_eq!(s.now, start);
    s.operator(delete("removed")).unwrap();
    for name in ["rewritten", "removed"] {
        assert!(s.cmd(Sender::Agent(FOREMAN.into()), write(name, PROJECT)).unwrap_err().message.contains("changed"));
    }
    let before = s.card(CARD).lookback.unwrap().at_start.unwrap();
    s.turn(FOREMAN, reply("report-ready", "Consolidated"));
    s.operator(json!({"done":{"card":CARD}})).unwrap();
    let base = &s.state.baselines[&(PROJECT.into(), Read::Dream)];
    assert_eq!(base.counts.memory_edits, before.memory_edits + 2);
    tick(&mut s);
    assert!(running(&s));
    cloned(&mut s, "lookback-web-2");
    s.cmd(Sender::Agent("lookback-web-2/foreman".into()), write("own", PROJECT)).unwrap();
    s.turn("lookback-web-2/foreman", reply("report-ready", "Done"));
    tick(&mut s);
    assert!(!running(&s));
}

#[test]
fn only_dream_foreman_can_fold_project_lessons() {
    let mut s = Sim::new();
    s.operator(json!({"lookback": {"project":PROJECT,"read":"dream"}})).unwrap();
    cloned(&mut s, CARD);
    let lesson = note(&mut s, PROJECT, "lesson");
    let feedback = note(&mut s, PROJECT, "feedback");
    let other = note(&mut s, "ex", "lesson");
    let remove = |p, ids: Vec<&str>| json!({"notes.delete":{"project":p,"ids":ids}});
    assert!(s.cmd(Sender::Agent(FOREMAN.into()), remove(PROJECT, vec![&lesson, &feedback])).is_err());
    assert!(s.cmd(Sender::Agent(FOREMAN.into()), remove("ex", vec![&other])).is_err());
    act(&mut s, remove(PROJECT, vec![&lesson]));
    let row = s.journal.iter().rev().find(|(_, k, _, _)| k == "notes.deleted").unwrap();
    assert_eq!(row.3["lessons"][&lesson], "a lesson");
    act(
        &mut s,
        json!({"spawn": {"card":CARD,"role":"researcher","task":"Verify project memory", "difficulty": "code=3.5"}}),
    );
    let researcher = Sender::Agent("lookback-web-1/researcher-1".into());
    s.operator(write("sample", PROJECT)).unwrap();
    assert!(s.cmd(researcher.clone(), write("other", PROJECT)).is_err());
    s.cmd(researcher, json!({"memory.read":{"memory":PROJECT,"name":"sample"}})).unwrap();
    assert_eq!(s.state.memory_files["web/sample"].reads, 0);
    s.operator(json!({"lookback": {"project":"ex","read":"pulse"}})).unwrap();
    cloned(&mut s, "lookback-ex-1");
    assert!(s.cmd(Sender::Agent("lookback-ex-1/foreman".into()), write("other", "ex")).is_err());
}

#[test]
fn manual_run_loaded_without_start_counts_uses_current_counts_on_done() {
    let mut s = Sim::new();
    s.operator(json!({"lookback": {"project":PROJECT}})).unwrap();
    s.state.cards.get_mut(CARD).unwrap().lookback.as_mut().unwrap().at_start = None;
    cloned(&mut s, CARD);
    s.operator(write("existing", PROJECT)).unwrap();
    let lesson = note(&mut s, PROJECT, "lesson");
    s.state.landings.insert(PROJECT.into(), 6);
    s.turn(FOREMAN, reply("report-ready", "Ready"));
    s.operator(json!({"done":{"card":CARD}})).unwrap();
    let counts = s.state.baselines[&(PROJECT.into(), Read::Pulse)].counts;
    assert_eq!((counts.landings, counts.memory_edits, counts.note), (6, 1, lesson.parse().unwrap()));
}

fn stance(s: &mut Sim, pool: &str, word: &str) {
    s.operator(json!({"stance":{"pool":pool,"stance":word}})).unwrap();
}

fn quote_of(s: &Sim) -> pools::Quote {
    quote(s, Cli::Codex, SOL)
}

#[test]
fn a_stance_reshapes_its_pools_quote() {
    let mut s = pass_sim();
    auto(&mut s);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let normal = quote_of(&s);
    assert_eq!((normal.open, normal.spare, normal.stance), (true, 30, None));
    for (word, spare, open) in [("save", 0, true), ("burn", 100, true), ("skip", 30, false)] {
        stance(&mut s, "codex", word);
        let q = quote_of(&s);
        assert_eq!((q.open, q.spare), (open, spare), "{word}");
        assert_eq!(serde_json::to_value(q.stance).unwrap(), json!(word));
    }
    stance(&mut s, "codex", "normal");
    assert_eq!(quote_of(&s).spare, 30);
}

#[test]
fn five_hour_headroom_caps_spare_after_live_reservations_in_normal_and_burn() {
    let mut s = pass_sim();
    s.config.pools.get_mut("codex").unwrap().five_hour_points_per_dollar = Some(0.5);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let quote = |s: &Sim, dollars| {
        let held = pools::Reservations([(FOREMAN.to_owned(), (Cli::Codex, None, SOL.to_owned(), dollars))].into());
        pools::quote(&s.state, s.ctx(), None, Cli::Codex, SOL, &held, None)
    };
    assert_eq!(quote(&s, 0.0).spare, 30);
    limit(&mut s, Cli::Codex, "account", "5h", Some(66), false, None);
    for word in ["normal", "burn"] {
        stance(&mut s, "codex", word);
        assert_eq!(quote(&s, 0.0).spare, 25);
        assert_eq!(quote(&s, 22.0).spare, 12);
        let reserved = quote(&s, 45.0);
        assert_eq!((reserved.spare, reserved.open), (0, true));
    }
    assert_eq!(quote(&s, 45.0).factor, mork_types::config::bench::BURN_FACTOR);

    limit(&mut s, Cli::Codex, "account", "5h", None, false, None);
    assert_eq!(quote(&s, 0.0).spare, 100);
    assert_eq!(quote(&s, 22.0).spare, 87);
}

fn pinned_pass() -> Sim {
    let mut s = pass_sim();
    s.scores = common::scores_with(&[
        json!({"seat":"builder.reasoning", "cli":"claude", "model":OPUS, "effort":"xhigh", "elo":500, "price":1}),
        json!({"seat":"researcher.code", "cli":"claude", "model":OPUS, "effort":"xhigh", "elo":500, "price":1}),
    ]);
    auto(&mut s);
    stance(&mut s, "claude live", "burn");
    limit(&mut s, Cli::Claude, "account", "week", Some(20), false, Some("live"));
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    land(&mut s, PROJECT, 100);
    tick(&mut s);
    cloned(&mut s, CARD);
    s
}

fn spawn_researcher() -> Value {
    json!({"spawn": {"card": CARD, "role": "researcher", "task": "Check the pass inputs", "difficulty": "code=2.0"}})
}

#[test]
fn auto_lookback_seats_wait_on_their_triggering_pool_through_a_five_hour_closure() {
    let mut s = pinned_pass();
    let saved = serde_json::to_value(s.card(CARD)).unwrap();
    assert_eq!(saved["lookback"]["pool"], "claude live");
    let restored: mork_types::card::Card = serde_json::from_value(saved).unwrap();
    assert_eq!(restored.lookback.as_ref().unwrap().pool.as_deref(), Some("claude live"));
    s.state.cards.insert(restored.id.clone(), restored);

    s.turn_sending(FOREMAN, &[spawn_researcher()], reply("working", "Research requested"));
    let first = "lookback-web-1/researcher-1";
    let second = "lookback-web-1/researcher-2";
    assert_eq!(s.state.agents[FOREMAN].choice.as_ref().unwrap().account.as_deref(), Some("live"));
    assert_eq!(s.state.agents[first].pending.as_ref().unwrap().account.as_deref(), Some("live"));
    assert!(s.owed(first));

    stance(&mut s, "claude live", "normal");
    limit(&mut s, Cli::Claude, "account", "5h", Some(95), false, Some("live"));
    s.operator(json!({"say": {"place": CARD, "to": "foreman", "kind": "request", "text": "Continue checking"}}))
        .unwrap();
    act(&mut s, spawn_researcher());
    tick(&mut s);
    let child = &s.state.agents[second];
    assert!(child.choice.is_none() && child.pending.is_none());
    assert!(quote_of(&s).open);
    for key in [FOREMAN, first, second] {
        assert!(s.state.agents[key].owed.is_some());
        assert!(!s.owed(key), "{key} can run while its pinned pool is closed");
    }

    s.now += 3 * 3_600_000;
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    tick(&mut s);
    for key in [FOREMAN, first, second] {
        s.turn_started(key);
        assert_eq!(s.state.agents[key].choice.as_ref().unwrap().account.as_deref(), Some("live"));
    }
}

#[test]
fn spawning_on_a_closed_pinned_pool_still_requires_a_priced_scored_pair() {
    let mut s = pinned_pass();
    limit(&mut s, Cli::Claude, "account", "5h", Some(95), false, Some("live"));
    let spawn = spawn_researcher();
    let foreman = Sender::Agent(FOREMAN.into());
    let scores = std::mem::replace(&mut s.scores, common::scores());
    assert!(s.cmd(foreman.clone(), spawn.clone()).unwrap_err().message.contains("no model and effort has a score"));
    s.scores = scores;
    s.config.pools.get_mut("live").unwrap().monthly = None;
    assert!(s.cmd(foreman, spawn).unwrap_err().message.contains("no monthly price for claude live"));
    assert!(!s.state.agents.contains_key("lookback-web-1/researcher-1"));
}

#[test]
fn burn_opens_a_pool_with_no_reading_and_save_does_not() {
    let mut s = pass_sim();
    auto(&mut s);
    assert!(!quote(&s, Cli::Agy, OPUS).open);
    stance(&mut s, "agy 3p", "save");
    assert!(!quote(&s, Cli::Agy, OPUS).open, "save is no reading");
    stance(&mut s, "agy 3p", "burn");
    let q = quote(&s, Cli::Agy, OPUS);
    assert_eq!((q.open, q.spare), (true, 100));
}

#[test]
fn burn_keeps_reached_windows_the_five_hour_ceiling_and_a_missing_claude_account_closed() {
    let mut s = pass_sim();
    auto(&mut s);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    stance(&mut s, "codex", "burn");
    for (short, reached, open) in [(Some(88), false, true), (Some(89), false, false), (Some(10), true, false)] {
        limit(&mut s, Cli::Codex, "account", "5h", short, reached, None);
        assert_eq!(quote_of(&s).open, open, "5h {short:?} reached {reached}");
    }
    limit(&mut s, Cli::Codex, "account", "5h", Some(10), false, None);
    assert!(quote_of(&s).open);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), true, None);
    assert!(!quote_of(&s).open, "a reached week stays closed");

    let mut s = pass_sim();
    auto(&mut s);
    s.claude_accounts.clear();
    stance(&mut s, "claude live", "burn");
    assert!(!quote(&s, Cli::Claude, OPUS).open, "no signed-in account, no pool");
}

#[test]
fn an_expired_stance_counts_as_normal_and_a_claude_stance_stays_with_its_account() {
    let mut s = pass_sim();
    auto(&mut s);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let held = Held { pool: "codex".into(), stance: Stance::Burn, until_ms: Some(s.now + 1000) };
    s.state.stances.insert("codex".into(), held);
    assert_eq!(quote_of(&s).spare, 100);
    s.now += 1000;
    let q = quote_of(&s);
    assert_eq!((q.stance, q.spare), (None, 30));

    let mut s = pass_sim();
    auto(&mut s);
    s.add_claude_pool("other", Some(200), None);
    limit(&mut s, Cli::Claude, "account", "week", Some(20), false, Some("live"));
    limit(&mut s, Cli::Claude, "account", "week", Some(20), false, Some("other"));
    stance(&mut s, "claude live", "skip");
    assert!(!quote_account(&s, Some("live"), Cli::Claude, OPUS).open);
    let q = quote_account(&s, Some("other"), Cli::Claude, OPUS);
    assert!(q.open && q.stance.is_none(), "another account inherited the stance");
}

#[test]
fn a_stance_decides_whether_an_auto_pass_starts_on_its_pool() {
    let mut s = pass_sim();
    auto(&mut s);
    land(&mut s, PROJECT, 1);
    limit(&mut s, Cli::Codex, "account", "week", Some(49), false, None);
    tick(&mut s);
    assert!(!running(&s), "activity below the bar");
    stance(&mut s, "codex", "burn");
    s.now += 30 * DAY;
    tick(&mut s);
    assert!(!running(&s), "one landing falls short even on burn after a long quiet period");
    land(&mut s, PROJECT, 19);
    let progress = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!((progress.score, progress.target), (48, Some(50)));
    tick(&mut s);
    assert!(!running(&s));
    land(&mut s, PROJECT, 20);
    let at_floor = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!((at_floor.score, at_floor.target, at_floor.target_met), (50, Some(50), true));
    tick(&mut s);
    assert!(running(&s), "twenty landings reach the minimum on burn");
    let start = &s.journal.iter().find(|(_, kind, _, _)| kind == "card.start").unwrap().3;
    assert_eq!((start["bar"].as_i64(), start["spare"].as_i64()), (Some(50), Some(100)));

    for word in ["save", "skip"] {
        let mut s = pass_sim();
        auto(&mut s);
        land(&mut s, PROJECT, 100);
        limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
        stance(&mut s, "codex", word);
        tick(&mut s);
        assert!(!running(&s), "{word} left a pass on its pool");
        stance(&mut s, "codex", "normal");
        tick(&mut s);
        assert!(running(&s));
    }
}

#[test]
fn a_seat_is_buzzed_off_the_stance_command_and_the_buzz_is_journaled() {
    let mut s = pass_sim();
    let set = json!({"stance":{"pool":"codex","stance":"burn"}});
    let refused = s.cmd(Sender::Agent(FOREMAN.into()), set).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Buzz);
    assert!(s.state.stances.is_empty());
    let buzz = s.journal.iter().find(|(_, kind, _, _)| kind == "buzz").unwrap();
    assert_eq!(buzz.3["command"], "stance");
}

#[test]
fn the_stance_command_is_the_operators_or_an_orchestrators_and_ends_at_the_weekly_reset() {
    let mut s = pass_sim();
    auto(&mut s);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    // The five-hour window resets sooner, so ending at it instead of the week shows.
    limit(&mut s, Cli::Codex, "account", "5h", Some(10), false, None);
    assert!(s.operator(json!({"stance":{"pool":"codex","stance":"faster"}})).is_err());

    let reset = s.state.limits.values().find(|l| l.window == "week").and_then(Limit::reset_ms).unwrap();
    let until = json!({"stance":{"pool":"codex","stance":"save","until-reset":true}});
    let answer = s.cmd(Sender::Orchestrator(PROJECT.into()), until).unwrap();
    assert_eq!(answer["stance"]["until_ms"], reset);
    assert_eq!(s.state.stances["codex"], Held { pool: "codex".into(), stance: Stance::Save, until_ms: Some(reset) });
    let row = s.journal.iter().rev().find(|(_, kind, _, _)| kind == "stance").unwrap();
    assert_eq!((row.3["pool"].as_str(), row.3["stance"].as_str()), (Some("codex"), Some("save")));
    assert_eq!(row.3["from"], json!({"orchestrator": PROJECT}));

    let none = s.operator(json!({"stance":{"pool":"agy 3p","stance":"burn","until-reset":true}}));
    assert!(none.unwrap_err().message.contains("no weekly reset"));
    assert!(!s.state.stances.contains_key("agy 3p"));
    stance(&mut s, "codex", "burn");
    assert_eq!(s.state.stances["codex"].until_ms, None, "without the flag a stance holds until changed");
    stance(&mut s, "codex", "normal");
    assert!(s.state.stances.is_empty(), "normal clears the held stance");
}

#[test]
fn normal_clears_a_stance_with_or_without_a_weekly_reset_to_end_at() {
    let mut s = pass_sim();
    auto(&mut s);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    stance(&mut s, "codex", "burn");
    for pool in ["codex", "agy 3p"] {
        let clear = json!({"stance":{"pool":pool,"stance":"normal","until-reset":true}});
        assert_eq!(s.operator(clear).unwrap()["stance"]["until_ms"], Value::Null, "{pool}");
    }
    assert!(s.state.stances.is_empty());
    let row = s.journal.iter().rev().find(|(_, kind, _, _)| kind == "stance").unwrap();
    assert_eq!(row.3["until_ms"], Value::Null);
}

fn pass_row(s: &Sim, project: &str, read: Read) -> mork_types::lookback::ReadView {
    let sc = mork_core::views::screen::screen(&s.state, &mork_core::views::outside::Outside::default(), s.ctx());
    sc.projects
        .into_iter()
        .find(|p| p.project.as_str() == project)
        .unwrap()
        .rows
        .into_iter()
        .find(|r| r.read == read)
        .unwrap()
}

#[test]
fn screen_projects_reports_auto_progress_and_waiting_reasons() {
    let mut s = pass_sim();
    set_pass(&mut s, PROJECT, Read::DeepSweep, json!({"mode":"scheduled","days":30}));
    auto(&mut s);
    assert!(pass_row(&s, PROJECT, Read::DeepSweep).auto.is_none());
    assert!(pass_row(&s, PROJECT, Read::Dream).auto.is_none());

    // A signed-in Claude pool with no reading yet opens with no spare quota.
    let no_spare = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!((no_spare.target, no_spare.waiting.as_deref()), (Some(100), Some("below target")));
    s.claude_accounts.clear();
    let no_quota = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!((no_quota.target, no_quota.waiting.as_deref()), (None, Some("no spare quota")));
    assert!(!no_quota.target_met);

    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let below = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!((below.score, below.target), (0, Some(70)));
    assert_eq!(below.waiting.as_deref(), Some("below target"));

    s.now += 30 * DAY;
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let activity = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!(activity, below);

    land(&mut s, PROJECT, 80);
    limit(&mut s, Cli::Codex, "account", "week", Some(30), false, None);
    let at_quota_target = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!((at_quota_target.score, at_quota_target.target, at_quota_target.target_met), (80, Some(80), false));
    assert_eq!(at_quota_target.waiting.as_deref(), Some("below target"));

    land(&mut s, PROJECT, 100);
    limit(&mut s, Cli::Claude, "account", "week", Some(50), false, Some("live"));
    s.through_brief("web-1", "web");
    let pulse = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert!(pulse.score > 80 && pulse.target_met);
    assert_eq!(pulse.waiting.as_deref(), Some("scheduled pass due"));
}

#[test]
fn screen_projects_reports_cross_pass_and_running_states() {
    let mut s = pass_sim();
    set_pass(&mut s, PROJECT, Read::Pulse, json!({"mode":"auto"}));
    set_pass(&mut s, PROJECT, Read::Dream, json!({"mode":"auto"}));
    set_pass(&mut s, "ex", Read::Pulse, json!({"mode":"auto"}));
    tick(&mut s);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    land(&mut s, PROJECT, 100);
    land(&mut s, "ex", 100);
    // Equal positive margins on both Pulse passes leave neither behind a strictly higher-scoring pass.
    assert_eq!(pass_row(&s, PROJECT, Read::Pulse).auto.unwrap().waiting.as_deref(), Some("ready"));
    assert_eq!(pass_row(&s, "ex", Read::Pulse).auto.unwrap().waiting.as_deref(), Some("ready"));

    for n in 0..10 {
        note(&mut s, PROJECT, "lesson");
        s.operator(write(&format!("n-{n}"), PROJECT)).unwrap();
    }
    // Both Pulse and Dream on `web` exceed 70; Dream has higher margin so both Pulse rows sit behind it.
    assert_eq!(pass_row(&s, PROJECT, Read::Dream).auto.unwrap().waiting.as_deref(), Some("ready"));
    assert_eq!(pass_row(&s, PROJECT, Read::Pulse).auto.unwrap().waiting.as_deref(), Some("behind higher-scoring pass"));
    assert_eq!(pass_row(&s, "ex", Read::Pulse).auto.unwrap().waiting.as_deref(), Some("behind higher-scoring pass"));

    // Once Dream starts, Dream omits `auto`, Pulse waits for Dream, and `ex` sees another auto pass running.
    tick(&mut s);
    let dream = pass_row(&s, PROJECT, Read::Dream);
    assert!(dream.running.is_some() && dream.auto.is_none());
    assert_eq!(pass_row(&s, PROJECT, Read::Pulse).auto.unwrap().waiting.as_deref(), Some("waiting for Dream"));
    assert_eq!(pass_row(&s, "ex", Read::Pulse).auto.unwrap().waiting.as_deref(), Some("another auto pass running"));
}

#[test]
fn stalled_card_wakes_on_the_same_tick_as_an_auto_pass_starts() {
    let mut s = pass_sim();
    auto(&mut s);
    land(&mut s, PROJECT, 100);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    limit(&mut s, Cli::Claude, "account", "week", Some(50), false, Some("live"));
    s.through_brief("web-1", "web");
    s.turn("web-1/builder", reply("working", "Working"));
    let clean = json!({"branch": "web-1", "head": null, "clean": true, "dirty": [], "bundle": false});
    for id in s.open_jobs(|p| matches!(p, Purpose::Bundle { card: c, .. } if c.as_str() == "web-1")) {
        s.end_job(&id, clean.clone());
    }
    assert!(s.state.agents["web-1/builder"].owed.is_none());
    let without_nudge = decide(&s.state, &Event::Tick, Ctx { skip_stall_nudges: true, now: s.now + 1000, ..s.ctx() });
    let mut fixture_state = s.state.clone();
    fixture_state.commit(&without_nudge.changes);
    assert!(fixture_state.agents["web-1/builder"].owed.is_none());
    assert!(live(&fixture_state, &PROJECT.into()).is_some());

    tick(&mut s);
    assert!(s.state.agents["web-1/builder"].owed.is_some());
    assert!(running(&s));
}

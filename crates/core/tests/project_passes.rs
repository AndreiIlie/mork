// why: an invalid fixture or refused setup command fails the test.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Sim, reply};
use mork_core::agents::pools::{self, Offer};
use mork_core::agents::turns::due;
use mork_core::decide::Event;
use mork_core::lifecycle::lookback::live;
use mork_types::AskId;
use mork_types::ask::AskKind;
use mork_types::card::Stage;
use mork_types::config::{Cli, Effort, OPUS, SOL};
use mork_types::lookback::{Cursor, PassConfig, Read, Trigger};
use mork_types::protocol::ErrorCode;
use mork_types::routing::{Arm, Estimate, Levels, Metric, Statistics};
use mork_types::state::{Owed, Retiring, Sender};
use mork_types::usage::{Account, Held, Limit, Stance};
use mork_types::work::Purpose;
use serde_json::{Value, json};

const PROJECT: &str = "web";
const CARD: &str = "lookback-web-1";
const FOREMAN: &str = "lookback-web-1/foreman";
const DAY: i64 = 86_400_000;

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
            let mut s = Sim::new();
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
    let mut s = Sim::new();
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

fn picks(s: &mut Sim, entries: &[(Cli, &str, &[&str])]) {
    let pass: Vec<_> = entries
        .iter()
        .map(|(cli, model, efforts)| json!({"cli":cli, "model":model,"label":model,"efforts":efforts}))
        .collect();
    s.config.picks = Some(serde_json::from_value(json!({"pass":pass})).unwrap());
}

fn auto(s: &mut Sim, cli: Cli, model: &str) {
    picks(s, &[(cli, model, &["high"])]);
    s.claude_account = Some("live");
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
    let mut s = Sim::new();
    if trigger == Trigger::Scheduled {
        set_pass(&mut s, PROJECT, Read::Pulse, json!({"mode":"scheduled", "landings":1}));
        tick(&mut s);
    } else {
        auto(&mut s, Cli::Codex, SOL);
        limit(&mut s, Cli::Codex, "account", "week", Some(0), false, None);
    }
    land(&mut s, PROJECT, 100);
    tick(&mut s);
    cloned(&mut s, CARD);
    assert_eq!(s.card(CARD).lookback.unwrap().trigger, trigger);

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
        let (mut s, _) = pass_with_report_question(trigger);
        s.operator(json!({"say": {"place": CARD, "text": "1", "choice": 1}})).unwrap();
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
    assert_eq!(data["model"], SOL);
    assert_eq!(data["effort"], "high");
    let route = s.journal.iter().find(|(_, kind, _, _)| kind == "route").unwrap();
    let candidate = &route.3["candidates"][0];
    assert_eq!(data["pair_score"], candidate["score"]);
    assert!(candidate["quality"].as_f64().unwrap() > 0.0);
}

#[test]
fn auto_checks_activity_the_bar_and_each_applicable_window() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    s.config
        .seats
        .insert("foreman".into(), serde_json::from_value(json!({"report":{"cli":"claude","model":OPUS}})).unwrap());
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
    let chosen = s.state.agents[FOREMAN].choice.as_ref().unwrap();
    assert_eq!((chosen.cli, chosen.model.as_str(), chosen.effort), (Cli::Codex, SOL, Effort::High));
    tick(&mut s);
    assert!(live(&s.state, &"ex".into()).is_none());
}

#[test]
fn dream_beats_an_eligible_pulse_on_new_project_edits_and_lessons() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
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
    let mut s = Sim::new();
    picks(&mut s, &[(Cli::Codex, SOL, &["high"])]);
    set_pass(&mut s, PROJECT, Read::Dream, json!({"mode":"auto"}));
    stance(&mut s, "codex", "burn");
    tick(&mut s);
    s.operator(write("first", PROJECT)).unwrap();
    s.now += 30 * DAY;
    let before = pass_row(&s, PROJECT, Read::Dream).auto.unwrap();
    assert_eq!((before.score, before.target, before.active), (4, Some(5), false));
    tick(&mut s);
    assert!(!running(&s));
    s.operator(write("second", PROJECT)).unwrap();
    tick(&mut s);
    assert_eq!(s.card(CARD).lookback.unwrap().read, Read::Dream);
}

fn complete_manual_pass(s: &mut Sim, read: &str) {
    let started = s.operator(json!({"lookback":{"project":PROJECT, "read":read}})).unwrap();
    let card = started["lookback"]["card"].as_str().unwrap();
    cloned(s, card);
    s.turn(&format!("{card}/foreman"), reply("report-ready", "Ready"));
    s.operator(json!({"done":{"card":card}})).unwrap();
}

#[test]
fn deep_sweep_waits_for_six_completed_pulses_cooldown_and_quota() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    set_pass(&mut s, PROJECT, Read::DeepSweep, json!({"mode":"auto"}));
    complete_manual_pass(&mut s, "deep-sweep");
    for _ in 0..5 {
        complete_manual_pass(&mut s, "pulse");
    }
    stance(&mut s, "codex", "burn");
    let waiting = pass_row(&s, PROJECT, Read::DeepSweep).auto.unwrap();
    assert_eq!((waiting.score, waiting.target), (5, Some(6)));
    assert_eq!(waiting.waiting.as_deref(), Some("waiting for completed Pulses"));
    tick(&mut s);
    assert!(!running(&s));

    complete_manual_pass(&mut s, "pulse");
    let ready_at = s.state.lookbacks[PROJECT][&Read::DeepSweep].ended_ms + 7 * DAY;
    s.now = ready_at - 1_001;
    tick(&mut s);
    assert!(!running(&s));
    let cooling = pass_row(&s, PROJECT, Read::DeepSweep).auto.unwrap();
    assert_eq!((cooling.score, cooling.target, cooling.active), (6, Some(6), false));

    s.now += 1;
    assert_eq!(pass_row(&s, PROJECT, Read::DeepSweep).auto.unwrap().waiting.as_deref(), Some("ready"));
    stance(&mut s, "codex", "normal");
    tick(&mut s);
    assert!(!running(&s));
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
fn quota_uses_the_signed_in_account_and_the_launching_models_pool() {
    for (cli, good, bad) in [(Cli::Claude, "account", "account"), (Cli::Agy, "3p", "account")] {
        let mut s = Sim::new();
        auto(&mut s, cli, OPUS);
        land(&mut s, PROJECT, 100);
        limit(&mut s, cli, bad, "week", Some(5), false, (cli == Cli::Claude).then_some("old"));
        tick(&mut s);
        assert!(!running(&s), "another account or pool supplied headroom");
        limit(&mut s, cli, good, "week", Some(80), false, (cli == Cli::Claude).then_some("live"));
        tick(&mut s);
        assert!(!running(&s));
        limit(&mut s, cli, good, "week", Some(10), false, (cli == Cli::Claude).then_some("live"));
        tick(&mut s);
        assert!(running(&s));
    }
}

fn offers(s: &Sim) -> Vec<Offer> {
    pools::offers(
        &s.state.limits,
        s.now,
        s.claude_account,
        &s.state.stances,
        &s.config.seat("researcher").unwrap(),
        &s.config.picks.as_ref().unwrap().pass,
        &Default::default(),
    )
}

#[test]
fn untouched_stale_and_measured_zero_have_distinct_offers() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Agy, OPUS);
    assert!(!offers(&s)[0].quote.open);
    limit(&mut s, Cli::Agy, "3p", "week", Some(0), false, None);
    s.state.limits.values_mut().next().unwrap().resets_at = None;
    assert_eq!(offers(&s)[0].quote.spare, 50);
    s.now += 600_001;
    assert!(!offers(&s)[0].quote.open);
    limit(&mut s, Cli::Agy, "3p", "week", Some(55), false, None);
    let pair = &offers(&s)[0];
    assert!(pair.quote.open);
    assert_eq!(pair.quote.spare, 0);
    picks(&mut s, &[(Cli::Claude, OPUS, &["high"])]);
    limit(&mut s, Cli::Claude, "account", "week", Some(10), false, Some("live"));
    s.now += 7 * DAY / 4;
    assert_eq!(offers(&s)[0].quote.spare, 60, "80% projected unused times 75% elapsed");
    s.now += 7 * DAY / 4;
    let expired = offers(&s)[0].quote;
    assert!(expired.open);
    assert_eq!(expired.spare, 0);
    limit(&mut s, Cli::Claude, "account", "week", Some(0), false, Some("live"));
    assert!(offers(&s)[0].quote.open);
    s.now += 30 * DAY;
    land(&mut s, PROJECT, 100);
    tick(&mut s);
    assert!(!running(&s), "an expired reading supplied spare for an automatic pass");
    limit(&mut s, Cli::Claude, "account", "week", Some(0), false, Some("live"));
    tick(&mut s);
    assert!(running(&s));
}

#[test]
fn auto_pass_bars_match_their_launch_pools() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    picks(&mut s, &[(Cli::Codex, SOL, &["medium"]), (Cli::Claude, OPUS, &["medium"])]);
    set_pass(&mut s, PROJECT, Read::Dream, json!({"mode":"auto"}));
    let mut stats = Statistics::default();
    let catch = stats.outcomes.entry(("reviewer".into(), Metric::Catch)).or_default();
    for (cli, model, sum) in [(Cli::Codex, SOL, 10.0), (Cli::Claude, OPUS, 90.0)] {
        let arm = Arm { cli, model: model.into(), effort: Effort::Medium };
        catch.insert(arm, Levels { global: Estimate { sum, weight: 100.0 }, ..Levels::default() });
    }
    s.routing = Some(stats);
    tick(&mut s);
    limit(&mut s, Cli::Codex, "account", "week", Some(10), false, None);
    limit(&mut s, Cli::Claude, "account", "week", Some(20), false, Some("live"));
    land(&mut s, PROJECT, 100);
    let projects = s.operator(json!({"projects":{}})).unwrap();
    let project = projects["projects"]["projects"].as_array().unwrap().iter().find(|p| p["name"] == PROJECT).unwrap();
    let pulse_bar = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap().target;
    let dream_bar = pass_row(&s, PROJECT, Read::Dream).auto.unwrap().target;
    assert_eq!((pulse_bar, dream_bar), (Some(70), Some(60)));
    assert_eq!(project["passes"][0]["bar"], json!(pulse_bar));
    assert_eq!(project["passes"][2]["bar"], json!(dream_bar));

    tick(&mut s);
    s.operator(json!({"close":{"card":CARD,"why":"finish the Pulse fixture"}})).unwrap();
    for _ in 0..10 {
        note(&mut s, PROJECT, "lesson");
    }
    tick(&mut s);
    for (card, model, hardness, bar) in [(CARD, OPUS, 0.8, pulse_bar), ("lookback-web-2", SOL, 0.5, dream_bar)] {
        let row = |kind| &s.journal.iter().find(|(_, k, c, _)| k == kind && c.as_deref() == Some(card)).unwrap().3;
        assert_eq!(row("card.start")["bar"], json!(bar));
        assert_eq!(row("card.start")["model"], model);
        assert_eq!(row("route")["pick"]["model"], model);
        assert_eq!(row("route")["pick"]["effort"], row("card.start")["effort"]);
        assert_eq!(row("route")["hardness"], hardness);
    }
}

#[test]
fn an_auto_pass_waits_while_no_pair_meets_the_benchmark_floor() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    // Terra medium's index is 38.11, under the report foreman's floor of 40.
    picks(&mut s, &[(Cli::Codex, "gpt-6.1-terra", &["medium"])]);
    land(&mut s, PROJECT, 100);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    tick(&mut s);
    assert!(!running(&s), "a pass started on a pair under the floor");
    picks(&mut s, &[(Cli::Codex, "gpt-6.1-terra", &["medium", "high"])]);
    tick(&mut s);
    assert!(running(&s));
    let start = &s.journal.iter().find(|(_, kind, _, _)| kind == "card.start").unwrap().3;
    assert_eq!(start["effort"], "high");
}

#[test]
fn auto_researcher_uses_the_current_offer_outside_child_picks() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    land(&mut s, PROJECT, 100);
    limit(&mut s, Cli::Codex, "account", "week", Some(0), false, None);
    tick(&mut s);
    cloned(&mut s, CARD);
    let (_, prompt) = s.turn_started_with_argv(FOREMAN, &["x"]);
    assert!(prompt.contains("from picks.pass"));
    picks(&mut s, &[(Cli::Agy, OPUS, &["medium"])]);
    let spawn = json!({"spawn":{"card":CARD,"role":"researcher","task":"Read the code","axes":"rust=0.8,docs=0.3"}});
    let sender = Sender::Agent(FOREMAN.into());
    assert!(s.cmd(sender.clone(), spawn.clone()).unwrap_err().message.contains("no pair is eligible"));
    limit(&mut s, Cli::Agy, "3p", "week", Some(60), false, None);
    // Opus medium's index is 48.26: boosted hardness 1.0 needs 50, boosted 0.9 needs 48.
    let mut hardest = spawn.clone();
    hardest["spawn"]["axes"] = json!("rust=0.9");
    assert!(s.cmd(sender.clone(), hardest).unwrap_err().message.contains("no pair is eligible"));
    let mut named = spawn.clone();
    named["spawn"]["model"] = json!(OPUS);
    assert!(s.cmd(sender, named).unwrap_err().message.contains("engine chooses"));
    let child = act(&mut s, spawn)["spawn"]["agent"].as_str().unwrap().to_owned();
    assert!(child.ends_with("/researcher-1"));
    let (_, _, _, route) = s.journal.iter().find(|(_, kind, _, row)| kind == "route" && row["agent"] == child).unwrap();
    assert_eq!(route["axes"], json!({"rust":0.8,"docs":0.3}));
    assert_eq!(route["hardness"], 0.9);
    s.turn_started(&child);
    let chosen = s.state.agents[child.as_str()].choice.as_ref().unwrap();
    assert_eq!(
        (chosen.cli, chosen.model.as_str(), chosen.effort, chosen.by.as_str()),
        (Cli::Agy, OPUS, Effort::Medium, "router")
    );
}

#[test]
fn auto_pass_researchers_route_at_their_boosted_spawn_axes() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    land(&mut s, PROJECT, 100);
    limit(&mut s, Cli::Codex, "account", "week", Some(10), false, None);
    tick(&mut s);
    cloned(&mut s, CARD);
    picks(&mut s, &[(Cli::Codex, SOL, &["medium", "max"])]);
    let mut stats = Statistics::default();
    stats.usual.insert("researcher".into(), Estimate { sum: 10.0, weight: 1.0 });
    s.routing = Some(stats);

    for (axes, hardness, effort) in [("docs=0.1", 0.2, Effort::Medium), ("rust=0.95", 1.0, Effort::Max)] {
        let spawn = act(&mut s, json!({"spawn":{"card":CARD,"role":"researcher","task":"Read the code","axes":axes}}));
        let child = spawn["spawn"]["agent"].as_str().unwrap();
        let (_, _, _, route) = s.journal.iter().find(|(_, k, _, d)| k == "route" && d["agent"] == child).unwrap();
        assert_eq!(route["hardness"], hardness);
        assert_eq!(route["pick"]["effort"], json!(effort));
        assert_eq!(s.state.agents[child].choice.as_ref().unwrap().effort, effort);
    }
}

#[test]
fn auto_waits_for_real_turns_and_their_owed_closing_turn_through_teardown() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    land(&mut s, PROJECT, 100);
    limit(&mut s, Cli::Codex, "account", "week", Some(10), false, None);
    s.through_brief("web-1", "web");
    let real = "web-1/foreman";
    tick(&mut s);
    assert!(!running(&s));
    let job = s.turn_started(real);
    tick(&mut s);
    assert!(!running(&s));
    s.end_job(&job, reply("working", "Working"));
    let a = s.state.agents.get_mut(real).unwrap();
    a.ran.turns = 3;
    a.ran.tools = true;
    a.session_started = true;
    a.last_turn_ms = Some(s.now);
    s.operator(json!({"close":{"card":"web-1","why":"cancel"}})).unwrap();
    assert!(matches!(s.state.agents[real].owed, Some(Owed::Lesson)));
    tick(&mut s);
    assert!(!running(&s));
    let a = s.state.agents.get_mut(real).unwrap();
    a.retiring = None;
    a.owed = Some(Owed::Wake);
    tick(&mut s);
    assert!(running(&s));
    cloned(&mut s, CARD);
    let pass_due = |s: &Sim| due(&s.state, &s.config, s.now).contains(&FOREMAN.into());
    assert!(pass_due(&s));
    s.through_brief("ex-1", "ex");
    assert!(!pass_due(&s));
    let pass = s.state.agents.get_mut(FOREMAN).unwrap();
    pass.retiring = Some(Retiring { remove: true, asked: false, resumed: false, live: true });
    pass.owed = Some(Owed::Lesson);
    pass.last_turn_ms = Some(s.now);
    assert!(!pass_due(&s));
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
    s.operator(json!({"lookback":{"project":PROJECT,"read":"dream"}})).unwrap();
    cloned(&mut s, CARD);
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
    s.operator(json!({"lookback":{"project":PROJECT,"read":"dream"}})).unwrap();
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
    s.config.picks = Some(
        serde_json::from_value(
            json!({"researcher":[{"cli":"codex","model":"gpt-6.2-sol","label":"Sol","efforts":["high"]}]}),
        )
        .unwrap(),
    );
    act(
        &mut s,
        json!({"spawn":{"card":CARD,"role":"researcher","task":"Verify project memory","model":"gpt-6.2-sol","effort":"high"}}),
    );
    let researcher = Sender::Agent("lookback-web-1/researcher-1".into());
    s.operator(write("sample", PROJECT)).unwrap();
    assert!(s.cmd(researcher.clone(), write("other", PROJECT)).is_err());
    s.cmd(researcher, json!({"memory.read":{"memory":PROJECT,"name":"sample"}})).unwrap();
    assert_eq!(s.state.memory_files["web/sample"].reads, 0);
    s.operator(json!({"lookback":{"project":"ex","read":"pulse"}})).unwrap();
    cloned(&mut s, "lookback-ex-1");
    assert!(s.cmd(Sender::Agent("lookback-ex-1/foreman".into()), write("other", "ex")).is_err());
}

#[test]
fn manual_run_loaded_without_start_counts_uses_current_counts_on_done() {
    let mut s = Sim::new();
    s.operator(json!({"lookback":{"project":PROJECT}})).unwrap();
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
    offers(s).remove(0).quote
}

#[test]
fn a_stance_reshapes_its_pools_quote_and_leaves_an_ahead_of_pace_price() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let normal = quote_of(&s);
    assert_eq!((normal.open, normal.spare, normal.stance), (true, 30, None));
    for (word, spare, open) in [("save", 0, true), ("burn", 100, true), ("skip", 30, false)] {
        stance(&mut s, "codex", word);
        let q = quote_of(&s);
        assert_eq!((q.open, q.spare), (open, spare), "{word}");
        assert_eq!(serde_json::to_value(q.stance).unwrap(), json!(word));
        match word {
            "save" => assert!((q.price - pools::weekly_price(0)).abs() < 1e-9),
            "burn" => assert!((q.price - pools::weekly_price(100)).abs() < 1e-9),
            _ => assert_eq!(q.price, normal.price, "skip leaves the price"),
        }
    }
    stance(&mut s, "codex", "normal");
    assert_eq!(quote_of(&s).spare, 30);
    limit(&mut s, Cli::Codex, "account", "week", Some(80), false, None);
    let ahead = quote_of(&s);
    assert!(ahead.price > 0.2, "usage far ahead of pace prices its week above PRICE");
    for word in ["save", "burn"] {
        stance(&mut s, "codex", word);
        // Each command moves the simulated clock a second, so the pace price drifts a hair.
        assert!((quote_of(&s).price - ahead.price).abs() < 1e-3, "{word} lowered an ahead-of-pace price");
    }
}

#[test]
fn ordinary_routing_reads_a_stance_as_a_pass_does() {
    use mork_core::routing::choose::{Inputs, Request};
    use mork_types::config::RoutingMode;

    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let req = Request {
        agent: "web-1/researcher-1",
        run: 1,
        mode: RoutingMode::Auto,
        role: "researcher",
        audit: false,
        leaf: None,
        partner: None,
        hardness: 0.5,
        size: None,
    };
    let seat = s.config.seat("researcher").unwrap();
    let list = s.config.picks.as_ref().unwrap().pass.clone();
    let routed = |s: &Sim| {
        let rec = Inputs::new(&s.state, s.ctx()).choose(&req, &seat, &list, false);
        (rec.candidates[0].offer.quote.spare, rec.best().is_some())
    };
    assert_eq!(routed(&s), (30, true));
    for (word, spare, wins) in [("save", 0, true), ("burn", 100, true), ("skip", 30, false)] {
        stance(&mut s, "codex", word);
        assert_eq!(routed(&s), (spare, wins), "{word}");
    }
}

#[test]
fn burn_opens_a_pool_with_no_reading_and_save_does_not() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Agy, OPUS);
    assert!(!quote_of(&s).open);
    stance(&mut s, "agy 3p", "save");
    assert!(!quote_of(&s).open, "save is no reading");
    stance(&mut s, "agy 3p", "burn");
    let q = quote_of(&s);
    assert_eq!((q.open, q.spare), (true, 100));
    assert!((q.price - pools::weekly_price(100)).abs() < 1e-9);
}

#[test]
fn burn_keeps_reached_windows_the_five_hour_ceiling_and_a_missing_claude_account_closed() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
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

    let mut s = Sim::new();
    auto(&mut s, Cli::Claude, OPUS);
    s.claude_account = None;
    stance(&mut s, "claude", "burn");
    assert!(!quote_of(&s).open, "no signed-in account, no pool");
}

#[test]
fn an_expired_stance_counts_as_normal_and_a_claude_stance_stays_with_its_account() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let held = Held { pool: "codex".into(), stance: Stance::Burn, until_ms: Some(s.now + 1000) };
    s.state.stances.insert("codex".into(), held);
    assert_eq!(quote_of(&s).spare, 100);
    s.now += 1000;
    let q = quote_of(&s);
    assert_eq!((q.stance, q.spare), (None, 30));

    let mut s = Sim::new();
    auto(&mut s, Cli::Claude, OPUS);
    limit(&mut s, Cli::Claude, "account", "week", Some(20), false, Some("live"));
    limit(&mut s, Cli::Claude, "account", "week", Some(20), false, Some("other"));
    stance(&mut s, "claude live", "skip");
    assert!(!quote_of(&s).open);
    s.claude_account = Some("other");
    let q = quote_of(&s);
    assert!(q.open && q.stance.is_none(), "another account inherited the stance");
}

#[test]
fn a_stance_decides_whether_an_auto_pass_starts_on_its_pool() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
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
    assert_eq!((progress.score, progress.target, progress.active), (48, Some(50), false));
    tick(&mut s);
    assert!(!running(&s));
    land(&mut s, PROJECT, 20);
    tick(&mut s);
    assert!(running(&s), "twenty landings reach the minimum on burn");
    let start = &s.journal.iter().find(|(_, kind, _, _)| kind == "card.start").unwrap().3;
    assert_eq!((start["bar"].as_i64(), start["spare"].as_i64()), (Some(50), Some(100)));

    for word in ["save", "skip"] {
        let mut s = Sim::new();
        auto(&mut s, Cli::Codex, SOL);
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
    let mut s = Sim::new();
    let set = json!({"stance":{"pool":"codex","stance":"burn"}});
    let refused = s.cmd(Sender::Agent(FOREMAN.into()), set).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Buzz);
    assert!(s.state.stances.is_empty());
    let buzz = s.journal.iter().find(|(_, kind, _, _)| kind == "buzz").unwrap();
    assert_eq!(buzz.3["command"], "stance");
}

#[test]
fn the_stance_command_is_the_operators_or_an_orchestrators_and_ends_at_the_weekly_reset() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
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
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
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
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    set_pass(&mut s, PROJECT, Read::DeepSweep, json!({"mode":"scheduled","days":30}));
    assert!(pass_row(&s, PROJECT, Read::DeepSweep).auto.is_none());
    assert!(pass_row(&s, PROJECT, Read::Dream).auto.is_none());

    // No reading yet gives no spare quota.
    let no_quota = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!((no_quota.target, no_quota.waiting.as_deref()), (None, Some("no spare quota")));

    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let below = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!((below.score, below.target, below.active), (0, Some(70), false));
    assert_eq!(below.waiting.as_deref(), Some("below target"));

    s.now += 30 * DAY;
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    let activity = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert_eq!(activity, below);

    land(&mut s, PROJECT, 100);
    s.through_brief("web-1", "web");
    let idle = pass_row(&s, PROJECT, Read::Pulse).auto.unwrap();
    assert!(idle.score > 70 && idle.active);
    assert_eq!(idle.waiting.as_deref(), Some("waiting for idle"));
}

#[test]
fn screen_projects_reports_cross_pass_and_running_states() {
    let mut s = Sim::new();
    picks(&mut s, &[(Cli::Codex, SOL, &["high"])]);
    s.claude_account = Some("live");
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
fn stalled_wake_in_same_tick_blocks_auto_pass() {
    let mut s = Sim::new();
    auto(&mut s, Cli::Codex, SOL);
    land(&mut s, PROJECT, 100);
    limit(&mut s, Cli::Codex, "account", "week", Some(20), false, None);
    s.through_brief("web-1", "web");
    s.turn("web-1/foreman", reply("working", "Working"));
    let clean = json!({"branch": "web-1", "head": null, "clean": true, "dirty": [], "bundle": false});
    for id in s.open_jobs(|p| matches!(p, Purpose::Bundle { card: c, .. } if c.as_str() == "web-1")) {
        s.end_job(&id, clean.clone());
    }
    assert!(s.state.agents["web-1/foreman"].owed.is_none());
    tick(&mut s);
    assert!(s.state.agents["web-1/foreman"].owed.is_some());
    assert!(!running(&s), "stalled wake in the same tick must keep auto pass idle");
}

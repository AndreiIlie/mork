// fac-706: reviewer verdict companion holding, empty-ask red verdict intent, and settling-child newer-turn holds.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::AgentKey;
use mork_types::job::{JobKind, JobSpec, Live, WallMode};
use mork_types::reply::Intent;
use mork_types::state::{AgentStatus, HeldReports, Job, JobStatus, Message, Sender};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn finding(summary: &str) -> Value {
    json!({"file": "src/a.rs", "line": 4, "summary": summary, "proof": "proof"})
}

fn spawn_reviewer(rc: &str, topic: &str) -> Value {
    json!({"spawn": {"card": rc, "role": "reviewer", "topic": topic, "task": format!("Review {topic}"), "difficulty": "correctness=3.5"}})
}

fn start_review(sim: &mut Sim, card: &str, topics: &[&str]) -> (String, String, Vec<(String, mork_types::JobId)>) {
    sim.through_brief(card, "web");
    sim.built(card, "h1", "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
    let rc = sim.review_card(card);
    let foreman = format!("{rc}/foreman");
    let cmds: Vec<Value> = topics.iter().map(|t| spawn_reviewer(&rc, t)).collect();
    sim.turn_sending(&foreman, &cmds, reply("working", "Spawned reviewers"));
    let jobs = (1..=topics.len())
        .map(|i| {
            let r = format!("{rc}/reviewer-{i}");
            let id = sim.turn_started(&r);
            (r, id)
        })
        .collect();
    (rc, foreman, jobs)
}

fn spawn_researcher(t: &str, card: &str) -> Value {
    json!({"spawn": {"card": card, "role": "researcher", "task": t, "difficulty": "code=3.5"}})
}

fn start_research(sim: &mut Sim, card: &str) -> (String, String, mork_types::JobId) {
    sim.through_brief(card, "web");
    let builder = format!("{card}/builder");
    sim.turn_sending(&builder, &[spawn_researcher("Inspect module", card)], reply("working", "Delegated"));
    // A writable turn's end captures the checkout, which holds the builder's next turn until it settles.
    sim.take(card, "h0", "base1", &["src/a.rs"]);
    let researcher = format!("{card}/researcher-1");
    let id = sim.turn_started(&researcher);
    (builder, researcher, id)
}

fn finish_turn(sim: &mut Sim, id: mork_types::JobId, reply: Value) {
    let session = SessionSeen { started: true, ..SessionSeen::default() };
    sim.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply), session } });
}

fn reports_from(sim: &Sim, place: &str, sender: &str) -> Vec<Message> {
    let from = Sender::Agent(AgentKey::new(sender));
    sim.messages(place).into_iter().filter(|m| m.from == from).collect()
}

fn builder_scouts(sim: &mut Sim, builder_reply: Value) -> (mork_types::JobId, mork_types::JobId) {
    briefing(sim);
    sim.outline("web-12");
    scouts(sim, builder_reply)
}

fn briefing(sim: &mut Sim) {
    use mork_types::work::Purpose;

    let card = "web-12";
    sim.board(card, "web");
    sim.operator(json!({"start": {"card": card, "difficulty": "3.5"}})).unwrap();
    sim.settle_actions();
    let clone = sim.open_jobs(|p| matches!(p, Purpose::Clone { .. }))[0].clone();
    sim.end_job(&clone, json!({}));
    sim.settle_actions();
}

fn scouts(sim: &mut Sim, builder_reply: Value) -> (mork_types::JobId, mork_types::JobId) {
    let card = "web-12";
    let tasks = [spawn_researcher("Part A", card), spawn_researcher("Part B", card)];
    sim.turn_sending("web-12/builder", &tasks, builder_reply);
    let first = sim.turn_started("web-12/researcher-1");
    let second = sim.turn_started("web-12/researcher-2");
    (first, second)
}

#[test]
fn builder_scout_reports_wake_once_after_the_others_stop() {
    let mut sim = Sim::new();
    let builder = "web-12/builder";
    let (first, second) = builder_scouts(&mut sim, reply("working", "Scouting"));
    finish_turn(&mut sim, first, reply("reported", "Part A checked"));
    assert!(!sim.owed(builder));
    finish_turn(&mut sim, second, reply("reported", "Part B checked"));
    let (_, prompt) = sim.turn_started_with_argv(builder, &["x"]);
    assert!(prompt.contains("Part A checked") && prompt.contains("Part B checked"));
}

#[test]
fn the_outlines_approval_discards_held_scout_reports() {
    let mut sim = Sim::new();
    let (first, _) = builder_scouts(&mut sim, common::outline_recap());
    finish_turn(&mut sim, first, reply("reported", "Part A checked"));
    let builder = "web-12/builder";
    assert!(sim.state.agents[builder].held_reports.is_some());
    sim.operator(json!({"approve": {"card": "web-12"}})).unwrap();

    // The outline's approve keeps the card at brief: a fresh session plans its first deliverable (fac-964).
    assert_eq!(sim.stage("web-12"), mork_types::card::Stage::Brief);
    assert!(sim.state.agents[builder].held_reports.is_none());
    assert!(sim.owed(builder), "the fresh session is owed its request to plan the first deliverable");
}

#[test]
fn a_plans_approval_discards_held_scout_reports() {
    // Visual deliverable: waits for operator approve, which discards held scout reports and releases researchers.
    let mut sim = Sim::new();
    let (card, builder) = ("web-12", "web-12/builder");
    briefing(&mut sim);
    let c = sim.state.cards.get_mut(card).unwrap();
    c.visual = true;
    c.mock =
        Some(mork_types::card::Mock { step: mork_types::card::MockStep::Open, port: Some(4401), ..Default::default() });
    sim.outline_approved(card);
    let mut recap = reply("brief-ready", "Plan ready");
    recap["hand"]["message"] = json!("The plan.");
    let (first, _) = scouts(&mut sim, recap.clone());
    finish_turn(&mut sim, first, reply("reported", "Part A checked"));
    assert!(sim.state.agents[builder].held_reports.is_some());
    sim.operator(json!({"approve": {"card": card}})).unwrap();

    assert_eq!(sim.stage(card), mork_types::card::Stage::Build);
    let scouting = sim.state.agents.keys().any(|k| k.as_str().contains("/researcher-"));
    assert!(!scouting, "a visual plan's approve releases the researchers its session scouted with");
    let state_builder = &sim.state.agents[builder];
    assert!(state_builder.held_reports.is_none());
    assert!(state_builder.build_wake);

    // Non-visual deliverable: brief-ready self-approves under the outline approval and releases scouts immediately.
    let mut nv = Sim::new();
    briefing(&mut nv);
    nv.outline_approved(card);
    let spawn_one = json!({"spawn": {"card": card, "role": "researcher", "task": "Check A", "difficulty": "code=2.0"}});
    nv.turn_sending(builder, &[spawn_one], recap);
    assert_eq!(nv.stage(card), mork_types::card::Stage::Build);
    assert!(!nv.state.agents.keys().any(|k| k.as_str().contains("/researcher-")));
    assert!(nv.state.agents[builder].held_reports.is_none());
    assert!(nv.state.agents[builder].build_wake);
}

#[test]
fn companion_messages_alongside_verdict_hold_with_siblings_unless_request() {
    for kind in ["response", "update"] {
        let mut sim = Sim::new();
        let (_rc, foreman, jobs) = start_review(&mut sim, "web-1", &["api", "tests"]);
        let [(r1, j1), (r2, j2)] = jobs.try_into().unwrap();

        let mut pass1 = reply("review-pass", "Api clean");
        pass1["hand"]["color"] = json!("green");
        pass1["messages"] = json!([{"to": "foreman", "kind": kind, "text": "No findings in api"}]);
        finish_turn(&mut sim, j1, pass1);

        assert!(!sim.owed(&foreman), "{kind} companion message must not wake foreman while sibling runs");
        assert_eq!(
            sim.state.agents[foreman.as_str()].held_reports,
            Some(HeldReports { round: Some(1), waking: false })
        );

        finish_turn(&mut sim, j2, reply("review-pass", "Tests clean"));
        assert!(sim.owed(&foreman), "completing last sibling releases held reports");
        let (_, prompt) = sim.turn_started_with_argv(&foreman, &["x"]);
        assert!(prompt.contains("No findings in api"), "prompt missing companion note:\n{prompt}");
        assert!(prompt.contains(&format!("{r1} answers")), "{prompt}");
        assert!(prompt.contains(&format!("{r2} answers")), "{prompt}");
    }

    // Companion response with no matching open round (`round = None`) still respects completion holding.
    let mut sim = Sim::new();
    let (_, foreman, jobs) = start_review(&mut sim, "web-2", &["api", "tests"]);
    let [(_, j1), (_, j2)] = jobs.try_into().unwrap();
    sim.state.jobs.get_mut(&j1).unwrap().head = None;
    let mut pass1 = reply("review-pass", "Api clean");
    pass1["messages"] = json!([{"to": "foreman", "kind": "response", "text": "Roundless companion"}]);
    finish_turn(&mut sim, j1, pass1);
    assert!(!sim.owed(&foreman));
    assert_eq!(sim.state.agents[foreman.as_str()].held_reports, Some(HeldReports { round: None, waking: false }));
    finish_turn(&mut sim, j2, reply("review-pass", "Tests clean"));
    assert!(sim.owed(&foreman));

    // Companion request message still wakes the foreman at once.
    let mut sim = Sim::new();
    let (_, foreman, jobs) = start_review(&mut sim, "web-3", &["api", "tests"]);
    let [(_, j1), _] = jobs.try_into().unwrap();
    let mut pass_req = reply("review-pass", "Api note");
    pass_req["messages"] = json!([{"to": "foreman", "kind": "request", "text": "Confirm assumption now"}]);
    finish_turn(&mut sim, j1, pass_req);
    assert!(sim.owed(&foreman), "request companion message must wake foreman immediately");
    assert!(sim.state.agents[foreman.as_str()].held_reports.is_none());
}

#[test]
fn held_reviewer_reports_are_discarded_after_a_deferred_verdict() {
    for other_wake in [false, true] {
        let mut sim = Sim::new();
        let (rc, foreman, jobs) = start_review(&mut sim, "web-1", &["api", "tests"]);
        let [(_, j1), (_, j2)] = jobs.try_into().unwrap();
        finish_turn(&mut sim, j1, reply("review-pass", "Api clean"));
        assert_eq!(
            sim.state.agents[foreman.as_str()].held_reports,
            Some(HeldReports { round: Some(1), waking: false })
        );
        let verdict = serde_json::from_value(reply("review-pass", "Round passed")).unwrap();
        sim.state.cards.get_mut(rc.as_str()).unwrap().review.as_mut().unwrap().rounds[0].verdict =
            Some(mork_types::review::Verdict::Deferred(Box::new(verdict)));
        if other_wake {
            sim.operator(json!({"say": {"place": rc, "kind": "request", "text": "Check the plan"}})).unwrap();
        }
        sim.apply(Event::JobEnded { id: j2, end: JobEnd::Stopped });
        assert_eq!(sim.owed(&foreman), other_wake);
        assert!(sim.state.agents[foreman.as_str()].held_reports.is_none());
    }
}

#[test]
fn empty_ask_red_verdict_is_labelled_as_answer_while_asked_and_other_red_hands_ask() {
    let mut sim = Sim::new();
    let (rc, foreman, jobs) = start_review(&mut sim, "web-10", &["api", "tests"]);
    let [(r1, j1), (_, j2)] = jobs.try_into().unwrap();

    let mut fail = reply("review-fail", "Found bug");
    fail["hand"]["color"] = json!("red");
    fail["findings"] = json!([finding("Race in handler")]);
    finish_turn(&mut sim, j1, fail);

    assert!(!sim.owed(&foreman), "empty-ask red verdict still holds for running sibling");
    let sent = reports_from(&sim, &rc, &r1);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].intent, Some(Intent::Response));

    finish_turn(&mut sim, j2, reply("review-pass", "Tests clean"));
    assert!(sim.owed(&foreman));
    let (_, prompt) = sim.turn_started_with_argv(&foreman, &["x"]);
    assert!(prompt.contains("reviewer-1 answers foreman: reviewer-1 failed its topic"), "{prompt}");
    assert!(!prompt.contains("reviewer-1 asks foreman"), "{prompt}");

    // `ask: true` on a red verdict still labels as a request and wakes at once.
    let mut sim = Sim::new();
    let (rc, foreman, jobs) = start_review(&mut sim, "web-11", &["api", "tests"]);
    let [(r1, j1), _] = jobs.try_into().unwrap();
    let mut ask_fail = reply("review-fail", "Question");
    ask_fail["hand"]["color"] = json!("red");
    ask_fail["hand"]["ask"] = json!(true);
    ask_fail["hand"]["message"] = json!("Should I ignore legacy callers?");
    ask_fail["findings"] = json!([finding("Race in handler")]);
    finish_turn(&mut sim, j1, ask_fail);

    assert!(sim.owed(&foreman));
    let sent = reports_from(&sim, &rc, &r1);
    assert_eq!(sent[0].intent, Some(Intent::Request));

    // A non-verdict red hand (`reported`) still labels as a request and wakes at once, even with a sibling running.
    let mut sim = Sim::new();
    sim.through_brief("web-12", "web");
    let builder = "web-12/builder".to_owned();
    sim.turn_sending(
        &builder,
        &[spawn_researcher("Part A", "web-12"), spawn_researcher("Part B", "web-12")],
        reply("working", "Delegated"),
    );
    sim.take("web-12", "h0", "base1", &["src/a.rs"]);
    let j1 = sim.turn_started("web-12/researcher-1");
    let _j2 = sim.turn_started("web-12/researcher-2");
    let mut red_reported = reply("reported", "Unexpected state");
    red_reported["hand"]["color"] = json!("red");
    finish_turn(&mut sim, j1, red_reported);

    assert!(sim.owed(&builder));
    let sent = reports_from(&sim, "web-12", "web-12/researcher-1");
    assert_eq!(sent[0].intent, Some(Intent::Request));
}

fn newer_running_job(owner: &str, id: mork_types::JobId, created_ms: i64) -> Job {
    let key = AgentKey::new(owner);
    Job {
        id: id.clone(),
        kind: JobKind::Turn,
        owner: key.clone(),
        spec: JobSpec {
            format: mork_types::job::JOB_FORMAT,
            id,
            kind: JobKind::Turn,
            owner: key,
            argv: vec!["x".into()],
            cwd: "/".into(),
            host_cwd: None,
            mounts: Vec::new(),
            env: BTreeMap::new(),
            ports: None,
            net: None,
            wall: WallMode::Full,
            mork_bin: "/f".into(),
            bwrap: "/b".into(),
            created_ms,
            launch: Default::default(),
            live: None,
        },
        stdin: String::new(),
        specification_bytes: 0,
        io_files: BTreeMap::new(),
        status: JobStatus::Running,
        settled: None,
        settled_ms: None,
        stop_requested: false,
        detached: false,
        interrupted: false,
        superseded: None,
        corrects: None,
        retry_of: None,
        entity_not_found_retried: false,
        continues: None,
        opening: false,
        io_copies: BTreeMap::new(),
        purpose: None,
        chosen_by: None,
        account: None,
        auth_stamp: None,
        limits_at: 0,
        head: None,
        checks_at: None,
        seen: None,
        checkout_writer: false,
        outcomes: Vec::new(),
        delivered: Vec::new(),
        read: None,
        staged: BTreeMap::new(),
    }
}

#[test]
fn settling_child_with_missed_or_owed_turn_holds_parent() {
    let mut sim = Sim::new();
    let (parent, researcher, j1) = start_research(&mut sim, "web-20");
    sim.state.jobs.get_mut(&j1).unwrap().spec.live = Some(Live::Claude { session: "live".into() });
    sim.cmd(
        Sender::Agent(AgentKey::new(&parent)),
        json!({"say": {"place": "web-20", "to": "researcher-1", "text": "Also check caller", "kind": "request"}}),
    )
    .unwrap();
    finish_turn(&mut sim, j1, reply("reported", "First part done"));
    assert!(sim.owed(&researcher), "missed delivery must owe child another turn");
    assert!(!sim.owed(&parent), "parent stays held while settling child owes a newer turn");
    assert!(sim.state.agents[parent.as_str()].held_reports.is_some());
    sim.turn(&researcher, reply("reported", "Caller checked"));
    assert!(sim.owed(&parent), "parent wakes once child's newer turn finishes");

    let mut sim = Sim::new();
    let (parent, researcher, j1) = start_research(&mut sim, "web-21");
    sim.operator(json!({"say": {"place": format!("{researcher}/dm"), "text": "Include config", "kind": "request"}}))
        .unwrap();
    finish_turn(&mut sim, j1, reply("reported", "Initial findings"));
    assert!(sim.owed(&researcher));
    assert!(!sim.owed(&parent), "already-owed settling child must hold parent wake");
    sim.turn(&researcher, reply("reported", "Config included"));
    assert!(sim.owed(&parent));
}

#[test]
fn settling_child_with_wake_after_or_newer_job_holds_parent() {
    let mut sim = Sim::new();
    let (builder, researcher, j1) = start_research(&mut sim, "web-22");
    finish_turn(&mut sim, j1, Value::Null);
    sim.operator(json!({"say": {"place": format!("{researcher}/dm"), "text": "Check tests too", "kind": "request"}}))
        .unwrap();
    assert!(sim.state.agents[researcher.as_str()].wake_after);
    sim.turn(&researcher, reply("reported", "First part"));
    assert!(sim.owed(&researcher), "pending wake_after promotes to next turn");
    assert!(!sim.owed(&builder), "builder waits for child's wake_after turn");
    sim.turn(&researcher, reply("reported", "Tests checked"));
    assert!(sim.owed(&builder));

    let mut sim = Sim::new();
    let (_, foreman, jobs) = start_review(&mut sim, "web-23", &["api"]);
    let [(reviewer, j1)] = jobs.try_into().unwrap();
    let j2 = mork_types::JobId::new("job-newer");
    let newer = newer_running_job(&reviewer, j2.clone(), sim.now + 10);
    sim.state.jobs.insert(j2.clone(), newer);
    sim.state.agents.get_mut(reviewer.as_str()).unwrap().status = AgentStatus::Working { job: j2.clone() };

    finish_turn(&mut sim, j1, reply("review-pass", "Older part"));
    assert_eq!(sim.state.agents[reviewer.as_str()].status, AgentStatus::Working { job: j2.clone() });
    assert!(!sim.owed(&foreman), "settling older turn must not wake parent while newer job runs");
    assert!(sim.state.agents[foreman.as_str()].held_reports.is_some());
    finish_turn(&mut sim, j2, reply("review-pass", "Newer part"));
    assert!(sim.owed(&foreman), "finishing the newer job releases held reports");
}

// Reviewer-1 hits the live Claude account's week while reviewer-2 reviews; an early reset then expires on that pool.
fn reach_week(sim: &mut Sim, cli: mork_types::config::Cli, account: Option<&str>) {
    let account = account.map(|id| mork_types::usage::Account { id: id.into(), plan: String::new() });
    let limit = mork_types::usage::Limit {
        cli,
        account,
        bucket: "account".into(),
        window: "week".into(),
        percent: Some(100),
        resets_at: Some((sim.now + 7 * 86_400_000) / 1000),
        reached: true,
        seen_ms: sim.now,
    };
    sim.apply(Event::LimitsSeen { limits: vec![limit], at: None, whole: None });
}

fn rejected_reviewer_left_its_pool(switch_account: bool) -> (Sim, String, mork_types::JobId) {
    let mut sim = Sim::new();
    let card = "web-13";
    sim.through_brief(card, "web");
    sim.built(card, "h1", "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
    let rc = sim.review_card(card);
    let foreman = format!("{rc}/foreman");
    let spawns = [spawn_reviewer(&rc, "api"), spawn_reviewer(&rc, "tests")];
    sim.turn_sending(&foreman, &spawns, reply("working", "Spawned"));
    let (r1, r2) = (format!("{rc}/reviewer-1"), format!("{rc}/reviewer-2"));
    sim.operator(json!({"pick": {"agent": r1, "cli": "claude", "model": "claude-opus-5-5", "effort": "high"}}))
        .unwrap();
    let j1 = sim.turn_started(&r1);
    let j2 = sim.turn_started(&r2);
    let session = SessionSeen {
        started: true,
        limit_reached: true,
        limit_reset: Some((sim.now + 7 * 86_400_000) / 1000),
        rejected_pool: Some("claude live".into()),
        ..SessionSeen::default()
    };
    sim.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Err("quota".into()), session } });
    let early = sim.now + 60_000;
    sim.operator(common::reset_command("claude live", early)).unwrap();
    if switch_account {
        sim.add_claude_pool("other", Some(200), None);
        reach_week(&mut sim, mork_types::config::Cli::Claude, Some("other"));
        sim.operator(
            json!({"pick": {"agent": r1, "cli": "claude", "account": "other", "model": "claude-opus-5-5", "effort": "high"}}),
        )
        .unwrap();
    } else {
        reach_week(&mut sim, mork_types::config::Cli::Agy, None);
        sim.operator(json!({"pick": {"agent": r1, "cli": "agy", "model": "gemini-4-neon", "effort": "high"}})).unwrap();
    }
    sim.now = early;
    sim.apply(Event::Tick);
    assert!(!sim.owed(&r1), "reviewer-1's own seat waits for its provider reset");
    (sim, foreman, j2)
}

#[test]
fn an_expired_early_reset_the_waiting_seat_cannot_use_holds_no_sibling_report() {
    for switch_account in [true, false] {
        let (mut sim, foreman, j2) = rejected_reviewer_left_its_pool(switch_account);
        finish_turn(&mut sim, j2, reply("review-pass", "Tests clean"));
        let held = sim.state.agents[foreman.as_str()].held_reports;
        assert!(held.is_none(), "switched account {switch_account}: the verdict is held: {held:?}");
        assert!(sim.owed(&foreman), "switched account {switch_account}: the verdict wakes the foreman");
    }
}

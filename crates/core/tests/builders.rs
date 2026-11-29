// why: a refused setup command or a missing job fails the fixture.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Sim, reply};
use mork_core::agents::turns;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::state::Sender;
use serde_json::{Value, json};

const CARD: &str = "web-1";
const FOREMAN: &str = "web-1/foreman";
const FIRST: &str = "web-1/builder-1";
const SECOND: &str = "web-1/builder-2";

fn start(s: &mut Sim, mode: &str) {
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "mode": mode}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, mork_types::work::Purpose::Clone { .. }))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
}

fn as_foreman(s: &mut Sim, cmd: Value) -> Result<Value, mork_types::protocol::ErrorBody> {
    s.cmd(Sender::Agent(FOREMAN.into()), cmd)
}

fn cut(s: &mut Sim, names: &[&str]) {
    as_foreman(s, json!({"deliverables": {"card": CARD, "names": names}})).unwrap();
}

fn spawn(name: &str) -> Value {
    json!({"spawn": {"card": CARD, "role": "builder", "deliverable": name, "axes": "code=0.7"}})
}

fn draft() -> Value {
    let mut r = reply("brief-ready", "Plan");
    r["hand"]["message"] = json!("Build the approved deliverables.");
    r
}

fn ready(s: &mut Sim) {
    start(s, "full");
    cut(s, &["Engine", "Window"]);
    for name in ["Engine", "Window"] {
        as_foreman(s, spawn(name)).unwrap();
    }
    s.turn(FOREMAN, draft());
}

fn wake(s: &mut Sim, name: &str) {
    as_foreman(s, json!({"say": {"place": CARD, "to": name, "kind": "request", "text": "Do your part."}})).unwrap();
}

#[test]
fn recap_requires_a_cut_and_its_own_builders() {
    let mut s = Sim::new();
    start(&mut s, "full");
    s.turn(FOREMAN, draft());
    assert!(s.card(CARD).draft.is_none());
    cut(&mut s, &["Engine"]);
    s.turn(FOREMAN, draft());
    assert!(s.card(CARD).draft.is_none());
}

#[test]
fn spawn_requires_its_deliverable_axes_and_foreman_at_brief() {
    let mut s = Sim::new();
    start(&mut s, "full");
    cut(&mut s, &["Engine"]);
    assert!(as_foreman(&mut s, spawn("Unknown")).is_err());
    for field in ["deliverable", "axes"] {
        let mut cmd = spawn("Engine");
        cmd["spawn"].as_object_mut().unwrap().remove(field);
        assert!(as_foreman(&mut s, cmd).is_err());
    }
    for name in ["model", "effort", "cli"] {
        let mut cmd = spawn("Engine");
        cmd["spawn"][name] = json!("explicit");
        assert!(as_foreman(&mut s, cmd).is_err());
    }
    assert!(s.operator(spawn("Engine")).is_err());
    as_foreman(&mut s, spawn("Engine")).unwrap();
    assert!(as_foreman(&mut s, spawn("Engine")).is_err());
    assert!(!s.owed(FIRST));
    s.turn(FOREMAN, draft());
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert!(as_foreman(&mut s, spawn("Engine")).is_err());
    assert!(as_foreman(&mut s, json!({"deliverables": {"card": CARD, "names": ["New"]}})).is_err());

    let mut report = Sim::new();
    start(&mut report, "report");
    assert!(as_foreman(&mut report, spawn("Engine")).is_err());
}

#[test]
fn offers_after_last_answer_only() {
    let mut s = Sim::new();
    ready(&mut s);
    s.turn(FIRST, reply("working", "Clear"));
    assert!(!s.card(CARD).recap);
    assert!(!s.owed(FOREMAN));
    s.turn(SECOND, reply("working", "Clear"));
    assert!(s.card(CARD).recap);
    assert!(!s.owed(FOREMAN));
}

#[test]
fn objections_by_say_and_by_reply_arrive_together() {
    let mut s = Sim::new();
    ready(&mut s);
    s.turn_sending(
        FIRST,
        &[json!({"say": {
            "place": format!("{FIRST}/dm"), "to": "foreman", "kind": "request", "text": "Engine objection"
        }})],
        reply("working", "Objected"),
    );
    assert!(!s.owed(FOREMAN));
    let mut r = reply("working", "Objected");
    r["messages"] = json!([{"to": "foreman", "kind": "request", "text": "Window objection"}]);
    s.turn(SECOND, r);
    assert!(!s.card(CARD).recap);
    let plan = turns::plan(&s.state, &FOREMAN.into(), s.ctx(), false).unwrap();
    assert!(plan.prompt.contains("Engine objection") && plan.prompt.contains("Window objection"));
    s.turn(FOREMAN, draft());
    assert!(s.owed(FIRST) && s.owed(SECOND));
}

#[test]
fn late_answer_cannot_clear_the_replacement_recap() {
    let mut s = Sim::new();
    ready(&mut s);
    let old = s.turn_started(FIRST);
    cut(&mut s, &["Engine"]);
    assert!(s.card(CARD).draft.is_none());
    s.operator(json!({"say": {"place": CARD, "text": "Recap again."}})).unwrap();
    s.turn(FOREMAN, draft());
    let mut r = reply("working", "Late");
    r["messages"] = json!([{"to": "foreman", "kind": "request", "text": "Old objection"}]);
    s.apply(Event::JobEnded { id: old, end: JobEnd::Finished { reply: Ok(r), session: SessionSeen::default() } });
    assert!(!s.owed(FOREMAN) && !s.card(CARD).recap);
    assert!(!s.owed(SECOND) || !turns::due(&s.state, &s.config, s.now).contains(&SECOND.into()));
    s.challenge_clear(CARD);
    assert!(s.card(CARD).recap);
}

#[test]
fn one_writer_holds_the_checkout_through_head_capture() {
    let mut s = Sim::new();
    ready(&mut s);
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    wake(&mut s, "builder-1");
    wake(&mut s, "builder-2");
    let before = turns::due(&s.state, &s.config, s.now);
    assert!(before.contains(&FIRST.into()) && before.contains(&SECOND.into()));
    let first = s.turn_started(FIRST);
    assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_none());
    let foreman = s.turn_started(FOREMAN);
    assert!(!s.state.jobs[&foreman].checkout_writer);
    s.apply(Event::JobEnded {
        id: first,
        end: JobEnd::Finished { reply: Ok(reply("built", "Engine done")), session: SessionSeen::default() },
    });
    assert!(!s.state.agents[FOREMAN].wake_after);
    assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_none());
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    s.apply(Event::Tick);
    assert!(s.state.agents[FOREMAN].owed.is_some());
    s.apply(Event::JobEnded {
        id: foreman,
        end: JobEnd::Finished { reply: Ok(reply("built", "Premature submission")), session: SessionSeen::default() },
    });
    assert!(matches!(
        &s.state.agents[FOREMAN].owed,
        Some(mork_types::state::Owed::Correction { reason, .. }) if reason.contains("read-only")
    ));
    assert!(s.open_jobs(|p| matches!(p, mork_types::work::Purpose::Bundle { .. })).is_empty());
    assert!(!s.card(CARD).gates.built_pending);
    assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_none());
    let ready = s.turn_started(FOREMAN);
    assert!(s.state.jobs[&ready].checkout_writer);
}

#[test]
fn a_cut_writer_keeps_its_hold_until_the_retry_or_rebrief() {
    let mut s = Sim::new();
    ready(&mut s);
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    wake(&mut s, "builder-1");
    wake(&mut s, "builder-2");
    let job = s.turn_started(FIRST);
    s.apply(Event::JobEnded { id: job, end: JobEnd::Cut { session: SessionSeen::default() } });
    settle_empty_bundle(&mut s);
    assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_none());
    assert!(turns::plan(&s.state, &FIRST.into(), s.ctx(), false).is_some());

    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    assert!(s.state.agents[FIRST].owed.is_none() && s.state.agents[SECOND].owed.is_none());
    s.turn(FOREMAN, draft());
    let plan = turns::plan(&s.state, &FIRST.into(), s.ctx(), false).unwrap();
    assert!(plan.prompt.contains("Challenge the plan"));
    assert!(!plan.prompt.contains("Do your part."));
}

fn settle_empty_bundle(s: &mut Sim) {
    use mork_types::work::Purpose;
    let job = s.open_jobs(|p| matches!(p, Purpose::Bundle { .. }))[0].clone();
    s.end_job(&job, json!({"branch": CARD, "clean": true, "dirty": [], "bundle": false}));
    s.settle_actions();
}

#[test]
fn a_stopped_or_failed_writer_releases_after_the_capture_settles() {
    for end in [JobEnd::Stopped, JobEnd::Failed { words: "Model failed".into() }] {
        let mut s = Sim::new();
        ready(&mut s);
        s.challenge_clear(CARD);
        s.operator(json!({"approve": {"card": CARD}})).unwrap();
        wake(&mut s, "builder-1");
        wake(&mut s, "builder-2");
        let id = s.turn_started(FIRST);
        s.apply(Event::JobEnded { id, end });
        assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_none());
        settle_empty_bundle(&mut s);
        assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_some());
    }
}

#[test]
fn a_builder_changes_only_its_deliverables_tasks_and_retires_at_close() {
    let mut s = Sim::new();
    ready(&mut s);
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    for (name, accepted) in [("Engine", true), ("Window", false)] {
        let cmd = json!({"plan": {"card": CARD, "deliverable": name, "tasks": "Write code\nTest it"}});
        assert_eq!(s.cmd(Sender::Agent(FIRST.into()), cmd).is_ok(), accepted);
    }
    s.cmd(Sender::Agent(FIRST.into()), json!({"plan.task": {"card": CARD, "deliverable": "Engine", "task": 2}}))
        .unwrap();
    s.operator(json!({"close": {"card": CARD, "why": "Withdrawn"}})).unwrap();
    assert!(!s.state.agents.contains_key(FIRST) && !s.state.agents.contains_key(SECOND));
}

#[test]
fn a_superseded_capture_holds_the_checkout_until_the_replacement_settles() {
    use mork_core::decide::Intent;
    use mork_types::work::Purpose;

    let mut s = Sim::new();
    ready(&mut s);
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    wake(&mut s, "builder-1");
    wake(&mut s, "builder-2");
    s.turn(FIRST, reply("working", "Finished a checkpoint"));
    let bundle = |p: &Purpose| matches!(p, Purpose::Bundle { .. });
    let first = s.open_jobs(bundle)[0].clone();
    s.intents.push(Intent::StartJob {
        purpose: Purpose::Bundle { card: CARD.into(), base_in: None, recover: None, refresh: None, writer: None },
    });
    assert_eq!(s.open_jobs(bundle).len(), 2);
    s.end_job(&first, json!({"branch": CARD, "clean": true, "dirty": [], "bundle": false}));
    assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_none());
    let replacement = s.open_jobs(bundle)[0].clone();
    s.apply(Event::JobEnded { id: replacement, end: JobEnd::Failed { words: "Capture failed".into() } });
    assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_some());
}

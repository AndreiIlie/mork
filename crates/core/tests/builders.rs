// why: a refused setup command or a missing job fails the fixture.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Sim, reply};
use mork_core::agents::turns;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::state::{Owed, Sender};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const FOREMAN: &str = "web-1/foreman";
const FIRST: &str = "web-1/builder-1";
const SECOND: &str = "web-1/builder-2";

fn start(s: &mut Sim, mode: &str) {
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "mode": mode, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, mork_types::work::Purpose::Clone { .. }))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
}

fn as_foreman(s: &mut Sim, cmd: Value) -> Result<Value, mork_types::protocol::ErrorBody> {
    s.cmd(Sender::Agent(FOREMAN.into()), cmd)
}

fn cut(s: &mut Sim, names: &[&str]) {
    let names: Vec<_> = names.iter().map(|name| format!("{name} | Implement {name}")).collect();
    as_foreman(s, json!({"deliverables": {"card": CARD, "names": names}})).unwrap();
}

fn spawn(name: &str) -> Value {
    json!({"spawn": {"card": CARD, "role": "builder", "deliverable": name, "difficulty": "backend=3.5"}})
}

fn draft() -> Value {
    let mut r = reply("brief-ready", "Plan");
    r["hand"]["message"] = json!("Build the approved deliverables.");
    r
}

fn ready(s: &mut Sim) {
    start(s, "full");
    cut(s, &["Engine", "Window"]);
    s.turn(FOREMAN, draft());
    s.seat_builder(CARD);
}

fn assign(s: &mut Sim, n: usize) {
    as_foreman(s, json!({"plan.assign": {"card": CARD, "deliverable": n, "task": "Do your part."}})).unwrap();
}

fn approved(s: &mut Sim) {
    ready(s);
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
}

fn finish(s: &mut Sim, id: mork_types::JobId, reply: Value) {
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply), session: SessionSeen::default() } });
}

#[test]
fn recap_requires_an_outline_and_saves_the_plan_before_seating_its_builder() {
    let mut s = Sim::new();
    start(&mut s, "full");
    s.turn(FOREMAN, draft());
    assert!(s.card(CARD).draft.is_none());
    cut(&mut s, &["Engine"]);
    assert!(as_foreman(&mut s, spawn("Engine")).is_err());
    s.turn(FOREMAN, draft());
    assert!(s.card(CARD).draft.is_some());
    assert!(!s.card(CARD).recap);
}

#[test]
fn spawn_requires_its_deliverable_and_foreman_at_brief() {
    let mut s = Sim::new();
    start(&mut s, "full");
    cut(&mut s, &["Engine"]);
    assert!(as_foreman(&mut s, spawn("Unknown")).is_err());
    let mut cmd = spawn("Engine");
    cmd["spawn"].as_object_mut().unwrap().remove("deliverable");
    assert!(as_foreman(&mut s, cmd).is_err());
    for name in ["model", "effort", "cli"] {
        let mut cmd = spawn("Engine");
        cmd["spawn"][name] = json!("explicit");
        assert!(as_foreman(&mut s, cmd).is_err());
    }
    s.turn(FOREMAN, draft());
    assert!(s.operator(spawn("Engine")).is_err());
    as_foreman(&mut s, spawn("Engine")).unwrap();
    assert!(as_foreman(&mut s, spawn("Engine")).is_err());
    assert!(s.owed(FIRST));
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert!(as_foreman(&mut s, spawn("Engine")).is_err());
    let approved = s.card(CARD);
    let refused =
        as_foreman(&mut s, json!({"deliverables": {"card": CARD, "names": ["New | Replace the engine"]}})).unwrap_err();
    assert!(refused.message.contains("replace an approved outline"));
    assert_eq!(s.card(CARD).plan, approved.plan);
    assert_eq!(s.card(CARD).brief, approved.brief);

    let mut report = Sim::new();
    start(&mut report, "report");
    assert!(as_foreman(&mut report, spawn("Engine")).is_err());
}

#[test]
fn offers_after_the_current_builder_answers() {
    let mut s = Sim::new();
    ready(&mut s);
    assert!(as_foreman(&mut s, spawn("Window")).is_err());
    assert!(!s.card(CARD).recap);
    s.turn(FIRST, reply("working", "Clear"));
    assert!(s.card(CARD).recap);
    assert!(!s.owed(FOREMAN));
}

#[test]
fn objections_by_say_and_by_reply_arrive_together() {
    let mut s = Sim::new();
    ready(&mut s);
    let mut r = reply("working", "Objected");
    r["messages"] = json!([{"to": "foreman", "kind": "request", "text": "Another objection"}]);
    s.turn_sending(
        FIRST,
        &[json!({"say": {
            "place": format!("{FIRST}/dm"), "to": "foreman", "kind": "request", "text": "Engine objection"
        }})],
        r,
    );
    assert!(!s.card(CARD).recap);
    let plan = turns::plan(&s.state, &FOREMAN.into(), s.ctx(), false).unwrap();
    assert!(plan.prompt.contains("Engine objection") && plan.prompt.contains("Another objection"));
    s.turn(FOREMAN, draft());
    assert!(s.owed(FIRST) && !s.owed(SECOND));
}

#[test]
fn challenge_updates_reach_the_foreman_with_the_next_wake() {
    let mut s = Sim::new();
    ready(&mut s);
    let mut r = reply("working", "Clear");
    r["messages"] = json!([{"to": "foreman", "kind": "update", "text": "Checked the call sites."}]);
    s.turn(FIRST, r);
    assert!(!s.owed(FOREMAN));
    assert!(s.card(CARD).recap);
    assert!(!s.owed(FOREMAN));
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    let (_, prompt) = s.turn_started_with_argv(FOREMAN, &["codex"]);
    assert!(prompt.contains("Checked the call sites."));
}

#[test]
fn a_failed_foreman_turn_gets_its_builder_news_back() {
    let mut s = Sim::new();
    ready(&mut s);
    let mut r = reply("working", "Objected");
    r["messages"] = json!([{"to": "foreman", "kind": "request", "text": "Preserve the existing caller."}]);
    s.turn(FIRST, r);
    let (id, prompt) = s.turn_started_with_argv(FOREMAN, &["codex"]);
    assert!(prompt.contains("Preserve the existing caller."));
    s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: "Model failed".into() } });
    s.operator(json!({"resume": {"agent": FOREMAN}})).unwrap();
    let planned = turns::plan(&s.state, &FOREMAN.into(), s.ctx(), false).unwrap();
    assert!(planned.prompt.contains("Preserve the existing caller."));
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
    assert!(!s.owed(SECOND) || !turns::due(&s.state, s.ctx()).contains(&SECOND.into()));
    s.challenge_clear(CARD);
    assert!(s.card(CARD).recap);
}

#[test]
fn one_writer_holds_the_checkout_through_head_capture() {
    let mut s = Sim::new();
    ready(&mut s);
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assign(&mut s, 1);
    let before = turns::due(&s.state, s.ctx());
    assert!(before.contains(&FIRST.into()) && !before.contains(&SECOND.into()));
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
    assert!(!s.state.jobs[&ready].checkout_writer);
}

#[test]
fn a_read_only_foreman_receives_the_complete_captured_handoff() {
    let mut s = Sim::new();
    approved(&mut s);
    assign(&mut s, 1);
    let builder = s.turn_started(FIRST);
    let foreman = s.turn_started(FOREMAN);
    assert!(!s.state.jobs[&foreman].checkout_writer);
    s.cmd(
        Sender::Agent(FIRST.into()),
        json!({"say": {
            "place": format!("{FIRST}/dm"), "to": "foreman", "kind": "request", "text": "Keep the recorded head."
        }}),
    )
    .unwrap();
    let mut r = reply("built", "Engine done");
    r["messages"] = json!([{"to": "foreman", "kind": "update", "text": "Checks passed locally."}]);
    finish(&mut s, builder, r);
    s.apply(Event::Tick);
    assert!(s.state.agents[FOREMAN].owed.is_none());
    assert!(s.state.jobs[&foreman].delivered.is_empty());
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    s.apply(Event::Tick);
    assert!(s.state.jobs[&foreman].delivered.is_empty());
    finish(&mut s, foreman, reply("working", "Waiting for the head"));
    assert_eq!(s.state.agents[FOREMAN].owed, Some(Owed::Wake));
    let (id, prompt) = s.turn_started_with_argv(FOREMAN, &["codex"]);
    assert!(!s.state.jobs[&id].checkout_writer);
    for message in ["Keep the recorded head.", "Checks passed locally.", "Engine done"] {
        assert!(prompt.contains(message), "{message}");
    }
}

#[test]
fn verification_releases_the_next_plan_and_retained_builders_only_write_assigned_fixes() {
    let mut s = Sim::new();
    approved(&mut s);
    assign(&mut s, 1);
    s.turn(FIRST, reply("built", "Engine done"));
    assert!(verify(&mut s, "h1").is_err());
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    s.apply(Event::Tick);
    assert!(as_foreman(&mut s, spawn("Window")).is_err());
    verify(&mut s, "h1").unwrap();
    assert!(as_foreman(&mut s, spawn("Window")).is_err());
    let mut second = draft();
    second["hand"]["message"] = json!("Render the window from the saved data.");
    s.turn(FOREMAN, second);
    s.seat_builder(CARD);
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    as_foreman(
        &mut s,
        json!({"say": {"place": CARD, "to": "builder-1", "kind": "request", "text": "Which command passed?"}}),
    )
    .unwrap();
    let earlier = s.turn_started(FIRST);
    assert!(!s.state.jobs[&earlier].checkout_writer);
    s.cmd(Sender::Agent(FIRST.into()), json!({"plan": {"card": CARD, "deliverable": 1, "tasks": "Describe tests"}}))
        .unwrap();
    assert_eq!(s.card(CARD).plan.unwrap().current, 1);
    finish(&mut s, earlier, reply("working", "Reported"));
    assign(&mut s, 2);
    s.turn(SECOND, reply("built", "Window done"));
    assert_eq!(s.card(CARD).assignment.unwrap().start, Some(common::sha("h1")));
    s.take(CARD, "h2", "base1", &["src/window.rs"]);
    s.apply(Event::Tick);
    verify(&mut s, "h2").unwrap();
    s.turn(FOREMAN, reply("working", "Read the verified handoff"));
    settle_empty_bundle(&mut s);
    assign(&mut s, 1);
    let active = s.card(CARD).plan.unwrap();
    assert_eq!(active.current, 0);
    assert!(active.deliverables[0].approved.as_ref().unwrap().verified.is_none());
    assert_eq!(active.deliverables[1].approved.as_ref().unwrap().verified, Some(common::sha("h2")));
    let fix = s.turn_started(FIRST);
    assert!(s.state.jobs[&fix].checkout_writer);
    finish(&mut s, fix, reply("built", "Fixed"));
    s.take(CARD, "h3", "base1", &["src/engine.rs", "src/window.rs"]);
    s.apply(Event::Tick);
    verify(&mut s, "h3").unwrap();
    s.built(CARD, "h3", "base1");
    assert_eq!(s.stage(CARD), mork_types::card::Stage::Checks);
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let reviewer = format!("{}/foreman", s.review_card(CARD));
    let (_, prompt) = s.turn_started_with_argv(&reviewer, &["codex"]);
    for text in ["Build the approved deliverables.", "Render the window from the saved data."] {
        assert_eq!(prompt.matches(text).count(), 1);
    }
    assert!(!prompt.contains("Describe tests"));
}

fn verify(s: &mut Sim, head: &str) -> Result<Value, mork_types::protocol::ErrorBody> {
    as_foreman(s, json!({"plan.verify": {"card": CARD, "head": common::sha(head)}}))
}

#[test]
fn reopening_the_mock_holds_new_builder_turns_and_captures_the_running_build() {
    use mork_types::card::{Mock, MockStep};

    let mut s = Sim::new();
    approved(&mut s);
    let c = s.state.cards.get_mut(CARD).unwrap();
    c.visual = true;
    c.mock = Some(Mock { step: MockStep::Approved, ..Mock::default() });
    assign(&mut s, 1);
    let (id, _) = s.turn_started_with_argv(FIRST, &["codex", "-m", "gpt-6.2-sol", "--effort", "high"]);
    s.operator(json!({"mock": {"card": CARD}})).unwrap();
    finish(&mut s, id, reply("built", "Engine done"));
    s.apply(Event::Tick);
    assert!(s.state.agents[FOREMAN].builder_news.is_empty());
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    assert_eq!(s.card(CARD).head, Some(common::sha("h1")));
    s.apply(Event::Tick);
    assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_none());
    let (_, prompt) = s.turn_started_with_argv(FOREMAN, &["codex"]);
    assert!(prompt.contains("Engine done"));
}

#[test]
fn a_cut_writer_keeps_its_hold_until_the_retry_or_rebrief() {
    let mut s = Sim::new();
    ready(&mut s);
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assign(&mut s, 1);
    let job = s.turn_started(FIRST);
    s.cmd(
        Sender::Agent(FIRST.into()),
        json!({"say": {"place": format!("{FIRST}/dm"), "to": "foreman", "kind": "update", "text": "Captured later."}}),
    )
    .unwrap();
    s.apply(Event::JobEnded { id: job, end: JobEnd::Cut { session: SessionSeen::default() } });
    assert!(turns::plan(&s.state, &FIRST.into(), s.ctx(), false).is_none());
    settle_empty_bundle(&mut s);
    let retry = s.turn_started(FIRST);
    assert!(s.state.jobs[&retry].checkout_writer);
    assert_eq!(s.state.jobs[&retry].assignment_request, Some(s.card(CARD).assignment.unwrap().request));

    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    assert!(s.state.agents[FIRST].owed.is_none() && !s.state.agents.contains_key(SECOND));
    cut(&mut s, &["Engine"]);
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
        assign(&mut s, 1);
        let id = s.turn_started(FIRST);
        s.apply(Event::JobEnded { id, end });
        assert!(turns::plan(&s.state, &SECOND.into(), s.ctx(), false).is_none());
        settle_empty_bundle(&mut s);
        assert!(verify(&mut s, "h1").is_err());
        assert_eq!(s.card(CARD).assignment.unwrap().builder.as_str(), FIRST);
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
    assign(&mut s, 1);
    s.turn(FIRST, reply("built", "Finished a checkpoint"));
    let bundle = |p: &Purpose| matches!(p, Purpose::Bundle { .. });
    let first = s.open_jobs(bundle)[0].clone();
    s.intents.push(Intent::StartJob {
        purpose: Purpose::Bundle { card: CARD.into(), base_in: None, recover: None, refresh: None, writer: None },
    });
    assert_eq!(s.open_jobs(bundle).len(), 2);
    let stale = common::sha("superseded");
    s.end_job(&first, json!({"branch": CARD, "head": stale, "clean": true, "dirty": [], "bundle": true}));
    assert!(
        !s.pending()
            .iter()
            .any(|a| matches!(&a.what, mork_types::action::ActionWhat::Take { head, .. } if head == &stale))
    );
    assert!(s.card(CARD).assignment.unwrap().captured.is_none());
    let replacement = s.open_jobs(bundle)[0].clone();
    s.apply(Event::JobEnded { id: replacement, end: JobEnd::Failed { words: "Capture failed".into() } });
    assert!(verify(&mut s, "h1").is_err());
    assert_eq!(s.card(CARD).assignment.unwrap().builder.as_str(), FIRST);
    let start = s.card(CARD).assignment.unwrap().start;
    s.apply(Event::Tick);
    s.turn(FOREMAN, reply("working", "Read the failed capture"));
    assign(&mut s, 1);
    assert_eq!(s.card(CARD).assignment.unwrap().start, start);
    s.turn(FIRST, reply("built", "Retested"));
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    verify(&mut s, "h1").unwrap();
}

#[test]
fn a_delayed_click_cannot_approve_a_replacement_or_the_next_mock_stage() {
    use mork_types::ask::AskKind;
    use mork_types::card::{Mock, MockStep};

    for visual in [false, true] {
        let mut s = Sim::new();
        ready(&mut s);
        let c = s.state.cards.get_mut(CARD).unwrap();
        c.visual = visual;
        c.delegated = true;
        c.mock = visual.then(|| Mock { step: MockStep::Open, port: Some(4401), ..Mock::default() });
        s.challenge_clear(CARD);
        let offered =
            |s: &Sim| s.state.asks.values().find(|a| a.open && a.kind == AskKind::ApproveBrief).unwrap().clone();
        let first = offered(&s);
        assert_eq!(first.given, !visual);
        let button = mork_core::views::offers::on_hand(&s.state, first.id.as_str(), s.ctx())
            .into_iter()
            .find(|o| o.label == "approve")
            .unwrap();
        let old = serde_json::to_value(button.command).unwrap();
        s.operator(json!({"say": {"place": CARD, "text": "Revise the proof"}})).unwrap();
        s.turn(FOREMAN, draft());
        s.challenge_clear(CARD);
        assert!(s.operator(old.clone()).is_err());
        assert_ne!(first.id, offered(&s).id);
        s.operator(json!({"approve": {"card": CARD}})).unwrap();
        assign(&mut s, 1);
        s.turn(FIRST, reply("built", "Engine done"));
        s.take(CARD, "h1", "base1", &["src/a.rs"]);
        s.apply(Event::Tick);
        verify(&mut s, "h1").unwrap();
        let planning = s.turn_started(FOREMAN);
        if visual {
            assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Open);
            assert!(
                s.state.jobs[&planning]
                    .stdin
                    .contains("While planning Window, update the shared mock for the screens it changes.")
            );
        }
        finish(&mut s, planning, draft());
        s.seat_builder(CARD);
        s.challenge_clear(CARD);
        assert!(offered(&s).text.contains("Window"));
        assert!(s.operator(old).is_err());
        assert_eq!(offered(&s).given, !visual);
        let approve = json!({"approve": {"card": CARD, "ask": offered(&s).id}});
        assert_eq!(s.cmd(Sender::Orchestrator("web".into()), approve.clone()).is_ok(), !visual);
        if visual {
            s.operator(approve).unwrap();
            assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Approved);
        }
    }
}

#[test]
fn retry_of_an_unrelated_turn_stays_read_only_until_it_receives_the_fix() {
    for switch in [false, true] {
        let mut s = Sim::new();
        s.through_brief(CARD, "web");
        let assigning = s.turn_started(FOREMAN);
        s.operator(json!({"say":{"place":format!("{FIRST}/dm"),"text":"What passed?"}})).unwrap();
        let unrelated = s.turn_started(FIRST);
        assert!(!s.state.jobs[&unrelated].checkout_writer);
        assign(&mut s, 1);
        finish(&mut s, assigning, reply("working", "Assigned the fix"));
        settle_empty_bundle(&mut s);
        s.apply(Event::JobEnded { id: unrelated, end: JobEnd::Cut { session: SessionSeen::default() } });
        if switch {
            s.operator(json!({"pick":{"agent":FIRST,"cli":"agy","model":"gemini-4-neon","effort":"high"}})).unwrap();
        } else {
            let retry = s.turn_started(FIRST);
            assert!(!s.state.jobs[&retry].checkout_writer);
            finish(&mut s, retry, reply("working", "Answered the question"));
        }
        let start = common::sha("physical");
        s.checkout_head = Some(start.clone());
        let fix = s.turn_started(FIRST);
        assert!(s.state.jobs[&fix].checkout_writer);
        assert!(s.state.jobs[&fix].stdin.contains("Do your part."));
        assert_eq!(s.state.jobs[&fix].opening, switch);
        let assignment = s.card(CARD).assignment.unwrap();
        assert_eq!(assignment.start, Some(start));
        assert_eq!(s.state.jobs[&fix].assignment_request, Some(assignment.request));
        finish(&mut s, fix, reply("built", "Fixed and tested"));
        s.take(CARD, "fixed", "base1", &["src/a.rs"]);
        verify(&mut s, "fixed").unwrap();
    }
}

fn read_only_turn_while_waiting_for_a_build_answer() -> (Sim, mork_types::JobId) {
    let mut s = Sim::new();
    s.through_approval(CARD, "web");
    assign(&mut s, 1);
    let mut ask = reply("working", "Which fixture?");
    ask["hand"]["ask"] = json!(true);
    s.turn(FIRST, ask);
    settle_empty_bundle(&mut s);
    s.apply(Event::Tick);
    let dm = format!("{FIRST}/dm");
    s.operator(json!({"say":{"place":dm, "text":"What tests have passed?"}})).unwrap();
    let unrelated = s.turn_started(FIRST);
    assert!(!s.state.jobs[&unrelated].checkout_writer);
    (s, unrelated)
}

#[test]
fn an_unrelated_wake_between_a_build_question_and_its_answer_cannot_write() {
    let (mut s, unrelated) = read_only_turn_while_waiting_for_a_build_answer();
    finish(&mut s, unrelated, reply("working", "Reported"));
    s.turn_sending(
        FOREMAN,
        &[json!({"say":{"place":CARD,"to":"builder-1","kind":"response","text":"Use errors.json"}})],
        reply("working", "Answered"),
    );
    let continued = s.turn_started(FIRST);
    assert!(s.state.jobs[&continued].checkout_writer);
    assert!(s.state.jobs[&continued].stdin.contains("Use errors.json"));
    finish(&mut s, continued, reply("built", "Tested"));
    s.take(CARD, "done", "base1", &["src/a.rs"]);
    verify(&mut s, "done").unwrap();
}

#[test]
fn an_answer_read_live_in_a_read_only_turn_resumes_the_assigned_build_once() {
    for in_reply in [false, true] {
        let (mut s, unrelated) = read_only_turn_while_waiting_for_a_build_answer();
        let request = s.card(CARD).assignment.unwrap().request;
        live_turn(&mut s, &unrelated);
        let answer = json!({"to":"builder-1","kind":"response","text":"Use errors.json"});
        if in_reply {
            let mut r = reply("working", "Answered");
            r["messages"] = json!([answer]);
            s.turn(FOREMAN, r);
        } else {
            let mut say = answer;
            say["place"] = json!(CARD);
            s.turn_sending(FOREMAN, &[json!({"say":say})], reply("working", "Answered"));
        }
        let job = &s.state.jobs[&unrelated];
        assert!(!job.checkout_writer && job.assignment_request.is_none());
        finish_reading(&mut s, unrelated, "Use errors.json");
        assert!(turns::due(&s.state, s.ctx()).contains(&FIRST.into()));
        let continued = s.turn_started(FIRST);
        assert!(s.state.jobs[&continued].checkout_writer);
        assert_eq!(s.state.jobs[&continued].assignment_request, Some(request));
        assert!(s.card(CARD).assignment.unwrap().questions.is_empty());
        finish(&mut s, continued, reply("built", "Tested with errors.json"));
        s.take(CARD, "done", "base1", &["src/a.rs"]);
        verify(&mut s, "done").unwrap();
        assert!(!s.owed(FIRST));
    }
}

fn live_turn(s: &mut Sim, job: &mork_types::JobId) {
    s.state.jobs.get_mut(job).unwrap().spec.live = Some(mork_types::job::Live::Claude { session: "live".into() });
}

fn finish_reading(s: &mut Sim, job: mork_types::JobId, text: &str) {
    let seq = s.state.messages.iter().find(|m| m.text == text).unwrap().seq;
    assert_eq!(s.state.jobs[&job].delivered, [seq]);
    let session = SessionSeen { started: true, taken: vec![seq], ..Default::default() };
    s.apply(Event::JobEnded {
        id: job.clone(),
        end: JobEnd::Finished { reply: Ok(reply("working", "Read")), session },
    });
    assert_eq!(s.state.jobs[&job].read.as_deref(), Some([seq].as_slice()));
}

fn answer_builder(s: &mut Sim, text: &str) {
    as_foreman(s, json!({"say":{"place":CARD,"to":"builder-1","kind":"response","text":text}})).unwrap();
}

#[test]
fn a_foreman_response_matches_the_newest_question_it_has_read() {
    for (reply_message, read_status) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut s, unrelated) = read_only_turn_while_waiting_for_a_build_answer();
        let (foreman, prompt) = s.turn_started_with_argv(FOREMAN, &["codex"]);
        assert!(prompt.contains("Which fixture?"));
        let build = s.card(CARD).assignment.unwrap().questions[0];
        live_turn(&mut s, &foreman);
        let mut status = reply("working", "Which status report?");
        status["hand"]["ask"] = json!(true);
        finish(&mut s, unrelated, status);
        let pending = s.card(CARD).assignment.unwrap().questions;
        let status = pending[1];
        assert!(!status.assigned);
        assert_eq!(s.state.jobs[&foreman].delivered, [status.seq]);
        let taken: Vec<_> = read_status.then_some(status.seq).into_iter().collect();
        if reply_message {
            let mut r = reply("working", "Answered");
            r["messages"] = json!([{"to":"builder-1","kind":"response","text":"Use the existing fixture"}]);
            let session = SessionSeen { started: true, taken, ..Default::default() };
            s.apply(Event::JobEnded { id: foreman, end: JobEnd::Finished { reply: Ok(r), session } });
        } else {
            s.state.world.live_reads.insert(foreman, taken);
            answer_builder(&mut s, "Use the existing fixture");
        }
        let work = s.card(CARD).assignment.unwrap();
        if read_status {
            assert_eq!(work.questions, [build]);
            assert!(work.clarifications.is_empty());
        } else {
            assert_eq!(work.questions, [status]);
            assert_eq!(work.clarifications[0].question, build.seq);
        }
    }
}

#[test]
fn held_and_queued_questions_wait_until_the_foreman_receives_them() {
    let mut s = Sim::new();
    s.through_approval(CARD, "web");
    assign(&mut s, 1);
    let mut ask = reply("working", "Which build fixture?");
    ask["hand"]["ask"] = json!(true);
    s.turn(FIRST, ask);
    let build = s.card(CARD).assignment.unwrap().questions[0];
    let (foreman, prompt) = s.turn_started_with_argv(FOREMAN, &["codex"]);
    assert!(!prompt.contains("Which build fixture?"));
    assert!(s.state.agents[FOREMAN].seen > build.seq);
    assert!(s.card(CARD).builder_handoff.iter().any(|m| m.seq == build.seq));
    let dm = format!("{FIRST}/dm");
    s.operator(json!({"say":{"place":dm,"text":"Report progress"}})).unwrap();
    s.turn_sending(
        FIRST,
        &[json!({"say":{"place":dm,"to":"foreman","kind":"request","text":"Which status report?"}})],
        reply("working", "Asked about progress"),
    );
    let pending = s.card(CARD).assignment.unwrap().questions;
    assert_eq!(pending.len(), 2);
    answer_builder(&mut s, "Responded to an earlier message");
    assert_eq!(s.card(CARD).assignment.unwrap().questions, pending);
    settle_empty_bundle(&mut s);
    s.apply(Event::Tick);
    assert!(s.card(CARD).builder_handoff.is_empty());
    assert!(s.state.agents[FOREMAN].builder_news.contains(&build.seq));
    let mut r = reply("working", "Responded again");
    r["messages"] = json!([{"to":"builder-1","kind":"response","text":"Another ordinary response"}]);
    finish(&mut s, foreman, r);
    let work = s.card(CARD).assignment.unwrap();
    assert_eq!(work.questions, pending);
    assert!(work.clarifications.is_empty());
    let (_, prompt) = s.turn_started_with_argv(FOREMAN, &["codex"]);
    assert!(prompt.contains("Which build fixture?") && prompt.contains("Which status report?"));
    answer_builder(&mut s, "The test count");
    assert_eq!(s.card(CARD).assignment.unwrap().questions, [build]);
    answer_builder(&mut s, "Use errors.json");
    assert_eq!(s.card(CARD).assignment.unwrap().clarifications[0].question, build.seq);
}

#[test]
fn nested_status_answers_leave_the_build_waiting_for_its_clarification() {
    for live in [false, true] {
        let (mut s, unrelated) = read_only_turn_while_waiting_for_a_build_answer();
        let dm = format!("{FIRST}/dm");
        s.cmd(
            Sender::Agent(FIRST.into()),
            json!({"say":{"place":dm,"to":"foreman","kind":"request","text":"Which status do you need?"}}),
        )
        .unwrap();
        let foreman = s.turn_started(FOREMAN);
        if live {
            live_turn(&mut s, &unrelated);
            answer_builder(&mut s, "The test count");
            finish_reading(&mut s, unrelated, "The test count");
            assert!(!s.owed(FIRST));
        } else {
            finish(&mut s, unrelated, reply("working", "Asked about status"));
            answer_builder(&mut s, "The test count");
            let status = s.turn_started(FIRST);
            assert!(!s.state.jobs[&status].checkout_writer);
            assert!(s.state.jobs[&status].stdin.contains("The test count"));
            finish(&mut s, status, reply("working", "Reported the test count"));
        }
        let assignment = s.card(CARD).assignment.unwrap();
        assert_eq!(assignment.questions.len(), 1);
        assert!(assignment.questions[0].assigned);
        assert!(assignment.clarifications.is_empty());
        let answer = "Use errors.json";
        let mut r = reply("working", "Clarified the assignment");
        r["messages"] = json!([{"to":"builder-1","kind":"response","text":answer}]);
        if live {
            s.operator(json!({"say":{"place":dm,"text":"Report progress"}})).unwrap();
            let status = s.turn_started(FIRST);
            assert!(!s.state.jobs[&status].checkout_writer);
            live_turn(&mut s, &status);
            finish(&mut s, foreman, r);
            finish_reading(&mut s, status, answer);
        } else {
            finish(&mut s, foreman, r);
        }
        let writer = s.turn_started(FIRST);
        assert!(s.state.jobs[&writer].checkout_writer);
        assert_eq!(s.state.jobs[&writer].assignment_request, Some(assignment.request));
        finish(&mut s, writer, reply("working", "Used the clarification"));
        settle_empty_bundle(&mut s);
        s.operator(json!({"say":{"place":dm,"text":"Report progress again"}})).unwrap();
        let status = s.turn_started(FIRST);
        assert!(!s.state.jobs[&status].checkout_writer);
    }
}

#[test]
fn fresh_and_failed_writers_receive_their_task_and_clarification() {
    for live in [false, true] {
        let (mut s, unrelated) = read_only_turn_while_waiting_for_a_build_answer();
        let request = s.card(CARD).assignment.unwrap().request;
        let foreman = s.turn_started(FOREMAN);
        if live {
            live_turn(&mut s, &unrelated);
            answer_builder(&mut s, "Use errors.json");
            finish_reading(&mut s, unrelated, "Use errors.json");
        } else {
            finish(&mut s, unrelated, reply("working", "Reported tests"));
            answer_builder(&mut s, "Use errors.json");
        }
        finish(&mut s, foreman, reply("working", "Answered"));
        s.operator(json!({"pick":{"agent":FIRST,"cli":"agy","model":"gemini-4-neon","effort":"high"}})).unwrap();
        for fail in [true, false] {
            let (writer, prompt) = s.turn_started_with_argv(FIRST, &["agy"]);
            if fail {
                assert!(s.state.jobs[&writer].opening);
            }
            assert!(s.state.jobs[&writer].checkout_writer);
            assert_eq!(s.state.jobs[&writer].assignment_request, Some(request));
            let context = prompt.split_once("## Current build assignment").unwrap().1;
            for expected in ["Do your part.", "Which fixture?", "Use errors.json"] {
                assert!(context.contains(expected), "{expected} missing from the assignment");
            }
            if fail {
                s.apply(Event::JobEnded { id: writer, end: JobEnd::Failed { words: "Model failed".into() } });
                settle_empty_bundle(&mut s);
                s.operator(json!({"resume":{"agent":FIRST}})).unwrap();
            } else {
                finish(&mut s, writer, reply("built", "Tested with the clarified fixture"));
                s.take(CARD, "done", "base1", &["src/a.rs"]);
                verify(&mut s, "done").unwrap();
            }
        }
    }
}

#[test]
fn a_replacement_assignment_excludes_the_superseded_tasks_clarification() {
    let (mut s, unrelated) = read_only_turn_while_waiting_for_a_build_answer();
    live_turn(&mut s, &unrelated);
    let foreman = s.turn_started(FOREMAN);
    answer_builder(&mut s, "Use the old fixture");
    finish_reading(&mut s, unrelated, "Use the old fixture");
    as_foreman(&mut s, json!({"plan.assign":{"card":CARD,"deliverable":1,"task":"Repair the parser"}})).unwrap();
    finish(&mut s, foreman, reply("working", "Reassigned"));
    s.operator(json!({"pick":{"agent":FIRST,"cli":"agy","model":"gemini-4-neon","effort":"high"}})).unwrap();
    let (writer, prompt) = s.turn_started_with_argv(FIRST, &["agy"]);
    assert!(s.state.jobs[&writer].opening && s.state.jobs[&writer].checkout_writer);
    assert!(prompt.contains("Repair the parser"));
    assert!(!prompt.contains("Do your part.") && !prompt.contains("Use the old fixture"));
    assert_eq!(s.state.jobs[&writer].assignment_request, Some(s.card(CARD).assignment.unwrap().request));
}

#[test]
fn replacing_a_running_task_requires_the_replacement_turns_report() {
    let mut s = Sim::new();
    approved(&mut s);
    assign(&mut s, 1);
    let original = s.turn_started(FIRST);
    assign(&mut s, 1);
    finish(&mut s, original, reply("built", "Completed the earlier request"));
    s.take(CARD, "h1", "base1", &["first"]);
    assert!(verify(&mut s, "h1").is_err());
    s.apply(Event::Tick);
    s.turn(FOREMAN, reply("working", "Awaiting the replacement"));
    let replacement = s.turn_started(FIRST);
    assert!(s.state.jobs[&replacement].checkout_writer);
    finish(&mut s, replacement, reply("built", "Completed the replacement"));
    s.take(CARD, "h2", "base1", &["first", "second"]);
    verify(&mut s, "h2").unwrap();
}

#[test]
fn rebrief_keeps_withdrawn_plans_and_starts_replacement_work_at_the_physical_checkout() {
    use mork_types::work::Purpose;
    let mut s = Sim::new();
    approved(&mut s);
    assign(&mut s, 1);
    s.turn(FIRST, reply("built", "Committed before rebrief"));
    let bundle = s.open_jobs(|p| matches!(p, Purpose::Bundle { .. }))[0].clone();
    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    let actual = common::sha("withdrawn-commit");
    s.end_job(&bundle, json!({"branch": CARD, "head": actual, "clean": true, "bundle": true, "dirty": []}));
    assert_ne!(s.card(CARD).head.as_ref(), Some(&actual));
    cut(&mut s, &["Engine", "New"]);
    let view = s.operator(json!({"card.show": {"card": CARD}})).unwrap();
    let view = &view["card.show"];
    assert_eq!(view["brief"]["state"], "outline");
    let previous = view["previous_plan"].as_str().unwrap().to_owned();
    assert!(previous.contains("Window | Implement Window"));
    assert!(previous.contains("Build the approved deliverables."));
    assert!(view["deliverables"][0]["approved"].is_null() && view["assignment"].is_null());
    s.operator(json!({"fresh": {"agent": FOREMAN}})).unwrap();
    let (foreman, prompt) = s.turn_started_with_argv(FOREMAN, &["codex"]);
    assert!(prompt.contains("Previous outline and plans (withdrawn)") && prompt.contains(&previous));
    finish(&mut s, foreman, draft());
    s.challenge_clear(CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    s.checkout_head = Some(actual.clone());
    assign(&mut s, 1);
    s.turn(FIRST, reply("built", "Reverted the file introduced before this assignment"));
    s.take(CARD, "h2", "base1", &[]);
    verify(&mut s, "h2").unwrap();
    let request = s.engine_to(CARD, "foreman").pop().unwrap().text;
    assert!(request.contains(&format!("from {actual} through {}", common::sha("h2"))));
    let view = s.operator(json!({"card.show": {"card": CARD}})).unwrap();
    assert_eq!(view["card.show"]["previous_plan"], previous);
    s.operator(json!({"fresh":{"agent":FOREMAN}})).unwrap();
    let (_, prompt) = s.turn_started_with_argv(FOREMAN, &["codex"]);
    assert!(prompt.contains("Previous outline and plans (withdrawn)") && prompt.contains(&previous));
}

#[test]
fn a_failed_capture_after_a_foreman_join_does_not_change_the_fix_start() {
    use mork_types::work::Purpose;
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let joining = s.turn_started(FOREMAN);
    let previous = s.card(CARD).head.unwrap();
    let joined = common::sha("joined-base");
    s.checkout_head = Some(joined.clone());
    assign(&mut s, 1);
    finish(&mut s, joining, reply("working", "Joined the base and assigned the fix"));
    let bundle = s.open_jobs(|p| matches!(p, Purpose::Bundle { .. }))[0].clone();
    s.apply(Event::JobEnded { id: bundle, end: JobEnd::Failed { words: "Capture failed".into() } });
    assert_eq!(s.card(CARD).head, Some(previous));
    let builder = s.turn_started(FIRST);
    assert_eq!(s.card(CARD).assignment.unwrap().start.as_ref(), Some(&joined));
    s.apply(Event::JobEnded { id: builder, end: JobEnd::Cut { session: SessionSeen::default() } });
    s.take(CARD, "checkpoint", "base1", &["other"]);
    s.checkout_head = Some(common::sha("checkpoint"));
    s.turn(FIRST, reply("built", "Reverted the joined file and retained the checkpoint"));
    s.take(CARD, "h3", "base1", &["other"]);
    assert_eq!(s.card(CARD).assignment.unwrap().start, Some(joined));
    verify(&mut s, "h3").unwrap();
}

#[test]
fn visual_mode_enabled_during_build_starts_the_baseline_at_the_next_plan() {
    for (before, during) in [(false, false), (true, false), (false, true)] {
        let mut s = Sim::new();
        s.config.mork.vite = Some("vite".into());
        approved(&mut s);
        s.operator(json!({"visual": {"card": CARD}})).unwrap();
        assert!(s.card(CARD).mock.is_none());
        if before {
            s.operator(json!({"brief": {"card": CARD}})).unwrap();
            cut(&mut s, &["Window"]);
        } else {
            assign(&mut s, 1);
            s.turn(FIRST, reply("built", "Engine ready"));
            s.take(CARD, "h1", "base1", &["engine"]);
            verify(&mut s, "h1").unwrap();
        }
        if during {
            let baseline = s.card(CARD).mock.unwrap();
            s.operator(json!({"brief":{"card":CARD}})).unwrap();
            assert_eq!(s.card(CARD).mock.unwrap(), baseline);
            cut(&mut s, &["Window"]);
        }
        let baseline = s.card(CARD).mock.unwrap();
        assert_eq!(baseline.step, mork_types::card::MockStep::Baseline);
        assert!(baseline.port.is_some());
        s.turn(FOREMAN, reply("built", "Baseline ready"));
        s.recap(CARD, draft());
        s.challenge_clear(CARD);
        let offer = s.state.asks.values().find(|a| a.open && a.kind == mork_types::ask::AskKind::ApproveBrief).unwrap();
        assert!(offer.text.contains("mock:") && !offer.given);
        s.operator(json!({"approve": {"card": CARD}})).unwrap();
        assert_eq!(s.card(CARD).mock.unwrap().port, baseline.port);
    }
}

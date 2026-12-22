// fac-999: a superseded review round's own work is retired, everything else goes on, and no turn starts in a clone
// about to be replaced.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::ask::AskKind;
use mork_types::door_call::DoorCall;
use mork_types::job::Live;
use mork_types::reply::Intent;
use mork_types::review::Verdict;
use mork_types::state::{AgentStatus, Owed, Sender, Settlement};
use mork_types::work::Purpose;
use mork_types::{AgentKey, JobId};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const RC: &str = "branch-web-web-1";
const FOREMAN: &str = "branch-web-web-1/foreman";
const REVIEWER: &str = "branch-web-web-1/reviewer-1";
const SECOND: &str = "branch-web-web-1/reviewer-2";
const RESEARCHER: &str = "branch-web-web-1/researcher-1";

fn reviewer(topic: &str) -> Value {
    json!({"spawn": {"card": RC, "role": "reviewer", "topic": topic, "task": format!("Review {topic}"), "difficulty": "correctness=3.5"}})
}

fn researcher() -> Value {
    json!({"spawn": {"card": RC, "role": "researcher", "task": "Trace the callers", "difficulty": "code=3.5"}})
}

fn to_reviewer(text: &str) -> Value {
    json!({"say": {"place": RC, "to": "reviewer-1", "text": text, "kind": "request"}})
}

// The first round asked, its foreman owed a turn.
fn asked() -> Sim {
    let mut sim = Sim::new();
    sim.through_brief(CARD, "web");
    sim.built(CARD, "h1", "base1");
    sim.checks(CARD, 0, &[]);
    sim.candidate(CARD);
    sim.round_asked(CARD);
    assert_eq!(sim.review_card(CARD), RC);
    sim
}

// The first round asked and its foreman's turn ended, having sent `commands`.
fn tasked(commands: &[Value]) -> Sim {
    let mut sim = asked();
    sim.turn_sending(FOREMAN, commands, reply("working", "Tasked"));
    sim
}

// The builder submits another head, which supersedes the round under way.
fn supersede(sim: &mut Sim) {
    sim.operator(json!({"say": {"place": CARD, "to": "builder", "text": "Fix it"}})).unwrap();
    sim.built(CARD, "h2", "base1");
    assert_eq!(sim.card(RC).review.unwrap().rounds[0].verdict, Some(Verdict::Superseded));
}

// The new head's candidate made, its round's clone owed.
fn next_candidate(sim: &mut Sim) {
    // The old head's stopped suite gives its slot back.
    for id in sim.open_jobs(|p| matches!(p, Purpose::TrainRun { .. })) {
        sim.apply(Event::JobEnded { id, end: JobEnd::Stopped });
    }
    sim.checks(CARD, 0, &[]);
    sim.candidate(CARD);
}

fn finish(sim: &mut Sim, id: &JobId, reply: Value) {
    let session = SessionSeen { started: true, ..SessionSeen::default() };
    sim.apply(Event::JobEnded { id: id.clone(), end: JobEnd::Finished { reply: Ok(reply), session } });
}

fn from(sim: &mut Sim, key: &str, cmd: Value) -> Result<Value, mork_types::protocol::ErrorBody> {
    sim.cmd(Sender::Agent(AgentKey::new(key)), cmd)
}

fn stopping(sim: &Sim, id: &JobId) -> bool {
    let job = &sim.state.jobs[id];
    job.stop_requested && job.superseded == Some(1)
}

#[test]
fn a_queued_task_is_dropped_and_the_next_rounds_reaches_the_same_seat() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    assert!(sim.owed(REVIEWER));
    supersede(&mut sim);
    assert!(!sim.owed(REVIEWER) && !sim.owed(FOREMAN));
    let notice = &sim.engine_to(RC, "foreman").pop().unwrap().text;
    assert!(notice.contains("The engine stops the work that served only this round"), "{notice}");

    next_candidate(&mut sim);
    sim.round_asked(CARD);
    sim.turn_sending(FOREMAN, &[to_reviewer("Review round 2")], reply("working", "Tasked"));
    let (_, prompt) = sim.turn_started_with_argv(REVIEWER, &["x"]);
    let news = prompt.split("## News").last().unwrap_or(&prompt).split("News since your last turn:").last().unwrap();
    assert!(news.contains("Review round 2") && !news.contains("Review Correctness"), "{news}");
    assert!(prompt.contains("## Your first task") && prompt.contains("Review Correctness"));
}

#[test]
fn running_turns_of_the_round_stop_and_are_never_replayed() {
    let mut sim = tasked(&[reviewer("Correctness"), researcher()]);
    let jobs = [sim.turn_started(REVIEWER), sim.turn_started(RESEARCHER)];
    supersede(&mut sim);
    for (id, key) in jobs.iter().zip([REVIEWER, RESEARCHER]) {
        assert!(stopping(&sim, id), "{key}");
        let refused = from(
            &mut sim,
            key,
            json!({"say": {"place": format!("{key}/dm"), "to": "foreman", "text": "?", "kind": "request"}}),
        );
        assert!(refused.unwrap_err().message.contains("round 1 is superseded"));
        let before = sim.state.agents[key].clone();
        // The process had already answered: the recorded stop still wins.
        finish(&mut sim, id, reply(if key == REVIEWER { "review-fail" } else { "reported" }, "Too late"));
        let after = &sim.state.agents[key];
        assert_eq!(sim.state.jobs[id].settled, Some(Settlement::Stopped));
        assert_eq!((&after.status, &after.owed, &after.last_prompt), (&AgentStatus::Idle, &None, &None));
        assert!(after.session.is_some() && after.held.is_empty());
        assert_eq!(
            (&after.session, &after.topic, &after.choice, &after.difficulty, &after.io),
            (&before.session, &before.topic, &before.choice, &before.difficulty, &before.io)
        );
        sim.operator(json!({"resume": {"agent": key}})).unwrap();
        assert!(!sim.owed(key), "{key} replays its dead turn");
    }
    assert!(!sim.owed(FOREMAN) && sim.state.agents[FOREMAN].held_reports.is_none());
    assert!(!sim.messages(RC).iter().any(|m| m.text.contains("Too late")));
}

#[test]
fn a_stop_or_resume_around_the_supersede_replays_nothing() {
    for resumed_first in [false, true] {
        let mut sim = tasked(&[reviewer("Correctness")]);
        let id = sim.turn_started(REVIEWER);
        sim.operator(json!({"stop": {"agent": REVIEWER}})).unwrap();
        if resumed_first {
            sim.operator(json!({"resume": {"agent": REVIEWER}})).unwrap();
            assert!(matches!(sim.state.agents[REVIEWER].owed, Some(Owed::Retry { .. })));
        }
        supersede(&mut sim);
        assert!(stopping(&sim, &id));
        sim.apply(Event::JobEnded { id, end: JobEnd::Stopped });
        assert_eq!(sim.state.agents[REVIEWER].paused, !resumed_first);
        sim.operator(json!({"resume": {"agent": REVIEWER}})).unwrap();
        let a = &sim.state.agents[REVIEWER];
        assert_eq!((&a.status, a.paused, &a.owed), (&AgentStatus::Idle, false, &None));
    }
}

#[test]
fn a_seat_stopped_before_the_supersede_takes_the_next_task() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    let id = sim.turn_started(REVIEWER);
    sim.operator(json!({"stop": {"agent": REVIEWER}})).unwrap();
    sim.apply(Event::JobEnded { id, end: JobEnd::Stopped });
    supersede(&mut sim);
    next_candidate(&mut sim);
    sim.round_asked(CARD);
    sim.turn_sending(FOREMAN, &[to_reviewer("Review round 2")], reply("working", "Tasked"));
    let (_, prompt) = sim.turn_started_with_argv(REVIEWER, &["x"]);
    assert!(prompt.contains("Review round 2"));
}

#[test]
fn a_foreman_superseded_mid_dispatch_tasks_nobody() {
    let mut sim = asked();
    let id = sim.turn_started(FOREMAN);
    from(&mut sim, FOREMAN, reviewer("Correctness")).unwrap();
    supersede(&mut sim);
    assert!(stopping(&sim, &id) && !sim.owed(REVIEWER));
    for cmd in [reviewer("Tests"), researcher(), to_reviewer("Go on")] {
        assert!(from(&mut sim, FOREMAN, cmd).unwrap_err().message.contains("round 1 is superseded"));
    }
    let mut late = reply("working", "Tasked");
    late["messages"] = json!([{"to": "reviewer-1", "kind": "request", "text": "Go on"}]);
    finish(&mut sim, &id, late);
    assert!(!sim.owed(REVIEWER) && !sim.owed(FOREMAN) && !sim.state.agents.contains_key(SECOND));

    next_candidate(&mut sim);
    sim.round_asked(CARD);
    let (_, prompt) = sim.turn_started_with_argv(FOREMAN, &["x"]);
    assert!(prompt.contains("Round 1 is superseded"));
    assert!(!prompt.contains("Review round 1 of"), "the dead round's request is news again");
}

#[test]
fn an_unrelated_request_queued_beside_the_rounds_keeps_its_turn() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    sim.operator(json!({"say": {"place": format!("{REVIEWER}/dm"), "text": "Which files did you read?"}})).unwrap();
    supersede(&mut sim);
    let (id, prompt) = sim.turn_started_with_argv(REVIEWER, &["x"]);
    let news = prompt.split("News since your last turn:").last().unwrap();
    assert!(news.contains("Which files did you read?") && !news.contains("Review Correctness"), "{news}");
    assert!(sim.state.jobs[&id].head.is_none());
}

#[test]
fn an_unrelated_request_behind_a_stopping_turn_wakes_its_seat() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    let id = sim.turn_started(REVIEWER);
    // This turn takes no live message, so the request waits behind it.
    sim.operator(json!({"say": {"place": format!("{REVIEWER}/dm"), "text": "Which files did you read?"}})).unwrap();
    supersede(&mut sim);
    assert!(stopping(&sim, &id));
    sim.apply(Event::JobEnded { id, end: JobEnd::Stopped });
    assert!(matches!(sim.state.agents[REVIEWER].owed, Some(Owed::Wake)));
    let (_, prompt) = sim.turn_started_with_argv(REVIEWER, &["x"]);
    let news = prompt.split("News since your last turn:").last().unwrap();
    assert!(news.contains("Which files did you read?") && !news.contains("Review Correctness"), "{news}");
}

#[test]
fn a_mixed_turn_goes_on_and_its_late_verdict_leaves_the_next_round_alone() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    sim.operator(json!({"say": {"place": format!("{REVIEWER}/dm"), "text": "Read src/b.rs too"}})).unwrap();
    let id = sim.turn_started(REVIEWER);
    supersede(&mut sim);
    assert!(!sim.state.jobs[&id].stop_requested);

    next_candidate(&mut sim);
    let mut late = reply("review-fail", "Broken on the old head");
    late["findings"] = json!([{"file": "src/a.rs", "line": 1, "summary": "old bug", "proof": "proof"}]);
    late["messages"] = json!([{"to": "foreman", "kind": "update", "text": "Old companion"}]);
    finish(&mut sim, &id, late);
    assert_eq!(sim.state.jobs[&id].settled, Some(Settlement::Applied));
    assert!(sim.messages(RC).iter().any(|m| m.text.contains("Broken on the old head")), "the room keeps it");
    let f = &sim.state.agents[FOREMAN];
    assert_eq!((&f.owed, f.wake_after, &f.held_reports), (&None, false, &None));

    sim.round_asked(CARD);
    let (_, prompt) = sim.turn_started_with_argv(FOREMAN, &["x"]);
    assert!(!prompt.contains("Broken on the old head") && !prompt.contains("Old companion"));
    assert!(sim.card(RC).review.unwrap().rounds.iter().all(|r| r.reviewers.is_empty()));
}

#[test]
fn a_mixed_turns_question_still_reaches_the_foreman() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    sim.operator(json!({"say": {"place": format!("{REVIEWER}/dm"), "text": "Read src/b.rs too"}})).unwrap();
    let id = sim.turn_started(REVIEWER);
    supersede(&mut sim);
    finish(&mut sim, &id, reply("blocked", "src/b.rs is unreadable"));
    assert!(sim.owed(FOREMAN));
}

#[test]
fn a_mixed_foreman_turn_goes_on_without_tasking_a_reviewer() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    sim.operator(json!({"say": {"place": RC, "text": "Tell me what you found"}})).unwrap();
    let id = sim.turn_started(FOREMAN);
    supersede(&mut sim);
    assert!(!sim.state.jobs[&id].stop_requested);
    for cmd in [reviewer("Tests"), to_reviewer("Go on")] {
        assert!(from(&mut sim, FOREMAN, cmd).unwrap_err().message.contains("once the next round is asked"));
    }
    from(&mut sim, FOREMAN, researcher()).unwrap();
    let mut r = reply("working", "Answered");
    r["messages"] = json!([{"to": "reviewer-1", "kind": "request", "text": "Go on"}]);
    finish(&mut sim, &id, r);
    assert!(!sim.owed(REVIEWER) && !sim.owed(FOREMAN));
    assert!(sim.engine_to(RC, "foreman").iter().any(|m| m.text.contains("`reviewer-1` was not delivered")));
    assert!(sim.owed(RESEARCHER), "work the operator's request may need goes on");
}

#[test]
fn what_an_outside_request_prompted_outlives_the_round() {
    let mut sim = asked();
    sim.operator(json!({"say": {"place": RC, "text": "Have someone trace the callers"}})).unwrap();
    sim.turn_sending(FOREMAN, &[researcher()], reply("working", "Tasked"));
    let id = sim.turn_started(RESEARCHER);
    supersede(&mut sim);
    assert!(!sim.state.jobs[&id].stop_requested);
    finish(&mut sim, &id, reply("reported", "Three callers"));
    let (_, prompt) = sim.turn_started_with_argv(FOREMAN, &["x"]);
    assert!(prompt.contains("Three callers"));
}

#[test]
fn held_reports_of_the_round_wake_nobody() {
    let mut sim = tasked(&[reviewer("Correctness"), reviewer("Tests")]);
    let (first, second) = (sim.turn_started(REVIEWER), sim.turn_started(SECOND));
    finish(&mut sim, &first, reply("review-pass", "Correct"));
    assert!(sim.state.agents[FOREMAN].held_reports.is_some());
    supersede(&mut sim);
    sim.apply(Event::JobEnded { id: second, end: JobEnd::Stopped });
    let f = &sim.state.agents[FOREMAN];
    assert_eq!((&f.owed, &f.held_reports, f.report_round), (&None, &None, None));
}

#[test]
fn a_queued_report_of_the_round_wakes_nobody() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    sim.turn(REVIEWER, reply("review-pass", "Correct"));
    assert!(sim.owed(FOREMAN));
    supersede(&mut sim);
    assert!(!sim.owed(FOREMAN));
}

#[test]
fn a_failed_or_cut_turn_of_the_round_leaves_no_ask_or_replay() {
    let failed = || JobEnd::Failed { words: "session missing".into() };
    let cut = || JobEnd::Cut { session: SessionSeen::default() };
    for (ends, kind) in
        [(vec![failed()], Some(AskKind::Error)), (vec![cut()], None), (vec![cut(), cut()], Some(AskKind::Cut))]
    {
        let mut sim = tasked(&[reviewer("Correctness")]);
        for end in ends {
            let id = sim.turn_started(REVIEWER);
            sim.apply(Event::JobEnded { id, end });
        }
        let open = |sim: &Sim| {
            sim.state.asks.values().any(|a| a.open && a.agent.as_ref().is_some_and(|k| k.as_str() == REVIEWER))
        };
        assert_eq!(open(&sim), kind.is_some());
        supersede(&mut sim);
        let a = &sim.state.agents[REVIEWER];
        assert_eq!((&a.status, &a.owed, a.cuts), (&AgentStatus::Idle, &None, 0), "{kind:?}");
        assert!(!open(&sim), "{kind:?}");
    }
}

#[test]
fn a_refused_reply_and_a_usage_wait_of_the_round_are_dropped() {
    for waits in [false, true] {
        let mut sim = tasked(&[reviewer("Correctness")]);
        let id = sim.turn_started(REVIEWER);
        if waits {
            let reset = sim.now / 1000 + 3600;
            let session = SessionSeen { limit_reached: true, limit_reset: Some(reset), ..SessionSeen::default() };
            sim.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("limit".into()), session } });
            assert!(matches!(sim.state.agents[REVIEWER].owed, Some(Owed::Retry { .. })));
        } else {
            finish(&mut sim, &id, json!({"nonsense": true}));
            assert!(matches!(sim.state.agents[REVIEWER].owed, Some(Owed::Correction { .. })));
        }
        supersede(&mut sim);
        let a = &sim.state.agents[REVIEWER];
        assert_eq!((&a.status, &a.owed, a.not_before), (&AgentStatus::Idle, &None, None), "waits={waits}");
    }
}

#[test]
fn a_blocked_foremans_ask_closes_with_its_round() {
    let mut sim = asked();
    sim.turn(FOREMAN, reply("blocked", "No clone"));
    let blocked = |sim: &Sim| sim.state.asks.values().any(|a| a.open && a.kind == AskKind::Blocked);
    assert!(blocked(&sim));
    supersede(&mut sim);
    assert!(!blocked(&sim));
}

#[test]
fn no_turn_starts_until_the_next_rounds_clone_is_ready() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    supersede(&mut sim);
    next_candidate(&mut sim);
    sim.operator(json!({"say": {"place": format!("{REVIEWER}/dm"), "text": "Which files did you read?"}})).unwrap();
    let due = |sim: &Sim| mork_core::agents::turns::due(&sim.state, sim.ctx()).iter().any(|k| k.as_str() == REVIEWER);
    assert!(sim.state.agents[REVIEWER].owed.is_some() && !due(&sim), "its clone is owed");
    let clone = sim.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == RC))[0].clone();
    assert!(!due(&sim), "its clone is being made");
    sim.apply(Event::JobEnded { id: clone, end: JobEnd::Failed { words: "no space".into() } });
    assert!(due(&sim), "a failed clone holds nobody");
}

#[test]
fn no_turn_starts_until_the_next_rounds_install_ends() {
    for fails in [false, true] {
        let mut sim = tasked(&[reviewer("Correctness")]);
        sim.config.projects.get_mut("web").unwrap().install = Some("true".into());
        supersede(&mut sim);
        next_candidate(&mut sim);
        sim.operator(json!({"say": {"place": format!("{REVIEWER}/dm"), "text": "Which files did you read?"}})).unwrap();
        let due =
            |sim: &Sim| mork_core::agents::turns::due(&sim.state, sim.ctx()).iter().any(|k| k.as_str() == REVIEWER);
        let clone = sim.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == RC))[0].clone();
        assert!(!due(&sim), "its clone is being made (fails={fails})");
        sim.end_job(&clone, json!({}));
        assert!(
            sim.state.owed_work.values().any(|p| matches!(p, Purpose::Install { card, .. } if card.as_str() == RC)),
            "its install is owed (fails={fails})"
        );
        assert!(sim.state.agents[REVIEWER].owed.is_some() && !due(&sim), "its install holds turns (fails={fails})");
        let install = sim.open_jobs(|p| matches!(p, Purpose::Install { card, .. } if card.as_str() == RC))[0].clone();
        assert!(!due(&sim), "its install is running (fails={fails})");
        if fails {
            sim.apply(Event::JobEnded { id: install, end: JobEnd::Failed { words: "install failed".into() } });
        } else {
            sim.end_job(&install, json!({}));
        }
        assert!(due(&sim), "ended install holds nobody (fails={fails})");
    }
}

#[test]
fn an_open_rounds_reports_still_wake_the_foreman() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    supersede(&mut sim);
    next_candidate(&mut sim);
    sim.round_asked(CARD);
    sim.turn_sending(FOREMAN, &[to_reviewer("Review round 2")], reply("working", "Tasked"));
    sim.turn(REVIEWER, reply("review-pass", "Correct on the new head"));
    let report = sim.messages(RC).into_iter().rfind(|m| m.from == Sender::Agent(AgentKey::new(REVIEWER))).unwrap();
    assert_eq!((report.round, report.intent), (Some(2), Some(Intent::Response)));
    assert!(sim.card(RC).review.unwrap().rounds[1].reviewers.contains_key("reviewer-1"));
    let (_, prompt) = sim.turn_started_with_argv(FOREMAN, &["x"]);
    assert!(prompt.contains("Correct on the new head"));
}

#[test]
fn a_message_delivered_into_a_running_turn_decides_whether_it_stops() {
    for unrelated in [false, true] {
        let mut sim = tasked(&[reviewer("Correctness"), reviewer("Tests")]);
        let id = sim.turn_started(REVIEWER);
        sim.state.jobs.get_mut(&id).unwrap().spec.live = Some(Live::Claude { session: "live".into() });
        if unrelated {
            sim.operator(json!({"say": {"place": format!("{REVIEWER}/dm"), "text": "Read src/b.rs too"}})).unwrap();
        } else {
            sim.turn(SECOND, reply("blocked", "Which files?"));
            sim.turn_sending(FOREMAN, &[to_reviewer("Check src/b.rs")], reply("working", "Asked"));
        }
        assert_eq!(sim.state.jobs[&id].delivered.len(), 1);
        supersede(&mut sim);
        assert_eq!(stopping(&sim, &id), !unrelated);
        if !unrelated {
            sim.apply(Event::JobEnded { id, end: JobEnd::Stopped });
            assert!(!sim.owed(REVIEWER), "the unread task of the dead round wakes its reviewer");
        }
    }
}

#[test]
fn an_approval_answered_after_the_round_wakes_nobody() {
    let mut sim = tasked(&[reviewer("Correctness")]);
    let id = sim.turn_started(REVIEWER);
    let call = DoorCall {
        from: Sender::Agent(AgentKey::new(REVIEWER)),
        place: format!("{REVIEWER}/dm").as_str().into(),
        card: Some(RC.into()),
        job: Some(id.clone()),
        turn: Some(id.clone()),
        target: "replica".into(),
        op: "misc.run".into(),
        params: "{}".into(),
        plan: "{}".into(),
        nonce: "nonce".into(),
    };
    let verdict = mork_types::door_call::Verdict::new("ask", "the operator approves it");
    sim.apply(Event::DoorAsked { call: Box::new(call), validator: verdict, stopped: Vec::new(), door: None });
    let ask = sim.state.asks.values().find(|a| a.open && a.kind == AskKind::Door).unwrap().clone();
    supersede(&mut sim);
    sim.apply(Event::JobEnded { id, end: JobEnd::Stopped });
    sim.operator(json!({"door.no": {"ask": ask.id}})).unwrap();
    let action = ask.action.unwrap();
    assert!(mork_core::door::owed_news(&sim.state.actions[&action]));
    sim.apply(Event::DoorDelivered { id: action, answered: false });
    assert!(sim.messages(&format!("{REVIEWER}/dm")).iter().any(|m| m.headline.starts_with("door: misc.run")));
    assert!(!sim.owed(REVIEWER));
}
